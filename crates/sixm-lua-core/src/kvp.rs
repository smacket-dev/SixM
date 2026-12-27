//! Resource key-value storage (FiveM's "resource KVP"), persisted per resource on disk.
//!
//! Written from FiveM's public native reference (`SET_RESOURCE_KVP`, `GET_RESOURCE_KVP_*`,
//! `DELETE_RESOURCE_KVP`, the `_NO_SYNC` variants, `FLUSH_RESOURCE_KVP` and
//! `START_FIND_KVP`/`FIND_KVP`/`END_FIND_KVP`) only.
//!
//! Each resource has its own file in the KVP folder, so one resource can never read or change
//! another's keys. The file is an append-only log:
//!
//! ```text
//! "SIXMKVP1"                      8-byte header
//! record*                         u32 LE payload length, u32 LE CRC-32 of payload, payload
//! payload = op:u8 (1 set, 2 delete), key_len:u16 LE, key, [type:u8, value]   (value only for set)
//! type    = 0 string (rest of payload), 1 int (i32 LE), 2 float (f32 LE)
//! ```
//!
//! Durability and atomicity:
//!
//! - A synchronous write appends one record and waits for the disk (`sync_data`) before it
//!   returns. Memory changes only after that, so a failed write changes nothing. A record that
//!   was written in part is cut off again before the error is returned.
//! - A `_NO_SYNC` write changes memory now and is buffered until the next flush (an explicit
//!   flush, a synchronous write, the runtime's periodic flush, the resource stopping or the
//!   runtime shutting down). A crash before that loses it, as FiveM's docs warn.
//! - On load, records are replayed up to the first one that is short or fails its checksum (a
//!   torn write from a crash or power loss). That tail is cut off, so every record before it
//!   survives and later writes land after it.
//! - When the log holds much more than the live data, it is rewritten to `<file>.tmp`, synced
//!   and renamed over the old file. A crash at any point leaves either the old or the new file.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::ops::Bound;
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 8] = b"SIXMKVP1";
const HEADER: u64 = MAGIC.len() as u64;
const OP_SET: u8 = 1;
const OP_DELETE: u8 = 2;
const T_STR: u8 = 0;
const T_INT: u8 = 1;
const T_FLOAT: u8 = 2;
pub(crate) const BATCH_ENTRIES: usize = 16;
pub(crate) const BATCH_BYTES: usize = 16 * 1024;
#[cfg(unix)]
const BATCH_IMAGE_BYTES: usize = 256 * 1024;

/// Buffered `_NO_SYNC` bytes that force a flush.
const PENDING_FLUSH: usize = 1024 * 1024;
/// The log is compacted once it is this much bigger than twice the live records (less for small stores). That waits for
/// the disk, so stores whose writes don't wait do it less often.
const COMPACT_SLACK: u64 = 1024 * 1024;

/// How much one resource may store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KvpLimits {
    /// Longest key in bytes.
    pub key: usize,
    /// Longest string value in bytes.
    pub value: usize,
    /// Most bytes of keys and values one resource may hold.
    pub total: usize,
    /// Most keys one resource may hold.
    pub entries: usize,
    /// Most find handles one resource may have open.
    pub finds: usize,
    /// Most bytes all resources' files in one folder may take together (`None`: no such limit).
    pub folder: Option<u64>,
    /// Plain writes wait for the disk. Without it they wait only for the operating system: they outlive a crash of
    /// this process, but the newest may be lost with the power.
    pub wait_for_disk: bool,
}

impl KvpLimits {
    /// For the player's PC: the server decides what is stored there, and the game's thread stores it.
    pub const CLIENT: Self = Self {
        key: 1024,
        value: 256 * 1024,
        total: 1024 * 1024,
        entries: 10_000,
        finds: 64,
        folder: Some(16 * 1024 * 1024),
        wait_for_disk: false,
    };
}

impl Default for KvpLimits {
    fn default() -> Self {
        Self { key: 1024, value: 1024 * 1024, total: 16 * 1024 * 1024, entries: 100_000, finds: 64, folder: None, wait_for_disk: true }
    }
}

/// A stored value. FiveM's KVP natives take and return 32-bit ints and floats.
#[derive(Debug, Clone, PartialEq)]
pub enum KvpValue {
    Str(Vec<u8>),
    Int(i32),
    Float(f32),
}

impl KvpValue {
    #[allow(clippy::len_without_is_empty)]
    pub fn len(&self) -> usize {
        match self {
            KvpValue::Str(s) => s.len(),
            KvpValue::Int(_) | KvpValue::Float(_) => 4,
        }
    }
}

/// What opening a store found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LoadReport {
    pub keys: usize,
    /// Bytes at the end of the log that were cut off: a write that never finished.
    pub torn_bytes: u64,
    /// An unfinished compaction file was removed.
    pub stale_tmp: bool,
}

/// One resource's KVP store.
pub struct KvpStore {
    path: PathBuf,
    limits: KvpLimits,
    map: BTreeMap<Vec<u8>, KvpValue>,
    /// Bytes of keys and values in `map`.
    bytes: usize,
    /// The log, opened for appending once something was written.
    file: Option<File>,
    /// Bytes in the log on disk.
    log_len: u64,
    /// Records not on disk yet (`_NO_SYNC` writes).
    pending: Vec<u8>,
    /// A failed write could not be undone on disk: refuse writes until the store is reopened.
    broken: Option<String>,
}

