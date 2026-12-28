//! The browser UI on Windows: Microsoft Edge WebView2 (the Evergreen runtime that ships with Windows 11 and
//! nearly all Windows 10 PCs; SixM doesn't bundle it). See docs/sixm/nui.md and LEGAL.md.
//!
//! One thread, `sixm-nui`, owns every WebView2 object (they are single-threaded COM objects). It runs a
//! message loop; the game side posts [`Command`]s through a channel and wakes it with `WM_APP` on a
//! message-only window, and gets [`Event`]s back through another channel.
//!
//! - **One window per page.** Each view is a borderless popup owned by the game's window (so it stays just
//!   above it and hides with it), covering the game's client area, with its own WebView2 controller. Pages of
//!   different resources share the browser process but never an origin, a window or a request handler.
//! - **See-through and click-through.** The popup has no redirection bitmap and the WebView's background is
//!   transparent, so only what the page draws covers the game. While the page has neither focus nor cursor
//!   the popup is layered and `WS_EX_TRANSPARENT` with `WS_EX_NOACTIVATE`: clicks and keys stay with the game.
//! - **Focus.** With `SetNuiFocus(true, ...)` (and no `SetNuiFocusKeepInput`) the page's popup becomes the
//!   foreground window, so the keyboard goes to the page instead of the game; with a cursor, the mouse is
//!   unclipped and the cursor shown over the page. When focus goes (the script lets go, the page fails, its
//!   resource stops, the session ends), the game's window is made foreground again and the cursor is left as
//!   the game wants it.
//! - **Requests.** Every request a page makes passes [`route`]: its own files are answered from the asset cache
//!   on this thread, its own callbacks are held (a WebView2 deferral) until its script answers, other
//!   resources' files and callbacks, this computer and the local network are refused, and the rest goes out as
//!   usual (a page's or frame's own address once its name is looked up).
//! - **Hardening.** No pop-up windows, downloads, permission prompts (camera, microphone, location...),
//!   script dialogs, context menus, zoom or status bar; navigation away from a file page's own origin is
//!   cancelled; SmartScreen reputation checks are off (the pages are the server's own files, and this keeps
//!   page addresses from being sent to Microsoft). Developer tools only with `SIXM_NUI_DEVTOOLS=1`.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::result::Result;
use std::sync::{mpsc, Arc};

