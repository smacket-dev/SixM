//! SixM: files inside one folder and nowhere else. Every step of a path is opened below the folder's own handle
//! (`cap-std`: `openat2` on Linux, `NtCreateFile` with a root handle on Windows), so `..`, a link that leads out, or
//! one swapped in while the path is walked gets nowhere. Links that stay inside are followed. Nothing here makes links.
//!
//! What a resource may reach, and how much, is decided in `files.rs`.

use std::io;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use cap_std::ambient_authority;
#[cfg(unix)]
use cap_std::fs::MetadataExt;
use cap_std::fs::{Dir, File, Metadata, OpenOptions};

/// Longest path below a folder, in bytes: `node_modules` nest deeper than a resource's own files.
pub const MAX_PATH: usize = 1024;
/// Most entries one folder is listed with.
pub const MAX_ENTRIES: usize = 20_000;

/// Why a file operation failed, as Node.js and C name it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FsError {
    pub code: &'static str,
    pub errno: i32,
    pub message: String,
}

macro_rules! codes {
    ($($name:ident $code:literal $errno:literal $text:literal;)*) => {
        #[allow(non_snake_case)]
        impl FsError {
            $(pub fn $name() -> Self { Self { code: $code, errno: $errno, message: $text.into() } })*
        }
    };
}

codes! {
    denied "EACCES" 13 "Permission denied";
    missing "ENOENT" 2 "No such file or directory";
    exists "EEXIST" 17 "File exists";
    not_a_folder "ENOTDIR" 20 "Not a directory";
    is_a_folder "EISDIR" 21 "Is a directory";
    not_empty "ENOTEMPTY" 39 "Directory not empty";
    invalid "EINVAL" 22 "Invalid argument";
    closed "EBADF" 9 "Bad file descriptor";
    too_large "EFBIG" 27 "File too large";
    no_room "ENOSPC" 28 "No space left on device";
    too_many "EMFILE" 24 "Too many open files";
    busy "EAGAIN" 11 "Too many file operations";
}

impl FsError {
    /// The same error, saying `why`.
    pub fn because(mut self, why: impl std::fmt::Display) -> Self {
        self.message = format!("{} ({why})", self.message);
        self
    }
}

impl std::fmt::Display for FsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl From<io::Error> for FsError {
    fn from(e: io::Error) -> Self {
        use io::ErrorKind as K;
        match e.kind() {
            K::NotFound => Self::missing(),
            // Also what cap-std says of a path that leads out.
            K::PermissionDenied => Self::denied(),
            K::AlreadyExists => Self::exists(),
            K::NotADirectory => Self::not_a_folder(),
            K::IsADirectory => Self::is_a_folder(),
            K::DirectoryNotEmpty => Self::not_empty(),
            K::InvalidInput | K::InvalidFilename => Self::invalid(),
            K::StorageFull | K::QuotaExceeded => Self::no_room(),
            K::FileTooLarge => Self::too_large(),
            _ => Self { code: "EIO", errno: 5, message: e.to_string() },
        }
    }
}

pub type Result<T> = std::result::Result<T, FsError>;

/// What is at a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Folder,
    Link,
    /// A pipe, a socket or a device. Never opened.
    Other,
}

#[derive(Clone, Copy, Debug)]
pub struct Stat {
    pub kind: Kind,
    pub size: u64,
    /// Milliseconds since 1970: last change, last read, creation.
    pub modified: f64,
    pub accessed: f64,
    pub created: f64,
    pub mode: u32,
    pub inode: u64,
    /// Which file it is, whatever its name: the disk and the file's number there.
    pub id: Option<(u64, u64)>,
    /// How many names it has. None are left once it is deleted while open.
    pub links: Option<u64>,
}

