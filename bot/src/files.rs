//! SixM v0.4: the resources' own files (`files` in the manifest) for `--client-scripts`, fetched over HTTP as a game
//! does, so `LoadResourceFile` finds them. Client scripts wait until they are here.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};

use sixm_assets::{ActiveSet, Cache, HttpFetch, SyncOptions};
use sixm_lua_client::{ClientScripts, FileSource};

const CACHE: u64 = 4 << 30;

pub struct Files {
    dir: PathBuf,
    /// The folder is ours alone, for this run.
    temporary: bool,
    server: SocketAddr,
    tx: Sender<Result<ActiveSet, String>>,
    rx: Receiver<Result<ActiveSet, String>>,
    given: Vec<String>,
}

impl Files {
    /// Kept in `cache` if there is one.
    pub fn new(cache: Option<&Path>, server: SocketAddr) -> Self {
        let temporary = cache.is_none();
        let dir = cache.map_or_else(|| std::env::temp_dir().join(format!("sixm-bot-files-{}", std::process::id())), |c| c.join("files"));
        let (tx, rx) = channel();
        Self { dir, temporary, server, tx, rx, given: Vec::new() }
    }

    /// Connected to the server with this key: fetches on a thread of its own, and scripts wait.
    pub fn fetch(&self, key: [u8; 32], files: &str, scripts: &mut ClientScripts) {
        scripts.files_coming(true);
        let (tx, dir, server, files) = (self.tx.clone(), self.dir.clone(), self.server, files.to_string());
        std::thread::spawn(move || {
            let get = || {
                let cache = Cache::open(&dir, CACHE).map_err(|e| e.to_string())?;
                let slot = sixm_assets::cache::server_key(&server);
                let from = HttpFetch::signed_by(server, key).files_at(&files)?;
                let synced = cache.sync(&from, &slot, &SyncOptions::default(), &mut |_| {}).map_err(|e| e.to_string());
                from.mirrors.take_notes().into_iter().for_each(|l| println!("files: {l}"));
                println!("files: {} bytes downloaded, {} of them from mirrors", synced?.downloaded_bytes, from.mirrors.bytes());
                cache.active(&slot).ok_or_else(|| "no files".to_string())
            };
            let _ = tx.send(get());
        });
    }

    /// Gives scripts what has arrived. Returns a line for the log.
    pub fn poll(&mut self, scripts: &mut ClientScripts) -> Option<String> {
        let got = self.rx.try_recv().ok()?;
        let line = match got {
            Ok(set) => {
                for name in self.given.drain(..) {
                    scripts.engine().set_file_source(&name, None);
                }
                self.given = set.resources();
                for name in &self.given {
                    scripts.engine().set_file_source(name, Some(FileSource::Files(set.files_of(name))));
                }
                format!("client scripts: files of {} resources are here", self.given.len())
            }
            Err(e) => format!("client scripts: can't get the resources' files ({e}); starting without them"),
        };
        scripts.files_coming(false);
        Some(line)
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        if self.temporary {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }
}
