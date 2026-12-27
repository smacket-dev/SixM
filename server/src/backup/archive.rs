//! Writing, listing and checking backup archives.
//!
//! ```text
//! config.toml                    the server's config
//! cfg/<path>.cfg                 server.cfg and the other .cfg files in the server's folder
//! resources/<path>               the resources folder
//! bans/sixm-bans.txt, bans/sixm-allowlist.txt
//! kvp/<file>.kvp                 resources' key-value stores
//! key/sixm-server.key, key/sixm-server.identity
//! sixm-backup.txt                the manifest: parts, notes, and every file's SHA-256 and size
//! ```
//!
//! An archive may come from anywhere (a disk that went bad, a stranger), so reading one trusts nothing: only the
//! names above, no path that could leave its folder, no links, sizes counted while unpacking, and exactly the files
//! the manifest lists. The hashes find damage. They don't say who made the archive.

use std::collections::{BTreeMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::{private_dir, sync_dir, Kind, Part, Settings, Sources, DIR, KVP_DIR, SCOPE_FILE};
use crate::admin::{ALLOWLIST_FILE, BANS_FILE, REQUESTS_FILE};
use crate::directory::KEY_FILE;
use crate::Config;

pub const MANIFEST: &str = "sixm-backup.txt";
const FORMAT: &str = "sixm-backup 1";
/// Most files in one backup.
pub const MAX_FILES: usize = 100_000;
const MAX_MANIFEST: u64 = 32 << 20;
/// Longest path in an archive, in bytes.
const MAX_PATH: usize = 1024;
/// Notes kept word for word; the rest are counted.
const MAX_NOTES: usize = 20;
/// Largest config or `.cfg` file taken.
const MAX_CONFIG: u64 = 1 << 20;

/// One archive in [`DIR`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub file: String,
    pub kind: Kind,
    /// Unix seconds, from the name (another file's: its modification time).
    pub at: u64,
    pub bytes: u64,
}

/// A finished backup.
#[derive(Clone, Debug)]
pub struct Made {
    pub file: String,
    pub files: usize,
    pub bytes: u64,
    pub notes: Vec<String>,
}

impl Made {
    pub fn summary(&self) -> String {
        format!("{} made: {} files, {} KiB. It holds this server's key and passwords: keep it private.", self.file, self.files, self.bytes.div_ceil(1024))
    }
}

/// A file named in the manifest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub sha256: String,
    pub size: u64,
}

/// A checked archive.
#[derive(Clone, Debug, Default)]
pub struct Contents {
    pub created: u64,
    pub server: String,
    pub parts: Vec<Part>,
    pub notes: Vec<String>,
    pub files: BTreeMap<String, Entry>,
}

impl Contents {
    pub fn bytes(&self) -> u64 {
        self.files.values().map(|e| e.size).sum()
    }
}

// ---------- names ----------

/// `20261223-114501` for a Unix time, in UTC.
pub fn stamp(unix: u64) -> String {
    // Howard Hinnant's `civil_from_days`.
    let z = (unix / 86_400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    let s = unix % 86_400;
    format!("{y:04}{m:02}{d:02}-{:02}{:02}{:02}", s / 3600, s / 60 % 60, s % 60)
}

fn parse_stamp(s: &str) -> Option<u64> {
    let (d, t) = s.split_once('-')?;
    if d.len() != 8 || t.len() != 6 || !s.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
        return None;
    }
    let n = |s: &str| s.parse::<u32>().ok();
    let days = crate::restart::days_from_civil(i64::from(n(&d[..4])?), n(&d[4..6])?, n(&d[6..])?);
    let secs = n(&t[..2])? * 3600 + n(&t[2..4])? * 60 + n(&t[4..])?;
    u64::try_from(days * 86_400 + i64::from(secs)).ok()
}