/// The file name for a resource: lowercase letters, digits, `-` and `_` stay, every other byte
/// becomes `%XX`, so names that differ only in case get different files on every file system.
/// Windows device names (`con`, `nul`, `com1` ...) get their first letter escaped too, since
/// Windows opens the device instead of `con.kvp`.
pub fn file_name(resource: &str) -> String {
    let device = matches!(resource, "con" | "prn" | "aux" | "nul")
        || (resource.len() == 4
            && (resource.starts_with("com") || resource.starts_with("lpt"))
            && matches!(resource.as_bytes()[3], b'1'..=b'9'));
    let mut s = String::new();
    for (i, b) in resource.bytes().enumerate() {
        if device && i == 0 {
            s.push_str(&format!("%{b:02X}"));
        } else if b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_' {
            s.push(b as char);
        } else {
            s.push_str(&format!("%{b:02X}"));
        }
    }
    s.push_str(".kvp");
    s
}

/// CRC-32 (IEEE), bitwise: records are small and few.
fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
        }
    }
    !c
}

fn record(key: &[u8], value: Option<&KvpValue>) -> Vec<u8> {
    let mut p = Vec::with_capacity(4 + key.len() + value.map_or(0, KvpValue::len));
    p.push(if value.is_some() { OP_SET } else { OP_DELETE });
    p.extend_from_slice(&(key.len() as u16).to_le_bytes());
    p.extend_from_slice(key);
    match value {
        Some(KvpValue::Str(s)) => {
            p.push(T_STR);
            p.extend_from_slice(s);
        }
        Some(KvpValue::Int(i)) => {
            p.push(T_INT);
            p.extend_from_slice(&i.to_le_bytes());
        }
        Some(KvpValue::Float(f)) => {
            p.push(T_FLOAT);
            p.extend_from_slice(&f.to_le_bytes());
        }
        None => {}
    }
    let mut r = Vec::with_capacity(8 + p.len());
    r.extend_from_slice(&(p.len() as u32).to_le_bytes());
    r.extend_from_slice(&crc32(&p).to_le_bytes());
    r.extend_from_slice(&p);
    r
}

/// Parses one payload: (key, value or None for delete).
fn parse(p: &[u8]) -> Option<(Vec<u8>, Option<KvpValue>)> {
    let (&op, rest) = p.split_first()?;
    let klen = usize::from(u16::from_le_bytes(rest.get(..2)?.try_into().ok()?));
    let key = rest.get(2..2 + klen)?.to_vec();
    let rest = &rest[2 + klen..];
    match op {
        OP_DELETE if rest.is_empty() => Some((key, None)),
        OP_SET => {
            let (&t, v) = rest.split_first()?;
            let value = match t {
                T_STR => KvpValue::Str(v.to_vec()),
                T_INT => KvpValue::Int(i32::from_le_bytes(v.try_into().ok()?)),
                T_FLOAT => KvpValue::Float(f32::from_le_bytes(v.try_into().ok()?)),
                _ => return None,
            };
            Some((key, Some(value)))
        }
        _ => None,
    }
}

/// Walk complete records after a caller-validated header and return the first unused byte.
fn walk_records(data: &[u8], mut visit: impl FnMut(Vec<u8>, Option<KvpValue>)) -> usize {
    walk_records_while(data, usize::MAX, |key, value| { visit(key, value); true })
}

fn walk_records_while(
    data: &[u8], max_payload: usize, mut visit: impl FnMut(Vec<u8>, Option<KvpValue>) -> bool,
) -> usize {
    let mut at = MAGIC.len();
    while let Some(head) = data.get(at..at + 8) {
        let len = u32::from_le_bytes(head[..4].try_into().unwrap()) as usize;
        if len > max_payload { break; }
        let crc = u32::from_le_bytes(head[4..].try_into().unwrap());
        let Some(p) = data.get(at + 8..(at + 8).saturating_add(len)) else { break };
        if crc32(p) != crc {
            break;
        }
        let Some((key, value)) = parse(p) else { break };
        if !visit(key, value) { break; }
        at += 8 + len;
    }
    at
}

/// Every record of a damaged log that is still whole, in order: after bytes that aren't one, the search goes on at the
/// next byte that starts one. Returns them and how many bytes were passed over.
#[allow(clippy::type_complexity)]
fn salvage(data: &[u8], max_payload: usize) -> (Vec<(Vec<u8>, Option<KvpValue>)>, u64) {
    let (mut out, mut lost, mut at) = (Vec::new(), 0, if data.starts_with(MAGIC) { MAGIC.len() } else { 0 });
    while at < data.len() {
        let whole = data.get(at..at + 8).and_then(|head| {
            let len = u32::from_le_bytes(head[..4].try_into().unwrap()) as usize;
            let p = data.get(at + 8..(at + 8).checked_add(len)?).filter(|_| len <= max_payload)?;
            // The checksum last: it reads the whole payload.
            let found = parse(p).filter(|(k, _)| !k.is_empty())?;
            (crc32(p) == u32::from_le_bytes(head[4..].try_into().unwrap())).then_some((found, 8 + len))
        });
        match whole {
            Some((found, len)) => {
                out.push(found);
                at += len;
            }
            None => {
                lost += 1;
                at += 1;
            }
        }
    }
    (out, lost)
}

/// What follows the last whole record is nothing, or the start of one that a crash cut short.
fn unfinished(rest: &[u8], max_payload: usize) -> bool {
    let cut = rest.get(..4).is_none_or(|len| {
        let len = u32::from_le_bytes(len.try_into().unwrap()) as usize;
        len <= max_payload && rest.len() < 8 + len
    });
    cut && salvage(rest, max_payload).0.is_empty()
}

/// Copies a damaged log beside itself, under a name that is still free: an earlier copy may be the better one. After
/// nine the last is replaced.
fn set_aside(path: &Path, data: &[u8]) -> io::Result<PathBuf> {
    let mut last = Err(io::ErrorKind::AlreadyExists.into());
    for i in 1..=9 {
        let aside = path.with_extension(if i == 1 { "kvp.damaged".to_owned() } else { format!("kvp.damaged.{i}") });
        let file = OpenOptions::new().write(true).create_new(i < 9).create(true).truncate(true).open(&aside);
        match file.and_then(|mut f| f.write_all(data).and_then(|()| f.sync_all())) {
            Ok(()) => return Ok(aside),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => last = Err(e),
            Err(e) => {
                let _ = std::fs::remove_file(&aside); // a part of a copy helps nobody
                return Err(e);
            }
        }
    }
    last
}

