//! The text box's windows, on a thread of their own that ends with the last box: a dark, see-through sheet over the
//! game's client area (owned by the game's window) and the panel on top of it, with a Windows `EDIT` field.
//!
//! - **Focus.** The panel is made the foreground window, so keys go to it and not to the game. If another window of
//!   the game's process comes to the front (the game itself, after a browser page let go of the keyboard), the panel
//!   takes it back; if another program does (alt-tab), the box is cancelled and focus stays there.
//! - **Enter and Esc** count when they are let go, so the game doesn't see the rest of that key press.
//! - A key already held when the box opens types nothing until it is pressed again.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::atomic::Ordering::{Acquire, Relaxed};
use std::sync::{Arc, Mutex};

use windows_sys::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BeginPaint, BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC, CreateSolidBrush, DeleteDC, DeleteObject, DrawTextW, EndPaint,
    FillRect, GetDC, GetStockObject, InvalidateRect, Polygon, ReleaseDC, SelectObject, SetBkColor, SetBkMode, SetStretchBltMode, SetTextColor, StretchBlt, DRAW_TEXT_FORMAT,
    DT_CALCRECT, DT_EDITCONTROL, DT_END_ELLIPSIS, DT_LEFT, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DT_WORDBREAK, FW_BOLD, FW_NORMAL, HALFTONE, HDC, HFONT, HGDIOBJ,
    NULL_PEN, PAINTSTRUCT, SRCCOPY, TRANSPARENT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::Controls::{EM_SETLIMITTEXT, EM_SETPASSWORDCHAR, EM_SETSEL};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, GetKeyState, SetFocus, VK_APPS, VK_CONTROL, VK_ESCAPE, VK_F10, VK_F4, VK_RETURN};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect, GetForegroundWindow, GetMessageW, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindow, LoadCursorW, PostQuitMessage, RegisterClassExW, SendMessageW, SetForegroundWindow, SetLayeredWindowAttributes, SetTimer,
    SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage, EN_CHANGE, ES_AUTOHSCROLL, ES_PASSWORD, IDC_ARROW, LWA_ALPHA, MA_NOACTIVATEANDEAT, MSG,
    SWP_NOACTIVATE, SWP_NOZORDER, SW_SHOW, SW_SHOWNA, WM_CHAR, WM_CLOSE, WM_COMMAND, WM_CTLCOLOREDIT, WM_DESTROY, WM_ERASEBKGND, WM_KEYDOWN, WM_KEYUP, WM_MOUSEACTIVATE,
    WM_PAINT, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETFOCUS, WM_SETFONT, WM_SYSKEYDOWN, WM_TIMER, WNDCLASSEXW, WS_CHILD, WS_CLIPCHILDREN, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP, WS_VISIBLE,
};

use sixm_lua_client::{TextBoxEnd, TextBoxSpec};

use super::super::win::{font, larp_window, rgb, wide};
use super::super::{picture, Rect};
use super::{layout, Layout, Shared, MARK};

const SHEET: &str = "SixMTextBoxSheet";
const PANEL: &str = "SixMTextBox";
/// How dark the sheet makes the game (0..255).
const SHEET_ALPHA: u8 = 140;
const TIMER: usize = 1;
const TIMER_MS: u32 = 30;

// docs/sixm/branding/BRANDING.md, "Default colours".
pub(in crate::overlay) const SLATE: COLORREF = rgb(0x11, 0x13, 0x1E);
pub(in crate::overlay) const CARD: COLORREF = rgb(0x19, 0x1D, 0x2C);
pub(in crate::overlay) const TEXT: COLORREF = rgb(0xFF, 0xFF, 0xFF);
pub(in crate::overlay) const SECOND: COLORREF = rgb(0xBD, 0xC1, 0xD1);
pub(in crate::overlay) const HIGHLIGHT: COLORREF = rgb(0xFF, 0x86, 0x58);
pub(in crate::overlay) const FULL: COLORREF = rgb(0xFF, 0xC4, 0x6B);

