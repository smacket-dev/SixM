//! SixM v0.5: the browser UI's link between the script runtime (game side, `crates/sixm-nui`) and a real
//! browser. On Windows that's Microsoft Edge WebView2 on a thread of its own ([`win`]); elsewhere there is
//! none, and scripts see the browser as gone (their pages don't open and focus stays with the game).
//!
//! The browser starts the first time the server has a page to show or a script opens an in-world page, so servers
//! without pages cost nothing. `SIXM_NUI=0` turns it off. `SIXM_NUI_DEVTOOLS=1` lets pages open the browser's
//! developer tools (F12).

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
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
        set_blocks_input(false);
    }
}

/// Whether the browser UI may start (`SIXM_NUI=0` turns it off).
pub fn enabled() -> bool {
    !matches!(std::env::var("SIXM_NUI").as_deref().map(str::trim), Ok("0") | Ok("off") | Ok("false"))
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
    BLOCKS_INPUT.store(on, Relaxed);
}