/// The kind and time in a name this server gave: `sixm-backup-20261223-114501Z-manual.zip`, or `...-manual-2.zip`.
fn parse_name(file: &str) -> Option<(Kind, u64)> {
    let rest = file.strip_prefix("sixm-backup-")?.strip_suffix(".zip")?;
    let (at, kind) = (rest.get(..15)?, rest.get(15..)?.strip_prefix("Z-")?);
    let kind = [Kind::Manual, Kind::Scheduled, Kind::BeforeRestore].into_iter().find(|k| {
        kind.strip_prefix(k.name()).is_some_and(|n| n.is_empty() || n.strip_prefix('-').is_some_and(|n| n.parse::<u8>().is_ok()))
    })?;
    Some((kind, parse_stamp(at)?))
}

/// `file` is a plain `.zip` name: no folders, nothing hidden.
fn archive_name(file: &str) -> bool {
    file.len() <= 128
        && file.ends_with(".zip")
        && !file.starts_with('.')
        && file.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// The archive `file` in the server folder's [`DIR`]: a regular file, never a link.
pub fn find(dir: &Path, file: &str) -> Result<PathBuf, String> {
    let path = dir.join(DIR).join(file);
    if archive_name(file) && fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) {
        Ok(path)
    } else {
        Err("no such backup".into())
    }
}

/// Every archive, newest first.
pub fn list(dir: &Path) -> Vec<Listed> {
    let mut v: Vec<Listed> = fs::read_dir(dir.join(DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let file = e.file_name().into_string().ok().filter(|f| archive_name(f))?;
            let m = fs::symlink_metadata(e.path()).ok().filter(|m| m.is_file())?;
            let (kind, at) = parse_name(&file).unwrap_or_else(|| {
                let at = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
                (Kind::Other, at)
            });
            Some(Listed { file, kind, at, bytes: m.len() })
        })
        .collect();
    v.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| b.file.cmp(&a.file)));
    v
}

/// When the newest of `kind` was made. One from after `now` (made while the clock was wrong) doesn't count.
pub fn newest(dir: &Path, kind: Kind, now: u64) -> Option<u64> {
    list(dir).into_iter().find(|l| l.kind == kind && l.at <= now).map(|l| l.at)
}

pub fn delete(dir: &Path, file: &str) -> Result<(), String> {
    fs::remove_file(find(dir, file)?).map_err(|e| format!("can't delete {file}: {e}"))
}

/// Deletes all but the newest `keep` of `kind`. Returns what could not be deleted. Ones from after `now` go first, so
/// a clock that was wrong once doesn't push out the good ones.
fn prune(dir: &Path, kind: Kind, keep: usize, now: u64) -> Vec<String> {
    let mut all: Vec<Listed> = list(dir).into_iter().filter(|l| l.kind == kind).collect();
    all.sort_by_key(|l| l.at > now);
    all.into_iter().skip(keep).filter_map(|l| delete(dir, &l.file).err()).collect()
}

/// Which part a file in an archive belongs to, or why it can't be there.
pub fn part_of(path: &str) -> Result<Part, String> {
    let bad = |why: &str| Err(format!("the archive has {:?}, {why}", path.chars().take(80).collect::<String>()));
    if path.len() > MAX_PATH || path.contains(['\\', ':', '*', '?', '"', '<', '>', '|']) || path.chars().any(char::is_control) {
        return bad("a file name that isn't allowed");
    }
    let parts: Vec<&str> = path.split('/').collect();
    if parts.iter().any(|p| !plain_name(p)) {
        return bad("an unsafe path");
    }
    match parts.as_slice() {
        ["config.toml"] => Ok(Part::Config),
        // A folder of the server's own (sixm-kvp, sixm-updates, ...) is no place for a .cfg file.
        ["cfg", first, ..] if parts.len() <= 6 && path.ends_with(".cfg") && !first.to_ascii_lowercase().starts_with("sixm-") => Ok(Part::Config),
        ["cfg", crate::convar::ARCHIVE_FILE] => Ok(Part::Config),
        ["resources", _, ..] => Ok(Part::Resources),
        ["bans", f] if [BANS_FILE, ALLOWLIST_FILE, REQUESTS_FILE].contains(f) => Ok(Part::Bans),
        ["kvp", f] if f.strip_suffix(".kvp").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'%'))) => Ok(Part::Kvp),
        ["key", f] if [KEY_FILE, SCOPE_FILE].contains(f) => Ok(Part::Key),
        _ => bad("which isn't part of a SixM backup"),
    }
}

