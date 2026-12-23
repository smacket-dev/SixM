//! ReVIved Launcher: the logic behind the window (no UI here, so it is tested on any OS).
//!
//! What the launcher does is what `Join-Larp.ps1` and `Host-Server.ps1` do, in a window:
//! find larp (the CNF build), put the ReVIved client DLL in its `mods\`, optionally start from a chosen save,
//! and start larp with the `REVIVED_*` settings (larp's `bin\launch.ps1` clears only `LARP_*` ones), or write the
//! server's config and run `revived-server.exe`.

pub mod addons; // SixM v0.5: servers' add-on vehicles, maps and clothing
pub mod brand; // SixM: the name, links and theme
pub mod config;
pub mod host;
pub mod join;
pub mod larp;
pub mod saves;
pub mod servers;
pub mod sessions;
pub mod sixm_version; // SixM: release versions with their -sixm.<n> suffix
pub mod split;
pub mod theme;
pub mod trust; // SixM: the key each server had (protocol 26)
pub mod update;
mod mod_install;
pub mod private_updates; // SixM: optional GitHub CLI access
pub mod vodka; // SixM: VODKA folders, its data folder, starting its launcher

/// The launcher's own version (separate from the mod's `0.<milestone>.<n>`).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The folder the launcher's exe is in: a release zip has `mods\`, `server\` and `presets\` beside it.
pub fn exe_dir() -> std::path::PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_path_buf())).unwrap_or_else(|| std::path::PathBuf::from("."))
}

/// `%USERPROFILE%` (Windows) or `$HOME`.
pub fn home_dir() -> Option<std::path::PathBuf> {
    std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(Into::into)
}
