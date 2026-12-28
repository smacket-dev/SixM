//! Joining a session: what LAUNCH does, step by step, as `Join-Larp.ps1` does it.
//!
//! 1. The ReVIved client DLL goes into `Larp\mods` (larp loads every DLL there itself). Other ReVIved client DLLs
//!    there are moved to `Larp\mods-off` (never deleted), so only this build loads.
//! 2. Optionally a chosen save replaces `Larp\data\7952987A\saves\0009000000000001`; the current one is moved to
//!    `Larp\save-backups\<time>\` first.
//! 3. larp starts through its own `series-s.cmd` / `series-x.cmd` with the `REVIVED_*` settings in the
//!    environment (larp's `bin\launch.ps1` clears inherited `LARP_*` settings only).

use crate::larp::{self, Console};
use crate::saves;
use std::io;
use std::path::{Path, PathBuf};

pub const DEFAULT_PORT: u16 = 7777;

/// Everything the Play page sets.
#[derive(Clone, Debug, Default)]
pub struct JoinRequest {
    pub larp_root: PathBuf,
    pub console: Console,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub password: String,
    /// None: keep the save larp has now.
    pub save: Option<PathBuf>,
    /// The client DLL to install (from the release's `mods\`).
    pub dll: Option<PathBuf>,
    /// `presets\locations.tsv` for the F8 menu's places, when the release has it.
    pub presets: Option<PathBuf>,
    /// Extra `REVIVED_*=value` lines (advanced).
    pub extra: String,
    /// SixM: a relay (`host:port`) the game tries when the server's own address stays silent (from a join code or
    /// a directory listing; empty: none). docs/sixm/hosting.md.
    pub relay: String,
    /// SixM v0.5: this server's add-ons were just put in place (`crate::addons`): leave them. Else any are taken out.
    pub addons_ready: bool,
}

/// The server's rule for names: 1 to 24 bytes of UTF-8, no control characters.
pub fn check_name(name: &str) -> Result<(), String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("Choose a player name.".into());
    }
    if n.len() > 24 {
        return Err(format!("Player names are at most 24 bytes; this one is {}.", n.len()));
    }
    if n.chars().any(char::is_control) {
        return Err("A player name can't contain control characters.".into());
    }
    Ok(())
}

/// The host as typed: an IPv4 address or a host name, maybe with `:port` (which then wins over the port field).
pub fn parse_host(text: &str, port: u16) -> Result<(String, u16), String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("Enter the host's address (their Radmin VPN 26.x.x.x or Hamachi 25.x.x.x address).".into());
    }
    let (h, p) = match t.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => {
            (h, p.parse::<u16>().map_err(|_| format!("\"{p}\" is not a port number."))?)
        }
        _ => (t, port),
    };
    if p == 0 {
        return Err("The port is 1 to 65535 (SixM's is 7777).".into()); // SixM: name
    }
    if h.chars().any(|c| c.is_whitespace() || c == '/' || c == '\\') {
        return Err(format!("\"{h}\" is not an address."));
    }
    if h.chars().all(|c| c.is_ascii_digit() || c == '.') && h.parse::<std::net::Ipv4Addr>().is_err() {
        return Err(format!("\"{h}\" is not an IPv4 address (four numbers 0-255, like 26.12.34.56)."));
    }
    Ok((h.to_string(), p))
}

/// Extra settings: `SIXM_NAME=value` lines (or upstream's `REVIVED_NAME`); blank lines and `#` comments are skipped. // SixM: name
pub fn parse_extra(text: &str) -> Result<Vec<(String, String)>, String> {
    let mut out = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let (k, v) = line.split_once('=').ok_or_else(|| format!("\"{line}\" is not NAME=value."))?;
        let k = crate::brand::setting_key(k.trim()); // SixM: name
        if !k.starts_with("REVIVED_") || !k[8..].chars().all(|c| c.is_ascii_alphanumeric() || c == '_') || k.len() == 8 {
            return Err(format!("\"{k}\": only SIXM_* settings go here.")); // SixM: name
        }
        out.push((k.to_string(), v.trim().to_string()));
    }
    Ok(out)
}

