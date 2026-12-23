//! SixM: SixM's names for what players and testers see and type, mapped onto upstream's internal ones so
//! upstream's code keeps working unchanged.
//!
//! - Settings: `SIXM_*` environment variables. At start, each is copied onto its `REVIVED_*` twin (which the
//!   code reads), so `SIXM_SERVER=...` works everywhere and wins over an old `REVIVED_SERVER`.
//! - Files: `sixm.toml` and `sixm.log` next to the DLL (`revived.toml` is still read when there's no
//!   `sixm.toml`); `%APPDATA%\SixM` for settings, moved once from `%APPDATA%\ReVIved`.

use std::path::{Path, PathBuf};

/// The name in logs, the HUD and the menu.
pub const NAME: &str = "SixM";
pub const CONFIG: &str = "sixm.toml";
pub const OLD_CONFIG: &str = "revived.toml";
pub const LOG: &str = "sixm.log";

/// Copies every `SIXM_X` environment variable onto `REVIVED_X`. Call once, before anything reads settings.
/// Returns how many were copied.
pub fn alias_env() -> usize {
    let pairs: Vec<(String, std::ffi::OsString)> = std::env::vars_os()
        .filter_map(|(k, v)| Some((k.to_str()?.strip_prefix("SIXM_")?.to_string(), v)))
        .filter(|(rest, _)| !rest.is_empty())
        .collect();
    for (rest, v) in &pairs {
        // Called from the DLL's own thread before it starts the threads that read settings.
        std::env::set_var(format!("REVIVED_{rest}"), v);
    }
    pairs.len()
}

/// `sixm.toml` next to the DLL, or the old `revived.toml` when only that one exists.
pub fn config_file(dir: &Path) -> PathBuf {
    let new = dir.join(CONFIG);
    let old = dir.join(OLD_CONFIG);
    if !new.exists() && old.exists() { old } else { new }
}

/// SixM v0.3: the player's identity file: `SIXM_IDENTITY` (a path, for a second game on the same PC), else
/// `%APPDATA%\SixM\sixm-identity.key`, else next to the DLL when there is no `%APPDATA%`.
pub fn identity_file(dll_dir: &Path) -> PathBuf {
    if let Some(p) = std::env::var_os("REVIVED_IDENTITY").filter(|p| !p.is_empty()) {
        return PathBuf::from(p);
    }
    appdata_dir().unwrap_or_else(|| dll_dir.to_path_buf()).join(revived_net::IDENTITY_FILE)
}

/// SixM (protocol 27): the servers this player joined and their keys, shared with the launcher. In the player's
/// folder also when `SIXM_IDENTITY` names an identity elsewhere.
pub fn known_servers_file(dll_dir: &Path) -> PathBuf {
    appdata_dir().unwrap_or_else(|| dll_dir.to_path_buf()).join(revived_net::known::KNOWN_FILE)
}

/// `%APPDATA%\SixM`, the folder the launcher and the menu share. Moves `%APPDATA%\ReVIved` there the first time.
pub fn appdata_dir() -> Option<PathBuf> {
    let base = PathBuf::from(std::env::var_os("APPDATA")?);
    Some(move_old_dir(&base))
}

fn move_old_dir(base: &Path) -> PathBuf {
    let new = base.join("SixM");
    let old = base.join("ReVIved");
    if !new.exists() && old.is_dir() && std::fs::rename(&old, &new).is_err() {
        return old; // in use (say, the launcher has a file open): keep using it until the next start
    }
    new
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_folder_moves_once() {
        let t = std::env::temp_dir().join(format!("sixm-names-{}", std::process::id()));
        std::fs::create_dir_all(t.join("ReVIved")).unwrap();
        std::fs::write(t.join("ReVIved").join("menu.txt"), "x").unwrap();
        assert_eq!(move_old_dir(&t), t.join("SixM"));
        assert!(t.join("SixM").join("menu.txt").is_file() && !t.join("ReVIved").exists());
        assert_eq!(move_old_dir(&t), t.join("SixM"));
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn config_falls_back_to_the_old_name() {
        let t = std::env::temp_dir().join(format!("sixm-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&t).unwrap();
        assert_eq!(config_file(&t), t.join(CONFIG));
        std::fs::write(t.join(OLD_CONFIG), "").unwrap();
        assert_eq!(config_file(&t), t.join(OLD_CONFIG));
        std::fs::write(t.join(CONFIG), "").unwrap();
        assert_eq!(config_file(&t), t.join(CONFIG));
        std::fs::remove_dir_all(&t).unwrap();
    }
}