impl Stat {
    fn new(m: &Metadata) -> Self {
        let t = m.file_type();
        let kind = if t.is_symlink() {
            Kind::Link
        } else if t.is_dir() {
            Kind::Folder
        } else if t.is_file() {
            Kind::File
        } else {
            Kind::Other
        };
        let ms = |t: io::Result<cap_std::time::SystemTime>| {
            t.ok().and_then(|t| t.into_std().duration_since(UNIX_EPOCH).ok()).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
        };
        let modified = ms(m.modified());
        #[cfg(unix)]
        let mode = m.mode();
        #[cfg(not(unix))]
        let mode = if kind == Kind::Folder { 0o040_777 } else if m.permissions().readonly() { 0o100_444 } else { 0o100_666 };
        #[cfg(unix)]
        let inode = m.ino();
        #[cfg(not(unix))]
        let inode = 0;
        #[cfg(unix)]
        let (id, links) = (Some((m.dev(), m.ino())), Some(m.nlink()));
        #[cfg(windows)]
        let (id, links) = {
            use cap_primitives::fs::_WindowsByHandle as ByHandle;
            (ByHandle::volume_serial_number(m).map(u64::from).zip(ByHandle::file_index(m)), ByHandle::number_of_links(m).map(u64::from))
        };
        Self { kind, size: m.len(), modified, accessed: ms(m.accessed()), created: ms(m.created()), mode, inode, id, links }
    }
}

impl Stat {
    /// Of an open file.
    pub fn of_open(f: &std::fs::File) -> io::Result<Self> {
        Ok(Self::new(&Metadata::from_file(f)?))
    }
}

/// How to open a file.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mode {
    pub read: bool,
    pub write: bool,
    pub append: bool,
    pub truncate: bool,
    pub create: bool,
    /// Only if nothing is there yet.
    pub exclusive: bool,
}

impl Mode {
    pub const READ: Mode = Mode { read: true, write: false, append: false, truncate: false, create: false, exclusive: false };

    /// C's and Node.js's text: `r`, `r+`, `w`, `w+`, `a`, `a+`, with `b` or `t` ignored and `x` for "must be new".
    pub fn parse(text: &str) -> Option<Mode> {
        let mut chars = text.chars();
        let mut m = match chars.next()? {
            'r' => Mode::READ,
            'w' => Mode { write: true, truncate: true, create: true, ..Mode::default() },
            'a' => Mode { write: true, append: true, create: true, ..Mode::default() },
            _ => return None,
        };
        for c in chars {
            match c {
                '+' => (m.read, m.write) = (true, true),
                'x' if m.create => m.exclusive = true,
                // SixM's own: opens the file as it is and makes it if missing (Node.js's `O_CREAT` alone).
                'c' if m.read && !m.create => m.create = true,
                'b' | 't' | 's' => {}
                _ => return None,
            }
        }
        Some(m)
    }

    pub fn writes(self) -> bool {
        self.write || self.create || self.truncate
    }
}

/// Names Windows keeps for devices, with any extension: opening one opens the device, in every folder.
pub fn is_device_name(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or_default().trim_end().to_ascii_uppercase();
    match stem.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" => true,
        s => {
            let Some(n) = s.strip_prefix("COM").or_else(|| s.strip_prefix("LPT")) else { return false };
            matches!(n, "0" | "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "\u{b9}" | "\u{b2}" | "\u{b3}")
        }
    }
}

/// Checks a path below a folder and returns it `/`-separated, without `.` and empty parts; empty is the folder itself.
/// `..` is refused rather than worked out, as FiveM's sandbox does.
pub fn clean(path: &str) -> Result<String> {
    if path.len() > MAX_PATH {
        return Err(FsError::invalid().because(format_args!("the path is over {MAX_PATH} bytes")));
    }
    let mut out = String::with_capacity(path.len());
    for part in path.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        // `:` is a drive or an NTFS stream. Windows ignores dots and spaces at the end, so `.. ` would be `..`.
        if part.trim_end_matches(['.', ' ']).is_empty() {
            return Err(FsError::denied().because("a path may not contain `..`"));
        }
        if part.chars().any(|c| c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|')) {
            return Err(FsError::denied().because("the path has a character that isn't allowed"));
        }
        if cfg!(windows) && (is_device_name(part) || part.ends_with(['.', ' '])) {
            return Err(FsError::denied().because("Windows has no file of that name"));
        }
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str(part);
    }
    Ok(out)
}