/// The settings larp starts with: the same set as `Join-Larp.ps1` (0.0.65), then the extra ones (which win).
pub fn environment(req: &JoinRequest, host: &str, port: u16) -> Result<Vec<(String, String)>, String> {
    let mods = req.larp_root.join("mods");
    let mut env: Vec<(String, String)> = vec![
        ("REVIVED_SERVER".into(), format!("{host}:{port}")),
        ("REVIVED_NAME".into(), req.name.trim().to_string()),
        ("REVIVED_PASSWORD".into(), req.password.clone()),
        ("REVIVED_ENABLED".into(), "1".into()),
        ("REVIVED_PUPPETS".into(), "1".into()),
        ("REVIVED_DEDICATED".into(), "1".into()),
        // LMB 0.8.1 can exchange states even when dedicated body validation fails.
        ("REVIVED_OVERLAY".into(), if larp::is_lmb(&req.larp_root) { "1" } else { "0" }.into()),
        ("REVIVED_GAME_THREAD".into(), "0".into()),
        // World sync: always on for a player; it only does anything when the host's server has it on.
        ("REVIVED_AMBIENT".into(), "1".into()),
        ("REVIVED_AMBIENT_PEDS".into(), "1".into()),
        ("REVIVED_LOG".into(), mods.join(crate::brand::CLIENT_LOG).to_string_lossy().into_owned()), // SixM: name
        ("REVIVED_CLIENT_STATUS".into(), mods.join(crate::brand::CLIENT_STATUS).to_string_lossy().into_owned()), // SixM: name
    ];
    if let Some(p) = req.presets.as_ref().filter(|p| p.is_file()) {
        env.push(("REVIVED_PRESETS".into(), p.to_string_lossy().into_owned()));
    }
    if !req.relay.trim().is_empty() {
        env.push(("REVIVED_RELAY".into(), req.relay.trim().to_string()));
    }
    for (k, v) in parse_extra(&req.extra)? {
        env.retain(|(e, _)| *e != k);
        env.push((k, v));
    }
    Ok(env)
}

/// A client DLL file name: `sixm-<version>[-lan].dll` or upstream's `revived-...` (not the probe). // SixM: name
pub fn is_client_dll(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    crate::brand::dll_rest(&n).is_some() && n.ends_with(".dll") && !n.starts_with("revived-probe-") // SixM: name
}

/// The version in a client DLL's name (`revived-0.0.65-lan.dll` -> [0, 0, 65]), for picking the newest.
pub fn dll_version(name: &str) -> Vec<u32> {
    crate::brand::dll_rest(name).unwrap_or(name) // SixM: name
        .split(['-', '.'])
        .map_while(|p| p.parse::<u32>().ok())
        .collect()
}

/// The newest client DLL in a folder (a release's `mods\`).
pub fn find_dll(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| is_client_dll(&e.file_name().to_string_lossy()))
        .max_by_key(|e| crate::sixm_version::SixmVersion::of_dll(Some(&e.path())))
        .map(|e| e.path())
}

/// Something that stops a launch, or is worth a look.
#[derive(Clone, Debug, PartialEq)]
pub struct Problem {
    pub text: String,
    /// False: a warning; LAUNCH still works.
    pub blocks: bool,
}

/// What LAUNCH will do, checked: one line per step, or the problems.
#[derive(Clone, Debug)]
pub struct Plan {
    pub host: String,
    pub port: u16,
    /// Where the server says its files are, once its key was checked. Empty: at its own address.
    pub files: String,
    pub dll: PathBuf,
    pub save: Option<PathBuf>,
    pub env: Vec<(String, String)>,
    pub script: PathBuf,
    pub steps: Vec<String>,
}

/// SixM: another multiplayer mod, or an older SixM, in a mods folder that isn't the launcher's to change.
fn conflict_in(mods: &Path) -> Option<PathBuf> {
    std::fs::read_dir(mods).ok()?.flatten().map(|e| e.path()).find(|p| {
        let n = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        p.is_file() && (crate::vodka::is_other_mod(&n) || is_client_dll(&n))
    })
}

