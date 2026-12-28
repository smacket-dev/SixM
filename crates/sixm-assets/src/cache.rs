//! The client side: a content-addressed cache of delivered files, synced from a server's manifest.
//!
//! Layout under the cache folder:
//!
//! ```text
//! blobs/<sha256>             files whose size and SHA-256 were checked
//! partial/<sha256>.part      downloads in progress (resumed from their length)
//! servers/<key>/current      the active manifest for one server
//! servers/<key>/previous     the one before it, for rollback
//! ```
//!
//! [`Cache::sync`] fetches the manifest, refuses it if it is malformed or over the limits (or larger than
//! the whole cache), downloads every blob it lacks with resume, checks each blob's size and SHA-256 (a
//! cached blob is checked again before use), and only when every file is in place writes the new manifest
//! and swaps it in with renames: `current` becomes `previous`, the new one becomes `current`. A failure at
//! any point leaves `current` as it was. [`Cache::rollback`] swaps `previous` back in after checking its
//! blobs. [`Cache::evict`] deletes least-recently-used blobs that no server's `current` or `previous` needs
//! until the cache is under its size limit.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use crate::http::{get_observed, Ask, Response, Target};
use crate::manifest::{AssetKind, AssetManifest, ManifestError};
use crate::mirrors::{Mirrors, Pace, MAX_LIST, MIRRORS_PATH};
use crate::url::Url;
use crate::{digest, digest_file, hex, Digest, Limits, BLOB_PREFIX, MANIFEST_PATH, MAX_MANIFEST_BYTES};

/// Where the bytes come from: HTTP in the game, anything in tests.
pub trait Fetch {
    /// The manifest's bytes (at most `MAX_MANIFEST_BYTES`).
    fn manifest(&self) -> Result<Vec<u8>, SyncError>;
    /// The blob from byte `from` on, passed to `sink`; returns the byte it really started at (0 when the
    /// server ignored the range and sent it all).
    fn blob(&self, digest: &Digest, size: u64, from: u64, sink: &mut dyn FnMut(&[u8]) -> io::Result<()>) -> Result<u64, SyncError>;
    /// The blob came out wrong. True: fetch it again, it won't come from where it did (a mirror).
    fn refused(&self, _digest: &Digest) -> bool {
        false
    }
}

/// Fetching from a server's asset port over HTTP.
#[derive(Clone)]
pub struct HttpFetch {
    pub addr: SocketAddr,
    pub timeout: Duration,
    /// Times a busy (503) answer is retried, waiting as the server asks (at most 5 s each).
    pub busy_retries: u32,
    /// The key the manifest and the UI index must be signed with; `None`: no signature is asked for.
    pub signed_by: Option<[u8; 32]>,
    /// Where the server's files are, when not at `addr` (its `files_address`).
    pub files: Option<Url>,
    /// The server's download mirrors, used only with [`HttpFetch::signed_by`]. Clones share what they learn.
    pub mirrors: Mirrors,
}

impl HttpFetch {
    pub fn new(addr: SocketAddr) -> Self {
        Self { addr, timeout: Duration::from_secs(10), busy_retries: 10, signed_by: None, files: None, mirrors: Mirrors::default() }
    }

    /// Takes only what the server with this key signed. The files are covered by their checksums in its manifest.
    pub fn signed_by(addr: SocketAddr, key: [u8; 32]) -> Self {
        Self { signed_by: Some(key), ..Self::new(addr) }
    }

    /// The server's files are at this address, as it said when it proved its key; empty: at the game's own.
    pub fn files_at(self, files: &str) -> Result<Self, String> {
        let files = if files.is_empty() { None } else { Some(Url::parse(files)?) };
        Ok(Self { files, ..self })
    }

    /// Runs `ask` with a fresh nonce and checks its answer's signature. Returns the text and the signer's key.
    fn checked(&self, ask: impl FnOnce(&[u8; 32]) -> Result<(Vec<u8>, Option<crate::Signed>), SyncError>) -> Result<(Vec<u8>, [u8; 32]), SyncError> {
        let mut nonce = [0u8; 32];
        getrandom::getrandom(&mut nonce).map_err(|e| SyncError::Disk(io::Error::other(format!("no OS randomness: {e}"))))?;
        let (text, signed) = ask(&nonce)?;
        let (key, signature) = signed.ok_or(SyncError::Unsigned)?;
        if !revived_proto::verify_assets(&key, &signature, &nonce, &digest(&text)) {
            return Err(SyncError::BadSignature);
        }
        if self.signed_by.is_some_and(|k| k != key) {
            return Err(SyncError::OtherKey);
        }
        Ok((text, key))
    }

    fn get(&self, path: &str, from: u64, max: u64, nonce: Option<&[u8; 32]>, sink: &mut dyn FnMut(&[u8]) -> io::Result<()>) -> Result<Response, SyncError> {
        let to = Target::of(self.addr, self.files.as_ref()).map_err(SyncError::Network)?;
        let ask = Ask { path, from, max_body: max, timeout: self.timeout, nonce, file: path.starts_with(BLOB_PREFIX), ..Ask::default() };
        get_with_busy_retry(path, from, self.busy_retries, |outside_pre_response| get_observed(&to, &ask, sink, outside_pre_response), std::thread::sleep)
    }

    /// A small text of the server's, whole. A server without it answers 404: [`SyncError::NoAssets`].
    fn text(&self, path: &str, max: u64, nonce: Option<&[u8; 32]>) -> Result<(Vec<u8>, Option<crate::Signed>), SyncError> {
        let mut out = Vec::new();
        let r = self.get(path, 0, max, nonce, &mut |b| {
            out.extend_from_slice(b);
            Ok(())
        })?;
        match r.status {
            200 => Ok((out, r.signed)),
            404 => Err(SyncError::NoAssets),
            s => Err(SyncError::Status(s)),
        }
    }

