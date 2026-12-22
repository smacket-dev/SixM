//! SixM v0.4: reading and writing files inside one resource's folder (`LoadResourceFile`,
//! `SaveResourceFile`, and the asset server's file list).
//!
//! Every path is relative to the resource folder and must stay inside it. [`clean_path`] checks the
//! text (no absolute paths, drive letters, `..`, `:` streams, control characters or empty parts), and
//! [`resolve_existing`] / [`resolve_for_write`] check the disk too: links are followed and the real
//! location must still be under the resource folder's real location.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Largest path accepted, in bytes.
pub const MAX_PATH_BYTES: usize = 260;

/// Why a resource file path is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathError {
    Empty,
    TooLong,
    Absolute,
    /// `..`, `.` or an empty part (`a//b`).
    BadPart,
    /// A control character, `:` (drive letters, NTFS streams) or a character Windows can't store.
    BadChar,
    /// The path leaves the resource folder once links are followed.
    Escapes,
    /// The resource folder itself can't be read.
    NoFolder(String),
}

impl std::fmt::Display for PathError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PathError::Empty => write!(f, "the file name is empty"),
            PathError::TooLong => write!(f, "the file name is over {MAX_PATH_BYTES} bytes"),
            PathError::Absolute => write!(f, "the file name must be relative to the resource folder"),
            PathError::BadPart => write!(f, "the file name may not contain `..`, `.` or empty parts"),
            PathError::BadChar => write!(f, "the file name has a character that isn't allowed (control, `:`, `*`, `?`, `\"`, `<`, `>`, `|`)"),
            PathError::Escapes => write!(f, "the file is outside the resource folder"),
            PathError::NoFolder(e) => write!(f, "can't read the resource folder: {e}"),
        }
    }
}

impl std::error::Error for PathError {}

/// Checks a resource-relative path and returns it `/`-separated (a `\` counts as `/`, and one leading
/// `./` or `/` is not accepted: paths are always relative).
pub fn clean_path(path: &str) -> Result<String, PathError> {
    if path.is_empty() {
        return Err(PathError::Empty);
    }
    if path.len() > MAX_PATH_BYTES {
        return Err(PathError::TooLong);
    }
    let p = path.replace('\\', "/");
    if p.starts_with('/') {
        return Err(PathError::Absolute);
    }
    if p.chars().any(|c| c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|')) {
        // `:` also catches `C:` drive prefixes and `file:stream` on NTFS.
        return Err(if p.as_bytes().get(1) == Some(&b':') { PathError::Absolute } else { PathError::BadChar });
    }
    for part in p.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(PathError::BadPart);
        }
        // Windows ignores trailing dots and spaces, so `..` could hide as `.. ` or `...`.
        if part.trim_end_matches(['.', ' ']).is_empty() {
            return Err(PathError::BadPart);
        }
    }
    Ok(p)
}

fn real_dir(dir: &Path) -> Result<PathBuf, PathError> {
    fs::canonicalize(dir).map_err(|e| PathError::NoFolder(e.to_string()))
}

/// The real location of an existing file or folder `path` inside `dir`, or `Ok(None)` if nothing is
/// there. A link that leads outside `dir` is [`PathError::Escapes`].
pub fn resolve_existing(dir: &Path, path: &str) -> Result<Option<PathBuf>, PathError> {
    let rel = clean_path(path)?;
    let root = real_dir(dir)?;
    match fs::canonicalize(root.join(&rel)) {
        Ok(real) if real.starts_with(&root) => Ok(Some(real)),
        Ok(_) => Err(PathError::Escapes),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // A dangling link inside the folder still must not point out of it; nothing to read anyway.
            Ok(None)
        }
        Err(_) => Ok(None),
    }
}

/// Where `path` inside `dir` may be written: its parent folders exist (they are made) and are inside
/// `dir` after links, and the file itself, if present, is a regular file (not a link). Parent folders
/// are created one by one so a link planted in the middle can't redirect the rest.
pub fn resolve_for_write(dir: &Path, path: &str) -> Result<PathBuf, PathError> {
    let rel = clean_path(path)?;
    let root = real_dir(dir)?;
    let parts: Vec<&str> = rel.split('/').collect();
    let (file, folders) = parts.split_last().expect("clean_path returns at least one part");
    let mut at = root.clone();
    for f in folders {
        let next = at.join(f);
        match fs::symlink_metadata(&next) {
            Ok(m) if m.file_type().is_symlink() => {
                let real = fs::canonicalize(&next).map_err(|_| PathError::Escapes)?;
                if !real.starts_with(&root) || !real.is_dir() {
                    return Err(PathError::Escapes);
                }
                at = real;
            }
            Ok(m) if m.is_dir() => at = next,
            Ok(_) => return Err(PathError::BadPart),
            Err(_) => {
                fs::create_dir(&next).map_err(|e| PathError::NoFolder(e.to_string()))?;
                at = next;
            }
        }
    }
    let target = at.join(file);
    if let Ok(m) = fs::symlink_metadata(&target) {
        if m.file_type().is_symlink() || !m.is_file() {
            return Err(PathError::Escapes);
        }
    }
    Ok(target)
}

