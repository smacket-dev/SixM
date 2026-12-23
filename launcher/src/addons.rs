//! SixM v0.5: a server's add-on vehicles, maps and clothing, put in place before the game starts and taken out after
//! (docs/sixm/addons.md). The game takes added files only while it starts, so the launcher does this, not the client.
//!
//! Off unless the player turns it on, and asked once per server: the files come from whoever runs the server, and the game reads them without
//! SixM's sandbox. They also need vicerpf's mod loader, which the player installs; SixM never delivers programs.
//! Nothing here stops a join: without its add-ons the game still connects.

use std::io;
use std::net::{SocketAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};

pub use sixm_assets::addons::Loader;
use sixm_assets::addons::{Plan, Staging};
use sixm_assets::cache::server_key;
use sixm_assets::{AssetManifest, Cache, Digest, Fetch, HttpFetch, Limits, Progress, SyncError, SyncOptions};

pub use sixm_assets::addons::LOADER_DLL;

/// Where players get the mod loader.
pub const LOADER_URL: &str = "https://github.com/0x000NULL/vicerpf-modloader/releases";
/// The game client's default cache size (`SIXM_ASSET_CACHE_MIB`).
const CACHE_MIB: u64 = 2048;

fn staging(root: &Path) -> Staging {
    Staging::new(&root.join("mods"))
}

/// Whether the VODKA folder has a mod loader that can load add-ons.
pub fn loader(root: &Path) -> Loader {
    staging(root).loader()
}

/// Whether add-ons are in place in this folder.
pub fn in_place(root: &Path) -> bool {
    staging(root).folder().exists()
}

/// Takes the last server's add-ons out, so the game starts without them. Only while the game is closed.
pub fn clear(root: &Path) -> io::Result<bool> {
    staging(root).clear()
}

/// Lets the player stop waiting. Once [`Stop::now`] returns, the job puts nothing in place any more.
#[derive(Default)]
pub struct Stop {
    flag: AtomicBool,
    placing: Mutex<()>,
}

impl Stop {
    pub fn now(&self) {
        self.flag.store(true, Ordering::SeqCst);
        drop(self.placing.lock().unwrap_or_else(|e| e.into_inner()));
    }

    fn stopped(&self) -> bool {
        self.flag.load(Ordering::SeqCst)
    }
}

struct Stoppable<'a> {
    inner: HttpFetch,
    stop: &'a Stop,
}

impl Stoppable<'_> {
    fn check(&self) -> Result<(), SyncError> {
        if self.stop.stopped() {
            return Err(SyncError::Interrupted("add-ons".into()));
        }
        Ok(())
    }
}

impl Fetch for Stoppable<'_> {
    fn manifest(&self) -> Result<Vec<u8>, SyncError> {
        self.check()?;
        self.inner.manifest()
    }

    fn blob(&self, digest: &Digest, size: u64, from: u64, sink: &mut dyn FnMut(&[u8]) -> io::Result<()>) -> Result<u64, SyncError> {
        self.check()?;
        let r = self.inner.blob(digest, size, from, &mut |b| {
            if self.stop.stopped() {
                return Err(io::Error::other("stopped"));
            }
            sink(b)
        });
        self.check()?;
        r
    }
}

fn resolve(host: &str, port: u16) -> io::Result<SocketAddr> {
    let all: Vec<SocketAddr> = (host, port).to_socket_addrs()?.collect();
    all.iter().find(|a| a.is_ipv4()).or(all.first()).copied().ok_or_else(|| io::Error::other("no address"))
}

/// How a server is remembered once the player said yes to its add-ons.
pub fn server_name(host: &str, port: u16) -> String {
    format!("{}:{port}", host.to_ascii_lowercase())
}

/// How getting add-ons ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// They are in place. Lines for the player.
    Ready(Vec<String>),
    /// None were put in place, and why. What an earlier server left is taken out by `join::prepare`.
    Without(String),
    /// The player hasn't said yes to this server. What it has; nothing was downloaded.
    Ask(String),
}

/// Text from a server, quoted and shortened, without characters that could pass it off as the launcher's own.
fn quoted(s: &str) -> String {
    let hidden = |c: char| c.is_control() || matches!(c, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}');
    let clean: Vec<char> = s.chars().map(|c| if hidden(c) || c == '"' { '?' } else { c }).collect();
    if clean.len() <= 60 {
        return format!("\"{}\"", clean.iter().collect::<String>());
    }
    format!("\"{}...{}\"", clean[..28].iter().collect::<String>(), clean[clean.len() - 29..].iter().collect::<String>())
}

/// Where to get add-ons, and where they go.
#[derive(Clone, Debug)]
pub struct Source {
    pub root: PathBuf,
    pub host: String,
    pub port: u16,
    pub cache_mib: Option<u64>,
    /// The player said yes to this server's add-ons.
    pub allowed: bool,
}