    /// The server's signed list of mirrors; `None` from a server without one.
    fn mirror_list(&self) -> Result<Option<Vec<u8>>, String> {
        match self.checked(|n| self.text(MIRRORS_PATH, MAX_LIST as u64, Some(n))) {
            Ok((list, _)) => Ok(Some(list)),
            Err(SyncError::NoAssets) => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    /// The rest of a blob from byte `from` on, from the mirror at `url`. It is told only the blob's SHA-256.
    fn from_mirror(&self, url: &Url, d: &Digest, size: u64, from: u64, sink: &mut dyn FnMut(&[u8]) -> io::Result<()>) -> Result<(), Missed> {
        let odd = |what: String| io::Error::new(io::ErrorKind::InvalidData, what);
        let to = Target::at(url, self.addr).map_err(|e| Missed::Failed(e.to_string()))?;
        let whole = Cell::new(false);
        let check = |r: &Response| match r.status {
            200 if r.length == size => {
                whole.set(true);
                Ok(())
            }
            206 if r.start == from && r.length == size - from => Ok(()),
            _ => Err(odd(format!("it has {} bytes of a file where {} were expected", r.length, size - from))),
        };
        let path = format!("/{}", hex(d));
        let ask = Ask { path: &path, from, max_body: size, timeout: self.timeout.min(MIRROR_TIME), nonce: None, file: true, check: &check };
        let (mut at, mut own, mut pace, began) = (0, None, Pace::new(), Instant::now());
        let got = get_observed(
            &to,
            &ask,
            &mut |b| {
                if !pace.add(b.len(), Instant::now()) {
                    return Err(io::Error::new(io::ErrorKind::TimedOut, "it is too slow"));
                }
                // One that doesn't know ranges sends the file from its start.
                let skip = if whole.get() { from.saturating_sub(at).min(b.len() as u64) as usize } else { 0 };
                at += b.len() as u64;
                if skip < b.len() {
                    self.mirrors.sends(d, url, (b.len() - skip) as u64);
                    sink(&b[skip..]).map_err(|e| {
                        own = Some(e);
                        io::Error::other("the file can't be kept")
                    })?;
                }
                Ok(())
            },
            &mut true,
        );
        match (own, got) {
            (Some(e), _) => Err(Missed::Ours(e)),
            (_, Ok(r)) if matches!(r.status, 200 | 206) => {
                self.mirrors.finished(url, at, began.elapsed());
                Ok(())
            }
            (_, Ok(r)) if matches!(r.status, 404 | 410) => Err(Missed::Lacks),
            (_, Ok(r)) => Err(Missed::Failed(format!("it answered HTTP {}", r.status))),
            (_, Err(e)) => Err(Missed::Failed(e.to_string())),
        }
    }
}

/// Why a mirror didn't send a blob.
enum Missed {
    Failed(String),
    Lacks,
    /// The player's own side stopped it.
    Ours(io::Error),
}

/// How long a mirror may take to connect and to send the next bytes.
const MIRROR_TIME: Duration = Duration::from_secs(5);

pub(crate) fn get_with_busy_retry(
    path: &str,
    from: u64,
    retries: u32,
    mut get: impl FnMut(&mut bool) -> io::Result<Response>,
    mut wait: impl FnMut(Duration),
) -> Result<Response, SyncError> {
    let mut tries = 0;
    loop {
        let mut outside_pre_response = true;
        let delay = match get(&mut outside_pre_response) {
            // A busy server can close before any response reaches the client.
            Err(e)
                if !outside_pre_response && path == MANIFEST_PATH && from == 0 && tries < retries
                    && matches!(e.kind(), io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionAborted) =>
            {
                1
            }
            Ok(r) if r.status == 503 && tries < retries => r.retry_after.unwrap_or(1).clamp(1, 5),
            r => return r.map_err(SyncError::Network),
        };
        tries += 1;
        wait(Duration::from_secs(delay));
    }
}

impl HttpFetch {
    fn manifest_with(&self, nonce: Option<&[u8; 32]>) -> Result<(Vec<u8>, Option<crate::Signed>), SyncError> {
        self.text(MANIFEST_PATH, MAX_MANIFEST_BYTES, nonce)
    }

    /// SixM v0.5: the manifest, and the public key of the server that signed it for this request. An unsigned
    /// manifest or a wrong signature is refused. Whose key it is, the caller must know: compare it with the one
    /// the player accepted for this server.
    pub fn signed_manifest(&self) -> Result<(Vec<u8>, [u8; 32]), SyncError> {
        let (text, key) = self.checked(|nonce| self.manifest_with(Some(nonce)))?;
        self.mirrors.manifest(&text);
        Ok((text, key))
    }

    /// SixM v0.5: the server's UI index (`ui_page`s and loading screens). `Ok(None)` from a server that has
    /// none to serve (404: older than v0.5).
    pub fn ui(&self) -> Result<Option<crate::ui::UiIndex>, SyncError> {
        let ask = |nonce: Option<&[u8; 32]>| self.text(crate::ui::UI_PATH, crate::ui::MAX_UI_BYTES as u64, nonce);
        let text = match if self.signed_by.is_some() { self.checked(|n| ask(Some(n))).map(|(t, _)| t) } else { ask(None).map(|(t, _)| t) } {
            Err(SyncError::NoAssets) => return Ok(None),
            t => t?,
        };
        crate::ui::UiIndex::parse(&text).map(Some).map_err(|e| SyncError::Network(io::Error::new(io::ErrorKind::InvalidData, e)))
    }
}

impl Fetch for HttpFetch {
    fn manifest(&self) -> Result<Vec<u8>, SyncError> {
        if self.signed_by.is_some() { self.signed_manifest().map(|(m, _)| m) } else { self.manifest_with(None).map(|(m, _)| m) }
    }

    fn blob(&self, d: &Digest, size: u64, from: u64, sink: &mut dyn FnMut(&[u8]) -> io::Result<()>) -> Result<u64, SyncError> {
        if from == 0 {
            self.mirrors.afresh(d);
        }
        if self.signed_by.is_some() {
            if let Some(url) = self.mirrors.candidates(d, || self.mirror_list()).first() {
                return match self.from_mirror(url, d, size, from, sink) {
                    Ok(()) => Ok(from),
                    Err(Missed::Ours(e)) => Err(SyncError::Network(e)),
                    Err(Missed::Lacks) => {
                        self.mirrors.lacks(d, url);
                        Err(SyncError::Mirror(url.to_string()))
                    }
                    Err(Missed::Failed(why)) => {
                        self.mirrors.rest(url, &why);
                        Err(SyncError::Mirror(url.to_string()))
                    }
                };
            }
        }
        let r = self.get(&format!("{BLOB_PREFIX}{}", hex(d)), from, size, None, sink)?;
        match r.status {
            200 => Ok(0),
            206 => Ok(r.start),
            s => Err(SyncError::Status(s)),
        }
    }

    fn refused(&self, d: &Digest) -> bool {
        self.mirrors.refused(d)
    }
}

/// Why a sync or rollback failed. Disk errors can leave a rollback to recover.
#[derive(Debug)]
pub enum SyncError {
    /// The server has no asset port (an older server, or assets turned off).
    NoAssets,
    Network(io::Error),
    Status(u16),
    /// A download mirror didn't send a file, or not all of it. Asking again goes elsewhere.
    Mirror(String),
    Manifest(ManifestError),
    /// SixM v0.5: a signature was asked for and the server sent none, or a wrong one.
    Unsigned,
    BadSignature,
    /// Signed, but not with the key the server proved ([`HttpFetch::signed_by`]).
    OtherKey,
    /// The files need more room than the whole cache.
    Oversized { need: u64, limit: u64 },
    /// A blob's bytes didn't match its SHA-256 (it was deleted; the next sync downloads it again).
    Corrupt(String),
    /// The server sent more bytes than the manifest said.
    TooLong(String),
    /// A download stopped early; the part is kept and the next sync resumes it.
    Interrupted(String),
    /// Nothing to roll back to, or its files are gone.
    NoPrevious(String),
    /// A saved manual rollback phase must be recovered explicitly before this mutation.
    RollbackPending,
    Disk(io::Error),
}

impl std::fmt::Display for SyncError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SyncError::NoAssets => write!(f, "the server doesn't deliver files (an older server, or assets are off)"),
            SyncError::Network(e) => write!(f, "network: {e}"),
            SyncError::Status(s) => write!(f, "the server answered HTTP {s}"),
            SyncError::Mirror(url) => write!(f, "the mirror {url} didn't send a file"),
            SyncError::Manifest(e) => write!(f, "refused the manifest: {e}"),
            SyncError::Unsigned => write!(f, "the server doesn't sign its file list (an older SixM, or it has no key)"),
            SyncError::BadSignature => write!(f, "the signature of the server's file list is wrong"),
            SyncError::OtherKey => write!(f, "the file list is signed with another key than the server's own"),
            SyncError::Oversized { need, limit } => write!(f, "the files need {need} bytes but the cache may hold {limit}"),
            SyncError::Corrupt(what) => write!(f, "{what} didn't match its SHA-256 and was deleted"),
            SyncError::TooLong(what) => write!(f, "the server sent more of {what} than the manifest says"),
            SyncError::Interrupted(what) => write!(f, "the download of {what} stopped early; the next sync resumes it"),
            SyncError::NoPrevious(why) => write!(f, "can't roll back: {why}"),
            SyncError::RollbackPending => write!(f, "an interrupted cache rollback needs offline recovery"),
            SyncError::Disk(e) => write!(f, "cache folder: {e}"),
        }
    }
}