use sixm_lua_client::sixm_nui::route::{self, route, Request, Route, Snapshot, MAX_CALLBACK_BODY};
use sixm_lua_client::sixm_nui::{card, Command, Event, FocusState, Response, ViewId};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::*;
use windows::core::{Interface, BOOL, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Com::{CoInitializeEx, IStream, COINIT_APARTMENTTHREADED, STREAM_SEEK_SET};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Largest file a page may load (pictures, fonts, sounds).
const MAX_FILE: u64 = 64 * 1024 * 1024;
/// How often in-world pages are looked at for a new picture.
const CAPTURE_TIMER: usize = 2;
const CAPTURE_MS: u32 = 16;
const VIEW_CLASS: PCWSTR = windows::core::w!("SixMNuiView");
const WAKE_CLASS: PCWSTR = windows::core::w!("SixMNuiWake");
/// The overlay's class (client/src/overlay/win.rs): never mistaken for the game's window.
const OVERLAY_CLASS: &str = "ReVIvedOverlay";
const FOLLOW_TIMER: usize = 1;
/// Runs while a page's keys are still held after it gave the keyboard back.
const GIVE_BACK_TIMER: usize = 3;
/// To the wake window: a name was looked up ([`Check`]).
const WM_CHECKED: u32 = WM_APP + 1;
/// Names looked up at once. More page openings than that are refused.
const MAX_CHECKS: usize = 16;
/// The browser's own guard for what we don't see (WebSockets, WebRTC, and names that lead to another address by the
/// time it connects): pages from the web need a permission to reach private addresses, and every permission is denied
/// (`hook`). Off in WebView2 unless asked for.
const BROWSER_ARGS: &str = "--autoplay-policy=no-user-gesture-required --enable-features=msWebViewAllowLocalNetworkAccessChecks,LocalNetworkAccessChecks,LocalNetworkAccessChecksWebSockets,LocalNetworkAccessChecksWebTransport,LocalNetworkAccessChecksWebRTC";

#[path = "offscreen.rs"]
mod offscreen;
#[cfg(test)]
pub(super) use offscreen::LOSE;

/// Tests run this in every page, also those from the web.
#[cfg(test)]
pub(super) static PROBE: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

type Log = Box<dyn Fn(String) + Send + Sync>;

/// Starts the `sixm-nui` thread and waits until it can take commands (or says why it can't).
pub fn start(log: Log) -> Result<super::Link, String> {
    let (cmd_tx, cmd_rx) = mpsc::channel::<Command>();
    let (ev_tx, ev_rx) = mpsc::channel::<Event>();
    let (ready_tx, ready_rx) = mpsc::channel::<Result<isize, String>>();
    std::thread::Builder::new()
        .name("sixm-nui".into())
        .spawn(move || run(cmd_rx, ev_tx, ready_tx, log))
        .map_err(|e| format!("can't start the browser thread: {e}"))?;
    let wake = ready_rx.recv().map_err(|_| "the browser thread stopped while starting".to_string())??;
    Ok(super::Link {
        tx: cmd_tx,
        rx: ev_rx,
        wake: Box::new(move || {
            // SAFETY: posting a message to our own message-only window; a stale handle just fails.
            let _ = unsafe { PostMessageW(Some(HWND(wake as *mut _)), WM_APP, WPARAM(0), LPARAM(0)) };
        }),
    })
}

struct View {
    hwnd: HWND,
    controller: ICoreWebView2Controller,
    webview: ICoreWebView2,
    /// Interactive now (not click-through).
    interactive: bool,
    /// An in-world page: no window to show, its pictures are captured (offscreen.rs).
    offscreen: Option<offscreen::Offscreen>,
}

struct Pending {
    view: ViewId,
    args: ICoreWebView2WebResourceRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
    /// The page's origin, if it may read the answer.
    origin: Option<String>,
}

/// A page or frame that is about to open an address on the web, while its name is looked up.
struct Check {
    view: ViewId,
    host: String,
    args: ICoreWebView2WebResourceRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
}

struct State {
    env: Option<ICoreWebView2Environment>,
    snap: Arc<Snapshot>,
    views: HashMap<ViewId, View>,
    /// Views waiting for the game's window to exist.
    waiting: Vec<(ViewId, String, String)>,
    pending: HashMap<u64, Pending>,
    checks: HashMap<u64, Check>,
    /// Look-ups that finished: the check and whether the name leads to a private address.
    checked: (mpsc::Sender<(u64, bool)>, mpsc::Receiver<(u64, bool)>),
    next_request: u64,
    focus: FocusState,
    cursor_shown: bool,
    /// The player's console was up when a page last asked for the keyboard or cursor: it comes to the front, with the
    /// keyboard if it asked for that, once the console closes.
    after_console: bool,
    /// The game gets the keyboard once these keys are up.
    letting_go: Option<super::LettingGo>,
    game: Option<HWND>,
    rect: RECT,
    events: mpsc::Sender<Event>,
    log: Log,
    devtools: bool,
    /// This thread's own message window, and what in-world pages share (made for the first one).
    wake: HWND,
    graphics: Option<offscreen::Graphics>,
    /// Declared after `graphics`, so its compositor goes first.
    queue: Option<windows::System::DispatcherQueueController>,
}

type Shared = Rc<RefCell<State>>;

thread_local! {
    static STATE: RefCell<Option<(Shared, mpsc::Receiver<Command>)>> = const { RefCell::new(None) };
    /// Commands are being carried out. WebView2's calls run the message loop while they wait, so a wake can
    /// arrive in the middle of one: its commands stay in the channel until this one is done, in order.
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

fn wide(s: &str) -> HSTRING {
    HSTRING::from(s)
}

fn run(cmds: mpsc::Receiver<Command>, events: mpsc::Sender<Event>, ready: mpsc::Sender<Result<isize, String>>, log: Log) {
    // SAFETY: once, on this new thread, before any COM object exists. WebView2 needs a single-threaded apartment.
    if let Err(e) = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok() {
        let _ = ready.send(Err(format!("COM: {e}")));
        return;
    }
    // SAFETY: registering our own classes with our own window procedure; a second registration just fails.
    let wake = unsafe {
        let instance = GetModuleHandleW(None).unwrap_or_default();
        let wc = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(wake_proc), hInstance: instance.into(), lpszClassName: WAKE_CLASS, ..Default::default() };
        RegisterClassExW(&wc);
        let vc = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(view_proc), hInstance: instance.into(), lpszClassName: VIEW_CLASS, hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(), ..Default::default() };
        RegisterClassExW(&vc);
        CreateWindowExW(Default::default(), WAKE_CLASS, PCWSTR::null(), Default::default(), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(instance.into()), None)
    };
    let wake = match wake {
        Ok(h) => h,
        Err(e) => {
            let _ = ready.send(Err(format!("can't make the browser's message window: {e}")));
            return;
        }
    };
    let devtools = std::env::var("SIXM_NUI_DEVTOOLS").is_ok_and(|v| v.trim() == "1");
    let state: Shared = Rc::new(RefCell::new(State {
        env: None,
        snap: Arc::new(Snapshot::default()),
        views: HashMap::new(),
        waiting: Vec::new(),
        pending: HashMap::new(),
        checks: HashMap::new(),
        checked: mpsc::channel(),
        next_request: 1,
        focus: FocusState::default(),
        cursor_shown: false,
        after_console: false,
        letting_go: None,
        game: None,
        rect: RECT::default(),
        events,
        log,
        devtools,
        wake,
        graphics: None,
        queue: None,
    }));
    STATE.with(|s| *s.borrow_mut() = Some((state.clone(), cmds)));
    let _ = ready.send(Ok(wake.0 as isize));

    BUSY.set(true); // commands wait for the browser
    match environment() {
        Ok(env) => {
            let mut s = state.borrow_mut();
            (s.log)(format!("nui: browser ready ({})", runtime_version().unwrap_or_else(|| "WebView2".into())));
            s.env = Some(env);
        }
        Err(why) => {
            let s = state.borrow();
            let _ = s.events.send(Event::Gone(why));
        }
    }
    BUSY.set(false);
    drain();
    // SAFETY: a timer on our own message window.
    unsafe { SetTimer(Some(wake), FOLLOW_TIMER, 250, None) };
    let mut msg = MSG::default();
    // SAFETY: the standard message loop of this thread.
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn runtime_version() -> Option<String> {
    let mut v = PWSTR::null();
    // SAFETY: asks the loader for the installed runtime's version; it allocates `v`, which CoTaskMemPWSTR frees.
    unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut v) }.ok()?;
    let s = CoTaskMemPWSTR::from(v).to_string();
    (!s.is_empty()).then(|| format!("WebView2 {s}"))
}

