//! Putting a backup back.
//!
//! While the server runs, [`stage`] only checks an archive and unpacks it into [`STAGE`]. Nothing live changes. The
//! next start calls [`apply_pending`] before it reads its config, and that swaps the two:
//!
//! 1. The current state is saved as a `before-restore` backup.
//! 2. Each item (a file, the resources folder, the stores folder) is moved aside, and the restored one is moved in.
//!    Both are renames, so an item is never half there.
//! 3. The plan is removed, and what was moved aside with it. If the backup from step 1 left something out, the old
//!    files stay in `sixm-backups/replaced-<time>/`.
//!
//! What is done follows from which of the two is where, so a start that is killed at any point goes on at the next
//! one. If a move fails (a file in use, a full disk), the moves before it are undone and the server starts with what
//! it had.

use std::fs::{self, File};
use std::io;
use std::path::{Component, Path, PathBuf};

use super::database;
use super::archive::{self, resources_folder, Contents};
use super::{private_dir, sync_dir, Kind, Last, Part, Settings, Sources, DIR, KVP_DIR, SCOPE_FILE};
use crate::admin::{ALLOWLIST_FILE, BANS_FILE, REQUESTS_FILE};
use crate::directory::KEY_FILE;
use crate::Config;

/// The restore that waits for the next start, in the server's folder.
pub const STAGE: &str = "sixm-restore";
/// Held by the running server, so a second one started by mistake doesn't swap files under it.
pub const LOCK_FILE: &str = "sixm-server.lock";
const PLAN: &str = "plan.txt";
/// The state from before is saved, and moving has begun.
const BEGUN: &str = "begun.txt";
/// The swap is done, or undone. What is left of the folder only waits to be deleted.
const ENDED: &str = "ended.txt";
const FORMAT: &str = "sixm-restore 1";

/// One thing to swap: `new/<n>` goes to `target`.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Item {
    /// Something is put there. Without it the target only goes (a backup with no bans leaves no bans).
    new: bool,
    /// Relative to the server's folder, with `/`. [`CONFIG`]: the config file, wherever `--config` has it.
    target: String,
}

const CONFIG: &str = "@config";

/// A restore that waits, for the dashboard.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pending {
    pub archive: String,
    pub by: String,
    pub parts: Vec<Part>,
    /// The name of the config the server ran with. A start with another one (a second server set up in the same
    /// folder) leaves the restore alone.
    config: String,
    items: Vec<Item>,
}

impl Pending {
    fn text(&self) -> String {
        let parts: Vec<_> = self.parts.iter().map(|p| p.name()).collect();
        let mut t = format!("{FORMAT}\narchive {}\nby {}\nconfig {}\nparts {}\n", self.archive, self.by, self.config, parts.join(" "));
        for i in &self.items {
            t.push_str(&format!("item {} {}\n", if i.new { "new" } else { "none" }, i.target));
        }
        t
    }

    fn parse(t: &str) -> Option<Self> {
        let mut lines = t.lines();
        (lines.next()? == FORMAT).then_some(())?;
        let mut p = Self::default();
        for l in lines {
            let (word, rest) = l.split_once(' ')?;
            match word {
                "archive" => p.archive = rest.into(),
                "by" => p.by = rest.into(),
                "config" => p.config = rest.into(),
                "parts" => p.parts = rest.split(' ').map(Part::parse).collect::<Option<_>>()?,
                "item" => {
                    let (new, target) = rest.split_once(' ')?;
                    p.items.push(Item { new: new == "new", target: target.into() });
                }
                _ => return None,
            }
        }
        (!p.items.is_empty()).then_some(p)
    }
}

/// The restore that waits for the next start, if any.
pub fn pending(dir: &Path) -> Option<Pending> {
    if exists(&dir.join(STAGE).join(ENDED)) {
        return None;
    }
    fs::read_to_string(dir.join(STAGE).join(PLAN)).ok().and_then(|t| Pending::parse(&t))
}

