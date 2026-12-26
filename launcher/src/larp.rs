//! larp (the CNF build, github.com/larpcity/larp): finding its folder and checking it.
//!
//! A FULL release zip is a ready-to-run `Larp\` folder: `configure.cmd` (writes `game-dir.txt`), `series-s.cmd`,
//! `series-x.cmd` (they run `bin\launch.ps1`, which clears inherited `LARP_*` settings and starts `bin\larp.exe`),
//! and `mods\`, whose `.dll`/`.asi` files larp loads itself.

use std::path::{Path, PathBuf};

/// Which console larp pretends to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub enum Console {
    #[default]
    SeriesS,
    SeriesX,
}

impl Console {
    /// The larp launcher for it.
    pub fn script(self) -> &'static str {
        match self {
            Console::SeriesS => "series-s.cmd",
            Console::SeriesX => "series-x.cmd",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Console::SeriesS => "Xbox Series S",
            Console::SeriesX => "Xbox Series X",
        }
    }
    /// larp's own advice (its README): Series S for 8-12 GB cards, Series X for 16 GB and up.
    pub fn hint(self) -> &'static str {
        match self {
            Console::SeriesS => "Lighter. larp recommends it for 8 to 12 GB graphics cards.", // SixM: name
            Console::SeriesX => "Sharper, heavier. larp recommends it for 16 GB cards and up.",
        }
    }
}

/// What a folder holds, as far as larp goes.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LarpCheck {
    pub root: PathBuf,
    /// `bin\larp.exe` is there.
    pub has_exe: bool,
    /// `series-s.cmd` / `series-x.cmd` are there.
    pub has_series_s: bool,
    pub has_series_x: bool,
    /// The game folder from `game-dir.txt`, when it is set.
    pub game_dir: Option<PathBuf>,
    /// `game_scarlett_master.exe` is in that game folder.
    pub game_ok: bool,
    /// `bin\larp.exe`'s size and modified time (seconds since 1970), to tell builds apart.
    pub exe_size: u64,
    pub exe_modified: Option<u64>,
}

impl LarpCheck {
    /// A folder larp can start from (the game folder is checked separately).
    pub fn is_larp(&self) -> bool {
        self.has_exe && (self.has_series_s || self.has_series_x)
    }
}

pub const GAME_EXE: &str = "game_scarlett_master.exe";

pub const LMB_LAUNCHER: &str = "larp-launcher.exe";

/// The LMB launcher chooses the CPU-specific executable and owns the console profile.
pub fn is_lmb(root: &Path) -> bool {
    root.join(LMB_LAUNCHER).is_file() && root.join("bin/larp.exe").is_file()
        && (root.join("lmb.toml").is_file() || root.join("bin/larp-znver5.exe").is_file())
}

pub fn uses_launcher(root: &Path) -> bool {
    crate::vodka::is_vodka(root) || is_lmb(root)
}

fn lmb_settings(root: &Path) -> Option<toml::Value> {
    let text = std::fs::read_to_string(root.join("lmb.toml")).ok()?;
    toml::from_str(text.trim_start_matches('\u{feff}')).ok()
}

pub fn lmb_clean_session(root: &Path) -> bool {
    is_lmb(root) && lmb_settings(root).is_some_and(|doc| {
        doc.get("mods").and_then(|m| m.get("clean_launch")).and_then(|v| v.as_bool()) == Some(true)
    })
}

fn lmb_game_dir(root: &Path) -> Option<PathBuf> {
    let doc = lmb_settings(root)?;
    let path = PathBuf::from(doc.get("meta")?.get("game_dir")?.as_str()?);
    path.is_absolute().then_some(path)
}

