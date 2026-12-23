//! SixM v0.5: add-on vehicles, maps and clothing: which streamed files the game can load, which of them clash, and
//! putting them where the game finds them (docs/sixm/addons.md).
//!
//! GTA VI reads streamed content as "loose resources": a 16-byte `RSC8` header and the unpacked resource. VODKA has
//! no loader for them. vicerpf's mod loader (`vicerpf_mods.dll`, which players install themselves) registers every
//! file under `mods\loose\<mod>\stream\` with the game when it starts. So:
//!
//! - The server checks each `stream/` file's type and header and lists every file name once ([`check`], [`Plan`]).
//! - The player's launcher downloads the set before the game starts and puts it in `mods\loose\!sixm\stream\`
//!   ([`Staging::stage`]), and takes it out when the game closes or before it joins elsewhere ([`Staging::clear`]).
//! - The game client compares what the server sends with what the game loaded ([`status`]).
//!
//! The formats and the loader's behavior come from their public documentation; no code is taken from either.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use crate::cache::ActiveSet;
use crate::manifest::{AssetFile, AssetKind, AssetManifest};
use crate::{hex, Digest};

/// The mod loader's file in VODKA's mods folder.
pub const LOADER_DLL: &str = "vicerpf_mods.dll";
/// Our folder under `mods\loose`. The loader takes folders in name order and the first file of a name wins, so the
/// server's files come before the player's own: everyone on a server sees the same.
pub const FOLDER: &str = "!sixm";
/// Says that [`FOLDER`] is ours, for which server, and what is in it.
pub const MARKER: &str = "sixm-addons.txt";
const MARKER_HEADER: &str = "sixm-addons 1";
/// Most files staged. The loader compares each with every file of the game while it starts.
pub const MAX_ADDONS: usize = 4096;
/// The game's path buffers hold 255 bytes.
const MAX_GAME_PATH: usize = 254;
const MAX_NAME: usize = 128;

/// What a file is for, as players and hosts are told.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    Model,
    Texture,
    Map,
    Animation,
    Other,
}

impl Group {
    fn words(self, n: usize) -> String {
        let (one, many) = match self {
            Group::Model => ("model", "models"),
            Group::Texture => ("texture file", "texture files"),
            Group::Map => ("map file", "map files"),
            Group::Animation => ("animation file", "animation files"),
            Group::Other => ("other file", "other files"),
        };
        format!("{n} {}", if n == 1 { one } else { many })
    }
}

/// A type of file the game streams: its extension and the game's number for it (Xbox Series build 1.0.2.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamType {
    pub ext: &'static str,
    pub code: u32,
    pub group: Group,
}

const fn t(ext: &'static str, code: u32, group: Group) -> StreamType {
    StreamType { ext, code, group }
}

/// Every type that may be loaded. Compiled game scripts (`zscript`) are code and never delivered.
pub const STREAM_TYPES: &[StreamType] = &[
    t("zdr", 2, Group::Model),
    t("zft", 3, Group::Model),
    t("zdd", 4, Group::Model),
    t("ztd", 5, Group::Texture),
    t("zbn", 6, Group::Map),
    t("zbdr", 15, Group::Model),
    t("zbdd", 16, Group::Model),
    t("zbft", 17, Group::Model),
    t("zvert", 18, Group::Model),
    t("zcd", 67, Group::Animation),
    t("zpm", 70, Group::Animation),
    t("zpt", 72, Group::Other),
    t("zmap", 73, Group::Map),
    t("ztyp", 74, Group::Map),
    t("zad", 78, Group::Animation),
    t("znv", 79, Group::Map),
    t("zas", 87, Group::Animation),
    t("zsm", 88, Group::Other),
    t("zsp", 100, Group::Other),
    t("zfid", 103, Group::Other),
    t("zascd", 108, Group::Other),
    t("zkit", 113, Group::Other),
    t("zcov", 115, Group::Map),
];

/// GTA V's streamed types, for a clear answer to resources copied from FiveM.
const GTA5_TYPES: &[&str] = &["ydr", "yft", "ydd", "ytd", "ybn", "ymap", "ytyp", "ycd", "ynv", "ypt", "yld", "ymt", "ymf"];