/// Checks a request. Ok with the plan (and warnings), or Err with what to fix.
pub fn plan(req: &JoinRequest) -> Result<(Plan, Vec<Problem>), Vec<Problem>> {
    let mut problems = Vec::new();
    let mut block = |t: String| problems.push(Problem { text: t, blocks: true });
    let vodka = crate::vodka::is_vodka(&req.larp_root); // SixM: no console scripts
    let lmb = !vodka && larp::is_lmb(&req.larp_root);
    let check = larp::check(&req.larp_root);
    if req.larp_root.as_os_str().is_empty() {
        block("Choose your VODKA, LarpMoreBetter or larp folder under Settings > Game.".into());
    } else if !check.is_larp() {
        block("Choose the folder containing vodka-launcher.exe, LarpMoreBetter's larp-launcher.exe or larp's series-s.cmd under Settings > Game.".into());
    } else if vodka {
        if let Some(path) = crate::vodka::mods_elsewhere(&req.larp_root) {
            block(format!("VODKA loads mods from {}. Reset its mods folder to the default before joining.", path.display()));
        }
    } else if lmb && larp::lmb_clean_session(&req.larp_root) {
        block(CLEAN_SESSION.into());
    } else if lmb && !check.game_ok {
        block("Set your game folder in LarpMoreBetter and close its launcher before joining.".into());
    } else if !lmb && !req.larp_root.join(req.console.script()).is_file() {
        block(format!("This larp folder has no {}. Choose the other console under Settings > Game.", req.console.script()));
    } else if !check.game_ok {
        block("larp doesn't know where your game is yet: choose your game folder under Settings > Game.".into());
    } else if let Some(p) = std::env::var_os("LOCALAPPDATA").and_then(|l| conflict_in(&Path::new(&l).join("larp").join("mods"))) {
        block(format!("larp would also load {}, another multiplayer mod. Move it out of that folder before joining.", p.display()));
    }
    if let Err(e) = check_name(&req.name) {
        block(e);
    }
    let addr = parse_host(&req.host, if req.port == 0 { DEFAULT_PORT } else { req.port });
    if let Err(e) = &addr {
        block(e.clone());
    }
    let dll = match &req.dll {
        Some(d) if d.is_file() => Some(d.clone()),
        Some(d) => {
            block(format!("The SixM client DLL is missing: {}", d.display())); // SixM: name
            None
        }
        None => {
            block("No SixM client DLL found: keep the launcher in the unzipped SixM folder (beside mods\\).".into()); // SixM: name
            None
        }
    };
    let mut warnings = Vec::new();
    if lmb {
        warnings.push(Problem {
            text: "LarpMoreBetter support is experimental. Other players may appear as markers without bodies.".into(),
            blocks: false,
        });
    }
    if let Some(s) = &req.save {
        if !s.exists() {
            block(format!("The chosen save is gone: {}", s.display()));
        } else if !saves::is_zip_path(s) && saves::find_user(s).is_none() {
            block(format!("That save has no {} folder: {}", saves::USER, s.display()));
        }
    }
    let env = match (&addr, environment(req, "", 0)) {
        (Ok((h, p)), Ok(_)) => environment(req, h, *p).ok(),
        (_, Err(e)) => {
            block(e);
            None
        }
        _ => None,
    };
    if !vodka && !lmb && req.console == Console::SeriesX {
        warnings.push(Problem { text: "The Series X profile is more demanding. Try Series S if performance is poor.".into(), blocks: false }); // SixM: name
    }
    if problems.iter().any(|p| p.blocks) {
        return Err(problems);
    }
    let (host, port) = addr.unwrap();
    let dll = dll.unwrap();
    let dll_name = dll.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let mut steps = vec![format!("Install {dll_name} in mods and move conflicting multiplayer mods to mods-off")]; // SixM: host
    match &req.save {
        Some(s) => steps.push(format!(
            "Start from the save \"{}\" (the current save is backed up first)",
            s.file_name().unwrap_or_default().to_string_lossy()
        )),
        None => steps.push("Keep the current save".into()),
    }
    if vodka { // SixM: player starts the game in VODKA
        steps.push(format!("Press Play in VODKA to join {host}:{port} as {}", req.name.trim()));
    } else if lmb {
        steps.push(format!("Start LarpMoreBetter to join {host}:{port} as {}", req.name.trim()));
    } else {
        steps.push(format!(
            "Start larp ({}) as \"{}\", connecting to {host}:{port}",
            req.console.label(),
            req.name.trim()
        ));
    }
    Ok((
        Plan {
            host,
            port,
            files: String::new(),
            dll,
            save: req.save.clone(),
            env: env.unwrap_or_default(),
            script: req.larp_root.join(if vodka { crate::vodka::LAUNCHER_EXE } else if lmb { larp::LMB_LAUNCHER } else { req.console.script() }),
            steps,
        },
        warnings,
    ))
}

