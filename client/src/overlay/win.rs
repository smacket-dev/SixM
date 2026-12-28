//! The overlay window (A67 v0): see `super` for why a window. GDI only, ~30 fps, its own thread.
//!
//! - **Owned by larp's window**: always just above it, hidden with it, and not a candidate for
//!   `Process.MainWindowHandle` (the runner focuses and screenshots larp through that).
//! - **Click-through, never active**: `WS_EX_TRANSPARENT | WS_EX_NOACTIVATE`, `HTTRANSPARENT`, so
//!   input and focus stay with the game.
//! - **See-through**: black is the colour key; text gets a near-black shadow, which stays visible.
//! - Shown only while a window of this process is in front (alt-tab hides it).

use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows_sys::Win32::Foundation::{BOOL, COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, TRUE, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, ClientToScreen, CreateCompatibleDC, CreateDIBSection, CreateFontW, GdiFlush, CreateSolidBrush, DeleteDC, DeleteObject,
    DrawTextW, FillRect, GetDC, GetStockObject, Polygon, ReleaseDC, SelectObject, SetBkMode, SetTextColor, ANTIALIASED_QUALITY,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLACK_BRUSH, DIB_RGB_COLORS, DEFAULT_CHARSET, DT_CALCRECT, DT_CENTER, DT_EDITCONTROL, DT_END_ELLIPSIS, DT_LEFT, DT_NOCLIP, DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_TOP, DT_VCENTER, DT_WORDBREAK, FW_BOLD, FW_NORMAL, HBITMAP,
    HDC, HFONT, NULL_PEN, OUT_DEFAULT_PRECIS, PS_SOLID, SRCCOPY, TRANSPARENT, CreatePen, Polyline,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::GetCurrentProcessId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, EnumWindows, GetClassNameW, GetClientRect, GetForegroundWindow, GetWindow,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, PeekMessageW, RegisterClassExW, SetLayeredWindowAttributes,
    SetWindowPos, ShowWindow, TranslateMessage, GW_OWNER, HTTRANSPARENT, LWA_COLORKEY, MSG, PM_REMOVE, SWP_NOACTIVATE,
    SWP_NOZORDER, SWP_SHOWWINDOW, SW_HIDE, WM_NCHITTEST, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT, WS_POPUP,
};

use super::text_box::MARK;
use super::{figures, layout, rejoin, warning, script_items, Edge, Frame, Item, ScriptItem};
use sixm_lua_client::Align;
use sixm_nui::raster::{Painter as Raster, Target, Vertex};

const CLASS: &str = "ReVIvedOverlay";
const FRAME_MS: u64 = 33;

pub(super) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub(super) const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

const KEY: COLORREF = rgb(0, 0, 0);
const SHADOW: COLORREF = rgb(14, 14, 14);
const NAME: COLORREF = rgb(255, 255, 255);
const NAME_FADED: COLORREF = rgb(170, 170, 170);
const DIST: COLORREF = rgb(120, 220, 255);
const HUD: COLORREF = rgb(230, 230, 230);
const ARROW: COLORREF = rgb(255, 200, 40);
// SixM: docs/sixm/branding/BRANDING.md, "Default colours".
const SLATE: COLORREF = rgb(0x11, 0x13, 0x1E);
const CARD: COLORREF = rgb(0x19, 0x1D, 0x2C);
const SECOND: COLORREF = rgb(0xBD, 0xC1, 0xD1);
const HIGHLIGHT: COLORREF = rgb(0xFF, 0x86, 0x58);

unsafe extern "system" fn wndproc(h: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if msg == WM_NCHITTEST {
        return HTTRANSPARENT as LRESULT;
    }
    // SAFETY: the default handler for our own window.
    unsafe { DefWindowProcW(h, msg, w, l) }
}

struct Find {
    pid: u32,
    best: HWND,
    area: i64,
}