impl std::error::Error for SyncError {}

impl From<io::Error> for SyncError {
    fn from(e: io::Error) -> Self {
        SyncError::Disk(e)
    }
}

/// How a sync behaves.
#[derive(Clone, Copy, Debug)]
pub struct SyncOptions {
    pub limits: Limits,
    /// Times one blob's download is resumed after a network failure within one sync.
    pub retries: u32,
}

impl Default for SyncOptions {
    fn default() -> Self {
        Self { limits: Limits::default(), retries: 3 }
    }
}

/// Progress, after every piece received and every file done.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub done_bytes: u64,
    pub total_bytes: u64,
    pub files_done: usize,
    pub files_total: usize,
    /// `resource/path` of the file being fetched.
    pub current: String,
}

/// What a sync did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub id: Digest,
    pub files: usize,
    pub blobs: usize,
    /// Blobs already in the cache (checked again).
    pub hits: usize,
    pub downloaded_bytes: u64,
    /// Bytes not fetched again because a part was resumed.
    pub resumed_bytes: u64,
    /// Cached blobs that failed their check and were fetched again.
    pub repaired: usize,
    /// False when the server's manifest was already active.
    pub activated: bool,
    pub evicted: EvictReport,
}

/// What an eviction did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EvictReport {
    /// No eviction was attempted (lock unavailable or an unresolved rollback marker).
    pub deferred: bool,
    pub removed: usize,
    pub freed: u64,
    /// Bytes in the cache afterwards.
    pub kept: u64,
    /// Still over the limit because kept sets need it all.
    pub over_limit: bool,
}

