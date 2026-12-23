//! SixM: VODKA (github.com/skuza-oss/vodka, a GPL fork of the CNF larp build): finding its folder and its data
//! folder, and starting its launcher.
//!
//! The launcher keeps one "game folder" setting (`Settings::larp_root`, upstream's name). A VODKA folder works there
//! too: `larp::check`, `larp::find`, `larp::root_of`, `larp::is_running`, `saves::larp_saves`
//! and `join` ask this module for host-specific paths and behavior.
//!
//! A VODKA folder holds `vodka.exe` (the game host) and `vodka-launcher.exe` (its own launcher, with the Play
//! button). VODKA loads every `.dll` in `mods\` beside `vodka.exe`, like larp. Its settings are in
//! `%APPDATA%\app.skuza.vodka\launcher-config.json`: `paths.dataDir` (saves, default `...\app.skuza.vodka\data`)
//! and `paths.modsDir` (empty: `mods\` beside `vodka.exe`). SixM starts VODKA's launcher with the `SIXM_*`
//! settings; VODKA passes its environment on to the game.

use crate::larp::LarpCheck;
use std::io;
use std::path::{Path, PathBuf};

pub const EXE: &str = "vodka.exe";
pub const LAUNCHER_EXE: &str = "vodka-launcher.exe";
/// VODKA's settings folder under `%APPDATA%`.
pub const APP_DIR: &str = "app.skuza.vodka";

/// Whether a folder is a VODKA folder: both executables are there.
pub fn is_vodka(root: &Path) -> bool {
    root.join(EXE).is_file() && root.join(LAUNCHER_EXE).is_file()
}

/// A VODKA folder as `larp::check` reports a folder: ready to start (VODKA keeps the game folder itself, in its own
/// settings). None when the folder isn't VODKA's.
pub fn larp_check(root: &Path) -> Option<LarpCheck> {
    if !is_vodka(root) {
        return None;
    }
    let meta = std::fs::metadata(root.join(EXE)).ok();
    Some(LarpCheck {
        root: root.to_path_buf(),
        has_exe: true,
        has_series_s: true,
        has_series_x: true,
        game_dir: settings().and_then(|s| s.game_dir),
        game_ok: true,
        exe_size: meta.as_ref().map_or(0, |m| m.len()),
        exe_modified: meta
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs()),
    })
}

/// Where VODKA usually is, most likely first: beside the game on any drive, then the usual unzip places.
pub fn candidates() -> Vec<PathBuf> {
    let mut v = Vec::new();
    // Beside the game folder VODKA's settings name (VODKA is often unzipped next to it).
    if let Some(game) = settings().and_then(|s| s.game_dir) {
        if let Some(parent) = game.parent() {
            v.push(parent.join("vodka"));
            v.push(parent.join("VODKA"));
        }
        v.push(game.join("vodka"));
    }
    for drive in ['C', 'D', 'E', 'F', 'G'] {
        v.push(PathBuf::from(format!(
            r"{drive}:\Games\Grand Theft Auto VI\vodka"
        )));
        v.push(PathBuf::from(format!(r"{drive}:\Games\vodka")));
        v.push(PathBuf::from(format!(r"{drive}:\vodka")));
    }
    if let Some(home) = crate::home_dir() {
        v.push(home.join("Downloads").join("vodka"));
        v.push(home.join("Desktop").join("vodka"));
    }
    v
}

/// The first candidate that is a VODKA folder.
pub fn find() -> Option<PathBuf> {
    candidates().into_iter().find(|p| is_vodka(p))
}

/// A picked `vodka.exe` or `vodka-launcher.exe` as its folder; None for anything else.
pub fn root_of(picked: &Path) -> Option<PathBuf> {
    let name = picked.file_name()?.to_string_lossy().to_ascii_lowercase();
    (name == EXE || name == LAUNCHER_EXE)
        .then(|| picked.parent().map(Path::to_path_buf).unwrap_or_default())
}

/// What SixM reads from VODKA's `launcher-config.json`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub game_dir: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub mods_dir: Option<PathBuf>,
}

/// `%APPDATA%\app.skuza.vodka`.
pub fn app_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join(APP_DIR))
}