fn config_name(src: &Sources) -> String {
    src.config.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn part_dir(dir: &Path) -> PathBuf {
    dir.join(format!("{STAGE}.part"))
}

fn done_dir(dir: &Path) -> PathBuf {
    dir.join(format!("{STAGE}.done"))
}

/// Deletes one of this module's own folders (never through a link).
fn clear(at: &Path) -> io::Result<()> {
    match fs::symlink_metadata(at) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(at),
        Ok(_) => fs::remove_file(at),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Forgets the waiting restore. `Ok(false)`: none waits.
pub fn cancel(dir: &Path) -> Result<bool, String> {
    let stage = dir.join(STAGE);
    if fs::symlink_metadata(&stage).is_err() {
        return Ok(false);
    }
    // Renamed first, so a start in the middle sees no plan rather than half of one.
    let gone = part_dir(dir);
    clear(&gone).and_then(|()| fs::rename(&stage, &gone)).and_then(|()| clear(&gone)).map_err(|e| format!("can't remove {STAGE}: {e}"))?;
    Ok(true)
}

/// Unpacks `file` into a new folder and checks everything a start would. Returns what it holds.
fn unpack(src: &Sources, set: &Settings, file: &str, parts: &[Part]) -> Result<(Contents, Option<Config>, PathBuf), String> {
    let path = archive::find(&src.dir, file)?;
    let part = part_dir(&src.dir);
    clear(&part).and_then(|()| private_dir(&part)).map_err(|e| format!("can't make {}: {e}", part.display()))?;
    let at = part.join("unpacked");
    let checked = private_dir(&at)
        .map_err(|e| format!("can't make {}: {e}", at.display()))
        .and_then(|()| archive::read(&path, set, Some(&at)))
        .and_then(|c| archive::check_unpacked(&at, &c, parts).map(|config| (c, config)));
    #[cfg(windows)]
    for f in ["config.toml", "key/sixm-server.key"] {
        // On other systems they were made private. A failure is no worse than the server's own files.
        let _ = revived_net::identity::restrict(&at.join(f));
    }
    match checked {
        Ok((c, config)) => Ok((c, config, part)),
        Err(e) => {
            let _ = clear(&part);
            Err(format!("{file} can't be used: {e}"))
        }
    }
}

/// The server key in an unpacked archive differs from the one in use.
fn other_key(src: &Sources, unpacked: &Path) -> bool {
    let key = |p: PathBuf| exists(&p).then(|| revived_net::identity::Identity::load_or_create(&p).ok()).flatten().map(|(i, _)| i.server_key());
    let theirs = key(unpacked.join("key").join(KEY_FILE));
    theirs.is_some() && theirs != key(src.dir.join(KEY_FILE))
}

const KEY_NOTE: &str = "It holds another server key than this server's: after restoring the key, players who joined before are warned that the server changed.";

/// Checks an archive as a restore would, and says what is in it.
pub fn check(src: &Sources, set: &Settings, file: &str) -> Result<(String, Vec<String>), String> {
    let (c, config, part) = unpack(src, set, file, &Part::ALL)?;
    let mut notes = c.notes.clone();
    if let Some(e) = config.as_ref().and_then(|new| would_not_start(src, &c, new, &c.parts, &part.join("unpacked")).err()) {
        notes.push(format!("Restoring its settings here would be refused: {e}."));
    }
    if other_key(src, &part.join("unpacked")) {
        notes.push(KEY_NOTE.into());
    }
    let _ = clear(&part);
    let parts: Vec<_> = c.parts.iter().map(|p| p.name()).collect();
    Ok((format!("{file} is good: {} files, {} KiB, made by server {} ({})", c.files.len(), c.bytes().div_ceil(1024), c.server, parts.join(", ")), notes))
}

/// `target`, with no link on the way to it: a restore never writes anywhere but where the path says.
fn resolve(dir: &Path, config: &Path, target: &str) -> Result<PathBuf, String> {
    if target == CONFIG {
        // A config that is a link stays one: what it points to is replaced.
        return Ok(fs::canonicalize(config).unwrap_or_else(|_| config.to_path_buf()));
    }
    let rel = Path::new(target);
    if rel.components().next().is_none() || !rel.components().all(|c| matches!(c, Component::Normal(_))) {
        return Err(format!("{target:?} is outside the server's folder"));
    }
    let mut at = dir.to_path_buf();
    let mut left = rel.components().count();
    for c in rel.components() {
        at.push(c);
        left -= 1;
        if left > 0 && fs::symlink_metadata(&at).is_ok_and(|m| !m.is_dir()) {
            return Err(format!("a folder of {target:?} is a link or a file"));
        }
    }
    Ok(at)
}

/// Checks `file` and lays `parts` of it out for the next start. Replaces a restore that already waited.
pub fn stage(src: &Sources, set: &Settings, file: &str, parts: &[Part], by: &str) -> Result<(String, Vec<String>), String> {
    let (c, config, part) = unpack(src, set, file, parts)?;
    let laid = lay_out(src, &c, config, &part, parts, file, by);
    if laid.is_err() {
        let _ = clear(&part);
    }
    laid
}

/// Refuses a restore after which the server would stop at its start, and its dashboard with it. `config` is the one it
/// would start with.
fn would_not_start(src: &Sources, c: &Contents, config: &Config, parts: &[Part], unpacked: &Path) -> Result<(), String> {
    if parts.contains(&Part::Config) {
        let text = fs::read_to_string(unpacked.join("config.toml")).map_err(|_| "its config is not text")?;
        let files = crate::settings::Files::new(&src.dir, &src.config, Vec::new(), false);
        // Whether the startup file will be there is looked at below. A message may quote a value, so only the line.
        if let Some((line, _)) = files.check_config("", &text).errors.iter().find(|(_, e)| !e.starts_with("server_cfg: there is no file")) {
            return Err(format!("the server would not start with its config (line {line})"));
        }
    }
    if config.server_cfg.is_empty() {
        return Ok(());
    }
    let there = src.dir.join(&config.server_cfg).is_file();
    let ok = match sixm_resources::files::clean_path(super::tidy(&config.server_cfg)) {
        Err(_) => there, // somewhere else on this machine
        Ok(rel) => {
            let folder = super::tidy(&config.resources).replace('\\', "/");
            let replaced = parts.contains(&Part::Resources).then(|| rel.strip_prefix(&format!("{folder}/"))).flatten();
            (parts.contains(&Part::Config) && c.files.contains_key(&format!("cfg/{rel}")))
                || replaced.map_or(there, |r| c.files.contains_key(&format!("resources/{r}")))
        }
    };
    if ok { Ok(()) } else { Err(format!("the server would not start: its startup file {:?} would be missing. Put it in the server's folder first", config.server_cfg)) }
}

fn lay_out(src: &Sources, c: &Contents, config: Option<Config>, part: &Path, parts: &[Part], file: &str, by: &str) -> Result<(String, Vec<String>), String> {
    let mut notes = c.notes.clone();
    let mut parts: Vec<Part> = Part::ALL.into_iter().filter(|p| parts.contains(p)).collect();
    if let Some(p) = parts.iter().find(|p| !c.parts.contains(p)) {
        return Err(format!("{file} holds no {}", p.name()));
    }
    let current = fs::read_to_string(&src.config).ok().and_then(|t| Config::parse(&t).ok());
    let config = config.filter(|_| parts.contains(&Part::Config));
    if let (Some(new), Some(old)) = (&config, &current) {
        if new.dashboard_port != old.dashboard_port {
            notes.push(match new.dashboard_port {
                0 => "Its config turns the dashboard off.".into(),
                p => format!("Its config moves the dashboard to http://127.0.0.1:{p}/."),
            });
        }
    }
    let unpacked = part.join("unpacked");
    if let Some(after) = config.as_ref().or(current.as_ref()) {
        would_not_start(src, c, after, &parts, &unpacked)?;
    }
    fill_database(src, &unpacked, &parts, current.as_ref(), &mut notes)?;
    // (where it was unpacked, where it goes)
    let mut moves: Vec<(Option<PathBuf>, String)> = Vec::new();
    let mut flat = |folder: &str, files: &[&str], missing_goes: bool| {
        for f in files {
            let from = unpacked.join(folder).join(f);
            if from.exists() {
                moves.push((Some(from), f.to_string()));
            } else if missing_goes {
                moves.push((None, f.to_string()));
            }
        }
    };
    if parts.contains(&Part::Bans) {
        flat("bans", &[BANS_FILE, ALLOWLIST_FILE, REQUESTS_FILE], true);
    }
    if parts.contains(&Part::Key) {
        flat("key", &[KEY_FILE, SCOPE_FILE], false);
        if other_key(src, &unpacked) {
            notes.push(KEY_NOTE.into());
        }
    }
    if parts.contains(&Part::Kvp) {
        let from = unpacked.join("kvp");
        moves.push((from.is_dir().then_some(from), KVP_DIR.into()));
    }
    if parts.contains(&Part::Resources) {
        let value = config.as_ref().or(current.as_ref()).map(|c| c.resources.clone()).unwrap_or_default();
        if value.is_empty() {
            parts.retain(|p| *p != Part::Resources);
            notes.push("Resources are left as they are: the config names no resources folder. Restore the config too.".into());
        } else {
            let at = resources_folder(&src.dir, &value)?;
            let from = unpacked.join("resources");
            if !from.is_dir() {
                fs::create_dir_all(&from).map_err(|e| format!("can't lay out the restore: {e}"))?;
            }
            let rel = at.strip_prefix(&src.dir).unwrap_or(&at).to_string_lossy().replace('\\', "/");
            moves.push((Some(from), rel));
        }
    }
    if parts.contains(&Part::Config) {
        for p in c.files.keys() {
            if let Some(rel) = p.strip_prefix("cfg/") {
                moves.push((Some(unpacked.join(p)), rel.into()));
            }
        }
        // Convars saved since then would win over what the backup has.
        if !c.files.contains_key(&format!("cfg/{}", crate::convar::ARCHIVE_FILE)) {
            moves.push((None, crate::convar::ARCHIVE_FILE.into()));
        }
        // Last: until it is there, the server's old config still fits what is around it.
        moves.push((Some(unpacked.join("config.toml")), CONFIG.into()));
    }
    if moves.is_empty() {
        return Err("choose what to restore".into());
    }
    let new = part.join("new");
    let io = |e: io::Error| format!("can't lay out the restore: {e}");
    fs::create_dir(&new).map_err(io)?;
    let mut waiting = Pending { archive: file.into(), by: by.into(), parts: parts.clone(), config: config_name(src), items: Vec::new() };
    for (i, (from, target)) in moves.into_iter().enumerate() {
        resolve(&src.dir, &src.config, &target)?;
        if let Some(from) = &from {
            fs::rename(from, new.join(i.to_string())).map_err(io)?;
        }
        waiting.items.push(Item { new: from.is_some(), target });
    }
    clear(&unpacked).map_err(io)?;
    sync_tree(&new);
    write_synced(&part.join(PLAN), &waiting.text()).map_err(io)?;
    sync_dir(part);
    let stage = src.dir.join(STAGE);
    clear(&stage).and_then(|()| fs::rename(part, &stage)).map_err(io)?;
    sync_dir(&src.dir);
    let names: Vec<_> = parts.iter().map(|p| p.name()).collect();
    Ok((format!("{file} is checked and ready ({}). It is put in place when the server restarts; the current state is saved first.", names.join(", ")), notes))
}

/// Every `.cfg` file below `at`, whatever the case of its name. No links.
fn cfg_files(at: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(at).into_iter().flatten().flatten() {
        match e.file_type() {
            Ok(t) if t.is_dir() => cfg_files(&e.path(), out),
            Ok(t) if t.is_file() && e.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".cfg") => out.push(e.path()),
            _ => {}
        }
    }
}

/// Backups hold no `mysql_connection_string` ([`database`]): the restored files get the one the server has now.
fn fill_database(src: &Sources, unpacked: &Path, parts: &[Part], current: Option<&Config>, notes: &mut Vec<String>) -> Result<(), String> {
    let folder = current.and_then(|c| resources_folder(&src.dir, &c.resources).ok());
    let of = |p: &Path| fs::read(p).ok().and_then(|t| database::value(&t));
    // The server's own files: the one it starts with, those beside the config, and those among the resources.
    let mut live: Vec<PathBuf> = Vec::new();
    let start = current.filter(|c| !c.server_cfg.is_empty()).map(|c| src.dir.join(&c.server_cfg));
    for e in fs::read_dir(&src.dir).into_iter().flatten().flatten().filter(|e| e.path().is_file()) {
        if e.file_name().to_string_lossy().to_ascii_lowercase().ends_with(".cfg") { live.push(e.path()); }
    }
    live.sort();
    live.splice(0..0, start);
    if let Some(f) = &folder { cfg_files(f, &mut live); }
    let any = live.iter().find_map(|p| of(p));
    let (mut marked, mut has) = (false, false);
    for (part, below, home) in [(Part::Config, "cfg", Some(src.dir.clone())), (Part::Resources, "resources", folder)] {
        if !parts.contains(&part) { continue; }
        let base = unpacked.join(below);
        let mut files = Vec::new();
        cfg_files(&base, &mut files);
        for f in files {
            let Ok(text) = fs::read(&f) else { continue };
            let same = home.as_ref().zip(f.strip_prefix(&base).ok()).and_then(|(h, rel)| of(&h.join(rel)));
            has |= database::value(&text).is_some();
            if database::fill(&text, b"").is_none() { continue; }
            marked = true;
            if let Some(full) = same.or_else(|| any.clone()).and_then(|v| database::fill(&text, &v)) {
                fs::write(&f, full).map_err(|e| format!("can't lay out the restore: {e}"))?;
            }
        }
    }
    if marked && any.is_none() {
        notes.push("Backups don't hold mysql_connection_string: set it again in the restored .cfg file.".into());
    } else if parts.contains(&Part::Config) && !marked && !has && any.is_some() {
        notes.push("The backup is from before mysql_connection_string was set: copy that line out of your .cfg file now, and add it again after the restore.".into());
    }
    Ok(())
}

fn write_synced(path: &Path, text: &str) -> io::Result<()> {
    let mut f = File::create(path)?;
    io::Write::write_all(&mut f, text.as_bytes())?;
    f.sync_all()
}

fn sync_tree(dir: &Path) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            sync_tree(&e.path());
        }
    }
    sync_dir(dir);
}

