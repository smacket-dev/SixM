//! The console's windows, on a thread of their own that ends when it closes: a sheet over the game's client area, which
//! dims the game a little and takes clicks beside the console, and the panel on top with two Windows `EDIT` fields.
//!
//! - **Focus.** As the script text box (`text_box_win.rs`): the panel is the foreground window. If the player goes to
//!   another program, the console stays where it is and takes the keyboard again once they are back in the game.
//! - **F8 and Esc** close it when they are let go, so neither the game nor the F8 menu sees the rest of that key press.
//! - **Captures.** Windows is asked to leave the panel out of every screen capture (`WDA_EXCLUDEFROMCAPTURE`), so a
//!   server's moderation screenshot doesn't show what the player reads and types here.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::Ordering::Relaxed;

use windows_sys::Win32::Foundation::{GlobalFree, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateFontW, CreateSolidBrush, DeleteDC, DeleteObject, EndPaint, GetDC, GetTextExtentPoint32W,
    InvalidateRect, ReleaseDC, SelectObject, SetBkColor, SetBkMode, SetTextColor, TextOutW, ANTIALIASED_QUALITY, DEFAULT_CHARSET, DT_END_ELLIPSIS, DT_LEFT, DT_RIGHT,
    DT_SINGLELINE, DT_VCENTER, FF_MODERN, FIXED_PITCH, FW_BOLD, FW_NORMAL, HDC, HFONT, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::UI::Controls::{EM_GETSEL, EM_SETLIMITTEXT, EM_SETSEL};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_APPS, VK_CONTROL, VK_DOWN, VK_ESCAPE, VK_F10, VK_F4, VK_F8, VK_NEXT, VK_PRIOR, VK_RETURN, VK_SHIFT,
    VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetMessageW, GetWindowTextLengthW, GetWindowTextW, IsWindow, PostQuitMessage, SendMessageW,
    SetForegroundWindow, SetLayeredWindowAttributes, SetTimer, SetWindowDisplayAffinity, SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage, EN_CHANGE, ES_AUTOHSCROLL, LWA_ALPHA, MSG,
    SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOW, SW_SHOWNA, WDA_EXCLUDEFROMCAPTURE, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_CTLCOLOREDIT, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_KEYUP, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETFOCUS, WM_SETFONT, WM_SYSKEYDOWN, WM_TIMER, WS_CHILD, WS_CLIPCHILDREN,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
};

use super::super::text_box::win::{client_area, fill, front, mark, rect, register, same, sheet_proc, text, Brush, CARD, FULL, HIGHLIGHT, SECOND, SLATE, TEXT};
use super::super::win::{font, larp_window, rgb, wide};
use super::super::picture;
use super::{layout, Layout, Recall, View, CAPTURABLE, OPEN};
use crate::sixm::console::{Kind, Screen};

const SHEET: &str = "SixMConsoleSheet";
const PANEL: &str = "SixMConsole";
const SHEET_ALPHA: u8 = 70;
const TIMER: usize = 1;
const TIMER_MS: u32 = 50;
const MARKED: u32 = rgb(0x2C, 0x33, 0x4D);
const CF_UNICODETEXT: u32 = 13;
const MK_LBUTTON: usize = 1;
const HINT: &str = "Enter: run     Up/Down: earlier lines     Ctrl+F: search     Ctrl+C: copy marked lines     Ctrl+Shift+C: copy all     Esc: close";

struct Fonts {
    title: HFONT,
    text: HFONT,
    small: HFONT,
    /// One cell of `text`.
    cell: (i32, i32),
}

impl Drop for Fonts {
    fn drop(&mut self) {
        for f in [self.title, self.text, self.small] {
            // SAFETY: our own fonts; the fields got new ones, or are gone.
            unsafe { DeleteObject(f) };
        }
    }
}

struct Ui {
    screen: Screen,
    panel: HWND,
    edit: Cell<HWND>,
    search: Cell<HWND>,
    layout: Cell<Layout>,
    fonts: RefCell<Option<Fonts>>,
    view: RefCell<View>,
    seen: Cell<Option<u64>>,
    card: Brush,
    note: RefCell<String>,
    closed: Cell<bool>,
}