fn environment() -> Result<ICoreWebView2Environment, String> {
    if runtime_version().is_none() {
        return Err("the Microsoft Edge WebView2 Runtime isn't installed (Windows 11 has it; on Windows 10 install it from Microsoft)".into());
    }
    let folder = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("SixM")
        .join("nui-profile");
    let _ = std::fs::create_dir_all(&folder);
    let folder = wide(&folder.to_string_lossy());
    let options = CoreWebView2EnvironmentOptions::default();
    // SAFETY: setting a string option before the options object is handed to WebView2.
    unsafe { options.set_additional_browser_arguments(BROWSER_ARGS.into()) };
    let options: ICoreWebView2EnvironmentOptions = options.into();
    let (tx, rx) = mpsc::channel();
    CreateCoreWebView2EnvironmentCompletedHandler::wait_for_async_operation(
        Box::new(move |handler| {
            // SAFETY: WebView2's documented entry point, with our own profile folder and options.
            unsafe { CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &folder, &options, &handler) }.map_err(webview2_com::Error::WindowsError)
        }),
        Box::new(move |hr, env| {
            hr?;
            let _ = tx.send(env);
            Ok(())
        }),
    )
    .map_err(|e| format!("WebView2 didn't start: {e}"))?;
    rx.recv().ok().flatten().ok_or_else(|| "WebView2 didn't start".to_string())
}

extern "system" fn wake_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_APP => {
            drain();
            LRESULT(0)
        }
        WM_CHECKED => {
            checked();
            LRESULT(0)
        }
        WM_TIMER if w.0 == FOLLOW_TIMER => {
            follow();
            LRESULT(0)
        }
        WM_TIMER if w.0 == GIVE_BACK_TIMER => {
            if let Some(st) = shared() {
                give_back(&mut st.borrow_mut());
            }
            LRESULT(0)
        }
        WM_TIMER if w.0 == CAPTURE_TIMER => {
            if !BUSY.get() {
                offscreen::capture();
            }
            LRESULT(0)
        }
        // SAFETY: the default handler for our own window.
        _ => unsafe { DefWindowProcW(h, msg, w, l) },
    }
}

extern "system" fn view_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        // A page window never closes by itself (Alt+F4 goes to the game's own handling).
        WM_CLOSE => LRESULT(0),
        WM_SETFOCUS => {
            // Keys go into the page, not the empty popup.
            with_state(|s| {
                if let Some(v) = s.views.values().find(|v| v.hwnd == h) {
                    // SAFETY: a live controller of this thread.
                    let _ = unsafe { v.controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) };
                }
            });
            LRESULT(0)
        }
        // SAFETY: the default handler for our own window.
        _ => unsafe { DefWindowProcW(h, msg, w, l) },
    }
}

fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    let shared = STATE.with(|s| s.borrow().as_ref().map(|(st, _)| st.clone()))?;
    // A WebView2 call can dispatch messages and land here again; skip rather than borrow twice.
    let mut s = shared.try_borrow_mut().ok()?;
    Some(f(&mut s))
}

fn shared() -> Option<Shared> {
    STATE.with(|s| s.borrow().as_ref().map(|(st, _)| st.clone()))
}

fn drain() {
    if BUSY.replace(true) {
        return;
    }
    while drain_once() {}
    BUSY.set(false);
}

/// Carries out the commands that are waiting. False once there are none.
fn drain_once() -> bool {
    let (cmds, gone): (Vec<Command>, bool) = STATE.with(|s| {
        let s = s.borrow();
        let Some((_, rx)) = s.as_ref() else { return (Vec::new(), true) };
        let mut cmds = Vec::new();
        loop {
            match rx.try_recv() {
                Ok(c) => cmds.push(c),
                Err(mpsc::TryRecvError::Empty) => break (cmds, false),
                Err(mpsc::TryRecvError::Disconnected) => break (cmds, true),
            }
        }
    });
    let more = !cmds.is_empty();
    drain_cmds(cmds);
    if gone {
        // The session dropped its end: every page is closed by now; end this thread.
        // SAFETY: ends this thread's own message loop.
        unsafe { PostQuitMessage(0) };
        return false;
    }
    more
}

fn drain_cmds(cmds: Vec<Command>) {
    let Some(st) = shared() else { return };
    for c in cmds {
        match c {
            Command::Snapshot(snap) => st.borrow_mut().snap = snap,
            Command::Open { view, url, init_script, size: None } => open(&st, view, url, init_script),
            Command::Open { view, url, init_script, size: Some(size) } => offscreen::open(&st, view, &url, &init_script, size),
            Command::Mouse { view, input } => offscreen::mouse(&st, &view, input),
            Command::Close { view } => close(&st, &view),
            Command::Post { view, json } => {
                let s = st.borrow();
                if let Some(v) = s.views.get(&view) {
                    // SAFETY: a live webview of this thread; WebView2 copies the string.
                    if let Err(e) = unsafe { v.webview.PostWebMessageAsJson(&wide(&json)) } {
                        (s.log)(format!("nui: [{}] message not delivered: {e}", view.resource));
                    }
                }
            }
            Command::Focus(f) => focus(&st, f),
            Command::Respond { request, response } => respond(&st, request, response),
            Command::Shutdown => {
                let ids: Vec<ViewId> = st.borrow().views.keys().cloned().collect();
                for id in ids {
                    close(&st, &id);
                }
                st.borrow_mut().waiting.clear();
            }
        }
    }
}