/// Something of a restore is in the folder: one that waits, or what is left of an earlier one.
pub fn any_left(dir: &Path) -> bool {
    [dir.join(STAGE), part_dir(dir), done_dir(dir)].iter().any(|p| exists(p))
}

/// Takes the folder for this server until the file is dropped. `None`: another server that runs has it.
pub fn lock(dir: &Path) -> Option<Option<File>> {
    // A file system without locks can't tell, so the server runs as it always did.
    let Ok(f) = File::options().create(true).truncate(false).write(true).open(dir.join(LOCK_FILE)) else { return Some(None) };
    match f.try_lock() {
        Err(fs::TryLockError::WouldBlock) => None,
        _ => Some(Some(f)),
    }
}

/// How a restore at this start went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Applied {
    pub by: String,
    pub last: Last,
    /// The files are half old, half new, and moving them back failed too: the server must not start.
    pub stuck: bool,
}

/// Puts a waiting restore in place, or finishes one that was cut short. Call it before the server reads anything.
pub fn apply_pending(src: &Sources, set: &Settings, now: u64) -> Option<Applied> {
    // Left by a start or a job that was killed.
    let _ = clear(&part_dir(&src.dir));
    finish(src, set, now);
    let stage = src.dir.join(STAGE);
    if fs::symlink_metadata(&stage).is_err() {
        return None;
    }
    if exists(&stage.join(ENDED)) {
        // It could not be moved away then (something had it open).
        if fs::read_to_string(stage.join(ENDED)).is_ok_and(|t| t == "undone") {
            let _ = cancel(&src.dir);
        } else if fs::rename(&stage, done_dir(&src.dir)).is_ok() {
            finish(src, set, now);
        }
        return None;
    }
    let done = |by: &str, ok, text: String, notes| Some(Applied { by: by.into(), last: Last { at: now, ok, text, notes }, stuck: false });
    let Some(p) = pending(&src.dir) else {
        let _ = clear(&stage);
        return done("server", false, format!("{STAGE} held no usable plan and was removed. Nothing was restored."), Vec::new());
    };
    let mut notes = Vec::new();
    let begun = stage.join(BEGUN);
    if p.config != config_name(src) {
        // Half done, the files fit neither config. Otherwise it goes on waiting.
        return begun.exists().then(|| Applied {
            by: p.by.clone(),
            last: Last { at: now, ok: false, text: format!("restoring {} was cut short. Start the server with {} to finish it.", p.archive, p.config), notes },
            stuck: true,
        });
    }
    if !begun.exists() {
        let mut keep = match archive::create(src, set, Kind::BeforeRestore, now) {
            Ok(m) => {
                notes.push(format!("The state from before is in {}.", m.file));
                !m.notes.is_empty()
            }
            Err(e) => {
                notes.push(format!("The state from before could not be saved as a backup ({e})."));
                true
            }
        };
        // The backup holds the resources folder the old config named, which may not be the one replaced now.
        let old = fs::read_to_string(&src.config).ok().and_then(|t| Config::parse(&t).ok()).and_then(|c| resources_folder(&src.dir, &c.resources).ok());
        if p.parts.contains(&Part::Resources) && !p.items.iter().any(|i| Some(src.dir.join(&i.target)) == old) {
            keep = true;
        }
        if let Err(e) = write_synced(&begun, if keep { "keep" } else { "drop" }) {
            let _ = cancel(&src.dir);
            return done(&p.by, false, format!("{} was not restored: can't write to {STAGE}: {e}", p.archive), notes);
        }
        sync_dir(&stage);
    } else {
        notes.push("The restore was cut short before; this start finished it.".into());
    }
    let mut steps = usize::MAX;
    match swap(src, &stage, &p, &mut steps) {
        Ok(()) => {
            let _ = write_synced(&stage.join(ENDED), "done");
            sync_dir(&stage);
            let failed = fs::rename(&stage, done_dir(&src.dir)).err();
            sync_dir(&src.dir);
            if let Some(e) = failed {
                notes.push(format!("{STAGE} can't be moved away ({e}); the next start tries again."));
            }
            notes.extend(finish(src, set, now));
            let parts: Vec<_> = p.parts.iter().map(|x| x.name()).collect();
            done(&p.by, true, format!("Restored {} from {}.", parts.join(", "), p.archive), notes)
        }
        Err(e) => match undo(src, &stage, &p) {
            Ok(()) => {
                let _ = write_synced(&stage.join(ENDED), "undone");
                let _ = cancel(&src.dir);
                done(&p.by, false, format!("{} was not restored: {e}. The server has what it had before.", p.archive), notes)
            }
            Err(u) => Some(Applied {
                by: p.by.clone(),
                last: Last {
                    at: now,
                    ok: false,
                    text: format!("restoring {} stopped half way: {e}; and going back failed: {u}. Close what uses these files and start the server again: it goes on by itself.", p.archive),
                    notes,
                },
                stuck: true,
            }),
        },
    }
}