/// Maximum size of one explicitly selected cold log the offline checker reads.
pub const BACKUP_CHECK_MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BackupCheckError {
    Unreadable,
    NotRegular,
    TooLarge,
    InvalidHeader,
    IncompleteRecord,
}

/// Checks framing and checksums without applying records or changing the log.
/// The file and parent directories must be operator-controlled and not changing.
pub fn check_cold_backup(path: &Path) -> Result<(), BackupCheckError> {
    use BackupCheckError::*;
    let info = std::fs::symlink_metadata(path).map_err(|_| Unreadable)?;
    if !info.is_file() || info.file_type().is_symlink() {
        return Err(NotRegular);
    }
    if info.len() > BACKUP_CHECK_MAX_BYTES {
        return Err(TooLarge);
    }
    let input = File::open(path).map_err(|_| Unreadable)?;
    let opened = input.metadata().map_err(|_| Unreadable)?;
    if !opened.is_file() {
        return Err(NotRegular);
    }
    if opened.len() > BACKUP_CHECK_MAX_BYTES {
        return Err(TooLarge);
    }
    let mut data = Vec::new();
    input.take(BACKUP_CHECK_MAX_BYTES + 1).read_to_end(&mut data).map_err(|_| Unreadable)?;
    if data.len() as u64 > BACKUP_CHECK_MAX_BYTES {
        return Err(TooLarge);
    }
    if !data.starts_with(MAGIC) {
        return Err(InvalidHeader);
    }
    if walk_records(&data, |_, _| {}) != data.len() {
        return Err(IncompleteRecord);
    }
    Ok(())
}

/// Bounded dedicated-server restore. Larger compatible journals can still be inspected
/// with the framing-only checker; they are not accepted by this standalone restore.
pub const RESTORE_MAX_BYTES: u64 = 32 * 1024 * 1024;
const RESTORE_MAX_RECORDS: usize = 200_000;

/// Validate the same bytes that would be published. Never opens or repairs a KvpStore.
pub fn validate_cold_restore(data: &[u8], limits: KvpLimits) -> Result<(), &'static str> {
    if data.len() as u64 > RESTORE_MAX_BYTES {
        return Err("KVP source exceeds 32 MiB");
    }
    if !data.starts_with(MAGIC) {
        return Err("KVP source does not have a supported V1 header");
    }

    let key_limit = limits.key.min(usize::from(u16::MAX));
    let max_payload = 4usize.saturating_add(key_limit).saturating_add(limits.value);
    let mut keys = BTreeMap::<Vec<u8>, usize>::new();
    let mut live_bytes = 0usize;
    let mut records = 0usize;
    let mut refused = None;
    let end = walk_records_while(data, max_payload, |key, value| {
        records += 1;
        if records > RESTORE_MAX_RECORDS {
            refused = Some("KVP source exceeds 200000 records");
            return false;
        }
        if key.is_empty() || key.len() > key_limit {
            refused = Some("KVP source exceeds supported key or storage limits");
            return false;
        }
        let Some(value) = value else {
            if let Some(old) = keys.remove(&key) { live_bytes -= key.len() + old; }
            return true;
        };
        let size = value.len();
        let old = keys.get(&key).copied();
        let after = live_bytes - old.map_or(0, |v| key.len() + v) + key.len() + size;
        if size > limits.value || (old.is_none() && keys.len() >= limits.entries) || after > limits.total {
            refused = Some("KVP source exceeds supported key or storage limits");
            return false;
        }
        live_bytes = after;
        // Only key bytes and value lengths are retained. Record payload and cumulative
        // live keys/bytes are bounded by the caller's dedicated-server limits above.
        keys.insert(key, size);
        true
    });
    if let Some(reason) = refused { return Err(reason); }
    if end != data.len() {
        return Err("KVP source has a torn, malformed or unsupported record");
    }
    Ok(())
}

/// Makes a rename or a new file in `dir` durable (Unix; Windows has no directory handles).
fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = File::open(dir) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

