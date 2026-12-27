//! SixM v0.4 (protocol 6): the client side of resource delivery (docs/protocol.md "Client resources",
//! [`revived_proto::resource`]).
//!
//! [`ClientResources`] follows the server's announcements, asks for the blobs it doesn't hold (by digest),
//! checks every blob it gets against its digest, and says when a resource's scripts are all here and may
//! start ([`ResourceAction::Start`]) or must stop. Resources start in the order the server announced them:
//! one still downloading holds back the ones after it, as they may depend on it.
//!
//! Blobs are kept in memory for the resources the server lists now, and, with [`ClientResources::with_cache`],
//! in a folder (one file per digest, read back only if its contents still match its name), so a rejoin only
//! downloads what changed. No I/O happens without that folder.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;

use revived_proto::resource::{self, BlobAssembly, Digest, FileList, MAX_WANT};
use revived_proto::Event;

use crate::LinkEvent;

/// What the client's script runtime should do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResourceAction {
    /// Run these scripts (`(path, contents)`, in order) as resource `name`.
    Start {
        name: String,
        files: Vec<(String, Vec<u8>)>,
        /// The manifest's `export` lines.
        exports: Vec<String>,
        /// The manifest's `provide` lines: other names it answers to.
        provides: Vec<String>,
    },
    /// Stop resource `name` and drop all it made.
    Stop { name: String },
}

/// Counters for logs and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeliveryStats {
    /// Blobs that arrived whole and matched their digest.
    pub received: u64,
    /// Bytes of those.
    pub bytes: u64,
    /// Blobs found in the cache folder instead.
    pub from_cache: u64,
    /// Resources whose file list didn't make sense (they never start).
    pub bad_lists: u64,
}

#[derive(Debug)]
struct Pending {
    name: String,
    list: Digest,
    files: Option<FileList>,
    /// The list was refused: this resource never starts, and doesn't hold back the others.
    broken: bool,
}

/// The client's resource downloads.
#[derive(Debug, Default)]
pub struct ClientResources {
    cache_dir: Option<PathBuf>,
    blobs: HashMap<Digest, Vec<u8>>,
    pending: Vec<Pending>,
    /// Started resources and the digests they use.
    started: Vec<(String, Vec<Digest>)>,
    asked: BTreeSet<Digest>,
    to_ask: Vec<Digest>,
    assembly: BlobAssembly,
    /// Nothing starts for now ([`ClientResources::hold`]).
    held: bool,
    /// Another resource is announced next: none starts before all are known.
    more: bool,
    log: Vec<String>,
    pub stats: DeliveryStats,
}

impl ClientResources {
    pub fn new() -> Self {
        Self::default()
    }

    /// Also keeps blobs in `dir` (created when needed), so they survive the session and the game.
    pub fn with_cache(dir: PathBuf) -> Self {
        Self { cache_dir: Some(dir), ..Self::default() }
    }

