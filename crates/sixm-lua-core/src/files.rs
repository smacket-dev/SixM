//! SixM: server scripts' files: which folder a path means, who may use it, and how much. Lua's `io` and `os`, JavaScript's
//! `fs` and `require` (crates/sixm-js) and `SaveResourceFile` all go through [`Disk`]. From FiveM's public
//! [sandbox page](https://docs.fivem.net/docs/developers/sandbox/); see `docs/sixm/files.md`.
//!
//! A path is `@resource/path`, the full path of a resource's folder and below, or a path in the script's own folder.
//! A resource uses its own folder. Another's needs `add_filesystem_permission`. Nothing else on the disk exists for it.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use super::folder::{clean, Folder, FsError, Kind, Mode, Result, Stat};
use super::{FileSource, Host, Res, Shared, Side, MAX_RESOURCE_FILE};

/// Largest a script may make a file it writes piece by piece.
pub const MAX_FILE: u64 = 64 << 20;
/// Files one resource may have open.
pub const MAX_OPEN: usize = 64;
/// How much larger one resource may make its folders while the server runs. Every new file or folder counts as 4 KiB.
pub const MAX_GROWTH: u64 = 1 << 30;
const ENTRY: u64 = 4096;
/// What one resource may do a second, and at once.
const OPS: (f64, f64) = (2000.0, 20_000.0);
const READ: (f64, f64) = (32.0 * 1_048_576.0, 256.0 * 1_048_576.0);
const WRITE: (f64, f64) = (8.0 * 1_048_576.0, 64.0 * 1_048_576.0);

/// What `add_filesystem_permission` gives one resource on another's folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FileAccess {
    Read,
    /// Reading too.
    Write,
}

struct Bucket {
    left: Cell<f64>,
    at: Cell<Instant>,
}

impl Bucket {
    fn new((_, burst): (f64, f64)) -> Self {
        Self { left: Cell::new(burst), at: Cell::new(Instant::now()) }
    }

    fn take(&self, n: f64, (rate, burst): (f64, f64)) -> Result<()> {
        let now = Instant::now();
        let have = (self.left.get() + now.duration_since(self.at.get()).as_secs_f64() * rate).min(burst);
        self.at.set(now);
        let ok = have >= n;
        self.left.set(if ok { have - n } else { have });
        if ok { Ok(()) } else { Err(FsError::busy()) }
    }
}

/// What one resource has used. Kept by name while the server runs, so a restart gives nothing back.
struct Desk {
    ops: Bucket,
    read: Bucket,
    write: Bucket,
    grown: Cell<u64>,
    open: Cell<usize>,
}

impl Desk {
    fn new() -> Self {
        Self { ops: Bucket::new(OPS), read: Bucket::new(READ), write: Bucket::new(WRITE), grown: Cell::new(0), open: Cell::new(0) }
    }

    fn op(&self) -> Result<()> {
        self.ops.take(1.0, OPS)
    }

    fn reads(&self, bytes: u64) -> Result<()> {
        self.read.take(bytes as f64, READ)
    }

    fn writes(&self, bytes: u64) -> Result<()> {
        self.write.take(bytes as f64, WRITE)
    }

    fn grows(&self, bytes: u64) -> Result<()> {
        let grown = self.grown.get().saturating_add(bytes);
        if grown > MAX_GROWTH {
            return Err(FsError::no_room().because(format_args!("this resource added {} MiB since the server started", MAX_GROWTH >> 20)));
        }
        self.grown.set(grown);
        Ok(())
    }

    fn shrinks(&self, bytes: u64) {
        self.grown.set(self.grown.get().saturating_sub(bytes));
    }
}

/// A resource's folder, as scripts name it.
#[derive(Debug)]
struct Mount {
    name: String,
    /// `/`-separated, as `GetResourcePath` gives it.
    shown: String,
    shown_parts: Vec<String>,
    /// With links followed.
    real: PathBuf,
    real_parts: Vec<String>,
}