/// What offline rollback recovery changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RollbackRecovery {
    NothingToRecover,
    RestoredCurrent,
    RestoredPrevious,
}

/// An activated set: the manifest and where its files are.
#[derive(Clone, Debug)]
pub struct ActiveSet {
    pub id: Digest,
    pub manifest: AssetManifest,
    blobs: PathBuf,
}

impl ActiveSet {
    /// Resource-relative path to file on disk, for `LoadResourceFile` on the client (files and streamed).
    pub fn files_of(&self, resource: &str) -> BTreeMap<String, PathBuf> {
        self.manifest.files.iter().filter(|f| f.resource == resource).map(|f| (f.path.clone(), self.blobs.join(hex(&f.digest)))).collect()
    }

    /// Where a blob of this set is on disk.
    pub fn blob_path(&self, d: &Digest) -> PathBuf {
        self.blobs.join(hex(d))
    }

    /// Every resource with delivered files.
    pub fn resources(&self) -> Vec<String> {
        let mut seen = BTreeSet::new();
        self.manifest.files.iter().filter(|f| seen.insert(f.resource.clone())).map(|f| f.resource.clone()).collect()
    }

    /// The streamed files: (resource, path, file on disk).
    pub fn streamed(&self) -> Vec<(String, String, PathBuf)> {
        self.manifest
            .files
            .iter()
            .filter(|f| f.kind == AssetKind::Stream)
            .map(|f| (f.resource.clone(), f.path.clone(), self.blobs.join(hex(&f.digest))))
            .collect()
    }
}

/// The cache.
pub struct Cache {
    dir: PathBuf,
    limit: u64,
    /// Blobs whose SHA-256 was checked by this `Cache`, with the size and time their file had then: they
    /// aren't hashed again while both stay the same (a file changed on disk is hashed again).
    checked: std::sync::Mutex<std::collections::HashMap<Digest, (u64, Option<SystemTime>)>>,
}

/// A server key usable as a folder name: letters, digits, `.`, `-` and `_` kept, the rest `_`.
pub fn server_key(addr: &SocketAddr) -> String {
    addr.to_string().chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect()
}

fn write_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)
}

fn cold_cache_error(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn marker(path: &Path) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn cold_cache_file(path: &Path) -> io::Result<fs::File> {
    let m = fs::symlink_metadata(path)?;
    if !m.is_file() {
        return Err(cold_cache_error("expected a regular cached file"));
    }
    fs::File::open(path)
}

const COLD_MANIFEST_MAX: u64 = 512 << 10;
const COLD_HASH_MAX: u64 = 512 << 20;
const COLD_LIMITS: Limits = Limits {
    max_file: 128 << 20,
    max_total: COLD_HASH_MAX,
    max_files: 4096,
};

fn cold_cache(dir: &Path, addr: SocketAddr) -> io::Result<(fs::File, Option<PathBuf>, PathBuf)> {
    fn require_dir(path: &Path) -> io::Result<()> {
        if fs::symlink_metadata(path)?.is_dir() {
            Ok(())
        } else {
            Err(cold_cache_error("expected an existing cache directory"))
        }
    }
    require_dir(dir)?;
    let servers = dir.join("servers");
    let blobs = dir.join("blobs");
    require_dir(&servers)?;
    require_dir(&blobs)?;
    // A cache populated by the ordinary sync has this same cooperative lock.
    let lock_path = dir.join("lock");
    if !fs::symlink_metadata(&lock_path)?.is_file() {
        return Err(cold_cache_error("expected an existing regular cache lock"));
    }
    let lock = fs::OpenOptions::new().write(true).open(lock_path)?;
    lock.lock()?;
    let sdir = servers.join(server_key(&addr));
    match marker(&sdir)? {
        None => Ok((lock, None, blobs)),
        Some(m) if !m.is_dir() => Err(cold_cache_error("invalid server cache folder")),
        Some(_) => Ok((lock, Some(sdir), blobs)),
    }
}

fn cold_manifest(path: &Path) -> io::Result<Result<(Digest, AssetManifest), ManifestError>> {
    let mut raw = Vec::new();
    cold_cache_file(path)?.take(COLD_MANIFEST_MAX + 1).read_to_end(&mut raw)?;
    if raw.len() as u64 > COLD_MANIFEST_MAX {
        return Err(cold_cache_error("manifest exceeds verification limit"));
    }
    Ok(AssetManifest::parse(&raw, &COLD_LIMITS).map(|m| (digest(&raw), m)))
}

fn verify_cold_blobs<'a>(blobs: &Path, manifests: impl IntoIterator<Item = &'a AssetManifest>) -> io::Result<()> {
    use sha2::{Digest as _, Sha256};

    let mut expected = BTreeMap::new();
    let mut aggregate = 0u64;
    for manifest in manifests {
        for f in &manifest.files {
            match expected.entry(f.digest) {
                std::collections::btree_map::Entry::Occupied(old) if *old.get() != f.size =>
                    return Err(cold_cache_error("manifests disagree on blob size")),
                std::collections::btree_map::Entry::Occupied(_) => {}
                std::collections::btree_map::Entry::Vacant(slot) => {
                    aggregate += f.size;
                    if aggregate > COLD_HASH_MAX {
                        return Err(cold_cache_error("asset sets exceed aggregate verification limit"));
                    }
                    slot.insert(f.size);
                }
            }
        }
    }
    let mut buf = [0u8; 64 * 1024];
    for (d, size) in expected {
        let f = cold_cache_file(&blobs.join(hex(&d)))?;
        if f.metadata()?.len() != size {
            return Err(cold_cache_error("retained blob size does not match"));
        }
        let mut src = f.take(size + 1);
        let mut hash = Sha256::new();
        let mut bytes = 0u64;
        loop {
            let n = src.read(&mut buf)?;
            if n == 0 { break; }
            hash.update(&buf[..n]);
            bytes += n as u64;
        }
        let got: Digest = hash.finalize().into();
        if bytes != size || got != d {
            return Err(cold_cache_error("retained blob digest does not match"));
        }
    }
    Ok(())
}