struct Fonts {
    title: HFONT,
    text: HFONT,
    small: HFONT,
}

impl Drop for Fonts {
    fn drop(&mut self) {
        for f in [self.title, self.text, self.small] {
            // SAFETY: our own fonts; nothing draws with them any more (the field got its new one, or is gone).
            unsafe { DeleteObject(f) };
        }
    }
}

pub(in crate::overlay) struct Brush(pub HGDIOBJ);

impl Drop for Brush {
    fn drop(&mut self) {
        // SAFETY: our own brush, no longer selected anywhere.
        unsafe { DeleteObject(self.0) };
    }
}

struct Ui {
    spec: TextBoxSpec,
    panel: HWND,
    edit: Cell<HWND>,
    layout: Cell<Layout>,
    fonts: RefCell<Option<Fonts>>,
    card: Brush,
    /// Asked to close by Windows (Alt+F4 is handled as a key).
    closed: Cell<bool>,
}

thread_local! {
    /// The box of this thread, for its window procedure.
    static UI: RefCell<Option<Rc<Ui>>> = const { RefCell::new(None) };
}

fn ui() -> Option<Rc<Ui>> {
    UI.with(|u| u.borrow().clone())
}

pub(in crate::overlay) fn rect(r: Rect, origin: Rect) -> RECT {
    let (x, y) = (r.x - origin.x, r.y - origin.y);
    RECT { left: x.round() as i32, top: y.round() as i32, right: (x + r.w).round() as i32, bottom: (y + r.h).round() as i32 }
}

pub(in crate::overlay) fn fill(dc: HDC, r: RECT, c: COLORREF) {
    // SAFETY: a DC of ours; the brush is made and deleted here.
    unsafe {
        let b = CreateSolidBrush(c);
        FillRect(dc, &r, b);
        DeleteObject(b);
    }
}

pub(in crate::overlay) fn text(dc: HDC, s: &str, mut r: RECT, f: HFONT, c: COLORREF, format: DRAW_TEXT_FORMAT) -> RECT {
    if s.is_empty() {
        return r; // there is no pointer to give Windows
    }
    let w: Vec<u16> = s.encode_utf16().collect();
    // SAFETY: a DC and a font of ours; `w` outlives the call and is read for its length.
    unsafe {
        let old = SelectObject(dc, f);
        SetTextColor(dc, c);
        SetBkMode(dc, TRANSPARENT as i32);
        DrawTextW(dc, w.as_ptr(), w.len() as i32, &mut r, format | DT_NOPREFIX);
        SelectObject(dc, old);
    }
    r
}

fn polygon(dc: HDC, at: RECT, points: &[(f32, f32)], c: COLORREF) {
    let size = (at.right - at.left) as f32 / 100.0;
    let p: Vec<POINT> = points.iter().map(|(x, y)| POINT { x: at.left + (x * size).round() as i32, y: at.top + (y * size).round() as i32 }).collect();
    // SAFETY: a DC of ours; the brush is made and deleted here; `p` outlives the call.
    unsafe {
        let b = CreateSolidBrush(c);
        let (ob, op) = (SelectObject(dc, b), SelectObject(dc, GetStockObject(NULL_PEN)));
        Polygon(dc, p.as_ptr(), p.len() as i32);
        SelectObject(dc, op);
        SelectObject(dc, ob);
        DeleteObject(b);
    }
}

/// The split six, drawn four times as large and shrunk: GDI's polygons have hard edges.
pub(in crate::overlay) fn mark(dc: HDC, at: RECT) {
    let (w, h) = (at.right - at.left, at.bottom - at.top);
    let big = RECT { left: 0, top: 0, right: w * 4, bottom: h * 4 };
    // SAFETY: a bitmap and a DC of ours, made and deleted here.
    unsafe {
        let mem = CreateCompatibleDC(dc);
        let bmp = CreateCompatibleBitmap(dc, big.right, big.bottom);
        let old = SelectObject(mem, bmp);
        fill(mem, big, SLATE);
        for (points, c) in MARK.iter().zip([TEXT, TEXT, SLATE]) {
            polygon(mem, big, points, c);
        }
        SetStretchBltMode(dc, HALFTONE);
        StretchBlt(dc, at.left, at.top, w, h, mem, 0, 0, big.right, big.bottom, SRCCOPY);
        SelectObject(mem, old);
        DeleteObject(bmp);
        DeleteDC(mem);
    }
}