/// The game's main window: the largest visible, unowned window of this process that isn't ours.
fn find_game() -> Option<HWND> {
    struct Find {
        pid: u32,
        best: Option<HWND>,
        area: i64,
    }
    extern "system" fn cb(h: HWND, l: LPARAM) -> BOOL {
        // SAFETY: `l` is the `Find` passed to EnumWindows below, alive for the whole call.
        let f = unsafe { &mut *(l.0 as *mut Find) };
        let mut pid = 0;
        // SAFETY: plain queries on a window handle EnumWindows gave us.
        unsafe {
            GetWindowThreadProcessId(h, Some(&mut pid));
            if pid != f.pid || !IsWindowVisible(h).as_bool() || GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid()) {
                return true.into();
            }
            let mut cls = [0u16; 64];
            let n = GetClassNameW(h, &mut cls) as usize;
            let name = String::from_utf16_lossy(&cls[..n]);
            if name == OVERLAY_CLASS || name == "SixMNuiView" {
                return true.into();
            }
            let mut r = RECT::default();
            let _ = GetClientRect(h, &mut r);
            let area = i64::from(r.right - r.left) * i64::from(r.bottom - r.top);
            if area > f.area {
                f.area = area;
                f.best = Some(h);
            }
        }
        true.into()
    }
    // SAFETY: our own process id.
    let mut f = Find { pid: unsafe { GetCurrentProcessId() }, best: None, area: 0 };
    // SAFETY: the callback only reads window properties and writes `f`, which outlives the call.
    let _ = unsafe { EnumWindows(Some(cb), LPARAM(&mut f as *mut Find as isize)) };
    f.best
}

/// The game window's client area on screen.
fn game_rect(game: HWND) -> Option<RECT> {
    let mut r = RECT::default();
    let mut p = POINT::default();
    // SAFETY: queries on a window handle; a destroyed one fails and we return None.
    unsafe {
        GetClientRect(game, &mut r).ok()?;
        if !ClientToScreen(game, &mut p).as_bool() {
            return None;
        }
    }
    Some(RECT { left: p.x, top: p.y, right: p.x + r.right, bottom: p.y + r.bottom })
}

/// Every 250 ms: keep the pages over the game's client area, hidden while the game is minimised or another
/// program is in front, and open pages that were waiting for the game's window.
fn follow() {
    if BUSY.get() {
        return;
    }
    let Some(st) = shared() else { return };
    let game = st.borrow().game.filter(|g| unsafe { IsWindow(Some(*g)) }.as_bool()).or_else(find_game);
    st.borrow_mut().game = game;
    let Some(game) = game else { return };
    if st.borrow().after_console && !crate::overlay::console::open() {
        let f = st.borrow().focus.clone();
        focus(&st, f);
    }
    let waiting = std::mem::take(&mut st.borrow_mut().waiting);
    if !waiting.is_empty() {
        BUSY.set(true);
        for (view, url, script) in waiting {
            open(&st, view, url, script);
        }
        BUSY.set(false);
        drain();
    }
    let Some(rect) = game_rect(game) else { return };
    // SAFETY: plain window queries.
    let (minimised, ours_in_front) = unsafe {
        let fg = GetForegroundWindow();
        let mut pid = 0;
        GetWindowThreadProcessId(fg, Some(&mut pid));
        (IsIconic(game).as_bool(), pid == GetCurrentProcessId())
    };
    let show = !minimised && ours_in_front;
    let mut s = st.borrow_mut();
    let moved = s.rect != rect;
    s.rect = rect;
    for v in s.views.values().filter(|v| v.offscreen.is_none()) {
        // SAFETY: our own popup windows and their controllers, on their thread.
        unsafe {
            if moved {
                let _ = SetWindowPos(v.hwnd, None, rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, SWP_NOACTIVATE | SWP_NOZORDER);
                let _ = v.controller.SetBounds(RECT { left: 0, top: 0, right: rect.right - rect.left, bottom: rect.bottom - rect.top });
            }
            let visible = IsWindowVisible(v.hwnd).as_bool();
            if show && !visible {
                let _ = ShowWindow(v.hwnd, SW_SHOWNOACTIVATE);
            } else if !show && visible {
                let _ = ShowWindow(v.hwnd, SW_HIDE);
            }
        }
    }
}

fn send(st: &Shared, ev: Event) {
    let _ = st.borrow().events.send(ev);
}

fn open(st: &Shared, view: ViewId, url: String, init_script: String) {
    if st.borrow().views.contains_key(&view) {
        return;
    }
    let (env, game, devtools) = {
        let mut s = st.borrow_mut();
        if s.game.is_none() {
            s.game = find_game();
        }
        let Some(env) = s.env.clone() else {
            drop(s);
            send(st, Event::Failed { view, why: "the browser isn't running".into() });
            return;
        };
        let Some(game) = s.game else {
            s.waiting.retain(|(v, ..)| *v != view);
            s.waiting.push((view, url, init_script));
            return;
        };
        (env, game, s.devtools)
    };
    match make_view(&env, game, &view, &url, &init_script, devtools) {
        Ok(v) => {
            st.borrow_mut().views.insert(view, v);
        }
        Err(e) => send(st, Event::Failed { view, why: format!("couldn't open the page: {e}") }),
    }
}