/// Times one blob is asked for elsewhere after a mirror failed.
const MOST_MIRRORS: u32 = 64;

fn promote_verified_part(part: &Path, blob: &Path) -> io::Result<()> {
    // Windows FlushFileBuffers requires GENERIC_WRITE, even when flushing existing bytes.
    // Open the verified part without creating or truncating it and close before the rename.
    fs::OpenOptions::new().read(true).write(cfg!(windows)).open(part)?.sync_all()?;
    fs::rename(part, blob)
}

fn touch(path: &Path) {
    if let Ok(f) = fs::OpenOptions::new().write(true).open(path) {
        let _ = f.set_modified(SystemTime::now());
    }
}

impl Cache {
    /// Opens (and makes) a cache folder holding at most `limit` bytes of blobs.
    pub fn open(dir: &Path, limit: u64) -> io::Result<Self> {
        for sub in ["blobs", "partial", "servers"] {
            fs::create_dir_all(dir.join(sub))?;
        }
        Ok(Self { dir: dir.to_path_buf(), limit, checked: Default::default() })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn blob_path(&self, d: &Digest) -> PathBuf {
        self.dir.join("blobs").join(hex(d))
    }

    fn part_path(&self, d: &Digest) -> PathBuf {
        self.dir.join("partial").join(format!("{}.part", hex(d)))
    }

    fn server_dir(&self, key: &str) -> io::Result<PathBuf> {
        if key.is_empty() || !key.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')) || key.starts_with('.') {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "bad server key"));
        }
        let d = self.dir.join("servers").join(key);
        fs::create_dir_all(&d)?;
        Ok(d)
    }

    fn read_set(&self, path: &Path, limits: &Limits) -> Option<(Digest, AssetManifest)> {
        let bytes = fs::read(path).ok()?;
        let m = AssetManifest::parse(&bytes, limits).ok()?;
        Some((digest(&bytes), m))
    }

    /// Makes everything kept for `key` come from the server with the key `signer`: sets another one left, or that were
    /// kept before servers signed their lists, are forgotten. Their files stay until the cache needs the room. Call it
    /// before [`Cache::active`], and sync only from [`HttpFetch::signed_by`] that server after it.
    pub fn only_from(&self, key: &str, signer: &[u8; 32]) -> io::Result<()> {
        let _lock = self.lock()?;
        let d = self.server_dir(key)?;
        let note = d.join("signer");
        if fs::read(&note).is_ok_and(|b| b == hex(signer).as_bytes()) {
            return Ok(());
        }
        // The note goes in last, so stopping halfway forgets the rest next time.
        for name in ["signer", "current", "previous", "next", "next.tmp", "swap"] {
            match fs::remove_file(d.join(name)) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
        }
        write_atomic(&note, hex(signer).as_bytes())
    }

    /// The active set for `key`. If the last activation stopped between its two renames, the previous set
    /// is used.
    pub fn active(&self, key: &str) -> Option<ActiveSet> {
        let d = self.server_dir(key).ok()?;
        let limits = Limits { max_file: u64::MAX, max_total: u64::MAX, max_files: usize::MAX };
        let (id, manifest) = self.read_set(&d.join("current"), &limits).or_else(|| self.read_set(&d.join("previous"), &limits))?;
        Some(ActiveSet { id, manifest, blobs: self.dir.join("blobs") })
    }

    /// Checks that a cached blob is whole; a damaged one is deleted.
    fn check_blob(&self, d: &Digest, size: u64) -> Result<bool, SyncError> {
        let p = self.blob_path(d);
        let mut checked = self.checked.lock().unwrap_or_else(|e| e.into_inner());
        match fs::metadata(&p) {
            Err(_) => return Ok(false),
            Ok(m) if m.len() != size => {}
            Ok(m) => {
                let stamp = (m.len(), m.modified().ok());
                if stamp.1.is_some() && checked.get(d) == Some(&stamp) {
                    return Ok(true);
                }
                let (got, _) = digest_file(&p)?;
                if &got == d {
                    checked.insert(*d, stamp);
                    return Ok(true);
                }
            }
        }
        checked.remove(d);
        fs::remove_file(&p)?;
        Err(SyncError::Corrupt(format!("cached blob {}", &hex(d)[..12])))
    }

    /// Marks a blob as just used (its time orders eviction), keeping it known as checked.
    fn touch_blob(&self, d: &Digest) {
        let p = self.blob_path(d);
        touch(&p);
        let mut checked = self.checked.lock().unwrap_or_else(|e| e.into_inner());
        if checked.contains_key(d) {
            if let Ok(m) = fs::metadata(&p) {
                checked.insert(*d, (m.len(), m.modified().ok()));
            }
        }
    }