/// A folder and what is below it. Paths are from [`clean`]; the empty one is the folder itself.
#[derive(Debug)]
pub struct Folder {
    dir: Dir,
}

fn at(path: &str) -> &Path {
    Path::new(if path.is_empty() { "." } else { path })
}

/// The folder a path is in, and its last part.
fn split(path: &str) -> (&str, &str) {
    path.rsplit_once('/').unwrap_or(("", path))
}

impl Folder {
    pub fn open(root: &Path) -> Result<Self> {
        Ok(Self { dir: Dir::open_ambient_dir(root, ambient_authority())? })
    }

    /// What is at `path`; a link itself with `follow` off.
    pub fn stat(&self, path: &str, follow: bool) -> Result<Stat> {
        let m = if path.is_empty() {
            self.dir.dir_metadata()?
        } else if follow {
            self.dir.metadata(at(path))?
        } else {
            self.dir.symlink_metadata(at(path))?
        };
        Ok(Stat::new(&m))
    }

    /// The same, or `None` where nothing is.
    pub fn look(&self, path: &str, follow: bool) -> Result<Option<Stat>> {
        match self.stat(path, follow) {
            Ok(s) => Ok(Some(s)),
            Err(e) if matches!(e.code, "ENOENT" | "ENOTDIR") => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Opens a regular file. Never a folder, and never a pipe or device, which could block the server.
    pub fn file(&self, path: &str, mode: Mode) -> Result<File> {
        match self.look(path, true)?.map(|s| s.kind) {
            _ if path.is_empty() => return Err(FsError::is_a_folder()),
            Some(_) if mode.exclusive => return Err(FsError::exists()),
            Some(Kind::Folder) => return Err(FsError::is_a_folder()),
            Some(Kind::Other | Kind::Link) => return Err(FsError::denied().because("not a regular file")),
            Some(Kind::File) => {}
            None if !mode.create => return Err(FsError::missing()),
            None => {}
        }
        let mut o = OpenOptions::new();
        o.read(mode.read).write(mode.write && !mode.append).append(mode.append).truncate(mode.truncate && !mode.exclusive);
        if mode.exclusive {
            o.create_new(true);
        } else {
            o.create(mode.create);
        }
        let file = self.dir.open_with(at(path), &o)?;
        if !file.metadata()?.is_file() {
            return Err(FsError::denied().because("not a regular file"));
        }
        Ok(file)
    }

    /// Names in a folder and what each is (links not followed), by name.
    pub fn list(&self, path: &str) -> Result<Vec<(String, Kind)>> {
        if self.stat(path, true)?.kind != Kind::Folder {
            return Err(FsError::not_a_folder());
        }
        let mut out = Vec::new();
        for e in self.dir.read_dir(at(path))? {
            let e = e?;
            if out.len() >= MAX_ENTRIES {
                return Err(FsError::too_large().because(format_args!("over {MAX_ENTRIES} entries")));
            }
            let t = e.file_type()?;
            let kind = if t.is_symlink() { Kind::Link } else if t.is_dir() { Kind::Folder } else if t.is_file() { Kind::File } else { Kind::Other };
            out.push((e.file_name().to_string_lossy().into_owned(), kind));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(out)
    }

    pub fn make_folder(&self, path: &str) -> Result<()> {
        if path.is_empty() {
            return Err(FsError::exists());
        }
        Ok(self.dir.create_dir(at(path))?)
    }

    pub fn remove_file(&self, path: &str) -> Result<()> {
        match self.stat(path, false)?.kind {
            Kind::Folder => Err(FsError::is_a_folder()),
            _ => Ok(self.dir.remove_file(at(path))?),
        }
    }

    /// Removes an empty folder; never the folder all of this is about.
    pub fn remove_folder(&self, path: &str) -> Result<()> {
        if path.is_empty() {
            return Err(FsError::denied().because("the resource's own folder stays"));
        }
        if self.stat(path, false)?.kind != Kind::Folder {
            return Err(FsError::not_a_folder());
        }
        Ok(self.dir.remove_dir(at(path))?)
    }

    pub fn rename(&self, from: &str, to: &Folder, new: &str) -> Result<()> {
        if from.is_empty() || new.is_empty() {
            return Err(FsError::denied().because("the resource's own folder stays"));
        }
        Ok(self.dir.rename(at(from), &to.dir, at(new))?)
    }

    /// Where `path` really is below this folder, links followed.
    pub fn real(&self, path: &str) -> Result<String> {
        if path.is_empty() {
            return Ok(String::new());
        }
        let real = self.dir.canonicalize(at(path))?;
        let real = real.to_string_lossy().replace('\\', "/");
        Ok(if real == "." { String::new() } else { real })
    }

    /// Replaces `path` as a whole: a new file beside it, then a rename, so a crash never leaves half of one. Folders on
    /// the way are made. A link there is refused, not replaced.
    pub fn replace(&self, path: &str, data: &[u8]) -> Result<()> {
        use io::Write;
        let (folder, name) = split(path);
        if name.is_empty() {
            return Err(FsError::is_a_folder());
        }
        if !folder.is_empty() {
            self.dir.create_dir_all(at(folder))?;
        }
        let parent = self.dir.open_dir(at(folder))?;
        match parent.symlink_metadata(name) {
            Ok(m) if !m.is_file() => return Err(FsError::denied().because("not a regular file")),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let tmp: PathBuf = format!(".sixm-{}.tmp", std::process::id()).into();
        // Left by a crash of a server with this process id.
        let _ = parent.remove_file(&tmp);
        let result = (|| {
            let mut f = parent.open_with(&tmp, OpenOptions::new().write(true).create_new(true))?;
            f.write_all(data)?;
            f.sync_all()?;
            drop(f);
            parent.rename(&tmp, &parent, name)
        })();
        if result.is_err() {
            let _ = parent.remove_file(&tmp);
        }
        Ok(result?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_cleaned_or_refused() {
        for (p, want) in [("", ""), ("/", ""), ("a/b.json", "a/b.json"), ("./a//b/", "a/b"), ("a\\b", "a/b"), ("..a/b..c", "..a/b..c")] {
            assert_eq!(clean(p).as_deref(), Ok(want), "{p}");
        }
        for p in ["..", "a/../b", "a\\..\\b", ".. /x", "... /x", ".../x", "C:/x", "a.txt:stream", "a\0b", "a\nb", "\\\\?\\C:\\x"] {
            assert_eq!(clean(p).unwrap_err().code, "EACCES", "{p:?}");
        }
        assert_eq!(clean(&"a/".repeat(600)).unwrap_err().code, "EINVAL");
    }

    #[test]
    fn windows_device_names_are_known() {
        for n in ["con", "NUL", "nul.txt", "Com1.log", "LPT9", "aux ", "aux .js", "COM\u{b9}", "conin$"] {
            assert!(is_device_name(n), "{n}");
        }
        for n in ["console", "null", "com", "com10", "auxiliary.js", "a.con"] {
            assert!(!is_device_name(n), "{n}");
        }
        if cfg!(windows) {
            for p in ["a/nul", "con.txt", "x.txt.", "x.txt "] {
                assert_eq!(clean(p).unwrap_err().code, "EACCES", "{p}");
            }
        }
    }

    #[test]
    fn modes_are_c_and_node_ones() {
        assert_eq!(Mode::parse("rb"), Some(Mode::READ));
        assert!(Mode::parse("r+").is_some_and(|m| m.read && m.write && !m.create));
        assert!(Mode::parse("wx").is_some_and(|m| m.exclusive && m.truncate));
        assert!(Mode::parse("a+b").is_some_and(|m| m.append && m.read));
        assert!(Mode::parse("r+c").is_some_and(|m| m.create && m.write && !m.append && !m.truncate));
        for bad in ["", "x", "rx", "rw", "+", "wc"] {
            assert_eq!(Mode::parse(bad), None, "{bad}");
        }
    }
}
