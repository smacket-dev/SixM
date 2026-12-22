//! The `sixm-updates/` folder: installed builds, which one runs, and going back from one that crash-loops.
//!
//! ```text
//! sixm-updates/state.txt                which build runs, ran before, waits, is on trial or failed ([`State`])
//! sixm-updates/builds/0.0.92-sixm.3/    an archive's server/ folder; `archive.sha256` is written last
//! ```
//!
//! The program the operator started ("the installed server") is never touched: it is the build of last resort. The
//! server writes the state while it runs and the supervisor only between two runs, so they never write at once.

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::{hex, Archive, Build, SERVER_EXE};
use crate::supervise::Outcome;

/// In the server's working folder.
pub const DIR: &str = "sixm-updates";
const STATE: &str = "state.txt";
/// Written into a build's folder once everything else is: the SHA-256 of the archive it came from.
const COMPLETE: &str = "archive.sha256";
/// Beside the installed server in a release archive: its version with the release revision.
pub const BUILD_FILE: &str = "BUILD.txt";
/// Crashes in a row that end a new build's trial.
pub const TRIAL_FAILURES: u32 = 3;
const MAX_ENTRIES: usize = 10_000;
const MAX_UNPACKED: u64 = 4 << 30;
const VERSION_TIMEOUT: Duration = Duration::from_secs(20);
/// Failed versions remembered; the oldest is forgotten first.
const MAX_BAD: usize = 32;

/// A build: `None` is the installed server, otherwise one under `builds/`.
pub type Slot = Option<Build>;

fn slot_text(s: Slot) -> String {
    s.map_or("installed".into(), |b| b.to_string())
}

fn parse_slot(s: &str) -> Option<Slot> {
    if s == "installed" { Some(None) } else { Build::parse(s).map(Some) }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub current: Slot,
    /// What ran before `current`, to go back to.
    pub previous: Option<Slot>,
    /// Starts at the next planned restart.
    pub pending: Option<Slot>,
    /// Verified and here, but waiting for an operator's consent.
    pub staged: Option<Build>,
    /// When the newest release list seen here was issued: older ones are refused.
    pub seen: u64,
    /// `current` is new: how often in a row it crashed. `None`: it proved itself.
    pub trial: Option<u32>,
    /// Never installed again unless an operator asks for them.
    pub bad: Vec<Build>,
    /// The last switch or rollback, for `update_server`.
    pub note: String,
}

impl State {
    /// `Ok(default)` when there is no file.
    pub fn load(dir: &Path) -> Result<Self, String> {
        let path = dir.join(STATE);
        let text = match fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let mut s = Self::default();
        for (i, line) in text.lines().enumerate() {
            let bad = || format!("{}: line {} is not valid", path.display(), i + 1);
            let (k, v) = line.split_once(' ').unwrap_or((line, ""));
            match k {
                "current" => s.current = parse_slot(v).ok_or_else(bad)?,
                "previous" => s.previous = Some(parse_slot(v).ok_or_else(bad)?),
                "pending" => s.pending = Some(parse_slot(v).ok_or_else(bad)?),
                "staged" => s.staged = Some(Build::parse(v).ok_or_else(bad)?),
                "seen" => s.seen = v.parse().map_err(|_| bad())?,
                "trial" => s.trial = Some(v.parse().map_err(|_| bad())?),
                "bad" => s.bad.push(Build::parse(v).ok_or_else(bad)?),
                "note" => s.note = v.to_string(),
                _ => {} // a later build's
            }
        }
        Ok(s)
    }

    /// Replaces the file in one step, so an interrupted write leaves the old one.
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let mut t = format!("current {}\n", slot_text(self.current));
        for (k, v) in [("previous", self.previous), ("pending", self.pending)] {
            if let Some(v) = v {
                t += &format!("{k} {}\n", slot_text(v));
            }
        }
        if let Some(b) = self.staged {
            t += &format!("staged {b}\n");
        }
        if self.seen > 0 {
            t += &format!("seen {}\n", self.seen);
        }
        if let Some(n) = self.trial {
            t += &format!("trial {n}\n");
        }
        for b in &self.bad {
            t += &format!("bad {b}\n");
        }
        if !self.note.is_empty() {
            t += &format!("note {}\n", self.note.replace(['\r', '\n'], " "));
        }
        let (tmp, path) = (dir.join("state.txt.new"), dir.join(STATE));
        let write = || {
            fs::create_dir_all(dir)?;
            let mut f = File::create(&tmp)?;
            f.write_all(t.as_bytes())?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, &path)?;
            sync_dir(dir)
        };
        write().map_err(|e| format!("can't write {}: {e}", path.display()))
    }

    pub fn mark_bad(&mut self, b: Build) {
        self.staged = self.staged.filter(|&s| s != b);
        if !self.bad.contains(&b) {
            self.bad.push(b);
            if self.bad.len() > MAX_BAD {
                self.bad.remove(0);
            }
        }
    }
}

