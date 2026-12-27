//! SixM v0.4 (protocol 6): sending resources' client scripts to players (docs/protocol.md "Client resources").
//!
//! FiveM's public documentation describes clients downloading the client files of the server's resources
//! and caching them by content; this is SixM's own form of that over the game connection.
//!
//! - The server announces each resource that has client scripts with [`Event::ResourceStart`]: its name and the
//!   SHA-256 digest and size of its *file list* ([`FileList`]: path, size and digest of every client and shared
//!   script, in the order they run). Announcements come in start order; [`Event::ResourceStop`] withdraws one.
//! - The client asks for whatever it doesn't already hold, by digest ([`Event::ResourceWant`]): first the list,
//!   then the files the list names. Anything it held before (same digest) is never sent again.
//! - The server sends each wanted blob as consecutive [`Event::ResourceData`] chunks: the first names the
//!   digest and size, the rest carry only bytes ([`DataHead`]). Reliable delivery keeps them in order, and the
//!   client checks the digest of every whole blob before it uses it.

use crate::codec::{Error, Reader, Result, Writer};
use crate::Event;

/// Longest resource name, in bytes.
pub const MAX_RESOURCE_NAME: usize = 64;
/// Longest script path inside a resource, in bytes.
pub const MAX_FILE_PATH: usize = 200;
/// Most files one resource's list may name.
pub const MAX_FILES: usize = 256;
/// Largest blob (one file, or a file list).
pub const MAX_BLOB: usize = 4 * 1024 * 1024;
/// Largest total of one resource's client files.
pub const MAX_RESOURCE_BYTES: usize = 16 * 1024 * 1024;
/// Most digests one [`Event::ResourceWant`] carries.
pub const MAX_WANT: usize = 16;
/// Most bytes one [`Event::ResourceData`] chunk carries.
pub const DATA_CHUNK: usize = crate::bulk::BULK_CHUNK;

pub type Digest = [u8; 32];

/// SHA-256 of `data`, the name every blob goes by.
pub fn digest(data: &[u8]) -> Digest {
    use sha2::{Digest as _, Sha256};
    Sha256::digest(data).into()
}

/// Short hex of a digest, for logs.
pub fn short(d: &Digest) -> String {
    d[..6].iter().map(|b| format!("{b:02x}")).collect()
}

/// A resource name a client accepts: like the server's, non-empty, no path separators or control characters.
pub fn valid_resource_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_RESOURCE_NAME
        && !name.chars().any(|c| c.is_control() || c == '/' || c == '\\')
        && name != "."
        && name != ".."
}

/// A path a client accepts in a file list: relative, `/`-separated, no `..`, no control characters.
pub fn valid_file_path(path: &str) -> bool {
    !path.is_empty()
        && path.len() <= MAX_FILE_PATH
        && !path.starts_with('/')
        && !path.contains('\\')
        && !path.contains(':')
        && !path.chars().any(char::is_control)
        && path.split('/').all(|p| !p.is_empty() && p != "." && p != "..")
}

/// Most exports a list names, and the longest name in bytes.
pub const MAX_EXPORTS: usize = 256;
pub const MAX_EXPORT_NAME: usize = 128;
/// Most names a resource stands in for (`provide`).
pub const MAX_PROVIDES: usize = 32;

/// One file of a resource's list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub path: String,
    pub size: u32,
    pub digest: Digest,
}

/// The client files of one resource, in the order they run (shared scripts first).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileList {
    pub files: Vec<FileEntry>,
    /// SixM v0.4 (protocol 33): the manifest's `export` lines, global functions other resources may call.
    pub exports: Vec<String>,
    /// SixM v0.4 (protocol 34): the manifest's `provide` lines, other resource names it answers to.
    pub provides: Vec<String>,
}

impl FileList {
    /// The list for these files (path, contents).
    pub fn of<B: AsRef<[u8]>>(files: &[(String, B)]) -> Self {
        Self {
            files: files
                .iter()
                .map(|(p, b)| (p, b.as_ref()))
                .map(|(p, b)| FileEntry { path: p.clone(), size: b.len() as u32, digest: digest(b) })
                .collect(),
            exports: Vec::new(),
            provides: Vec::new(),
        }
    }

    pub fn with_exports(mut self, exports: Vec<String>) -> Self {
        self.exports = exports;
        self
    }