/// What a `stream/` file is, by its extension.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileType {
    /// The game can stream it.
    Game(&'static StreamType),
    /// It is game content that can't be loaded, and why.
    Unusable(&'static str),
    /// Not game content: scripts may read it with `LoadResourceFile`.
    Data,
}

fn split_name(path: &str) -> (String, String) {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    match name.rsplit_once('.') {
        Some((stem, ext)) => (stem.to_string(), ext.to_string()),
        None => (name, String::new()),
    }
}

pub fn file_type(path: &str) -> FileType {
    let (_, ext) = split_name(path);
    if let Some(t) = STREAM_TYPES.iter().find(|t| t.ext == ext) {
        return FileType::Game(t);
    }
    if GTA5_TYPES.contains(&ext.as_str()) {
        return FileType::Unusable("it is a GTA V file, which GTA VI can't load; convert it to GTA VI's format");
    }
    match ext.as_str() {
        "rpf" => FileType::Unusable("archives can't be added; put the files themselves in stream/"),
        "ttpf" => FileType::Unusable("texture stores can't be added; use a texture dictionary (.ztd)"),
        "awc" => FileType::Unusable("added game audio can't be loaded yet; play sounds from the UI page instead"),
        _ => FileType::Data,
    }
}

/// Checks a loose resource's first 16 bytes against its length, as the game reads them: `RSC8`, a version that isn't
/// 0, and two size words that add up to the rest of the file. A wrong or packed one can crash the game.
pub fn check_header(head: &[u8], len: u64) -> Result<(), String> {
    if head.len() < 16 || &head[..4] != b"RSC8" {
        return Err("it has no RSC8 header; export it as a loose (unpacked) resource".into());
    }
    if head[4] == 0 {
        return Err("its RSC8 header has version 0".into());
    }
    let word = |i: usize| u32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
    let want = 16 + u64::from(word(8) & 0x7FFF_FFF0) + u64::from(word(12) & 0xFFFF_FFF0);
    if want != len {
        return Err(format!("its RSC8 header says {want} bytes but the file has {len} (packed or cut short?)"));
    }
    Ok(())
}

fn check_header_of(file: &Path) -> Result<(), String> {
    let read = || -> io::Result<(Vec<u8>, u64)> {
        let f = fs::File::open(file)?;
        let len = f.metadata()?.len();
        let mut head = Vec::with_capacity(16);
        f.take(16).read_to_end(&mut head)?;
        Ok((head, len))
    };
    let (head, len) = read().map_err(|e| format!("can't read it: {e}"))?;
    check_header(&head, len)
}

/// Whether the game and Windows can both take this file name. `stem` is lowercase.
fn check_name(stem: &str, ext: &str) -> Result<(), String> {
    if stem.is_empty() || stem.len() + 1 + ext.len() > MAX_NAME {
        return Err(format!("its name must have 1 to {MAX_NAME} characters"));
    }
    if !stem.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+' | b'@' | b'.')) {
        return Err("its name may only have letters, digits, `_`, `-`, `+`, `@` and `.`".into());
    }
    let device = stem.split('.').next().unwrap_or(stem);
    let numbered = |p: &str| device.strip_prefix(p).is_some_and(|r| r.len() == 1 && r.as_bytes()[0].is_ascii_digit());
    if matches!(device, "con" | "prn" | "aux" | "nul") || numbered("com") || numbered("lpt") {
        return Err("Windows reserves its name".into());
    }
    Ok(())
}

/// The server's check of one `stream/` file at `real`: `Ok(Some(name))` is an add-on under that (lowercase) file name,
/// `Ok(None)` a data file, and an error why it is left out.
pub fn check(path: &str, real: &Path) -> Result<Option<String>, String> {
    match file_type(path) {
        FileType::Data => Ok(None),
        FileType::Unusable(why) => Err(why.into()),
        FileType::Game(t) => {
            let (stem, _) = split_name(path);
            check_name(&stem, t.ext)?;
            check_header_of(real)?;
            Ok(Some(format!("{stem}.{}", t.ext)))
        }
    }
}