impl KvpStore {
    /// Opens `resource`'s store in `dir`, replaying its log. A missing file is an empty store;
    /// the file is created on the first write. Fails if the file is not a KVP log or can't be read.
    pub fn open(dir: &Path, resource: &str, limits: KvpLimits) -> io::Result<(Self, LoadReport)> {
        let path = dir.join(file_name(resource));
        let mut report = LoadReport::default();
        let tmp = tmp_path(&path);
        if tmp.exists() {
            // A compaction that never finished: the log itself is still whole.
            std::fs::remove_file(&tmp)?;
            report.stale_tmp = true;
        }
        let mut store = KvpStore {
            path,
            limits,
            map: BTreeMap::new(),
            bytes: 0,
            file: None,
            log_len: 0,
            pending: Vec::new(),
            broken: None,
        };
        let mut data = Vec::new();
        match File::open(&store.path) {
            Ok(mut f) => {
                f.read_to_end(&mut data)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((store, report)),
            Err(e) => return Err(e),
        }
        if data.len() < MAGIC.len() {
            // Created but the header never finished: nothing was stored.
            if MAGIC.starts_with(&data) {
                report.torn_bytes = data.len() as u64;
                std::fs::remove_file(&store.path)?;
                return Ok((store, report));
            }
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a SixM KVP file"));
        }
        if &data[..MAGIC.len()] != MAGIC {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a SixM KVP file"));
        }
        let at = walk_records(&data, |key, value| store.apply(key, value));
        store.log_len = at as u64;
        report.torn_bytes = (data.len() - at) as u64;
        report.keys = store.map.len();
        drop(data);
        let f = OpenOptions::new().read(true).write(true).open(&store.path)?;
        if report.torn_bytes > 0 {
            f.set_len(store.log_len)?;
            f.sync_all()?;
        }
        store.file = Some(f);
        if store.needs_compaction() {
            store.compact()?;
        }
        Ok((store, report))
    }

    /// Like [`KvpStore::open`], for the server's own stores: a log with damage anywhere, or something else under its
    /// name, is copied to `<file>.damaged` first, and every record that is still whole is kept, those after the
    /// damage included. The line says what was lost. A last record that isn't finished is what a crash leaves, and only
    /// dropped, as [`KvpStore::open`] does. Fails only when the file can't be read or opened for writing.
    pub fn open_salvaged(dir: &Path, name: &str, limits: KvpLimits) -> io::Result<(Self, Option<String>)> {
        let path = dir.join(file_name(name));
        let data = match std::fs::read(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            r => r?,
        };
        let most = limits.key + limits.value + 4;
        if MAGIC.starts_with(&data) || (data.starts_with(MAGIC) && unfinished(&data[walk_records(&data, |_, _| {})..], most)) {
            return Ok((Self::open(dir, name, limits)?.0, None));
        }
        let aside = set_aside(&path, &data);
        let (records, lost) = salvage(&data, most);
        // The good records go over the damaged log in one step (`compact`), so stopping here loses nothing either.
        let file = OpenOptions::new().read(true).write(true).open(&path)?;
        let mut store = KvpStore { path, limits, map: BTreeMap::new(), bytes: 0, file: Some(file), log_len: data.len() as u64, pending: Vec::new(), broken: None };
        for (key, value) in records {
            store.apply(key, value);
        }
        let found = format!("{} was damaged: {lost} bytes can't be read, {} entries are kept", store.path.display(), store.len());
        let line = match aside {
            // If this fails, the damage is still there, and new records behind it are found the same way.
            Ok(aside) => {
                let _ = store.compact();
                format!("{found}; a copy of it is in {}", aside.display())
            }
            // Without a copy the file stays as it is until it grows too large.
            Err(e) => format!("{found}; no copy could be made: {e}"),
        };
        Ok((store, Some(line)))
    }

    fn apply(&mut self, key: Vec<u8>, value: Option<KvpValue>) {
        let add = value.as_ref().map_or(0, |v| key.len() + v.len());
        let old = match value {
            Some(v) => self.map.insert(key.clone(), v),
            None => self.map.remove(&key),
        };
        let sub = old.map_or(0, |v| key.len() + v.len());
        self.bytes = self.bytes + add - sub;
    }

    pub fn get(&self, key: &[u8]) -> Option<&KvpValue> {
        self.map.get(key)
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Bytes of keys and values stored.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Bytes waiting for a flush.
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// Bytes of the log on disk.
    pub fn log_len(&self) -> u64 {
        self.log_len
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The first key after `after` (or the first key, for `None`) that starts with `prefix`.
    pub fn next_key(&self, prefix: &[u8], after: Option<&[u8]>) -> Option<&[u8]> {
        let start = match after {
            Some(a) if a >= prefix => Bound::Excluded(a),
            _ => Bound::Included(prefix),
        };
        let (k, _) = self.map.range::<[u8], _>((start, Bound::Unbounded)).next()?;
        k.starts_with(prefix).then_some(k.as_slice())
    }

    fn check(&self, key: &[u8], value: Option<&KvpValue>) -> Result<(), String> {
        if let Some(e) = &self.broken {
            return Err(e.clone());
        }
        if key.is_empty() {
            return Err("the key is empty".into());
        }
        let most = self.limits.key.min(usize::from(u16::MAX));
        if key.len() > most {
            return Err(format!("the key is {} bytes; keys may be at most {most}", key.len()));
        }
        let Some(value) = value else { return Ok(()) };
        if value.len() > self.limits.value {
            return Err(format!("the value is {} bytes; values may be at most {}", value.len(), self.limits.value));
        }
        let old = self.map.get(key);
        if old.is_none() && self.map.len() >= self.limits.entries {
            return Err(format!("this resource already stores {} keys, the most it may", self.limits.entries));
        }
        let after = self.bytes - old.map_or(0, |v| key.len() + v.len()) + key.len() + value.len();
        if after > self.limits.total {
            return Err(format!(
                "this would store {after} bytes; a resource may store at most {} bytes of keys and values",
                self.limits.total
            ));
        }
        Ok(())
    }

    /// Sets (`Some`) or deletes (`None`) a key. With `sync`, returns once it is on disk;
    /// otherwise it is buffered until the next flush. Errors leave the store as it was.
    pub fn write(&mut self, key: &[u8], value: Option<KvpValue>, sync: bool) -> Result<(), String> {
        self.check(key, value.as_ref())?;
        let rec = record(key, value.as_ref());
        if sync {
            self.flush()?;
            self.append(&rec)?;
            self.apply(key.to_vec(), value);
        } else {
            self.apply(key.to_vec(), value);
            self.pending.extend_from_slice(&rec);
            if self.pending.len() >= PENDING_FLUSH {
                self.flush()?;
            }
        }
        if self.needs_compaction() {
            // The write itself is done; a failed compaction is tried again on the next write.
            let _ = self.compact();
        }
        Ok(())
    }

    /// One bounded V1 replacement; deliberately only for owner-private Unix stores.
    #[cfg(unix)]
    pub(crate) fn write_batch(&mut self, changes: Vec<(Vec<u8>, Option<Vec<u8>>)>) -> Result<(), &'static str> {
        use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

        fn private_file(m: &std::fs::Metadata) -> bool {
            m.is_file() && m.mode() & 0o7777 == 0o600 && m.nlink() == 1
        }

        fn image_size(entries: usize, bytes: usize) -> usize {
            (HEADER as usize).saturating_add(entries.saturating_mul(12)).saturating_add(bytes)
        }

        if self.broken.is_some() {
            return Err("resource KVP writes are unavailable");
        }
        if !self.pending.is_empty() {
            return Err("flush pending resource KVP writes before a batch");
        }
        if changes.is_empty() || changes.len() > BATCH_ENTRIES {
            return Err("invalid resource KVP batch size");
        }
        if image_size(self.map.len(), self.bytes) > BATCH_IMAGE_BYTES || self.log_len > BATCH_IMAGE_BYTES as u64 {
            return Err("existing resource KVP store exceeds the batch image limit");
        }
        let mut input = 0usize;
        {
            let mut seen = std::collections::BTreeSet::new();
            for (key, value) in &changes {
                if key.is_empty() || key.len() > self.limits.key.min(usize::from(u16::MAX))
                    || value.as_ref().is_some_and(|v| v.len() > self.limits.value)
                {
                    return Err("invalid resource KVP batch key or value size");
                }
                if !seen.insert(key.as_slice()) {
                    return Err("duplicate resource KVP batch key");
                }
                input = input.saturating_add(key.len()).saturating_add(value.as_ref().map_or(0, Vec::len));
                if input > BATCH_BYTES {
                    return Err("resource KVP batch input exceeds its byte limit");
                }
            }
        }
        let mut staged = self.map.clone();
        for (key, value) in changes {
            if let Some(value) = value {
                staged.insert(key, KvpValue::Str(value));
            } else {
                staged.remove(&key);
            }
        }
        let bytes = staged.iter().map(|(k, v)| k.len() + v.len()).sum::<usize>();
        let size = image_size(staged.len(), bytes);
        if staged.len() > self.limits.entries || bytes > self.limits.total || size > BATCH_IMAGE_BYTES {
            return Err("resulting resource KVP store exceeds the batch image limit");
        }

        let original = self.file.as_ref().map(File::metadata).transpose()
            .map_err(|_| "cannot identify the current resource KVP file")?;
        let check_original = || match (std::fs::symlink_metadata(&self.path), original.as_ref()) {
            (Err(e), None) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            (Ok(path), Some(open)) if private_file(&path) && private_file(open)
                && (path.dev(), path.ino(), path.uid()) == (open.dev(), open.ino(), open.uid()) => Ok(()),
            _ => Err("batch requires the original resource KVP file to be an owned regular 0600 file"),
        };
        check_original()?;

        let dir = self.path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(dir).map_err(|_| "cannot prepare the resource KVP folder for a batch")?;
        let temp = self.path.with_extension("kvp.batch");
        let mut file = OpenOptions::new().read(true).write(true).create_new(true).mode(0o600)
            .open(&temp).map_err(|_| "cannot create the resource KVP batch sidecar")?;
        let written = (|| {
            let m = file.metadata().map_err(|_| "cannot identify the resource KVP batch sidecar")?;
            if !private_file(&m) || original.as_ref().is_some_and(|old| old.uid() != m.uid()) {
                return Err("batch sidecar permissions or owner do not match the resource KVP store");
            }
            let failure = |_| "cannot write the resource KVP batch sidecar";
            file.write_all(MAGIC).map_err(failure)?;
            for (key, value) in &staged {
                file.write_all(&record(key, Some(value))).map_err(failure)?;
            }
            file.sync_all().map_err(failure)?;
            check_original()?;
            let p = std::fs::symlink_metadata(&temp).map_err(|_| "cannot identify the resource KVP batch sidecar")?;
            if !private_file(&p) || (p.dev(), p.ino(), p.uid()) != (m.dev(), m.ino(), m.uid()) {
                return Err("resource KVP batch sidecar changed before commit");
            }
            std::fs::rename(&temp, &self.path).map_err(|_| "cannot commit the resource KVP batch")?;
            Ok(())
        })();
        if let Err(e) = written {
            // Never erase a preexisting sidecar or one no longer matching our open inode.
            if let (Ok(open), Ok(path)) = (file.metadata(), std::fs::symlink_metadata(&temp)) {
                if (open.dev(), open.ino()) == (path.dev(), path.ino()) {
                    let _ = std::fs::remove_file(&temp);
                }
            }
            return Err(e);
        }

        // Unix rename is the commit point. Keep the already-open staged handle, so no
        // reopen can fail after commit. Parent-directory sync matches ordinary KVP
        // compaction's best-effort policy, not a power-loss durability promise.
        self.map = staged;
        self.bytes = bytes;
        self.file = Some(file);
        self.log_len = size as u64;
        sync_dir(dir);
        Ok(())
    }

    /// Writes buffered `_NO_SYNC` changes to disk and waits for it. On failure they stay
    /// buffered (and in memory) for the next try.
    pub fn flush(&mut self) -> Result<(), String> {
        if self.pending.is_empty() {
            return Ok(());
        }
        if let Some(e) = &self.broken {
            return Err(e.clone());
        }
        let rec = std::mem::take(&mut self.pending);
        let r = self.append(&rec);
        if r.is_err() {
            self.pending = rec;
        }
        r
    }

    /// Appends whole records and syncs. On failure, cuts the log back to where it was.
    fn append(&mut self, bytes: &[u8]) -> Result<(), String> {
        let what = |e: io::Error| format!("can't write {}: {e}", self.path.display());
        if self.file.is_none() {
            // Only ever a new file: never truncate a log that exists.
            let dir = self.path.parent().unwrap_or(Path::new("."));
            std::fs::create_dir_all(dir).map_err(what)?;
            let mut f = OpenOptions::new().read(true).write(true).create_new(true).open(&self.path).map_err(what)?;
            f.write_all(MAGIC).and_then(|()| if self.limits.wait_for_disk { f.sync_all() } else { Ok(()) }).map_err(what)?;
            if self.limits.wait_for_disk {
                sync_dir(dir);
            }
            self.file = Some(f);
            self.log_len = HEADER;
        }
        let f = self.file.as_mut().expect("opened above");
        let r = (|| {
            io::Seek::seek(f, io::SeekFrom::Start(self.log_len))?;
            f.write_all(bytes)?;
            if self.limits.wait_for_disk { f.sync_data() } else { Ok(()) }
        })();
        match r {
            Ok(()) => {
                self.log_len += bytes.len() as u64;
                Ok(())
            }
            Err(e) => {
                let msg = format!("can't write {}: {e}", self.path.display());
                if f.set_len(self.log_len).and_then(|()| f.sync_all()).is_err() {
                    self.broken = Some(format!("{msg}; writes are off until the resource restarts"));
                }
                Err(msg)
            }
        }
    }

    fn needs_compaction(&self) -> bool {
        let live: u64 = self.map.iter().map(|(k, v)| 8 + 4 + k.len() as u64 + v.len() as u64).sum::<u64>() + HEADER;
        self.file.is_some() && self.log_len > 2 * live + COMPACT_SLACK.min(self.limits.total as u64 / if self.limits.wait_for_disk { 16 } else { 4 })
    }

    /// Rewrites the log with only the live keys: to a temporary file, synced, then renamed over.
    pub fn compact(&mut self) -> io::Result<()> {
        if self.file.is_none() {
            return Ok(());
        }
        // The pending records are in `map` already; the new file includes them.
        let tmp = tmp_path(&self.path);
        let mut buf = Vec::with_capacity(self.bytes + self.map.len() * 12 + MAGIC.len());
        buf.extend_from_slice(MAGIC);
        for (k, v) in &self.map {
            buf.extend_from_slice(&record(k, Some(v)));
        }
        let r = (|| {
            let mut f = OpenOptions::new().write(true).create(true).truncate(true).open(&tmp)?;
            f.write_all(&buf)?;
            f.sync_all()?;
            drop(f);
            // Close the log first: Windows may refuse to replace a file that is open.
            self.file = None;
            std::fs::rename(&tmp, &self.path)?;
            sync_dir(self.path.parent().unwrap_or(Path::new(".")));
            OpenOptions::new().read(true).write(true).open(&self.path)
        })();
        if self.file.is_none() {
            if let (Err(_), Ok(f)) = (&r, OpenOptions::new().read(true).write(true).open(&self.path)) {
                // The rename failed: the old log is still whole; keep appending to it.
                self.file = Some(f);
            }
        }
        match r {
            Ok(f) => {
                self.file = Some(f);
                self.log_len = buf.len() as u64;
                self.pending.clear();
                Ok(())
            }
            Err(e) => {
                let _ = std::fs::remove_file(&tmp);
                Err(e)
            }
        }
    }
}

/// Bytes the stores in `dir` take on disk, without those `skip` names (by resource).
pub(crate) fn folder_bytes(dir: &Path, skip: impl Fn(&std::ffi::OsStr) -> bool) -> u64 {
    std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|f| !skip(&f.file_name())).filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum()
}

fn tmp_path(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".tmp");
    PathBuf::from(s)
}