impl Ui {
    fn typed(&self) -> String {
        // SAFETY: our own field; the buffer has room for its text and the NUL.
        unsafe {
            let mut buf = vec![0u16; GetWindowTextLengthW(self.edit.get()) as usize + 1];
            let n = GetWindowTextW(self.edit.get(), buf.as_mut_ptr(), buf.len() as i32) as usize;
            String::from_utf16_lossy(&buf[..n])
        }
    }

    /// Puts the panel in the middle of `game`'s client area (screen coordinates).
    fn place(&self, game: RECT) {
        let pic = picture((game.right - game.left) as f32, (game.bottom - game.top) as f32);
        let l = layout(pic, 1);
        let px = |v: f32| v.round() as i32;
        let fonts = Fonts { title: font(px(l.title_px), FW_BOLD as i32), text: font(px(l.text_px), FW_NORMAL as i32), small: font(px(l.small_px), FW_NORMAL as i32) };
        // SAFETY: our own windows and fonts on their thread; the DC is released here.
        unsafe {
            let dc = GetDC(self.panel);
            let need = text(dc, &self.spec.title, RECT { left: 0, top: 0, right: 32000, bottom: 0 }, fonts.title, TEXT, DT_LEFT | DT_SINGLELINE | DT_CALCRECT);
            ReleaseDC(self.panel, dc);
            let l = layout(pic, if need.right as f32 > l.title.w { 2 } else { 1 });
            self.layout.set(l);
            SetWindowPos(self.panel, std::ptr::null_mut(), game.left + px(l.panel.x), game.top + px(l.panel.y), px(l.panel.w), px(l.panel.h), SWP_NOACTIVATE | SWP_NOZORDER);
            let e = rect(l.edit, l.panel);
            SetWindowPos(self.edit.get(), std::ptr::null_mut(), e.left, e.top, e.right - e.left, e.bottom - e.top, SWP_NOACTIVATE | SWP_NOZORDER);
            SendMessageW(self.edit.get(), WM_SETFONT, fonts.text as WPARAM, 1);
            InvalidateRect(self.panel, std::ptr::null(), 0);
        }
        *self.fonts.borrow_mut() = Some(fonts);
    }

    fn paint(&self, dc: HDC) {
        let l = self.layout.get();
        let fonts = self.fonts.borrow();
        let Some(f) = fonts.as_ref() else { return };
        let r = |part: Rect| rect(part, l.panel);
        let all = r(l.panel);
        fill(dc, all, SLATE);
        fill(dc, RECT { bottom: (all.bottom / 70).max(2), ..all }, HIGHLIGHT);
        mark(dc, r(l.mark));
        if l.title.h > l.mark.h * 1.5 {
            text(dc, &self.spec.title, r(l.title), f.title, TEXT, DT_LEFT | DT_WORDBREAK | DT_EDITCONTROL | DT_END_ELLIPSIS);
        } else {
            text(dc, &self.spec.title, r(l.title), f.title, TEXT, DT_LEFT | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS);
        }
        let field = r(l.field);
        fill(dc, field, CARD);
        fill(dc, RECT { top: field.bottom - (all.bottom / 90).max(2), ..field }, HIGHLIGHT);
        text(dc, "Enter: accept     Esc: cancel", r(l.hint), f.small, SECOND, DT_LEFT | DT_SINGLELINE | DT_VCENTER);
        // SAFETY: our own field.
        let n = unsafe { GetWindowTextLengthW(self.edit.get()) } as usize;
        let c = if n >= self.spec.max { FULL } else { SECOND };
        text(dc, &format!("{n} / {}", self.spec.max), r(l.count), f.small, c, DT_RIGHT | DT_SINGLELINE | DT_VCENTER);
    }
}

