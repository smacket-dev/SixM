//! SixM v0.6: captures what the player sees, for a screenshot a server operator asked for (the player is told
//! first: `sixm_lua_client::captures`).
//!
//! It copies the game window's client area from the screen with GDI (`BitBlt` with `CAPTUREBLT`, so SixM's own
//! overlay window is in it too, as the player sees it). This works for windowed and borderless games, which the
//! desktop composes. An exclusive full-screen game may come back black; the caller reports that to the server
//! instead of sending a black picture. Nothing is read from game memory.

use std::sync::atomic::{AtomicIsize, Ordering};

use sixm_lua_client::Frame;
use windows_sys::Win32::Foundation::{POINT, RECT};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, ClientToScreen, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, ScreenToClient, SelectObject,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, SRCCOPY,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetClientRect, GetCursorPos, IsIconic, IsWindow};

/// Largest window captured (8K); bigger ones are refused rather than allocating hundreds of MiB.
const MAX_SIDE: i32 = 7680;

/// The mouse cursor in pixels from the top left corner of the game window's client area.
pub fn cursor() -> Option<(i32, i32)> {
    // Scripts may ask every frame, and finding the window looks at every window on the desktop.
    static WINDOW: AtomicIsize = AtomicIsize::new(0);
    let mut hwnd = WINDOW.load(Ordering::Relaxed) as windows_sys::Win32::Foundation::HWND;
    // SAFETY: IsWindow takes any value, a closed window's too.
    if hwnd.is_null() || unsafe { IsWindow(hwnd) } == 0 {
        hwnd = crate::overlay::win::larp_window()?;
        WINDOW.store(hwnd as isize, Ordering::Relaxed);
    }
    let mut at = POINT { x: 0, y: 0 };
    // SAFETY: both calls only write to our own POINT; a window closed since then makes the second one fail.
    let ok = unsafe { GetCursorPos(&mut at) != 0 && ScreenToClient(hwnd, &mut at) != 0 };
    ok.then_some((at.x, at.y))
}

/// The game window's client area as it is on screen now.
pub fn screen() -> Result<Frame, String> {
    // SixM v0.4: what the player types there is theirs. Windows leaves it out of the picture by itself since 10 2004.
    if crate::overlay::console::would_be_captured() {
        return Err("the player has SixM's console open".into());
    }
    let hwnd = crate::overlay::win::larp_window().ok_or("the game's window wasn't found")?;
    // SAFETY: `hwnd` is a window handle EnumWindows just gave us; these calls only read it.
    if unsafe { IsIconic(hwnd) } != 0 {
        return Err("the game is minimised".into());
    }
    let mut r = RECT { left: 0, top: 0, right: 0, bottom: 0 };
    let mut at = POINT { x: 0, y: 0 };
    // SAFETY: as above, with our own out-structs.
    let ok = unsafe { GetClientRect(hwnd, &mut r) != 0 && ClientToScreen(hwnd, &mut at) != 0 };
    let (w, h) = (r.right - r.left, r.bottom - r.top);
    if !ok || w <= 0 || h <= 0 {
        return Err("the game's window has no size".into());
    }
    if w > MAX_SIDE || h > MAX_SIDE {
        return Err(format!("the game's window is too large to capture ({w}x{h})"));
    }
    let mut bgra = vec![0u8; w as usize * h as usize * 4];
    // SAFETY: every GDI object made here is released below on every path; `bgra` holds exactly w*h 32-bit pixels,
    // the size GetDIBits writes for a top-down (negative height) 32-bit DIB of w x h.
    let lines = unsafe {
        let screen = GetDC(std::ptr::null_mut());
        if screen.is_null() {
            return Err("no screen device context".into());
        }
        let mem = CreateCompatibleDC(screen);
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let mut lines = 0;
        if !mem.is_null() && !bmp.is_null() {
            let old = SelectObject(mem, bmp);
            if BitBlt(mem, 0, 0, w, h, screen, at.x, at.y, SRCCOPY | CAPTUREBLT) != 0 {
                let mut bi: BITMAPINFO = std::mem::zeroed();
                bi.bmiHeader = BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..std::mem::zeroed()
                };
                SelectObject(mem, old);
                lines = GetDIBits(mem, bmp, 0, h as u32, bgra.as_mut_ptr().cast(), &mut bi, DIB_RGB_COLORS);
            } else {
                SelectObject(mem, old);
            }
        }
        if !bmp.is_null() {
            DeleteObject(bmp);
        }
        if !mem.is_null() {
            DeleteDC(mem);
        }
        ReleaseDC(std::ptr::null_mut(), screen);
        lines
    };
    if lines != h {
        return Err("the screen couldn't be copied".into());
    }
    let mut rgb = Vec::with_capacity(w as usize * h as usize * 3);
    for px in bgra.chunks_exact(4) {
        rgb.extend_from_slice(&[px[2], px[1], px[0]]);
    }
    Ok(Frame { width: w as u32, height: h as u32, rgb })
}