fn parts(path: &str) -> Vec<String> {
    let path = path.strip_prefix("\\\\?\\").or_else(|| path.strip_prefix("//?/")).unwrap_or(path);
    path.split(['/', '\\']).filter(|p| !p.is_empty()).map(|p| if cfg!(windows) { p.to_lowercase() } else { p.to_string() }).collect()
}

/// Without `.` and `..`, worked out from the text.
fn tidy(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            c => out.push(c),
        }
    }
    out
}

fn text(path: &Path) -> String {
    let t = path.to_string_lossy();
    let t = t.strip_prefix("\\\\?\\").unwrap_or(&t);
    if cfg!(windows) { t.replace('\\', "/") } else { t.to_string() }
}

impl Mount {
    fn new(name: &str, dir: &Path) -> Self {
        let shown = tidy(&std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf()));
        let real = std::fs::canonicalize(dir).unwrap_or_else(|_| shown.clone());
        let shown = text(&shown);
        Self { name: name.into(), shown_parts: parts(&shown), real_parts: parts(&text(&real)), shown, real }
    }

    /// How many parts of `path` lead to this folder, if it is this folder or below it.
    fn holds(&self, path: &[String]) -> Option<usize> {
        [&self.shown_parts, &self.real_parts].into_iter().find(|m| path.starts_with(m)).map(Vec::len)
    }
}

/// Open files by [`Stat::id`].
type Held = RefCell<HashMap<(u64, u64), usize>>;

/// Every resource's folder, who may use which, and what each has used.
#[derive(Default)]
pub(crate) struct Files {
    mounts: RefCell<BTreeMap<String, Rc<Mount>>>,
    grants: RefCell<BTreeMap<(String, String), FileAccess>>,
    desks: RefCell<BTreeMap<String, Rc<Desk>>>,
    /// Files scripts have open, and how often each is.
    held: Rc<Held>,
    /// The server's own folder and files. Where a resource's folder holds one of them, scripts can't reach it.
    protected: RefCell<Vec<PathBuf>>,
}

impl Files {
    fn desk(&self, res: &str) -> Rc<Desk> {
        self.desks.borrow_mut().entry(res.to_string()).or_insert_with(|| Rc::new(Desk::new())).clone()
    }

    pub fn mount(&self, name: &str, dir: &Path) {
        let mount = Rc::new(Mount::new(name, dir));
        self.mounts.borrow_mut().insert(name.to_string(), mount);
    }

    fn mount_all(&self, folders: Vec<(String, PathBuf)>) {
        *self.mounts.borrow_mut() = folders.into_iter().map(|(name, dir)| (name.clone(), Rc::new(Mount::new(&name, &dir)))).collect();
    }

    /// Whether a script has this file open: its room is given back when it is closed, not when its name goes.
    fn in_use(&self, s: &Stat) -> bool {
        let held = self.held.borrow();
        !held.is_empty() && s.id.is_none_or(|id| held.contains_key(&id))
    }

    /// Bytes given back when `s` is deleted or replaced.
    fn frees(&self, s: &Stat) -> u64 {
        ENTRY + if self.in_use(s) { 0 } else { s.size }
    }

    pub fn shown(&self, name: &str) -> Option<String> {
        self.mounts.borrow().get(name).map(|m| m.shown.clone())
    }

    /// The folder `path` is in and the rest of it, for `me`. The folder is checked, the rest only cleaned.
    fn find(&self, me: &str, path: &str) -> Result<(Rc<Mount>, String)> {
        let mounts = self.mounts.borrow();
        let own = || mounts.get(me).cloned().ok_or_else(|| FsError::denied().because("this resource has no folder"));
        if let Some(rest) = path.strip_prefix('@') {
            let (name, rest) = rest.split_once(['/', '\\']).unwrap_or((rest, ""));
            let mount = mounts.get(name).cloned().ok_or_else(|| FsError::missing().because(format_args!("there is no resource {name}")))?;
            return Ok((mount, clean(rest)?));
        }
        let absolute = path.starts_with(['/', '\\']) || path.as_bytes().get(1) == Some(&b':');
        if !absolute {
            return Ok((own()?, clean(path)?));
        }
        let all = parts(path);
        if all.iter().any(|p| p == "..") {
            return Err(FsError::denied().because("a path may not contain `..`"));
        }
        // The deepest folder, should one hold another.
        let Some((n, mount)) = mounts.values().filter_map(|m| Some((m.holds(&all)?, m))).max_by_key(|(n, _)| *n) else {
            return Err(FsError::denied().because("scripts reach resource folders only"));
        };
        // The rest from the text itself: `parts` changes the case on Windows.
        let raw = path.strip_prefix("\\\\?\\").or_else(|| path.strip_prefix("//?/")).unwrap_or(path);
        let rest: Vec<&str> = raw.split(['/', '\\']).filter(|p| !p.is_empty()).skip(n).collect();
        Ok((mount.clone(), clean(&rest.join("/"))?))
    }