/// Makes new and renamed entries of a folder survive a power cut. Windows has no such call for folders; NTFS
/// journals them itself.
fn sync_dir(dir: &Path) -> std::io::Result<()> {
    if cfg!(unix) { File::open(dir)?.sync_all() } else { Ok(()) }
}

/// [`sync_dir`] for `dir` and every folder in it.
fn sync_tree(dir: &Path) -> std::io::Result<()> {
    for e in fs::read_dir(dir)? {
        let e = e?;
        if e.file_type()?.is_dir() {
            sync_tree(&e.path())?;
        }
    }
    sync_dir(dir)
}

pub fn build_dir(dir: &Path, b: Build) -> PathBuf {
    dir.join("builds").join(b.to_string())
}

/// `b` is unpacked completely and has its server program.
pub fn is_installed(dir: &Path, b: Build) -> bool {
    let d = build_dir(dir, b);
    d.join(COMPLETE).is_file() && d.join(SERVER_EXE).is_file()
}

/// An archive entry's path inside the `server/` folder (at the top, or inside the release's one folder), or `None`
/// for entries outside it. `Err`: a path no release has (absolute, `..`, backslashes, drive letters).
fn server_path(name: &str) -> Result<Option<PathBuf>, String> {
    let parts: Vec<&str> = name.trim_end_matches('/').split('/').collect();
    if name.contains(['\\', ':', '\0']) || parts.iter().any(|p| p.is_empty() || *p == "." || *p == "..") {
        return Err(format!("the archive has an unsafe path {name:?}"));
    }
    let at = match parts.as_slice() {
        ["server", ..] => 1,
        [_, "server", ..] => 2,
        _ => return Ok(None),
    };
    Ok((parts.len() > at).then(|| parts[at..].iter().collect()))
}

/// Why Windows could not keep `part` as this very file name, if so. Archives are held to it everywhere, so one that
/// unpacks on Linux does on Windows.
fn name_problem(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.ends_with(|c: char| c.is_ascii_digit()));
    device || part.ends_with(['.', ' ']) || !part.bytes().all(|b| (b' '..0x7f).contains(&b) && !b"<>\"|?*".contains(&b))
}

fn open_archive(path: &Path) -> Result<zip::ZipArchive<File>, String> {
    let f = File::open(path).map_err(|e| format!("can't open the archive: {e}"))?;
    let z = zip::ZipArchive::new(f).map_err(|e| format!("not a zip archive: {e}"))?;
    if z.len() > MAX_ENTRIES {
        return Err("the archive has too many files".into());
    }
    Ok(z)
}

/// Checks paths, that no two entries would land on one file (also where case does not count), and that the server program `exe` is in it, without unpacking.
pub fn check_archive(path: &Path, exe: &str) -> Result<(), String> {
    let mut z = open_archive(path)?;
    let mut found = false;
    let (mut files, mut folders) = (HashSet::new(), HashSet::new());
    for i in 0..z.len() {
        let e = z.by_index_raw(i).map_err(|e| e.to_string())?;
        let name = e.name().map_err(|e| e.to_string())?;
        let Some(rel) = server_path(&name)? else { continue };
        let parts: Vec<String> = rel.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        if parts.iter().any(|p| name_problem(p)) {
            return Err(format!("the archive has a file name not every system can hold: {name:?}"));
        }
        let lower = parts.join("/").to_ascii_lowercase();
        folders.extend(lower.match_indices('/').map(|(i, _)| lower[..i].to_string()));
        if e.is_dir() {
            folders.insert(lower);
        } else {
            found |= rel == Path::new(exe);
            if !files.insert(lower) {
                return Err(format!("the archive has {name:?} twice"));
            }
        }
    }
    if let Some(n) = files.intersection(&folders).next() {
        return Err(format!("the archive has {n:?} as a file and as a folder"));
    }
    if found { Ok(()) } else { Err(format!("the archive has no server/{exe}")) }
}

