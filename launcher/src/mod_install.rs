//! Stage on the install volume, then replace files by rename. Keep the previous
//! copies until every rename succeeds, including removal of obsolete clients.
use std::collections::HashSet;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

const MANIFEST: &str = "SHA256SUMS.txt";

pub(crate) fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0 // includes directory junctions
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

fn check_dir(dir: &Path) -> io::Result<()> {
    match fs::symlink_metadata(dir) {
        Ok(m) if m.is_dir() && !is_link(&m) => Ok(()),
        Ok(_) => Err(io::Error::other(
            "Expected a regular installation directory",
        )),
        Err(e) if e.kind() == ErrorKind::NotFound => fs::create_dir(dir),
        Err(e) => Err(e),
    }
}

struct Change {
    relative: PathBuf,
    dest: PathBuf,
    staged: Option<PathBuf>,
    saved: Option<PathBuf>,
    installed: bool,
}

impl Change {
    fn prepare(home: &Path, name: &str, staged: Option<PathBuf>) -> io::Result<Self> {
        let mut dest = home.to_owned();
        let mut elements = name.split('/').peekable();
        while let Some(part) = elements.next() {
            if matches!(part, "" | "." | "..")
                || part.contains([':', '\\'])
                || part.ends_with(['.', ' '])
            {
                return Err(io::Error::other("Invalid installation path"));
            }
            dest.push(part);
            if elements.peek().is_some() {
                check_dir(&dest)?;
            }
        }
        match fs::symlink_metadata(&dest) {
            Ok(m) if m.is_file() && !is_link(&m) => {}
            Ok(_) => return Err(io::Error::other("Cannot replace a directory or link")),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        Ok(Self {
            relative: name.into(),
            dest,
            staged,
            saved: None,
            installed: false,
        })
    }

    fn apply(&mut self, old: PathBuf) -> io::Result<()> {
        match fs::rename(&self.dest, &old) {
            Ok(()) => self.saved = Some(old),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        if let Some(source) = &self.staged {
            fs::rename(source, &self.dest)?;
            self.installed = true;
        }
        Ok(())
    }

    fn undo(&self) -> io::Result<()> {
        if self.installed {
            fs::remove_file(&self.dest)?;
        }
        if let Some(old) = &self.saved {
            fs::rename(old, &self.dest)?;
        }
        Ok(())
    }
}

fn commit(stage: tempfile::TempDir, changes: &mut [Change]) -> io::Result<()> {
    for i in 0..changes.len() {
        // Mirror the original path for manual recovery if Windows locks a file
        // during rollback. All backups stay on the same filesystem.
        let old = stage.path().join("previous").join(&changes[i].relative);
        let result = fs::create_dir_all(old.parent().unwrap()).and_then(|_| changes[i].apply(old));
        if let Err(error) = result {
            let mut failed = false;
            for change in changes[..=i].iter().rev() {
                failed |= change.undo().is_err();
            }
            if failed {
                return Err(io::Error::other(format!(
                    "{error}. Recovery incomplete. Previous files retained at {}",
                    stage.keep().display()
                )));
            }
            return Err(error);
        }
    }
    Ok(())
}

/// Install verified mod files. A write or rename failure restores replaced files.
/// Power loss during commit still requires recovery from a retained version.
pub fn install_mod(home: &Path, files: &[(&str, &[u8])]) -> io::Result<usize> {
    fs::create_dir_all(home)?;
    check_dir(home)?;
    let stage = tempfile::Builder::new()
        .prefix(".sixm-update-")
        .tempdir_in(home)?;
    let mut changes = Vec::new();
    let mut names = HashSet::new();
    let mut client = false;
    for &(name, bytes) in files {
        if !crate::update::is_mod_file(name) || !names.insert(name.to_ascii_lowercase()) {
            return Err(io::Error::other("Unexpected or duplicate mod file"));
        }
        if name
            .strip_prefix("mods/")
            .is_some_and(|n| !n.contains('/') && crate::join::is_client_dll(n))
        {
            if bytes.is_empty() {
                return Err(io::Error::other("Empty client DLL"));
            }
            client = true;
        }
        let path = stage.path().join(changes.len().to_string());
        fs::write(&path, bytes)?;
        changes.push(Change::prepare(home, name, Some(path))?);
    }
    if !client {
        return Err(io::Error::other("Missing client DLL"));
    }
    for entry in fs::read_dir(home.join("mods"))? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = format!("mods/{name}");
        if crate::join::is_client_dll(&name) && !names.contains(&rel.to_ascii_lowercase()) {
            changes.push(Change::prepare(home, &rel, None)?);
        }
    }
    // A version kept before checksums were part of the mod has none. Drop the newer
    // list instead of leaving it to describe files that are no longer installed.
    if !names.contains(&MANIFEST.to_ascii_lowercase()) && home.join(MANIFEST).is_file() {
        changes.push(Change::prepare(home, MANIFEST, None)?);
    }
    commit(stage, &mut changes)?;
    Ok(files.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_rename_restores_previous_files_and_removes_new_files() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        let stage = tempfile::tempdir_in(root).unwrap();
        fs::write(root.join("existing"), b"original").unwrap();
        fs::write(root.join("locked"), b"keep").unwrap();
        let mut changes = Vec::new();
        for name in ["existing", "new", "locked"] {
            let path = stage.path().join(name);
            if name != "locked" {
                fs::write(&path, b"replacement").unwrap();
            }
            changes.push(Change::prepare(root, name, Some(path)).unwrap());
        }
        assert!(commit(stage, &mut changes).is_err());
        assert_eq!(fs::read(root.join("existing")).unwrap(), b"original");
        assert_eq!(fs::read(root.join("locked")).unwrap(), b"keep");
        assert!(!root.join("new").exists());
    }

    #[test]
    fn incomplete_or_conflicting_package_preserves_working_client() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path();
        let old = root.join("mods/sixm-1.dll");
        install_mod(root, &[("mods/sixm-1.dll", b"good")]).unwrap();
        fs::write(root.join("server"), b"conflict").unwrap();
        assert!(install_mod(root, &[("README.md", b"text")]).is_err());
        assert!(install_mod(
            root,
            &[
                ("mods/sixm-2.dll", b"new"),
                ("server/server.exe", b"blocked")
            ]
        )
        .is_err());
        assert_eq!(fs::read(old).unwrap(), b"good");
        assert!(!root.join("mods/sixm-2.dll").exists());
    }
}
