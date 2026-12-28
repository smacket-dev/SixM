//! The real console over a stand-in game window. As `text_box_test.rs`, it needs Windows with a signed-in desktop and
//! takes the foreground, so it only runs when asked for:
//!
//! `cargo test -p revived --lib overlay::console -- --ignored --nocapture --test-threads=1`

use std::sync::{Arc, Mutex};

use windows_sys::Win32::System::DataExchange::GetClipboardData;
use windows_sys::Win32::UI::Controls::EM_GETLIMITTEXT;
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowExW, FindWindowW, GetWindowDisplayAffinity, PostMessageW, SetWindowDisplayAffinity, WM_GETTEXT};

use super::super::super::figures::{Figures, Row};
use super::super::super::text_box::win::tests::{picture_of_the_screen, until, Game, GAME_KEYS};
use super::super::super::Frame;
use super::*;

fn panel() -> HWND {
    // SAFETY: a plain query.
    unsafe { FindWindowW(wide(PANEL).as_ptr(), std::ptr::null()) }
}

/// The command field and the search field, told apart by how much fits in.
fn fields() -> (HWND, HWND) {
    let class = wide("EDIT");
    // SAFETY: plain queries of our own windows.
    unsafe {
        let a = FindWindowExW(panel(), std::ptr::null_mut(), class.as_ptr(), std::ptr::null());
        let b = FindWindowExW(panel(), a, class.as_ptr(), std::ptr::null());
        if SendMessageW(a, EM_GETLIMITTEXT, 0, 0) == 100 { (b, a) } else { (a, b) }
    }
}

fn shown(field: HWND) -> String {
    let mut buf = [0u16; 1200];
    // SAFETY: our own process's field and buffer.
    let n = unsafe { SendMessageW(field, WM_GETTEXT, buf.len(), buf.as_mut_ptr() as LPARAM) };
    String::from_utf16_lossy(&buf[..n as usize])
}

fn post(to: HWND, msg: u32, w: usize, l: isize) {
    // SAFETY: a message to a window of ours.
    assert!(unsafe { PostMessageW(to, msg, w, l) } != 0);
}

fn key(to: HWND, vk: u16) {
    post(to, WM_KEYDOWN, vk as usize, 1);
    post(to, WM_KEYUP, vk as usize, 0xC000_0001);
}

fn write(to: HWND, s: &str) {
    s.encode_utf16().for_each(|u| post(to, WM_CHAR, u as usize, 1));
}

fn clipboard() -> String {
    // SAFETY: the clipboard is open while its memory is read, up to the NUL text there ends with.
    unsafe {
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return String::new();
        }
        let mem = GetClipboardData(CF_UNICODETEXT);
        let p = if mem.is_null() { std::ptr::null_mut() } else { GlobalLock(mem) }.cast::<u16>();
        let mut out = Vec::new();
        while !p.is_null() && *p.add(out.len()) != 0 {
            out.push(*p.add(out.len()));
        }
        if !p.is_null() {
            GlobalUnlock(mem);
        }
        CloseClipboard();
        String::from_utf16_lossy(&out)
    }
}