fn unpack(archive: &Path, to: &Path) -> Result<(), StageError> {
    let bad = |e: String| StageError::Unusable(e);
    check_archive(archive, SERVER_EXE).map_err(bad)?;
    let mut z = open_archive(archive).map_err(bad)?;
    let mut left = MAX_UNPACKED;
    // The archive has its signed SHA-256, so this is the disk's trouble, not the build's.
    // Two entries for one file would fail the same way every time, though.
    let io = |e: std::io::Error| {
        let text = format!("can't unpack the archive: {e}");
        if e.kind() == std::io::ErrorKind::AlreadyExists { StageError::Unusable(text) } else { StageError::Retry(text) }
    };
    for i in 0..z.len() {
        let mut e = z.by_index(i).map_err(|e| bad(format!("can't unpack the archive: {e}")))?;
        let name = e.name().map_err(|e| bad(e.to_string()))?.into_owned();
        let Some(rel) = server_path(&name).map_err(bad)? else { continue };
        let path = to.join(&rel);
        if e.is_dir() {
            fs::create_dir_all(&path).map_err(io)?;
            continue;
        }
        if e.is_symlink() {
            return Err(bad("the archive has a link in server/: not used".into()));
        }
        if let Some(p) = path.parent() {
            fs::create_dir_all(p).map_err(io)?;
        }
        let mut out = fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(io)?;
        let n = std::io::copy(&mut (&mut e).take(left + 1), &mut out).map_err(io)?;
        left = left.checked_sub(n).ok_or_else(|| bad("the archive unpacks to too much data".into()))?;
        out.sync_all().map_err(io)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            // The zip may come from Windows, without modes: the server's own programs must be runnable.
            let program = rel.parent() == Some(Path::new("")) && rel.extension().is_none();
            let mode = if program || e.unix_mode().is_some_and(|m| m & 0o100 != 0) { 0o755 } else { 0o644 };
            fs::set_permissions(&path, fs::Permissions::from_mode(mode)).map_err(io)?;
        }
    }
    Ok(())
}

/// What `sixm-server --version` prints.
pub fn version_line() -> String {
    format!("sixm-server {} protocol {}", env!("CARGO_PKG_VERSION"), revived_net::proto::PROTO)
}

fn parse_version_line(s: &str) -> Option<([u16; 3], u32)> {
    let w: Vec<&str> = s.split_whitespace().collect();
    match w.as_slice() {
        ["sixm-server", v, "protocol", p] => Some((Build::parse(v)?.core, p.parse().ok()?)),
        _ => None,
    }
}

/// Runs `exe --version`: the program starts on this machine and is the version it should be. Returns its protocol.
fn try_out(exe: &Path, want: Build) -> Result<u32, StageError> {
    let bad = |e: String| Err(StageError::Unusable(e));
    let begun = Instant::now();
    let mut child = loop {
        match Command::new(exe).arg("--version").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() {
            Ok(c) => break c,
            // Another thread that starts a program right now briefly holds the file we just wrote open.
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && begun.elapsed() < Duration::from_secs(5) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(e) => {
                let text = format!("the new server does not start on this machine: {e}");
                // Another system's program, or its loader is missing. Anything else may pass (memory, a virus scanner).
                let format = if cfg!(windows) { [193, 216] } else { [8, 8] }; // ERROR_BAD_EXE_FORMAT, ..._MACHINE_TYPE_MISMATCH; ENOEXEC
                let never = e.kind() == std::io::ErrorKind::NotFound || e.raw_os_error().is_some_and(|c| format.contains(&c));
                return Err(if never { StageError::Unusable(text) } else { StageError::Retry(text) });
            }
        }
    };
    let status = loop {
        match child.try_wait().map_err(|e| StageError::Retry(e.to_string()))? {
            Some(s) => break s,
            None if begun.elapsed() > VERSION_TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(StageError::Retry("the new server did not answer --version in time".into()));
            }
            None => std::thread::sleep(Duration::from_millis(20)),
        }
    };
    let mut out = String::new();
    if let Some(o) = child.stdout.take() {
        let _ = o.take(4096).read_to_string(&mut out);
    }
    match parse_version_line(&out) {
        Some((core, proto)) if status.success() && core == want.core => Ok(proto),
        Some((core, _)) if status.success() => {
            bad(format!("the archive holds server {}, not {want}", Build { core, revision: 0 }))
        }
        _ => bad(format!("the new server does not run on this machine ({status})")),
    }
}

/// Why [`stage`] failed.
#[derive(Debug, PartialEq, Eq)]
pub enum StageError {
    /// The source or the disk: worth trying again.
    Retry(String),
    /// The build itself is unusable here.
    Unusable(String),
}

