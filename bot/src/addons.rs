//! SixM v0.5: `--addons DIR`: the bot gets the server's add-on vehicles, maps and clothing as a player's launcher and
//! game do (docs/sixm/addons.md), with DIR as its mods folder. It puts them in place before it joins, looks for changes
//! while it plays and takes them out when it leaves. No game reads them.

use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use sixm_assets::addons::{status, Marker, Plan, Staging, Status};
use sixm_assets::cache::server_key;
use sixm_assets::{Cache, HttpFetch, SyncOptions};

const CACHE: u64 = 4 << 30;

pub struct Addons {
    staging: Staging,
    cache: Cache,
    from: HttpFetch,
    server: SocketAddr,
    at_start: Option<Marker>,
    last: Option<Status>,
}

impl Addons {
    /// Downloads and places the server's add-ons. Returns what happened, for the log.
    pub fn join(mods: &Path, server: SocketAddr) -> Result<(Self, Vec<String>), String> {
        let staging = Staging::new(mods);
        let cache = Cache::open(&staging.cache_dir(), CACHE).map_err(|e| e.to_string())?;
        // As the launcher: only what the key the server proves signed counts, and its mirrors.
        let from = match revived_net::secure::ask_key(server, None, Duration::from_secs(2)) {
            Ok(Some((key, files))) => HttpFetch::signed_by(server, key).files_at(&files)?,
            _ => HttpFetch::new(server),
        };
        let mut a = Self { staging, cache, from, server, at_start: None, last: None };
        let mut out = Vec::new();
        let key = server_key(&server);
        let r = a.cache.sync(&a.from, &key, &SyncOptions::default(), &mut |_| {}).map_err(|e| e.to_string())?;
        match a.from.signed_manifest() {
            Ok((_, k)) => out.push(format!("add-ons: signed by server key {}", sixm_assets::fingerprint(&k))),
            Err(e) => out.push(format!("add-ons: a launcher would not load these: {e}")),
        }
        let set = a.cache.active(&key).ok_or("no active set")?;
        let done = a.staging.stage(&set, &key).map_err(|e| e.to_string())?;
        out.push(format!("add-ons: placed {} files ({}), {} bytes downloaded", done.plan.addons.len(), done.plan.summary(), r.downloaded_bytes));
        out.extend(done.plan.conflicts.iter().map(|c| format!("add-ons: conflict: {c}")));
        out.extend(done.plan.skipped.iter().map(|(p, why)| format!("add-ons: left out {p}: {why}")));
        a.at_start = a.staging.staged();
        a.last = Some(status(&Plan::of(&set.manifest), a.at_start.as_ref(), &[]));
        Ok((a, out))
    }

    /// Asks the server again; a line when its add-ons are no longer the ones in place, or are again.
    fn check(&mut self) -> Option<String> {
        let key = server_key(&self.server);
        self.cache.sync(&HttpFetch { timeout: Duration::from_secs(2), ..self.from.clone() }, &key, &SyncOptions::default(), &mut |_| {}).ok()?;
        let s = status(&Plan::of(&self.cache.active(&key)?.manifest), self.at_start.as_ref(), &[]);
        if self.last.as_ref() == Some(&s) {
            return None;
        }
        let line = match s {
            Status::Different { .. } | Status::NotLoaded { .. } => "add-ons: the server's have changed; a game would need a restart",
            Status::Loaded { .. } | Status::None => "add-ons: the server's are the ones in place",
        };
        self.last = Some(s);
        Some(line.into())
    }

    /// Checks every 2 s on a thread of its own until `stop` is dropped, then takes the add-ons out.
    pub fn watch(mut self, log: impl Fn(String) + Send + 'static) -> Watching {
        let (stop, stopped) = std::sync::mpsc::channel::<()>();
        let thread = std::thread::spawn(move || {
            while stopped.recv_timeout(Duration::from_secs(2)) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
                if let Some(l) = self.check() {
                    log(l);
                }
            }
            log(match self.staging.clear() {
                Ok(true) => "add-ons: taken out".into(),
                Ok(false) => "add-ons: none to take out".into(),
                Err(e) => format!("add-ons: can't take them out: {e}"),
            });
        });
        Watching { stop: Some(stop), thread: Some(thread) }
    }
}

/// The add-ons are taken out when this is dropped, on every way out of the bot.
pub struct Watching {
    stop: Option<std::sync::mpsc::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Watching {
    fn drop(&mut self) {
        self.stop.take();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
