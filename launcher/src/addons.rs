//! SixM v0.5: a server's add-on vehicles, maps and clothing, put in place before the game starts and taken out after
//! (docs/sixm/addons.md). The game takes added files only while it starts, so the launcher does this, not the client.
//!
//! Off unless the player turns it on, and asked once per server: the files come from whoever runs the server, and the
//! game reads them without SixM's sandbox. The server signs its file list with the key it is known by
//! (`crate::trust`), so someone on the network can't swap the files, and another key asks again. They also need vicerpf's mod loader, which the player installs; SixM never delivers programs.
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

/// Whether the VODKA or larp folder has a mod loader that can load add-ons.
pub fn loader(root: &Path) -> Loader {
    staging(root).loader()
}

/// Whether SixM's add-ons are in place in this folder.
pub fn in_place(root: &Path) -> bool {
    staging(root).in_place()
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
    /// The file list whose signature was checked: exactly this is downloaded.
    manifest: Vec<u8>,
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
        Ok(self.manifest.clone())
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

    fn refused(&self, digest: &Digest) -> bool {
        self.inner.refused(digest)
    }
}

fn resolve(host: &str, port: u16) -> io::Result<SocketAddr> {
    let all: Vec<SocketAddr> = (host, port).to_socket_addrs()?.collect();
    all.iter().find(|a| a.is_ipv4()).or(all.first()).copied().ok_or_else(|| io::Error::other("no address"))
}

pub use revived_net::known::server_name;

/// How getting add-ons ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// They are in place. Lines for the player.
    Ready(Vec<String>),
    /// None were put in place, and why. What an earlier server left is taken out by `join::prepare`.
    Without(String),
    /// The player hasn't said yes to this server. Nothing was downloaded.
    Ask(Question),
}

/// What to tell the player before they say yes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    /// What the server has.
    pub what: String,
    /// The key to remember with a yes.
    pub key: [u8; 32],
    /// The list this is about. Another one after the yes is asked about again.
    pub list: Digest,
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
    /// Where the server says its files are. Empty: at its own address.
    pub files: String,
    pub cache_mib: Option<u64>,
    /// The key the server proved for this join. The list must be signed with it.
    pub server_key: Option<[u8; 32]>,
    /// The key this server had when the player said yes to its add-ons. None: they haven't.
    pub allowed: Option<[u8; 32]>,
    /// The list the player said yes to just now ([`Question::list`]). None: any this key signed.
    pub list: Option<Digest>,
}

/// Downloads what the server streams and puts its add-ons in place.
pub fn prepare(src: &Source, stop: &Stop, progress: &mut dyn FnMut(&Progress)) -> Outcome {
    prepare_checked(src, stop, progress, crate::larp::is_running)
}

fn prepare_checked(src: &Source, stop: &Stop, progress: &mut dyn FnMut(&Progress), running: fn() -> bool) -> Outcome {
    match try_prepare(src, stop, progress, running) {
        Ok(o) => o,
        Err(_) if stop.stopped() => Outcome::Without("Joining without add-ons.".into()),
        Err(why) => Outcome::Without(format!("Joining without add-ons: {why}.")),
    }
}

fn offered(manifest: &[u8]) -> Result<Plan, String> {
    Ok(Plan::of(&AssetManifest::parse(manifest, &Limits::default()).map_err(|e| e.to_string())?))
}