unsafe extern "system" fn enum_cb(h: HWND, l: LPARAM) -> BOOL {
    // SAFETY: `l` is the `Find` passed to EnumWindows below.
    let f = unsafe { &mut *(l as *mut Find) };
    let mut pid = 0;
    // SAFETY: a window handle from EnumWindows.
    unsafe { GetWindowThreadProcessId(h, &mut pid) };
    // SAFETY: as above.
    if pid != f.pid || unsafe { IsWindowVisible(h) } == 0 || !unsafe { GetWindow(h, GW_OWNER) }.is_null() {
        return TRUE;
    }
    let mut cls = [0u16; 64];
    // SAFETY: our buffer.
    let n = unsafe { GetClassNameW(h, cls.as_mut_ptr(), cls.len() as i32) } as usize;
    if String::from_utf16_lossy(&cls[..n]) == CLASS {
        return TRUE;
    }
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    // SAFETY: as above.
    unsafe { GetClientRect(h, &mut r) };
    let area = (r.right - r.left) as i64 * (r.bottom - r.top) as i64;
    if area > f.area {
        f.area = area;
        f.best = h;
    }
    TRUE
}

/// larp's game window: the largest visible unowned top-level window of this process.
pub(crate) fn larp_window() -> Option<HWND> { // SixM v0.6: also the screenshot capture (sixm/capture.rs)
    // SAFETY: plain call.
    let mut f = Find { pid: unsafe { GetCurrentProcessId() }, best: std::ptr::null_mut(), area: 0 };
    // SAFETY: the callback only touches `f` for the duration of the call.
    unsafe { EnumWindows(Some(enum_cb), &mut f as *mut Find as LPARAM) };
    (!f.best.is_null() && f.area >= 320 * 180).then_some(f.best)
}

pub(super) fn font(height: i32, weight: i32) -> HFONT {
    let face = wide("Segoe UI");
    // SAFETY: plain call with a NUL-terminated face name.
    unsafe {
        CreateFontW(
            -height,
            0,
            0,
            0,
            weight,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            0,
            ANTIALIASED_QUALITY as u32,
            0,
            face.as_ptr(),
        )
    }
}

struct Painter {
    dc: HDC,
    bmp: HBITMAP,
    /// SixM v0.5: the bitmap's own pixels (`w` x `h`, top row first), for in-world pages. Null without one.
    bits: *mut u32,
    old: *mut c_void,
    w: i32,
    h: i32,
    big: HFONT,
    small: HFONT,
    /// SixM v0.4: fonts for scripts' text, by pixel height (rounded to 2 px).
    fonts: std::cell::RefCell<std::collections::BTreeMap<i32, HFONT>>,
    born: std::time::Instant,
}

impl Painter {
    fn text(&self, s: &str, x: i32, y: i32, color: COLORREF, f: HFONT, centred: bool) {
        let w: Vec<u16> = s.encode_utf16().collect();
        let fmt = DT_SINGLELINE | DT_NOCLIP | DT_TOP | if centred { DT_CENTER } else { DT_LEFT };
        let (l, r) = if centred { (x - 400, x + 400) } else { (x, x + 2000) };
        // SAFETY: our memory DC and our font; DrawTextW reads `w` for its length.
        unsafe {
            SelectObject(self.dc, f);
            for (dx, dy, c) in [(1, 1, SHADOW), (-1, 1, SHADOW), (1, -1, SHADOW), (-1, -1, SHADOW), (0, 0, color)] {
                SetTextColor(self.dc, c);
                let mut rc = RECT { left: l + dx, top: y + dy, right: r + dx, bottom: y + dy + 100 };
                DrawTextW(self.dc, w.as_ptr(), w.len() as i32, &mut rc, fmt);
            }
        }
    }

    fn triangle(&self, pts: [(f32, f32); 3], color: COLORREF) {
        let p = pts.map(|(x, y)| POINT { x: x as i32, y: y as i32 });
        // SAFETY: our memory DC; brush created and deleted here.
        unsafe {
            let b = CreateSolidBrush(color);
            let ob = SelectObject(self.dc, b);
            let op = SelectObject(self.dc, GetStockObject(NULL_PEN));
            Polygon(self.dc, p.as_ptr(), 3);
            SelectObject(self.dc, op);
            SelectObject(self.dc, ob);
            DeleteObject(b);
        }
    }

