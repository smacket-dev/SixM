//! Split screen (A121): two games side by side on one PC, each with its own controller, for local multiplayer
//! tests. Game 1 plays on `Larp\data`, game 2 on a fresh copy of it (`Larp\data-p2`), both straight from
//! `bin\larp.exe` (larp's launch.ps1 always uses `Larp\data` and clears `LARP_*`). Game 2 starts once game 1 is
//! in the world (its status file says so), or after 3 minutes, as the runner does (A93): two games compiling
//! shaders into one cache at once is slow. Each window gets half the screen.
//!
//! Controllers: `LARP_CONTROLS=mnk` + `REVIVED_PAD=none` for the mouse & keyboard game; `LARP_CONTROLS=pad`
//! (no mouse capture) + `REVIVED_PAD=<slot>` for a controller game. `LARP_DUALSENSE=0` in both: larp reads
//! PlayStation pads over HID in every game, which the DLL's XInput filter can't split.

use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use crate::larp::{Console, Direct};

/// What one game is played with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub enum Control {
    #[default]
    MouseKeyboard,
    /// XInput controller 1-4 (slot 0-3).
    Controller(u8),
}

impl Control {
    pub const ALL: [Control; 5] =
        [Control::MouseKeyboard, Control::Controller(1), Control::Controller(2), Control::Controller(3), Control::Controller(4)];

    pub fn label(self) -> String {
        match self {
            Control::MouseKeyboard => "Mouse & keyboard".into(),
            Control::Controller(n) => format!("Controller {n}"),
        }
    }

    /// The switches that make a game take only this.
    pub fn env(self) -> Vec<(String, String)> {
        let (controls, pad) = match self {
            Control::MouseKeyboard => ("mnk", "none".to_string()),
            Control::Controller(n) => ("pad", (n.clamp(1, 4) - 1).to_string()),
        };
        vec![
            ("LARP_CONTROLS".into(), controls.into()),
            ("LARP_DUALSENSE".into(), "0".into()),
            ("REVIVED_PAD".into(), pad),
        ]
    }
}

/// How the two game windows share the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub enum Layout {
    /// Game 1 on the left half, game 2 on the right.
    #[default]
    SideBySide,
    /// Game 1 on the top half, game 2 on the bottom.
    TopBottom,
}

impl Layout {
    pub const ALL: [Layout; 2] = [Layout::SideBySide, Layout::TopBottom];