    fn allowed(&self, me: &str, target: &str, access: FileAccess) -> Result<()> {
        if me == target || self.grants.borrow().get(&(me.to_string(), target.to_string())).is_some_and(|a| *a >= access) {
            return Ok(());
        }
        let word = if access == FileAccess::Write { "write" } else { "read" };
        Err(FsError::denied().because(format_args!("the owner can allow it: add_filesystem_permission {me} {word} {target}")))
    }

    pub fn may_write(&self, me: &str, target: &str) -> bool {
        self.allowed(me, target, FileAccess::Write).is_ok()
    }

    /// Refuses the server's own files, where a resource's folder has some of them inside.
    fn unprotected(&self, mount: &Mount, rel: &str) -> Result<()> {
        let protected = self.protected.borrow();
        let mut inside = protected.iter().filter(|p| p.starts_with(&mount.real)).peekable();
        if inside.peek().is_none() {
            return Ok(());
        }
        let target = mount.real.join(rel);
        // What isn't there yet is where its nearest folder is.
        let real = target.ancestors().find_map(|a| {
            Some(std::fs::canonicalize(a).ok()?.join(target.strip_prefix(a).ok()?))
        });
        let real = real.unwrap_or(target);
        if inside.any(|p| real.starts_with(p) || (p.starts_with(&real) && real != mount.real)) {
            return Err(FsError::denied().because("this belongs to the server"));
        }
        Ok(())
    }
}

/// A path that passed the checks.
struct Place {
    mount: Rc<Mount>,
    folder: Folder,
    rel: String,
}

/// One resource's way to files.
#[derive(Clone)]
pub struct Disk {
    sh: Weak<Shared>,
    res: String,
    /// When the resource's code that runs now has to end.
    deadline: Rc<Cell<Option<Instant>>>,
    /// How far past that work may still begin.
    grace: Duration,
}

impl Disk {
    pub(crate) fn new(sh: &Rc<Shared>, res: &Res) -> Self {
        Self { sh: Rc::downgrade(sh), res: res.name.clone(), deadline: res.deadline.clone(), grace: Duration::ZERO }
    }

    /// For `SaveResourceFile`, which waits for the disk: after a few saves on a slow one, the last still counts.
    pub(crate) fn patient(mut self) -> Self {
        self.grace = Duration::from_secs(1);
        self
    }

    /// Whether the resource's code has used up its time. The engines notice only between a script's own steps, so
    /// each piece of work here asks first.
    pub fn late(&self) -> bool {
        self.deadline.get().is_some_and(|at| Instant::now() > at + self.grace)
    }

    fn in_time(&self) -> Result<()> {
        if self.late() { Err(FsError::busy().because("the script ran over its time")) } else { Ok(()) }
    }

    fn shared(&self) -> Result<Rc<Shared>> {
        self.sh.upgrade().ok_or_else(FsError::denied)
    }

    /// The place, for one operation.
    fn place(&self, path: &str, access: FileAccess) -> Result<(Rc<Desk>, Place)> {
        let sh = self.sh.upgrade().filter(|sh| sh.side == Side::Server).ok_or_else(FsError::denied)?;
        self.in_time()?;
        let desk = sh.disk.desk(&self.res);
        desk.op()?;
        let (mount, rel) = sh.disk.find(&self.res, path)?;
        sh.disk.allowed(&self.res, &mount.name, access)?;
        sh.disk.unprotected(&mount, &rel)?;
        let folder = Folder::open(&mount.real)?;
        // C# runs outside the sandbox with all the rights of the server, so a script may not write some and have it
        // started. The real name too: on Windows a file has a short one besides.
        let library = |name: &str| name.to_ascii_lowercase().ends_with(".dll");
        if access == FileAccess::Write && (library(&rel) || folder.real(&rel).is_ok_and(|r| library(&r))) {
            return Err(FsError::denied().because("scripts can't make or change .dll files"));
        }
        Ok((desk, Place { mount, folder, rel }))
    }