/// Downloads what the server streams and puts its add-ons in place.
pub fn prepare(src: &Source, stop: &Stop, progress: &mut dyn FnMut(&Progress)) -> Outcome {
    match try_prepare(src, stop, progress) {
        Ok(o) => o,
        Err(_) if stop.stopped() => Outcome::Without("Joining without add-ons.".into()),
        Err(why) => Outcome::Without(format!("Joining without add-ons: {why}.")),
    }
}

fn try_prepare(src: &Source, stop: &Stop, progress: &mut dyn FnMut(&Progress)) -> Result<Outcome, String> {
    const NONE: &str = "This server has no add-ons.";
    let st = staging(&src.root);
    match st.loader() {
        Loader::Ready => {}
        Loader::Missing => return Err(format!("{LOADER_DLL} isn't in VODKA's mods folder (Settings > Game)")),
        Loader::TooOld => return Err(format!("{LOADER_DLL} is older than 0.2.5 (Settings > Game)")),
    }
    let addr = resolve(&src.host, src.port).map_err(|e| format!("can't find {}: {e}", src.host))?;
    let fetch = Stoppable { inner: HttpFetch { busy_retries: 3, ..HttpFetch::new(addr) }, stop };
    let failed = |e: SyncError| match e {
        SyncError::NoAssets => Ok(Outcome::Without(NONE.into())),
        e => Err(e.to_string()),
    };
    if !src.allowed {
        let bytes = match fetch.manifest() {
            Ok(b) => b,
            Err(e) => return failed(e),
        };
        let plan = Plan::of(&AssetManifest::parse(&bytes, &Limits::default()).map_err(|e| e.to_string())?);
        if plan.addons.is_empty() {
            return Ok(Outcome::Without(NONE.into()));
        }
        let mib = plan.addons.iter().map(|a| a.size).sum::<u64>() as f64 / 1048576.0;
        return Ok(Outcome::Ask(format!("{}, {mib:.1} MiB", plan.summary())));
    }
    let cache = Cache::open(&st.cache_dir(), src.cache_mib.unwrap_or(CACHE_MIB) << 20).map_err(|e| e.to_string())?;
    let key = server_key(&addr);
    if let Err(e) = cache.sync(&fetch, &key, &SyncOptions::default(), progress) {
        return failed(e);
    }
    let set = cache.active(&key).ok_or("the downloaded files can't be read")?;
    let _placing = stop.placing.lock().unwrap_or_else(|e| e.into_inner());
    if stop.stopped() {
        return Err("stopped".into());
    }
    if crate::larp::is_running() {
        return Err("the game was started meanwhile".into());
    }
    let done = st.stage(&set, &key).map_err(|e| e.to_string())?;
    if done.plan.addons.is_empty() && done.plan.skipped.is_empty() {
        return Ok(Outcome::Without(NONE.into()));
    }
    let mut out = vec![if done.plan.addons.is_empty() { "None of this server's add-ons can be loaded.".into() } else { format!("Add-ons ready: {}.", done.plan.summary()) }];
    let mut few = |what: &str, all: Vec<String>| {
        if !all.is_empty() {
            let more = if all.len() > 5 { format!("; and {} more", all.len() - 5) } else { String::new() };
            out.push(format!("{what}: {}{more}", all[..all.len().min(5)].join("; ")));
        }
    };
    few("Conflicting add-ons left out", done.plan.conflicts.iter().map(|c| quoted(&c.left_out)).collect());
    few("Add-ons left out", done.plan.skipped.iter().map(|(p, why)| format!("{}: {why}", quoted(p))).collect());
    few("Your own mods not used on this server", done.shadowed);
    Ok(Outcome::Ready(out))
}

/// [`prepare`] on a thread of its own, for the window.
pub struct Job {
    rx: mpsc::Receiver<Outcome>,
    progress: mpsc::Receiver<String>,
    stop: Arc<Stop>,
    /// The newest progress line.
    pub line: String,
}

impl Job {
    pub fn start(src: Source) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let (ptx, progress) = mpsc::channel();
        let stop = Arc::new(Stop::default());
        let theirs = stop.clone();
        std::thread::Builder::new().name("sixm-addons".into()).spawn(move || {
            let mut last = None::<std::time::Instant>;
            let mut say = |p: &Progress| {
                if last.is_none_or(|t| t.elapsed().as_millis() >= 250) {
                    last = Some(std::time::Instant::now());
                    let mib = |b: u64| b as f64 / 1048576.0;
                    let _ = ptx.send(format!("Downloading add-ons: {} of {} files, {:.1} of {:.1} MiB", p.files_done, p.files_total, mib(p.done_bytes), mib(p.total_bytes)));
                }
            };
            let _ = tx.send(prepare(&src, &theirs, &mut say));
        })?;
        Ok(Self { rx, progress, stop, line: "Asking the server for add-ons...".into() })
    }

    /// The result, once.
    pub fn poll(&mut self) -> Option<Outcome> {
        if let Some(l) = self.progress.try_iter().last() {
            self.line = l;
        }
        match self.rx.try_recv() {
            Ok(v) => Some(v),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Outcome::Without("Joining without add-ons: preparing them failed.".into())),
        }
    }
}

