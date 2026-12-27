//! The real text box over a stand-in game window, typed into with window messages. Needs Windows with a signed-in
//! desktop and takes the foreground, so it only runs when asked for:
//!
//! `cargo test -p revived --lib text_box -- --ignored --nocapture --test-threads=1`
//!
//! `SIXM_BROWSER_TEST_OUT=<folder>` keeps what the screen looked like, as BMP files.

use std::time::{Duration, Instant};

use windows_sys::Win32::Graphics::Gdi::{GetDIBits, UpdateWindow, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_HOME;
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowExW, FindWindowW, PostMessageW, GetSystemMetrics, SM_CXSCREEN, SM_CYSCREEN, WM_COPY, WM_PASTE};

use super::super::Open;
use super::*;

unsafe extern "system" fn game_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_CLOSE {
        // SAFETY: ends this thread's message loop.
        unsafe { PostQuitMessage(0) };
        return 0;
    }
    if matches!(msg, WM_KEYDOWN | WM_CHAR) {
        GAME_KEYS.fetch_add(1, Relaxed);
    }
    // SAFETY: the default handler for our own window.
    unsafe { DefWindowProcW(h, msg, w, l) }
}

pub(in crate::overlay) static GAME_KEYS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A window standing in for the game, on a thread of its own, in front.
pub(in crate::overlay) struct Game(pub usize, Option<std::thread::JoinHandle<()>>);

impl Game {
    pub fn new() -> Self {
        let (tx, rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            let class = wide("SixMTestGame");
            register(&class, game_proc);
            // SAFETY: our own class and window, and this thread's message loop.
            unsafe {
                let h = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), WS_POPUP | WS_VISIBLE, 0, 0, GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN), std::ptr::null_mut(), std::ptr::null_mut(), GetModuleHandleW(std::ptr::null()), std::ptr::null());
                SetForegroundWindow(h);
                UpdateWindow(h);
                tx.send(h as usize).unwrap();
                let mut m: MSG = std::mem::zeroed();
                while GetMessageW(&mut m, std::ptr::null_mut(), 0, 0) > 0 {
                    TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
                DestroyWindow(h);
            }
        });
        let game = Self(rx.recv().unwrap(), Some(thread));
        until("the game window is in front", || front().0 as usize == game.0);
        game
    }
}

impl Drop for Game {
    fn drop(&mut self) {
        // SAFETY: a message to the test's own window.
        unsafe { PostMessageW(self.0 as HWND, WM_CLOSE, 0, 0) };
        let _ = self.1.take().unwrap().join();
    }
}

#[track_caller]
pub(in crate::overlay) fn until(what: &str, mut done: impl FnMut() -> bool) {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(10), "{what}: not within 10 s");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn panel() -> HWND {
    // SAFETY: a plain query.
    unsafe { FindWindowW(wide(PANEL).as_ptr(), std::ptr::null()) }
}

fn field() -> HWND {
    // SAFETY: as above.
    unsafe { FindWindowExW(panel(), std::ptr::null_mut(), wide("EDIT").as_ptr(), std::ptr::null()) }
}

fn shown() -> String {
    let mut buf = [0u16; 600];
    // SAFETY: our own process's field and buffer.
    let n = unsafe { SendMessageW(field(), windows_sys::Win32::UI::WindowsAndMessaging::WM_GETTEXT, buf.len(), buf.as_mut_ptr() as LPARAM) };
    String::from_utf16_lossy(&buf[..n as usize])
}

fn post(msg: u32, w: usize, l: isize) {
    // SAFETY: a message to our own field.
    assert!(unsafe { PostMessageW(field(), msg, w, l) } != 0);
}

fn key(vk: u16) {
    post(WM_KEYDOWN, vk as usize, 1);
    post(WM_KEYUP, vk as usize, 0xC000_0001);
}

fn write(s: &str) {
    s.encode_utf16().for_each(|u| post(WM_CHAR, u as usize, 1));
}