thread_local! {
    /// The console of this thread, for its window procedure.
    static UI: RefCell<Option<Rc<Ui>>> = const { RefCell::new(None) };
}

fn mono(height: i32) -> HFONT {
    let face = wide("Consolas");
    // SAFETY: a plain call with a NUL-terminated face name.
    unsafe { CreateFontW(-height, 0, 0, 0, FW_NORMAL as i32, 0, 0, 0, DEFAULT_CHARSET as u32, OUT_DEFAULT_PRECIS as u32, 0, ANTIALIASED_QUALITY as u32, u32::from(FIXED_PITCH | FF_MODERN), face.as_ptr()) }
}

fn typed(field: HWND) -> String {
    // SAFETY: our own field; the buffer has room for its text and the NUL.
    unsafe {
        let mut buf = vec![0u16; GetWindowTextLengthW(field) as usize + 1];
        let n = GetWindowTextW(field, buf.as_mut_ptr(), buf.len() as i32) as usize;
        String::from_utf16_lossy(&buf[..n])
    }
}

/// Puts `s` into a field with the caret behind it.
fn put(field: HWND, s: &str) {
    let w = wide(s);
    // SAFETY: our own field; the text outlives the call.
    unsafe {
        SetWindowTextW(field, w.as_ptr());
        SendMessageW(field, EM_SETSEL, w.len() - 1, w.len() as LPARAM - 1);
    }
}

fn down(vk: u16) -> bool {
    // SAFETY: a plain key-state query.
    unsafe { GetKeyState(i32::from(vk)) < 0 }
}

/// Puts `s` on the clipboard.
fn copy(owner: HWND, s: &str) -> bool {
    let w = wide(s);
    // SAFETY: the memory is made for `w` and its NUL and filled before the clipboard gets it, which then owns it. It is
    // freed only where the clipboard didn't take it.
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2);
        let to = if mem.is_null() { std::ptr::null_mut() } else { GlobalLock(mem) };
        if to.is_null() {
            GlobalFree(mem);
            return false;
        }
        std::ptr::copy_nonoverlapping(w.as_ptr(), to.cast::<u16>(), w.len());
        GlobalUnlock(mem);
        if OpenClipboard(owner) == 0 {
            GlobalFree(mem);
            return false;
        }
        EmptyClipboard();
        let ok = !SetClipboardData(CF_UNICODETEXT, mem).is_null();
        CloseClipboard();
        if !ok {
            GlobalFree(mem);
        }
        ok
    }
}

impl Ui {
    fn redraw(&self) {
        // SAFETY: our own window.
        unsafe { InvalidateRect(self.panel, std::ptr::null(), 0) };
    }

    /// Puts the panel over `game`'s client area (screen coordinates).
    fn place(&self, game: RECT) {
        let l = layout(picture((game.right - game.left) as f32, (game.bottom - game.top) as f32));
        self.layout.set(l);
        let px = |v: f32| v.round() as i32;
        let mut fonts = Fonts { title: font(px(l.title_px), FW_BOLD as i32), text: mono(px(l.text_px)), small: font(px(l.small_px), FW_NORMAL as i32), cell: (8, 16) };
        // SAFETY: our own windows and fonts on their thread; the DC is released here.
        unsafe {
            let dc = GetDC(self.panel);
            let old = SelectObject(dc, fonts.text);
            let mut size = std::mem::zeroed();
            let sample = wide("0000000000");
            if GetTextExtentPoint32W(dc, sample.as_ptr(), 10, &mut size) != 0 {
                fonts.cell = ((size.cx + 9) / 10, size.cy + 2);
            }
            SelectObject(dc, old);
            ReleaseDC(self.panel, dc);
            SetWindowPos(self.panel, std::ptr::null_mut(), game.left + px(l.panel.x), game.top + px(l.panel.y), px(l.panel.w), px(l.panel.h), SWP_NOACTIVATE | SWP_NOZORDER);
            for (field, at, f) in [(self.edit.get(), l.edit, fonts.text), (self.search.get(), l.search_edit, fonts.small)] {
                let r = rect(at, l.panel);
                SetWindowPos(field, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOACTIVATE | SWP_NOZORDER);
                SendMessageW(field, WM_SETFONT, f as WPARAM, 1);
            }
        }
        let out = rect(l.output, l.panel);
        self.view.borrow_mut().resize(((out.right - out.left) / fonts.cell.0.max(1)) as usize, ((out.bottom - out.top) / fonts.cell.1.max(1)) as usize);
        *self.fonts.borrow_mut() = Some(fonts);
        self.redraw();
    }