    pub fn with_provides(mut self, provides: Vec<String>) -> Self {
        self.provides = provides;
        self
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::default();
        w.u16(self.files.len() as u16);
        for f in &self.files {
            w.str(&f.path, MAX_FILE_PATH);
            w.u32(f.size);
            w.bytes(&f.digest);
        }
        let n = self.exports.len().min(MAX_EXPORTS);
        w.u16(n as u16);
        for e in &self.exports[..n] {
            w.str(e, MAX_EXPORT_NAME);
        }
        let n = self.provides.len().min(MAX_PROVIDES);
        w.u8(n as u8);
        for p in &self.provides[..n] {
            w.str(p, MAX_RESOURCE_NAME);
        }
        w.buf
    }

    /// Reads a list, refusing bad paths, too many files, oversized files or totals.
    pub fn decode(buf: &[u8]) -> Result<Self> {
        let mut r = Reader::new(buf);
        let n = r.u16()? as usize;
        if n > MAX_FILES {
            return Err(Error::BadValue("too many files in a resource"));
        }
        let mut files = Vec::with_capacity(n);
        let mut total = 0usize;
        for _ in 0..n {
            let path = r.str(MAX_FILE_PATH)?;
            if !valid_file_path(&path) {
                return Err(Error::BadValue("file path"));
            }
            let size = r.u32()?;
            if size as usize > MAX_BLOB {
                return Err(Error::BadValue("file too large"));
            }
            total += size as usize;
            if total > MAX_RESOURCE_BYTES {
                return Err(Error::BadValue("resource too large"));
            }
            files.push(FileEntry { path, size, digest: r.array()? });
        }
        let n = r.u16()? as usize;
        if n > MAX_EXPORTS {
            return Err(Error::BadValue("too many exports in a resource"));
        }
        let mut exports = Vec::with_capacity(n);
        for _ in 0..n {
            let name = r.str(MAX_EXPORT_NAME)?;
            if name.is_empty() || name.chars().any(char::is_control) {
                return Err(Error::BadValue("export name"));
            }
            exports.push(name);
        }
        let n = r.u8()? as usize;
        if n > MAX_PROVIDES {
            return Err(Error::BadValue("too many provided names in a resource"));
        }
        let provides = (0..n).map(|_| self::name(&mut r)).collect::<Result<_>>()?;
        if r.remaining() != 0 {
            return Err(Error::BadValue("bytes after a file list"));
        }
        Ok(Self { files, exports, provides })
    }
}

/// One chunk of a blob, as it travels in [`Event::ResourceData`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DataHead {
    /// The first chunk: the blob's digest and whole size.
    First { digest: Digest, size: u32 },
    /// A later chunk of the blob whose first chunk came last.
    More,
}

pub(crate) fn encode(ev: &Event, w: &mut Writer) {
    match ev {
        Event::ResourceStart { name, list, size, more } => {
            w.str(name, MAX_RESOURCE_NAME);
            w.bytes(list);
            w.u32(*size);
            w.u8(u8::from(*more));
        }
        Event::ResourceStop { name } => w.str(name, MAX_RESOURCE_NAME),
        Event::ResourceWant { digests } => {
            let n = digests.len().min(MAX_WANT);
            w.u8(n as u8);
            for d in &digests[..n] {
                w.bytes(d);
            }
        }
        Event::ResourceData { head, data } => {
            match head {
                DataHead::First { digest, size } => {
                    w.u8(0);
                    w.bytes(digest);
                    w.u32(*size);
                }
                DataHead::More => w.u8(1),
            }
            let n = data.len().min(DATA_CHUNK);
            w.u16(n as u16);
            w.bytes(&data[..n]);
        }
        _ => unreachable!("not a resource event"),
    }
}

fn name(r: &mut Reader) -> Result<String> {
    let name = r.str(MAX_RESOURCE_NAME)?;
    if !valid_resource_name(&name) {
        return Err(Error::BadValue("resource name"));
    }
    Ok(name)
}