/// One file for the game to load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Addon {
    /// Lowercase file name. The game knows files by name and type only, so folders under `stream/` don't matter.
    pub name: String,
    pub kind: &'static StreamType,
    pub resource: String,
    pub path: String,
    pub size: u64,
    pub digest: Digest,
}

/// Two different files with one name. The game can hold only one: the first listed is used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    pub name: String,
    /// `resource/path` of the file in use and of the one left out.
    pub used: String,
    pub left_out: String,
}

impl std::fmt::Display for Conflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} is left out: {} has the same name and came first", self.left_out, self.used)
    }
}

/// The add-ons of a manifest.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub addons: Vec<Addon>,
    pub conflicts: Vec<Conflict>,
    /// `resource/path` and why the game can't take it.
    pub skipped: Vec<(String, String)>,
}

impl Plan {
    /// Lists a manifest's add-ons. A SixM server has already left out clashes and files it can't use; a player's side
    /// checks again because the manifest comes from someone else.
    pub fn of(manifest: &AssetManifest) -> Self {
        let mut plan = Plan::default();
        let mut taken: BTreeMap<String, usize> = BTreeMap::new();
        for f in manifest.files.iter().filter(|f| f.kind == AssetKind::Stream) {
            let whole = |f: &AssetFile| format!("{}/{}", f.resource, f.path);
            let kind = match file_type(&f.path) {
                FileType::Data => continue,
                FileType::Unusable(why) => {
                    plan.skipped.push((whole(f), why.into()));
                    continue;
                }
                FileType::Game(k) => k,
            };
            let (stem, _) = split_name(&f.path);
            if let Err(why) = check_name(&stem, kind.ext) {
                plan.skipped.push((whole(f), why));
                continue;
            }
            let name = format!("{stem}.{}", kind.ext);
            if let Some(&i) = taken.get(&name) {
                let first = &plan.addons[i];
                if first.digest != f.digest {
                    plan.conflicts.push(Conflict { name, used: format!("{}/{}", first.resource, first.path), left_out: whole(f) });
                }
                continue;
            }
            if plan.addons.len() >= MAX_ADDONS {
                plan.skipped.push((whole(f), format!("over {MAX_ADDONS} add-on files")));
                continue;
            }
            taken.insert(name.clone(), plan.addons.len());
            plan.addons.push(Addon { name, kind, resource: f.resource.clone(), path: f.path.clone(), size: f.size, digest: f.digest });
        }
        plan
    }

    /// "3 models, 1 map file".
    pub fn summary(&self) -> String {
        let mut n: BTreeMap<Group, usize> = BTreeMap::new();
        for a in &self.addons {
            *n.entry(a.kind.group).or_default() += 1;
        }
        n.into_iter().map(|(g, n)| g.words(n)).collect::<Vec<_>>().join(", ")
    }

    /// Name and content of each file: two sets with the same contents load the same things.
    pub fn contents(&self) -> BTreeMap<String, Digest> {
        self.addons.iter().map(|a| (a.name.clone(), a.digest)).collect()
    }
}

/// The marker file's contents.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Marker {
    /// [`crate::cache::server_key`] of the server.
    pub server: String,
    pub files: BTreeMap<String, Digest>,
    /// Files the server offers that couldn't be placed on this PC (too long a path, a bad header).
    pub left_out: BTreeMap<String, Digest>,
}

impl Marker {
    fn render(&self) -> String {
        let mut s = format!("{MARKER_HEADER}\nserver {}\n", self.server);
        for (name, d) in &self.files {
            s.push_str(&format!("file {} {name}\n", hex(d)));
        }
        for (name, d) in &self.left_out {
            s.push_str(&format!("left-out {} {name}\n", hex(d)));
        }
        s
    }

    fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines();
        if lines.next()? != MARKER_HEADER {
            return None;
        }
        let mut m = Marker { server: lines.next()?.strip_prefix("server ")?.to_string(), ..Default::default() };
        for l in lines {
            let (word, rest) = l.split_once(' ')?;
            let (d, name) = rest.split_once(' ')?;
            let to = match word {
                "file" => &mut m.files,
                "left-out" => &mut m.left_out,
                _ => return None,
            };
            to.insert(name.to_string(), crate::from_hex(d)?);
        }
        Some(m)
    }
}