    /// Takes new lines in, if there are any.
    fn refresh(&self) {
        let v = self.screen.version();
        if self.seen.replace(Some(v)) != Some(v) {
            let (first, lines) = self.screen.lines();
            self.view.borrow_mut().set_lines(first, lines);
            self.redraw();
        }
        if self.screen.take_copy_all() {
            self.copy(true);
        }
    }

    fn copy(&self, all: bool) {
        if let Some((s, n)) = self.view.borrow().copy(all) {
            let done = copy(self.panel, &s);
            *self.note.borrow_mut() = if done { format!("{n} line{} copied", if n == 1 { "" } else { "s" }) } else { "Windows didn't take the copy".into() };
            self.redraw();
        }
    }

    fn scroll(&self, up: isize) {
        self.view.borrow_mut().scroll(up);
        self.redraw();
    }

    fn click(&self, y: i32, extend: bool) {
        let l = self.layout.get();
        let out = rect(l.output, l.panel);
        let row = self.fonts.borrow().as_ref().map_or(0, |f| (y - out.top).max(0) / f.cell.1.max(1));
        self.note.borrow_mut().clear();
        self.view.borrow_mut().click(row as usize, extend);
        self.redraw();
    }

    fn paint(&self, dc: HDC) {
        let l = self.layout.get();
        let fonts = self.fonts.borrow();
        let Some(f) = fonts.as_ref() else { return };
        let r = |part| rect(part, l.panel);
        let all = r(l.panel);
        fill(dc, all, SLATE);
        fill(dc, RECT { bottom: (all.bottom / 160).max(3), ..all }, HIGHLIGHT);
        mark(dc, r(l.mark));
        let line = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
        text(dc, "Console", r(l.title), f.title, TEXT, DT_LEFT | line);
        for b in [l.search, l.input] {
            let b = r(b);
            fill(dc, b, CARD);
            fill(dc, RECT { top: b.bottom - 2, ..b }, HIGHLIGHT);
        }
        let s = r(l.search);
        text(dc, "Search", RECT { left: r(l.title).left, right: s.left - 12, ..s }, f.small, SECOND, DT_RIGHT | line);
        text(dc, ">", r(l.prompt), f.text, HIGHLIGHT, DT_LEFT | line);
        let out = r(l.output);
        let view = self.view.borrow();
        for (i, (l, row, marked)) in view.shown().enumerate() {
            let y = out.top + i as i32 * f.cell.1;
            if marked {
                fill(dc, RECT { top: y, bottom: y + f.cell.1, ..out }, MARKED);
            }
            let w: Vec<u16> = row.encode_utf16().collect();
            // SAFETY: a DC and a font of ours; `w` is read for its length.
            unsafe {
                let old = SelectObject(dc, f.text);
                SetBkMode(dc, TRANSPARENT as i32);
                SetTextColor(
                    dc,
                    match l.kind {
                        Kind::Input => HIGHLIGHT,
                        Kind::Text => TEXT,
                        Kind::Error => FULL,
                        Kind::Server => SECOND,
                    },
                );
                TextOutW(dc, out.left, y + 1, w.as_ptr(), w.len() as i32);
                SelectObject(dc, old);
            }
        }
        text(dc, HINT, r(l.hint), f.small, SECOND, DT_LEFT | line);
        let note = self.note.borrow();
        text(dc, &if note.is_empty() { view.count() } else { note.clone() }, r(l.count), f.small, SECOND, DT_RIGHT | line);
    }
}