/// Checks a folder.
pub fn check(root: &Path) -> LarpCheck {
    if let Some(c) = crate::vodka::larp_check(root) {
        return c; // SixM: a VODKA folder
    }
    let exe = root.join("bin").join("larp.exe");
    let meta = std::fs::metadata(&exe).ok();
    let lmb = is_lmb(root);
    let game_dir = if lmb { lmb_game_dir(root) } else { read_game_dir(root) };
    let game_ok = game_dir.as_ref().is_some_and(|d| d.join(GAME_EXE).is_file());
    LarpCheck {
        root: root.to_path_buf(),
        has_exe: meta.as_ref().is_some_and(|m| m.is_file()),
        has_series_s: lmb || root.join(Console::SeriesS.script()).is_file(),
        has_series_x: lmb || root.join(Console::SeriesX.script()).is_file(),
        game_dir,
        game_ok,
        exe_size: meta.as_ref().map_or(0, |m| m.len()),
        exe_modified: meta
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs()),
    }
}

/// The game folder `configure.cmd` saved in `game-dir.txt` (UTF-8, maybe with a BOM, quotes or a trailing `\`).
pub fn read_game_dir(root: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(root.join("game-dir.txt")).ok()?;
    parse_game_dir(&text)
}

pub fn parse_game_dir(text: &str) -> Option<PathBuf> {
    let line = text.trim_start_matches('\u{feff}').lines().next()?.trim().trim_matches('"').trim();
    let line = line.trim_end_matches(['\\', '/']);
    (!line.is_empty()).then(|| PathBuf::from(line))
}

/// Saves the game folder the way larp's `configure.cmd` does: UTF-8 without a BOM, one line, CRLF.
pub fn write_game_dir(root: &Path, game_dir: &Path) -> std::io::Result<()> {
    let s = game_dir.to_string_lossy();
    let s = s.trim_end_matches(['\\', '/']);
    std::fs::write(root.join("game-dir.txt"), format!("{s}\r\n"))
}

/// A picked game folder, or the exe in it, as the folder.
pub fn game_folder_of(picked: &Path) -> PathBuf {
    if picked.file_name().is_some_and(|n| n.eq_ignore_ascii_case(GAME_EXE)) {
        picked.parent().map(Path::to_path_buf).unwrap_or_default()
    } else {
        picked.to_path_buf()
    }
}

/// Where larp usually is, most likely first: the tester's runner layout, the "CNF-Larp" install folder some
/// launchers use, and an unpacked FULL zip in Downloads or at the drive root.
pub fn candidates() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(home) = crate::home_dir() {
        v.push(home.join("Downloads").join("revived").join("Larp")); v.push(home.join("Downloads").join("sixm").join("Larp")); // SixM: name
        v.push(home.join("Downloads").join("Larp"));
        v.push(home.join("Desktop").join("Larp"));
        for folder in ["Downloads", "Desktop", "Games"] {
            scan_lmb(&home.join(folder), &mut v);
        }
    }
    for base in [r"C:\Games", r"D:\Games", r"C:\GTAVI", r"D:\GTAVI"] {
        scan_lmb(Path::new(base), &mut v);
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        v.push(PathBuf::from(local).join("CNF-Larp"));
    }
    v.push(PathBuf::from(r"C:\Larp"));
    v
}

fn scan_lmb(base: &Path, paths: &mut Vec<PathBuf>) {
    let Ok(items) = std::fs::read_dir(base) else { return };
    for entry in items.flatten() {
        let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
        if (name.starts_with("larpmorebetter") || name.starts_with("larp-more-better"))
            && entry.file_type().is_ok_and(|t| t.is_dir())
        {
            paths.push(entry.path());
        }
    }
}

#[test]
fn discovers_versioned_lmb_folders() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("LarpMoreBetter-0.8.1");
    std::fs::create_dir(&root).unwrap();
    std::fs::write(tmp.path().join("larp-more-better.zip"), []).unwrap();
    let mut paths = Vec::new();
    scan_lmb(tmp.path(), &mut paths);
    assert_eq!(paths, vec![root]);
}

/// The first VODKA folder in the usual places, else the first larp folder.
pub fn find() -> Option<PathBuf> {
    crate::vodka::find().or_else(|| candidates().into_iter().find(|p| check(p).is_larp()))
}