/// Downloads, verifies, unpacks and tries out a build. Returns its protocol. A build already here from the same
/// archive is only tried out.
pub fn stage(dir: &Path, source: &str, b: Build, a: &Archive) -> Result<u32, StageError> {
    let to = build_dir(dir, b);
    let io = |e: std::io::Error| StageError::Retry(format!("can't write to {}: {e}", dir.display()));
    let sha = hex(&a.sha256);
    let have = is_installed(dir, b) && fs::read_to_string(to.join(COMPLETE)).is_ok_and(|t| t.trim() == sha);
    if !have {
        let (zip, part) = (dir.join("download.part"), dir.join("unpack.part"));
        for old in [&part, &to] {
            if old.exists() {
                fs::remove_dir_all(old).map_err(io)?;
            }
        }
        fs::create_dir_all(&part).map_err(io)?;
        super::feed::fetch(source, a, &zip).map_err(StageError::Retry)?;
        let done = unpack(&zip, &part);
        let _ = fs::remove_file(&zip);
        if let Err(e) = done {
            let _ = fs::remove_dir_all(&part);
            return Err(e);
        }
        // The marker is only written once the files and their names are on the disk.
        sync_tree(&part).map_err(io)?;
        let mut mark = File::create(part.join(COMPLETE)).map_err(io)?;
        mark.write_all(format!("{sha}\n").as_bytes()).and_then(|()| mark.sync_all()).map_err(io)?;
        drop(mark);
        sync_dir(&part).map_err(io)?;
        let builds = dir.join("builds");
        fs::create_dir_all(&builds).map_err(io)?;
        fs::rename(&part, &to).map_err(io)?;
        sync_dir(&builds).and_then(|()| sync_dir(dir)).map_err(io)?;
    }
    try_out(&to.join(SERVER_EXE), b)
}

/// The installed server's version: [`BUILD_FILE`] beside it, or the version it was compiled as when that is
/// missing or belongs to another build.
pub fn installed_build(exe: &Path) -> Build {
    let compiled = Build::compiled();
    exe.parent()
        .and_then(|d| fs::read_to_string(d.join(BUILD_FILE)).ok())
        .and_then(|t| Build::parse(t.trim()))
        .filter(|b| b.core == compiled.core)
        .unwrap_or(compiled)
}

/// The supervisor's side: which program to run, and what to do when it ends.
pub struct Builds {
    dir: PathBuf,
    installed_exe: PathBuf,
    installed: Build,
    state: State,
    /// `state` could not be written: keep it rather than read the old one back.
    unsaved: bool,
    /// The file could not be read: what the builds here are for is unknown, so none is deleted.
    unread: bool,
}

impl Builds {
    pub fn open(dir: PathBuf, installed_exe: PathBuf, installed: Build) -> (Self, Vec<String>) {
        let mut said = Vec::new();
        let loaded = State::load(&dir);
        let unread = loaded.is_err();
        let state = loaded.unwrap_or_else(|e| {
            said.push(format!("updates: {e}; running the installed server"));
            State::default()
        });
        (Self { dir, installed_exe, installed, state, unsaved: false, unread }, said)
    }

    fn reload(&mut self) {
        let Ok(disk) = State::load(&self.dir) else { return };
        if self.unsaved {
            // Ours is newer, except for what the server asked for since. Write it now if the disk works again.
            self.state.pending = disk.pending;
            self.state.staged = disk.staged;
            self.state.seen = self.state.seen.max(disk.seen);
            if let Some(Some(b)) = disk.pending {
                self.state.bad.retain(|x| *x != b);
            }
            let _ = self.save();
        } else {
            self.state = disk;
        }
        self.unread = false;
    }

    fn save(&mut self) -> Option<String> {
        let r = self.state.save(&self.dir);
        self.unsaved = r.is_err();
        r.err().map(|e| format!("updates: {e}"))
    }

    pub fn build(&self) -> Build {
        self.state.current.unwrap_or(self.installed)
    }

    pub fn exe(&self) -> PathBuf {
        self.state.current.map_or_else(|| self.installed_exe.clone(), |b| build_dir(&self.dir, b).join(SERVER_EXE))
    }

    fn usable(&self, s: Slot) -> bool {
        s.is_none_or(|b| is_installed(&self.dir, b))
    }

    fn name(&self, s: Slot) -> String {
        s.map_or_else(|| format!("{} (the installed server)", self.installed), |b| b.to_string())
    }

