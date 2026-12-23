//! SixM v0.5: a server's add-on vehicles, maps and clothing, put in place before the game starts and taken out after
//! (docs/sixm/addons.md). The game takes added files only while it starts, so the launcher does this, not the client.
//!
//! Off unless the player turns it on: the files come from whoever runs the server, and the game reads them without
//! SixM's sandbox. They also need vicerpf's mod loader, which the player installs; SixM never delivers programs.
//! Nothing here stops a join: without its add-ons the game still connects.

use std::io;
use std::net::{SocketAddr, ToSocketAddrs};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::Arc;

pub use sixm_assets::addons::Loader;
use sixm_assets::addons::Staging;
use sixm_assets::cache::server_key;
use sixm_assets::{Cache, Digest, Fetch, HttpFetch, Progress, SyncError, SyncOptions};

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

/// Stops a download when the player doesn't want to wait.
struct Stoppable<'a> {
    inner: HttpFetch,
    stop: &'a AtomicBool,
}

impl Stoppable<'_> {
    fn check(&self) -> Result<(), SyncError> {
        if self.stop.load(Ordering::Relaxed) {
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
            if self.stop.load(Ordering::Relaxed) {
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

/// Downloads what `server` streams and puts its add-ons in place. Returns lines for the player. On any problem no
/// add-ons are in place, and the lines say why.
pub fn prepare(root: &Path, host: &str, port: u16, cache_mib: Option<u64>, stop: &AtomicBool, progress: &mut dyn FnMut(&Progress)) -> Vec<String> {
    let st = staging(root);
    let without = |why: String| {
        let mut out = vec![why];
        if let Err(e) = st.clear() {
            out.push(format!("Couldn't take the last server's add-ons out: {e}"));
        }
        out
    };
    match st.loader() {
        Loader::Ready => {}
        Loader::Missing => return without(format!("Joining without add-ons: {LOADER_DLL} isn't in VODKA's mods folder (Settings > Game).")),
        Loader::TooOld => return without(format!("Joining without add-ons: {LOADER_DLL} is older than 0.2.5 (Settings > Game).")),
    }
    let mut run = || -> Result<Vec<String>, String> {
        let addr = resolve(host, port).map_err(|e| format!("can't find {host}: {e}"))?;
        let cache = Cache::open(&st.cache_dir(), cache_mib.unwrap_or(CACHE_MIB) << 20).map_err(|e| e.to_string())?;
        let key = server_key(&addr);
        let fetch = Stoppable { inner: HttpFetch::new(addr), stop };
        match cache.sync(&fetch, &key, &SyncOptions::default(), progress) {
            Ok(_) => {}
            Err(_) if stop.load(Ordering::Relaxed) => return Err("the download was stopped".into()),
            Err(SyncError::NoAssets) => {
                st.clear().map_err(|e| e.to_string())?;
                return Ok(vec!["This server has no add-ons.".into()]);
            }
            Err(e) => return Err(e.to_string()),
        }
        let set = cache.active(&key).ok_or("the downloaded files can't be read")?;
        if crate::larp::is_running() {
            return Err("the game was started meanwhile".into());
        }
        let done = st.stage(&set, &key).map_err(|e| e.to_string())?;
        let mut out = vec![if done.plan.addons.is_empty() {
            "This server has no add-ons.".into()
        } else {
            format!("Add-ons ready: {}.", done.plan.summary())
        }];
        let few = |what: &str, all: Vec<String>| {
            let shown = all.iter().take(5).cloned().collect::<Vec<_>>().join("; ");
            let more = all.len().saturating_sub(5);
            (!all.is_empty()).then(|| format!("{what}: {shown}{}", if more > 0 { format!("; and {more} more") } else { String::new() }))
        };
        out.extend(few("Conflicting add-ons", done.plan.conflicts.iter().map(|c| c.to_string()).collect()));
        out.extend(few("Add-ons left out", done.plan.skipped.iter().map(|(p, why)| format!("{p}: {why}")).collect()));
        out.extend(few("Your own mods not used on this server", done.shadowed));
        Ok(out)
    };
    run().unwrap_or_else(|why| without(format!("Joining without add-ons: {why}.")))
}

/// [`prepare`] on a thread of its own, for the window.
pub struct Job {
    rx: mpsc::Receiver<Vec<String>>,
    progress: mpsc::Receiver<String>,
    stop: Arc<AtomicBool>,
    /// The newest progress line.
    pub line: String,
}

impl Job {
    pub fn start(root: &Path, host: &str, port: u16, cache_mib: Option<u64>) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let (ptx, progress) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let (root, host, flag) = (root.to_path_buf(), host.to_string(), stop.clone());
        std::thread::Builder::new().name("sixm-addons".into()).spawn(move || {
            let mut last = None::<std::time::Instant>;
            let mut say = |p: &Progress| {
                if last.is_none_or(|t| t.elapsed().as_millis() >= 250) {
                    last = Some(std::time::Instant::now());
                    let mib = |b: u64| b as f64 / 1048576.0;
                    let _ = ptx.send(format!("Downloading add-ons: {} of {} files, {:.1} of {:.1} MiB", p.files_done, p.files_total, mib(p.done_bytes), mib(p.total_bytes)));
                }
            };
            let _ = tx.send(prepare(&root, &host, port, cache_mib, &flag, &mut say));
        })?;
        Ok(Self { rx, progress, stop, line: "Asking the server for add-ons...".into() })
    }

    /// The result, once.
    pub fn poll(&mut self) -> Option<Vec<String>> {
        if let Some(l) = self.progress.try_iter().last() {
            self.line = l;
        }
        match self.rx.try_recv() {
            Ok(v) => Some(v),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(vec!["Joining without add-ons: preparing them failed.".into()]),
        }
    }

    /// Join without waiting for the rest.
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sixm_assets::addons::sample_resource;
    use sixm_assets::{AssetFile, AssetKind, AssetManifest};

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
        let run = |stop: bool| prepare(&root, "127.0.0.1", s.addr.port(), None, &AtomicBool::new(stop), &mut |_| {});

        assert!(run(false)[0].contains("isn't in VODKA's mods folder"));
        assert!(!root.join("mods/sixm-cache").exists(), "nothing is downloaded that can't be used");
        std::fs::write(root.join("mods").join(LOADER_DLL), "MZ vicerpf_stream_files").unwrap();
        assert!(run(false)[0].contains("older than 0.2.5"));
        loader_file(&root);

        let said = run(false);
        assert_eq!(said[0], "Add-ons ready: 1 model.");
        assert!(said[1].starts_with("Conflicting add-ons: cars/stream/x/banshee.zft"), "{said:?}");
        assert!(said[2].starts_with("Add-ons left out: cars/stream/cut.zdr"), "{said:?}");
        assert_eq!(said[3], "Your own mods not used on this server: mine: banshee.zft");
        let placed = root.join("mods/loose/!sixm/stream/banshee.zft");
        assert_eq!(std::fs::read(&placed).unwrap(), car);

        assert!(run(true)[0].contains("stopped"));
        assert!(!placed.exists(), "a join without the add-ons starts clean");
        run(false);
        assert!(in_place(&root) && clear(&root).unwrap() && !in_place(&root) && !clear(&root).unwrap());
        assert_eq!(std::fs::read(root.join("mods/loose/mine/stream/Banshee.zft")).unwrap(), b"mine");

        run(false);
        let port = s.addr.port();
        drop(s);
        let said = prepare(&root, "127.0.0.1", port, None, &AtomicBool::new(false), &mut |_| {});
        assert!(said[0].starts_with("Joining without add-ons") && !in_place(&root), "{said:?}");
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