/// SixM: the name of the program in a folder, for texts. VODKA until a larp folder is chosen.
pub fn host_name(root: Option<&Path>) -> &'static str {
    if root.is_some_and(|r| !crate::vodka::is_vodka(r) && is_lmb(r)) { return "LarpMoreBetter"; }
    if root.is_some_and(|r| !crate::vodka::is_vodka(r) && check(r).is_larp()) { "larp" } else { "VODKA" }
}

/// A picked folder, or `bin\larp.exe` / a launcher in it, as the larp root.
pub fn root_of(picked: &Path) -> PathBuf {
    if let Some(root) = crate::vodka::root_of(picked) { return root; } // SixM: both executables
    let name = picked.file_name().map(|n| n.to_string_lossy().to_ascii_lowercase());
    match name.as_deref() {
        Some(LMB_LAUNCHER) => picked.parent().map(Path::to_path_buf).unwrap_or_default(),
        Some("larp.exe" | "larp-znver5.exe") => picked.parent().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_default(),
        Some(n) if n.ends_with(".cmd") => picked.parent().map(Path::to_path_buf).unwrap_or_default(),
        Some("bin") if picked.join("larp.exe").is_file() => picked.parent().map(Path::to_path_buf).unwrap_or_default(),
        _ => picked.to_path_buf(),
    }
}

/// `options.ini` as `bin\launch.ps1` reads it: `key = value`, `;` or `#` starts a comment, only these two keys.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Options {
    pub frame_rate: String,
    pub stream_budget: String,
}

pub fn parse_options(text: &str) -> Result<Options, String> {
    let mut o = Options { frame_rate: "60".into(), stream_budget: "default".into() };
    for line in text.lines() {
        let t = line.split([';', '#']).next().unwrap_or("").trim();
        if t.is_empty() {
            continue;
        }
        let Some((k, v)) = t.split_once('=') else { return Err(format!("options.ini: not an option: {line}")) };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim().to_ascii_lowercase());
        match k.as_str() {
            "frame_rate" => o.frame_rate = v,
            "stream_budget" => o.stream_budget = v,
            _ => return Err(format!("options.ini: not an option: {line}")),
        }
    }
    if !["30", "40", "60"].contains(&o.frame_rate.as_str()) {
        return Err(format!("options.ini: frame_rate is 30, 40 or 60, not {}", o.frame_rate));
    }
    let budget_ok = o.stream_budget == "default"
        || (o.stream_budget.len() <= 7 && !o.stream_budget.starts_with('0') && o.stream_budget.bytes().all(|b| b.is_ascii_digit()) && !o.stream_budget.is_empty());
    if !budget_ok {
        return Err(format!("options.ini: stream_budget is default or a number of MB, not {}", o.stream_budget));
    }
    Ok(o)
}

/// A start of `bin\larp.exe` without `launch.ps1`, so the launcher can pick the data folder and add `LARP_*`
/// switches (launch.ps1 clears them). Same switches otherwise.
#[derive(Clone, Debug, Default)]
pub struct Direct {
    pub console: Console,
    /// `LARP_DATA_DIR` (saves and settings): `Larp\data` for the normal game.
    pub data_dir: PathBuf,
    /// The file name in `Larp\logs\` for larp's own output (`play.log` like launch.ps1).
    pub log_name: String,
    /// Added after launch.ps1's switches (they win over them): `LARP_*` and `REVIVED_*`.
    pub env: Vec<(String, String)>,
}

/// What [`start_direct`] runs: program, arguments, environment, log file.
#[derive(Clone, Debug, PartialEq)]
pub struct DirectCommand {
    pub exe: PathBuf,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
    pub log: PathBuf,
}