/// One path component every system can hold as it is written.
fn plain_name(p: &str) -> bool {
    let stem = p.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.ends_with(|c: char| c.is_ascii_digit()));
    !p.is_empty() && !device && !p.ends_with(['.', ' '])
}

// ---------- making one ----------

/// The resources folder `value` names, when it is a folder of its own inside the server's folder. Links are refused:
/// a restore replaces the folder by renaming it.
pub fn resources_folder(dir: &Path, value: &str) -> Result<PathBuf, String> {
    let clean = sixm_resources::files::clean_path(super::tidy(value)).map_err(|_| "the resources folder is outside the server's folder".to_string())?;
    let first = clean.split('/').next().unwrap_or_default().to_ascii_lowercase();
    if first.starts_with("sixm-") || [crate::crash::DIR, crate::captures::SCREENSHOT_DIR].contains(&first.as_str()) || !clean.split('/').all(plain_name) {
        return Err("the resources folder has a name SixM uses itself".into());
    }
    let mut at = dir.to_path_buf();
    for part in clean.split('/') {
        at.push(part);
        if fs::symlink_metadata(&at).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err("the resources folder is a link".into());
        }
    }
    Ok(at)
}

struct Writer {
    zip: zip::ZipWriter<File>,
    files: BTreeMap<String, Entry>,
    notes: Vec<String>,
    more_notes: usize,
    left: u64,
    limit_mib: u64,
}

impl Writer {
    fn note(&mut self, n: String) {
        if self.notes.len() < MAX_NOTES { self.notes.push(n) } else { self.more_notes += 1 }
    }

    /// Copies `from` in as `name`, a `.cfg` file without the database's address and password. What can't be read is noted, and the backup goes on.
    fn file(&mut self, name: &str, from: &Path) -> Result<(), String> {
        let shown = name.to_string();
        if part_of(name).is_err() || name.len() > MAX_PATH {
            self.note(format!("left out: {shown:?} has a name that isn't kept"));
            return Ok(());
        }
        let Ok(f) = File::open(from) else {
            self.note(format!("left out: {shown} can't be read"));
            return Ok(());
        };
        let long = f.metadata().is_ok_and(|m| m.len() > 0xF000_0000);
        let mut f: Box<dyn Read> = Box::new(f);
        if name.to_ascii_lowercase().ends_with(".cfg") {
            let mut text = Vec::new();
            f.take(self.left + 1).read_to_end(&mut text).map_err(|e| format!("can't read {shown}: {e}"))?;
            f = Box::new(io::Cursor::new(super::database::strip(&text).unwrap_or(text)));
        }
        if self.files.len() >= MAX_FILES {
            return Err(format!("this server has more than {MAX_FILES} files to back up"));
        }
        let io = |e: io::Error| format!("can't write the backup: {e}");
        self.zip.start_file(name, options().large_file(long)).map_err(|e| format!("can't write the backup: {e}"))?;
        let (mut hash, mut size, mut buf) = (Sha256::new(), 0u64, vec![0u8; 64 * 1024]);
        loop {
            let n = f.read(&mut buf).map_err(|e| format!("can't read {shown}: {e}"))?;
            if n == 0 {
                break;
            }
            size += n as u64;
            self.left = self.left.checked_sub(n as u64).ok_or_else(|| format!("this server's files take more than {} MiB (backup_max_mib)", self.limit_mib))?;
            hash.update(&buf[..n]);
            self.zip.write_all(&buf[..n]).map_err(io)?;
        }
        self.files.insert(name.to_string(), Entry { sha256: crate::dashboard::auth::hex(&hash.finalize()), size });
        Ok(())
    }

