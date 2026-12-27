//! SixM v0.4 (protocol 6): sending resources' client scripts to players (docs/protocol.md "Client resources",
//! `revived_proto::resource`).
//!
//! The script host tells the server which running resources have client or shared scripts
//! ([`Server::set_client_resources`], in start order). The server announces them to every player
//! (`ResourceStart`), on joins and new sessions too, and withdraws stopped ones (`ResourceStop`). A player
//! asks for the blobs it doesn't hold by digest (`ResourceWant`); only digests of the current set are
//! served. Each player's wanted blobs go into its connection's bulk lane as that has room, so chat, script events
//! and the join backlog never wait for a large download.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use revived_net::proto::resource::{self, DataHead, Digest, FileList, DATA_CHUNK, MAX_BLOB, MAX_RESOURCE_BYTES};
use revived_net::proto::Event;
use revived_net::Connection;

use crate::Server;

/// Most blobs one player may have waiting; further wants are ignored (and counted).
pub const MAX_WANTED: usize = 1024;

/// One resource's client files, as the host read them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientResource {
    pub name: String,
    /// Changes on every start of the resource (a restart is announced again even with the same files).
    pub epoch: u64,
    /// `(path, contents)`: shared scripts, then client scripts, in manifest order.
    pub files: Vec<(String, Arc<[u8]>)>,
    /// The manifest's `export` lines.
    pub exports: Vec<String>,
    /// The manifest's `provide` lines.
    pub provides: Vec<String>,
}

/// What a resource can't be sent for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unsendable {
    BadName,
    BadPath(String),
    TooManyFiles(usize),
    FileTooLarge(String, usize),
    TooLarge(usize),
}

impl std::fmt::Display for Unsendable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unsendable::BadName => write!(f, "its name can't be sent to players (at most {} bytes, no slashes)", resource::MAX_RESOURCE_NAME),
            Unsendable::BadPath(p) => write!(f, "{p}: client file paths must be relative, without `..`, at most {} bytes", resource::MAX_FILE_PATH),
            Unsendable::TooManyFiles(n) => write!(f, "{n} client files; at most {} are sent", resource::MAX_FILES),
            Unsendable::FileTooLarge(p, n) => write!(f, "{p} takes {n} bytes; a client file may take {MAX_BLOB}"),
            Unsendable::TooLarge(n) => write!(f, "its client files take {n} bytes; at most {MAX_RESOURCE_BYTES} are sent"),
        }
    }
}

impl ClientResource {
    /// Whether players can be sent this resource.
    pub fn check(&self) -> Result<(), Unsendable> {
        if !resource::valid_resource_name(&self.name) {
            return Err(Unsendable::BadName);
        }
        if self.files.len() > resource::MAX_FILES {
            return Err(Unsendable::TooManyFiles(self.files.len()));
        }
        let mut total = 0;
        for (p, b) in &self.files {
            if !resource::valid_file_path(p) {
                return Err(Unsendable::BadPath(p.clone()));
            }
            if b.len() > MAX_BLOB {
                return Err(Unsendable::FileTooLarge(p.clone(), b.len()));
            }
            total += b.len();
        }
        if total > MAX_RESOURCE_BYTES {
            return Err(Unsendable::TooLarge(total));
        }
        Ok(())
    }
}

/// The client resources players are told about, shared by every world.
#[derive(Clone, Debug, Default)]
pub struct ClientFiles {
    /// `(name, epoch, list digest, list size)` in start order.
    announced: Vec<(String, u64, Digest, u32)>,
    blobs: HashMap<Digest, Arc<[u8]>>,
}

impl ClientFiles {
    fn build(list: &[ClientResource]) -> Self {
        let mut out = ClientFiles::default();
        for r in list {
            let fl = FileList::of(&r.files).with_exports(r.exports.clone()).with_provides(r.provides.clone()).encode();
            let d = resource::digest(&fl);
            out.announced.push((r.name.clone(), r.epoch, d, fl.len() as u32));
            out.blobs.insert(d, fl.into());
            for (_, b) in &r.files {
                out.blobs.entry(resource::digest(b)).or_insert_with(|| b.clone());
            }
        }
        out
    }

    /// Resource names in the order players start them.
    pub fn names(&self) -> Vec<&str> {
        self.announced.iter().map(|(n, ..)| n.as_str()).collect()
    }

    /// Queues the announcement of every resource on a new session.
    pub(crate) fn announce(&self, conn: &mut Connection) {
        for (i, (name, _, list, size)) in self.announced.iter().enumerate() {
            conn.send_event(Event::ResourceStart { name: name.clone(), list: *list, size: *size, more: i + 1 < self.announced.len() });
        }
    }
}

/// One player's blobs on the way out.
#[derive(Debug, Default)]
pub struct Outgoing {
    queue: VecDeque<Digest>,
    /// The blob being sent and how much of it went.
    sending: Option<(Arc<[u8]>, usize)>,
}