pub(crate) fn decode(kind: u8, r: &mut Reader) -> Result<Event> {
    Ok(match kind {
        34 => {
            let name = name(r)?;
            let list = r.array()?;
            let size = r.u32()?;
            if size as usize > MAX_BLOB {
                return Err(Error::BadValue("file list too large"));
            }
            let more = match r.u8()? {
                0 => false,
                1 => true,
                _ => return Err(Error::BadValue("resource more")),
            };
            Event::ResourceStart { name, list, size, more }
        }
        35 => Event::ResourceStop { name: name(r)? },
        36 => {
            let n = r.u8()? as usize;
            if n == 0 || n > MAX_WANT {
                return Err(Error::BadValue("resource want count"));
            }
            let mut digests = Vec::with_capacity(n);
            for _ in 0..n {
                digests.push(r.array()?);
            }
            Event::ResourceWant { digests }
        }
        37 => {
            let head = match r.u8()? {
                0 => {
                    let digest = r.array()?;
                    let size = r.u32()?;
                    if size as usize > MAX_BLOB {
                        return Err(Error::BadValue("resource blob too large"));
                    }
                    DataHead::First { digest, size }
                }
                1 => DataHead::More,
                _ => return Err(Error::BadValue("resource chunk kind")),
            };
            let n = r.u16()? as usize;
            if n > DATA_CHUNK {
                return Err(Error::BadValue("resource chunk too long"));
            }
            let data = r.take(n)?.to_vec();
            if let DataHead::First { size, .. } = &head {
                if n > *size as usize {
                    return Err(Error::BadValue("resource chunk past its size"));
                }
            }
            Event::ResourceData { head, data }
        }
        _ => unreachable!("not a resource event"),
    })
}

/// The chunks that carry `blob`, in order. An empty blob is one chunk.
pub fn split(blob: &[u8]) -> Vec<Event> {
    let d = digest(blob);
    let mut chunks = blob.chunks(DATA_CHUNK);
    let first = chunks.next().unwrap_or(&[]);
    let mut out = vec![Event::ResourceData { head: DataHead::First { digest: d, size: blob.len() as u32 }, data: first.to_vec() }];
    out.extend(chunks.map(|c| Event::ResourceData { head: DataHead::More, data: c.to_vec() }));
    out
}

/// Joins [`Event::ResourceData`] chunks back into blobs and checks their digests.
#[derive(Debug, Default)]
pub struct BlobAssembly {
    partial: Option<(Digest, usize, Vec<u8>)>,
    /// Chunks that made no sense, or whole blobs whose digest didn't match. Their blob is dropped.
    pub broken: u64,
}

impl BlobAssembly {
    /// Takes in one chunk. Returns `(digest, blob)` once a whole blob is in and matches its digest.
    pub fn push(&mut self, head: DataHead, data: Vec<u8>) -> Option<(Digest, Vec<u8>)> {
        match head {
            DataHead::First { digest, size } => {
                if self.partial.take().is_some() {
                    self.broken += 1;
                }
                let size = size as usize;
                if data.len() > size || size > MAX_BLOB {
                    self.broken += 1;
                    return None;
                }
                let mut buf = Vec::with_capacity(size.min(64 * 1024));
                buf.extend_from_slice(&data);
                self.partial = Some((digest, size, buf));
            }
            DataHead::More => {
                let Some((_, size, buf)) = &mut self.partial else {
                    self.broken += 1;
                    return None;
                };
                if buf.len() + data.len() > *size {
                    self.partial = None;
                    self.broken += 1;
                    return None;
                }
                buf.extend_from_slice(&data);
            }
        }
        match &self.partial {
            Some((_, size, buf)) if buf.len() == *size => {
                let (d, _, b) = self.partial.take()?;
                if digest(&b) != d {
                    self.broken += 1;
                    return None;
                }
                Some((d, b))
            }
            _ => None,
        }
    }