    /// The full path of `resource`'s folder (`GetResourcePath`).
    pub fn folder_of(&self, resource: &str) -> Option<String> {
        self.sh.upgrade()?.disk.shown(resource)
    }

    pub fn stat(&self, path: &str, follow: bool) -> Result<Stat> {
        let (_, p) = self.place(path, FileAccess::Read)?;
        p.folder.stat(&p.rel, follow)
    }

    /// A whole file, if it takes at most `room` bytes.
    pub fn read(&self, path: &str, room: u64) -> Result<Vec<u8>> {
        let (desk, p) = self.place(path, FileAccess::Read)?;
        let file = p.folder.file(&p.rel, Mode::READ)?;
        let size = file.metadata()?.len();
        let limit = room.min(MAX_RESOURCE_FILE);
        let over = || FsError::too_large().because(format_args!("at most {limit} bytes can be read at once here"));
        if size > limit {
            return Err(over());
        }
        desk.reads(size)?;
        let mut out = Vec::with_capacity(size as usize);
        // One more than allowed, in case it grew.
        file.into_std().take(limit + 1).read_to_end(&mut out)?;
        if out.len() as u64 > limit {
            return Err(over());
        }
        Ok(out)
    }

    pub fn open(&self, path: &str, mode: Mode) -> Result<OpenFile> {
        let (desk, p) = self.place(path, if mode.writes() { FileAccess::Write } else { FileAccess::Read })?;
        if desk.open.get() >= MAX_OPEN {
            return Err(FsError::too_many().because(format_args!("at most {MAX_OPEN} for one resource")));
        }
        let before = p.folder.look(&p.rel, true)?;
        let makes = before.is_none() && mode.create;
        if makes {
            desk.grows(ENTRY)?;
        }
        let file = match p.folder.file(&p.rel, mode) {
            Ok(f) => f.into_std(),
            Err(e) => {
                if makes {
                    desk.shrinks(ENTRY);
                }
                return Err(e);
            }
        };
        if mode.truncate {
            desk.shrinks(before.map_or(0, |s| s.size));
        }
        let held = self.shared()?.disk.held.clone();
        let id = Stat::of_open(&file)?.id;
        if let Some(id) = id {
            *held.borrow_mut().entry(id).or_insert(0) += 1;
        }
        desk.open.set(desk.open.get() + 1);
        Ok(OpenFile { file, mode, desk, held, id })
    }

    /// Writes a whole file (or adds to it), as `mode` says.
    pub fn write(&self, path: &str, data: &[u8], mode: Mode) -> Result<()> {
        if data.len() as u64 > MAX_RESOURCE_FILE {
            return Err(FsError::too_large());
        }
        self.open(path, mode)?.write(data, None)
    }

    /// `SaveResourceFile`: replaces the file as a whole, making the folders it is in.
    pub(crate) fn save(&self, path: &str, data: &[u8]) -> Result<()> {
        let (desk, p) = self.place(path, FileAccess::Write)?;
        desk.writes(data.len() as u64)?;
        let sh = self.shared()?;
        let before = p.folder.look(&p.rel, false)?.map_or(0, |s| sh.disk.frees(&s));
        // The file, and the folders it needs.
        let mut makes = 1;
        for (end, _) in p.rel.rmatch_indices('/') {
            if p.folder.look(&p.rel[..end], true)?.is_some() {
                break;
            }
            makes += 1;
        }
        let after = data.len() as u64 + ENTRY * makes;
        desk.grows(after)?;
        match p.folder.replace(&p.rel, data) {
            Ok(()) => desk.shrinks(before),
            Err(e) => {
                desk.shrinks(after);
                return Err(e);
            }
        }
        Ok(())
    }