/// One rename, unless the tests' step count ran out (a start killed right here).
fn step(from: &Path, to: &Path, steps: &mut usize) -> Result<(), String> {
    *steps = steps.checked_sub(1).ok_or("cut short")?;
    fs::rename(from, to).map_err(|e| format!("can't move {} to {}: {e}", from.display(), to.display()))?;
    for p in [from.parent(), to.parent()].into_iter().flatten() {
        sync_dir(p);
    }
    Ok(())
}

fn exists(p: &Path) -> bool {
    fs::symlink_metadata(p).is_ok()
}

/// Moves every item that isn't in place yet. Where `new/<n>` and `old/<n>` are says how far an earlier try got.
fn swap(src: &Sources, stage: &Path, p: &Pending, steps: &mut usize) -> Result<(), String> {
    let old = stage.join("old");
    fs::create_dir_all(&old).map_err(|e| format!("can't make {}: {e}", old.display()))?;
    for (i, item) in p.items.iter().enumerate() {
        let target = resolve(&src.dir, &src.config, &item.target)?;
        let (new, old) = (stage.join("new").join(i.to_string()), old.join(i.to_string()));
        if item.new && !exists(&new) {
            continue; // in place already
        }
        if exists(&target) && !exists(&old) {
            step(&target, &old, steps)?;
        }
        if item.new {
            if exists(&target) {
                // Made since the first try, by a server build that doesn't know restores. The first one is kept.
                step(&target, &stage.join(format!("extra-{i}")), steps)?;
            }
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("can't make {}: {e}", parent.display()))?;
            }
            if item.target == CONFIG {
                keep_mode(&old, &new);
            }
            step(&new, &target, steps)?;
        }
    }
    Ok(())
}