    /// A script colour: pure black is the window's see-through key, so it becomes near-black.
    fn script_rgb(c: [u8; 3]) -> COLORREF {
        if c.iter().all(|v| *v < 8) {
            rgb(8, 8, 8)
        } else {
            rgb(c[0], c[1], c[2])
        }
    }

    /// SixM v0.5: draws half of an in-world page and tells the browser someone looks at it.
    fn page(&self, painter: &mut Raster, surface: u32, corners: [Vertex; 3], rgb: [u8; 3], under: bool) {
        let Some(frame) = crate::sixm::nui::look_at(surface) else { return };
        if self.bits.is_null() || self.w <= 0 || self.h <= 0 {
            return;
        }
        let (width, height) = (self.w as usize, self.h as usize);
        let pic = super::picture(self.w as f32, self.h as f32);
        // SAFETY: GdiFlush finishes GDI's own drawing into the bitmap first. `bits` is the DIB section selected
        // into our DC: 32 bits a pixel and exactly `w` x `h` (made together in `run`), alive while `self.bmp` is,
        // and only this thread draws into it, so the slice is the only access while it exists.
        let px = unsafe {
            GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, width * height)
        };
        painter.triangle(&mut Target { px, width, height, view: [pic.x, pic.y, pic.w, pic.h] }, corners, &frame, rgb, under);
    }

    /// SixM v0.4: client scripts' markers, text and rectangles for this frame.
    fn paint_scripts(&self, frame: &Frame) {
        let draws = crate::sixm::game_bridge::DRAWS.lock().map(|d| d.clone()).unwrap_or_default();
        if draws.is_empty() || !frame.in_world {
            return;
        }
        let t = self.born.elapsed().as_secs_f32();
        let mut pages = Raster::default();
        for item in script_items(&draws, frame.camera.as_ref(), self.w as f32, self.h as f32, t) {
            match item {
                ScriptItem::Page { surface, corners, rgb, under } => self.page(&mut pages, surface, corners, rgb, under),
                ScriptItem::Rect { x, y, w, h, rgb } => {
                    let rc = RECT { left: x as i32, top: y as i32, right: (x + w) as i32, bottom: (y + h) as i32 };
                    // SAFETY: our memory DC; the brush is made and deleted here.
                    unsafe {
                        let b = CreateSolidBrush(Self::script_rgb(rgb));
                        FillRect(self.dc, &rc, b);
                        DeleteObject(b);
                    }
                }
                ScriptItem::Lines { mut pts, rgb, closed } => {
                    if closed {
                        pts.push(pts[0]);
                    }
                    let p: Vec<POINT> = pts.iter().map(|(x, y)| POINT { x: *x as i32, y: *y as i32 }).collect();
                    // SAFETY: our memory DC; the pen is made and deleted here; `p` outlives the call.
                    unsafe {
                        let pen = CreatePen(PS_SOLID, 2, Self::script_rgb(rgb));
                        let op = SelectObject(self.dc, pen);
                        Polyline(self.dc, p.as_ptr(), p.len() as i32);
                        SelectObject(self.dc, op);
                        DeleteObject(pen);
                    }
                }
                ScriptItem::Area { pts, rgb } => {
                    let p: Vec<POINT> = pts.iter().map(|(x, y)| POINT { x: *x as i32, y: *y as i32 }).collect();
                    // SAFETY: our memory DC; the brush is made and deleted here; `p` outlives the call.
                    unsafe {
                        let b = CreateSolidBrush(Self::script_rgb(rgb));
                        let ob = SelectObject(self.dc, b);
                        let op = SelectObject(self.dc, GetStockObject(NULL_PEN));
                        Polygon(self.dc, p.as_ptr(), p.len() as i32);
                        SelectObject(self.dc, op);
                        SelectObject(self.dc, ob);
                        DeleteObject(b);
                    }
                }
                ScriptItem::Text { x, y, text, px, rgb, align, wrap, outline } => {
                    let size = ((px / 2.0).round() as i32 * 2).clamp(6, 200);
                    let f = *self.fonts.borrow_mut().entry(size).or_insert_with(|| font(size, FW_NORMAL as i32));
                    let w: Vec<u16> = text.encode_utf16().collect();
                    let (l, r, a) = match align {
                        Align::Centre => (x - 1000.0, x + 1000.0, DT_CENTER),
                        Align::Right => (wrap[0], wrap[1], DT_RIGHT),
                        Align::Left => (x, wrap[1].max(x + 8.0), DT_LEFT),
                    };
                    let fmt = DT_NOCLIP | DT_TOP | DT_WORDBREAK | a;
                    let colour = Self::script_rgb(rgb);
                    let passes: &[(i32, i32, COLORREF)] = if outline {
                        &[(1, 1, SHADOW), (-1, 1, SHADOW), (1, -1, SHADOW), (-1, -1, SHADOW), (0, 0, 0)]
                    } else {
                        &[(0, 0, 0)]
                    };
                    // SAFETY: our memory DC and a font we keep; DrawTextW reads `w` for its length.
                    unsafe {
                        SelectObject(self.dc, f);
                        for (dx, dy, c) in passes {
                            SetTextColor(self.dc, if *c == 0 { colour } else { *c });
                            let mut rc = RECT { left: l as i32 + dx, top: y as i32 + dy, right: r as i32 + dx, bottom: self.h + dy };
                            DrawTextW(self.dc, w.as_ptr(), w.len() as i32, &mut rc, fmt);
                        }
                    }
                }
            }
        }
    }

    fn paint(&self, frame: &Frame) {
        let rc = RECT { left: 0, top: 0, right: self.w, bottom: self.h };
        // SAFETY: our memory DC.
        unsafe {
            FillRect(self.dc, &rc, GetStockObject(BLACK_BRUSH));
            SetBkMode(self.dc, TRANSPARENT as i32);
        }
        let pic = super::picture(self.w as f32, self.h as f32);
        self.paint_scripts(frame); // SixM v0.4: under SixM's own tags and HUD
        if !frame.hud.is_empty() {
            self.text(&frame.hud, pic.x as i32 + 12, pic.y as i32 + 8, HUD, self.small, false);
        }
        if frame.in_world {
            self.chat(pic);
        }
        for item in layout(frame, self.w as f32, self.h as f32) {
            match item {
                Item::Tag { x, y, name, dist, faded } => {
                    self.triangle([(x - 7.0, y - 10.0), (x + 7.0, y - 10.0), (x, y)], ARROW);
                    self.text(&name, x as i32, y as i32 - 52, if faded { NAME_FADED } else { NAME }, self.big, true);
                    self.text(&dist, x as i32, y as i32 - 30, DIST, self.small, true);
                }
                Item::Arrow { x, y, edge, label } => {
                    let s = 12.0;
                    let (tri, tx, ty, centred) = match edge {
                        Edge::Left => ([(x - s, y), (x, y - s), (x, y + s)], x + 8.0, y - 10.0, false),
                        Edge::Right => ([(x + s, y), (x, y - s), (x, y + s)], x - 8.0 - 9.0 * label.len() as f32, y - 10.0, false),
                        Edge::Top => ([(x, y - s), (x - s, y), (x + s, y)], x, y + 6.0, true),
                        Edge::Bottom => ([(x, y + s), (x - s, y), (x + s, y)], x, y - 30.0, true),
                    };
                    self.triangle(tri, ARROW);
                    self.text(&label, tx as i32, ty as i32, NAME, self.small, centred);
                }
            }
        }
        if let Some(f) = &frame.figures {
            self.figures(f, pic);
        }
        if let Some(panel) = &frame.rejoin {
            self.rejoin(panel, pic);
        }
        if let Some(panel) = &frame.warning {
            self.warning(panel, pic);
        }
    }

    /// SixM v0.6: the newest chat lines, from the top down, as many as there is room for.
    fn chat(&self, pic: super::Rect) {
        let lines = super::chat::shown();
        if lines.is_empty() {
            return;
        }
        let (at, px) = super::chat::layout(pic);
        let size = ((px / 2.0).round() as i32 * 2).clamp(6, 200);
        let f = *self.fonts.borrow_mut().entry(size).or_insert_with(|| font(size, FW_NORMAL as i32));
        let (left, right, end) = (at.x as i32, (at.x + at.w) as i32, (at.y + at.h) as i32);
        let fmt = DT_NOCLIP | DT_TOP | DT_LEFT | DT_WORDBREAK | DT_EDITCONTROL | DT_NOPREFIX;
        // How tall each line is once it is broken up; the oldest ones give way.
        let lines: Vec<(Vec<u16>, i32)> = lines
            .iter()
            .map(|l| {
                let w: Vec<u16> = l.encode_utf16().collect();
                let mut rc = RECT { left, top: 0, right, bottom: 0 };
                // SAFETY: our memory DC and a font we keep; DrawTextW reads `w` for its length and only measures.
                let h = unsafe {
                    SelectObject(self.dc, f);
                    DrawTextW(self.dc, w.as_ptr(), w.len() as i32, &mut rc, fmt | DT_CALCRECT)
                };
                (w, h)
            })
            .collect();
        let mut skip = 0;
        while lines[skip..].iter().map(|(_, h)| h).sum::<i32>() > end - at.y as i32 && skip + 1 < lines.len() {
            skip += 1;
        }
        let mut y = at.y as i32;
        for (w, h) in &lines[skip..] {
            // SAFETY: as above.
            unsafe {
                for (dx, dy, c) in [(1, 1, SHADOW), (-1, 1, SHADOW), (1, -1, SHADOW), (-1, -1, SHADOW), (0, 0, NAME)] {
                    SetTextColor(self.dc, c);
                    let mut rc = RECT { left: left + dx, top: y + dy, right: right + dx, bottom: y + h + dy };
                    DrawTextW(self.dc, w.as_ptr(), w.len() as i32, &mut rc, fmt);
                }
            }
            y += h;
        }
    }

    /// SixM: the panel while the player is taken back to a lost server.
    fn rejoin(&self, panel: &rejoin::Panel, pic: super::Rect) {
        let l = rejoin::layout(pic);
        for (part, c) in [(l.panel, SLATE), (l.edge, HIGHLIGHT), (l.track, CARD), (l.filled(panel.held), HIGHLIGHT)] {
            self.fill(part, c);
        }
        self.mark(l.mark);
        self.line(&panel.title, l.title, l.title_px, true, NAME, false);
        self.line(&panel.line, l.line, l.line_px, false, HIGHLIGHT, false);
        self.line(rejoin::HINT, l.hint, l.hint_px, false, SECOND, false);
    }

    /// SixM v0.6: a moderator's warning.
    fn warning(&self, panel: &warning::Panel, pic: super::Rect) {
        let l = warning::layout(pic);
        for (part, c) in [(l.panel, SLATE), (l.edge, HIGHLIGHT), (l.reason_card, CARD), (l.track, CARD), (l.filled(panel.held), HIGHLIGHT)] {
            self.fill(part, c);
        }
        self.mark(l.mark);
        self.line(warning::TITLE, l.title, l.title_px, true, NAME, false);
        self.line(&panel.from(), l.by, l.by_px, false, SECOND, false);
        self.line(&panel.reason, l.reason, l.reason_px, false, NAME, true);
        self.line(warning::HINT, l.hint, l.hint_px, false, HIGHLIGHT, false);
    }

    /// SixM's split six.
    fn mark(&self, at: super::Rect) {
        for (points, c) in MARK.iter().zip([NAME, NAME, SLATE]) {
            let p: Vec<POINT> = points.iter().map(|(x, y)| POINT { x: (at.x + x * at.w / 100.0) as i32, y: (at.y + y * at.h / 100.0) as i32 }).collect();
            // SAFETY: our memory DC; the brush is made and deleted here; `p` outlives the call.
            unsafe {
                let b = CreateSolidBrush(c);
                let ob = SelectObject(self.dc, b);
                let op = SelectObject(self.dc, GetStockObject(NULL_PEN));
                Polygon(self.dc, p.as_ptr(), p.len() as i32);
                SelectObject(self.dc, op);
                SelectObject(self.dc, ob);
                DeleteObject(b);
            }
        }
    }

    /// Text in `at`, cut with an ellipsis where it doesn't fit: one line, or as many as there is room for.
    fn line(&self, text: &str, at: super::Rect, px: f32, bold: bool, c: COLORREF, wrap: bool) {
        // Wine reads an empty text's pointer.
        if text.is_empty() {
            return;
        }
        let w: Vec<u16> = text.encode_utf16().collect();
        let mut rc = RECT { left: at.x as i32, top: at.y as i32, right: (at.x + at.w) as i32, bottom: (at.y + at.h) as i32 };
        let how = if wrap { DT_WORDBREAK | DT_EDITCONTROL } else { DT_SINGLELINE | DT_VCENTER };
        // SAFETY: our memory DC and a font made and deleted here; DrawTextW reads `w` for its length.
        unsafe {
            let f = font(px as i32, if bold { FW_BOLD } else { FW_NORMAL } as i32);
            let old = SelectObject(self.dc, f);
            SetTextColor(self.dc, c);
            DrawTextW(self.dc, w.as_ptr(), w.len() as i32, &mut rc, DT_LEFT | how | DT_END_ELLIPSIS | DT_NOPREFIX);
            SelectObject(self.dc, old);
            DeleteObject(f);
        }
    }

    /// SixM: `resmon`, `netgraph` and the frame time.
    fn figures(&self, f: &figures::Figures, pic: super::Rect) {
        let l = figures::layout(pic, f.rows.len());
        self.fill(l.panel, SLATE);
        self.fill(l.edge, HIGHLIGHT);
        for bold in [false, true] {
            // SAFETY: our memory DC and a font made and deleted here; DrawTextW reads `w` for its length.
            unsafe {
                let font = font(l.px as i32, if bold { FW_BOLD } else { FW_NORMAL } as i32);
                let old = SelectObject(self.dc, font);
                for (row, cells) in f.rows.iter().zip(&l.rows).filter(|(r, _)| r.head == bold) {
                    SetTextColor(self.dc, if row.head { SECOND } else if row.hot { HIGHLIGHT } else { NAME });
                    for (i, (text, at)) in row.cells.iter().zip(cells).enumerate().filter(|(_, (t, _))| !t.is_empty()) {
                        let w: Vec<u16> = text.encode_utf16().collect();
                        let mut rc = RECT { left: at.x as i32, top: at.y as i32, right: (at.x + at.w) as i32, bottom: (at.y + at.h) as i32 };
                        DrawTextW(self.dc, w.as_ptr(), w.len() as i32, &mut rc, if i == 0 { DT_LEFT } else { DT_RIGHT } | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX);
                    }
                }
                SelectObject(self.dc, old);
                DeleteObject(font);
            }
        }
    }

    fn fill(&self, r: super::Rect, c: COLORREF) {
        let rc = RECT { left: r.x as i32, top: r.y as i32, right: (r.x + r.w) as i32, bottom: (r.y + r.h) as i32 };
        // SAFETY: our memory DC; the brush is made and deleted here.
        unsafe {
            let b = CreateSolidBrush(c);
            FillRect(self.dc, &rc, b);
            DeleteObject(b);
        }
    }
}