    pub fn list(&self, path: &str) -> Result<Vec<(String, Kind)>> {
        let (_, p) = self.place(path, FileAccess::Read)?;
        p.folder.list(&p.rel)
    }

    /// Makes a folder; with `all`, those it is in too, and it may be there already. Whether it made any.
    pub fn make_folder(&self, path: &str, all: bool) -> Result<bool> {
        let (desk, p) = self.place(path, FileAccess::Write)?;
        let make = |rel: &str| {
            desk.grows(ENTRY)?;
            p.folder.make_folder(rel).inspect_err(|_| desk.shrinks(ENTRY))
        };
        if !all {
            return make(&p.rel).map(|()| true);
        }
        let mut made = false;
        let ends = p.rel.match_indices('/').map(|(i, _)| i).chain([p.rel.len()]);
        for end in ends {
            let rel = &p.rel[..end];
            match p.folder.look(rel, true)?.map(|s| s.kind) {
                Some(Kind::Folder) => {}
                Some(_) => return Err(if end == p.rel.len() { FsError::exists() } else { FsError::not_a_folder() }),
                None => {
                    desk.op()?;
                    make(rel)?;
                    made = true;
                }
            }
        }
        Ok(made)
    }

    pub fn remove_file(&self, path: &str) -> Result<()> {
        let (desk, p) = self.place(path, FileAccess::Write)?;
        self.unlink(&desk, &p.folder, &p.rel)
    }

    fn unlink(&self, desk: &Desk, folder: &Folder, rel: &str) -> Result<()> {
        let frees = self.shared()?.disk.frees(&folder.stat(rel, false)?);
        folder.remove_file(rel)?;
        desk.shrinks(frees);
        Ok(())
    }

    pub fn remove_folder(&self, path: &str) -> Result<()> {
        let (desk, p) = self.place(path, FileAccess::Write)?;
        p.folder.remove_folder(&p.rel)?;
        desk.shrinks(ENTRY);
        Ok(())
    }

    /// A file, or a folder with all in it. Links are removed, not followed.
    pub fn remove_all(&self, path: &str) -> Result<()> {
        let (desk, p) = self.place(path, FileAccess::Write)?;
        if p.rel.is_empty() {
            return Err(FsError::denied().because("the resource's own folder stays"));
        }
        // Folders to look into (false), and to remove once what was in them is gone (true).
        let mut todo = vec![(p.rel.clone(), false)];
        if p.folder.stat(&p.rel, false)?.kind != Kind::Folder {
            return self.unlink(&desk, &p.folder, &p.rel);
        }
        while let Some((rel, empty)) = todo.pop() {
            self.in_time()?;
            desk.op()?;
            if empty {
                p.folder.remove_folder(&rel)?;
                desk.shrinks(ENTRY);
                continue;
            }
            todo.push((rel.clone(), true));
            for (name, kind) in p.folder.list(&rel)? {
                let below = format!("{rel}/{name}");
                if kind == Kind::Folder {
                    todo.push((below, false));
                } else {
                    self.in_time()?;
                    desk.op()?;
                    self.unlink(&desk, &p.folder, &below)?;
                }
            }
        }
        Ok(())
    }

    pub fn rename(&self, from: &str, to: &str) -> Result<()> {
        let (desk, a) = self.place(from, FileAccess::Write)?;
        let (_, b) = self.place(to, FileAccess::Write)?;
        // What it takes the place of.
        let sh = self.shared()?;
        let over = b.folder.look(&b.rel, false)?.filter(|s| s.kind == Kind::File).map_or(0, |s| sh.disk.frees(&s));
        let same = a.mount.name == b.mount.name && a.rel == b.rel;
        a.folder.rename(&a.rel, &b.folder, &b.rel)?;
        if !same {
            desk.shrinks(over);
        }
        Ok(())
    }

