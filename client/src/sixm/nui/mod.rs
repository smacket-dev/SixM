//! SixM v0.5: the browser UI's link between the script runtime (game side, `crates/sixm-nui`) and a real
//! browser. On Windows that's Microsoft Edge WebView2 on a thread of its own ([`win`]); elsewhere there is
//! none, and scripts see the browser as gone (their pages don't open and focus stays with the game).
//!
//! The browser starts the first time the server has a page to show or a script opens an in-world page, so servers
//! without pages cost nothing. It waits until the game runs its frames ([`game_runs`]). `SIXM_NUI=0` turns it off. `SIXM_NUI_DEVTOOLS=1` lets pages open the browser's
//! developer tools (F12).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Instant;

use sixm_lua_client::sixm_nui::surface::{Frame, Surfaces};
use sixm_lua_client::sixm_nui::{Command, Event};

#[cfg(all(test, windows))]
mod browser_test;
#[cfg(windows)]
mod win;

/// A page has the keyboard or cursor and the game's input is turned off: script key mappings don't fire.
pub static BLOCKS_INPUT: AtomicBool = AtomicBool::new(false);

/// The pictures of in-world pages: the browser thread fills them, the overlay draws them.
static SURFACES: Mutex<Surfaces> = Mutex::new(Surfaces::new());

/// The clock [`SURFACES`] runs on.
fn now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn surfaces<R>(f: impl FnOnce(&mut Surfaces, u64) -> R) -> R {
    let mut s = SURFACES.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut s, now_ms())
}

/// The overlay draws surface `id` now: its newest picture. Pages nobody looks at stop drawing.
pub fn look_at(id: u32) -> Option<Arc<Frame>> {
    surfaces(|s, now| s.want(id, now))
}

/// The game side's end of the browser thread.
pub struct Link {
    tx: mpsc::Sender<Command>,
    rx: mpsc::Receiver<Event>,
    wake: Box<dyn Fn() + Send>,
}

impl Link {
    /// Hands commands to the browser, in order.
    pub fn send(&self, cmds: Vec<Command>) {
        if cmds.is_empty() {
            return;
        }
        for c in cmds {
            if self.tx.send(c).is_err() {
                return;
            }
        }
        (self.wake)();
    }

    /// What the browser reported since the last call.
    pub fn events(&self) -> Vec<Event> {
        self.rx.try_iter().collect()
    }
}

impl Drop for Link {
    /// The session is gone: every page closes and the game gets its input back, even if no tick ran after the
    /// scripts' own shutdown.
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Shutdown);
        (self.wake)();
        BLOCKS_INPUT.store(false, Relaxed);
    }
}

/// Frames the game has run its input for. It runs none before it has reserved its memory.
static GAME_FRAMES: AtomicU32 = AtomicU32::new(0);
/// Frames before the browser may start.
const FRAMES_FIRST: u32 = 30;

/// Counts a frame of the game (dedicated.rs calls this from its per-frame hook).
pub(crate) fn game_frame() {
    if GAME_FRAMES.load(Relaxed) < FRAMES_FIRST {
        GAME_FRAMES.fetch_add(1, Relaxed);
    }
}

/// Whether the game is past its start, so the browser can't take memory the game still has to reserve.
pub(crate) fn game_runs() -> bool {
    GAME_FRAMES.load(Relaxed) >= FRAMES_FIRST
}

/// Whether the browser UI may start (`SIXM_NUI=0` turns it off).
pub fn enabled() -> bool {
    !matches!(std::env::var("SIXM_NUI").as_deref().map(str::trim), Ok("0") | Ok("off") | Ok("false"))
}

/// Opens a web page in the player's own browser. Only an address [`sixm_lua_client::sixm_nui::card::web_address`] lets by.
pub fn open_in_browser(url: &str) {
    if !sixm_lua_client::sixm_nui::card::web_address(url) {
        return;
    }
    #[cfg(windows)]
    {
        use windows::core::{w, HSTRING};
        let url = HSTRING::from(url);
        // Starting a program can take a while; the game doesn't wait for it.
        let _ = std::thread::Builder::new().name("sixm-link".into()).spawn(move || {
            // SAFETY: a plain call with strings that outlive it. The address starts with http:// or https://, so Windows
            // hands it to the default browser and to no other program.
            unsafe { windows::Win32::UI::Shell::ShellExecuteW(None, w!("open"), &url, None, None, windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL) };
        });
    }
}

/// Starts the browser thread. `Err` says why there's no browser; the caller tells scripts with
/// [`Event::Gone`].
pub fn start(log: impl Fn(String) + Send + Sync + 'static) -> Result<Link, String> {
    if !enabled() {
        return Err("SIXM_NUI=0 turned it off".into());
    }
    #[cfg(windows)]
    {
        win::start(Box::new(log))
    }
    #[cfg(not(windows))]
    {
        let _ = log;
        Err("there is no browser on this platform".into())
    }
}

/// A link to a browser that runs elsewhere (tests): commands go to `tx`'s receiver, events come from `rx`.
pub fn link(tx: mpsc::Sender<Command>, rx: mpsc::Receiver<Event>) -> Link {
    Link { tx, rx, wake: Box::new(|| {}) }
}

pub(crate) fn set_blocks_input(on: bool) {
    static LETTING_GO: Mutex<Option<LettingGo>> = Mutex::new(None);
    let mut letting_go = LETTING_GO.lock().unwrap_or_else(|e| e.into_inner());
    if on {
        *letting_go = None;
        BLOCKS_INPUT.store(true, Relaxed);
    } else if BLOCKS_INPUT.load(Relaxed) && letting_go.get_or_insert_with(|| LettingGo::new(crate::sixm::input::held_vks())).done(crate::sixm::input::vk_down) {
        *letting_go = None;
        BLOCKS_INPUT.store(false, Relaxed);
    }
}

/// The keys held when a page gives the keyboard back. The game reads whether a key is down, not only that it went down,
/// so the Escape that closed a page would open its pause menu too: the keyboard goes back once they are up.
struct LettingGo {
    held: Vec<i32>,
    since: Instant,
}

/// A key held longer than this is given to the game as it is (walking on while a page closes).
const LET_GO_MS: u128 = 1000;

impl LettingGo {
    fn new(held: Vec<i32>) -> Self {
        Self { held, since: Instant::now() }
    }

    /// Whether the keyboard may go back to the game.
    fn done(&mut self, down: impl Fn(i32) -> bool) -> bool {
        self.held.retain(|vk| down(*vk));
        self.held.is_empty() || self.since.elapsed().as_millis() >= LET_GO_MS
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keyboard_goes_back_once_the_keys_held_then_are_up() {
        let mut g = LettingGo::new(vec![0x1B]);
        assert!(!g.done(|vk| vk == 0x1B));
        // One pressed after that is the game's.
        assert!(g.done(|vk| vk == 0x57));
        assert!(LettingGo::new(vec![]).done(|_| true));
        let mut long = LettingGo { held: vec![0x57], since: Instant::now() - std::time::Duration::from_millis(1100) };
        assert!(long.done(|_| true));
    }
}