/// Why a read or write failed.
#[derive(Debug)]
pub enum FileError {
    Path(PathError),
    TooLarge { size: u64, limit: u64 },
    Io(io::Error),
}

impl std::fmt::Display for FileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FileError::Path(e) => e.fmt(f),
            FileError::TooLarge { size, limit } => write!(f, "the file takes {size} bytes; at most {limit} are allowed"),
            FileError::Io(e) => e.fmt(f),
        }
    }
}

impl From<PathError> for FileError {
    fn from(e: PathError) -> Self {
        FileError::Path(e)
    }
}

/// Reads `path` from the resource folder `dir`: `Ok(None)` if there is no such file (FiveM's
/// `LoadResourceFile` returns `nil` then). Files over `limit` bytes are refused before reading.
pub fn read_file(dir: &Path, path: &str, limit: u64) -> Result<Option<Vec<u8>>, FileError> {
    let Some(real) = resolve_existing(dir, path)? else { return Ok(None) };
    let meta = fs::metadata(&real).map_err(FileError::Io)?;
    if !meta.is_file() {
        return Ok(None);
    }
    if meta.len() > limit {
        return Err(FileError::TooLarge { size: meta.len(), limit });
    }
    let mut out = Vec::with_capacity(meta.len() as usize);
    use std::io::Read;
    // Read at most limit + 1 bytes in case the file grew since the size check.
    fs::File::open(&real).map_err(FileError::Io)?.take(limit + 1).read_to_end(&mut out).map_err(FileError::Io)?;
    if out.len() as u64 > limit {
        return Err(FileError::TooLarge { size: out.len() as u64, limit });
    }
    Ok(Some(out))
}

