//! SixM v0.3: the server's side of a directory (docs/sixm/directory.md): a background thread that sends heartbeats,
//! invitations, revocations and the final withdrawal, so a slow or offline directory never holds up the game loop.
//!
//! Opt-in: [`Link::start`] runs only when the config names a directory and the lobby is `public` (listed) or
//! `private` (join code only). The server's directory key comes from its own secret file ([`KEY_FILE`]), separate
//! from the public identity scope.

use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

use revived_net::identity::Identity;
use revived_net::proto::info::{lobby, ServerInfo};
use sixm_directory::client::{self, Error};
use sixm_directory::{unix_now, Heartbeat, Info, API_VERSION};

/// The server's secret directory key, in its working folder. Losing it gives the server a new join code; anyone who
/// has it can speak for the server to directories.
pub const KEY_FILE: &str = "sixm-server.key";

/// The server's identity from [`KEY_FILE`], made on first use, and a warning when others may be able to read it.
pub fn load_key() -> std::io::Result<(Identity, Option<String>)> {
    let path = std::path::Path::new(KEY_FILE);
    let (id, _) = Identity::load_or_create(path)?;
    let warning = revived_net::identity::restrict(path).err().map(|e| format!("{KEY_FILE}: can't limit who may read it ({e}); keep other people out of this folder"));
    Ok((id, warning))
}

/// Whether a server with this config talks to a directory at all, and if so whether it is listed.
pub fn wanted(directory: &str, lobby_kind: u8) -> Option<bool> {
    if directory.trim().is_empty() {
        return None;
    }
    match lobby_kind {
        lobby::PUBLIC => Some(true),
        lobby::PRIVATE => Some(false),
        _ => None,
    }
}

/// A console command for the directory (stdin only, not players' chat).
#[derive(Debug, PartialEq)]
pub enum Command {
    /// `joincode`: the server's join code and registration state.
    Code,
    /// `invite [minutes] [uses]`: a new invitation (60 minutes, any number of uses by default).
    Invite { minutes: u32, uses: u32 },
    /// `uninvite CODE`.
    Revoke(String),
}

/// `Some(Ok(..))` for a directory command, `Some(Err(usage))` for one typed wrong, `None` for any other line.
pub fn parse_command(line: &str) -> Option<Result<Command, String>> {
    let mut w = line.trim_start_matches('\u{feff}').split_whitespace();
    let word = w.next()?.to_ascii_lowercase();
    let args: Vec<&str> = w.collect();
    Some(match word.as_str() {
        "joincode" if args.is_empty() => Ok(Command::Code),
        "joincode" => Err("usage: joincode".into()),
        "invite" => {
            let n = |i: usize, d: u32| args.get(i).map_or(Ok(d), |v| v.parse::<u32>().map_err(|_| format!("{v:?} isn't a number")));
            match (n(0, 60), n(1, 0)) {
                (Ok(m), Ok(u)) if args.len() <= 2 && (1..=sixm_directory::MAX_INVITE_MINUTES).contains(&m) => Ok(Command::Invite { minutes: m, uses: u }),
                _ => Err(format!("usage: invite [minutes 1-{}] [uses, 0 = any]", sixm_directory::MAX_INVITE_MINUTES)),
            }
        }
        "uninvite" => match args.as_slice() {
            [code] => Ok(Command::Revoke(code.to_string())),
            _ => Err("usage: uninvite CODE".into()),
        },
        _ => return None,
    })
}

enum Job {
    Beat { info: Info, port: u16, listed: bool, relay: String },
    Do(Command),
    WakeForWithdrawal,
}

/// The running link to one directory. Results come back as log lines through [`Link::poll`].
pub struct Link {
    tx: Sender<Job>,
    shutdown: Sender<Sender<()>>,
    rx: Receiver<String>,
    pub directory: String,
    pub listed: bool,
}

impl Link {
    pub fn start(directory: String, identity: Identity, listed: bool) -> std::io::Result<Self> {
        let (tx, jobs) = mpsc::channel::<Job>();
        let (out, rx) = mpsc::channel();
        let (shutdown, stop) = mpsc::channel();
        let dir = directory.clone();
        std::thread::Builder::new().name("directory".into()).spawn(move || worker(&dir, &identity, &jobs, &stop, &out))?;
        Ok(Self { tx, shutdown, rx, directory, listed })
    }