fn ex_style(interactive: bool, keyboard: bool) -> WINDOW_EX_STYLE {
    let mut s = WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP | WS_EX_LAYERED;
    if !interactive {
        s |= WS_EX_TRANSPARENT;
    }
    if !keyboard {
        s |= WS_EX_NOACTIVATE;
    }
    s
}

fn make_view(env: &ICoreWebView2Environment, game: HWND, view: &ViewId, url: &str, init_script: &str, devtools: bool) -> windows::core::Result<View> {
    let rect = game_rect(game).unwrap_or_default();
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    // SAFETY: a popup of our own class, owned by the game's window.
    let hwnd = unsafe {
        let instance = GetModuleHandleW(None)?;
        let hwnd = CreateWindowExW(ex_style(false, false), VIEW_CLASS, &wide(&format!("SixM UI {view}")), WS_POPUP, rect.left, rect.top, w, h, Some(game), None, Some(instance.into()), None)?;
        let _ = SetLayeredWindowAttributes(hwnd, windows::Win32::Foundation::COLORREF(0), 255, LWA_ALPHA);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        hwnd
    };
    let made = (|| -> windows::core::Result<View> {
        let (tx, rx) = mpsc::channel();
        let env2 = env.clone();
        CreateCoreWebView2ControllerCompletedHandler::wait_for_async_operation(
            // SAFETY: WebView2's documented call, hosting the view in our popup.
            Box::new(move |handler| unsafe { env2.CreateCoreWebView2Controller(hwnd, &handler) }.map_err(webview2_com::Error::WindowsError)),
            Box::new(move |hr, c| {
                hr?;
                let _ = tx.send(c);
                Ok(())
            }),
        )
        .map_err(to_win)?;
        let controller = rx.recv().ok().flatten().ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_POINTER))?;
        // SAFETY: calls on the controller and webview we were just given, on their thread.
        unsafe {
            if let Ok(c2) = controller.cast::<ICoreWebView2Controller2>() {
                c2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 0, R: 0, G: 0, B: 0 })?;
            }
            controller.SetBounds(RECT { left: 0, top: 0, right: w, bottom: h })?;
            controller.SetIsVisible(true)?;
        }
        let webview = set_up(&controller, view, url, init_script, devtools)?;
        Ok(View { hwnd, controller, webview, interactive: false, offscreen: None })
    })();
    if made.is_err() {
        // SAFETY: our own popup.
        let _ = unsafe { DestroyWindow(hwnd) };
    }
    made
}