    /// Every file under `from` as `name/...`. Links and special files are noted, not followed.
    fn folder(&mut self, name: &str, from: &Path, depth: usize) -> Result<(), String> {
        let read = fs::read_dir(from).and_then(|d| d.collect::<io::Result<Vec<_>>>());
        let Ok(mut entries) = read else {
            self.note(format!("left out: the folder {name} can't be read"));
            return Ok(());
        };
        if depth > 64 {
            self.note(format!("left out: {name} is nested too deeply"));
            return Ok(());
        }
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let Ok(part) = e.file_name().into_string() else {
                self.note(format!("left out: a file in {name} whose name isn't Unicode"));
                continue;
            };
            let at = format!("{name}/{part}");
            match e.file_type() {
                Ok(t) if t.is_dir() => self.folder(&at, &e.path(), depth + 1)?,
                Ok(t) if t.is_file() => self.file(&at, &e.path())?,
                _ => self.note(format!("left out: {at} is a link or a special file")),
            }
        }
        Ok(())
    }
}

fn options() -> zip::write::SimpleFileOptions {
    zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated)
}

fn is_file(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok_and(|m| m.is_file())
}

/// Makes a backup, reads it back, and then deletes the oldest ones of its kind over the limit. A failed one leaves no
/// file.
pub fn create(src: &Sources, set: &Settings, kind: Kind, now: u64) -> Result<Made, String> {
    let dir = src.dir.join(DIR);
    private_dir(&dir).map_err(|e| format!("can't make {DIR}: {e}"))?;
    let part = dir.join(".making.part");
    let _ = fs::remove_file(&part);
    let made = write(src, set, &part, now).and_then(|(files, notes)| {
        // What can't be read back is not a backup.
        let found = read(&part, set, None).map_err(|e| format!("the new backup did not check out: {e}"))?;
        let bytes = found.bytes();
        let name = (1..=99)
            .map(|n| format!("sixm-backup-{}Z-{}{}.zip", stamp(now), kind.name(), if n > 1 { format!("-{n}") } else { String::new() }))
            .find(|n| fs::symlink_metadata(dir.join(n)).is_err())
            .ok_or("too many backups in one second")?;
        fs::rename(&part, dir.join(&name)).map_err(|e| format!("can't finish the backup: {e}"))?;
        sync_dir(&dir);
        Ok(Made { file: name, files, bytes, notes })
    });
    if made.is_err() {
        let _ = fs::remove_file(&part);
    }
    let mut made = made?;
    made.notes.extend(prune(&src.dir, kind, set.keep, now));
    Ok(made)
}

