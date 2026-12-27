//! The threads that hold connections, the queue in front of them and the answers behind.

use std::collections::VecDeque;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use mysql::IsolationLevel;

use crate::config::Target;
use crate::link::{Fail, Link, NoLink};
use crate::{Reply, Work};

/// What scripts may use, set by the operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Connections at once.
    pub connections: usize,
    /// Longest one statement may run.
    pub timeout: Duration,
    /// Most bytes one answer may take.
    pub result_bytes: usize,
    /// Longest a statement waits for a connection while there is none.
    pub patience: Duration,
    /// Most requests waiting, of one resource and of all.
    pub waiting: usize,
    pub waiting_all: usize,
    /// Most bytes of SQL and values waiting.
    pub waiting_bytes: usize,
    pub isolation: IsolationLevel,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            connections: 4,
            timeout: Duration::from_secs(30),
            result_bytes: 8 << 20,
            patience: Duration::from_secs(15),
            waiting: 5_000,
            waiting_all: 20_000,
            waiting_bytes: 64 << 20,
            isolation: IsolationLevel::ReadCommitted,
        }
    }
}

/// Bytes of answers nobody took yet, at which the threads stop to wait. An answer is never larger than its limit, so
/// this bounds the memory a flood of large ones takes.
const UNTAKEN: usize = 64 << 20;
/// Times one request is tried.
const TRIES: u32 = 3;
/// Longest pause between two tries to connect.
const MAX_PAUSE: Duration = Duration::from_secs(10);

/// How long a failed try to connect speaks for other requests.
const STILL_AWAY: Duration = Duration::from_secs(3);

/// An answer for a resource.
#[derive(Debug)]
pub struct Finished {
    pub id: u64,
    pub owner: String,
    pub result: Result<Reply, String>,
    /// How long the server took, without the wait in the queue.
    pub took: Duration,
    /// The SQL, without values.
    pub what: String,
}

/// Something for the server's log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    Connected(String),
    /// There is no connection, and why.
    Lost(String),
}

struct Job {
    id: u64,
    owner: String,
    work: Work,
    size: usize,
    since: Instant,
}

#[derive(Default)]
struct Queue {
    jobs: VecDeque<Job>,
    bytes: usize,
    /// Threads with nothing to do, and threads.
    idle: usize,
    threads: usize,
    running: usize,
    untaken: usize,
    /// No more requests come: the threads end once the queue is empty.
    closing: bool,
    /// They end now.
    gone: bool,
}

struct Shared {
    target: Target,
    limits: Limits,
    queue: Mutex<Queue>,
    /// Something in the queue changed.
    changed: Condvar,
    out: mpsc::Sender<Finished>,
    /// The last thing said about the connection, so each is said once.
    said: Mutex<Option<Note>>,
    notes: mpsc::Sender<Note>,
    /// The last try to connect, if it failed: when, why, and whether waiting won't help.
    failed: Mutex<Option<(Instant, String, bool)>>,
    /// Goes up when a connection breaks: the others may be as dead, and a change sent over a dead one is lost.
    broken: AtomicU64,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shared {
    fn say(&self, note: Note) {
        let mut said = lock(&self.said);
        if said.as_ref() != Some(&note) {
            *said = Some(note.clone());
            let _ = self.notes.send(note);
        }
    }

    fn connected(&self) -> bool {
        matches!(&*lock(&self.said), Some(Note::Connected(_)))
    }

    /// Waits up to `for_` or until the threads must end. Whether they may go on.
    fn pause(&self, for_: Duration) -> bool {
        let q = lock(&self.queue);
        let (q, _) = self.changed.wait_timeout_while(q, for_, |q| !q.gone).unwrap_or_else(PoisonError::into_inner);
        !q.gone
    }

    /// Why there was no connection a moment ago, if that is still likely true for a request that waited since `since`.
    /// Without this, each of a thousand requests would wait for its own answer from a server that is away.
    fn known_away(&self, since: Instant) -> Option<String> {
        let failed = lock(&self.failed);
        let (at, why, lasting) = failed.as_ref()?;
        (at.elapsed() < STILL_AWAY && (*lasting || since.elapsed() > self.limits.patience)).then(|| why.clone())
    }
}

/// Server scripts' database.
pub struct Db {
    shared: Arc<Shared>,
    done: mpsc::Receiver<Finished>,
    notes: mpsc::Receiver<Note>,
    next: u64,
}

impl fmt::Debug for Db {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Db({} waiting)", self.waiting())
    }
}