unsafe extern "system" fn panel_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let Some(ui) = UI.with(|u| u.borrow().clone()) else {
        // SAFETY: the default handler for our own window.
        return unsafe { DefWindowProcW(h, msg, w, l) };
    };
    let y = (l >> 16) as i16 as i32;
    match msg {
        WM_ERASEBKGND => 1,
        WM_DESTROY => {
            // The game's window went, and its owned windows with it: ends the loop.
            // SAFETY: a plain call.
            unsafe { PostQuitMessage(0) };
            0
        }
        WM_CLOSE => {
            ui.closed.set(true);
            0
        }
        WM_SETFOCUS => {
            // SAFETY: our own field.
            unsafe { SetFocus(ui.edit.get()) };
            0
        }
        WM_COMMAND if (w >> 16) as u32 == EN_CHANGE && l == ui.search.get() as LPARAM => {
            ui.view.borrow_mut().search(&typed(ui.search.get()));
            ui.redraw();
            0
        }
        WM_CTLCOLOREDIT => {
            // SAFETY: the field's DC, for the length of this message.
            unsafe {
                SetTextColor(w as HDC, TEXT);
                SetBkColor(w as HDC, CARD);
            }
            ui.card.0 as LRESULT
        }
        WM_LBUTTONDOWN => {
            // SAFETY: our own window; let go again on WM_LBUTTONUP.
            unsafe { SetCapture(h) };
            ui.click(y, down(VK_SHIFT));
            0
        }
        WM_MOUSEMOVE if w & MK_LBUTTON != 0 => {
            ui.click(y, true);
            0
        }
        WM_LBUTTONUP => {
            // SAFETY: a plain call.
            unsafe { ReleaseCapture() };
            0
        }
        WM_PAINT => {
            // SAFETY: a paint of our own window through a bitmap of its size, all made and deleted here.
            unsafe {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let dc = BeginPaint(h, &mut ps);
                let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
                GetClientRect(h, &mut r);
                let mem = CreateCompatibleDC(dc);
                let bmp = CreateCompatibleBitmap(dc, r.right, r.bottom);
                let old = SelectObject(mem, bmp);
                ui.paint(mem);
                BitBlt(dc, 0, 0, r.right, r.bottom, mem, 0, 0, SRCCOPY);
                SelectObject(mem, old);
                DeleteObject(bmp);
                DeleteDC(mem);
                EndPaint(h, &ps);
            }
            0
        }
        // SAFETY: the default handler for our own window.
        _ => unsafe { DefWindowProcW(h, msg, w, l) },
    }
}

pub(super) fn start(screen: Screen) -> Result<(), String> {
    let game = larp_window().ok_or("the game has no window yet")? as usize;
    let (was, ours) = front();
    if !ours {
        return Err("the game isn't in front".into());
    }
    let was = was as usize;
    std::thread::Builder::new()
        .name("sixm-console".into())
        .spawn(move || {
            run(screen, game as HWND, was as HWND);
            OPEN.store(false, Relaxed);
        })
        .map(|_| ())
        .map_err(|e| format!("no thread for the console: {e}"))
}