pub(in crate::overlay) unsafe extern "system" fn sheet_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_MOUSEACTIVATE {
        return MA_NOACTIVATEANDEAT as LRESULT; // a click beside the box does nothing, and doesn't reach the game
    }
    // SAFETY: the default handler for our own window.
    unsafe { DefWindowProcW(h, msg, w, l) }
}

unsafe extern "system" fn panel_proc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    let Some(ui) = ui() else {
        // SAFETY: the default handler for our own window.
        return unsafe { DefWindowProcW(h, msg, w, l) };
    };
    match msg {
        WM_ERASEBKGND => 1,
        WM_DESTROY => {
            // The game's window went, and its owned windows with it: ends the loop.
            // SAFETY: a plain call.
            unsafe { PostQuitMessage(0) };
            0
        }
        WM_CLOSE => {
            ui.closed.set(true); // the loop ends the box
            0
        }
        WM_SETFOCUS => {
            // SAFETY: our own field.
            unsafe { SetFocus(ui.edit.get()) };
            0
        }
        WM_COMMAND if (w >> 16) as u32 == EN_CHANGE => {
            let r = rect(ui.layout.get().count, ui.layout.get().panel);
            // SAFETY: our own window.
            unsafe { InvalidateRect(h, &r, 0) };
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

/// The game's client area on screen.
pub(in crate::overlay) fn client_area(game: HWND) -> RECT {
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let mut p = POINT { x: 0, y: 0 };
    // SAFETY: queries on a window handle; a destroyed one leaves zeros.
    unsafe {
        GetClientRect(game, &mut r);
        ClientToScreen(game, &mut p);
    }
    RECT { left: p.x, top: p.y, right: p.x + r.right, bottom: p.y + r.bottom }
}

pub(in crate::overlay) fn same(a: RECT, b: RECT) -> bool {
    (a.left, a.top, a.right, a.bottom) == (b.left, b.top, b.right, b.bottom)
}

/// The window in front and whether it is one of this process.
pub(in crate::overlay) fn front() -> (HWND, bool) {
    let mut pid = 0;
    // SAFETY: plain queries.
    unsafe {
        let w = GetForegroundWindow();
        GetWindowThreadProcessId(w, &mut pid);
        (w, pid == GetCurrentProcessId())
    }
}

pub(super) fn start(spec: TextBoxSpec, shared: Arc<Shared>) -> Result<(), String> {
    let game = larp_window().ok_or("the game has no window yet")? as usize;
    if !front().1 {
        return Err("the game isn't in front".into());
    }
    let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    q.next = Some(Job { spec, shared, game }); // one still waiting was closed before it was shown
    if !q.running {
        std::thread::Builder::new().name("sixm-text-box".into()).spawn(serve).map_err(|e| {
            q.next = None;
            format!("no thread for the text box: {e}")
        })?;
        q.running = true;
    }
    Ok(())
}

struct Job {
    spec: TextBoxSpec,
    shared: Arc<Shared>,
    game: usize,
}

/// The box to show once the last one is gone. One thread shows them in turn, so boxes never overlap, however fast a
/// script opens and closes them.
struct Queue {
    running: bool,
    next: Option<Job>,
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue { running: false, next: None });

fn serve() {
    loop {
        let job = {
            let mut q = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
            let next = q.next.take();
            q.running = next.is_some();
            next
        };
        let Some(Job { spec, shared, game }) = job else { return };
        if shared.close.load(Acquire) {
            continue;
        }
        let end = run(spec, game as HWND, &shared);
        if let Ok(mut e) = shared.end.lock() {
            *e = end;
        };
    }
}

pub(in crate::overlay) fn register(name: &[u16], proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT) {
    // SAFETY: a filled-in class. A second registration fails and leaves the first, which is the same.
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc),
            hInstance: GetModuleHandleW(std::ptr::null()),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: GetStockObject(windows_sys::Win32::Graphics::Gdi::BLACK_BRUSH),
            lpszClassName: name.as_ptr(),
            ..std::mem::zeroed()
        };
        RegisterClassExW(&wc);
    }
}