impl Drop for KvpStore {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sixm-kvp-unit-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn s(v: &str) -> Option<KvpValue> {
        Some(KvpValue::Str(v.as_bytes().to_vec()))
    }

    #[test]
    fn crc_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn file_names_are_safe_and_case_distinct() {
        assert_eq!(file_name("my_res-2"), "my_res-2.kvp");
        assert_eq!(file_name("Foo"), "%46oo.kvp");
        assert_ne!(file_name("Foo"), file_name("foo"));
        assert_eq!(file_name("../x"), "%2E%2E%2Fx.kvp");
        assert_eq!(file_name("con"), "%63on.kvp");
        assert_eq!(file_name("com1"), "%63om1.kvp");
        assert_eq!(file_name("console"), "console.kvp");
        assert_eq!(file_name("com"), "com.kvp");
    }

    #[test]
    fn values_survive_reopen() {
        let d = dir("reopen");
        let (mut st, r) = KvpStore::open(&d, "a", KvpLimits::default()).unwrap();
        assert_eq!(r, LoadReport::default());
        assert!(!st.path().exists(), "nothing is created before a write");
        st.write(b"name", s("Ada"), true).unwrap();
        st.write(b"score", Some(KvpValue::Int(-7)), true).unwrap();
        st.write(b"speed", Some(KvpValue::Float(1.5)), false).unwrap();
        st.write(b"gone", s("x"), true).unwrap();
        st.write(b"gone", None, true).unwrap();
        drop(st);
        let (st, r) = KvpStore::open(&d, "a", KvpLimits::default()).unwrap();
        assert_eq!(r.keys, 3);
        assert_eq!(st.get(b"name"), s("Ada").as_ref());
        assert_eq!(st.get(b"score"), Some(&KvpValue::Int(-7)));
        assert_eq!(st.get(b"speed"), Some(&KvpValue::Float(1.5)));
        assert_eq!(st.get(b"gone"), None);
    }

