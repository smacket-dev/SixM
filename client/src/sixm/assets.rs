//! SixM v0.4: downloads the server's resource files and streamed assets (`crates/sixm-assets`,
//! docs/sixm/assets.md) into a cache next to the DLL, on a thread of its own so the game never waits.
//!
//! The thread syncs at once and then every [`POLL`], so a resource restarted on the server is fetched again.
//! Each successful sync is published in [`ACTIVE`]; the script runtime picks it up on its next tick and lets
//! client scripts' `LoadResourceFile` read the files. Add-on vehicles, maps and clothing load only while the game
//! starts, so the launcher puts them in place; this side says whether they are loaded (`super::addons`).
//!
//! `SIXM_ASSETS=0` turns this off. `SIXM_ASSET_CACHE_MIB` sets the cache's size (default 2048).

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sixm_assets::{ActiveSet, Cache, Fetch as _, HttpFetch, SyncError, SyncOptions, UiIndex};

/// How often the manifest is checked again.
pub const POLL: Duration = Duration::from_secs(20);
/// Default cache size.
pub const DEFAULT_CACHE_MIB: u64 = 2048;

/// The newest activated set and a number that changes with each new one.
pub static ACTIVE: Mutex<Option<(u64, Arc<ActiveSet>)>> = Mutex::new(None);
/// SixM v0.5: the server's pages (`ui_page`, `loadscreen`) and a number that changes with each new index.
pub static UI: Mutex<Option<(u64, Arc<UiIndex>)>> = Mutex::new(None);
/// SixM v0.5: the first sync finished, or the server has no assets: loading screens may close.
pub static READY: AtomicBool = AtomicBool::new(false);
/// SixM v0.5: download progress of the running sync, 0..1, for the loading screen.
pub static PROGRESS: Mutex<Option<f64>> = Mutex::new(None);

/// The player is back on the same server after it restarted: look at its files now, not at the next [`POLL`].
static AGAIN: AtomicBool = AtomicBool::new(false);

/// The files of the first look are still on their way: client scripts wait for them, so `LoadResourceFile` finds them.
pub static COMING: AtomicBool = AtomicBool::new(false);
/// The thread gave up for good.
static OFF: AtomicBool = AtomicBool::new(false);

/// Counts the servers [`start`] ran for: a thread whose number is no longer this one has nothing more to say.
static RUN: Mutex<u64> = Mutex::new(0);
/// The number of the newest set or page index.
static NEXT: AtomicU64 = AtomicU64::new(1);

/// SixM v0.4: the player left the server: its thread ends, and its files and pages are gone for the next one.
pub fn stop() {
    let mut run = RUN.lock().unwrap_or_else(|e| e.into_inner());
    *run += 1;
    *ACTIVE.lock().unwrap_or_else(|e| e.into_inner()) = None;
    *UI.lock().unwrap_or_else(|e| e.into_inner()) = None;
    gave_up();
    AGAIN.store(false, Ordering::SeqCst);
}

/// Whether the thread with this number still speaks for the server the player is on.
fn current(run: u64) -> bool {
    *RUN.lock().unwrap_or_else(|e| e.into_inner()) == run
}

/// Does `what` unless the player left the server of thread `run`. [`stop`] waits for it, so nothing old comes after.
fn if_current(run: u64, what: impl FnOnce()) {
    let now = RUN.lock().unwrap_or_else(|e| e.into_inner());
    if *now == run {
        what();
    }
}

/// Downloads that end once the player left: the cache is locked while one runs, and the next server needs it.
struct WhileCurrent<'a>(&'a HttpFetch, u64);

/// What a download's own thread says.
enum Part<T> {
    Bytes(Vec<u8>),
    End(Result<T, SyncError>),
}