    pub fn label(self) -> &'static str {
        match self {
            Layout::SideBySide => "Side by side",
            Layout::TopBottom => "Top and bottom",
        }
    }

    /// Game `game`'s (0 or 1) rectangle as (x, y, width, height) inside a work area of `w` x `h` at (`x`, `y`).
    pub fn rect(self, game: usize, x: i32, y: i32, w: i32, h: i32) -> (i32, i32, i32, i32) {
        let g = game.min(1) as i32;
        match self {
            Layout::SideBySide => (x + g * (w / 2), y, w / 2, h),
            Layout::TopBottom => (x, y + g * (h / 2), w, h / 2),
        }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct SplitSettings {
    pub on: bool,
    pub name2: String,
    pub control1: Control,
    pub control2: Control,
    /// Start a server on 127.0.0.1 for the test (else both join the address on Play).
    pub local_server: bool,
    /// How the two windows share the screen (Host page's Splitscreen card).
    pub layout: Layout,
}

impl Default for SplitSettings {
    fn default() -> Self {
        Self { on: false, name2: String::new(), control1: Control::MouseKeyboard, control2: Control::Controller(1), local_server: true, layout: Layout::SideBySide }
    }
}

impl SplitSettings {
    /// Player 2's name: the one set, else player 1's with " 2".
    pub fn name2_or(&self, name1: &str) -> String {
        let n = self.name2.trim();
        if !n.is_empty() {
            return n.to_string();
        }
        let base: String = name1.trim().chars().take(22).collect();
        format!("{base} 2")
    }

    /// Why this can't start, if it can't.
    pub fn problem(&self, name1: &str) -> Option<String> {
        if self.control1 == self.control2 {
            return Some(format!("Both games are set to {}: give each its own.", self.control1.label()));
        }
        if let Err(e) = crate::join::check_name(&self.name2_or(name1)) {
            return Some(format!("Player 2's name: {e}"));
        }
        if self.name2_or(name1).trim() == name1.trim() {
            return Some("The two players need different names.".into());
        }
        None
    }
}

/// Game 2's data folder (saves and settings).
pub fn data2(root: &Path) -> PathBuf {
    root.join("data-p2")
}

/// Gives game 2 a fresh copy of `Larp\data` (its saves and settings). `data-p2` is the launcher's own folder.
pub fn copy_data(root: &Path) -> std::io::Result<()> {
    let from = root.join("data");
    let to = data2(root);
    if to.exists() {
        std::fs::remove_dir_all(&to)?;
    }
    if from.is_dir() {
        crate::saves::copy_dir(&from, &to)?;
    } else {
        std::fs::create_dir_all(&to)?;
    }
    Ok(())
}

/// The two games' starts. `env` is the join environment (server, password, switches); names, logs, status files
/// and controls are set here per game. `session` holds the logs (`client.log`, `client-2.log`).
pub fn games(root: &Path, console: Console, env: &[(String, String)], name1: &str, s: &SplitSettings, session: &Path) -> [Direct; 2] {
    let one = |n: u8, name: String, control: Control, data: PathBuf| {
        let mut e: Vec<(String, String)> = env
            .iter()
            .filter(|(k, _)| !matches!(k.as_str(), "REVIVED_NAME" | "REVIVED_LOG" | "REVIVED_CLIENT_STATUS"))
            .cloned()
            .collect();
        e.push(("REVIVED_NAME".into(), name));
        e.push(("REVIVED_LOG".into(), crate::sessions::log_path(session, n).to_string_lossy().into_owned()));
        e.push(("REVIVED_CLIENT_STATUS".into(), crate::sessions::status_path(session, n).to_string_lossy().into_owned()));
        if n > 1 && !e.iter().any(|(k, _)| k == "REVIVED_IDENTITY") {
            // SixM: a server lets each identity in once, so the second player needs its own.
            if let Some(d) = std::env::var_os("APPDATA").map(|b| crate::brand::appdata(Path::new(&b))) {
                e.push(("REVIVED_IDENTITY".into(), d.join("sixm-identity-p2.key").to_string_lossy().into_owned()));
            }
        }
        e.extend(control.env());
        Direct { console, data_dir: data, log_name: if n == 1 { "play.log".into() } else { format!("play-{n}.log") }, env: e }
    };
    [
        one(1, name1.trim().to_string(), s.control1, root.join("data")),
        one(2, s.name2_or(name1), s.control2, data2(root)),
    ]
}

/// Whether a status file says its game is in the world.
pub fn in_world(status: &Path) -> bool {
    std::fs::read_to_string(status).is_ok_and(|t| t.replace(' ', "").contains("\"in_world\":true"))
}

/// The two games while they run.
pub struct Running {
    pub root: PathBuf,
    pub session: PathBuf,
    game1: Child,
    game2: Option<Child>,
    pending: Option<Direct>,
    started: Instant,
    layout: Layout,
    /// Per game: 0 = not placed, 1 = placed when its window came, 2 = placed again in the world.
    placed: [u8; 2],
    pub notes: Vec<String>,
}

/// How long game 2 waits for game 1 to reach the world.
pub const SECOND_AFTER: Duration = Duration::from_secs(180);

impl Running {
    pub fn start(root: &Path, session: &Path, games: [Direct; 2], layout: Layout) -> std::io::Result<Running> {
        let [g1, g2] = games;
        copy_data(root)?;
        let game1 = crate::larp::start_direct(root, &g1)?;
        Ok(Running {
            root: root.to_path_buf(),
            session: session.to_path_buf(),
            game1,
            game2: None,
            pending: Some(g2),
            started: Instant::now(),
            layout,
            placed: [0; 2],
            notes: vec!["Game 1 is starting: at its title screen, click into it and press Enter (or A on its controller). Game 2 starts when game 1 is in the world.".into()],
        })
    }

    /// Call about once a second. Starts game 2 when it's time, places the windows; true once both games ended.
    pub fn poll(&mut self) -> bool {
        let one_done = self.game1.try_wait().ok().flatten().is_some();
        if self.pending.is_some() {
            if one_done {
                self.pending = None;
                self.notes.push("Game 1 closed before game 2 started.".into());
                return true;
            }
            let ready = in_world(&crate::sessions::status_path(&self.session, 1));
            if ready || self.started.elapsed() >= SECOND_AFTER {
                let g2 = self.pending.take().unwrap();
                match crate::larp::start_direct(&self.root, &g2) {
                    Ok(c) => {
                        self.game2 = Some(c);
                        let why = if ready { "Game 1 is in the world: game 2 is starting." } else { "Game 2 is starting (game 1 took over 3 minutes)." };
                        self.notes.push(format!("{why} With a controller it gets past its title screen by itself (SixM presses A on that controller until it's in the world); with mouse & keyboard, click into it and press Enter.")); // SixM: name
                    }
                    Err(e) => {
                        self.notes.push(format!("Couldn't start game 2: {e}"));
                    }
                }
            }
        }
        // Windows: each game takes its half of the screen (the layout's) when its window appears, and again once it's in the world
        // (the title can resize its window while loading).
        let pids = [Some(self.game1.id()), self.game2.as_ref().map(Child::id)];
        for (i, pid) in pids.iter().enumerate() {
            let Some(pid) = pid else { continue };
            let want = if in_world(&crate::sessions::status_path(&self.session, i as u8 + 1)) { 2 } else { 1 };
            if self.placed[i] < want && place(*pid, i, self.layout) {
                self.placed[i] = want;
            }
        }
        let two_done = self.game2.as_mut().is_none_or(|c| c.try_wait().ok().flatten().is_some());
        one_done && two_done && self.pending.is_none()
    }

    /// Closes both games.
    pub fn stop(&mut self) {
        let _ = self.game1.kill();
        if let Some(c) = &mut self.game2 {
            let _ = c.kill();
        }
        self.pending = None;
    }

    pub fn waiting_for_second(&self) -> bool {
        self.pending.is_some()
    }
}

/// Puts the process's main window on game `side`'s half of the work area (left/right or top/bottom, by `layout`).
/// False if it has no window yet.
#[cfg(windows)]
pub fn place(pid: u32, side: usize, layout: Layout) -> bool {
    use windows_sys::Win32::Foundation::{BOOL, HWND, LPARAM, RECT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindow, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible, MoveWindow, ShowWindow,
        SystemParametersInfoW, GW_OWNER, SPI_GETWORKAREA, SW_SHOWNOACTIVATE,
    };
    struct Find {
        pid: u32,
        found: HWND,
    }
    unsafe extern "system" fn each(h: HWND, l: LPARAM) -> BOOL {
        // SAFETY: `l` is the &mut Find passed below, alive for the EnumWindows call.
        let f = unsafe { &mut *(l as *mut Find) };
        let mut pid = 0u32;
        let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        // SAFETY: plain queries on a window handle Windows gave us.
        unsafe {
            GetWindowThreadProcessId(h, &mut pid);
            if pid == f.pid && IsWindowVisible(h) != 0 && GetWindow(h, GW_OWNER).is_null() && GetWindowRect(h, &mut r) != 0 && r.right - r.left > 200 {
                f.found = h;
                return 0;
            }
        }
        1
    }
    let mut f = Find { pid, found: std::ptr::null_mut() };
    // SAFETY: the callback only reads windows and writes into `f`.
    unsafe { EnumWindows(Some(each), &mut f as *mut Find as LPARAM) };
    if f.found.is_null() {
        return false;
    }
    let mut wa = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: room for the RECT.
    if unsafe { SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut wa as *mut RECT as *mut _, 0) } == 0 {
        return false;
    }
    let (x, y, w, h) = layout.rect(side, wa.left, wa.top, wa.right - wa.left, wa.bottom - wa.top);
    // SAFETY: moving a window of our own child process.
    unsafe {
        ShowWindow(f.found, SW_SHOWNOACTIVATE);
        MoveWindow(f.found, x, y, w, h, 1) != 0
    }
}