impl Drop for Job {
    /// Nobody waits any more: it must not put anything in place later.
    fn drop(&mut self) {
        self.stop.now();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sixm_assets::addons::sample_resource;
    use sixm_assets::{AssetFile, AssetKind};

    fn loader_file(root: &Path) {
        let mut b = b"MZ vicerpf_stream_files ".to_vec();
        b.extend("second-copy".encode_utf16().flat_map(u16::to_le_bytes));
        std::fs::write(root.join("mods").join(LOADER_DLL), b).unwrap();
    }

    fn server(dir: &Path, files: &[(&str, Vec<u8>)]) -> sixm_assets::AssetServer {
        let s = sixm_assets::serve("127.0.0.1:0".parse().unwrap(), Default::default()).unwrap();
        let mut m = AssetManifest::default();
        let mut blobs = std::collections::HashMap::new();
        for (i, (path, data)) in files.iter().enumerate() {
            let on_disk = dir.join(format!("f{i}"));
            std::fs::write(&on_disk, data).unwrap();
            let digest = sixm_assets::digest(data);
            let meta = std::fs::metadata(&on_disk).unwrap();
            m.files.push(AssetFile { resource: "cars".into(), kind: AssetKind::Stream, path: (*path).into(), size: meta.len(), digest });
            blobs.insert(digest, sixm_assets::build::BlobRef { path: on_disk, size: meta.len(), modified: meta.modified().ok() });
        }
        s.publish(sixm_assets::Published::new(m, blobs));
        s
    }

    #[test]
    fn add_ons_go_in_before_a_join_and_come_out_after() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("vodka");
        std::fs::create_dir_all(root.join("mods/loose/mine/stream")).unwrap();
        std::fs::write(root.join("mods/loose/mine/stream/Banshee.zft"), "mine").unwrap();
        let car = sample_resource(1, 4096);
        let s = server(t.path(), &[("stream/banshee.zft", car.clone()), ("stream/x/banshee.zft", sample_resource(2, 64)), ("stream/cut.zdr", b"RSC8".to_vec())]);
        let src = Source { root: root.clone(), host: "127.0.0.1".into(), port: s.addr.port(), cache_mib: None, allowed: true };
        let run = || prepare(&src, &Stop::default(), &mut |_| {});
        let why = |o: Outcome| match o {
            Outcome::Without(w) => w,
            o => panic!("{o:?}"),
        };

        assert!(why(run()).contains("isn't in VODKA's mods folder"));
        std::fs::write(root.join("mods").join(LOADER_DLL), "MZ vicerpf_stream_files").unwrap();
        assert!(why(run()).contains("older than 0.2.5"));
        loader_file(&root);
        let asked = prepare(&Source { allowed: false, ..src.clone() }, &Stop::default(), &mut |_| {});
        assert_eq!(asked, Outcome::Ask("2 models, 0.0 MiB".into()));
        assert!(!root.join("mods/sixm-cache").exists(), "nothing is downloaded before the player says yes");

        let Outcome::Ready(said) = run() else { panic!() };
        assert_eq!(said[0], "Add-ons ready: 1 model.");
        assert_eq!(said[1], "Conflicting add-ons left out: \"cars/stream/x/banshee.zft\"");
        assert!(said[2].starts_with("Add-ons left out: \"cars/stream/cut.zdr\": it has no RSC8 header"), "{said:?}");
        assert_eq!(said[3], "Your own mods not used on this server: mine: banshee.zft");
        let placed = root.join("mods/loose/!sixm/stream/banshee.zft");
        assert_eq!(std::fs::read(&placed).unwrap(), car);
        assert!(clear(&root).unwrap() && !in_place(&root) && !clear(&root).unwrap());
        assert_eq!(std::fs::read(root.join("mods/loose/mine/stream/Banshee.zft")).unwrap(), b"mine");

        // Everything is cached now, so only the check before placing can stop it.
        let stop = Stop::default();
        stop.now();
        assert_eq!(why(prepare(&src, &stop, &mut |_| {})), "Joining without add-ons.");
        assert!(!in_place(&root));
        drop(s);
        assert!(why(run()).starts_with("Joining without add-ons: "));
        assert!(!in_place(&root));
    }

    #[test]
    fn server_text_cannot_pose_as_the_launchers() {
        assert_eq!(quoted("cars/a.zft"), "\"cars/a.zft\"");
        assert_eq!(quoted("a\u{202e}b\"\n"), "\"a?b??\"");
        assert!(quoted(&"é".repeat(300)).chars().count() <= 62);
    }

    #[test]
    fn a_folder_that_is_not_ours_is_left_alone() {
        let t = tempfile::tempdir().unwrap();
        let dir = t.path().join("mods/loose/!sixm");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("keep.txt"), "x").unwrap();
        assert!(clear(t.path()).is_err());
        assert!(dir.join("keep.txt").exists());
    }
}