/// What the mods folder's loader can do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Loader {
    Missing,
    /// Before 0.2.5: it crashes VODKA on added files.
    TooOld,
    Ready,
}

/// What [`Staging::stage`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Staged {
    pub plan: Plan,
    /// The player's own loose files of the same name, not used while these are in place.
    pub shadowed: Vec<String>,
}

/// Add-ons gathered by [`Staging::prepare`], not yet where the game looks. Deleted when dropped.
#[derive(Debug)]
pub struct Prepared {
    staging: Staging,
    dir: PathBuf,
    plan: Plan,
    /// None: the server has no add-ons.
    marker: Option<Marker>,
}

impl Prepared {
    /// Takes out what is in place and puts these there: two renames, so it's quick.
    pub fn place(mut self) -> io::Result<Staged> {
        self.staging.clear()?;
        let plan = std::mem::take(&mut self.plan);
        let Some(marker) = &self.marker else { return Ok(Staged { plan, shadowed: Vec::new() }) };
        fs::create_dir_all(self.staging.mods.join("loose"))?;
        rename(&self.dir, &self.staging.folder())?;
        Ok(Staged { plan, shadowed: self.staging.shadowed(marker) })
    }
}

impl Drop for Prepared {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir); // gone already once placed
    }
}

/// The place in a VODKA mods folder where the game finds a server's add-ons. Only for use while the game is closed.
#[derive(Clone, Debug)]
pub struct Staging {
    mods: PathBuf,
}

fn other(m: impl Into<String>) -> io::Error {
    io::Error::other(m.into())
}

/// Renames a folder. An antivirus or Explorer may hold a new file for a moment on Windows: try for half a second.
fn rename(from: &Path, to: &Path) -> io::Result<()> {
    for _ in 0..10 {
        match fs::rename(from, to) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => std::thread::sleep(std::time::Duration::from_millis(50)),
            r => return r,
        }
    }
    fs::rename(from, to)
}

/// Every file name (lowercase) under `dir`, to a depth of 8. Links are not followed.
fn names_under(dir: &Path, depth: usize, out: &mut Vec<(String, PathBuf)>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        match e.file_type() {
            Ok(t) if t.is_dir() && depth < 8 => names_under(&e.path(), depth + 1, out),
            Ok(t) if t.is_file() => out.push((e.file_name().to_string_lossy().to_ascii_lowercase(), e.path())),
            _ => {}
        }
    }
}

impl Staging {
    pub fn new(mods: &Path) -> Self {
        Self { mods: mods.to_path_buf() }
    }

    /// The asset cache of the game client in this mods folder.
    pub fn cache_dir(&self) -> PathBuf {
        self.mods.join("sixm-cache").join("assets")
    }

    pub fn folder(&self) -> PathBuf {
        self.mods.join("loose").join(FOLDER)
    }

    /// Looks at the installed loader. 0.2.5 is told apart by the log name it introduced; the file has no version.
    pub fn loader(&self) -> Loader {
        let Ok(b) = fs::read(self.mods.join(LOADER_DLL)) else { return Loader::Missing };
        let has = |needle: &[u8]| b.windows(needle.len()).any(|w| w == needle);
        let wide: Vec<u8> = "second-copy".encode_utf16().flat_map(u16::to_le_bytes).collect();
        if has(b"vicerpf_stream_files") && has(&wide) {
            Loader::Ready
        } else {
            Loader::TooOld
        }
    }

    /// The set in place, if any.
    pub fn staged(&self) -> Option<Marker> {
        Marker::parse(&fs::read_to_string(self.folder().join(MARKER)).ok()?)
    }

    /// Whether the folder in place looks like SixM's: it has the list's file. A player's own folder of that name is
    /// left alone. One with a damaged list counts, so its files aren't loaded unnoticed, but [`Self::clear`] refuses it.
    pub fn in_place(&self) -> bool {
        fs::symlink_metadata(self.folder().join(MARKER)).is_ok()
    }