    /// Before the supervisor's first run and after every planned restart: switches to a waiting build, and to the
    /// installed server when the operator replaced it with a newer one.
    pub fn switch(&mut self) -> Vec<String> {
        self.reload();
        let before = self.state.clone();
        let mut said = Vec::new();
        if let Some(cur) = self.state.current {
            if cur <= self.installed {
                said.push(format!("updates: the installed server {} replaces build {cur}", self.installed));
                self.state = State {
                    bad: std::mem::take(&mut self.state.bad),
                    pending: self.state.pending,
                    staged: self.state.staged,
                    seen: self.state.seen,
                    ..State::default()
                };
            } else if !self.usable(Some(cur)) {
                said.push(format!("updates: build {cur} is missing; going back"));
                self.back();
            }
        }
        if let Some(next) = self.state.pending.take() {
            // The installed server is as new or newer: that one, then.
            let next = next.filter(|&b| b > self.installed);
            let to = next.unwrap_or(self.installed);
            let from = self.build();
            if to == from {
                // It runs already.
            } else if !self.usable(next) {
                said.push(format!("updates: build {to} is missing; not switching"));
            } else {
                let old = self.state.current;
                // Going back by hand: the newer build must not come back by itself.
                if to < from {
                    if let Some(b) = old {
                        self.state.mark_bad(b);
                    }
                }
                // Go back to a build that proved itself, not to one still on trial.
                self.state.previous = match self.state.trial {
                    _ if to < from => None,
                    Some(_) => self.state.previous,
                    None => Some(old),
                };
                self.state.trial = next.map(|_| 0);
                self.state.current = next;
                self.state.note = format!("switched from {from} to {to}");
                said.push(format!("updates: {}", self.state.note));
            }
        }
        if self.state != before {
            if let Some(e) = self.save() {
                // Without a record a crash-looping build could not be left: don't start one.
                if self.state.current != before.current && self.state.current.is_some() {
                    self.state = before;
                    self.unsaved = false;
                    return vec![e, format!("updates: staying on {}", self.build())];
                }
                said.push(e);
            }
        }
        if !self.unread {
            self.prune();
        }
        said
    }

    /// Leaves `current` for the build before it, or the installed server.
    fn back(&mut self) {
        let prev = self.state.previous.take().flatten().filter(|&b| is_installed(&self.dir, b) && b > self.installed);
        if let Some(b) = self.state.current {
            self.state.mark_bad(b);
            if self.state.pending == Some(Some(b)) {
                self.state.pending = None;
            }
        }
        self.state.current = prev;
        // If that one crash-loops now too, the installed server is next.
        self.state.trial = prev.map(|_| 0);
    }

    fn roll_back(&mut self, why: &str) -> Vec<String> {
        let from = self.build();
        self.back();
        self.state.note = format!("rolled back from {from} to {}: {why}", self.name(self.state.current));
        let mut said = vec![format!("updates: {}", self.state.note)];
        said.extend(self.save());
        said
    }

    /// The running build ended. `Some`: it was new and is given up; start the one before it at once.
    pub fn exited(&mut self, outcome: &Outcome, ran: Duration, stable: Duration, max_failures: u32) -> Option<Vec<String>> {
        self.reload();
        let failures = self.state.trial?;
        if ran >= stable {
            self.state.trial = None;
            let _ = self.save();
            return None;
        }
        match outcome {
            Outcome::Unusable => Some(self.roll_back("it refused this server's arguments or config")),
            Outcome::Failed(how) if failures + 1 >= max_failures.min(TRIAL_FAILURES) => {
                Some(self.roll_back(&format!("it failed {} times in a row ({how})", failures + 1)))
            }
            Outcome::Failed(_) => {
                self.state.trial = Some(failures + 1);
                let _ = self.save();
                None
            }
            // Also a stop during a crash loop, which proves nothing.
            Outcome::Quit => None,
            Outcome::Restart => {
                if failures > 0 {
                    self.state.trial = Some(0);
                    let _ = self.save();
                }
                None
            }
        }
    }

    /// The program could not be started at all. `None`: it is the installed server, there is nothing else to run.
    pub fn cannot_start(&mut self, why: &str) -> Option<Vec<String>> {
        self.state.current?;
        Some(self.roll_back(&format!("it could not be started ({why})")))
    }

    /// Deletes builds that nothing points at. Only called while no server runs.
    fn prune(&self) {
        let keep: Vec<String> =
            [Some(self.state.current), self.state.previous, self.state.pending, Some(self.state.staged)].into_iter().flatten().flatten().map(|b| b.to_string()).collect();
        for e in fs::read_dir(self.dir.join("builds")).into_iter().flatten().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if Build::parse(&name).is_some() && !keep.contains(&name) {
                let _ = fs::remove_dir_all(e.path());
            }
        }
    }
}