#[cfg(not(windows))]
pub fn place(_: u32, _: usize, _: Layout) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls() {
        let mk = Control::MouseKeyboard.env();
        assert!(mk.contains(&("LARP_CONTROLS".into(), "mnk".into())) && mk.contains(&("REVIVED_PAD".into(), "none".into())));
        let p3 = Control::Controller(3).env();
        assert!(p3.contains(&("LARP_CONTROLS".into(), "pad".into())) && p3.contains(&("REVIVED_PAD".into(), "2".into())));
        assert!(p3.contains(&("LARP_DUALSENSE".into(), "0".into())));
    }

    #[test]
    fn layouts() {
        // A 1920 x 1040 work area at (0, 0).
        assert_eq!(Layout::SideBySide.rect(0, 0, 0, 1920, 1040), (0, 0, 960, 1040));
        assert_eq!(Layout::SideBySide.rect(1, 0, 0, 1920, 1040), (960, 0, 960, 1040));
        assert_eq!(Layout::TopBottom.rect(0, 0, 0, 1920, 1040), (0, 0, 1920, 520));
        assert_eq!(Layout::TopBottom.rect(1, 0, 0, 1920, 1040), (0, 520, 1920, 520));
        // Offset work area (taskbar on the left).
        assert_eq!(Layout::TopBottom.rect(1, 60, 0, 1860, 1080), (60, 540, 1860, 540));
        // Older settings files without the field still load, side by side.
        let s: SplitSettings = serde_json::from_str(r#"{"on":true}"#).unwrap();
        assert_eq!(s.layout, Layout::SideBySide);
    }

    #[test]
    fn settings_check() {
        let mut s = SplitSettings::default();
        assert_eq!(s.name2_or("Choccy"), "Choccy 2");
        assert_eq!(s.problem("Choccy"), None);
        s.control2 = Control::MouseKeyboard;
        assert!(s.problem("Choccy").unwrap().contains("Both games"));
        s.control2 = Control::Controller(2);
        s.name2 = "Choccy".into();
        assert!(s.problem("Choccy").unwrap().contains("different"));
        assert_eq!(SplitSettings { name2: String::new(), ..Default::default() }.name2_or("abcdefghijklmnopqrstuvwx"), "abcdefghijklmnopqrstuv 2");
    }

    #[test]
    fn two_games() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path().join("Larp");
        let session = t.path().join("s");
        let env = vec![
            ("REVIVED_SERVER".to_string(), "127.0.0.1:7777".to_string()),
            ("REVIVED_NAME".to_string(), "old".to_string()),
            ("REVIVED_LOG".to_string(), "x".to_string()),
        ];
        let s = SplitSettings::default();
        let [a, b] = games(&root, Console::SeriesS, &env, "Choccy", &s, &session);
        let get = |d: &Direct, k: &str| d.env.iter().filter(|(e, _)| e == k).map(|(_, v)| v.clone()).collect::<Vec<_>>();
        assert_eq!(get(&a, "REVIVED_NAME"), ["Choccy"]);
        assert_eq!(get(&b, "REVIVED_NAME"), ["Choccy 2"]);
        assert_eq!(get(&a, "REVIVED_SERVER"), get(&b, "REVIVED_SERVER"));
        assert!(get(&a, "REVIVED_LOG")[0].ends_with("client.log") && get(&b, "REVIVED_LOG")[0].ends_with("client-2.log"));
        assert!(get(&b, "REVIVED_CLIENT_STATUS")[0].ends_with("status-2.json"));
        assert_eq!((get(&a, "REVIVED_PAD"), get(&b, "REVIVED_PAD")), (vec!["none".to_string()], vec!["0".to_string()]));
        assert!(get(&a, "REVIVED_IDENTITY").is_empty(), "player 1 keeps the usual identity");
        if std::env::var_os("APPDATA").is_some() {
            assert!(get(&b, "REVIVED_IDENTITY")[0].ends_with("sixm-identity-p2.key"));
        }
        assert_eq!((a.data_dir.clone(), b.data_dir.clone()), (root.join("data"), root.join("data-p2")));
        assert_eq!((a.log_name.as_str(), b.log_name.as_str()), ("play.log", "play-2.log"));
    }

    #[test]
    fn fresh_copy_for_game_2() {
        let t = tempfile::tempdir().unwrap();
        let root = t.path();
        std::fs::create_dir_all(root.join("data").join("7952987A")).unwrap();
        std::fs::write(root.join("data").join("7952987A").join("s"), "1").unwrap();
        std::fs::create_dir_all(data2(root)).unwrap();
        std::fs::write(data2(root).join("stale"), "x").unwrap();
        copy_data(root).unwrap();
        assert!(data2(root).join("7952987A").join("s").is_file());
        assert!(!data2(root).join("stale").exists());
    }

    #[test]
    fn world_from_status() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("status.json");
        assert!(!in_world(&p));
        std::fs::write(&p, r#"{"revived":"0.0.66","phase":"joined","in_world":false}"#).unwrap();
        assert!(!in_world(&p));
        std::fs::write(&p, r#"{"revived":"0.0.66","phase":"joined","in_world":true}"#).unwrap();
        assert!(in_world(&p));
    }
}