impl WhileCurrent<'_> {
    /// Runs `get` on a thread of its own and takes its bytes here, so a server that hangs or says "busy" for a minute holds
    /// nothing up once the player left it. The thread ends by itself with its next byte or time limit.
    fn get<T: Send + 'static>(&self, get: impl FnOnce(&HttpFetch, &mut dyn FnMut(&[u8]) -> std::io::Result<()>) -> Result<T, SyncError> + Send + 'static, sink: &mut dyn FnMut(&[u8]) -> std::io::Result<()>) -> Result<T, SyncError> {
        let gone = || std::io::Error::other("the player left the server");
        let (tx, rx) = sync_channel(8);
        let fetch = self.0.clone();
        std::thread::Builder::new()
            .name("sixm-download".into())
            .spawn(move || {
                let end = get(&fetch, &mut |bytes| tx.send(Part::Bytes(bytes.to_vec())).map_err(|_| std::io::Error::other("nobody waits for it")));
                let _ = tx.send(Part::End(end));
            })
            .map_err(SyncError::Disk)?;
        loop {
            if !current(self.1) {
                return Err(SyncError::Network(gone()));
            }
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(Part::Bytes(b)) => sink(&b).map_err(SyncError::Network)?,
                Ok(Part::End(end)) => return end,
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err(SyncError::Network(gone())),
            }
        }
    }
}

impl sixm_assets::Fetch for WhileCurrent<'_> {
    fn manifest(&self) -> Result<Vec<u8>, SyncError> {
        self.get(|f, _| f.manifest(), &mut |_| Ok(()))
    }

    fn blob(&self, digest: &sixm_assets::Digest, size: u64, from: u64, sink: &mut dyn FnMut(&[u8]) -> std::io::Result<()>) -> Result<u64, SyncError> {
        let digest = *digest;
        self.get(move |f, sink| f.blob(&digest, size, from, sink), sink)
    }

    fn refused(&self, digest: &sixm_assets::Digest) -> bool {
        self.0.refused(digest)
    }
}

/// SixM: joined the server the thread runs for again; its files may have changed. Loading screens wait for the answer.
pub fn check_again() {
    if OFF.load(Ordering::SeqCst) {
        return;
    }
    AGAIN.store(true, Ordering::SeqCst); // first: see `ready`
    READY.store(false, Ordering::SeqCst);
    COMING.store(true, Ordering::SeqCst);
}

/// No files will come: nothing should wait for them.
fn gave_up() {
    OFF.store(true, Ordering::SeqCst);
    READY.store(true, Ordering::SeqCst);
    COMING.store(false, Ordering::SeqCst);
}

/// The first look is over. Not if [`check_again`] came while it ran: that one began before the server was back.
fn ready() {
    if !AGAIN.load(Ordering::Relaxed) {
        READY.store(true, Ordering::Relaxed);
        COMING.store(false, Ordering::Relaxed);
    }
}

fn publish_ui(run: u64, fetch: &HttpFetch, log: &impl Fn(String)) {
    let idx = match fetch.ui() {
        Ok(Some(i)) => i,
        Ok(None) => UiIndex::default(),
        Err(e) => {
            log(format!("assets: couldn't read the server's UI pages: {e}"));
            return;
        }
    };
    if_current(run, || {
        if let Ok(mut u) = UI.lock() {
            if u.as_ref().is_some_and(|(_, old)| **old == idx) {
                return;
            }
            let pages = idx.entries.len();
            if pages > 0 {
                log(format!("assets: the server has {pages} UI pages"));
            }
            *u = Some((NEXT.fetch_add(1, Ordering::Relaxed), Arc::new(idx)));
        }
    });
}

/// Cache size from `SIXM_ASSET_CACHE_MIB`, or the default.
pub fn cache_limit() -> u64 {
    std::env::var("SIXM_ASSET_CACHE_MIB").ok().and_then(|v| v.trim().parse::<u64>().ok()).filter(|&m| m > 0).unwrap_or(DEFAULT_CACHE_MIB) << 20
}

fn publish(run: u64, set: ActiveSet) {
    if_current(run, || {
        if let Ok(mut a) = ACTIVE.lock() {
            *a = Some((NEXT.fetch_add(1, Ordering::Relaxed), Arc::new(set)));
        }
    });
}