/// VODKA's settings, when its `launcher-config.json` reads.
pub fn settings() -> Option<Settings> {
    parse_settings(&std::fs::read_to_string(app_dir()?.join("launcher-config.json")).ok()?)
}

pub fn parse_settings(text: &str) -> Option<Settings> {
    let v: serde_json::Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).ok()?;
    let path = |k: &str| {
        v["paths"][k]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    };
    Some(Settings {
        game_dir: path("gameDir"),
        data_dir: path("dataDir"),
        mods_dir: path("modsDir"),
    })
}

/// VODKA's data folder: its setting, else its default.
pub fn data_dir() -> Option<PathBuf> {
    settings()
        .and_then(|s| s.data_dir)
        .or_else(|| app_dir().map(|a| a.join("data")))
}

/// The saves folder (holding `0009000000000001`) when `root` is a VODKA folder.
pub fn saves_dir(root: &Path) -> Option<PathBuf> {
    is_vodka(root)
        .then(data_dir)
        .flatten()
        .map(|d| d.join(crate::saves::TITLE_ID).join("saves"))
}

/// Other multiplayer mods that must not load beside SixM (they hook the same code): larp_online.
pub fn is_other_mod(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n == "larp_online.dll" || n == "larp_online.ini"
}

/// Moves the other multiplayer mods from the folder's mods folders to `mods-off\` (nothing is deleted). Returns their names.
pub fn park_other_mods(root: &Path) -> io::Result<Vec<String>> {
    let mut moved = park(root, &root.join("mods"), is_other_mod)?;
    // larp also loads `bin\mods`: an older SixM there would run beside the one in `mods`.
    moved.extend(park(root, &root.join("bin").join("mods"), |n| is_other_mod(n) || crate::join::is_client_dll(n))?);
    Ok(moved)
}

fn park(root: &Path, mods: &Path, wanted: impl Fn(&str) -> bool) -> io::Result<Vec<String>> {
    let off = root.join("mods-off");
    let mut moved = Vec::new();
    if !mods.try_exists()? {
        return Ok(moved);
    }
    for e in std::fs::read_dir(mods)? {
        let e = e?;
        let n = e.file_name().to_string_lossy().into_owned();
        if !wanted(&n) || !e.path().is_file() {
            continue;
        }
        std::fs::create_dir_all(&off)?;
        let mut target = off.join(&n);
        let mut index = 0;
        while target.try_exists()? {
            index += 1;
            target = off.join(format!("{}-{index}-{n}", crate::join::stamp()));
        }
        std::fs::rename(e.path(), &target)?;
        moved.push(n);
    }
    Ok(moved)
}

/// A `modsDir` set in VODKA's settings that isn't `root\mods`: SixM's DLL wouldn't be loaded from `root\mods`.
pub fn mods_elsewhere(root: &Path) -> Option<PathBuf> {
    let m = settings()?.mods_dir?;
    let same = |a: &Path, b: &Path| {
        a.to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .eq_ignore_ascii_case(b.to_string_lossy().trim_end_matches(['\\', '/']))
    };
    (!same(&m, &root.join("mods"))).then_some(m)
}

/// Whether VODKA (the game or its launcher) runs now.
pub fn is_running() -> bool {
    running(EXE) || running(LAUNCHER_EXE)
}