#[track_caller]
fn ask(title: &str, text: &str, max: usize, password: bool) -> Open {
    let open = Open::new(&TextBoxSpec { title: title.into(), text: text.into(), max, password }).unwrap();
    until("the box is in front", || !field().is_null() && front().0 == panel());
    open
}

#[track_caller]
fn ended(open: &Open) -> TextBoxEnd {
    let mut end = None;
    until("the box ends", || {
        end = open.ended();
        end.is_some()
    });
    until("the box is gone", || panel().is_null());
    end.unwrap()
}

/// Saves the game's part of the screen.
pub(in crate::overlay) fn picture_of_the_screen(name: &str, game: &Game) {
    let Ok(dir) = std::env::var("SIXM_BROWSER_TEST_OUT") else { return };
    std::thread::sleep(Duration::from_millis(300)); // painted and composed
    let r = client_area(game.0 as HWND);
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    let head = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..unsafe { std::mem::zeroed() } };
    let mut px = vec![0u8; (w * h * 4) as usize];
    // SAFETY: the screen's DC and a bitmap of ours; `px` has room for w x h pixels of 32 bits.
    unsafe {
        let mut info: BITMAPINFO = std::mem::zeroed();
        info.bmiHeader = head;
        let screen = GetDC(std::ptr::null_mut());
        let mem = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp);
        BitBlt(mem, 0, 0, w, h, screen, r.left, r.top, SRCCOPY);
        SelectObject(mem, old);
        GetDIBits(mem, bmp, 0, h as u32, px.as_mut_ptr().cast(), &mut info, DIB_RGB_COLORS);
        DeleteObject(bmp);
        DeleteDC(mem);
        ReleaseDC(std::ptr::null_mut(), screen);
    }
    let mut out = Vec::new();
    out.extend(b"BM");
    out.extend((54 + px.len() as u32).to_le_bytes());
    out.extend([0; 4]);
    out.extend(54u32.to_le_bytes());
    out.extend(40u32.to_le_bytes());
    out.extend(w.to_le_bytes());
    out.extend((-h).to_le_bytes());
    out.extend([1, 0, 32, 0]);
    out.extend([0; 24]);
    out.extend(&px);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(std::path::Path::new(&dir).join(format!("{name}.bmp")), out).unwrap();
}