fn write(src: &Sources, set: &Settings, to: &Path, now: u64) -> Result<(usize, Vec<String>), String> {
    let io = |e: io::Error| format!("can't write the backup: {e}");
    let mut open = OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    let file = open.open(to).map_err(io)?;
    // Before anything secret is in it.
    let open_to_others = revived_net::identity::restrict(to).err();
    let mut w = Writer { zip: zip::ZipWriter::new(file), files: BTreeMap::new(), notes: Vec::new(), more_notes: 0, left: set.max_mib << 20, limit_mib: set.max_mib };
    if let Some(e) = open_to_others {
        w.note(format!("can't limit who may read the backup ({e}); keep other people out of {DIR}"));
    }
    let mut parts = Vec::new();

    let text = fs::read_to_string(&src.config).ok();
    let config = text.as_deref().and_then(|t| Config::parse(t).ok());
    let mut cfgs: Vec<String> = fs::read_dir(&src.dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| is_file(&e.path()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| n.ends_with(".cfg"))
        .collect();
    if text.is_some() {
        parts.push(Part::Config);
        w.file("config.toml", &src.config)?;
        if config.is_none() {
            w.note("the config has a mistake, so its server_cfg and resources folder aren't known: resources were left out".into());
        }
    }
    if let Some(c) = config.as_ref().filter(|c| !c.server_cfg.is_empty()) {
        match sixm_resources::files::clean_path(super::tidy(&c.server_cfg)) {
            Ok(p) if part_of(&format!("cfg/{p}")).is_ok() && is_file(&src.dir.join(&p)) => cfgs.push(p),
            _ => w.note("left out: server_cfg isn't a .cfg file in the server's folder".into()),
        }
    }
    cfgs.sort();
    cfgs.dedup();
    if parts.contains(&Part::Config) {
        for c in &cfgs {
            w.file(&format!("cfg/{c}"), &src.dir.join(c))?;
        }
    }
    if let Some(c) = config.as_ref().filter(|c| !c.resources.is_empty()) {
        match resources_folder(&src.dir, &c.resources) {
            Ok(at) if at.is_dir() => {
                parts.push(Part::Resources);
                w.folder("resources", &at, 0)?;
            }
            Ok(_) => w.note("left out: the resources folder doesn't exist".into()),
            Err(e) => w.note(format!("left out: {e}")),
        }
    }
    parts.push(Part::Bans);
    for f in [BANS_FILE, ALLOWLIST_FILE, REQUESTS_FILE] {
        if is_file(&src.dir.join(f)) {
            w.file(&format!("bans/{f}"), &src.dir.join(f))?;
        }
    }
    parts.push(Part::Kvp);
    let mut stores: Vec<String> =
        fs::read_dir(src.dir.join(KVP_DIR)).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| n.ends_with(".kvp")).collect();
    stores.sort();
    for s in stores {
        // An append-only log: a copy taken during a write ends in an unfinished record, which the server cuts off
        // when it opens the store.
        if !store_ok(&src.dir.join(KVP_DIR).join(&s)) {
            w.note(format!("{KVP_DIR}/{s} is damaged: stored data can't be restored from this backup"));
        }
        w.file(&format!("kvp/{s}"), &src.dir.join(KVP_DIR).join(&s))?;
    }
    if is_file(&src.dir.join(KEY_FILE)) {
        parts.push(Part::Key);
        for f in [KEY_FILE, SCOPE_FILE] {
            if is_file(&src.dir.join(f)) {
                w.file(&format!("key/{f}"), &src.dir.join(f))?;
            }
        }
    }

    if w.more_notes > 0 {
        let n = w.more_notes;
        w.notes.push(format!("and {n} more"));
    }
    let mut m = format!("{FORMAT}\ncreated {now}\nserver {}\nparts {}\n", env!("CARGO_PKG_VERSION"), parts.iter().map(|p| p.name()).collect::<Vec<_>>().join(" "));
    for n in &w.notes {
        m.push_str(&format!("note {}\n", n.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>()));
    }
    for (p, e) in &w.files {
        m.push_str(&format!("file {} {} {p}\n", e.sha256, e.size));
    }
    w.zip.start_file(MANIFEST, options()).map_err(|e| format!("can't write the backup: {e}"))?;
    w.zip.write_all(m.as_bytes()).map_err(io)?;
    let file = w.zip.finish().map_err(|e| format!("can't write the backup: {e}"))?;
    file.sync_all().map_err(io)?;
    Ok((w.files.len(), w.notes))
}

// ---------- reading one ----------

fn parse_manifest(text: &str) -> Result<Contents, String> {
    let bad = || "its file list is damaged".to_string();
    let mut lines = text.lines();
    match lines.next() {
        Some(FORMAT) => {}
        Some(l) if l.starts_with("sixm-backup ") => return Err("it was made by a newer SixM server".into()),
        _ => return Err(bad()),
    }
    let mut c = Contents::default();
    for l in lines {
        let (word, rest) = l.split_once(' ').ok_or_else(bad)?;
        match word {
            "created" => c.created = rest.parse().map_err(|_| bad())?,
            "server" => c.server = rest.chars().filter(|c| !c.is_control()).take(40).collect(),
            "parts" => {
                for p in rest.split(' ') {
                    let p = Part::parse(p).filter(|p| !c.parts.contains(p)).ok_or_else(bad)?;
                    c.parts.push(p);
                }
            }
            "note" if c.notes.len() <= MAX_NOTES => c.notes.push(rest.chars().filter(|c| !c.is_control()).take(300).collect()),
            "file" => {
                let mut f = rest.splitn(3, ' ');
                let (Some(sha), Some(size), Some(path)) = (f.next(), f.next(), f.next()) else { return Err(bad()) };
                if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) || c.files.len() >= MAX_FILES {
                    return Err(bad());
                }
                let part = part_of(path)?;
                if !c.parts.contains(&part) {
                    return Err(bad());
                }
                let e = Entry { sha256: sha.to_ascii_lowercase(), size: size.parse().map_err(|_| bad())? };
                if c.files.insert(path.to_string(), e).is_some() {
                    return Err(format!("the archive has {path:?} twice"));
                }
            }
            _ => return Err(bad()),
        }
    }
    if c.parts.is_empty() || c.parts.contains(&Part::Config) != c.files.contains_key("config.toml") {
        return Err(bad());
    }
    Ok(c)
}