/// Shows the box until it ends. `None`: the script side closed it.
fn run(spec: TextBoxSpec, game: HWND, shared: &Shared) -> Option<TextBoxEnd> {
    let failed = |what: &str| Some(TextBoxEnd::Cancelled(format!("Windows made no {what}")));
    let (sheet_class, panel_class) = (wide(SHEET), wide(PANEL));
    register(&sheet_class, sheet_proc);
    register(&panel_class, panel_proc);
    let mut area = client_area(game);
    let (none, none_ptr) = (std::ptr::null_mut(), std::ptr::null());
    // SAFETY: our own classes; the sheet is owned by the game's window and the panel by the sheet, so they stay above it.
    let (sheet, panel) = unsafe {
        let (w, h) = (area.right - area.left, area.bottom - area.top);
        let sheet = CreateWindowExW(WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, sheet_class.as_ptr(), none_ptr, WS_POPUP, area.left, area.top, w, h, game, none, GetModuleHandleW(none_ptr), none_ptr.cast());
        if sheet.is_null() {
            return failed("window");
        }
        SetLayeredWindowAttributes(sheet, 0, SHEET_ALPHA, LWA_ALPHA);
        let title = wide("SixM text box");
        (sheet, CreateWindowExW(WS_EX_TOOLWINDOW, panel_class.as_ptr(), title.as_ptr(), WS_POPUP | WS_CLIPCHILDREN, area.left, area.top, 16, 16, sheet, none, GetModuleHandleW(none_ptr), none_ptr.cast()))
    };
    // SAFETY: a plain call; the brush goes with `Ui`.
    let card = Brush(unsafe { CreateSolidBrush(CARD) });
    let field_style = WS_CHILD | WS_VISIBLE | ES_AUTOHSCROLL as u32 | if spec.password { ES_PASSWORD as u32 } else { 0 };
    let ui = Rc::new(Ui { layout: Cell::new(layout(picture(1920.0, 1080.0), 1)), fonts: RefCell::new(None), card, closed: Cell::new(false), edit: Cell::new(none), panel, spec });
    UI.with(|u| *u.borrow_mut() = Some(ui.clone()));
    let mut end = failed("field");
    if !panel.is_null() {
        let class = wide("EDIT");
        // SAFETY: a standard field in our own window.
        ui.edit.set(unsafe { CreateWindowExW(0, class.as_ptr(), none_ptr, field_style, 0, 0, 16, 16, panel, none, GetModuleHandleW(none_ptr), none_ptr.cast()) });
    }
    if !ui.edit.get().is_null() {
        let edit = ui.edit.get();
        // SAFETY: our own windows on their thread; the text outlives the call. This process is in front, so it may
        // hand the foreground to its own window.
        unsafe {
            SendMessageW(edit, EM_SETLIMITTEXT, ui.spec.max, 0);
            if ui.spec.password {
                SendMessageW(edit, EM_SETPASSWORDCHAR, '\u{25CF}' as WPARAM, 0);
            }
            let text = wide(&ui.spec.text);
            SetWindowTextW(edit, text.as_ptr());
            ui.place(area);
            // The caret goes behind the text once the field has its size, so it scrolls only as far as it must.
            let n = GetWindowTextLengthW(edit);
            SendMessageW(edit, EM_SETSEL, n as WPARAM, n as LPARAM);
        }
        // Closed already, perhaps for a page that has the keyboard by now: it must not be taken away.
        if !shared.close.load(Acquire) {
            // SAFETY: as above.
            unsafe {
                ShowWindow(sheet, SW_SHOWNA);
                ShowWindow(panel, SW_SHOW);
                SetForegroundWindow(panel);
                SetFocus(edit);
                SetTimer(panel, TIMER, TIMER_MS, None);
            }
        }
        end = if shared.close.load(Acquire) { None } else { messages(&ui, game, sheet, &mut area, shared) };
    }
    // First, so that the panel's end isn't taken for the game window's (`WM_DESTROY`).
    UI.with(|u| *u.borrow_mut() = None);
    // SAFETY: our own windows on their thread; the panel's timer and field go with it.
    unsafe {
        let ours = !panel.is_null() && front().0 == panel;
        if !panel.is_null() {
            DestroyWindow(panel);
        }
        DestroyWindow(sheet);
        if ours && !shared.to_page.load(Relaxed) {
            SetForegroundWindow(game);
        }
    }
    end
}