    #[test]
    fn every_torn_tail_keeps_the_records_before_it() {
        let d = dir("torn");
        let (mut st, _) = KvpStore::open(&d, "a", KvpLimits::default()).unwrap();
        st.write(b"k1", s("one"), true).unwrap();
        st.write(b"k2", s("two"), true).unwrap();
        st.write(b"k1", s("uno"), true).unwrap();
        let path = st.path().to_path_buf();
        drop(st);
        let full = std::fs::read(&path).unwrap();
        // Where each record ends: [header, after k1=one, after k2=two, after k1=uno].
        let mut ends = vec![MAGIC.len()];
        while *ends.last().unwrap() < full.len() {
            let at = *ends.last().unwrap();
            ends.push(at + 8 + u32::from_le_bytes(full[at..at + 4].try_into().unwrap()) as usize);
        }
        assert_eq!(ends.len(), 4);
        // Cut the file at every length, as a crash mid-write would: every whole record survives.
        for cut in 0..=full.len() {
            std::fs::write(&path, &full[..cut]).unwrap();
            let (mut st, r) = KvpStore::open(&d, "a", KvpLimits::default()).unwrap();
            let whole = ends.iter().filter(|&&e| e <= cut).count();
            let kept = if whole == 0 { 0 } else { ends[whole - 1] };
            assert_eq!(r.torn_bytes as usize, cut - kept, "cut {cut}");
            let expect: (Option<&str>, Option<&str>) = match whole {
                0 | 1 => (None, None),
                2 => (Some("one"), None),
                3 => (Some("one"), Some("two")),
                _ => (Some("uno"), Some("two")),
            };
            assert_eq!(st.get(b"k1"), expect.0.and_then(s).as_ref(), "cut {cut}");
            assert_eq!(st.get(b"k2"), expect.1.and_then(s).as_ref(), "cut {cut}");
            // Writing after recovery works and survives another reopen.
            st.write(b"after", s("ok"), true).unwrap();
            drop(st);
            let (st, r) = KvpStore::open(&d, "a", KvpLimits::default()).unwrap();
            assert_eq!(r.torn_bytes, 0, "cut {cut}");
            assert_eq!(st.get(b"after"), s("ok").as_ref(), "cut {cut}");
            assert_eq!(st.get(b"k2"), expect.1.and_then(s).as_ref(), "cut {cut}");
        }
    }