    /// Downloads one blob into `partial/`, resuming, then checks and moves it into `blobs/`.
    #[allow(clippy::too_many_arguments)] // one blob's download: the cache, its source, and the sync's counters
    fn download(
        &self,
        fetch: &dyn Fetch,
        d: &Digest,
        size: u64,
        name: &str,
        retries: u32,
        report: &mut SyncReport,
        progress: &mut dyn FnMut(&Progress),
        prog: &mut Progress,
    ) -> Result<(), SyncError> {
        let part = self.part_path(d);
        let mut restarted = false;
        let mut tries = 0;
        let mut elsewhere = 0;
        let base = prog.done_bytes;
        loop {
            prog.done_bytes = base;
            let mut have = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
            if have > size {
                fs::remove_file(&part)?;
                have = 0;
            }
            if have < size || size == 0 {
                if have > 0 {
                    report.resumed_bytes += have;
                }
                let mut f = fs::OpenOptions::new().create(true).append(true).open(&part)?;
                prog.done_bytes += have;
                let mut written = have;
                let mut too_long = false;
                let res = fetch.blob(d, size, have, &mut |b| {
                    if written + b.len() as u64 > size {
                        too_long = true;
                        return Err(io::Error::new(io::ErrorKind::InvalidData, "longer than the manifest says"));
                    }
                    f.write_all(b)?;
                    written += b.len() as u64;
                    report.downloaded_bytes += b.len() as u64;
                    prog.done_bytes += b.len() as u64;
                    progress(prog);
                    Ok(())
                });
                drop(f);
                if too_long {
                    fs::remove_file(&part)?;
                    return Err(SyncError::TooLong(name.to_string()));
                }
                match res {
                    Ok(start) if start != have => {
                        // The server ignored the range and sent from `start` (0): what we appended is out of
                        // place. Start over once.
                        fs::remove_file(&part)?;
                        prog.done_bytes = base;
                        if restarted {
                            return Err(SyncError::Corrupt(name.to_string()));
                        }
                        restarted = true;
                        continue;
                    }
                    Ok(_) => {}
                    Err(SyncError::Mirror(_)) if elsewhere < MOST_MIRRORS => {
                        elsewhere += 1;
                        continue;
                    }
                    Err(SyncError::Network(e)) => {
                        prog.done_bytes = base;
                        if tries < retries {
                            tries += 1;
                            continue;
                        }
                        let _ = e;
                        return Err(SyncError::Interrupted(name.to_string()));
                    }
                    Err(e) => {
                        prog.done_bytes = base;
                        return Err(e);
                    }
                }
                let now = fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
                if now < size {
                    prog.done_bytes = base;
                    if tries < retries {
                        tries += 1;
                        continue;
                    }
                    return Err(SyncError::Interrupted(name.to_string()));
                }
            }
            let (got, n) = digest_file(&part)?;
            if &got != d || n != size {
                fs::remove_file(&part)?;
                if fetch.refused(d) {
                    continue; // a mirror's doing: what it sent isn't there any more, and the server is asked
                }
                if !restarted && have > 0 {
                    // The kept part may be what was wrong (from an older file); fetch it whole once.
                    restarted = true;
                    continue;
                }
                return Err(SyncError::Corrupt(name.to_string()));
            }
            let blob = self.blob_path(d);
            promote_verified_part(&part, &blob)?;
            if let Ok(m) = fs::metadata(&blob) {
                self.checked.lock().unwrap_or_else(|e| e.into_inner()).insert(*d, (m.len(), m.modified().ok()));
            }
            prog.done_bytes = base + size;
            return Ok(());
        }
    }

    /// Holds the cache folder for this process: two games (or a game and a tool) on one PC share the cache, and
    /// the second waits while the first changes it. The system lets go if the process dies.
    fn lock(&self) -> io::Result<fs::File> {
        let f = fs::OpenOptions::new().create(true).truncate(false).write(true).open(self.dir.join("lock"))?;
        f.lock()?;
        Ok(f)
    }

    /// Fetches the server's manifest and makes it the active set for `key` (see the module docs). Another
    /// process syncing into the same folder is waited for.
    pub fn sync(&self, fetch: &dyn Fetch, key: &str, opts: &SyncOptions, progress: &mut dyn FnMut(&Progress)) -> Result<SyncReport, SyncError> {
        let _lock = self.lock()?;
        if self.rollback_pending()? {
            return Err(SyncError::RollbackPending);
        }
        let sdir = self.server_dir(key)?;
        let text = fetch.manifest()?;
        let manifest = AssetManifest::parse(&text, &opts.limits).map_err(SyncError::Manifest)?;
        let need = manifest.unique_bytes();
        if need > self.limit {
            return Err(SyncError::Oversized { need, limit: self.limit });
        }
        let id = digest(&text);
        let blobs = manifest.blobs();
        let mut report = SyncReport { id, files: manifest.files.len(), blobs: blobs.len(), ..Default::default() };
        let mut prog = Progress { total_bytes: need, files_total: blobs.len(), ..Default::default() };
        for (d, size) in &blobs {
            let name = manifest
                .files
                .iter()
                .find(|f| &f.digest == d)
                .map(|f| format!("{}/{}", f.resource, f.path))
                .unwrap_or_default();
            prog.current = name.clone();
            match self.check_blob(d, *size) {
                Ok(true) => {
                    report.hits += 1;
                    prog.done_bytes += size;
                }
                Ok(false) => self.download(fetch, d, *size, &name, opts.retries, &mut report, progress, &mut prog)?,
                Err(SyncError::Corrupt(_)) => {
                    report.repaired += 1;
                    self.download(fetch, d, *size, &name, opts.retries, &mut report, progress, &mut prog)?;
                }
                Err(e) => return Err(e),
            }
            prog.files_done += 1;
            progress(&prog);
            self.touch_blob(d);
        }
        // Every blob is in place and checked: activate.
        let current = sdir.join("current");
        let already = fs::read(&current).map(|b| digest(&b) == id).unwrap_or(false);
        if !already {
            let next = sdir.join("next");
            write_atomic(&next, &text)?;
            if current.exists() {
                fs::rename(&current, sdir.join("previous"))?;
            }
            fs::rename(&next, &current)?;
            report.activated = true;
        }
        report.evicted = self.evict_locked();
        Ok(report)
    }