/// What every page gets, on the game's screen or in its world: settings, the init script, our handlers and its
/// address.
fn set_up(controller: &ICoreWebView2Controller, view: &ViewId, url: &str, init_script: &str, devtools: bool) -> windows::core::Result<ICoreWebView2> {
    // SAFETY: calls on a live controller and its webview, on their thread.
    unsafe {
        let webview = controller.CoreWebView2()?;
        let settings = webview.Settings()?;
        settings.SetAreDevToolsEnabled(devtools)?;
        settings.SetAreDefaultContextMenusEnabled(devtools)?;
        settings.SetAreDefaultScriptDialogsEnabled(false)?;
        settings.SetIsStatusBarEnabled(false)?;
        settings.SetIsZoomControlEnabled(false)?;
        if let Ok(s3) = settings.cast::<ICoreWebView2Settings3>() {
            let _ = s3.SetAreBrowserAcceleratorKeysEnabled(devtools);
        }
        if let Ok(s8) = settings.cast::<ICoreWebView2Settings8>() {
            let _ = s8.SetIsReputationCheckingRequired(false);
        }
        add_script(&webview, init_script)?;
        #[cfg(test)]
        {
            let probe = PROBE.lock().unwrap().clone();
            if !probe.is_empty() {
                add_script(&webview, &probe)?;
            }
        }
        webview.AddWebResourceRequestedFilter(&wide("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
        hook(&webview, view, url)?;
        webview.Navigate(&wide(url))?;
        Ok(webview)
    }
}

fn to_win(e: webview2_com::Error) -> windows::core::Error {
    match e {
        webview2_com::Error::WindowsError(e) => e,
        _ => windows::core::Error::from(windows::Win32::Foundation::E_FAIL),
    }
}

fn add_script(webview: &ICoreWebView2, script: &str) -> windows::core::Result<()> {
    let (tx, rx) = mpsc::channel();
    let wv = webview.clone();
    let script = wide(script);
    AddScriptToExecuteOnDocumentCreatedCompletedHandler::wait_for_async_operation(
        // SAFETY: WebView2's documented call; it copies the script.
        Box::new(move |handler| unsafe { wv.AddScriptToExecuteOnDocumentCreated(&script, &handler) }.map_err(webview2_com::Error::WindowsError)),
        Box::new(move |hr, _id| {
            let _ = tx.send(hr);
            Ok(())
        }),
    )
    .map_err(to_win)?;
    rx.recv().unwrap_or(Ok(()))
}

/// The page's own origin, for file pages (navigation elsewhere is cancelled).
fn file_origins(view: &ViewId, url: &str) -> Option<[String; 2]> {
    if view.resource == card::VIEW {
        return Some([card::URL.into(), card::URL.into()]);
    }
    let o = route::origin(&view.resource)?;
    url.starts_with(&o).then(|| [o, format!("https://{}{}/", route::COMPAT_HOST_PREFIX, view.resource.to_ascii_lowercase())])
}

fn hook(webview: &ICoreWebView2, view: &ViewId, url: &str) -> windows::core::Result<()> {
    let mut token = 0i64;
    // SAFETY (whole function): registering handlers on a live webview of this thread. The handlers run on this
    // thread from its message loop, and reach the shared state only through `with_state`/`shared`.
    unsafe {
        let v = view.clone();
        // The newest navigation, and the last one we stopped (below). Only the newest one's end counts: a page
        // that goes on to another address while it loads ends the first one as failed.
        let newest = Rc::new(Cell::new(0u64));
        let stopped = Rc::new(Cell::new(0u64));
        let (last, ours) = (newest.clone(), stopped.clone());
        webview.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut ok = BOOL(0);
                args.IsSuccess(&mut ok)?;
                let ev = if ok.as_bool() {
                    Event::Loaded(v.clone())
                } else {
                    let mut status = COREWEBVIEW2_WEB_ERROR_STATUS(0);
                    let _ = args.WebErrorStatus(&mut status);
                    let mut id = 0;
                    args.NavigationId(&mut id)?;
                    if id != last.get() || id == ours.get() {
                        return Ok(());
                    }
                    Event::Failed { view: v.clone(), why: format!("the page didn't load (WebView2 error {})", status.0) }
                };
                if let Some(st) = shared() {
                    send(&st, ev);
                }
                Ok(())
            })),
            &mut token,
        )?;
        let allowed = file_origins(view, url);
        webview.add_NavigationStarting(
            &NavigationStartingEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut id = 0;
                args.NavigationId(&mut id)?;
                let before = newest.replace(id);
                let Some(allowed) = allowed.as_ref() else { return Ok(()) };
                let mut uri = PWSTR::null();
                args.Uri(&mut uri)?;
                let uri = CoTaskMemPWSTR::from(uri).to_string().to_ascii_lowercase();
                if !allowed.iter().any(|o| uri.starts_with(o.as_str())) {
                    args.SetCancel(true)?;
                    stopped.set(id);
                    newest.set(before);
                }
                Ok(())
            })),
            &mut token,
        )?;
        webview.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args {
                    args.SetHandled(true)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        webview.add_PermissionRequested(
            &PermissionRequestedEventHandler::create(Box::new(|_, args| {
                if let Some(args) = args {
                    args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                }
                Ok(())
            })),
            &mut token,
        )?;
        if let Ok(w4) = webview.cast::<ICoreWebView2_4>() {
            w4.add_DownloadStarting(
                &DownloadStartingEventHandler::create(Box::new(|_, args| {
                    if let Some(args) = args {
                        args.SetCancel(true)?;
                    }
                    Ok(())
                })),
                &mut token,
            )?;
        }
        let v = view.clone();
        webview.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND(0);
                args.ProcessFailedKind(&mut kind)?;
                let ev = if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED {
                    Event::Gone("the browser process exited".into())
                } else {
                    Event::Failed { view: v.clone(), why: format!("the page's process failed (kind {})", kind.0) }
                };
                if let Some(st) = shared() {
                    if matches!(ev, Event::Gone(_)) {
                        let ids: Vec<ViewId> = st.borrow().views.keys().cloned().collect();
                        for id in ids {
                            close(&st, &id);
                        }
                        st.borrow_mut().env = None;
                    } else {
                        close(&st, &v);
                    }
                    send(&st, ev);
                }
                Ok(())
            })),
            &mut token,
        )?;
        let v = view.clone();
        webview.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    if let Some(st) = shared() {
                        on_request(&st, &v, args);
                    }
                }
                Ok(())
            })),
            &mut token,
        )?;
    }
    Ok(())
}

fn header(req: &ICoreWebView2WebResourceRequest, name: &str) -> Option<String> {
    // SAFETY: reading a header of a live request; WebView2 allocates the string, CoTaskMemPWSTR frees it.
    unsafe {
        let headers = req.Headers().ok()?;
        let mut v = PWSTR::null();
        headers.GetHeader(&wide(name), &mut v).ok()?;
        Some(CoTaskMemPWSTR::from(v).to_string())
    }
}

/// Reads at most `max + 1` bytes of a request body.
fn read_body(stream: Option<IStream>, max: usize) -> Vec<u8> {
    let Some(stream) = stream else { return Vec::new() };
    let mut out = Vec::new();
    let mut buf = vec![0u8; 64 * 1024];
    // SAFETY: reading a stream WebView2 gave us into our own buffer.
    unsafe {
        let _ = stream.Seek(0, STREAM_SEEK_SET, None);
        loop {
            let mut n = 0u32;
            if stream.Read(buf.as_mut_ptr().cast(), buf.len() as u32, Some(&mut n)).is_err() || n == 0 {
                break;
            }
            out.extend_from_slice(&buf[..n as usize]);
            if out.len() > max {
                break;
            }
        }
    }
    out
}

/// Answer headers. Only the resource's own origin may read the answer from another host name.
fn cors(origin: Option<&str>, content_type: &str) -> String {
    let allow = origin.map(|o| format!("\r\nAccess-Control-Allow-Origin: {o}\r\nAccess-Control-Allow-Methods: GET, POST, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type")).unwrap_or_default();
    format!("Content-Type: {content_type}\r\nCache-Control: no-store{allow}")
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        204 => "No Content",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Content Too Large",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Error",
    }
}

fn answer(env: &ICoreWebView2Environment, args: &ICoreWebView2WebResourceRequestedEventArgs, status: u16, headers: &str, body: &[u8]) {
    // SAFETY: a memory stream over a copy of `body`, handed to WebView2 with the response.
    unsafe {
        let stream = SHCreateMemStream(Some(body));
        if let Ok(resp) = env.CreateWebResourceResponse(stream.as_ref(), i32::from(status), &wide(reason(status)), &wide(headers)) {
            let _ = args.SetResponse(&resp);
        }
    }
}