    pub fn copy(&self, from: &str, to: &str, exclusive: bool) -> Result<()> {
        let real = |path: &str, access| -> Result<Option<(String, String)>> {
            let (_, p) = self.place(path, access)?;
            Ok(p.folder.real(&p.rel).ok().map(|r| (p.mount.name.clone(), r)))
        };
        if let (Some(a), Some(b)) = (real(from, FileAccess::Read)?, real(to, FileAccess::Write)?) {
            // Opening the target would empty the source.
            if a == b {
                return if exclusive { Err(FsError::exists()) } else { Ok(()) };
            }
        }
        let mut a = self.open(from, Mode::READ)?;
        if a.stat()?.size > MAX_FILE {
            return Err(FsError::too_large());
        }
        let mut b = self.open(to, Mode { write: true, create: true, truncate: true, exclusive, ..Mode::default() })?;
        loop {
            self.in_time()?;
            let piece = a.read(1 << 20, None)?;
            if piece.is_empty() {
                return Ok(());
            }
            b.write(&piece, None)?;
        }
    }

    /// The full path with links followed.
    pub fn real(&self, path: &str) -> Result<String> {
        let (_, p) = self.place(path, FileAccess::Read)?;
        let rel = p.folder.real(&p.rel)?;
        Ok(if rel.is_empty() { p.mount.shown.clone() } else { format!("{}/{rel}", p.mount.shown) })
    }
}

/// A file a script has open.
pub struct OpenFile {
    file: std::fs::File,
    mode: Mode,
    desk: Rc<Desk>,
    held: Rc<Held>,
    id: Option<(u64, u64)>,
}

impl Drop for OpenFile {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            let mut held = self.held.borrow_mut();
            let left = held.get(&id).map_or(0, |n| n - 1);
            if left == 0 {
                held.remove(&id);
                // Deleted while it was open: its bytes go now.
                if let Some(s) = Stat::of_open(&self.file).ok().filter(|s| s.links == Some(0)) {
                    self.desk.shrinks(s.size);
                }
            } else {
                held.insert(id, left);
            }
        }
        self.desk.open.set(self.desk.open.get() - 1);
    }
}

impl OpenFile {
    pub fn can_write(&self) -> bool {
        self.mode.write
    }

    /// Up to `want` bytes from `at`, or from where the last read or write ended. Empty at the end.
    pub fn read(&mut self, want: usize, at: Option<u64>) -> Result<Vec<u8>> {
        if !self.mode.read {
            return Err(FsError::closed().because("not open for reading"));
        }
        self.desk.op()?;
        self.at(at, |me| {
            let here = me.file.stream_position()?;
            let left = me.file.metadata()?.len().saturating_sub(here);
            let n = left.min(want as u64);
            me.desk.reads(n)?;
            let mut out = Vec::with_capacity(n as usize);
            (&mut me.file).take(n).read_to_end(&mut out)?;
            Ok(out)
        })
    }

    /// Writes all of `data` at `at`, or where the last read or write ended.
    pub fn write(&mut self, data: &[u8], at: Option<u64>) -> Result<()> {
        if !self.mode.write {
            return Err(FsError::closed().because("not open for writing"));
        }
        self.desk.op()?;
        if data.is_empty() {
            return Ok(());
        }
        self.at(at.filter(|_| !self.mode.append), |me| {
            let len = me.file.metadata()?.len();
            let here = if me.mode.append { len } else { me.file.stream_position()? };
            let grown = me.fits(len, here.saturating_add(data.len() as u64))?;
            me.desk.writes(data.len() as u64).inspect_err(|_| me.desk.shrinks(grown))?;
            Ok(me.file.write_all(data)?)
        })
    }

    /// Counts a file of `len` bytes growing to `end`: by how much.
    fn fits(&self, len: u64, end: u64) -> Result<u64> {
        let grown = end.saturating_sub(len);
        if grown > 0 && end > MAX_FILE {
            return Err(FsError::too_large().because(format_args!("at most {} MiB", MAX_FILE >> 20)));
        }
        self.desk.grows(grown)?;
        Ok(grown)
    }

    fn at<T>(&mut self, at: Option<u64>, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        let Some(at) = at else { return f(self) };
        let before = self.file.stream_position()?;
        self.file.seek(SeekFrom::Start(at))?;
        let out = f(self);
        self.file.seek(SeekFrom::Start(before))?;
        out
    }