fn try_prepare(src: &Source, stop: &Stop, progress: &mut dyn FnMut(&Progress), running: fn() -> bool) -> Result<Outcome, String> {
    const NONE: &str = "This server has no add-ons.";
    let st = staging(&src.root);
    match st.loader() {
        Loader::Ready => {}
        Loader::Missing => return Err(format!("{LOADER_DLL} isn't in the game's mods folder (Settings > Game)")),
        Loader::TooOld => return Err(format!("{LOADER_DLL} is older than 0.2.5 (Settings > Game)")),
    }
    let addr = resolve(&src.host, src.port).map_err(|e| format!("can't find {}: {e}", src.host))?;
    let mut http = HttpFetch { busy_retries: 3, ..HttpFetch::new(addr) }.files_at(&src.files)?;
    let (manifest, key) = match http.signed_manifest() {
        Ok(x) => x,
        Err(SyncError::NoAssets) => return Ok(Outcome::Without(NONE.into())),
        // Said only when it matters: an older server without add-ons isn't a problem.
        Err(SyncError::Unsigned) if http.manifest().is_ok_and(|m| offered(&m).is_ok_and(|p| p.addons.is_empty())) => return Ok(Outcome::Without(NONE.into())),
        Err(e) => return Err(e.to_string()),
    };
    if src.server_key.is_some_and(|k| k != key) {
        return Err("its file list is signed with another key than the server's own".into());
    }
    http.signed_by = Some(key); // its download mirrors too
    let id = sixm_assets::digest(&manifest);
    if src.allowed != Some(key) || src.list.is_some_and(|l| l != id) {
        let manifest = AssetManifest::parse(&manifest, &Limits::default()).map_err(|e| e.to_string())?;
        let plan = Plan::of(&manifest);
        if plan.addons.is_empty() {
            return Ok(Outcome::Without(NONE.into()));
        }
        let mib = manifest.unique_bytes() as f64 / 1048576.0;
        return Ok(Outcome::Ask(Question { what: format!("{} ({mib:.1} MiB to download with its other files)", plan.summary()), key, list: id }));
    }
    let fetch = Stoppable { inner: http, manifest, stop };
    let cache = Cache::open(&st.cache_dir(), src.cache_mib.unwrap_or(CACHE_MIB) << 20).map_err(|e| e.to_string())?;
    let folder = server_key(&addr);
    cache.sync(&fetch, &folder, &SyncOptions::default(), progress).map_err(|e| e.to_string())?;
    let set = cache.active(&folder).filter(|s| s.id == id).ok_or("the downloaded files can't be read")?;
    // Copying can take a while where the disk has no hard links, so the window may stop it; placing is quick.
    let ready = st.prepare(&set, &folder, &|| stop.stopped()).map_err(|e| e.to_string())?;
    let _placing = stop.placing.lock().unwrap_or_else(|e| e.into_inner());
    if stop.stopped() {
        return Err("stopped".into());
    }
    if running() {
        return Err("the game was started meanwhile".into());
    }
    let done = ready.place().map_err(|e| e.to_string())?;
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

    fn sign(s: &sixm_assets::AssetServer, seed: u8) {
        s.sign_with(Box::new(move |n, d| revived_proto::sign_assets(&[seed; 32], n, d)));
    }

    #[test]
    fn add_ons_go_in_before_a_join_and_come_out_after() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("vodka");
        std::fs::create_dir_all(root.join("mods/loose/mine/stream")).unwrap();
        std::fs::write(root.join("mods/loose/mine/stream/Banshee.zft"), "mine").unwrap();
        let car = sample_resource(1, 4096);
        let s = server(t.path(), &[("stream/banshee.zft", car.clone()), ("stream/x/banshee.zft", sample_resource(2, 64)), ("stream/cut.zdr", b"RSC8".to_vec())]);
        let src = Source { root: root.clone(), host: "127.0.0.1".into(), port: s.addr.port(), files: String::new(), cache_mib: None, server_key: None, allowed: None, list: None };
        let run = || prepare(&src, &Stop::default(), &mut |_| {});
        let why = |o: Outcome| match o {
            Outcome::Without(w) => w,
            o => panic!("{o:?}"),
        };

        assert!(why(run()).contains("isn't in the game's mods folder"));
        std::fs::write(root.join("mods").join(LOADER_DLL), "MZ vicerpf_stream_files").unwrap();
        assert!(why(run()).contains("older than 0.2.5"));
        loader_file(&root);
        assert!(why(run()).contains("doesn't sign its file list"));
        sign(&s, 1);
        let Outcome::Ask(q) = run() else { panic!() };
        assert_eq!(q.what, "2 models (0.0 MiB to download with its other files)");
        let other = Source { allowed: Some([9; 32]), ..src.clone() };
        assert_eq!(prepare(&other, &Stop::default(), &mut |_| {}), Outcome::Ask(q.clone()), "a yes to another key");
        let posing = Source { server_key: Some([9; 32]), ..src.clone() };
        assert!(why(prepare(&posing, &Stop::default(), &mut |_| {})).contains("signed with another key"));
        let newer = Source { allowed: Some(q.key), list: Some([9; 32]), ..src.clone() };
        assert_eq!(prepare(&newer, &Stop::default(), &mut |_| {}), Outcome::Ask(q.clone()), "not the list the yes was for");
        assert!(!root.join("mods/sixm-cache").exists(), "nothing is downloaded before the player says yes");

        let src = Source { server_key: Some(q.key), allowed: Some(q.key), list: Some(q.list), ..src };
        let attempt = |running| prepare_checked(&src, &Stop::default(), &mut |_| {}, running);
        assert!(why(attempt(|| true)).contains("started meanwhile"));
        assert!(!in_place(&root));
        let run = || attempt(|| false);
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
        let left: Vec<_> = std::fs::read_dir(root.join("mods/sixm-cache")).unwrap().map(|e| e.unwrap().file_name()).filter(|n| n != "assets").collect();
        assert!(left.is_empty(), "{left:?}");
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
        // It isn't a server's, so a join has nothing to take out and isn't held up.
        assert!(!in_place(t.path()));
    }

    #[test]
    fn leftovers_that_cannot_be_deleted_do_not_stop_a_join() {
        let t = tempfile::tempdir().unwrap();
        let cache = t.path().join("mods/sixm-cache");
        // A file where a folder is expected can't be removed as a folder: it stands in for a locked one.
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(cache.join("addons-old-1-0"), "stuck").unwrap();
        std::fs::create_dir_all(cache.join("addons-new-1-0/stream")).unwrap();
        let dir = t.path().join("mods/loose/!sixm");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("sixm-addons.txt"), "damaged").unwrap();
        assert!(in_place(t.path()) && clear(t.path()).is_err() && dir.exists(), "it can't be told whose it is");
        std::fs::write(dir.join("sixm-addons.txt"), "sixm-addons 1\nserver x\n").unwrap();
        assert!(in_place(t.path()) && clear(t.path()).unwrap() && !dir.exists());
        assert!(cache.join("addons-old-1-0").exists());
        assert!(cache.join("addons-new-1-0").exists(), "another launcher may be filling it");
    }
}