impl Outgoing {
    /// A new session: nothing half-sent survives.
    pub fn reset(&mut self) {
        self.queue.clear();
        self.sending = None;
    }

    pub fn is_idle(&self) -> bool {
        self.queue.is_empty() && self.sending.is_none()
    }

    /// The next chunk to send, if any.
    pub(crate) fn next(&mut self, files: &ClientFiles, stats: &mut DeliveryStats) -> Option<Event> {
        loop {
            if let Some((blob, sent)) = &mut self.sending {
                if *sent == 0 {
                    let n = blob.len().min(DATA_CHUNK);
                    let ev = Event::ResourceData {
                        head: DataHead::First { digest: resource::digest(blob), size: blob.len() as u32 },
                        data: blob[..n].to_vec(),
                    };
                    *sent = n.max(1);
                    stats.bytes += n as u64;
                    if n >= blob.len() {
                        self.sending = None;
                        stats.blobs += 1;
                    }
                    return Some(ev);
                }
                let end = (*sent + DATA_CHUNK).min(blob.len());
                let ev = Event::ResourceData { head: DataHead::More, data: blob[*sent..end].to_vec() };
                stats.bytes += (end - *sent) as u64;
                *sent = end;
                if end >= blob.len() {
                    self.sending = None;
                    stats.blobs += 1;
                }
                return Some(ev);
            }
            let d = self.queue.pop_front()?;
            // A blob withdrawn since it was asked for (its resource stopped) is skipped.
            if let Some(b) = files.blobs.get(&d) {
                self.sending = Some((b.clone(), 0));
            }
        }
    }
}

/// Counters for logs and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DeliveryStats {
    /// Whole blobs sent (one per recipient).
    pub blobs: u64,
    pub bytes: u64,
    /// Wants for digests the server doesn't offer, or past [`MAX_WANTED`].
    pub refused_wants: u64,
}

impl DeliveryStats {
    fn add(&mut self, o: &DeliveryStats) {
        self.blobs += o.blobs;
        self.bytes += o.bytes;
        self.refused_wants += o.refused_wants;
    }
}

impl Server {
    /// The running resources players should run client scripts of, in start order. Players are told what
    /// started (new names, restarts) and what stopped. Resources that can't be sent are left out and returned
    /// with the reason.
    pub fn set_client_resources(&mut self, list: Vec<ClientResource>) -> Vec<(String, Unsendable)> {
        let mut bad = Vec::new();
        let list: Vec<ClientResource> = list
            .into_iter()
            .filter(|r| match r.check() {
                Ok(()) => true,
                Err(e) => {
                    bad.push((r.name.clone(), e));
                    false
                }
            })
            .collect();
        let new = Arc::new(ClientFiles::build(&list));
        let old = self.client_files.clone();
        let key = |a: &(String, u64, Digest, u32)| (a.0.clone(), a.1);
        let mut events = Vec::new();
        for a in &old.announced {
            if !new.announced.iter().any(|b| key(a) == key(b)) {
                events.push(Event::ResourceStop { name: a.0.clone() });
            }
        }
        let fresh: Vec<_> = new.announced.iter().filter(|b| !old.announced.iter().any(|a| key(a) == key(b))).collect();
        for (i, b) in fresh.iter().enumerate() {
            events.push(Event::ResourceStart { name: b.0.clone(), list: b.2, size: b.3, more: i + 1 < fresh.len() });
        }
        self.apply_client_files(&new, &events);
        let buckets: Vec<u8> = self.buckets.keys().copied().collect();
        for b in buckets {
            if let Some(w) = self.buckets.get_mut(&b) {
                w.apply_client_files(&new, &events);
            }
        }
        bad
    }

    fn apply_client_files(&mut self, files: &Arc<ClientFiles>, events: &[Event]) {
        self.client_files = files.clone();
        for p in self.players.values_mut() {
            for e in events {
                p.conn.send_event(e.clone());
            }
        }
    }

    /// The client resources players are told about now.
    pub fn client_resources(&self) -> &ClientFiles {
        &self.client_files
    }

    /// A `ResourceWant` from player `id` (handle_local).
    pub(crate) fn resource_want(&mut self, id: u8, digests: Vec<Digest>) {
        let files = self.client_files.clone();
        let Some(p) = self.players.get_mut(&id) else { return };
        for d in digests {
            if !files.blobs.contains_key(&d) || p.delivery.queue.len() >= MAX_WANTED || p.delivery.queue.contains(&d) {
                self.delivery_stats.refused_wants += 1;
                continue;
            }
            p.delivery.queue.push_back(d);
        }
    }

    /// Delivery counters over every world.
    pub fn delivery_stats(&self) -> DeliveryStats {
        let mut s = self.delivery_stats;
        for w in self.buckets.values() {
            s.add(&w.delivery_stats);
        }
        s
    }
}