/// Installs the DLL: copies it into `mods\` unless the same bytes are there, and moves every other ReVIved client
/// DLL (including an older file with the same name) to `mods-off`. Returns what was moved.
pub fn install_dll(larp_root: &Path, dll: &Path) -> io::Result<Vec<String>> {
    let mods = larp_root.join("mods");
    let off = larp_root.join("mods-off");
    std::fs::create_dir_all(&mods)?;
    let name = dll.file_name().ok_or_else(|| io::Error::other("no file name"))?;
    let dest = mods.join(name);
    let new = std::fs::read(dll)?;
    let mut moved = Vec::new();
    for e in std::fs::read_dir(&mods)?.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if !is_client_dll(&n) || !e.path().is_file() {
            continue;
        }
        if e.path() == dest && std::fs::read(&dest).is_ok_and(|b| b == new) {
            continue;
        }
        std::fs::create_dir_all(&off)?;
        let mut target = off.join(&n);
        if target.exists() {
            target = off.join(format!("{}-{}", stamp(), n));
        }
        std::fs::rename(e.path(), &target)?;
        moved.push(n);
    }
    if !dest.exists() {
        std::fs::write(&dest, &new)?;
    }
    Ok(moved)
}

/// Puts a save in place: the current `0009000000000001` moves to `save-backups\<time>\`, then the chosen one is
/// copied in. Returns the backup folder, when there was a save to back up.
pub fn use_save(larp_root: &Path, source: &Path, cache: &Path) -> io::Result<Option<PathBuf>> {
    let opened = saves::open(source, cache)?;
    let saves_dir = saves::larp_saves(larp_root);
    let current = saves_dir.join(saves::USER);
    let mut backup = None;
    if current.exists() {
        // Never an existing folder: two swaps in one second must not merge saves.
        let dir = saves::free_dir(&saves::backups_dir(larp_root), &stamp());
        std::fs::create_dir_all(&dir)?;
        let target = dir.join(saves::USER);
        if std::fs::rename(&current, &target).is_err() {
            saves::copy_dir(&current, &target)?;
            std::fs::remove_dir_all(&current)?;
        }
        backup = Some(dir);
    }
    std::fs::create_dir_all(&saves_dir)?;
    saves::copy_dir(&opened.user, &current)?;
    Ok(backup)
}

/// `yyyyMMdd-HHmmss`, local time (the backup folders' names, as `Join-Larp.ps1` makes them).
pub fn stamp() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

/// Runs the plan: DLL, save, then larp in its own console window. Windows only.
pub fn launch(req: &JoinRequest, plan: &Plan, cache: &Path) -> io::Result<Vec<String>> {
    let mut notes = prepare(req, plan, cache)?;
    if crate::vodka::is_vodka(&req.larp_root) { // SixM: launch directly with the session environment
        crate::vodka::start(&req.larp_root, &plan.env)?;
        notes.push("Press Play in VODKA to join the server.".into());
        return Ok(notes);
    }
    if larp::is_lmb(&req.larp_root) {
        lmb_command(&req.larp_root, &plan.env).spawn()?;
        notes.push(format!("Started LarpMoreBetter for {}:{}", plan.host, plan.port));
        return Ok(notes);
    }
    start(&req.larp_root, &plan.script, &plan.env)?;
    notes.push(format!("Started larp as \"{}\" -> {}:{}", req.name.trim(), plan.host, plan.port));
    Ok(notes)
}

fn lmb_command(root: &Path, env: &[(String, String)]) -> std::process::Command {
    let mut cmd = std::process::Command::new(root.join(larp::LMB_LAUNCHER));
    cmd.current_dir(root).arg("--play")
        .envs(env.iter().map(|(k, v)| (k.replacen("REVIVED_", "SIXM_", 1), v)));
    cmd
}

/// Everything LAUNCH does before starting larp: the DLL into `mods\`, the chosen save into larp.
pub fn prepare(req: &JoinRequest, plan: &Plan, cache: &Path) -> io::Result<Vec<String>> {
    prepare_with_state(req, plan, cache, larp::is_running())
}