impl Db {
    /// Starts connecting. Request ids go on from `next`.
    pub fn new(target: Target, limits: Limits, next: u64) -> Self {
        let (out, done) = mpsc::channel();
        let (notes_in, notes) = mpsc::channel();
        let shared = Arc::new(Shared { target, limits, queue: Mutex::default(), changed: Condvar::new(), out, said: Mutex::default(), notes: notes_in, failed: Mutex::default(), broken: AtomicU64::new(0) });
        let db = Self { shared, done, notes, next };
        db.grow(&mut lock(&db.shared.queue));
        db
    }

    pub fn target(&self) -> &Target {
        &self.shared.target
    }

    pub fn limits(&self) -> &Limits {
        &self.shared.limits
    }

    /// The number the next request gets.
    pub fn next_id(&self) -> u64 {
        self.next
    }

    /// Whether the last try to reach the database worked.
    pub fn connected(&self) -> bool {
        self.shared.connected()
    }

    /// Requests that aren't answered yet.
    pub fn waiting(&self) -> usize {
        let q = lock(&self.shared.queue);
        q.jobs.len() + q.running
    }

    /// Takes a request of `owner`. Every id gets one [`Finished`]. `Err`: too much is waiting already.
    pub fn submit(&mut self, owner: &str, work: Work) -> Result<u64, String> {
        let (size, l) = (work.size(), &self.shared.limits);
        let mut q = lock(&self.shared.queue);
        if q.jobs.len() >= l.waiting_all || q.jobs.iter().filter(|j| j.owner == owner).take(l.waiting).count() >= l.waiting {
            return Err(format!("{} database queries are waiting already", q.jobs.len()));
        }
        if q.bytes + size > l.waiting_bytes {
            return Err(format!("the database queries waiting take over {} MiB", l.waiting_bytes >> 20));
        }
        let id = self.next;
        self.next += 1;
        q.bytes += size;
        q.jobs.push_back(Job { id, owner: owner.into(), work, size, since: Instant::now() });
        if q.idle < q.jobs.len() && q.threads < l.connections {
            self.grow(&mut q);
        }
        drop(q);
        self.shared.changed.notify_all();
        Ok(id)
    }

    fn grow(&self, q: &mut Queue) {
        let s = self.shared.clone();
        q.threads += 1;
        if std::thread::Builder::new().name("database".into()).spawn(move || worker(&s)).is_err() {
            q.threads -= 1;
        }
    }

    /// The next answer, if one is there.
    pub fn poll(&mut self) -> Option<Finished> {
        let f = self.done.try_recv().ok()?;
        self.took(&f);
        Some(f)
    }

    fn took(&self, f: &Finished) {
        let mut q = lock(&self.shared.queue);
        q.untaken = q.untaken.saturating_sub(weight(&f.result));
        drop(q);
        self.shared.changed.notify_all();
    }

    /// What happened to the connection since the last call.
    pub fn notes(&mut self) -> Vec<Note> {
        self.notes.try_iter().collect()
    }

    /// No more requests come. What waits is still done, in the background.
    pub fn close(&self) {
        lock(&self.shared.queue).closing = true;
        self.shared.changed.notify_all();
    }