    #[test]
    fn a_corrupt_record_stops_replay_there() {
        let d = dir("flip");
        let (mut st, _) = KvpStore::open(&d, "a", KvpLimits::default()).unwrap();
        st.write(b"k1", s("one"), true).unwrap();
        let first = st.log_len() as usize;
        st.write(b"k2", s("two"), true).unwrap();
        let path = st.path().to_path_buf();
        drop(st);
        let mut bytes = std::fs::read(&path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0x40;
        std::fs::write(&path, &bytes).unwrap();
        let (st, r) = KvpStore::open(&d, "a", KvpLimits::default()).unwrap();
        assert_eq!(r.torn_bytes as usize, bytes.len() - first);
        assert_eq!(st.get(b"k1"), s("one").as_ref());
        assert_eq!(st.get(b"k2"), None);
    }

    #[test]
    fn foreign_files_are_refused_not_overwritten() {
        let d = dir("foreign");
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join(file_name("a")), b"hello world, not a kvp log").unwrap();
        assert!(KvpStore::open(&d, "a", KvpLimits::default()).is_err());
        assert_eq!(std::fs::read(d.join(file_name("a"))).unwrap(), b"hello world, not a kvp log");
    }

    #[test]
    fn limits_refuse_writes_and_change_nothing() {
        let d = dir("limits");
        let limits = KvpLimits { key: 4, value: 8, total: 20, entries: 2, finds: 1, ..Default::default() };
        let (mut st, _) = KvpStore::open(&d, "a", limits).unwrap();
        assert!(st.write(b"", s("x"), true).is_err());
        assert!(st.write(b"toolong", s("x"), true).is_err());
        assert!(st.write(b"k", s("123456789"), true).is_err());
        st.write(b"a", s("12345678"), true).unwrap(); // 9 bytes
        st.write(b"b", s("1234567"), true).unwrap(); // 17 bytes
        assert!(st.write(b"c", Some(KvpValue::Int(1)), true).unwrap_err().contains("keys"));
        assert!(st.write(b"b", s("12345678901"), true).is_err(), "value too long");
        assert!(st.write(b"b", s("12345678"), false).is_ok(), "18 bytes fits");
        assert!(st.write(b"a", s("1234567890"), true).is_err());
        assert_eq!(st.bytes(), 18);
        // Overwriting a key with a smaller value, or deleting, is always allowed.
        st.write(b"a", s(""), true).unwrap();
        st.write(b"a", None, true).unwrap();
        assert_eq!(st.bytes(), 9);
    }

    #[test]
    fn find_walks_keys_with_a_prefix_in_order() {
        let d = dir("find");
        let (mut st, _) = KvpStore::open(&d, "a", KvpLimits::default()).unwrap();
        for k in ["car:2", "car:10", "bike:1", "car:", "cas"] {
            st.write(k.as_bytes(), s("x"), false).unwrap();
        }
        let mut got = Vec::new();
        let mut after: Option<Vec<u8>> = None;
        while let Some(k) = st.next_key(b"car:", after.as_deref()) {
            got.push(String::from_utf8(k.to_vec()).unwrap());
            after = Some(k.to_vec());
        }
        assert_eq!(got, ["car:", "car:10", "car:2"]);
        assert_eq!(st.next_key(b"", None), Some(&b"bike:1"[..]));
        assert_eq!(st.next_key(b"zzz", None), None);
    }

    #[test]
    fn no_sync_writes_wait_for_a_flush() {
        let d = dir("nosync");
        let (mut st, _) = KvpStore::open(&d, "a", KvpLimits::default()).unwrap();
        st.write(b"k", s("v"), false).unwrap();
        assert!(st.pending() > 0);
        assert!(!st.path().exists());
        // Another store over the same file (as after a crash) sees nothing yet.
        assert_eq!(KvpStore::open(&d, "a", KvpLimits::default()).unwrap().0.len(), 0);
        st.flush().unwrap();
        assert_eq!(st.pending(), 0);
        let (other, _) = KvpStore::open(&d, "a", KvpLimits::default()).unwrap();
        assert_eq!(other.get(b"k"), s("v").as_ref());
    }