/// The restored config may be read by whoever could read the old one, and by nobody else.
fn keep_mode(old: &Path, new: &Path) {
    #[cfg(unix)]
    if let Ok(m) = fs::metadata(old) {
        let _ = fs::set_permissions(new, m.permissions());
    }
    #[cfg(not(unix))]
    let _ = (old, new);
}

/// Moves everything back, last item first.
fn undo(src: &Sources, stage: &Path, p: &Pending) -> Result<(), String> {
    let mut steps = usize::MAX;
    for (i, item) in p.items.iter().enumerate().rev() {
        let (new, old) = (stage.join("new").join(i.to_string()), stage.join("old").join(i.to_string()));
        if exists(&new) == item.new && !exists(&old) {
            continue; // never moved: its target may be what failed
        }
        let target = resolve(&src.dir, &src.config, &item.target)?;
        if item.new && !exists(&new) {
            step(&target, &new, &mut steps)?;
        }
        if exists(&old) {
            step(&old, &target, &mut steps)?;
        }
    }
    Ok(())
}

fn hide_database(file: &Path) {
    if let Some(text) = fs::read(file).ok().and_then(|t| database::strip(&t)) {
        let _ = fs::write(file, text);
    }
}

/// After the swap: keeps the old files if the backup from before is not complete, else deletes them.
fn finish(src: &Sources, set: &Settings, now: u64) -> Option<String> {
    let done = done_dir(&src.dir);
    if !exists(&done) {
        return None;
    }
    let keep = fs::read_to_string(done.join(BEGUN)).is_ok_and(|t| t == "keep");
    let mut said = None;
    if keep && exists(&done.join("old")) {
        let dir = src.dir.join(DIR);
        let name = format!("replaced-{}Z", archive::stamp(now));
        if private_dir(&dir).and_then(|()| fs::rename(done.join("old"), dir.join(&name))).is_err() {
            return Some(format!("The files from before are in {}.", done.join("old").display()));
        }
        said = Some(format!("The files from before are also in {DIR}/{name}, because the backup of them is not complete."));
        let mut kept: Vec<_> = fs::read_dir(&dir).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("replaced-")).map(|e| e.path()).collect();
        kept.sort();
        // They are among the backups now, so the database's address and password go here too.
        let moved = dir.join(&name);
        for e in fs::read_dir(&moved).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_file())) {
            hide_database(&e.path());
        }
        let mut cfgs = Vec::new();
        cfg_files(&moved, &mut cfgs);
        cfgs.iter().for_each(|f| hide_database(f));
        for old in kept.iter().rev().skip(set.keep) {
            let _ = clear(old);
        }
    }
    let _ = clear(&done);
    said
}

/// Only for the tests: a start that is killed after `steps` renames.
#[cfg(test)]
pub(super) fn apply_cut_short(src: &Sources, set: &Settings, now: u64, mut steps: usize) -> bool {
    let stage = src.dir.join(STAGE);
    let p = pending(&src.dir).expect("a waiting restore");
    if !stage.join(BEGUN).exists() {
        archive::create(src, set, Kind::BeforeRestore, now).unwrap();
        write_synced(&stage.join(BEGUN), "drop").unwrap();
    }
    swap(src, &stage, &p, &mut steps).is_err()
}