pub fn direct_command(root: &Path, d: &Direct) -> Result<DirectCommand, String> {
    if is_lmb(root) { return Err("LarpMoreBetter requires its own launcher".into()); }
    let game = read_game_dir(root).ok_or("no game-dir.txt: set the game folder on the Larp page")?;
    let title = game.join(GAME_EXE);
    let opt = match std::fs::read_to_string(root.join("options.ini")) {
        Ok(t) => parse_options(&t)?,
        Err(_) => parse_options("")?,
    };
    let bin = root.join("bin");
    let s = |p: PathBuf| p.to_string_lossy().into_owned();
    let mut env: Vec<(String, String)> = vec![
        ("LARP_CACHE_DIR".into(), s(root.join("cache"))),
        ("LARP_DATA_DIR".into(), s(d.data_dir.clone())),
        ("LARP_FRAME_RATE".into(), opt.frame_rate.clone()),
        ("LARP_DLSS_PATH".into(), s(bin.join("dlss"))),
        ("LARP_FSR_PATH".into(), s(bin.join("fsr"))),
        ("LARP_DS_TRIGGERS".into(), "1".into()),
        ("LARP_PROMPTS".into(), "auto".into()),
        ("LARP_TRAINER".into(), "1".into()),
    ];
    for (k, v) in &d.env {
        env.retain(|(e, _)| e != k);
        env.push((k.clone(), v.clone()));
    }
    let mut args = vec!["run".to_string(), s(title), "--execute".into()];
    if d.console == Console::SeriesS {
        args.extend(["--console".into(), "series-s".into()]);
    }
    if opt.stream_budget != "default" {
        args.extend(["--stream-budget".into(), opt.stream_budget.clone()]);
    }
    args.extend(["--".into(), "-skipToIIS".into()]);
    let name = if d.log_name.is_empty() { "play.log" } else { d.log_name.as_str() };
    Ok(DirectCommand { exe: bin.join("larp.exe"), args, env, log: root.join("logs").join(name) })
}

/// Starts larp straight (no console window); its output goes to `Larp\logs\<log_name>` (+ `.err`).
#[cfg(windows)]
pub fn start_direct(root: &Path, d: &Direct) -> std::io::Result<std::process::Child> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let c = direct_command(root, d).map_err(std::io::Error::other)?;
    std::fs::create_dir_all(root.join("cache"))?;
    std::fs::create_dir_all(&d.data_dir)?;
    std::fs::create_dir_all(root.join("logs"))?;
    let out = std::fs::File::create(&c.log)?;
    let err = std::fs::File::create(c.log.with_extension("log.err"))?;
    let mut cmd = std::process::Command::new(&c.exe);
    // Only our switches: none taken over from the launcher's own environment (as launch.ps1 does).
    for (k, _) in std::env::vars_os().filter_map(|(k, v)| Some((k.into_string().ok()?, v))) {
        if k.to_ascii_uppercase().starts_with("LARP_") || k.to_ascii_uppercase().starts_with("REVIVED_") {
            cmd.env_remove(k);
        }
    }
    cmd.args(&c.args)
        .current_dir(root)
        .envs(c.env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdout(out)
        .stderr(err)
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
}

#[cfg(not(windows))]
pub fn start_direct(root: &Path, d: &Direct) -> std::io::Result<std::process::Child> {
    direct_command(root, d).map_err(std::io::Error::other)?;
    Err(std::io::Error::other("larp runs on Windows only"))
}

/// larp with no mods at all (`LARP_NO_MODS=1`): the plain game, ReVIved not loaded.
pub fn start_plain(root: &Path, console: Console) -> std::io::Result<std::process::Child> {
    let d = Direct {
        console,
        data_dir: root.join("data"),
        log_name: "play.log".into(),
        env: vec![("LARP_NO_MODS".into(), "1".into())],
    };
    start_direct(root, &d)
}

