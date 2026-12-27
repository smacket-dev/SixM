//! SixM v0.5: the on-screen text box scripts open with `DisplayOnscreenKeyboard`.
//!
//! This file is the layout (plain math, tested on any OS) and the handle the script side holds ([`Open`]). The box
//! itself is `text_box_win.rs`: a window of ours over the game with one of Windows' own text fields in it, so typing,
//! the caret, selecting, the clipboard and input methods (Chinese, Japanese, Korean) work as everywhere in Windows.
//! It is the foreground window while it is up, so the game gets no key presses.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use sixm_lua_client::{TextBoxEnd, TextBoxSpec};

use super::Rect;

#[cfg(windows)]
#[path = "text_box_win.rs"]
pub(super) mod win;

/// Set while a box is up: SixM's own menu, key mappings and push-to-talk leave the keys alone.
static OPEN: AtomicBool = AtomicBool::new(false);

/// Whether a text box is up.
pub fn open() -> bool {
    OPEN.load(Relaxed)
}

/// Between the script side and the box's thread.
#[derive(Default)]
struct Shared {
    /// The script side is done with it.
    close: AtomicBool,
    /// ... and a browser page gets the keyboard, not the game.
    to_page: AtomicBool,
    end: Mutex<Option<TextBoxEnd>>,
}

/// An open text box. Dropping it closes it.
pub struct Open(Arc<Shared>);

impl Open {
    /// Opens a box over the game. What becomes of it comes from [`Open::ended`].
    pub fn new(spec: &TextBoxSpec) -> Result<Self, String> {
        if super::console::open() {
            return Err("the player is in SixM's console".into());
        }
        let shared = Arc::new(Shared::default());
        #[cfg(windows)]
        win::start(spec.clone(), shared.clone())?;
        #[cfg(not(windows))]
        let _ = spec;
        OPEN.store(true, Relaxed);
        Ok(Self(shared))
    }

    /// How it ended, once it has.
    pub fn ended(&self) -> Option<TextBoxEnd> {
        self.0.end.lock().ok()?.take()
    }

    pub fn close(self, to_page: bool) {
        self.0.to_page.store(to_page, Relaxed);
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // Read by the box's thread within one of its timer ticks.
        self.0.close.store(true, std::sync::atomic::Ordering::Release);
        OPEN.store(false, Relaxed);
    }
}

/// Where the parts of the box go, in client pixels of the game's window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub panel: Rect,
    /// SixM's split six, left of the title.
    pub mark: Rect,
    /// One or two lines.
    pub title: Rect,
    /// The field's background; the text sits in `edit`.
    pub field: Rect,
    pub edit: Rect,
    /// "Enter: accept   Esc: cancel".
    pub hint: Rect,
    /// How many characters are left.
    pub count: Rect,
    /// Text heights.
    pub title_px: f32,
    pub text_px: f32,
    pub small_px: f32,
}

/// Lays the box out in the middle of the game's picture. `lines`: how many the title takes (1 or 2).
pub fn layout(pic: Rect, lines: u32) -> Layout {
    // Sizes are for a 1080 pixel high picture; small windows keep the text readable.
    let s = (pic.h / 1080.0).clamp(0.7, 4.0);
    let w = (640.0 * s).min(pic.w - 16.0).max(1.0);
    let pad = 24.0 * s;
    let title_h = 32.0 * s * lines.clamp(1, 2) as f32;
    let h = pad + title_h + 16.0 * s + 48.0 * s + 14.0 * s + 22.0 * s + 18.0 * s;
    let panel = Rect { x: (pic.x + (pic.w - w) / 2.0).round(), y: (pic.y + (pic.h - h) / 2.0).round(), w, h };
    let (left, inner) = (panel.x + pad, w - 2.0 * pad);
    let mark = Rect { x: left, y: panel.y + pad, w: 32.0 * s, h: 32.0 * s };
    let title_x = left + 44.0 * s;
    let title = Rect { x: title_x, y: panel.y + pad, w: (left + inner - title_x).max(1.0), h: title_h };
    let field = Rect { x: left, y: title.y + title.h + 16.0 * s, w: inner, h: 48.0 * s };
    let text_px = 22.0 * s;
    let line = text_px * 1.4;
    let edit = Rect { x: field.x + 14.0 * s, y: field.y + (field.h - line) / 2.0, w: field.w - 28.0 * s, h: line };
    let foot = field.y + field.h + 14.0 * s;
    let count_w = 110.0 * s;
    let hint = Rect { x: left, y: foot, w: inner - count_w, h: 22.0 * s };
    let count = Rect { x: left + inner - count_w, y: foot, w: count_w, h: 22.0 * s };
    Layout { panel, mark, title, field, edit, hint, count, title_px: 24.0 * s, text_px, small_px: 16.0 * s }
}

/// The split six (docs/sixm/branding/logo.svg) in a 100 x 100 square: its tip, its base, and the base's hole.
pub const MARK: [&[(f32, f32)]; 3] = [
    &[(48.0, 3.0), (71.0, 3.0), (56.0, 28.0), (25.0, 42.0)],
    &[(19.0, 52.0), (71.0, 29.0), (92.0, 95.0), (9.0, 95.0), (5.0, 84.0)],
    &[(32.0, 78.0), (68.0, 78.0), (61.0, 58.0), (39.0, 68.0)],
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::picture;

    fn inside(a: Rect, b: Rect) -> bool {
        a.x >= b.x - 0.01 && a.y >= b.y - 0.01 && a.x + a.w <= b.x + b.w + 0.01 && a.y + a.h <= b.y + b.h + 0.01
    }

    #[test]
    fn the_box_sits_in_the_middle_of_the_picture_at_every_size() {
        for (w, h) in [(1920.0, 1080.0), (2560.0, 1080.0), (1920.0, 1200.0), (3840.0, 2160.0), (1280.0, 720.0), (640.0, 360.0)] {
            let pic = picture(w, h);
            for lines in [1, 2] {
                let l = layout(pic, lines);
                assert!(inside(l.panel, pic), "{w}x{h}: {l:?}");
                assert!(((l.panel.x + l.panel.w / 2.0) - w / 2.0).abs() <= 1.0 && ((l.panel.y + l.panel.h / 2.0) - h / 2.0).abs() <= 1.0);
                for part in [l.mark, l.title, l.field, l.hint, l.count] {
                    assert!(inside(part, l.panel), "{w}x{h}: {part:?} in {:?}", l.panel);
                }
                assert!(inside(l.edit, l.field));
                // Nothing covers anything else.
                assert!(l.mark.x + l.mark.w <= l.title.x && l.title.y + l.title.h <= l.field.y && l.field.y + l.field.h <= l.hint.y);
                assert!(l.hint.x + l.hint.w <= l.count.x + 0.01);
                assert!(l.edit.h > l.text_px && l.small_px >= 11.0);
            }
        }
    }

    #[test]
    fn sizes_follow_the_picture_and_a_long_title_gets_a_second_line() {
        let hd = layout(picture(1920.0, 1080.0), 1);
        assert_eq!((hd.panel.w, hd.panel.x, hd.text_px), (640.0, 640.0, 22.0));
        assert_eq!(layout(picture(3840.0, 2160.0), 1).panel.w, 1280.0);
        let two = layout(picture(1920.0, 1080.0), 2);
        assert_eq!(two.panel.h - hd.panel.h, 32.0);
        assert_eq!(two.field.y - two.title.y, hd.field.y - hd.title.y + 32.0);
    }
}