#[cfg(windows)]
fn running(image: &str) -> bool {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    std::process::Command::new("tasklist")
        .args(["/FI", &format!("IMAGENAME eq {image}"), "/NH", "/FO", "CSV"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .is_ok_and(|out| {
            String::from_utf8_lossy(&out.stdout)
                .to_ascii_lowercase()
                .contains(&format!("\"{image}\""))
        })
}

#[cfg(not(windows))]
fn running(_: &str) -> bool {
    false
}

/// Opens VODKA's launcher with these settings (the player presses Play there).
pub fn start(root: &Path, env: &[(String, String)]) -> io::Result<std::process::Child> {
    let root = root.canonicalize()?;
    std::process::Command::new(root.join(LAUNCHER_EXE))
        .current_dir(root)
        .envs(
            env.iter()
                .map(|(k, v)| (k.replacen("REVIVED_", "SIXM_", 1), v)),
        )
        .spawn()
}

/// Use the same local-only log collector as the kit. No upload.
pub fn export_logs(release: &Path, root: &Path, name: &str) -> io::Result<()> {
    let mut cmd = std::process::Command::new("powershell.exe");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let safe: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    let output = cmd
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ])
        .arg(release.join("Send-Logs-Vodka.ps1"))
        .arg("-VodkaRoot") // or larp's folder
        .arg(root)
        .arg("-PlayerName")
        .arg(if safe.is_empty() { "player" } else { &safe })
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(
            String::from_utf8_lossy(&output.stderr)
                .lines()
                .next()
                .unwrap_or("Check the release folder.")
                .to_owned(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_vodka() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        std::fs::write(t.path().join(EXE), b"x").unwrap();
        std::fs::write(t.path().join(LAUNCHER_EXE), b"x").unwrap();
        t
    }

    #[test]
    fn folder() {
        let t = fake_vodka();
        assert!(is_vodka(t.path()));
        let c = larp_check(t.path()).unwrap();
        assert!(c.is_larp() && c.game_ok);
        std::fs::remove_file(t.path().join(LAUNCHER_EXE)).unwrap();
        assert!(!is_vodka(t.path()));
        assert!(larp_check(t.path()).is_none());
    }

    #[test]
    fn join_without_legacy_scripts() {
        let t = fake_vodka();
        let dll = t.path().join("sixm-0.0.91-sixm.2-lan.dll");
        std::fs::write(&dll, b"client").unwrap();
        let req = crate::join::JoinRequest {
            larp_root: t.path().into(),
            name: "Tester".into(),
            host: "localhost".into(),
            dll: Some(dll),
            ..Default::default()
        };
        let (plan, _) = crate::join::plan(&req).unwrap();
        assert_eq!(plan.script, t.path().join(LAUNCHER_EXE));
        assert!(plan
            .env
            .iter()
            .any(|(k, v)| k == "REVIVED_GAME_THREAD" && v == "0"));
        assert_eq!(crate::larp::root_of(&plan.script), t.path());
    }

    #[test]
    fn picked() {
        let root = Path::new(r"C:\Games\vodka");
        assert_eq!(root_of(&root.join("vodka.exe")).as_deref(), Some(root));
        assert_eq!(
            root_of(&root.join("VODKA-Launcher.exe")).as_deref(),
            Some(root)
        );
        assert_eq!(root_of(root), None);
        assert_eq!(root_of(&root.join("larp.exe")), None);
    }

    #[test]
    fn config() {
        let s = parse_settings("\u{feff}{\"paths\":{\"gameDir\":\"C:\\\\Games\\\\GTA\",\"dataDir\":\"D:\\\\data\",\"modsDir\":\"\"}}").unwrap();
        assert_eq!(s.game_dir, Some(PathBuf::from(r"C:\Games\GTA")));
        assert_eq!(s.data_dir, Some(PathBuf::from(r"D:\data")));
        assert_eq!(s.mods_dir, None);
        assert_eq!(parse_settings("{}"), Some(Settings::default()));
        assert_eq!(parse_settings("not json"), None);
    }

    #[test]
    fn other_mods() {
        let t = fake_vodka();
        let mods = t.path().join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        for n in [
            "larp_online.dll",
            "LARP_ONLINE.ini",
            "sixm-0.0.91-sixm.1-lan.dll",
            "other.dll",
        ] {
            std::fs::write(mods.join(n), b"x").unwrap();
        }
        std::fs::create_dir(t.path().join("mods-off")).unwrap();
        std::fs::write(t.path().join("mods-off/larp_online.dll"), b"original").unwrap();
        let mut moved = park_other_mods(t.path()).unwrap();
        moved.sort();
        assert_eq!(moved, ["LARP_ONLINE.ini", "larp_online.dll"]);
        assert!(
            mods.join("other.dll").is_file() && mods.join("sixm-0.0.91-sixm.1-lan.dll").is_file()
        );
        assert_eq!(
            std::fs::read(t.path().join("mods-off/larp_online.dll")).unwrap(),
            b"original"
        );
    }
}
