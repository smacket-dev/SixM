//! SixM: a thread that writes one of the server's own [`KvpStore`] files (saved entities, player records), so a slow
//! disk never holds up the server. Each entry is one record of the store's log: what a crash or a full disk cuts short
//! is that entry's newest value, and the one before it still counts. What couldn't be written is tried again.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use sixm_lua::kvp::KvpStore;
use sixm_lua::{KvpLimits, KvpValue};

/// How long after a failed write the next try is.
const RETRY: Duration = Duration::from_secs(10);

#[derive(Default)]
struct Shared {
    /// The newest bytes of each entry not on the disk yet (`None`: remove it).
    waiting: BTreeMap<Vec<u8>, Option<Vec<u8>>>,
    /// Rewrite the file after the next write, so what was removed is no longer in it.
    erase: bool,
    /// The thread is writing some it took out.
    busy: bool,
    failing: bool,
    stop: bool,
    log: Vec<String>,
}

/// Which file, and how it is spoken of in the log.
struct File {
    dir: PathBuf,
    store: &'static str,
    limits: KvpLimits,
    what: &'static str,
}

pub(crate) struct Writer {
    shared: Arc<(Mutex<Shared>, Condvar)>,
    thread: Option<std::thread::JoinHandle<()>>,
    what: &'static str,
}

impl Writer {
    /// `store` is the open store named `name` in `dir`. `what` starts its lines in the log.
    pub(crate) fn start(dir: &Path, name: &'static str, limits: KvpLimits, what: &'static str, store: KvpStore) -> Self {
        let shared: Arc<(Mutex<Shared>, Condvar)> = Arc::default();
        let its = shared.clone();
        let file = File { dir: dir.to_owned(), store: name, limits, what };
        let thread = std::thread::spawn(move || write(&file, store, &its));
        Self { shared, thread: Some(thread), what }
    }

    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Stores `bytes` under `key` soon, or with `None`, removes it.
    pub(crate) fn put(&self, key: Vec<u8>, bytes: Option<Vec<u8>>) {
        self.lock().waiting.insert(key, bytes);
        self.shared.1.notify_all();
    }

    /// What was removed so far leaves the file too, instead of staying in its log until that is rewritten.
    pub(crate) fn erase(&self) {
        self.lock().erase = true;
        self.shared.1.notify_all();
    }

    /// Waits until everything put so far is on the disk (or a write failed).
    pub(crate) fn wait_written(&self) {
        let mut s = self.lock();
        while !s.failing && (s.busy || s.erase || !s.waiting.is_empty()) {
            s = self.shared.1.wait(s).unwrap_or_else(PoisonError::into_inner);
        }
    }

    pub(crate) fn take_log(&self) -> Vec<String> {
        std::mem::take(&mut self.lock().log)
    }

    /// Writes what is left and stops.
    pub(crate) fn stop(&mut self) {
        self.lock().stop = true;
        self.shared.1.notify_all();
        if self.thread.take().is_some_and(|t| t.join().is_err()) {
            self.lock().log.push(format!("{}: WARNING: the thread that writes them failed; the newest changes are lost", self.what));
        }
    }

    /// Stops without writing what is left, as a crash does.
    pub(crate) fn abandon(&mut self) {
        {
            let mut s = self.lock();
            s.waiting.clear();
            s.erase = false;
        }
        self.stop();
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn write(file: &File, store: KvpStore, shared: &(Mutex<Shared>, Condvar)) {
    let lock = || shared.0.lock().unwrap_or_else(PoisonError::into_inner);
    let what = file.what;
    let mut store = Some(store);
    loop {
        let mut s = lock();
        while s.waiting.is_empty() && !s.erase && !s.stop {
            s = shared.1.wait(s).unwrap_or_else(PoisonError::into_inner);
        }
        if s.waiting.is_empty() && !s.erase {
            return;
        }
        let batch = std::mem::take(&mut s.waiting);
        let erase = std::mem::take(&mut s.erase);
        s.busy = true;
        drop(s);
        // A store that failed may hold what the disk doesn't: it is read again.
        let open = || {
            let (st, damage) = KvpStore::open_salvaged(&file.dir, file.store, file.limits).map_err(|e| e.to_string())?;
            lock().log.extend(damage.map(|d| format!("{what}: {d}")));
            Ok(st)
        };
        let done: Result<KvpStore, String> = store.take().map_or_else(open, Ok).and_then(|mut st| {
            // Removals first: they make room.
            for remove in [true, false] {
                for (key, bytes) in batch.iter().filter(|(_, b)| b.is_none() == remove) {
                    st.write(key, bytes.clone().map(KvpValue::Str), false)?;
                }
            }
            st.flush()?;
            if erase {
                st.compact().map_err(|e| e.to_string())?;
            }
            Ok(st)
        });
        let mut s = lock();
        s.busy = false;
        match done {
            Ok(st) => {
                store = Some(st);
                if std::mem::take(&mut s.failing) {
                    s.log.push(format!("{what}: they can be written again"));
                }
            }
            Err(e) => {
                let stop = s.stop;
                if !std::mem::replace(&mut s.failing, true) || stop {
                    let then = if stop { "the newest changes are lost" } else { "trying again" };
                    s.log.push(format!("{what}: WARNING: {e}; {then}"));
                }
                if stop {
                    return;
                }
                s.erase |= erase;
                for (key, bytes) in batch {
                    s.waiting.entry(key).or_insert(bytes); // what came meanwhile is newer
                }
                shared.1.notify_all();
                let _ = shared.1.wait_timeout_while(s, RETRY, |s| !s.stop);
                continue;
            }
        }
        shared.1.notify_all();
    }
}