/// Writes `data` to `path` in the resource folder `dir`, replacing it atomically (a temporary file in
/// the same folder, then a rename), so a crash never leaves half a file. Data over `limit` is refused.
pub fn write_file(dir: &Path, path: &str, data: &[u8], limit: u64) -> Result<(), FileError> {
    if data.len() as u64 > limit {
        return Err(FileError::TooLarge { size: data.len() as u64, limit });
    }
    let target = resolve_for_write(dir, path)?;
    let parent = target.parent().expect("a file inside the resource folder has a parent");
    let name = target.file_name().expect("resolved paths end in a file name").to_string_lossy().into_owned();
    let tmp = parent.join(format!(".{name}.sixm-{}.tmp", std::process::id()));
    let result = (|| {
        let mut f = fs::OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, &target)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(FileError::Io)
}

/// Every regular file under `sub` inside the resource folder `dir` (for `stream/`), as `/`-separated
/// paths relative to `dir`, sorted. Links leading out of `dir` are skipped and reported in the second
/// list; folders deeper than `max_depth` are reported too.
pub fn list_tree(dir: &Path, sub: &str, max_depth: usize) -> (Vec<String>, Vec<(String, PathError)>) {
    let mut found = Vec::new();
    let mut refused = Vec::new();
    let Ok(root) = real_dir(dir) else { return (found, refused) };
    let Ok(Some(start)) = resolve_existing(dir, sub) else { return (found, refused) };
    if !start.is_dir() {
        return (found, refused);
    }
    let mut stack = vec![(start, sub.to_string(), 0usize)];
    while let Some((at, rel, depth)) = stack.pop() {
        let Ok(rd) = fs::read_dir(&at) else { continue };
        let mut entries: Vec<_> = rd.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let child_rel = format!("{rel}/{name}");
            if clean_path(&child_rel).is_err() {
                refused.push((child_rel, PathError::BadChar));
                continue;
            }
            let real = match fs::canonicalize(e.path()) {
                Ok(r) if r.starts_with(&root) => r,
                _ => {
                    refused.push((child_rel, PathError::Escapes));
                    continue;
                }
            };
            if real.is_dir() {
                if depth + 1 > max_depth {
                    refused.push((child_rel, PathError::TooLong));
                } else {
                    stack.push((real, child_rel, depth + 1));
                }
            } else if real.is_file() {
                found.push(child_rel);
            }
        }
    }
    found.sort();
    (found, refused)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sixm-files-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn clean_path_refuses_every_way_out() {
        assert_eq!(clean_path("data/a.json").unwrap(), "data/a.json");
        assert_eq!(clean_path("data\\a.json").unwrap(), "data/a.json");
        for (p, e) in [
            ("", PathError::Empty),
            ("/etc/passwd", PathError::Absolute),
            ("\\\\server\\share", PathError::Absolute),
            ("C:\\Windows\\win.ini", PathError::Absolute),
            ("c:x", PathError::Absolute),
            ("../x", PathError::BadPart),
            ("a/../../x", PathError::BadPart),
            ("a/./b", PathError::BadPart),
            ("a//b", PathError::BadPart),
            ("a/", PathError::BadPart),
            (".. /x", PathError::BadPart),
            ("... /x", PathError::BadPart),
            ("a\u{0}b", PathError::BadChar),
            ("file.txt:secret", PathError::BadChar),
            ("a*b", PathError::BadChar),
        ] {
            assert_eq!(clean_path(p), Err(e), "{p:?}");
        }
        assert_eq!(clean_path(&"a".repeat(MAX_PATH_BYTES + 1)), Err(PathError::TooLong));
    }

    #[test]
    fn reads_and_writes_stay_in_the_folder() {
        let base = tmp("rw");
        let res = base.join("res");
        fs::create_dir(&res).unwrap();
        fs::write(base.join("secret.txt"), "outside").unwrap();
        write_file(&res, "data/deep/x.json", b"{}", 100).unwrap();
        assert_eq!(read_file(&res, "data/deep/x.json", 100).unwrap().unwrap(), b"{}");
        assert_eq!(read_file(&res, "data\\deep\\x.json", 100).unwrap().unwrap(), b"{}");
        assert!(read_file(&res, "missing.txt", 100).unwrap().is_none());
        assert!(read_file(&res, "data", 100).unwrap().is_none(), "a folder reads as missing");
        assert!(matches!(read_file(&res, "../secret.txt", 100), Err(FileError::Path(PathError::BadPart))));
        assert!(matches!(write_file(&res, "../secret.txt", b"x", 100), Err(FileError::Path(PathError::BadPart))));
        assert!(matches!(write_file(&res, "big", &[0; 101], 100), Err(FileError::TooLarge { .. })));
        assert!(matches!(read_file(&res, "data/deep/x.json", 1), Err(FileError::TooLarge { .. })));
        // Rewrites replace the whole file and leave no temporary file behind.
        write_file(&res, "data/deep/x.json", b"[1]", 100).unwrap();
        assert_eq!(fs::read(res.join("data/deep/x.json")).unwrap(), b"[1]");
        assert_eq!(fs::read_dir(res.join("data/deep")).unwrap().count(), 1);
        assert_eq!(fs::read_to_string(base.join("secret.txt")).unwrap(), "outside");
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(unix)]
    #[test]
    fn links_out_of_the_folder_are_refused() {
        use std::os::unix::fs::symlink;
        let base = tmp("links");
        let res = base.join("res");
        let out = base.join("out");
        fs::create_dir_all(&res).unwrap();
        fs::create_dir_all(&out).unwrap();
        fs::write(out.join("secret.txt"), "outside").unwrap();
        symlink(&out, res.join("dirlink")).unwrap();
        symlink(out.join("secret.txt"), res.join("filelink")).unwrap();
        fs::create_dir(res.join("inner")).unwrap();
        fs::write(res.join("inner/ok.txt"), "in").unwrap();
        symlink(res.join("inner"), res.join("goodlink")).unwrap();

        assert!(matches!(read_file(&res, "dirlink/secret.txt", 100), Err(FileError::Path(PathError::Escapes))));
        assert!(matches!(read_file(&res, "filelink", 100), Err(FileError::Path(PathError::Escapes))));
        assert!(matches!(write_file(&res, "dirlink/new.txt", b"x", 100), Err(FileError::Path(PathError::Escapes))));
        assert!(matches!(write_file(&res, "filelink", b"x", 100), Err(FileError::Path(PathError::Escapes))));
        assert!(!out.join("new.txt").exists());
        assert_eq!(fs::read_to_string(out.join("secret.txt")).unwrap(), "outside");
        // A link that stays inside works.
        assert_eq!(read_file(&res, "goodlink/ok.txt", 100).unwrap().unwrap(), b"in");
        write_file(&res, "goodlink/w.txt", b"w", 100).unwrap();
        assert_eq!(fs::read(res.join("inner/w.txt")).unwrap(), b"w");

        fs::create_dir_all(res.join("stream/cars")).unwrap();
        fs::write(res.join("stream/cars/a.bin"), "a").unwrap();
        fs::write(res.join("stream/b.bin"), "b").unwrap();
        fs::write(res.join("stream/.hidden"), "h").unwrap();
        symlink(&out, res.join("stream/escape")).unwrap();
        let (found, refused) = list_tree(&res, "stream", 8);
        assert_eq!(found, vec!["stream/b.bin", "stream/cars/a.bin"]);
        assert_eq!(refused, vec![("stream/escape".to_string(), PathError::Escapes)]);
        let _ = fs::remove_dir_all(&base);
    }
}