    /// Queues a heartbeat with the server's status now. `relay`: the relay address players may join through (empty:
    /// none).
    pub fn beat(&self, status: &ServerInfo, port: u16, relay: String) {
        let _ = self.tx.send(Job::Beat { info: Info::from_status(status), port, listed: self.listed, relay });
    }

    pub fn run(&self, c: Command) {
        let _ = self.tx.send(Job::Do(c));
    }

    /// Log lines from finished jobs.
    pub fn poll(&self) -> Vec<String> {
        self.rx.try_iter().collect()
    }

    fn request_withdrawal(&self) -> Receiver<()> {
        let (done, finished) = mpsc::channel();
        // Publish the priority request before waking an idle worker. A busy
        // worker checks it before dispatching its next ordinary job.
        if self.shutdown.send(done).is_ok() {
            let _ = self.tx.send(Job::WakeForWithdrawal);
        }
        finished
    }

    /// Withdraws after the current request, skipping unsent jobs and waiting at most `wait`.
    pub fn withdraw(self, wait: Duration) -> Vec<String> {
        let _ = self.request_withdrawal().recv_timeout(wait);
        self.poll()
    }
}

fn worker(dir: &str, id: &Identity, jobs: &Receiver<Job>, stop: &Receiver<Sender<()>>, out: &Sender<String>) {
    let sign = |p: &str, b: &[u8]| id.sign_directory(p, b);
    // Timestamps only go up, so two requests in one second aren't taken for a replay.
    let mut last = 0u64;
    let mut stamp = || {
        last = unix_now().max(last + 1);
        last
    };
    let mut code: Option<String> = None;
    // The last heartbeat's outcome, so a failure is logged once, not every minute.
    let mut state: Option<Result<(), String>> = None;
    let say = |m: String| {
        let _ = out.send(format!("directory: {m}"));
    };
    for job in jobs.iter() {
        if let Ok(done) = stop.try_recv() {
            match client::withdraw(dir, &sign, stamp()) {
                Ok(()) => say(format!("withdrawn from {dir}")),
                Err(Error::Offline(e)) => say(format!("couldn't withdraw from {dir} ({e}); the listing expires on its own")),
                Err(e) => say(format!("withdrawal refused: {e}")),
            }
            let _ = done.send(());
            return;
        }
        match job {
            Job::Beat { info, port, listed, relay } => {
                let r = client::heartbeat(dir, &sign, &Heartbeat { api: API_VERSION, time: stamp(), port, listed, info, relay, server_key: revived_net::proto::hex32(&id.server_key()) });
                match r {
                    Ok(reg) => {
                        if state.as_ref().is_none_or(|s| s.is_err()) || code.as_deref() != Some(&reg.code) {
                            say(format!(
                                "registered with {dir} ({}), join code {}",
                                if reg.listed { "listed" } else { "unlisted: join code and invitations only" },
                                reg.code
                            ));
                        }
                        code = Some(reg.code);
                        state = Some(Ok(()));
                    }
                    Err(e) => {
                        let e = e.to_string();
                        if state.as_ref().is_none_or(|s| s.as_ref().err() != Some(&e)) {
                            say(format!("heartbeat to {dir} failed: {e} (the game is unaffected; retrying every minute)"));
                        }
                        state = Some(Err(e));
                    }
                }
            }
            Job::Do(Command::Code) => say(match (&code, &state) {
                (Some(c), Some(Ok(()))) => format!("join code {c} (registered with {dir})"),
                (Some(c), _) => format!("join code {c}, but {dir} isn't answering right now"),
                (None, Some(Err(e))) => format!("not registered with {dir} yet: {e}"),
                (None, _) => format!("not registered with {dir} yet"),
            }),
            Job::Do(Command::Invite { minutes, uses }) => say(match client::invite(dir, &sign, minutes, uses, stamp()) {
                Ok(i) => format!(
                    "invitation {} for {minutes} min{} (revoke with `uninvite {}`)",
                    i.code,
                    if uses == 0 { String::new() } else { format!(", {uses} join(s)") },
                    i.code
                ),
                Err(e) => format!("invitation failed: {e}"),
            }),
            Job::Do(Command::Revoke(c)) => say(match client::revoke(dir, &sign, &c, stamp()) {
                Ok(()) => format!("invitation {c} revoked"),
                Err(e) => format!("can't revoke {c}: {e}"),
            }),
            Job::WakeForWithdrawal => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sixm_directory::service::{serve, Options};
    use sixm_directory::store::Directory;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[test]
    fn only_public_and_private_servers_with_a_directory_register() {
        assert_eq!(wanted("", lobby::PUBLIC), None);
        assert_eq!(wanted("dir:7790", lobby::LOCAL), None);
        assert_eq!(wanted("dir:7790", lobby::PUBLIC), Some(true));
        assert_eq!(wanted("dir:7790", lobby::PRIVATE), Some(false));
    }

    #[test]
    fn commands_parse() {
        assert_eq!(parse_command("joincode"), Some(Ok(Command::Code)));
        assert_eq!(parse_command("invite"), Some(Ok(Command::Invite { minutes: 60, uses: 0 })));
        assert_eq!(parse_command("INVITE 30 2"), Some(Ok(Command::Invite { minutes: 30, uses: 2 })));
        assert!(matches!(parse_command("invite 0"), Some(Err(_))));
        assert!(matches!(parse_command("invite x"), Some(Err(_))));
        assert!(matches!(parse_command("invite 1 2 3"), Some(Err(_))));
        assert_eq!(parse_command("uninvite ab12-cd34"), Some(Ok(Command::Revoke("ab12-cd34".into()))));
        assert!(matches!(parse_command("uninvite"), Some(Err(_))));
        assert_eq!(parse_command("status"), None);
        assert_eq!(parse_command(""), None);
    }

    fn wait_for(link: &Link, what: &str) -> Vec<String> {
        let mut got = Vec::new();
        for _ in 0..200 {
            got.extend(link.poll());
            if got.iter().any(|l| l.contains(what)) {
                return got;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("no {what:?} in {got:?}");
    }

    /// A server registers, issues and revokes an invitation in the same second (timestamps still go up),
    /// and withdraws on shutdown.
    #[test]
    fn a_server_registers_invites_and_withdraws() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let dir = format!("127.0.0.1:{}", l.local_addr().unwrap().port());
        let shared = Arc::new(Mutex::new(Directory::new(sixm_directory::DEFAULT_TTL_S)));
        let s2 = shared.clone();
        std::thread::spawn(move || serve(l, s2, Options::default(), Arc::new(|_| {})));
        let link = Link::start(dir.clone(), Identity::from_seed([8; 32]), false).unwrap();
        let status = ServerInfo { name: "Private one".into(), players: 1, max_players: 8, player_names: vec!["Ari".into()], ..Default::default() };
        link.beat(&status, 7777, String::new());
        let lines = wait_for(&link, "registered");
        assert!(lines[0].contains("unlisted"), "{lines:?}");
        assert!(sixm_directory::client::list(&dir).unwrap().is_empty(), "private stays off the list");
        link.run(Command::Invite { minutes: 5, uses: 0 });
        let lines = wait_for(&link, "invitation");
        let code = lines.iter().find_map(|l| l.split_whitespace().nth(2)).unwrap().to_string();
        let r = sixm_directory::client::resolve(&dir, &code).unwrap();
        assert_eq!(r.address, "127.0.0.1:7777");
        link.run(Command::Revoke(code.clone()));
        wait_for(&link, "revoked");
        assert!(sixm_directory::client::resolve(&dir, &code).is_err());
        link.run(Command::Code);
        wait_for(&link, "join code");
        let lines = link.withdraw(Duration::from_secs(5));
        assert!(lines.iter().any(|l| l.contains("withdrawn")), "{lines:?}");
        assert_eq!(shared.lock().unwrap().counts(unix_now()), (0, 0));
    }

    #[test]
    fn withdrawal_follows_the_in_flight_refresh_before_an_unsent_heartbeat() {
        use sixm_directory::{http, store::Request, HEARTBEAT_EVERY_S, MAX_BODY};
        use std::io::ErrorKind;
        use std::time::Instant;

        let wait = Duration::from_secs(3);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let dir = listener.local_addr().unwrap().to_string();
        let (refresh_held, held) = mpsc::channel();
        let (release, released) = mpsc::channel();

        std::thread::scope(|scope| {
            // A finite IPv4 service using the real registry and signature checks.
            // Advance registry time by the normal refresh interval without sleeping.
            let registry = scope.spawn(move || {
                let mut store = Directory::new(sixm_directory::DEFAULT_TTL_S);
                let initial = unix_now();
                for (i, path) in ["/v1/heartbeat", "/v1/heartbeat", "/v1/withdraw"].iter().enumerate() {
                    let until = Instant::now() + wait;
                    let (mut stream, peer) = loop {
                        assert!(Instant::now() < until, "no connection for {path}");
                        match listener.accept() {
                            Ok(pair) => break pair,
                            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                                std::thread::sleep(Duration::from_millis(2));
                            }
                            Err(e) => panic!("fixture accept: {e}"),
                        }
                    };
                    stream.set_nonblocking(false).unwrap();
                    stream.set_read_timeout(Some(wait)).unwrap();
                    stream.set_write_timeout(Some(wait)).unwrap();
                    let m = http::read_message(&mut stream, MAX_BODY, false).unwrap();
                    assert_eq!((m.start.0.as_str(), m.start.1.as_str()), ("POST", *path));
                    let now = initial + i as u64 * HEARTBEAT_EVERY_S;
                    let answer = store.handle(&Request {
                        method: &m.start.0, path: &m.start.1,
                        key: m.header("x-sixm-key"), signature: m.header("x-sixm-signature"),
                        body: &m.body, peer: peer.ip(),
                    }, now);
                    assert_eq!(answer.status, 200, "ordinary signed {path} was refused");
                    let present = usize::from(i != 2);
                    assert_eq!(store.counts(now), (present, present));
                    if i == 1 {
                        refresh_held.send(()).unwrap();
                        released.recv_timeout(wait).unwrap();
                    }
                    http::write_response(&mut stream, answer.status, &answer.body).unwrap();
                }
                listener
            });

            let link = Link::start(dir, Identity::from_seed([17; 32]), true).unwrap();
            let info = ServerInfo { name: "Synthetic host".into(), max_players: 8, ..Default::default() };
            link.beat(&info, 7777, String::new());
            wait_for(&link, "registered");
            link.beat(&info, 7777, String::new());
            held.recv_timeout(wait).unwrap();
            link.beat(&info, 7777, String::new());
            // Use the same intent handoff as withdraw(), without consuming the
            // link so the test can observe the worker's output channel closing.
            let finished = link.request_withdrawal();
            release.send(()).unwrap();
            finished.recv_timeout(wait).unwrap();
            assert!(link.rx.recv_timeout(wait).unwrap().contains("withdrawn"));
            assert_eq!(link.rx.recv_timeout(wait), Err(mpsc::RecvTimeoutError::Disconnected));
            let listener = registry.join().unwrap();
            assert!(matches!(listener.accept(), Err(e) if e.kind() == ErrorKind::WouldBlock),
                "unexpected directory request after withdrawal");
        });
    }

    #[test]
    fn an_offline_directory_is_logged_once_and_shutdown_doesnt_hang() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let link = Link::start(format!("127.0.0.1:{port}"), Identity::from_seed([9; 32]), true).unwrap();
        link.beat(&ServerInfo::default(), 7777, String::new());
        link.beat(&ServerInfo::default(), 7777, String::new());
        let lines = wait_for(&link, "failed");
        std::thread::sleep(Duration::from_millis(200));
        let more: Vec<String> = lines.into_iter().chain(link.poll()).filter(|l| l.contains("failed")).collect();
        assert_eq!(more.len(), 1, "{more:?}");
        let t = std::time::Instant::now();
        let lines = link.withdraw(Duration::from_secs(5));
        assert!(t.elapsed() < Duration::from_secs(5));
        assert!(lines.iter().any(|l| l.contains("expires on its own")), "{lines:?}");
    }
}