    pub fn seek(&mut self, to: SeekFrom) -> Result<u64> {
        Ok(self.file.seek(to)?)
    }

    pub fn set_len(&mut self, len: u64) -> Result<()> {
        if !self.mode.write {
            return Err(FsError::invalid().because("not open for writing"));
        }
        self.desk.op()?;
        let before = self.file.metadata()?.len();
        self.fits(before, len)?;
        self.file.set_len(len)?;
        self.desk.shrinks(before.saturating_sub(len));
        Ok(())
    }

    pub fn stat(&self) -> Result<Stat> {
        self.desk.op()?;
        Ok(Stat::of_open(&self.file)?)
    }
}

impl Host {
    /// `res`'s way to files. Every call fails where scripts have none (on clients).
    pub fn disk(&self, res: &str) -> Disk {
        let deadline = self.sh.upgrade().and_then(|sh| sh.resources.borrow().get(res).map(|r| r.deadline.clone())).unwrap_or_default();
        Disk { sh: self.sh.clone(), res: res.to_string(), deadline, grace: Duration::ZERO }
    }
}

impl super::Engine {
    /// Every resource there is with its folder, after a scan: what `@name` and full paths mean, and `GetResourcePath`.
    pub fn set_resource_folders(&mut self, folders: Vec<(String, PathBuf)>) {
        self.sh.disk.mount_all(folders);
    }

    /// `add_filesystem_permission`: `resource` may use the files of `target`.
    pub fn permit_files(&mut self, resource: &str, access: FileAccess, target: &str) {
        let mut grants = self.sh.disk.grants.borrow_mut();
        let a = grants.entry((resource.to_string(), target.to_string())).or_insert(access);
        *a = access.max(*a);
    }

    /// The server's own folder and files, which no script reaches even where a resource's folder holds them.
    pub fn protect_files(&mut self, paths: Vec<PathBuf>) {
        *self.sh.disk.protected.borrow_mut() = paths.into_iter().map(|p| std::fs::canonicalize(&p).unwrap_or(p)).collect();
    }
}

/// `LoadResourceFile`: any resource's file, as FiveM has it. `Ok(None)`: no such file.
pub(crate) fn load(sh: &Shared, source: Option<FileSource>, resource: &str, path: &str, limit: u64) -> std::result::Result<Option<Vec<u8>>, String> {
    let clean = |p: &str| sixm_resources::files::clean_path(p).map_err(|e| e.to_string());
    match source {
        None => Ok(None),
        Some(FileSource::Folder(dir)) => {
            let rel = clean(path)?;
            let mount = sh.disk.mounts.borrow().get(resource).cloned().unwrap_or_else(|| Rc::new(Mount::new(resource, &dir)));
            let read = || -> Result<Option<Vec<u8>>> {
                sh.disk.unprotected(&mount, &rel)?;
                let folder = Folder::open(&dir)?;
                if !matches!(folder.look(&rel, true)?.map(|s| s.kind), Some(Kind::File)) {
                    return Ok(None);
                }
                let file = folder.file(&rel, Mode::READ)?;
                let size = file.metadata()?.len();
                if size > limit {
                    return Err(FsError::too_large().because(format_args!("the file takes {size} bytes; at most {limit} are allowed")));
                }
                let mut out = Vec::with_capacity(size as usize);
                file.into_std().take(limit + 1).read_to_end(&mut out)?;
                if out.len() as u64 > limit {
                    return Err(FsError::too_large().because(format_args!("at most {limit} bytes are allowed")));
                }
                Ok(Some(out))
            };
            read().map_err(|e| e.to_string())
        }
        Some(FileSource::Files(map)) => match map.get(&clean(path)?) {
            None => Ok(None),
            Some(at) => match std::fs::metadata(at) {
                Ok(m) if m.len() > limit => Err(format!("the file takes {} bytes; at most {limit} are allowed", m.len())),
                Ok(_) => std::fs::read(at).map(Some).map_err(|e| e.to_string()),
                Err(_) => Ok(None),
            },
        },
    }
}