    /// Takes the add-ons out. `Ok(false)`: none were there. A folder that isn't ours is refused.
    pub fn clear(&self) -> io::Result<bool> {
        let dir = self.folder();
        match fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
            Ok(m) if !m.is_dir() || m.file_type().is_symlink() || self.staged().is_none() => {
                return Err(other(format!("{} has no readable {MARKER} from SixM; move it away", dir.display())));
            }
            Ok(_) => {}
        }
        // Out of the loader's sight with one rename, then deleted. What can't be deleted yet doesn't matter.
        self.tidy();
        let old = self.work("old")?;
        rename(&dir, &old)?;
        let _ = fs::remove_dir_all(&old);
        Ok(true)
    }

    /// A new place beside the cache, `addons-<kind>-<process>-<number>` (not made).
    fn work(&self, kind: &str) -> io::Result<PathBuf> {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let base = self.mods.join("sixm-cache");
        fs::create_dir_all(&base)?;
        loop {
            let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let p = base.join(format!("addons-{kind}-{}-{n}", std::process::id()));
            if fs::symlink_metadata(&p).is_err() {
                return Ok(p);
            }
        }
    }

    /// Deletes what earlier runs left beside the cache, where it can. Places being filled are kept: this process's, and
    /// for a day any other's (another launcher may be running).
    fn tidy(&self) {
        let mine = format!("addons-new-{}-", std::process::id());
        let day = std::time::Duration::from_secs(24 * 3600);
        let old = |e: &fs::DirEntry| e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|a| a > day));
        for e in fs::read_dir(self.mods.join("sixm-cache")).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with("addons-old-") || (name.starts_with("addons-new-") && !name.starts_with(&mine) && old(&e)) {
                let _ = fs::remove_dir_all(e.path());
            }
        }
    }

    /// Puts the add-ons of a downloaded set in place of any before it. With none, the folder is just cleared.
    pub fn stage(&self, set: &ActiveSet, server: &str) -> io::Result<Staged> {
        self.prepare(set, server, &|| false)?.place()
    }

    /// Gathers the add-ons of a downloaded set beside the cache; [`Prepared::place`] puts them in place. `stop` is
    /// asked before each file.
    pub fn prepare(&self, set: &ActiveSet, server: &str, stop: &dyn Fn() -> bool) -> io::Result<Prepared> {
        let mut plan = Plan::of(&set.manifest);
        let mut left_out = plan.contents();
        self.tidy();
        let new = self.work("new")?;
        let stream = new.join("stream");
        fs::create_dir_all(&stream)?;
        // Dropped on any way out before place(), it deletes the folder.
        let mut out = Prepared { staging: self.clone(), dir: new, plan: Plan::default(), marker: None };
        let place = self.folder().join("stream");
        let mut placed = Vec::new();
        for a in std::mem::take(&mut plan.addons) {
            if stop() {
                return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped"));
            }
            let from = set.blob_path(&a.digest);
            let why = if place.join(&a.name).as_os_str().len() > MAX_GAME_PATH {
                Some("its full path would be over 254 bytes; move VODKA to a shorter folder".to_string())
            } else {
                check_header_of(&from).err()
            };
            if let Some(why) = why {
                plan.skipped.push((format!("{}/{}", a.resource, a.path), why));
                continue;
            }
            // A second name for the cached file where the disk allows it, else a copy.
            let to = stream.join(&a.name);
            if fs::hard_link(&from, &to).is_err() {
                fs::copy(&from, &to)?;
            }
            placed.push(a);
        }
        plan.addons = placed;
        if !left_out.is_empty() {
            let files = plan.contents();
            left_out.retain(|n, _| !files.contains_key(n));
            let marker = Marker { server: server.to_string(), files, left_out };
            let mut f = fs::File::create(out.dir.join(MARKER))?;
            f.write_all(marker.render().as_bytes())?;
            f.sync_all()?;
            out.marker = Some(marker);
        }
        out.plan = plan;
        Ok(out)
    }

    fn shadowed(&self, marker: &Marker) -> Vec<String> {
        let mut out = Vec::new();
        for e in fs::read_dir(self.mods.join("loose")).into_iter().flatten().flatten().filter(|e| e.file_name() != FOLDER) {
            let mut files = Vec::new();
            for sub in fs::read_dir(e.path()).into_iter().flatten().flatten() {
                if sub.file_name().to_string_lossy().eq_ignore_ascii_case("stream") {
                    names_under(&sub.path(), 0, &mut files);
                }
            }
            out.extend(files.into_iter().filter(|(n, _)| marker.files.contains_key(n)).map(|(n, _)| format!("{}: {n}", e.file_name().to_string_lossy())));
        }
        out.sort();
        out
    }
}