fn on_request(st: &Shared, view: &ViewId, args: ICoreWebView2WebResourceRequestedEventArgs) {
    // SAFETY: reading the request of a live event, on its thread.
    let Ok(req) = (unsafe { args.Request() }) else { return };
    let (uri, method) = unsafe {
        let mut u = PWSTR::null();
        let mut m = PWSTR::null();
        let _ = req.Uri(&mut u);
        let _ = req.Method(&mut m);
        (CoTaskMemPWSTR::from(u).to_string(), CoTaskMemPWSTR::from(m).to_string())
    };
    let (snap, env) = {
        let s = st.borrow();
        let Some(env) = s.env.clone() else { return };
        (s.snap.clone(), env)
    };
    let from = header(&req, "Origin").filter(|o| !o.is_empty());
    let own = from.clone().filter(|o| route::own_origin(&snap, &view.resource, o));
    let origin = own.as_deref();
    match route(&snap, &view.resource, &Request { method, url: uri.clone(), origin: from }) {
        Route::Pass => {
            let mut context = COREWEBVIEW2_WEB_RESOURCE_CONTEXT(0);
            // SAFETY: a query on the live event.
            let page = unsafe { args.ResourceContext(&mut context) }.is_ok() && context == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT;
            if let Some(host) = route::name_to_check(&uri).filter(|_| page) {
                check(st, &env, view, host, args);
            }
        }
        Route::File { path, mime, head } => {
            let body = match std::fs::metadata(&path) {
                Ok(m) if m.len() > MAX_FILE => return answer(&env, &args, 413, &cors(origin, "text/plain"), b"file too large"),
                Ok(_) if head => Ok(Vec::new()),
                Ok(_) => std::fs::read(&path),
                Err(e) => Err(e),
            };
            match body {
                Ok(b) => answer(&env, &args, 200, &cors(origin, mime), &b),
                Err(_) => answer(&env, &args, 404, &cors(origin, "text/plain"), b"not in the cache"),
            }
        }
        Route::Page { html } => answer(&env, &args, 200, &cors(origin, "text/html; charset=utf-8"), html.as_bytes()),
        Route::Preflight => answer(&env, &args, 204, &cors(origin, "text/plain"), b""),
        Route::Refuse { status, why } => {
            let s = st.borrow();
            (s.log)(format!("nui: [{}] refused a request: {why}", view.resource));
            drop(s);
            answer(&env, &args, status, &cors(origin, "text/plain; charset=utf-8"), why.as_bytes());
        }
        Route::Callback { name } => {
            // SAFETY: reading the body stream of the live request.
            let body = read_body(unsafe { req.Content() }.ok(), MAX_CALLBACK_BODY);
            if body.len() > MAX_CALLBACK_BODY {
                return answer(&env, &args, 413, &cors(origin, "text/plain"), b"callback body too large");
            }
            // SAFETY: a deferral keeps the request open until `respond` completes it.
            let Ok(deferral) = (unsafe { args.GetDeferral() }) else { return };
            let mut s = st.borrow_mut();
            let request = s.next_request;
            s.next_request += 1;
            s.pending.insert(request, Pending { view: view.clone(), args, deferral, origin: own });
            let _ = s.events.send(Event::Callback { request, view: view.clone(), name, body });
        }
    }
}

/// Holds a page's or frame's opening until its host's name is looked up: the browser's own guard is about what
/// a page asks for, not about where it goes itself.
fn check(st: &Shared, env: &ICoreWebView2Environment, view: &ViewId, host: String, args: ICoreWebView2WebResourceRequestedEventArgs) {
    if st.borrow().checks.len() >= MAX_CHECKS {
        return answer(env, &args, 429, &cors(None, "text/plain"), b"too many pages are opening");
    }
    // SAFETY: a deferral keeps the request open until `finish_check` completes it.
    let Ok(deferral) = (unsafe { args.GetDeferral() }) else { return };
    let mut s = st.borrow_mut();
    let id = s.next_request;
    s.next_request += 1;
    let (done, wake) = (s.checked.0.clone(), s.wake.0 as isize);
    s.checks.insert(id, Check { view: view.clone(), host: host.clone(), args, deferral });
    drop(s);
    let started = std::thread::Builder::new().name("sixm-nui-name".into()).spawn(move || {
        use std::net::ToSocketAddrs;
        // A name that can't be looked up here (a proxy may do it) is left to the browser.
        let private = (host.as_str(), 443).to_socket_addrs().is_ok_and(|mut all| all.any(|a| route::inside(a.ip())));
        let _ = done.send((id, private));
        // SAFETY: posting a message to our own message-only window; a stale handle just fails.
        let _ = unsafe { PostMessageW(Some(HWND(wake as *mut _)), WM_CHECKED, WPARAM(0), LPARAM(0)) };
    });
    if started.is_err() {
        finish_check(st, id, Some("the address couldn't be checked"));
    }
}

fn checked() {
    let Some(st) = shared() else { return };
    let done: Vec<(u64, bool)> = st.borrow().checked.1.try_iter().collect();
    for (id, private) in done {
        finish_check(&st, id, private.then_some(route::PRIVATE));
    }
}

