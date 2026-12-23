//! SixM launcher branding, project links and legacy filename fallbacks.
//!
//! The split six and white lettering are original
//! artwork (docs/sixm/branding/, GPL-3.0-or-later), not Rockstar's logo, font or art.

use crate::theme::Palette;

/// The project's name, as players see it.
pub const NAME: &str = "SixM";
/// The launcher's window title and the exe's product name.
pub const LAUNCHER: &str = "SixM Launcher";
/// Where releases and the source live (the launcher's updater reads this repository's releases).
pub const REPO: &str = "smacket-dev/SixM";
pub const GITHUB_URL: &str = "https://github.com/smacket-dev/SixM";
pub const GITHUB_SHORT: &str = "github.com/smacket-dev/SixM";
pub const RELEASES_PAGE: &str = "https://github.com/smacket-dev/SixM/releases";
pub const USER_AGENT: &str = "SixM-Launcher";
/// None hides the Discord buttons until SixM has a server of its own.
pub const DISCORD_URL: Option<&str> = None;

// Legacy file names remain readable for existing installations.

/// The server in a release (`server\sixm-server.exe`) and the config the launcher writes beside it.
pub const SERVER_EXE: &str = "sixm-server.exe";
pub const OLD_SERVER_EXE: &str = "revived-server.exe";
pub const SERVER_CONFIG: &str = "sixm-server.toml";
/// The config of the server a split screen game starts for itself.
pub const SPLIT_CONFIG: &str = "sixm-server-split.toml";
/// The launcher's exe, also its name in `%APPDATA%\SixM\versions\launcher-*` backups.
pub const LAUNCHER_EXE: &str = "SixM-Launcher.exe";
pub const OLD_LAUNCHER_EXE: &str = "ReVIved-Launcher.exe";
/// The client's log and status file in `mods\` when joining from the launcher.
pub const CLIENT_LOG: &str = "sixm-lan-client.log";
pub const OLD_CLIENT_LOG: &str = "revived-lan-client.log";
pub const CLIENT_STATUS: &str = "sixm-lan-status.json";

/// `server\sixm-server.exe` in `release`, or upstream's `revived-server.exe`.
pub fn server_exe(release: &std::path::Path) -> Option<std::path::PathBuf> {
    [SERVER_EXE, OLD_SERVER_EXE].iter().map(|n| release.join("server").join(n)).find(|p| p.is_file())
}

/// A client DLL's name without its prefix (`sixm-0.0.91-lan.dll` or `revived-0.0.91-lan.dll` -> `0.0.91-lan.dll`).
pub fn dll_rest(name: &str) -> Option<&str> {
    let lower = name.to_ascii_lowercase();
    ["sixm-", "sixm.", "revived-", "revived."].iter().find(|p| lower.starts_with(*p)).map(|p| &name[p.len()..])
}

/// Settings typed as `SIXM_X` are passed on as `REVIVED_X`, the name the client reads (it copies `SIXM_*` itself
/// too), so one typed by hand still overrides the launcher's own.
pub fn setting_key(k: &str) -> String {
    match k.strip_prefix("SIXM_") {
        Some(rest) => format!("REVIVED_{rest}"),
        None => k.to_string(),
    }
}

/// `%APPDATA%\SixM`. Moves `%APPDATA%\ReVIved` there the first time; while that can't be done (a file in it open),
/// keeps using the old folder.
pub fn appdata(base: &std::path::Path) -> std::path::PathBuf {
    let new = base.join("SixM");
    let old = base.join("ReVIved");
    if !new.exists() && old.is_dir() && std::fs::rename(&old, &new).is_err() {
        return old;
    }
    new
}

const fn rgb(v: u32) -> [u8; 3] {
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

/// SixM's own theme (the default): slate, burnt-orange buttons, gold warnings, sea-green "good".
pub const SIXM: Palette = Palette {
    page: rgb(0x151927),
    card: rgb(0x202537),
    field: rgb(0x151927),
    menu: rgb(0x23262F),
    raised: rgb(0x282C34),
    line: rgb(0x323640),
    edge: rgb(0x484E59),
    ink: rgb(0xFFFFFF),
    silver: rgb(0xE2E4EA),
    muted: rgb(0xB4BAC6),
    faint: rgb(0x9199A9),
    accent: rgb(0xDB5527),
    accent_text: rgb(0xFFAD84),
    fill: rgb(0xBC401A),
    fill_hover: rgb(0xCA481C),
    selection: rgb(0x482A23),
    hover: rgb(0x282A32),
    neon: rgb(0xFF763F),
    warn: rgb(0xFFC46B),
    bad: rgb(0xFF5C6C),
    good: rgb(0x6FE3C1),
    light: false,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_old_and_new() {
        assert_eq!(dll_rest("sixm-0.0.91-sixm.2-lan.dll"), Some("0.0.91-sixm.2-lan.dll"));
        assert_eq!(dll_rest("revived-0.0.91-lan.dll"), Some("0.0.91-lan.dll"));
        assert_eq!(dll_rest("ViceHook.dll"), None);
        assert_eq!(setting_key("SIXM_OVERLAY"), "REVIVED_OVERLAY");
        assert_eq!(setting_key("REVIVED_OVERLAY"), "REVIVED_OVERLAY");
    }

    #[test]
    fn appdata_moves_the_old_folder_once() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("ReVIved").join("slots")).unwrap();
        assert_eq!(appdata(t.path()), t.path().join("SixM"));
        assert!(t.path().join("SixM").join("slots").is_dir() && !t.path().join("ReVIved").exists());
        assert_eq!(appdata(t.path()), t.path().join("SixM"));
    }

    #[test]
    fn server_exe_new_then_old() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("server")).unwrap();
        assert_eq!(server_exe(t.path()), None);
        std::fs::write(t.path().join("server").join(OLD_SERVER_EXE), b"").unwrap();
        assert_eq!(server_exe(t.path()), Some(t.path().join("server").join(OLD_SERVER_EXE)));
        std::fs::write(t.path().join("server").join(SERVER_EXE), b"").unwrap();
        assert_eq!(server_exe(t.path()), Some(t.path().join("server").join(SERVER_EXE)));
    }
}