/// A file the loader says the game registered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registered {
    /// Without its extension.
    pub name: String,
    pub code: u32,
    /// It took the place of a file of the game.
    pub replaced: bool,
}

/// How the add-ons a server sends compare with what this game loaded when it started.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// The server sends none and none are loaded.
    None,
    /// None of the server's add-ons are loaded.
    NotLoaded { offered: usize },
    /// Other add-ons are loaded than the server sends now: another server's, or the resources changed.
    Different { offered: usize },
    /// The right files are in place; `loaded` of them are registered with the game so far.
    Loaded { offered: usize, loaded: usize, replaced: usize },
}

/// Compares the server's `plan` with the set in place when the game started and what the loader registered.
pub fn status(plan: &Plan, at_start: Option<&Marker>, registered: &[Registered]) -> Status {
    let offered = plan.addons.len();
    let Some(m) = at_start else {
        return if offered == 0 { Status::None } else { Status::NotLoaded { offered } };
    };
    let mut all = m.files.clone();
    all.extend(m.left_out.iter().map(|(n, d)| (n.clone(), *d)));
    if all != plan.contents() {
        return Status::Different { offered };
    }
    let names: BTreeMap<(String, u32), bool> = registered.iter().map(|r| ((r.name.to_ascii_lowercase(), r.code), r.replaced)).collect();
    let hits: Vec<bool> = plan
        .addons
        .iter()
        .filter(|a| m.files.contains_key(&a.name))
        .filter_map(|a| names.get(&(split_name(&a.name).0, a.kind.code)).copied())
        .collect();
    Status::Loaded { offered, loaded: hits.len(), replaced: hits.iter().filter(|r| **r).count() }
}

/// Resources with add-ons, for messages.
pub fn resources(plan: &Plan) -> BTreeSet<&str> {
    plan.addons.iter().map(|a| a.resource.as_str()).collect()
}