#[test]
#[ignore = "needs a Windows desktop; run it by name"]
fn typing_editing_pasting_and_every_way_out() {
    let game = Game::new();
    let before = GAME_KEYS.load(Relaxed);

    let open = ask("Name your car", "Comet", 30, false);
    assert!(super::super::open());
    write(" Señor 日本 😀");
    until("typed", || shown() == "Comet Señor 日本 😀");
    picture_of_the_screen("text-box-typing", &game);
    write("\u{8}"); // Windows takes the whole emoji, Wine half of it
    until("erased", || !shown().contains('😀'));
    key(VK_HOME);
    write("My ");
    until("the caret moved", || shown().starts_with("My Comet"));
    write("\u{7f}\u{1b}\r"); // Ctrl+Backspace, Esc and Enter as characters put nothing in
    key(VK_RETURN);
    let TextBoxEnd::Accepted(text) = ended(&open) else { panic!("not accepted") };
    assert!(text.starts_with("My Comet Señor 日本") && !text.contains('\u{7f}'), "{text:?}");
    until("the game is in front again", || front().0 as usize == game.0);
    drop(open);
    assert!(!super::super::open());

    // The limit holds for typing and pasting; a password shows dots but reads back.
    let open = ask("A title that is far too long for one line of the box and so goes on in a second one below it", "", 8, false);
    write("abc");
    until("typed", || shown() == "abc");
    // SAFETY: messages to our own field.
    unsafe {
        SendMessageW(field(), EM_SETSEL, 0, -1);
        SendMessageW(field(), WM_COPY, 0, 0);
        SendMessageW(field(), EM_SETSEL, 3, 3);
    }
    for _ in 0..4 {
        post(WM_PASTE, 0, 0);
    }
    write("zzzz");
    until("full", || shown().len() == 8);
    assert!(shown().starts_with("abcabc"), "{}", shown());
    picture_of_the_screen("text-box-full", &game);
    key(VK_ESCAPE);
    assert_eq!(ended(&open), TextBoxEnd::Cancelled(String::new()));
    drop(open);
    let open = ask("Password", "", 20, true);
    write("hunter2");
    until("typed", || shown() == "hunter2");
    picture_of_the_screen("text-box-password", &game);
    key(VK_RETURN);
    assert_eq!(ended(&open), TextBoxEnd::Accepted("hunter2".into()));
    drop(open);

    // A key held since before the box opened types nothing until it goes down again.
    let open = ask("Held", "", 20, false);
    post(WM_KEYDOWN, VK_RETURN as usize, 0x4000_0001);
    std::thread::sleep(Duration::from_millis(200));
    assert!(open.ended().is_none());
    // The game's own window coming to the front (after a page let go of the keyboard) doesn't end it.
    // SAFETY: windows of this process, which is in front.
    unsafe { SetForegroundWindow(game.0 as HWND) };
    until("the box takes the front back", || front().0 == panel());
    // The script closes it.
    open.close(false);
    until("closed", || panel().is_null() && front().0 as usize == game.0);

    let open = ask("Closed", "", 20, false);
    // SAFETY: a message to our own window (Alt+F4).
    unsafe { PostMessageW(panel(), WM_CLOSE, 0, 0) };
    assert_eq!(ended(&open), TextBoxEnd::Cancelled(String::new()));
    drop(open);
    // Alt+F4 as a key, and a context menu that must not open.
    let open = ask("Alt+F4", "abc", 20, false);
    post(windows_sys::Win32::UI::WindowsAndMessaging::WM_RBUTTONUP, 0, 0);
    key(VK_APPS);
    post(WM_SYSKEYDOWN, VK_F4 as usize, 0x2000_0001);
    assert_eq!(ended(&open), TextBoxEnd::Cancelled(String::new()));
    drop(open);
    // However fast a script opens and closes boxes, only one is ever there, and the last one works.
    let spec = TextBoxSpec { title: "Fast".into(), text: String::new(), max: 9, password: false };
    for _ in 0..500 {
        Open::new(&spec).unwrap().close(false);
    }
    let open = ask("Last", "ok", 9, false);
    until("the last box is up", || !field().is_null() && shown() == "ok");
    // SAFETY: a plain query.
    assert!(unsafe { FindWindowExW(std::ptr::null_mut(), panel(), wide(PANEL).as_ptr(), std::ptr::null()) }.is_null(), "two boxes");
    assert_eq!(GAME_KEYS.load(Relaxed), before, "the game got no keys");
    // The game's window goes away under the box.
    drop(game);
    assert_eq!(ended(&open), TextBoxEnd::Cancelled("the game's window is gone".into()));
}

#[test]
#[ignore = "needs a Windows desktop; run it by name"]
fn another_program_in_front_cancels_the_box() {
    let _game = Game::new();
    let open = ask("Alt-tab", "", 20, false);
    let mut other = std::process::Command::new("notepad.exe").spawn().unwrap();
    // It may not come to the front by itself: ours lets it.
    until("the other program is in front or the box is gone", || {
        let mut found = std::ptr::null_mut();
        loop {
            // SAFETY: plain queries; this process is in front and may hand the foreground on.
            found = unsafe { FindWindowExW(std::ptr::null_mut(), found, std::ptr::null(), std::ptr::null()) };
            if found.is_null() {
                break;
            }
            let mut pid = 0;
            unsafe { GetWindowThreadProcessId(found, &mut pid) };
            if pid == other.id() && unsafe { windows_sys::Win32::UI::WindowsAndMessaging::IsWindowVisible(found) } != 0 {
                unsafe { SetForegroundWindow(found) };
            }
        }
        !front().1 || panel().is_null()
    });
    let end = ended(&open);
    let _ = other.kill();
    assert_eq!(end, TextBoxEnd::Cancelled("the player left the game's window".into()));
}
