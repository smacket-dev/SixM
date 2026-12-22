//! Internal Unix single-file publication for the explicit offline server commands.
//! All parent directories must be operator-controlled and quiescent.

use std::fs::{self, DirBuilder, Metadata, OpenOptions};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

pub struct Policy {
    pub limit: u64,
    pub strict_source: bool,
    pub stage_name: &'static str,
    pub input: &'static str,
    pub parent: &'static str,
    pub output: &'static str,
    pub private: &'static str,
    pub stage: &'static str,
    pub commit: &'static str,
    pub large: &'static str,
}

/// Read once, validate the same bytes, then publish into a newly created private directory.
/// The filename is a caller-owned fixed name or the result of the KVP filename encoder.
pub fn transfer(
    input: &Path, output: &Path, filename: &str, policy: Policy,
    validate: impl FnOnce(&[u8]) -> Result<(), &'static str>,
) -> Result<bool, &'static str> {
    fn within_existing_parent(path: &Path, message: &'static str) -> Result<PathBuf, &'static str> {
        let full = if path.is_absolute() { path.to_path_buf() } else {
            std::env::current_dir().map_err(|_| message)?.join(path)
        };
        if full.file_name().is_none() || full.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(message);
        }
        let parent = full.parent().ok_or(message)?;
        let mut prefix = PathBuf::new();
        for part in parent.components() {
            prefix.push(part);
            if !fs::symlink_metadata(&prefix).is_ok_and(|m| m.file_type().is_dir()) {
                return Err(message);
            }
        }
        Ok(full)
    }

    fn same(a: &Metadata, b: &Metadata) -> bool {
        (a.dev(), a.ino(), a.uid()) == (b.dev(), b.ino(), b.uid())
    }

    fn private_dir(m: &Metadata) -> bool {
        m.file_type().is_dir() && m.mode() & 0o7777 == 0o700
    }

    fn private_file(m: &Metadata) -> bool {
        m.file_type().is_file() && m.mode() & 0o7777 == 0o600
    }

    struct Fresh {
        path: PathBuf,
        id: Metadata,
        stage: Option<Metadata>,
        committed: bool,
        stage_name: &'static str,
    }

    impl Fresh {
        fn owns_root(&self) -> bool {
            fs::symlink_metadata(&self.path).is_ok_and(|m| m.file_type().is_dir() && same(&m, &self.id))
        }

        fn remove_stage(&mut self) -> bool {
            let Some(stage) = self.stage.as_ref() else { return true };
            if !self.owns_root() {
                return false;
            }
            let path = self.path.join(self.stage_name);
            if !fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_file() && same(&m, stage)) {
                return false;
            }
            if fs::remove_file(path).is_err() {
                return false;
            }
            self.stage = None;
            true
        }
    }

    impl Drop for Fresh {
        fn drop(&mut self) {
            if !self.committed {
                self.remove_stage();
                if self.owns_root() {
                    // No recursive cleanup: never erase unexpected or pre-existing objects.
                    let _ = fs::remove_dir(&self.path);
                }
            }
        }
    }

    let input = within_existing_parent(input, policy.parent)?;
    let output = within_existing_parent(output, policy.parent)?;
    if !fs::symlink_metadata(&output).is_err_and(|e| e.kind() == ErrorKind::NotFound) {
        return Err(policy.output);
    }
    let before = fs::symlink_metadata(&input).map_err(|_| policy.input)?;
    if !before.file_type().is_file() || before.nlink() != 1 {
        return Err(policy.input);
    }
    if before.len() > policy.limit {
        return Err(policy.large);
    }
    let mut options = OpenOptions::new();
    options.read(true);
    if policy.strict_source {
        // A changing path is outside this offline command's contract. Also avoid following a
        // replacement leaf link or blocking on a replacement special file before the fstat check.
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(&input).map_err(|_| policy.input)?;
    let current = file.metadata().map_err(|_| policy.input)?;
    if !current.file_type().is_file() || current.nlink() != 1 || !same(&before, &current) {
        return Err(policy.input);
    }
    let mut bytes = Vec::new();
    (&file).take(policy.limit + 1).read_to_end(&mut bytes).map_err(|_| policy.input)?;
    if bytes.len() as u64 > policy.limit {
        return Err(policy.large);
    }
    if policy.strict_source {
        let stamp = |m: &Metadata| (m.len(), m.mtime(), m.mtime_nsec(), m.ctime(), m.ctime_nsec());
        let after = file.metadata().map_err(|_| policy.input)?;
        if stamp(&before) != stamp(&current) || stamp(&current) != stamp(&after)
            || after.len() != bytes.len() as u64 || after.nlink() != 1
        {
            return Err(policy.input);
        }
    }
    validate(&bytes)?;

    DirBuilder::new().mode(0o700).create(&output).map_err(|_| policy.output)?;
    let id = fs::symlink_metadata(&output).map_err(|_| policy.private)?;
    let mut fresh = Fresh { path: output, id, stage: None, committed: false, stage_name: policy.stage_name };
    if !private_dir(&fresh.id) {
        return Err(policy.private);
    }

    let stage_path = fresh.path.join(policy.stage_name);
    let mut staged = OpenOptions::new().write(true).create_new(true).mode(0o600)
        .open(&stage_path).map_err(|_| policy.stage)?;
    let stage_id = staged.metadata().map_err(|_| policy.stage)?;
    let is_private = private_file(&stage_id) && stage_id.nlink() == 1 && stage_id.uid() == fresh.id.uid();
    fresh.stage = Some(stage_id);
    if !is_private {
        return Err(policy.private);
    }
    staged.write_all(&bytes).and_then(|()| staged.sync_all()).map_err(|_| policy.stage)?;

    let stage_id = fresh.stage.as_ref().expect("owned stage");
    if !fs::symlink_metadata(&fresh.path).is_ok_and(|m| private_dir(&m) && same(&m, &fresh.id))
        || !fs::symlink_metadata(&stage_path).is_ok_and(|m| private_file(&m) && m.nlink() == 1 && same(&m, stage_id))
    {
        return Err(policy.private);
    }
    // Atomic same-directory publication without any destination replacement. This is the
    // commit point; never claim failure or remove the published artifact after this.
    fs::hard_link(&stage_path, fresh.path.join(filename)).map_err(|_| policy.commit)?;
    fresh.committed = true;
    Ok(fresh.remove_stage())
}