const CLEAN_SESSION: &str = "LarpMoreBetter Clean Session skips SixM. Turn off Clean Session in LarpMoreBetter and close its launcher before joining.";

fn prepare_with_state(req: &JoinRequest, plan: &Plan, cache: &Path, running: bool) -> io::Result<Vec<String>> {
    if running {
        return Err(io::Error::other("Close the game and its launcher first."));
    }
    if larp::lmb_clean_session(&req.larp_root) {
        return Err(io::Error::other(CLEAN_SESSION));
    }
    let mut notes = Vec::new();
    if !req.addons_ready && crate::addons::in_place(&req.larp_root) { // SixM v0.5: another server's add-ons don't come along
        match crate::addons::clear(&req.larp_root) {
            Ok(true) => notes.push("Took out the last server's add-ons".into()),
            Ok(false) => {}
            Err(e) => return Err(io::Error::other(format!("the last server's add-ons can't be taken out: {e}"))),
        }
    }
    for n in crate::vodka::park_other_mods(&req.larp_root)? { // SixM: avoid loading two multiplayer mods
        notes.push(format!("Moved {n} to mods-off"));
    }
    for n in install_dll(&req.larp_root, &plan.dll)? {
        notes.push(format!("Moved {n} to mods-off"));
    }
    if let Some(s) = &plan.save {
        if let Some(b) = use_save(&req.larp_root, s, cache)? {
            notes.push(format!("Your previous save is in {}", b.display()));
        }
    }
    Ok(notes)
}

#[cfg(windows)]
fn start(root: &Path, script: &Path, env: &[(String, String)]) -> io::Result<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;
    // Rust quotes a .cmd path for cmd.exe itself; `cmd /c` with a path like `Larp (1)` runs only its first word.
    std::process::Command::new(script)
        .current_dir(root)
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .creation_flags(CREATE_NEW_CONSOLE)
        .spawn()
        .map(|_| ())
}