/// Starts the download thread for `server`, once it proved `key`: only lists and pages signed with that count. `files`: where the
/// server says its files are; empty: at `server`. Logs with `log`; stops when `stop` is set.
pub fn start(server: SocketAddr, key: [u8; 32], files: &str, dir: PathBuf, stop: Arc<AtomicBool>, log: impl Fn(String) + Send + 'static) {
    self::stop();
    let run = *RUN.lock().unwrap_or_else(|e| e.into_inner());
    // A new session: the last server's pages and readiness don't carry over.
    READY.store(false, Ordering::Relaxed);
    OFF.store(false, Ordering::Relaxed);
    COMING.store(true, Ordering::Relaxed);
    if let Ok(mut u) = UI.lock() {
        *u = None;
    }
    if let Ok(mut p) = PROGRESS.lock() {
        *p = None;
    }
    let files = files.to_string();
    let spawned = std::thread::Builder::new().name("sixm-assets".into()).spawn(move || {
        let cache = match Cache::open(&dir, cache_limit()) {
            Ok(c) => c,
            Err(e) => {
                log(format!("assets: off: can't use {}: {e}", dir.display()));
                return if_current(run, gave_up);
            }
        };
        let fetch = match HttpFetch::signed_by(server, key).files_at(&files) {
            Ok(f) => f,
            Err(e) => {
                log(format!("assets: off: the server's address for its files is no good: {e}"));
                return if_current(run, gave_up);
            }
        };
        let slot = sixm_assets::cache::server_key(&server);
        let mut addons = super::addons::Watch::new(&dir); // SixM v0.5
        // A set kept from an earlier session is usable before the first sync finishes, if it came from this same server.
        if let Err(e) = cache.only_from(&slot, &key) {
            log(format!("assets: off: can't use {}: {e}", dir.display()));
            return if_current(run, gave_up);
        }
        if let Some(set) = cache.active(&slot) {
            log(format!("assets: {} kept files from the last session (manifest {})", set.manifest.files.len(), &sixm_assets::hex(&set.id)[..12]));
            publish(run, set);
        }
        publish_ui(run, &fetch, &log);
        let mut quiet_until_change = false;
        let mut addons_known = false; // the server has said what it sends
        while !stop.load(Ordering::Relaxed) && current(run) {
            if AGAIN.swap(false, Ordering::Relaxed) {
                quiet_until_change = false; // the outage's failures don't count: this answer sets READY again
            }
            let mut last_note = Instant::now();
            let mut progress = |p: &sixm_assets::Progress| {
                if p.total_bytes > 0 {
                    if_current(run, || {
                        if let Ok(mut g) = PROGRESS.lock() {
                            *g = Some(p.done_bytes as f64 / p.total_bytes as f64);
                        }
                    });
                }
                if last_note.elapsed() >= Duration::from_secs(1) {
                    last_note = Instant::now();
                    log(format!(
                        "assets: {} of {} files, {:.1} of {:.1} MiB ({})",
                        p.files_done,
                        p.files_total,
                        p.done_bytes as f64 / 1048576.0,
                        p.total_bytes as f64 / 1048576.0,
                        p.current
                    ));
                }
            };
            let synced = cache.sync(&WhileCurrent(&fetch, run), &slot, &SyncOptions::default(), &mut progress);
            if matches!(synced, Err(SyncError::NoAssets)) {
                addons.set(&Default::default());
                addons_known = true;
            }
            if !current(run) {
                return;
            }
            fetch.mirrors.take_notes().into_iter().for_each(|l| log(format!("assets: {l}")));
            match synced {
                Ok(r) if r.activated => {
                    quiet_until_change = false;
                    publish_ui(run, &fetch, &log);
                    log(format!(
                        "assets: ready: {} files, {} from the cache, {:.1} MiB downloaded ({:.1} MiB resumed), {} repaired, manifest {}",
                        r.files,
                        r.hits,
                        r.downloaded_bytes as f64 / 1048576.0,
                        r.resumed_bytes as f64 / 1048576.0,
                        r.repaired,
                        &sixm_assets::hex(&r.id)[..12]
                    ));
                    if r.evicted.removed > 0 {
                        log(format!("assets: cache trimmed: {} old files ({:.1} MiB) removed", r.evicted.removed, r.evicted.freed as f64 / 1048576.0));
                    }
                    if let Some(set) = cache.active(&slot) {
                        addons.set(&set.manifest);
                        addons_known = true;
                        publish(run, set);
                    }
                    if_current(run, ready);
                }
                Ok(_) => {
                    if let (false, Some(set)) = (addons_known, cache.active(&slot)) {
                        addons.set(&set.manifest);
                    }
                    addons_known = true;
                    publish_ui(run, &fetch, &log);
                    if_current(run, ready);
                }
                Err(SyncError::NoAssets) | Err(SyncError::Network(_)) if !quiet_until_change => {
                    if_current(run, ready);
                    quiet_until_change = true;
                    log(format!("assets: none from {server} (an older server or assets off); trying again every {} s", POLL.as_secs()));
                }
                Err(SyncError::NoAssets) | Err(SyncError::Network(_)) => {}
                Err(e) => {
                    quiet_until_change = false;
                    if_current(run, ready);
                    log(format!("assets: sync failed, the files from before stay in use: {e}"));
                }
            }
            if let Some((line, chat)) = addons_known.then(|| addons.check(&super::addons::registered())).flatten() {
                log(line);
                if let Some(line) = chat {
                    crate::game::chat_line(0, None, line);
                }
            }
            let until = Instant::now() + POLL;
            while Instant::now() < until && !stop.load(Ordering::Relaxed) && !AGAIN.load(Ordering::Relaxed) && current(run) {
                std::thread::sleep(Duration::from_millis(250));
            }
        }
    });
    if let Err(e) = spawned {
        eprintln!("sixm assets: can't start the download thread: {e}");
        gave_up();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server that takes the connection and says nothing: the player who leaves it waits for nothing.
    #[test]
    fn a_hanging_server_is_let_go_of_at_once() {
        let hangs = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let fetch = HttpFetch::new(hangs.local_addr().unwrap());
        let run = u64::MAX; // no server's number: the player has left it
        let t = Instant::now();
        assert!(matches!(sixm_assets::Fetch::manifest(&WhileCurrent(&fetch, run)), Err(SyncError::Network(_))));
        assert!(matches!(sixm_assets::Fetch::blob(&WhileCurrent(&fetch, run), &[0; 32], 9, 0, &mut |_| Ok(())), Err(SyncError::Network(_))));
        assert!(t.elapsed() < Duration::from_secs(3));
    }

    /// Waits a quarter of [`POLL`] at most.
    fn soon(what: &str, done: impl Fn() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < POLL / 4, "{what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Back on a server that restarted: its files are looked at now, and a loading screen isn't left waiting for them.
    #[test]
    fn a_return_looks_for_changed_files_at_once() {
        // Scripts take ACTIVE and UI up, so their tests must not run now or find this test's files later.
        let _one = crate::sixm::scripts::tests::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let base = std::env::temp_dir().join(format!("sixm-assets-again-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (root, id) = (base.join("resources"), revived_net::Identity::from_seed([1; 32]));
        std::fs::create_dir_all(root.join("t")).unwrap();
        std::fs::write(root.join("t/fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nfile 'cfg.json'\n").unwrap();
        let publish = |server: &sixm_assets::AssetServer, text: &str| {
            std::fs::write(root.join("t/cfg.json"), text).unwrap();
            let found = sixm_resources::discover(&root);
            server.publish(sixm_assets::build(&root, &found.resources.iter().collect::<Vec<_>>(), &Default::default(), &mut Default::default()).0);
        };
        let sets = || ACTIVE.lock().unwrap().as_ref().map_or(0, |(n, _)| *n);
        let before = NEXT.load(Ordering::Relaxed);
        let ready = || READY.load(Ordering::Relaxed);

        // Nobody serves files yet: tried once, then quiet until the next look.
        let addr = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        start(addr, id.server_key(), "", base.join("cache"), stop.clone(), |_| {});
        soon("first look", ready);
        check_again();
        assert!(!ready() && COMING.load(Ordering::Relaxed), "scripts wait for the files again");
        soon("a look at a server without files", ready);
        assert!(!COMING.load(Ordering::Relaxed));

        let server = sixm_assets::serve(addr, Default::default()).unwrap();
        server.sign_with(Box::new(move |nonce, digest| id.sign_assets(nonce, digest)));
        publish(&server, "1");
        check_again();
        soon("the files", || sets() >= before && ready());
        let first = sets();
        publish(&server, "22");
        check_again();
        soon("the changed files", || sets() > first && ready());
        // The player leaves: nothing of this server is left, also not from a look that was still going on.
        check_again();
        super::stop();
        assert!(ACTIVE.lock().unwrap().is_none() && UI.lock().unwrap().is_none() && ready() && !COMING.load(Ordering::Relaxed));
        std::thread::sleep(Duration::from_millis(400));
        assert!(ACTIVE.lock().unwrap().is_none() && UI.lock().unwrap().is_none());
        stop.store(true, Ordering::Relaxed);
        let _ = std::fs::remove_dir_all(&base);
    }
}