    /// Lines worth logging since the last call.
    pub fn take_log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.log)
    }

    /// Resources started now, in start order.
    pub fn started(&self) -> Vec<&str> {
        self.started.iter().map(|(n, _)| n.as_str()).collect()
    }

    /// Resources announced and not started yet (downloading, or held back by one that is).
    pub fn waiting(&self) -> Vec<&str> {
        self.pending.iter().filter(|p| !p.broken).map(|p| p.name.as_str()).collect()
    }

    /// Feed it every [`LinkEvent`] in order. Returns what the script runtime should do, in order. Send what
    /// [`ClientResources::wants`] returns afterwards.
    pub fn on_link_event(&mut self, ev: &LinkEvent) -> Vec<ResourceAction> {
        let mut out = Vec::new();
        match ev {
            // A new session: the server announces everything again, and scripts start afresh.
            LinkEvent::Joined { .. } | LinkEvent::Closed(_) => {
                for (name, _) in self.started.drain(..).rev() {
                    out.push(ResourceAction::Stop { name });
                }
                self.pending.clear();
                self.more = false;
                self.asked.clear();
                self.to_ask.clear();
                self.assembly.reset();
                return out;
            }
            LinkEvent::Event(Event::ResourceStart { name, list, more, .. }) => {
                self.withdraw(name, &mut out);
                self.more = *more;
                self.pending.push(Pending { name: name.clone(), list: *list, files: None, broken: false });
            }
            LinkEvent::Event(Event::ResourceStop { name }) => self.withdraw(name, &mut out),
            LinkEvent::Event(Event::ResourceData { head, data }) => {
                let Some((d, blob)) = self.assembly.push(head.clone(), data.clone()) else { return out };
                self.stats.received += 1;
                self.stats.bytes += blob.len() as u64;
                self.asked.remove(&d);
                self.store(d, blob);
            }
            _ => return out,
        }
        self.progress(&mut out);
        out
    }

    /// Every resource the server has announced, started or not.
    pub fn announced(&self) -> impl Iterator<Item = &str> {
        self.started.iter().map(|(n, _)| n.as_str()).chain(self.pending.iter().map(|p| p.name.as_str()))
    }

    /// With `held`, resources are still downloaded but none starts, until it is called without: that starts those
    /// ready by then.
    pub fn hold(&mut self, held: bool) -> Vec<ResourceAction> {
        let mut out = Vec::new();
        self.held = held;
        if !held {
            self.progress(&mut out);
        }
        out
    }

    pub fn held(&self) -> bool {
        self.held
    }

    /// `ResourceWant` events for blobs still missing, to send to the server.
    pub fn wants(&mut self) -> Vec<Event> {
        let list = std::mem::take(&mut self.to_ask);
        list.chunks(MAX_WANT).map(|c| Event::ResourceWant { digests: c.to_vec() }).collect()
    }

    fn withdraw(&mut self, name: &str, out: &mut Vec<ResourceAction>) {
        self.pending.retain(|p| p.name != name);
        if let Some(i) = self.started.iter().position(|(n, _)| n == name) {
            self.started.remove(i);
            out.push(ResourceAction::Stop { name: name.to_string() });
        }
        // Blobs are forgotten by `progress`, after a restart's new announcement claimed them again.
    }

    fn store(&mut self, d: Digest, blob: Vec<u8>) {
        if let Some(dir) = &self.cache_dir {
            let path = dir.join(hex(&d));
            if !path.exists() {
                let tmp = dir.join(format!("{}.tmp", hex(&d)));
                let ok = std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&tmp, &blob)).and_then(|_| std::fs::rename(&tmp, &path));
                if let Err(e) = ok {
                    self.log.push(format!("resources: can't keep a downloaded file in {}: {e}", dir.display()));
                    let _ = std::fs::remove_file(&tmp);
                }
            }
        }
        self.blobs.insert(d, blob);
    }

    /// The blob, from memory or the cache folder.
    fn have(&mut self, d: &Digest) -> bool {
        if self.blobs.contains_key(d) {
            return true;
        }
        let Some(dir) = &self.cache_dir else { return false };
        match std::fs::read(dir.join(hex(d))) {
            Ok(b) if resource::digest(&b) == *d => {
                self.stats.from_cache += 1;
                self.blobs.insert(*d, b);
                true
            }
            _ => false,
        }
    }

    fn ask(&mut self, d: Digest) {
        if self.asked.insert(d) {
            self.to_ask.push(d);
        }
    }

    fn progress(&mut self, out: &mut Vec<ResourceAction>) {
        // Read the lists that are here, and ask for whatever is missing, for every waiting resource.
        for i in 0..self.pending.len() {
            if self.pending[i].broken {
                continue;
            }
            if self.pending[i].files.is_none() {
                let d = self.pending[i].list;
                if !self.have(&d) {
                    self.ask(d);
                    continue;
                }
                match FileList::decode(&self.blobs[&d]) {
                    Ok(l) => self.pending[i].files = Some(l),
                    Err(e) => {
                        self.stats.bad_lists += 1;
                        self.pending[i].broken = true;
                        self.log.push(format!("resources: {} can't run here: its file list is invalid ({e:?})", self.pending[i].name));
                        continue;
                    }
                }
            }
            let digests: Vec<Digest> = self.pending[i].files.as_ref().map(|l| l.files.iter().map(|f| f.digest).collect()).unwrap_or_default();
            for d in digests {
                if !self.have(&d) {
                    self.ask(d);
                }
            }
        }
        // Start from the front, in order, while everything is here.
        while let Some(p) = self.pending.first().filter(|_| !self.held && !self.more) {
            if p.broken {
                self.pending.remove(0);
                continue;
            }
            let Some(list) = &p.files else { break };
            if !list.files.iter().all(|f| self.blobs.contains_key(&f.digest)) {
                break;
            }
            let p = self.pending.remove(0);
            let list = p.files.expect("checked above");
            let files: Vec<(String, Vec<u8>)> = list.files.iter().map(|f| (f.path.clone(), self.blobs[&f.digest].clone())).collect();
            let mut used: Vec<Digest> = list.files.iter().map(|f| f.digest).collect();
            used.push(p.list);
            self.started.push((p.name.clone(), used));
            out.push(ResourceAction::Start { name: p.name, files, exports: list.exports, provides: list.provides });
        }
        self.forget_unused();
    }

    /// Drops blobs from memory that no announced resource uses (the cache folder keeps them).
    fn forget_unused(&mut self) {
        let mut keep: BTreeSet<Digest> = self.started.iter().flat_map(|(_, d)| d.iter().copied()).collect();
        for p in &self.pending {
            keep.insert(p.list);
            if let Some(l) = &p.files {
                keep.extend(l.files.iter().map(|f| f.digest));
            }
        }
        self.blobs.retain(|d, _| keep.contains(d));
    }
}