    /// Forgets a half-received blob (a new session).
    pub fn reset(&mut self) {
        self.partial = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::Reader;

    fn round(ev: Event) -> Event {
        let mut w = Writer::default();
        ev.encode(&mut w);
        let mut r = Reader::new(&w.buf);
        let back = Event::decode(&mut r).unwrap();
        assert_eq!(r.remaining(), 0);
        back
    }

    #[test]
    fn events_round_trip() {
        for ev in [
            Event::ResourceStart { name: "hello".into(), list: [7; 32], size: 99, more: false },
            Event::ResourceStart { name: "hello".into(), list: [7; 32], size: 99, more: true },
            Event::ResourceStop { name: "hello".into() },
            Event::ResourceWant { digests: vec![[1; 32], [2; 32]] },
            Event::ResourceData { head: DataHead::First { digest: [3; 32], size: 5 }, data: b"abc".to_vec() },
            Event::ResourceData { head: DataHead::More, data: b"de".to_vec() },
        ] {
            assert_eq!(round(ev.clone()), ev);
        }
    }

    #[test]
    fn bad_names_paths_and_sizes_are_refused() {
        for bad in ["", "a/b", "..", "a\\b", "x\n"] {
            assert!(!valid_resource_name(bad), "{bad:?}");
        }
        for bad in ["", "/abs.lua", "../up.lua", "a/../b.lua", "c:\\x.lua", "a//b.lua", "./a.lua"] {
            assert!(!valid_file_path(bad), "{bad:?}");
        }
        assert!(valid_file_path("client/main.lua"));
        let mut w = Writer::default();
        Event::ResourceStart { name: "a/b".into(), list: [0; 32], size: 1, more: false }.encode(&mut w);
        assert!(Event::decode(&mut Reader::new(&w.buf)).is_err());
        let mut w = Writer::default();
        Event::ResourceData { head: DataHead::First { digest: [0; 32], size: MAX_BLOB as u32 + 1 }, data: vec![] }.encode(&mut w);
        assert!(Event::decode(&mut Reader::new(&w.buf)).is_err());
        let list = FileList { files: vec![FileEntry { path: "../x.lua".into(), size: 1, digest: [0; 32] }], exports: vec![], provides: vec![] };
        assert!(FileList::decode(&list.encode()).is_err());
    }

    #[test]
    fn blobs_split_and_join_with_digest_checks() {
        let blob: Vec<u8> = (0..DATA_CHUNK as u32 * 4 + 9).map(|i| (i * 7) as u8).collect();
        let mut a = BlobAssembly::default();
        let chunks = split(&blob);
        assert_eq!(chunks.len(), 5);
        let mut got = None;
        for c in chunks {
            let Event::ResourceData { head, data } = c else { panic!() };
            got = a.push(head, data);
        }
        assert_eq!(got, Some((digest(&blob), blob.clone())));
        // A tampered chunk fails the digest check.
        let mut chunks = split(&blob);
        if let Event::ResourceData { data, .. } = &mut chunks[2] {
            data[0] ^= 1;
        }
        let mut got = None;
        for c in chunks {
            let Event::ResourceData { head, data } = c else { panic!() };
            got = a.push(head, data);
        }
        assert_eq!(got, None);
        assert_eq!(a.broken, 1);
        // Empty blob: one chunk.
        let c = split(&[]);
        assert_eq!(c.len(), 1);
        let Event::ResourceData { head, data } = c[0].clone() else { panic!() };
        assert_eq!(a.push(head, data), Some((digest(&[]), vec![])));
    }

    #[test]
    fn file_lists_round_trip() {
        let l = FileList::of(&[("shared.lua".into(), b"x=1".to_vec()), ("client/main.lua".into(), b"print(x)".to_vec())]);
        assert_eq!(FileList::decode(&l.encode()).unwrap(), l);
        let l = l.with_exports(vec!["getCar".into(), "set car".into()]);
        assert_eq!(FileList::decode(&l.encode()).unwrap(), l);
        for bad in [vec![String::new()], vec!["a\n".into()]] {
            assert!(FileList::decode(&l.clone().with_exports(bad).encode()).is_err());
        }
        let mut many = FileList::default().encode();
        many.truncate(2);
        many.extend((MAX_EXPORTS as u16 + 1).to_le_bytes());
        assert!(FileList::decode(&many).is_err());
        let l = l.with_provides(vec!["qtarget".into(), "old-target".into()]);
        assert_eq!(FileList::decode(&l.encode()).unwrap(), l);
        for bad in ["", "../x", "a\n"] {
            assert!(FileList::decode(&l.clone().with_provides(vec![bad.into()]).encode()).is_err(), "{bad:?}");
        }
        let mut many = FileList::default().encode();
        many.pop();
        many.push(MAX_PROVIDES as u8 + 1);
        assert!(matches!(FileList::decode(&many), Err(Error::BadValue("too many provided names in a resource"))));
        // Any cut is refused.
        let whole = l.encode();
        for n in 0..whole.len() {
            assert!(FileList::decode(&whole[..n]).is_err(), "{n}");
        }
    }
}