/// No two files land on one name (ignoring case, as Windows does), and none is also a folder.
fn check_layout(c: &Contents) -> Result<(), String> {
    let fold = |s: &str| if cfg!(windows) { s.to_lowercase() } else { s.to_string() };
    let (mut files, mut folders) = (HashSet::new(), HashSet::new());
    for p in c.files.keys() {
        let p = fold(p);
        folders.extend(p.match_indices('/').map(|(i, _)| p[..i].to_string()));
        if !files.insert(p.clone()) {
            return Err(format!("the archive has {p:?} twice"));
        }
    }
    match files.intersection(&folders).next() {
        Some(n) => Err(format!("the archive has {n:?} as a file and as a folder")),
        None => Ok(()),
    }
}

/// Reads a whole archive and checks every file against its list. With `to`, also unpacks it there (a folder that is
/// empty and ours). Nothing outside `to` is ever written, and on an error `to` is only good for deleting.
pub fn read(path: &Path, set: &Settings, to: Option<&Path>) -> Result<Contents, String> {
    let limit = set.max_mib << 20;
    let too_big = || format!("it unpacks to more than {} MiB (backup_max_mib)", set.max_mib);
    let zip_err = |e: zip::result::ZipError| format!("it is damaged or not a zip archive: {e}");
    let f = File::open(path).map_err(|e| format!("can't open it: {e}"))?;
    if f.metadata().map_err(|e| format!("can't open it: {e}"))?.len() > limit.saturating_add(MAX_MANIFEST) {
        return Err(too_big());
    }
    let mut z = zip::ZipArchive::new(f).map_err(zip_err)?;
    if z.len() > MAX_FILES + 1 {
        return Err("it has too many files".into());
    }
    let contents = {
        let m = z.by_name(MANIFEST).map_err(|_| format!("it isn't a SixM backup (no {MANIFEST})"))?;
        let mut text = String::new();
        m.take(MAX_MANIFEST + 1).read_to_string(&mut text).map_err(|_| "its file list is damaged")?;
        if text.len() as u64 > MAX_MANIFEST {
            return Err("its file list is too long".into());
        }
        parse_manifest(&text)?
    };
    check_layout(&contents)?;
    // Refused from the list alone, before unpacking anything.
    let mut total = 0u64;
    for e in contents.files.values() {
        total = total.checked_add(e.size).filter(|t| *t <= limit).ok_or_else(too_big)?;
    }
    if z.len() != contents.files.len() + 1 {
        return Err("it doesn't hold exactly the files it lists".into());
    }
    let mut buf = vec![0u8; 64 * 1024];
    for i in 0..z.len() {
        let mut e = z.by_index(i).map_err(zip_err)?;
        let name = e.name().map_err(zip_err)?.into_owned();
        if name == MANIFEST {
            continue;
        }
        let want = contents.files.get(&name).ok_or("it doesn't hold exactly the files it lists")?;
        if e.is_symlink() || e.is_dir() {
            return Err(format!("{name:?} is a link or a folder, not a file"));
        }
        let mut out = match to {
            Some(to) => Some(new_file(&to.join(&name), !name.starts_with("resources/")).map_err(|e| format!("can't unpack {name:?}: {e}"))?),
            None => None,
        };
        let (mut hash, mut size) = (Sha256::new(), 0u64);
        loop {
            let n = e.read(&mut buf).map_err(|e| format!("{name:?} is damaged: {e}"))?;
            if n == 0 {
                break;
            }
            size += n as u64;
            // Stops a file that unpacks to more than it said, before it is on the disk.
            if size > want.size {
                return Err(format!("{name:?} is larger than its list says"));
            }
            hash.update(&buf[..n]);
            if let Some(o) = &mut out {
                o.write_all(&buf[..n]).map_err(|e| format!("can't unpack {name:?}: {e}"))?;
            }
        }
        if size != want.size || crate::dashboard::auth::hex(&hash.finalize()) != want.sha256 {
            return Err(format!("{name:?} is damaged (its checksum doesn't match)"));
        }
        if let Some(o) = out {
            o.sync_all().map_err(|e| format!("can't unpack {name:?}: {e}"))?;
        }
    }
    Ok(contents)
}

