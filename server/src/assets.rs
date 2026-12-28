//! SixM v0.4: delivering running resources' `files` and `stream/` folders to players over HTTP beside the
//! game port (`crates/sixm-assets`, docs/sixm/assets.md). No game protocol change: clients find the
//! asset server at the game address's port number over TCP.
//!
//! [`Assets::sync`] is called once per main-loop pass with the running resources. When that set changes, a
//! worker thread lists and hashes their files (hashing a large `stream/` folder takes a while, so the game
//! loop never waits for it) and publishes the new manifest. Lines for the log come back through
//! [`Assets::take_log`].

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::Arc;

use sixm_assets::{AssetServer, DigestMemo, Limits, ServeConfig};
use sixm_resources::Resource;

/// The asset server and its builder.
pub struct Assets {
    server: Arc<AssetServer>,
    jobs: mpsc::Sender<(PathBuf, Vec<Resource>)>,
    log: mpsc::Receiver<String>,
    /// The running resources last sent to the builder: (name, start number).
    sig: Vec<(String, u64)>,
}

impl Assets {
    /// Listens on `bind` (TCP; the game's own address and port number).
    pub fn start(bind: SocketAddr, cfg: ServeConfig, limits: Limits) -> std::io::Result<Self> {
        let server = Arc::new(sixm_assets::serve(bind, cfg)?);
        let (jobs, rx) = mpsc::channel::<(PathBuf, Vec<Resource>)>();
        let (log_tx, log) = mpsc::channel();
        let srv = server.clone();
        std::thread::Builder::new().name("sixm-assets-build".into()).spawn(move || {
            let mut memo = DigestMemo::default();
            while let Ok(mut job) = rx.recv() {
                // Only the newest set matters.
                while let Ok(newer) = rx.try_recv() {
                    job = newer;
                }
                let (root, resources) = job;
                let refs: Vec<&Resource> = resources.iter().collect();
                let (published, problems) = sixm_assets::build(&root, &refs, &limits, &mut memo);
                for p in &problems {
                    let _ = log_tx.send(format!("[{}] not delivered to players: {}: {}", p.resource, p.path, p.why));
                }
                let n = published.manifest.files.len();
                let bytes = published.manifest.unique_bytes();
                let id = sixm_assets::hex(&published.id);
                let addons = sixm_assets::addons::Plan::of(&published.manifest); // SixM v0.5
                srv.publish(published);
                let _ = log_tx.send(format!("assets: {n} files ({:.1} MiB) ready for players, manifest {}", bytes as f64 / 1048576.0, &id[..12]));
                if !addons.addons.is_empty() {
                    let from: Vec<&str> = sixm_assets::addons::resources(&addons).into_iter().collect();
                    let _ = log_tx.send(format!("add-ons: {} for the game to load, from {}", addons.summary(), from.join(", ")));
                }
                for (path, why) in &addons.skipped {
                    let _ = log_tx.send(format!("add-ons: players' games won't load {path}: {why}"));
                }
            }
        })?;
        Ok(Self { server, jobs, log, sig: Vec::new() })
    }

    /// SixM v0.5: signs what players' launchers ask for with the server's own key. Returns that key's fingerprint.
    pub fn sign_with(&self, id: revived_net::identity::Identity) -> String {
        let key = id.sign_assets(&[0; 32], &[0; 32]).0;
        self.server.sign_with(Box::new(move |nonce, digest| id.sign_assets(nonce, digest)));
        sixm_assets::fingerprint(&key)
    }

    pub fn addr(&self) -> SocketAddr {
        self.server.addr
    }

    /// SixM: download mirrors and trusted proxies (`crate::proxies`).
    pub fn set_mirrors(&self, rules: Vec<sixm_assets::mirrors::Rule>) {
        self.server.set_mirrors(rules);
    }

    pub fn set_access(&self, access: sixm_assets::Access) {
        self.server.set_access(access);
    }

    /// See [`AssetServer::take_proxy_trouble`].
    pub fn take_proxy_trouble(&self) -> Option<String> {
        self.server.take_proxy_trouble()
    }

    /// SixM v0.6: players' upload tickets and bodies (`crate::captures`).
    pub fn uploads(&self) -> std::sync::Arc<sixm_assets::Uploads> {
        self.server.uploads.clone()
    }

    /// SixM: `/info.json` and the others (info_pages.rs).
    pub fn pages(&self) -> &sixm_assets::pages::Pages {
        &self.server.pages
    }

    pub fn stats(&self) -> &sixm_assets::ServeStats {
        &self.server.stats
    }

    /// Tells the builder the running resources (in start order) when they changed.
    pub fn sync(&mut self, root: &std::path::Path, running: Vec<(Resource, u64)>) {
        let sig: Vec<(String, u64)> = running.iter().map(|(r, n)| (r.name.clone(), *n)).collect();
        if sig == self.sig {
            return;
        }
        self.sig = sig;
        let _ = self.jobs.send((root.to_path_buf(), running.into_iter().map(|(r, _)| r).collect()));
    }

    pub fn take_log(&mut self) -> Vec<String> {
        self.log.try_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn a_resource_start_publishes_its_files_for_players() {
        let base = std::env::temp_dir().join(format!("sixm-server-assets-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let root = base.join("resources");
        let r = root.join("hud");
        std::fs::create_dir_all(r.join("stream")).unwrap();
        std::fs::write(r.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nfile 'ui.html'\n").unwrap();
        std::fs::write(r.join("ui.html"), "<b>hud</b>").unwrap();
        std::fs::write(r.join("stream/a.bin"), "asset").unwrap();
        std::fs::write(r.join("stream/run.exe"), "MZ").unwrap();
        let found = sixm_resources::discover(&root);
        let hud = found.resources[0].clone();

        let mut a = Assets::start("127.0.0.1:0".parse().unwrap(), ServeConfig::default(), Limits::default()).unwrap();
        a.sync(&root, vec![(hud.clone(), 1)]);
        let mut log = Vec::new();
        let until = Instant::now() + Duration::from_secs(5);
        while !log.iter().any(|l: &String| l.starts_with("assets:")) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(10));
            log.extend(a.take_log());
        }
        assert!(log.iter().any(|l| l.starts_with("[hud] not delivered to players: stream/run.exe")), "{log:?}");
        assert!(log.iter().any(|l| l.starts_with("assets: 2 files")), "{log:?}");
        // The same set again does nothing.
        a.sync(&root, vec![(hud, 1)]);
        std::thread::sleep(Duration::from_millis(50));
        assert!(a.take_log().is_empty());

        let cache = sixm_assets::Cache::open(&base.join("cache"), 1 << 20).unwrap();
        cache.sync(&sixm_assets::HttpFetch::new(a.addr()), "t", &Default::default(), &mut |_| {}).unwrap();
        let files = cache.active("t").unwrap().files_of("hud");
        assert_eq!(std::fs::read(&files["ui.html"]).unwrap(), b"<b>hud</b>");
        assert_eq!(std::fs::read(&files["stream/a.bin"]).unwrap(), b"asset");
        let _ = std::fs::remove_dir_all(&base);
    }
}