fn hex(d: &Digest) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use revived_proto::resource::split;

    fn start(name: &str, files: &[(&str, &str)]) -> (Event, Vec<u8>, Vec<(String, Vec<u8>)>) {
        let files: Vec<(String, Vec<u8>)> = files.iter().map(|(p, b)| (p.to_string(), b.as_bytes().to_vec())).collect();
        let list = FileList::of(&files).encode();
        (Event::ResourceStart { name: name.into(), list: resource::digest(&list), size: list.len() as u32, more: false }, list, files)
    }

    fn feed(c: &mut ClientResources, blob: &[u8]) -> Vec<ResourceAction> {
        let mut out = Vec::new();
        for ev in split(blob) {
            out.extend(c.on_link_event(&LinkEvent::Event(ev)));
        }
        out
    }

    fn wanted(c: &mut ClientResources) -> Vec<Digest> {
        c.wants().into_iter().flat_map(|e| match e {
            Event::ResourceWant { digests } => digests,
            _ => panic!(),
        }).collect()
    }

    #[test]
    fn nothing_starts_until_every_resource_is_announced() {
        let mut c = ClientResources::new();
        let (a, alist, afiles) = start("a", &[("a.lua", "print('a')")]);
        let Event::ResourceStart { name, list, size, .. } = a else { panic!() };
        c.on_link_event(&LinkEvent::Event(Event::ResourceStart { name, list, size, more: true }));
        assert!(feed(&mut c, &alist).is_empty() && feed(&mut c, &afiles[0].1).is_empty());
        let (b, ..) = start("b", &[("b.lua", "print('b')")]);
        let out = c.on_link_event(&LinkEvent::Event(b));
        assert!(matches!(&out[..], [ResourceAction::Start { name, .. }] if name == "a"), "{out:?}");
        assert_eq!(c.announced().collect::<Vec<_>>(), ["a", "b"]);
    }

    #[test]
    fn held_resources_download_and_start_together_later() {
        let mut c = ClientResources::new();
        assert!(c.hold(true).is_empty());
        let (a, list, files) = start("a", &[("a.lua", "print('a')")]);
        assert!(c.on_link_event(&LinkEvent::Event(a)).is_empty());
        assert_eq!(c.announced().collect::<Vec<_>>(), ["a"]);
        assert!(feed(&mut c, &list).is_empty() && feed(&mut c, &files[0].1).is_empty());
        assert_eq!((c.waiting(), c.started()), (vec!["a"], vec![]));
        assert_eq!(c.hold(false), vec![ResourceAction::Start { name: "a".into(), files, exports: vec![], provides: vec![] }]);
        assert!(c.hold(true).is_empty() && c.hold(false).is_empty());
        // A stop isn't held.
        c.hold(true);
        assert_eq!(c.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: "a".into() })).len(), 1);
    }

    #[test]
    fn downloads_in_order_and_holds_back_later_resources() {
        let mut c = ClientResources::new();
        let (a, alist, afiles) = start("a", &[("shared.lua", "x = 1"), ("client.lua", "print(x)")]);
        let (b, blist, bfiles) = start("b", &[("b.lua", "print('b')")]);
        assert!(c.on_link_event(&LinkEvent::Event(a)).is_empty());
        assert!(c.on_link_event(&LinkEvent::Event(b)).is_empty());
        assert_eq!(wanted(&mut c), vec![resource::digest(&alist), resource::digest(&blist)]);
        // b's list and file arrive first: b waits for a.
        assert!(feed(&mut c, &blist).is_empty());
        assert_eq!(wanted(&mut c), vec![resource::digest(&bfiles[0].1)]);
        assert!(feed(&mut c, &bfiles[0].1).is_empty());
        assert_eq!(c.waiting(), vec!["a", "b"]);
        assert!(feed(&mut c, &alist).is_empty());
        assert_eq!(wanted(&mut c).len(), 2);
        assert!(feed(&mut c, &afiles[0].1).is_empty());
        let out = feed(&mut c, &afiles[1].1);
        assert_eq!(out, vec![ResourceAction::Start { name: "a".into(), files: afiles, exports: vec![], provides: vec![] }, ResourceAction::Start { name: "b".into(), files: bfiles, exports: vec![], provides: vec![] }]);
        assert_eq!(c.started(), vec!["a", "b"]);
        // A stop, a restart (announced again), and a new session stopping everything.
        assert_eq!(c.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: "b".into() })), vec![ResourceAction::Stop { name: "b".into() }]);
        let (a2, ..) = start("a", &[("shared.lua", "x = 1"), ("client.lua", "print(x)")]);
        let out = c.on_link_event(&LinkEvent::Event(a2));
        assert_eq!(out.len(), 2, "{out:?}");
        assert_eq!(out[0], ResourceAction::Stop { name: "a".into() });
        assert!(matches!(&out[1], ResourceAction::Start { name, .. } if name == "a"));
        assert!(wanted(&mut c).is_empty(), "same files: nothing downloads again");
        let out = c.on_link_event(&LinkEvent::Joined { player_id: 1, players: vec![] });
        assert_eq!(out, vec![ResourceAction::Stop { name: "a".into() }]);
    }

    #[test]
    fn bad_lists_and_tampered_blobs_never_start() {
        let mut c = ClientResources::new();
        // A list naming a path outside the resource (written by hand: FileList::encode doesn't check).
        let mut w = revived_proto::Writer::default();
        w.u16(1);
        w.str("../evil.lua", 255);
        w.u32(1);
        w.bytes(&[0; 32]);
        let list = w.buf;
        c.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: "evil".into(), list: resource::digest(&list), size: list.len() as u32, more: false }));
        let (ok, oklist, okfiles) = start("ok", &[("a.lua", "print(1)")]);
        c.on_link_event(&LinkEvent::Event(ok));
        assert!(feed(&mut c, &list).is_empty());
        assert_eq!(c.stats.bad_lists, 1);
        feed(&mut c, &oklist);
        // A blob that doesn't match its digest is dropped.
        let mut chunks = split(&okfiles[0].1);
        if let Event::ResourceData { data, .. } = &mut chunks[0] {
            data[0] ^= 1;
        }
        for ev in chunks {
            assert!(c.on_link_event(&LinkEvent::Event(ev)).is_empty());
        }
        let out = feed(&mut c, &okfiles[0].1);
        assert_eq!(out, vec![ResourceAction::Start { name: "ok".into(), files: okfiles, exports: vec![], provides: vec![] }]);
    }

    #[test]
    fn the_cache_folder_skips_downloads_on_the_next_session() {
        let dir = std::env::temp_dir().join(format!("sixm-res-cache-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (a, alist, afiles) = start("a", &[("a.lua", "print(1)")]);
        let mut c = ClientResources::with_cache(dir.clone());
        c.on_link_event(&LinkEvent::Event(a.clone()));
        let _ = wanted(&mut c);
        feed(&mut c, &alist);
        let _ = wanted(&mut c);
        assert_eq!(feed(&mut c, &afiles[0].1).len(), 1);
        // A fresh client (a restarted game) finds both blobs in the folder.
        let mut c = ClientResources::with_cache(dir.clone());
        let out = c.on_link_event(&LinkEvent::Event(a));
        assert_eq!(out, vec![ResourceAction::Start { name: "a".into(), files: afiles, exports: vec![], provides: vec![] }]);
        assert!(wanted(&mut c).is_empty());
        assert_eq!(c.stats.from_cache, 2);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