/// A new file, its folders made. `private`: for this account only.
fn new_file(path: &Path, private: bool) -> io::Result<File> {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p)?;
    }
    let mut open = OpenOptions::new();
    open.write(true).create_new(true);
    #[cfg(not(unix))]
    let _ = private; // the staging folder is inside the server's own
    #[cfg(unix)]
    if private {
        std::os::unix::fs::OpenOptionsExt::mode(&mut open, 0o600);
    }
    open.open(path)
}

/// The server can open this key-value store.
fn store_ok(path: &Path) -> bool {
    use sixm_lua::kvp::{check_cold_backup, BackupCheckError};
    match check_cold_backup(path) {
        // The server cuts an unfinished last record off when it opens the store.
        Ok(()) | Err(BackupCheckError::IncompleteRecord) => true,
        // Made, but nothing was written to it yet.
        Err(BackupCheckError::InvalidHeader) => fs::read(path).is_ok_and(|b| b.len() < 8 && b"SIXMKVP1".starts_with(&b)),
        Err(_) => false,
    }
}

/// Checks what the server would check at its start, on the unpacked files in `at` of the chosen `parts`: the config,
/// bans, stores and key.
pub fn check_unpacked(at: &Path, c: &Contents, parts: &[Part]) -> Result<Option<Config>, String> {
    let mut config = None;
    let wanted = |p: Part| parts.contains(&p) && c.parts.contains(&p);
    if wanted(Part::Config) {
        if c.files["config.toml"].size > MAX_CONFIG {
            return Err("its config is too large".into());
        }
        let text = fs::read_to_string(at.join("config.toml")).map_err(|_| "its config is not text")?;
        // Only the line: the message may quote a value.
        config = Some(Config::parse(&text).map_err(|e| format!("its config has a mistake in line {}", e.line))?);
    }
    if wanted(Part::Bans) {
        crate::admin::Access::load(at.join("bans").join(BANS_FILE), at.join("bans").join(ALLOWLIST_FILE)).map_err(|_| "its ban list or allowlist is damaged".to_string())?;
    }
    if wanted(Part::Kvp) {
        if let Some(p) = c.files.keys().filter(|p| p.starts_with("kvp/")).find(|p| !store_ok(&at.join(p))) {
            return Err(format!("{p} is not a key-value store"));
        }
    }
    if !wanted(Part::Key) {
        return Ok(config);
    }
    let key = at.join("key").join(KEY_FILE);
    if key.exists() {
        revived_net::identity::Identity::load_or_create(&key).map_err(|_| "its server key can't be read".to_string())?;
    } else {
        return Err("its server key is missing".into());
    }
    let scope = at.join("key").join(SCOPE_FILE);
    if scope.exists() {
        let ok = fs::read_to_string(&scope).is_ok_and(|t| {
            t.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')).is_some_and(|l| revived_net::proto::parse_hex32(l).is_some())
        });
        if !ok {
            return Err(format!("its {SCOPE_FILE} can't be read"));
        }
    }
    Ok(config)
}