    /// Makes the previous set active again (and the current one previous), after checking that all its
    /// files are still cached and whole.
    pub fn rollback(&self, key: &str) -> Result<ActiveSet, SyncError> {
        let _lock = self.lock()?;
        if self.rollback_pending()? {
            return Err(SyncError::RollbackPending);
        }
        let sdir = self.server_dir(key)?;
        let prev = sdir.join("previous");
        let limits = Limits { max_file: u64::MAX, max_total: u64::MAX, max_files: usize::MAX };
        let (id, manifest) = self.read_set(&prev, &limits).ok_or_else(|| SyncError::NoPrevious("no earlier set is kept".into()))?;
        for (d, size) in manifest.blobs() {
            match self.check_blob(&d, size) {
                Ok(true) => {}
                _ => return Err(SyncError::NoPrevious(format!("blob {} of the earlier set is gone or damaged", &hex(&d)[..12]))),
            }
        }
        let current = sdir.join("current");
        let swap = sdir.join("swap");
        if current.exists() {
            fs::rename(&current, &swap)?;
        }
        fs::rename(&prev, &current)?;
        if swap.exists() {
            fs::rename(&swap, &prev)?;
        }
        Ok(ActiveSet { id, manifest, blobs: self.dir.join("blobs") })
    }

    /// Verify the cache's selected active manifest and every named blob without repair.
    /// Selection prefers current and considers previous only if current is absent or
    /// has invalid manifest syntax. Unreadable/oversized manifests and invalid blobs
    /// are refused, not a reason to switch to another set. The cache and its parent
    /// must be trusted. Success is an observation under lock, not a lease on its files.
    pub fn verify_active(dir: &Path, addr: SocketAddr) -> io::Result<Option<ActiveSet>> {
        let (_lock, sdir, blobs) = cold_cache(dir, addr)?;
        let Some(sdir) = sdir else { return Ok(None); };
        for name in ["current", "previous"] {
            let path = sdir.join(name);
            if marker(&path)?.is_none() {
                continue;
            }
            match cold_manifest(&path)? {
                Ok((id, manifest)) => {
                    verify_cold_blobs(&blobs, [&manifest])?;
                    return Ok(Some(ActiveSet { id, manifest, blobs }));
                }
                Err(ManifestError::TooLarge(_) | ManifestError::TooManyFiles(_) |
                    ManifestError::FileTooLarge(..) | ManifestError::TotalTooLarge(_)) => {
                    return Err(cold_cache_error("selected manifest exceeds verification limit"));
                }
                Err(_) => {}
            }
        }
        Ok(None)
    }

    /// Repair only the intermediate states produced by an interrupted manual rollback.
    /// The existing cache and its parent must be trusted and must not be edited concurrently
    /// except by cooperating cache processes. This makes no power-loss durability guarantee.
    pub fn recover_rollback(dir: &Path, addr: SocketAddr) -> io::Result<RollbackRecovery> {
        let (_lock, sdir, blobs) = cold_cache(dir, addr)?;
        let Some(sdir) = sdir else { return Ok(RollbackRecovery::NothingToRecover); };
        let swap = sdir.join("swap");
        if marker(&swap)?.is_none() {
            return Ok(RollbackRecovery::NothingToRecover);
        }
        if marker(&sdir.join("next"))?.is_some() || marker(&sdir.join("next.tmp"))?.is_some() {
            return Err(cold_cache_error("rollback state also contains an activation marker"));
        }
        let current = sdir.join("current");
        let previous = sdir.join("previous");
        let (other, destination, result) = match (marker(&current)?, marker(&previous)?) {
            (None, Some(_)) => (&previous, &current, RollbackRecovery::RestoredCurrent),
            (Some(_), None) => (&current, &previous, RollbackRecovery::RestoredPrevious),
            _ => return Err(cold_cache_error("ambiguous rollback state")),
        };

        let (_, first) = cold_manifest(&swap)?.map_err(|_| cold_cache_error("invalid or oversized rollback manifest"))?;
        let (_, second) = cold_manifest(other)?.map_err(|_| cold_cache_error("invalid or oversized rollback manifest"))?;
        verify_cold_blobs(&blobs, [&first, &second])?;

        // No other cooperating process can create this destination while the lock is held.
        if marker(destination)?.is_some() {
            return Err(cold_cache_error("rollback destination already exists"));
        }
        fs::rename(swap, destination)?;
        Ok(result)
    }