/// Shows the console until the player closes it, then gives the keyboard back to `was`.
fn run(screen: Screen, game: HWND, was: HWND) {
    let (sheet_class, panel_class) = (wide(SHEET), wide(PANEL));
    register(&sheet_class, sheet_proc);
    register(&panel_class, panel_proc);
    let mut area = client_area(game);
    let (none, none_ptr) = (std::ptr::null_mut(), std::ptr::null());
    // SAFETY: our own classes; the sheet is owned by the game's window and the panel by the sheet, so they stay above it.
    let (sheet, panel) = unsafe {
        let inst = GetModuleHandleW(none_ptr);
        let sheet = CreateWindowExW(WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, sheet_class.as_ptr(), none_ptr, WS_POPUP, area.left, area.top, area.right - area.left, area.bottom - area.top, game, none, inst, none_ptr.cast());
        if sheet.is_null() {
            return screen.print(Kind::Error, "Windows made no window for the console");
        }
        SetLayeredWindowAttributes(sheet, 0, SHEET_ALPHA, LWA_ALPHA);
        let title = wide("SixM console");
        (sheet, CreateWindowExW(WS_EX_TOOLWINDOW, panel_class.as_ptr(), title.as_ptr(), WS_POPUP | WS_CLIPCHILDREN, area.left, area.top, 16, 16, sheet, none, inst, none_ptr.cast()))
    };
    // SAFETY: a plain call; the brush goes with `Ui`.
    let card = Brush(unsafe { CreateSolidBrush(CARD) });
    let ui = Rc::new(Ui {
        screen,
        panel,
        edit: Cell::new(none),
        search: Cell::new(none),
        layout: Cell::new(layout(picture(1920.0, 1080.0))),
        fonts: RefCell::default(),
        view: RefCell::default(),
        seen: Cell::default(),
        card,
        note: RefCell::default(),
        closed: Cell::default(),
    });
    UI.with(|u| *u.borrow_mut() = Some(ui.clone()));
    if !panel.is_null() {
        let class = wide("EDIT");
        for (field, max) in [(&ui.edit, revived_net::proto::netevent::MAX_COMMAND_LINE), (&ui.search, 100)] {
            // SAFETY: a standard field in our own window.
            unsafe {
                field.set(CreateWindowExW(0, class.as_ptr(), none_ptr, WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL as u32, 0, 0, 16, 16, panel, none, GetModuleHandleW(none_ptr), none_ptr.cast()));
                SendMessageW(field.get(), EM_SETLIMITTEXT, max, 0);
            }
        }
    }
    if !ui.edit.get().is_null() && !ui.search.get().is_null() {
        // SAFETY: our own window.
        CAPTURABLE.store(unsafe { SetWindowDisplayAffinity(panel, WDA_EXCLUDEFROMCAPTURE) } == 0, Relaxed);
        ui.place(area);
        ui.refresh();
        // SAFETY: our own windows on their thread. This process is in front, so it may hand the foreground to its own window.
        unsafe {
            ShowWindow(sheet, SW_SHOWNA);
            ShowWindow(panel, SW_SHOW);
            SetForegroundWindow(panel);
            SetFocus(ui.edit.get());
            SetTimer(panel, TIMER, TIMER_MS, None);
        }
        messages(&ui, game, sheet, &mut area);
    }
    // First, so that the panel's end isn't taken for the game window's (`WM_DESTROY`).
    UI.with(|u| *u.borrow_mut() = None);
    // SAFETY: our own windows on their thread; the panel's timer and fields go with it.
    unsafe {
        let ours = !panel.is_null() && front().0 == panel;
        if !panel.is_null() {
            DestroyWindow(panel);
        }
        DestroyWindow(sheet);
        if ours {
            // A browser page that had the keyboard gets it back.
            SetForegroundWindow(if IsWindow(was) != 0 { was } else { game });
        }
    }
}