#[cfg(not(windows))]
fn start(_: &Path, _: &Path, _: &[(String, String)]) -> io::Result<()> {
    Err(io::Error::other("larp runs on Windows only"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert!(check_name("Jason").is_ok());
        assert!(check_name("  ").is_err());
        assert!(check_name("abcdefghijklmnopqrstuvwxy").is_err()); // 25 bytes
        assert!(check_name("ÄÄÄÄÄÄÄÄÄÄÄÄ").is_ok()); // 24 bytes
        assert!(check_name("ÄÄÄÄÄÄÄÄÄÄÄÄÄ").is_err());
        assert!(check_name("a\tb").is_err());
    }

    #[test]
    fn hosts() {
        assert_eq!(parse_host("26.1.2.3", 7777), Ok(("26.1.2.3".into(), 7777)));
        assert_eq!(parse_host(" 26.1.2.3:7800 ", 7777), Ok(("26.1.2.3".into(), 7800)));
        assert_eq!(parse_host("friend.example", 9000), Ok(("friend.example".into(), 9000)));
        assert!(parse_host("26.1.2", 7777).is_err());
        assert!(parse_host("300.1.2.3", 7777).is_err());
        assert!(parse_host("26.1.2.3:x", 7777).is_err());
        assert!(parse_host("", 7777).is_err());
        assert!(parse_host("a b", 7777).is_err());
    }

    #[test]
    fn extra_settings() {
        assert_eq!(parse_extra("# c\n\nREVIVED_OVERLAY=1\n").unwrap(), vec![("REVIVED_OVERLAY".into(), "1".into())]);
        assert!(parse_extra("LARP_X=1").is_err());
        assert!(parse_extra("REVIVED_=1").is_err());
        assert!(parse_extra("REVIVED_X").is_err());
    }

    #[test]
    fn dlls() {
        assert!(is_client_dll("revived-0.0.65-lan.dll") && is_client_dll("revived.dll"));
        assert!(!is_client_dll("revived-probe-0.0.3.dll") && !is_client_dll("ViceHook.dll"));
        assert!(dll_version("revived-0.0.65-lan.dll") > dll_version("revived-0.0.9-lan.dll"));
        let t = tempfile::tempdir().unwrap();
        for n in ["revived-0.0.9-lan.dll", "revived-0.0.65-lan.dll", "revived-probe-0.0.3.dll"] {
            std::fs::write(t.path().join(n), n).unwrap();
        }
        assert_eq!(find_dll(t.path()).unwrap().file_name().unwrap(), "revived-0.0.65-lan.dll");
    }

    fn larp_folder(t: &Path) -> PathBuf {
        let root = t.join("Larp");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin/larp.exe"), b"MZ").unwrap();
        std::fs::write(root.join("series-s.cmd"), b"@echo off").unwrap();
        let game = t.join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join(larp::GAME_EXE), b"MZ").unwrap();
        larp::write_game_dir(&root, &game).unwrap();
        root
    }

    #[test]
    fn lmb_uses_launcher_settings_without_console_scripts() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("LarpMoreBetter-0.8.1");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        for file in ["larp-launcher.exe", "bin/larp.exe", "bin/larp-znver5.exe"] {
            std::fs::write(root.join(file), b"MZ").unwrap();
            assert_eq!(larp::root_of(&root.join(file)), root);
        }
        let dll = t.path().join("sixm-0.0.92-sixm.7-lan.dll");
        std::fs::write(&dll, b"dll").unwrap();
        let req = JoinRequest {
            larp_root: root.clone(), name: "Test".into(), host: "127.0.0.1".into(),
            port: 7777, dll: Some(dll), ..Default::default()
        };
        assert!(plan(&req).is_err());
        let game = t.path().join("Game Files");
        std::fs::create_dir(&game).unwrap();
        std::fs::write(game.join(larp::GAME_EXE), b"MZ").unwrap();
        let settings = format!("[meta]\nconsole = 'series-s'\ngame_dir = {:?}\n", game);
        std::fs::write(root.join("lmb.toml"), &settings).unwrap();
        assert_eq!(larp::host_name(Some(&root)), "LarpMoreBetter");
        assert_eq!(larp::check(&root).game_dir, Some(game));
        let (p, _) = plan(&req).unwrap();
        // The player can change this between the join preview and installation.
        let clean = format!("\u{feff}{settings}[mods]\nclean_launch = true\n");
        std::fs::write(root.join("lmb.toml"), &clean).unwrap();
        assert!(plan(&req).unwrap_err().iter().any(|w| w.blocks && w.text == CLEAN_SESSION));
        let err = prepare_with_state(&req, &p, &t.path().join("cache"), false).unwrap_err();
        assert_eq!(err.to_string(), CLEAN_SESSION);
        assert!(!root.join("mods").exists());
        assert_eq!(std::fs::read_to_string(root.join("lmb.toml")).unwrap(), clean);
        std::fs::write(root.join("lmb.toml"), clean.replace("true", "false")).unwrap();
        assert!(plan(&req).is_ok());
        std::fs::write(root.join("lmb.toml"), &settings).unwrap();
        let cmd = lmb_command(&root, &p.env);
        assert_eq!(cmd.get_program(), root.join("larp-launcher.exe"));
        assert_eq!(cmd.get_program(), p.script);
        assert_eq!(cmd.get_current_dir(), Some(root.as_path()));
        assert_eq!(cmd.get_args().collect::<Vec<_>>(), ["--play"]);
        assert!(cmd.get_envs().any(|(k, v)| k == "SIXM_SERVER" && v == Some("127.0.0.1:7777".as_ref())));
        assert!(cmd.get_envs().any(|(k, v)| k == "SIXM_OVERLAY" && v == Some("1".as_ref())));
        let req = JoinRequest { extra: "SIXM_OVERLAY=0".into(), ..req };
        let (plan, warnings) = plan(&req).unwrap();
        assert!(warnings.iter().any(|w| !w.blocks && w.text.contains("markers")));
        assert!(plan.env.iter().any(|(k, v)| k == "REVIVED_OVERLAY" && v == "0"));
        assert!(larp::direct_command(&root, &larp::Direct::default()).is_err());
        assert_eq!(std::fs::read_to_string(root.join("lmb.toml")).unwrap(), settings);
    }

    #[test]
    fn plan_and_environment_match_join_larp() {
        let t = tempfile::tempdir().unwrap();
        let root = larp_folder(t.path());
        let dll = t.path().join("revived-0.0.65-lan.dll");
        std::fs::write(&dll, b"dll").unwrap();
        let mut req = JoinRequest {
            larp_root: root.clone(),
            name: "Lucia".into(),
            host: "26.0.0.7".into(),
            port: 7777,
            password: "pw".into(),
            dll: Some(dll),
            extra: "REVIVED_OVERLAY=1".into(),
            ..Default::default()
        };
        let (p, warn) = plan(&req).unwrap();
        assert!(warn.is_empty());
        let get = |k: &str| p.env.iter().find(|(e, _)| e == k).map(|(_, v)| v.clone());
        assert_eq!(get("REVIVED_SERVER").as_deref(), Some("26.0.0.7:7777"));
        assert_eq!(get("REVIVED_NAME").as_deref(), Some("Lucia"));
        assert_eq!(get("REVIVED_PASSWORD").as_deref(), Some("pw"));
        assert_eq!(get("REVIVED_OVERLAY").as_deref(), Some("1")); // the extra line wins
        assert_eq!(get("REVIVED_RELAY"), None, "no relay unless a code or listing named one");
        assert_eq!(p.env.iter().filter(|(k, _)| k == "REVIVED_OVERLAY").count(), 1);
        for k in ["REVIVED_ENABLED", "REVIVED_PUPPETS", "REVIVED_DEDICATED", "REVIVED_AMBIENT", "REVIVED_AMBIENT_PEDS"] {
            assert_eq!(get(k).as_deref(), Some("1"), "{k}");
        }
        assert_eq!(p.script, root.join("series-s.cmd"));
        assert_eq!(p.steps.len(), 3);
        req.name.clear();
        req.host = "1.2".into();
        let errs = plan(&req).unwrap_err();
        assert_eq!(errs.iter().filter(|p| p.blocks).count(), 2);
    }

    /// SixM: joining on larp puts everything in place, as it does on VODKA, up to starting `series-s.cmd`.
    #[test]
    fn prepares_a_larp_folder() {
        let t = tempfile::tempdir().unwrap();
        let root = larp_folder(t.path());
        std::fs::create_dir_all(root.join("mods/loose/mine")).unwrap();
        std::fs::write(root.join("mods/larp_online.dll"), b"other").unwrap();
        std::fs::create_dir_all(root.join("bin/mods")).unwrap();
        std::fs::write(root.join("bin/mods/larp_online.dll"), b"other").unwrap();
        std::fs::write(root.join("bin/mods/sixm-0.0.91-sixm.4-lan.dll"), b"old").unwrap();
        std::fs::write(root.join("bin/mods/mine.dll"), b"mine").unwrap();
        assert!(conflict_in(&root.join("bin/mods")).is_some() && conflict_in(&root.join("none")).is_none());
        let dll = t.path().join("sixm-0.0.92-sixm.7-lan.dll");
        std::fs::write(&dll, b"client").unwrap();
        let mut req = JoinRequest { larp_root: root.clone(), name: "Lucia".into(), host: "25.1.2.3".into(), dll: Some(dll), ..Default::default() };
        let (p, _) = plan(&req).unwrap();
        assert!(p.steps.iter().any(|s| s.starts_with("Start larp (Xbox Series S)")), "{:?}", p.steps);
        let cache = t.path().join("cache");
        assert!(prepare_with_state(&req, &p, &cache, true).is_err());
        assert!(root.join("mods/larp_online.dll").is_file());
        prepare_with_state(&req, &p, &cache, false).unwrap();
        assert_eq!(std::fs::read(root.join("mods/sixm-0.0.92-sixm.7-lan.dll")).unwrap(), b"client");
        assert!(root.join("mods-off/larp_online.dll").is_file() && !root.join("mods/larp_online.dll").exists());
        assert!(root.join("mods/loose/mine").is_dir());
        assert_eq!(std::fs::read_dir(root.join("bin/mods")).unwrap().count(), 1, "only the player's own mod stays");
        assert_eq!(std::fs::read_dir(root.join("mods-off")).unwrap().count(), 3);
        // Nothing starts without the console's script or the game folder.
        req.console = Console::SeriesX;
        assert!(plan(&req).unwrap_err()[0].text.contains("series-x.cmd"));
        req.console = Console::SeriesS;
        std::fs::remove_file(root.join("game-dir.txt")).unwrap();
        assert!(plan(&req).unwrap_err()[0].text.contains("where your game is"));
    }

    #[test]
    fn installs_the_dll_and_moves_old_ones() {
        let t = tempfile::tempdir().unwrap();
        let root = larp_folder(t.path());
        let mods = root.join("mods");
        std::fs::create_dir_all(&mods).unwrap();
        std::fs::write(mods.join("revived-0.0.37-lan.dll"), b"old").unwrap();
        std::fs::write(mods.join("revived-probe-0.0.3.dll"), b"probe").unwrap();
        std::fs::write(mods.join("other-mod.asi"), b"x").unwrap();
        let dll = t.path().join("revived-0.0.65-lan.dll");
        std::fs::write(&dll, b"new").unwrap();
        assert_eq!(install_dll(&root, &dll).unwrap(), vec!["revived-0.0.37-lan.dll".to_string()]);
        assert_eq!(std::fs::read(mods.join("revived-0.0.65-lan.dll")).unwrap(), b"new");
        assert!(root.join("mods-off/revived-0.0.37-lan.dll").is_file());
        assert!(mods.join("revived-probe-0.0.3.dll").is_file() && mods.join("other-mod.asi").is_file());
        // Again: nothing to do. A different file under the same name: moved aside, then replaced.
        assert!(install_dll(&root, &dll).unwrap().is_empty());
        std::fs::write(mods.join("revived-0.0.65-lan.dll"), b"tampered").unwrap();
        assert_eq!(install_dll(&root, &dll).unwrap().len(), 1);
        assert_eq!(std::fs::read(mods.join("revived-0.0.65-lan.dll")).unwrap(), b"new");
    }

    #[test]
    fn swaps_the_save_and_keeps_a_backup() {
        let t = tempfile::tempdir().unwrap();
        let root = larp_folder(t.path());
        let cur = saves::tests::make_save(&saves::larp_saves(&root), "Old");
        assert!(cur.is_dir());
        let src = t.path().join("boat");
        saves::tests::make_save(&src, "Boat");
        let backup = use_save(&root, &src, &t.path().join("cache")).unwrap().unwrap();
        assert_eq!(saves::slots(&backup.join(saves::USER))[0].title.as_deref(), Some("Old"));
        assert_eq!(saves::slots(&saves::larp_saves(&root).join(saves::USER))[0].title.as_deref(), Some("Boat"));
    }

    #[test]
    fn two_swaps_in_one_second_keep_both_saves() {
        let t = tempfile::tempdir().unwrap();
        let root = larp_folder(t.path());
        saves::tests::make_save(&saves::larp_saves(&root), "First");
        let a = t.path().join("a");
        saves::tests::make_save(&a, "Second");
        let b = t.path().join("b");
        saves::tests::make_save(&b, "Third");
        let cache = t.path().join("cache");
        let b1 = use_save(&root, &a, &cache).unwrap().unwrap();
        let b2 = use_save(&root, &b, &cache).unwrap().unwrap();
        assert_ne!(b1, b2);
        let titles: Vec<_> = saves::backups(&root).iter().map(|x| x.title()).collect();
        assert!(titles.contains(&"First".to_string()) && titles.contains(&"Second".to_string()), "{titles:?}");
    }

    #[test]
    fn stamps() {
        assert_eq!(stamp().len(), 15);
    }

    #[test]
    fn a_code_that_names_a_relay_passes_it_to_the_game() {
        let t = tempfile::tempdir().unwrap();
        let root = larp_folder(t.path());
        let req = JoinRequest { larp_root: root, name: "Lucia".into(), host: "25.1.2.3".into(), port: 7777, relay: "relay.example:7801".into(), ..Default::default() };
        let env = environment(&req, "25.1.2.3", 7777).unwrap();
        let get = |k: &str| env.iter().find(|(e, _)| e == k).map(|(_, v)| v.clone());
        assert_eq!(get("REVIVED_SERVER").as_deref(), Some("25.1.2.3:7777"));
        assert_eq!(get("REVIVED_RELAY").as_deref(), Some("relay.example:7801"));
        // An extra line can still override it.
        let req = JoinRequest { extra: "SIXM_RELAY=other.example:7802".into(), ..req };
        let env = environment(&req, "25.1.2.3", 7777).unwrap();
        assert_eq!(env.iter().filter(|(k, _)| k == "REVIVED_RELAY").map(|(_, v)| v.as_str()).collect::<Vec<_>>(), ["other.example:7802"]);
    }
}