#[test]
#[ignore = "needs a Windows desktop; run it by name"]
fn typing_history_search_and_ways_out() {
    let game = Game::new();
    let before = GAME_KEYS.load(Relaxed);
    let screen = Screen::default();
    screen.print(Kind::Text, "Joined as player 3, with 12 others");
    screen.print_from(
        [
            (Kind::Text, "[garage] loaded 214 vehicles"),
            (Kind::Text, "[race] next race at the docks in 5 minutes"),
            (Kind::Error, "[shop] script error: client/main.lua:48: attempt to index a nil value (local 'item')"),
            (Kind::Server, "Welcome to the server. Type /help for its commands."),
        ],
        0,
    );
    super::super::show(screen.clone()).unwrap();
    until("the console is in front", || !fields().1.is_null() && front().0 == panel());
    assert!(super::super::open() && super::super::super::typing());
    // SAFETY: a plain query of our own window.
    unsafe {
        let mut how = 0;
        let asked = GetWindowDisplayAffinity(panel(), &mut how) != 0 && how == WDA_EXCLUDEFROMCAPTURE;
        assert_eq!(!asked, super::super::would_be_captured(), "a capture waits exactly when Windows would show the console");
        // For this test's pictures only.
        SetWindowDisplayAffinity(panel(), 0);
    }
    // The key that opened it is still down: it must not close it.
    post(fields().0, WM_KEYDOWN, VK_F8 as usize, 0x4000_0001);
    let (edit, search) = fields();
    for line in ["bind keyboard F9 \"say hi; wait 250; say bye\"", "connect play.example.com hunter2", "resmon"] {
        write(edit, line);
        until("typed", || shown(edit) == line);
        key(edit, VK_RETURN);
        until("run", || shown(edit).is_empty());
    }
    let texts = || screen.lines().1.into_iter().map(|l| l.text).collect::<Vec<_>>();
    assert_eq!(texts()[5..], ["bind keyboard F9 \"say hi; wait 250; say bye\"", "connect play.example.com <hidden>", "resmon"]);
    screen.print(Kind::Text, "F9 runs: say hi; wait 250; say bye");
    key(edit, VK_UP);
    key(edit, VK_UP);
    until("an earlier line without the password", || shown(edit).starts_with("bind"));
    key(edit, VK_DOWN);
    key(edit, VK_DOWN);
    until("back to the empty line", || shown(edit).is_empty());
    write(edit, "status");
    until("typed", || shown(edit) == "status");
    picture_of_the_screen("console", &game);

    // Everything, on the clipboard.
    screen.submit("con_copyall");
    let mut c = crate::sixm::console::Console::new(screen.clone());
    c.step(crate::sixm::console::Env { scripts: None, joined: false, busy: false, now_us: 0 });
    until("copied", || clipboard().contains("[garage] loaded 214 vehicles\r\n"));
    assert!(!clipboard().contains("hunter2"));
    // The search field filters while typing.
    write(search, "race");
    until("searching", || shown(search) == "race");
    picture_of_the_screen("console-search", &game);
    key(search, VK_ESCAPE);
    until("the search is over", || shown(search).is_empty());
    assert!(super::super::open());
    // The script text box waits.
    let spec = sixm_lua_client::TextBoxSpec { title: "x".into(), text: String::new(), max: 9, password: false };
    assert!(super::super::super::text_box::Open::new(&spec).is_err());
    // A long flood keeps the window answering.
    for i in 0..5000 {
        screen.print(Kind::Text, &format!("line {i} {}", "word ".repeat(30)));
    }
    write(edit, "ok");
    until("still answers", || shown(edit).ends_with("ok"));
    // SAFETY: windows of this process, which is in front.
    unsafe { SetForegroundWindow(game.0 as HWND) };
    until("the console takes the front back", || front().0 == panel());
    key(edit, VK_F8);
    until("closed", || panel().is_null() && !super::super::open() && front().0 as usize == game.0);
    for vk in [VK_ESCAPE, 0] {
        super::super::show(screen.clone()).unwrap();
        until("open again", || !fields().1.is_null() && front().0 == panel());
        match vk {
            0 => post(panel(), WM_CLOSE, 0, 0),
            vk => key(fields().0, vk),
        }
        until("closed", || panel().is_null() && !super::super::open());
    }
    assert_eq!(GAME_KEYS.load(Relaxed), before, "the game got no keys");
    // The game's window goes away under the console.
    super::super::show(screen).unwrap();
    until("open", || !fields().1.is_null() && front().0 == panel());
    drop(game);
    until("gone with the game", || panel().is_null() && !super::super::open());
}

#[test]
#[ignore = "needs a Windows desktop; run it by name"]
fn the_figures_are_drawn_over_the_game() {
    let game = Game::new();
    let row = |a: &str, b: &str, c: &str, head: bool, hot: bool| Row { cells: [a.into(), b.into(), c.into()], head, hot };
    let figures = Figures {
        rows: vec![
            row("Frames", "72 fps", "", false, false),
            row("Frame time", "13.9 ms", "max 21.4", false, false),
            row("Ping", "38 ms", "", false, false),
            row("Packet loss", "0.4 %", "", false, false),
            row("In", "62/s", "48.2 KiB/s", false, false),
            row("Out", "41/s", "9.6 KiB/s", false, false),
            row("Client scripts", "ms per tick", "memory", true, false),
            row("race", "11.42", "9.8 MiB", false, true),
            row("garage", "0.61", "4.1 MiB", false, false),
            row("chat", "0.08", "1.2 MiB", false, false),
            row("Total", "12.11", "15.1 MiB", false, false),
        ],
    };
    super::super::super::win::start(Arc::new(Mutex::new(Frame { figures: Some(figures), ..Default::default() })), |_| {});
    // SAFETY: a plain query.
    until("the overlay is there", || !unsafe { FindWindowW(wide("ReVIvedOverlay").as_ptr(), std::ptr::null()) }.is_null());
    std::thread::sleep(std::time::Duration::from_millis(500));
    picture_of_the_screen("figures", &game);
}

#[test]
#[ignore = "needs a Windows desktop; run it by name, alone"]
fn a_warning_is_drawn_over_the_game() {
    let game = Game::new();
    let warning = super::super::super::warning::Panel {
        by: "Kim".into(),
        reason: "Ramming other players' cars at the airport. Read the rules in /help before you drive on, please.".into(),
        held: 0.4,
    };
    super::super::super::win::start(Arc::new(Mutex::new(Frame { warning: Some(warning), ..Default::default() })), |_| {});
    // SAFETY: a plain query.
    until("the overlay is there", || !unsafe { FindWindowW(wide("ReVIvedOverlay").as_ptr(), std::ptr::null()) }.is_null());
    std::thread::sleep(std::time::Duration::from_millis(500));
    picture_of_the_screen("warning", &game);
}