/// Runs the box's messages until it ends.
fn messages(ui: &Ui, game: HWND, sheet: HWND, area: &mut RECT, shared: &Shared) -> Option<TextBoxEnd> {
    let (panel, edit) = (ui.panel, ui.edit.get());
    // SAFETY: a zeroed message is a valid one.
    let mut m: MSG = unsafe { std::mem::zeroed() };
    // Enter or Esc went down: how the box ends once it is up again.
    let mut ending: Option<(u16, TextBoxEnd)> = None;
    let mut fresh = false;
    // SAFETY: this thread's own message queue.
    while unsafe { GetMessageW(&mut m, std::ptr::null_mut(), 0, 0) } > 0 {
        if shared.close.load(Acquire) {
            return None;
        }
        if ui.closed.get() {
            return Some(TextBoxEnd::Cancelled(String::new()));
        }
        let key = m.wParam as u16;
        match m.message {
            WM_TIMER if m.hwnd == panel => {
                // SAFETY: plain queries.
                if let Some((_, end)) = ending.take_if(|(vk, _)| unsafe { GetAsyncKeyState(i32::from(*vk)) } >= 0) {
                    return Some(end);
                }
                // SAFETY: as above.
                if unsafe { IsWindow(game) } == 0 {
                    break;
                }
                // SAFETY: as above.
                if unsafe { IsIconic(game) } != 0 {
                    return Some(TextBoxEnd::Cancelled("the game was minimised".into()));
                }
                let (front, ours) = front();
                if !front.is_null() && !ours {
                    return Some(TextBoxEnd::Cancelled("the player left the game's window".into()));
                }
                if front != panel {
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
                continue;
            }
            WM_KEYUP if ending.as_ref().is_some_and(|(vk, _)| *vk == key) => return ending.map(|(_, end)| end),
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                // Bit 30: the key was down already. One held since before the box opened types nothing.
                fresh |= m.lParam & (1 << 30) == 0;
                if !fresh || ending.is_some() {
                    continue;
                }
                match key {
                    VK_APPS | VK_F10 => continue,
                    // While an input method composes, these come as VK_PROCESSKEY and are its own.
                    VK_RETURN => {
                        ending = Some((key, TextBoxEnd::Accepted(ui.typed())));
                        continue;
                    }
                    VK_ESCAPE | VK_F4 if key == VK_ESCAPE || m.message == WM_SYSKEYDOWN => {
                        ending = Some((key, TextBoxEnd::Cancelled(String::new())));
                        continue;
                    }
                    // SAFETY: a plain key-state query, and a message to our own field.
                    0x41 if unsafe { GetKeyState(i32::from(VK_CONTROL)) } < 0 => {
                        unsafe { SendMessageW(edit, EM_SETSEL, 0, -1) };
                        continue;
                    }
                    _ => {}
                }
            }
            // The field's context menu runs a loop of its own, in which nothing could close the box.
            WM_RBUTTONDOWN | WM_RBUTTONUP | WM_RBUTTONDBLCLK => continue,
            WM_KEYUP if key == VK_APPS => continue,
            // Control characters a text field would beep at or, as Ctrl+Backspace, put in as a box.
            WM_CHAR if ending.is_some() || matches!(m.wParam, 0x0A | 0x0D | 0x1B | 0x7F) => continue,
            _ => {}
        }
        // SAFETY: a message we just took.
        unsafe {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
    Some(TextBoxEnd::Cancelled("the game's window is gone".into()))
}

#[cfg(test)]
#[path = "text_box_test.rs"]
pub(in crate::overlay) mod tests;