    /// Finishes what waits, for at most `most`, handing over the answers. How many requests were left undone.
    pub fn finish(&mut self, most: Duration, mut each: impl FnMut(Finished)) -> usize {
        self.close();
        let end = Instant::now() + most;
        loop {
            let left = self.waiting();
            while let Some(f) = self.poll() { each(f); }
            if left == 0 || Instant::now() >= end {
                lock(&self.shared.queue).gone = true;
                self.shared.changed.notify_all();
                return left;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        self.close();
    }
}

/// Roughly the bytes an answer takes.
fn weight(r: &Result<Reply, String>) -> usize {
    fn of(r: &Reply) -> usize {
        match r {
            Reply::Row(r) | Reply::Rows(r) => r.rows.iter().flatten().map(|c| 32 + if let crate::Cell::Text(t) = c { t.len() } else { 0 }).sum(),
            Reply::Each(all) => all.iter().map(of).sum(),
            _ => 32,
        }
    }
    r.as_ref().map_or(0, of)
}

/// Opens a connection and says how it went.
fn connect(s: &Shared, late: &mut Option<u32>) -> Result<Link, NoLink> {
    match Link::open(&s.target, &s.limits) {
        Ok(mut link) => {
            *lock(&s.failed) = None;
            // The server may go on with what nobody waits for.
            if let Some(id) = late.take() {
                link.end_other(id);
            }
            if !s.connected() {
                let server = link.server();
                s.say(Note::Connected(server));
            }
            Ok(link)
        }
        Err(e) => {
            *lock(&s.failed) = Some((Instant::now(), e.why.clone(), e.lasting));
            s.say(Note::Lost(e.why.clone()));
            Err(e)
        }
    }
}

fn worker(s: &Shared) {
    // Counts itself out however it ends.
    struct Out<'a>(&'a Shared);
    impl Drop for Out<'_> {
        fn drop(&mut self) {
            lock(&self.0.queue).threads -= 1;
        }
    }
    let _out = Out(s);
    let mut link: Option<Link> = None;
    let mut late: Option<u32> = None;
    let mut seen = 0;
    let mut pause = Duration::from_millis(250);
    // The first thread connects without being asked, so that `ready` comes and mistakes show at the start.
    while link.is_none() && lock(&s.queue).jobs.is_empty() && !s.connected() {
        match connect(s, &mut late) {
            Ok(l) => link = Some(l),
            Err(_) => {
                let q = lock(&s.queue);
                let (q, _) = s.changed.wait_timeout_while(q, pause, |q| !q.gone && !q.closing && q.jobs.is_empty()).unwrap_or_else(PoisonError::into_inner);
                if q.gone || q.closing { break; }
                pause = (pause * 2).min(MAX_PAUSE);
            }
        }
    }
    loop {
        let job = {
            let mut q = lock(&s.queue);
            q.idle += 1;
            q = s.changed.wait_while(q, |q| !q.gone && !(q.closing && q.jobs.is_empty()) && (q.jobs.is_empty() || (q.untaken >= UNTAKEN && !q.closing))).unwrap_or_else(PoisonError::into_inner);
            q.idle -= 1;
            if q.gone { return; }
            let Some(job) = q.jobs.pop_front() else { return };
            q.bytes -= job.size;
            q.running += 1;
            job
        };
        let (result, took) = run(s, &mut link, &mut late, &mut seen, &job);
        let done = Finished { id: job.id, owner: job.owner, result, took, what: job.work.describe() };
        // In one go, so that whoever sees nothing running finds the answer.
        let mut q = lock(&s.queue);
        q.running -= 1;
        q.untaken += weight(&done.result);
        let _ = s.out.send(done);
    }
}

/// Runs one request, connecting first if need be. The time is the last try's.
fn run(s: &Shared, link: &mut Option<Link>, late: &mut Option<u32>, seen: &mut u64, job: &Job) -> (Result<Reply, String>, Duration) {
    let mut pause = Duration::from_millis(250);
    let mut tries = 0;
    loop {
        let broken = s.broken.load(Ordering::Relaxed);
        let suspect = std::mem::replace(seen, broken) != broken;
        if link.as_mut().is_some_and(|l| !l.alive(suspect)) {
            s.broken.fetch_add(1, Ordering::Relaxed);
            *link = None;
        }
        if link.is_none() {
            if let Some(why) = s.known_away(job.since) {
                return (Err(why), Duration::ZERO);
            }
            match connect(s, late) {
                Ok(l) => *link = Some(l),
                Err(e) => {
                    if e.lasting || job.since.elapsed() + pause > s.limits.patience || !s.pause(pause) {
                        return (Err(e.why), Duration::ZERO);
                    }
                    pause = (pause * 2).min(MAX_PAUSE);
                    continue;
                }
            }
        }
        let l = link.as_mut().expect("connected above");
        tries += 1;
        let start = Instant::now();
        let got = l.run(&job.work, &s.limits);
        let took = start.elapsed();
        match got {
            Ok(r) => return (Ok(r), took),
            Err(Fail { why, lost, again, late: slow }) => {
                if lost {
                    s.broken.fetch_add(1, Ordering::Relaxed);
                    if slow { *late = Some(l.id()); }
                    *link = None;
                    // End it now, not when the next request comes.
                    if slow {
                        *link = connect(s, late).ok();
                    }
                }
                if !again || tries >= TRIES {
                    return (Err(why), took);
                }
            }
        }
    }
}