/// Starts the overlay thread. It finds larp's window on its own (retrying), so it can start early.
pub fn start(frame: Arc<Mutex<Frame>>, log: impl Fn(String) + Send + 'static) {
    let spawned = std::thread::Builder::new().name("revived-overlay".into()).spawn(move || run(frame, log));
    if spawned.is_err() {
        // Nothing to draw with; the rest of ReVIved carries on.
    }
}

fn run(frame: Arc<Mutex<Frame>>, log: impl Fn(String)) {
    // SAFETY: plain calls; the class lives for the process.
    let inst = unsafe { GetModuleHandleW(std::ptr::null()) };
    let class = wide(CLASS);
    let wc = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(wndproc),
        hInstance: inst,
        lpszClassName: class.as_ptr(),
        ..unsafe { std::mem::zeroed() }
    };
    // SAFETY: a filled-in class.
    if unsafe { RegisterClassExW(&wc) } == 0 {
        log("overlay: RegisterClassExW failed; no overlay".into());
        return;
    }
    let owner = loop {
        if let Some(h) = larp_window() {
            break h;
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    let title = wide("SixM overlay"); // SixM: name
    // SAFETY: our class; owned by larp's window.
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class.as_ptr(),
            title.as_ptr(),
            WS_POPUP,
            0,
            0,
            16,
            16,
            owner,
            std::ptr::null_mut(),
            inst,
            std::ptr::null(),
        )
    };
    if hwnd.is_null() {
        log("overlay: CreateWindowExW failed; no overlay".into());
        return;
    }
    // SAFETY: our window.
    unsafe { SetLayeredWindowAttributes(hwnd, KEY, 0, LWA_COLORKEY) };
    log(format!("overlay: window over larp's window {owner:p} (owned, click-through)"));

    // SAFETY: our window's DC for the thread's lifetime.
    let screen_dc = unsafe { GetDC(hwnd) };
    let mut p = Painter {
        // SAFETY: plain calls.
        dc: unsafe { CreateCompatibleDC(screen_dc) },
        bmp: std::ptr::null_mut(),
        bits: std::ptr::null_mut(),
        old: std::ptr::null_mut(),
        w: 0,
        h: 0,
        big: font(22, FW_BOLD as i32),
        small: font(17, FW_NORMAL as i32),
        fonts: Default::default(),
        born: std::time::Instant::now(),
    };
    let mut shown = false;
    let mut msg: MSG = unsafe { std::mem::zeroed() };
    loop {
        // SAFETY: our thread's message queue.
        while unsafe { PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) } != 0 {
            // SAFETY: a message we just took.
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        // SAFETY: plain calls on window handles.
        if unsafe { IsWindow(owner) } == 0 {
            log("overlay: larp's window is gone".into());
            break;
        }
        let fg = unsafe { GetForegroundWindow() };
        let mut fg_pid = 0;
        // SAFETY: plain call.
        unsafe { GetWindowThreadProcessId(fg, &mut fg_pid) };
        let mut rc = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        let mut tl = POINT { x: 0, y: 0 };
        // SAFETY: plain calls.
        let visible = unsafe {
            GetClientRect(owner, &mut rc);
            ClientToScreen(owner, &mut tl);
            fg_pid == GetCurrentProcessId() && IsIconic(owner) == 0 && IsWindowVisible(owner) != 0
        };
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
        let f = frame.lock().map(|f| f.clone()).unwrap_or_default();
        if !visible || f.is_blank() || w < 64 || h < 64 {
            if shown {
                // SAFETY: our window.
                unsafe { ShowWindow(hwnd, SW_HIDE) };
                shown = false;
            }
            std::thread::sleep(Duration::from_millis(100));
            continue;
        }
        if (w, h) != (p.w, p.h) {
            // SAFETY: our DCs and bitmaps.
            unsafe {
                if !p.bmp.is_null() {
                    SelectObject(p.dc, p.old);
                    DeleteObject(p.bmp);
                }
                // SixM v0.5: a bitmap whose pixels we can reach, top row first (negative height).
                let mut info: BITMAPINFO = std::mem::zeroed();
                info.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..info.bmiHeader };
                let mut bits = std::ptr::null_mut();
                p.bmp = CreateDIBSection(screen_dc, &info, DIB_RGB_COLORS, &mut bits, std::ptr::null_mut(), 0);
                p.bits = if p.bmp.is_null() { std::ptr::null_mut() } else { bits.cast() };
                p.old = SelectObject(p.dc, p.bmp);
            }
            p.w = w;
            p.h = h;
        }
        p.paint(&f);
        // SAFETY: our window and DCs.
        unsafe {
            SetWindowPos(hwnd, std::ptr::null_mut(), tl.x, tl.y, w, h, SWP_NOACTIVATE | SWP_NOZORDER | SWP_SHOWWINDOW);
            BitBlt(screen_dc, 0, 0, w, h, p.dc, 0, 0, SRCCOPY);
        }
        shown = true;
        std::thread::sleep(Duration::from_millis(FRAME_MS));
    }
    // SAFETY: our objects.
    unsafe {
        ReleaseDC(hwnd, screen_dc);
        DeleteDC(p.dc);
    }
}