/// Lets a held page go on, or refuses it. Nothing if it is over already.
fn finish_check(st: &Shared, id: u64, refuse: Option<&str>) {
    let (c, env) = {
        let mut s = st.borrow_mut();
        let Some(c) = s.checks.remove(&id) else { return };
        if let Some(why) = refuse {
            (s.log)(format!("nui: [{}] refused a request to {}: {why}", c.view.resource, c.host));
        }
        (c, s.env.clone())
    };
    if let (Some(why), Some(env)) = (refuse, env) {
        answer(&env, &c.args, 403, &cors(None, "text/plain; charset=utf-8"), why.as_bytes());
    }
    // SAFETY: completing the deferral we took for this request, once.
    let _ = unsafe { c.deferral.Complete() };
}

fn respond(st: &Shared, request: u64, r: Response) {
    let (p, env) = {
        let mut s = st.borrow_mut();
        let Some(p) = s.pending.remove(&request) else { return };
        (p, s.env.clone())
    };
    if let Some(env) = env {
        answer(&env, &p.args, r.status, &cors(p.origin.as_deref(), r.content_type), &r.body);
    }
    // SAFETY: completing the deferral we took for this request, once.
    let _ = unsafe { p.deferral.Complete() };
}

fn close(st: &Shared, view: &ViewId) {
    let (v, stale, checks) = {
        let mut s = st.borrow_mut();
        let checks: Vec<u64> = s.checks.iter().filter(|(_, c)| c.view == *view).map(|(id, _)| *id).collect();
        s.waiting.retain(|(w, ..)| w != view);
        let stale: Vec<u64> = s.pending.iter().filter(|(_, p)| p.view == *view).map(|(id, _)| *id).collect();
        (s.views.remove(view), stale, checks)
    };
    for id in checks {
        finish_check(st, id, Some("the page closed"));
    }
    for id in stale {
        respond(st, id, Response::error(503, "the page closed"));
    }
    if let Some(v) = v {
        if let Some(o) = v.offscreen {
            drop(o);
            super::surfaces(|s, _| s.close(view.surface.unwrap_or(0)));
        }
        // SAFETY: closing our own controller and window, once (the view was removed from the map).
        unsafe {
            let _ = v.controller.Close();
            let _ = DestroyWindow(v.hwnd);
        }
    }
    let f = st.borrow().focus.clone();
    if f.view.as_ref() == Some(view) {
        focus(st, FocusState::default());
    }
}

fn focus(st: &Shared, f: FocusState) {
    let mut s = st.borrow_mut();
    // What the player types into the console is never the page's, however often a script asks for the keyboard.
    let console = crate::overlay::console::open();
    s.after_console = false;
    let mut wanted = false;
    let had_keyboard = s.focus.view.is_some() && s.focus.keyboard && !s.focus.keep_input;
    for (id, v) in s.views.iter_mut().filter(|(_, v)| v.offscreen.is_none()) {
        let mine = f.view.as_ref() == Some(id);
        let interactive = mine && (f.keyboard || f.cursor);
        let keyboard = mine && f.keyboard && !f.keep_input;
        // SAFETY: style changes on our own popup windows.
        unsafe {
            SetWindowLongPtrW(v.hwnd, GWL_EXSTYLE, ex_style(interactive, keyboard).0 as isize);
            // On top of the other pages, but never of the open console.
            let raise = interactive && !console;
            let _ = SetWindowPos(v.hwnd, if raise { Some(HWND_TOP) } else { None }, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED | if raise { SWP_SHOWWINDOW } else { SWP_NOZORDER });
        }
        v.interactive = interactive;
        wanted |= interactive;
        if keyboard && !console {
            // SAFETY: our own process is in front (the game), so it may hand the foreground to its own window.
            unsafe {
                let _ = SetForegroundWindow(v.hwnd);
                let _ = SetFocus(Some(v.hwnd));
                let _ = v.controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
            }
        }
    }
    s.after_console = wanted && console;
    let want_cursor = f.view.is_some() && f.cursor;
    // SAFETY: cursor calls for this thread's display count and the global clip, undone below.
    unsafe {
        if want_cursor && !s.cursor_shown {
            let _ = windows::Win32::UI::WindowsAndMessaging::ClipCursor(None);
            while ShowCursor(true) < 0 {}
            s.cursor_shown = true;
        } else if !want_cursor && s.cursor_shown {
            ShowCursor(false);
            s.cursor_shown = false;
        }
    }
    let has_keyboard = f.view.is_some() && f.keyboard && !f.keep_input;
    if has_keyboard {
        s.letting_go = None;
    } else if had_keyboard {
        s.letting_go = Some(super::LettingGo::new(crate::sixm::input::held_vks()));
        // SAFETY: a timer on our own message window; `give_back` ends it.
        unsafe { SetTimer(Some(s.wake), GIVE_BACK_TIMER, 15, None) };
        give_back(&mut s);
    }
    s.focus = f;
}

/// Gives the game the keyboard back once the keys held at that moment are up.
fn give_back(s: &mut State) {
    if crate::overlay::console::open() || s.letting_go.as_mut().is_some_and(|l| !l.done(crate::sixm::input::vk_down)) {
        return;
    }
    // SAFETY: ends the timer `focus` started.
    let _ = unsafe { KillTimer(Some(s.wake), GIVE_BACK_TIMER) };
    // The player may have left for another program meanwhile: it stays in front.
    if s.letting_go.take().is_some() && crate::sixm::input::foreground() {
        if let Some(g) = s.game {
            // SAFETY: giving the foreground back to the game's own window.
            unsafe {
                let _ = SetForegroundWindow(g);
            }
        }
    }
}