    /// Finish only the ordinary activation phase after current was moved to previous.
    /// The trusted cache must not be edited concurrently except by cooperating
    /// cache processes. This neither repairs files nor promises power-loss durability.
    pub fn finish_activation(dir: &Path, addr: SocketAddr, expected: Digest) -> io::Result<Digest> {
        let (_lock, sdir, blobs) = cold_cache(dir, addr)?;
        let sdir = sdir.ok_or_else(|| cold_cache_error("no cached server namespace"))?;
        let current = sdir.join("current");
        let previous = sdir.join("previous");
        let next = sdir.join("next");
        if marker(&current)?.is_some() || marker(&previous)?.is_none() || marker(&next)?.is_none()
            || marker(&sdir.join("swap"))?.is_some() || marker(&sdir.join("next.tmp"))?.is_some()
        {
            return Err(cold_cache_error("not the supported interrupted activation phase"));
        }
        let (_, retained) = cold_manifest(&previous)?
            .map_err(|_| cold_cache_error("invalid or oversized previous manifest"))?;
        let (id, staged) = cold_manifest(&next)?
            .map_err(|_| cold_cache_error("invalid or oversized staged manifest"))?;
        if id != expected {
            return Err(cold_cache_error("staged manifest does not match the expected digest"));
        }
        verify_cold_blobs(&blobs, [&retained, &staged])?;
        // The existing cooperative cache lock excludes all other stock writers.
        if marker(&current)?.is_some() {
            return Err(cold_cache_error("activation destination already exists"));
        }
        fs::rename(next, current)?;
        Ok(id)
    }

    fn server_entries(&self) -> io::Result<fs::ReadDir> {
        fs::read_dir(self.dir.join("servers"))
    }

    /// Blobs every kept set (any server's `current` and `previous`) needs.
    fn pinned(&self) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        let limits = Limits { max_file: u64::MAX, max_total: u64::MAX, max_files: usize::MAX };
        if let Ok(rd) = self.server_entries() {
            for s in rd.flatten() {
                for f in ["current", "previous", "next"] {
                    if let Some((_, m)) = self.read_set(&s.path().join(f), &limits) {
                        out.extend(m.files.iter().map(|f| hex(&f.digest)));
                    }
                }
            }
        }
        out
    }

    // Shared blobs mean even a different server's sync could grow this cache or
    // evict needed data. Check fixed names only, under the root lock.
    fn rollback_pending(&self) -> io::Result<bool> {
        for entry in self.server_entries()? {
            let s = entry?;
            let kind = s.file_type()?;
            if kind.is_symlink() {
                return Err(cold_cache_error("unexpected linked cache namespace"));
            }
            if kind.is_dir() && marker(&s.path().join("swap"))?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Deletes least-recently-used blobs no kept set needs until the cache is under its limit, and parts
    /// no kept set needs.
    pub fn evict(&self) -> EvictReport {
        let Ok(_lock) = self.lock() else { return EvictReport { deferred: true, ..Default::default() }; };
        if !matches!(self.rollback_pending(), Ok(false)) {
            return EvictReport { deferred: true, ..Default::default() };
        }
        self.evict_locked()
    }

    fn evict_locked(&self) -> EvictReport {
        let pinned = self.pinned();
        let mut report = EvictReport::default();
        let mut blobs: Vec<(SystemTime, u64, PathBuf, String)> = Vec::new();
        if let Ok(rd) = fs::read_dir(self.dir.join("blobs")) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned();
                if let Ok(m) = e.metadata() {
                    blobs.push((m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len(), e.path(), name));
                }
            }
        }
        let mut total: u64 = blobs.iter().map(|b| b.1).sum();
        if let Ok(rd) = fs::read_dir(self.dir.join("partial")) {
            for e in rd.flatten() {
                total += e.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
        blobs.sort_by_key(|b| b.0);
        for (_, len, path, name) in blobs {
            if total <= self.limit {
                break;
            }
            if pinned.contains(&name) {
                continue;
            }
            if fs::remove_file(&path).is_ok() {
                total -= len;
                report.removed += 1;
                report.freed += len;
            }
        }
        if total > self.limit {
            // Unfinished parts go next: they can be fetched again.
            if let Ok(rd) = fs::read_dir(self.dir.join("partial")) {
                for e in rd.flatten() {
                    if total <= self.limit {
                        break;
                    }
                    let len = e.metadata().map(|m| m.len()).unwrap_or(0);
                    if fs::remove_file(e.path()).is_ok() {
                        total -= len;
                        report.removed += 1;
                        report.freed += len;
                    }
                }
            }
        }
        report.kept = total;
        report.over_limit = total > self.limit;
        report
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn normal_cache_files_promote_replace_and_unlock() -> io::Result<()> {
        static SERIAL: AtomicU32 = AtomicU32::new(0);
        struct Scratch(PathBuf);
        impl Drop for Scratch {
            fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
        }
        let root = loop {
            let n = SERIAL.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("sixm-cache-files-{}-{n}", std::process::id()));
            match fs::create_dir(&path) {
                Ok(()) => break Scratch(path),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        };
        let cache = Cache::open(&root.0.join("cache"), 4096)?;
        let lock = cache.lock()?;
        let bytes = b"ordinary cache file";
        let id = digest(bytes);
        let part = cache.part_path(&id);
        let blob = cache.blob_path(&id);
        {
            let mut f = fs::OpenOptions::new().create_new(true).append(true).open(&part)?;
            f.write_all(bytes)?;
        }
        assert_eq!(digest_file(&part)?, (id, bytes.len() as u64));
        promote_verified_part(&part, &blob)?;
        assert_eq!(fs::read(&blob)?, bytes);
        assert!(!part.exists());

        let marker = cache.server_dir("local")?.join("current");
        write_atomic(&marker, b"first")?;
        write_atomic(&marker, b"second")?;
        assert_eq!(fs::read(marker)?, b"second");
        assert_eq!(promote_verified_part(&part, &blob).unwrap_err().kind(), io::ErrorKind::NotFound);
        assert_eq!(fs::read(blob)?, bytes);
        assert!(!part.exists());
        drop(lock);
        let later = fs::OpenOptions::new().write(true).open(cache.dir().join("lock"))?;
        later.try_lock().expect("dropping the first file releases the cache lock");
        Ok(())
    }
}