    #[test]
    fn compaction_keeps_live_keys_and_shrinks_the_log() {
        let d = dir("compact");
        let (mut st, _) = KvpStore::open(&d, "a", KvpLimits::default()).unwrap();
        let big = "x".repeat(64 * 1024);
        for i in 0..100 {
            st.write(b"big", s(&big), i % 2 == 0).unwrap();
            st.write(format!("n{}", i % 3).as_bytes(), Some(KvpValue::Int(i)), true).unwrap();
        }
        st.flush().unwrap();
        assert!(st.log_len() < 3 * 64 * 1024 + COMPACT_SLACK, "log {}", st.log_len());
        drop(st);
        assert!(!tmp_path(&d.join(file_name("a"))).exists());
        let (st, _) = KvpStore::open(&d, "a", KvpLimits::default()).unwrap();
        assert_eq!(st.get(b"big"), s(&big).as_ref());
        assert_eq!(st.get(b"n0"), Some(&KvpValue::Int(99)));
        assert_eq!(st.get(b"n2"), Some(&KvpValue::Int(98)));
        assert_eq!(st.len(), 4);
    }

    #[test]
    fn an_unfinished_compaction_is_discarded() {
        let d = dir("tmp");
        let (mut st, _) = KvpStore::open(&d, "a", KvpLimits::default()).unwrap();
        st.write(b"k", s("v"), true).unwrap();
        let path = st.path().to_path_buf();
        drop(st);
        std::fs::write(tmp_path(&path), b"SIXMKVP1 half written").unwrap();
        let (st, r) = KvpStore::open(&d, "a", KvpLimits::default()).unwrap();
        assert!(r.stale_tmp);
        assert_eq!(st.get(b"k"), s("v").as_ref());
        assert!(!tmp_path(&path).exists());
    }
}

#[cfg(test)]
mod backup_check_tests {
    use super::*;

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    #[test]
    fn checks_cold_copies_without_modifying_them() {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!("sixm-kvp-check-{}-{now}", std::process::id()));
        std::fs::create_dir(&path).unwrap();
        let dir = Scratch(path);
        let source = dir.0.join("fixture.kvp");
        {
            let (mut store, _) = KvpStore::open(&dir.0, "fixture", KvpLimits::default()).unwrap();
            store.write(b"fixture", Some(KvpValue::Int(7)), true).unwrap();
        }
        let bytes = std::fs::read(&source).unwrap();
        assert_eq!(check_cold_backup(&source), Ok(()));
        assert_eq!(std::fs::read(&source).unwrap(), bytes);

        let partial = dir.0.join("interrupted.kvp");
        let shortened = &bytes[..bytes.len() - 1];
        std::fs::write(&partial, shortened).unwrap();
        assert_eq!(check_cold_backup(&partial), Err(BackupCheckError::IncompleteRecord));
        assert_eq!(std::fs::read(&partial).unwrap(), shortened);
        let unsupported = dir.0.join("not-a-log");
        std::fs::write(&unsupported, b"ordinary fixture file").unwrap();
        assert_eq!(check_cold_backup(&unsupported), Err(BackupCheckError::InvalidHeader));
        assert_eq!(std::fs::read(&unsupported).unwrap(), b"ordinary fixture file");
        let large = dir.0.join("large.kvp");
        File::create(&large).unwrap().set_len(BACKUP_CHECK_MAX_BYTES + 1).unwrap();
        assert_eq!(check_cold_backup(&large), Err(BackupCheckError::TooLarge));
        assert_eq!(std::fs::metadata(&large).unwrap().len(), BACKUP_CHECK_MAX_BYTES + 1);
        assert_eq!(check_cold_backup(&dir.0), Err(BackupCheckError::NotRegular));
        let missing = dir.0.join("absent");
        assert_eq!(check_cold_backup(&missing), Err(BackupCheckError::Unreadable));
        assert!(!missing.exists());

        #[cfg(unix)]
        {
            let link = dir.0.join("link.kvp");
            std::os::unix::fs::symlink(&source, &link).unwrap();
            assert_eq!(check_cold_backup(&link), Err(BackupCheckError::NotRegular));
        }
    }
    #[test]
    fn cold_restore_rejects_record_and_live_state_limits_without_repairing() {
        let make = |ops: &[(&[u8], Option<KvpValue>)]| {
            let mut data = MAGIC.to_vec();
            for (key, value) in ops { data.extend(record(key, value.as_ref())); }
            data
        };
        let limits = KvpLimits { key: 4, value: 8, entries: 2, total: 12, ..Default::default() };
        let int = || Some(KvpValue::Int(1));
        let valid = make(&[(b"one", int()), (b"one", None), (b"two", int()), (b"x", int())]);
        assert_eq!(validate_cold_restore(&valid, limits), Ok(()));
        let invalid = [
            make(&[(b"", int())]),
            make(&[(b"large", int())]),
            make(&[(b"one", Some(KvpValue::Str(vec![0; 9])))]),
            make(&[(b"one", int()), (b"two", int())]),
            make(&[(b"a", int()), (b"b", int()), (b"c", int())]),
        ];
        for data in invalid { assert!(validate_cold_restore(&data, limits).is_err()); }
        let one = record(b"a", None);
        let mut excess = MAGIC.to_vec();
        for _ in 0..=RESTORE_MAX_RECORDS { excess.extend_from_slice(&one); }
        assert_eq!(validate_cold_restore(&excess, limits), Err("KVP source exceeds 200000 records"));
    }

}