/// A small valid loose resource with `body` bytes of `fill` after the header, for tests and examples (no game data).
pub fn sample_resource(fill: u8, body: u32) -> Vec<u8> {
    let body = body.next_multiple_of(16);
    let mut v = b"RSC8\x11\x1f\0\0".to_vec();
    v.extend((body | 1).to_le_bytes());
    v.extend(1u32.to_le_bytes());
    v.resize(16 + body as usize, fill);
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn manifest(files: &[(&str, &str, u8)]) -> AssetManifest {
        let files = files.iter().map(|(r, p, d)| AssetFile { resource: (*r).into(), kind: AssetKind::Stream, path: (*p).into(), size: 32, digest: [*d; 32] }).collect();
        AssetManifest { files }
    }

    #[test]
    fn headers_must_match_the_file() {
        let ok = sample_resource(7, 64);
        assert_eq!(check_header(&ok, ok.len() as u64), Ok(()));
        // The documented example: 0x13AB and 0x0B01 are 0x13A0 and 0xB00 bytes.
        let doc = [0x52, 0x53, 0x43, 0x38, 0xB1, 0x1F, 0, 0, 0xAB, 0x13, 0, 0, 0x01, 0x0B, 0, 0];
        assert_eq!(check_header(&doc, 16 + 0x13A0 + 0xB00), Ok(()));
        assert!(check_header(&ok, 17).unwrap_err().contains("says 80 bytes"));
        assert!(check_header(&ok[..10], 10).is_err());
        assert!(check_header(b"RSC7000000000000", 16).unwrap_err().contains("no RSC8"));
        let mut v0 = ok.clone();
        v0[4] = 0;
        assert!(check_header(&v0, ok.len() as u64).is_err());
        let max = [b'R', b'S', b'C', b'8', 1, 0, 0, 0, 255, 255, 255, 255, 255, 255, 255, 255];
        assert!(check_header(&max, 16).is_err(), "sizes past 4 GiB don't wrap");
    }

    #[test]
    fn types_and_names() {
        assert!(matches!(file_type("stream/Car.ZFT"), FileType::Game(t) if t.code == 3));
        assert!(matches!(file_type("stream/car.yft"), FileType::Unusable(w) if w.contains("GTA V")));
        assert!(matches!(file_type("stream/dlc.rpf"), FileType::Unusable(_)));
        assert_eq!(file_type("stream/readme.txt"), FileType::Data);
        assert_eq!(file_type("stream/zft"), FileType::Data);
        for bad in ["", "con", "nul.x", "com1", "a b", "é", &"x".repeat(130)] {
            assert!(check_name(bad, "zdr").is_err(), "{bad}");
        }
        for good in ["picador", "w_pi_01_mag+hi", "a.b", "com10", "console"] {
            assert!(check_name(good, "zdr").is_ok(), "{good}");
        }
    }

    #[test]
    fn one_name_is_used_once_and_the_first_wins() {
        let p = Plan::of(&manifest(&[
            ("cars", "stream/a/Banshee.zft", 1),
            ("cars", "stream/a/banshee.ztd", 2),
            ("more", "stream/banshee.zft", 3),
            ("same", "stream/x/banshee.zft", 1),
            ("old", "stream/banshee.yft", 4),
            ("old", "stream/notes.txt", 5),
        ]));
        assert_eq!(p.addons.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["banshee.zft", "banshee.ztd"]);
        assert_eq!(p.conflicts.len(), 1, "the same bytes twice are no conflict");
        assert_eq!(p.conflicts[0].to_string(), "more/stream/banshee.zft is left out: cars/stream/a/Banshee.zft has the same name and came first");
        assert_eq!(p.skipped.len(), 1);
        assert_eq!(p.summary(), "1 model, 1 texture file");
    }

    #[test]
    fn markers_round_trip_and_refuse_junk() {
        let m = Marker { server: "127.0.0.1_7777".into(), files: [("a.zdr".to_string(), [9; 32])].into(), left_out: [("b.zdr".to_string(), [8; 32])].into() };
        assert_eq!(Marker::parse(&m.render()), Some(m));
        for bad in ["", "sixm-addons 2\nserver x\n", "sixm-addons 1\n", "sixm-addons 1\nserver x\nfile zz a\n"] {
            assert_eq!(Marker::parse(bad), None);
        }
    }

    #[test]
    fn status_compares_contents_and_what_the_game_registered() {
        let plan = Plan::of(&manifest(&[("cars", "stream/Banshee.zft", 1), ("cars", "stream/sign.zdr", 2)]));
        let reg = |name: &str, code, replaced| Registered { name: name.into(), code, replaced };
        let m = Marker { server: "s".into(), files: plan.contents(), left_out: BTreeMap::new() };
        assert_eq!(status(&Plan::default(), None, &[]), Status::None);
        assert_eq!(status(&plan, None, &[]), Status::NotLoaded { offered: 2 });
        assert_eq!(status(&plan, Some(&m), &[]), Status::Loaded { offered: 2, loaded: 0, replaced: 0 });
        let r = [reg("banshee", 3, true), reg("sign", 5, false)];
        assert_eq!(status(&plan, Some(&m), &r), Status::Loaded { offered: 2, loaded: 1, replaced: 1 }, "the type counts too");
        assert_eq!(status(&Plan::default(), Some(&m), &r), Status::Different { offered: 0 });
        let mut part = m.clone();
        part.left_out.extend(part.files.remove_entry("sign.zdr"));
        assert_eq!(status(&plan, Some(&part), &r), Status::Loaded { offered: 2, loaded: 1, replaced: 1 }, "joining again wouldn't help");
        let mut other = m.clone();
        other.files.insert("sign.zdr".into(), [8; 32]);
        assert_eq!(status(&plan, Some(&other), &r), Status::Different { offered: 2 });
    }
}