/// Runs the console's messages until it closes.
fn messages(ui: &Ui, game: HWND, sheet: HWND, area: &mut RECT) {
    let (panel, edit, search) = (ui.panel, ui.edit.get(), ui.search.get());
    // SAFETY: a zeroed message is a valid one.
    let mut m: MSG = unsafe { std::mem::zeroed() };
    // The key that closes it went down: it ends once that is up again.
    let mut ending: Option<u16> = None;
    let mut fresh = false;
    let mut recall = Recall::default();
    let mut wheel = 0i32;
    // SAFETY: this thread's own message queue.
    while unsafe { GetMessageW(&mut m, std::ptr::null_mut(), 0, 0) } > 0 {
        if ui.closed.get() {
            return;
        }
        let key = m.wParam as u16;
        match m.message {
            WM_TIMER if m.hwnd == panel => {
                // SAFETY: plain queries.
                if ending.is_some_and(|vk| unsafe { GetAsyncKeyState(i32::from(vk)) } >= 0) || unsafe { IsWindow(game) } == 0 {
                    return;
                }
                let (front, ours) = front();
                if ours && front != panel {
                    // SAFETY: our own windows; this process is in front.
                    unsafe {
                        SetForegroundWindow(panel);
                        SetFocus(edit);
                    }
                }
                let now = client_area(game);
                if !same(now, *area) && now.right > now.left {
                    *area = now;
                    // SAFETY: our own window.
                    unsafe { SetWindowPos(sheet, std::ptr::null_mut(), now.left, now.top, now.right - now.left, now.bottom - now.top, SWP_NOACTIVATE | SWP_NOZORDER) };
                    ui.place(now);
                }
                ui.refresh();
                continue;
            }
            WM_KEYUP if ending == Some(key) => return,
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                // Bit 30: the key was down already. One held since before the console opened does nothing.
                fresh |= m.lParam & (1 << 30) == 0;
                if !fresh || ending.is_some() {
                    continue;
                }
                let (ctrl, shift, searching) = (down(VK_CONTROL), down(VK_SHIFT), m.hwnd == search);
                match key {
                    VK_APPS | VK_F10 => continue,
                    VK_ESCAPE if searching => {
                        put(search, "");
                        // SAFETY: our own field.
                        unsafe { SetFocus(edit) };
                        continue;
                    }
                    VK_ESCAPE | VK_F8 => {
                        ending = Some(key);
                        continue;
                    }
                    VK_F4 if m.message == WM_SYSKEYDOWN => {
                        ending = Some(key);
                        continue;
                    }
                    // While an input method composes, these come as VK_PROCESSKEY and are its own.
                    VK_RETURN | VK_TAB if searching => {
                        // SAFETY: our own field.
                        unsafe { SetFocus(edit) };
                        continue;
                    }
                    VK_RETURN => {
                        ui.screen.submit(&typed(edit));
                        put(edit, "");
                        recall.reset();
                        ui.note.borrow_mut().clear();
                        ui.scroll(isize::MIN);
                        ui.refresh();
                        continue;
                    }
                    VK_UP | VK_DOWN if !searching => {
                        if let Some(s) = recall.step(&ui.screen.history(), key == VK_UP, &typed(edit)) {
                            put(edit, &s);
                        }
                        continue;
                    }
                    VK_PRIOR | VK_NEXT => {
                        let page = ui.view.borrow().page();
                        ui.scroll(if key == VK_PRIOR { page } else { -page });
                        continue;
                    }
                    // Ctrl+F
                    0x46 if ctrl => {
                        // SAFETY: our own field.
                        unsafe {
                            SetFocus(search);
                            SendMessageW(search, EM_SETSEL, 0, -1);
                        }
                        continue;
                    }
                    // Ctrl+C: what is marked in the field goes first, and the field copies that itself.
                    0x43 if ctrl => {
                        // SAFETY: a message to our own field.
                        let sel = unsafe { SendMessageW(m.hwnd, EM_GETSEL, 0, 0) } as u32;
                        if shift || sel & 0xFFFF == sel >> 16 {
                            ui.copy(shift);
                            continue;
                        }
                    }
                    // Ctrl+A
                    0x41 if ctrl => {
                        // SAFETY: a message to our own field.
                        unsafe { SendMessageW(m.hwnd, EM_SETSEL, 0, -1) };
                        continue;
                    }
                    _ => {}
                }
            }
            WM_MOUSEWHEEL => {
                wheel += i32::from((m.wParam >> 16) as i16);
                let notches = wheel / 120;
                wheel -= notches * 120;
                ui.scroll(notches as isize * 3);
                continue;
            }
            // The fields' context menus run loops of their own.
            WM_RBUTTONDOWN | WM_RBUTTONUP | WM_RBUTTONDBLCLK => continue,
            WM_KEYUP if key == VK_APPS => continue,
            // Control characters a text field would beep at or, as Ctrl+Backspace, put in as a box. Ctrl+C, V, X and Z stay.
            WM_CHAR if ending.is_some() || matches!(m.wParam, 0x01 | 0x06 | 0x09 | 0x0A | 0x0D | 0x1B | 0x7F) => continue,
            _ => {}
        }
        // SAFETY: a message we just took.
        unsafe {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}

#[cfg(test)]
#[path = "console_test.rs"]
mod tests;