/// Whether `larp.exe` runs now (Windows: `tasklist`; elsewhere: never).
pub fn is_running() -> bool {
    if crate::vodka::is_running() { return true; } // SixM: protect active saves and mods
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        if let Ok(out) = std::process::Command::new("tasklist")
            .args(["/FI", "IMAGENAME eq larp*", "/NH", "/FO", "CSV"])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            let tasks = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
            return tasks.lines().any(|line| {
                matches!(line.split('"').nth(1), Some("larp.exe" | "larp-znver5.exe" | LMB_LAUNCHER))
            });
        }
        false
    }
    #[cfg(not(windows))]
    {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_dir_text_forms() {
        assert_eq!(parse_game_dir("G:\\gta6\\GTA6\r\n"), Some(PathBuf::from("G:\\gta6\\GTA6")));
        assert_eq!(parse_game_dir("\u{feff}\"G:\\a b\\\"\r\n"), Some(PathBuf::from("G:\\a b")));
        assert_eq!(parse_game_dir("  \r\n"), None);
    }

    #[test]
    fn checks_a_larp_folder() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        assert!(!check(root).is_larp());
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("bin/larp.exe"), b"MZ").unwrap();
        std::fs::write(root.join("series-s.cmd"), b"@echo off").unwrap();
        let game = root.join("game");
        std::fs::create_dir_all(&game).unwrap();
        std::fs::write(game.join(GAME_EXE), b"MZ").unwrap();
        write_game_dir(root, &game).unwrap();
        let c = check(root);
        assert!(c.is_larp() && c.has_series_s && !c.has_series_x);
        assert_eq!(c.game_dir.as_deref(), Some(game.as_path()));
        assert!(c.game_ok);
        assert_eq!(c.exe_size, 2);
        assert_eq!((host_name(Some(root)), host_name(None), host_name(Some(&game))), ("larp", "VODKA", "VODKA"));
        assert_eq!(root_of(&root.join("bin/larp.exe")), root);
        assert_eq!(root_of(&root.join("series-s.cmd")), root);
        assert_eq!(game_folder_of(&game.join(GAME_EXE)), game);
    }
    #[test]
    fn options_like_launch_ps1() {
        assert_eq!(parse_options("").unwrap(), Options { frame_rate: "60".into(), stream_budget: "default".into() });
        let o = parse_options("; c\nframe_rate = 30 ; x\nSTREAM_BUDGET=2000\n").unwrap();
        assert_eq!((o.frame_rate.as_str(), o.stream_budget.as_str()), ("30", "2000"));
        assert!(parse_options("frame_rate = 45").is_err());
        assert!(parse_options("stream_budget = 0100").is_err());
        assert!(parse_options("vsync = 1").is_err());
    }

    #[test]
    fn direct_matches_launch_ps1() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        write_game_dir(root, Path::new("G:\\gta6")).unwrap();
        std::fs::write(root.join("options.ini"), "frame_rate = 40\nstream_budget = 1500\n").unwrap();
        let d = Direct {
            console: Console::SeriesS,
            data_dir: root.join("data-p2"),
            log_name: "play-2.log".into(),
            env: vec![("LARP_TRAINER".into(), "0".into()), ("REVIVED_NAME".into(), "p2".into())],
        };
        let c = direct_command(root, &d).unwrap();
        assert_eq!(c.args[0], "run");
        assert!(c.args[1].ends_with(GAME_EXE));
        assert_eq!(&c.args[2..], ["--execute", "--console", "series-s", "--stream-budget", "1500", "--", "-skipToIIS"]);
        let get = |k: &str| c.env.iter().filter(|(e, _)| e == k).map(|(_, v)| v.clone()).collect::<Vec<_>>();
        assert_eq!(get("LARP_FRAME_RATE"), ["40"]);
        assert_eq!(get("LARP_TRAINER"), ["0"]);
        assert_eq!(get("REVIVED_NAME"), ["p2"]);
        assert!(get("LARP_DATA_DIR")[0].ends_with("data-p2"));
        assert!(c.log.ends_with("play-2.log"));
        let x = direct_command(root, &Direct { console: Console::SeriesX, data_dir: root.join("data"), ..Default::default() }).unwrap();
        assert!(!x.args.contains(&"--console".to_string()) && x.log.ends_with("play.log"));
    }

}
