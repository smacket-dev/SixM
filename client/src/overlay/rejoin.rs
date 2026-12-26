//! SixM: the panel at the top of the screen while the player is taken back to a server that restarted or went silent
//! (docs/sixm/monitoring.md). This file is the layout, plain math tested on any OS; `win.rs` paints it, also with the
//! overlay turned off. The game keeps its input: the panel only says which key to hold to stop.

use super::Rect;

/// The keys `sixm::input::stop_rejoin_down` reads.
pub const HINT: &str = "Hold Backspace, or View on a controller, to stop";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Panel {
    /// Why the session ended.
    pub title: String,
    /// The countdown, or what the join is waiting for.
    pub line: String,
    /// How long the stop key has been held, 0..1 of what it takes.
    pub held: f32,
}

/// Where the parts go, in client pixels of the game's window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub panel: Rect,
    /// The coloured edge on the left.
    pub edge: Rect,
    /// SixM's split six.
    pub mark: Rect,
    pub title: Rect,
    pub line: Rect,
    pub hint: Rect,
    /// The bar along the bottom that fills while the stop key is held.
    pub track: Rect,
    pub title_px: f32,
    pub line_px: f32,
    pub hint_px: f32,
}

impl Layout {
    pub fn filled(&self, held: f32) -> Rect {
        Rect { w: self.track.w * held.clamp(0.0, 1.0), ..self.track }
    }
}

/// Lays the panel out at the top of the game's picture, in the middle.
pub fn layout(pic: Rect) -> Layout {
    // Sizes are for a 1080 pixel high picture; small windows keep the text readable.
    let s = (pic.h / 1080.0).clamp(0.7, 4.0);
    let (w, h) = ((560.0 * s).min(pic.w - 16.0).max(1.0), 124.0 * s);
    let panel = Rect { x: (pic.x + (pic.w - w) / 2.0).round(), y: (pic.y + 48.0 * s).round(), w, h };
    let mark = Rect { x: panel.x + 24.0 * s, y: panel.y + 34.0 * s, w: 52.0 * s, h: 52.0 * s };
    let x = mark.x + mark.w + 20.0 * s;
    let row = |y: f32, h: f32| Rect { x, y: panel.y + y * s, w: (panel.x + w - 20.0 * s - x).max(1.0), h: h * s };
    Layout {
        panel,
        edge: Rect { w: 5.0 * s, ..panel },
        mark,
        title: row(14.0, 34.0),
        line: row(48.0, 32.0),
        hint: row(82.0, 24.0),
        track: Rect { x: panel.x + 5.0 * s, y: panel.y + h - 5.0 * s, w: w - 5.0 * s, h: 5.0 * s },
        title_px: 24.0 * s,
        line_px: 21.0 * s,
        hint_px: 16.0 * s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::{picture, Frame};

    fn inside(a: Rect, b: Rect) -> bool {
        a.x >= b.x - 0.01 && a.y >= b.y - 0.01 && a.x + a.w <= b.x + b.w + 0.01 && a.y + a.h <= b.y + b.h + 0.01
    }

    #[test]
    fn the_panel_fits_the_picture_and_its_rows_do_not_overlap() {
        for (w, h) in [(1920.0, 1080.0), (2560.0, 1080.0), (1920.0, 1200.0), (3840.0, 2160.0), (1280.0, 720.0), (640.0, 360.0)] {
            let pic = picture(w, h);
            let l = layout(pic);
            assert!(inside(l.panel, pic), "{w}x{h}: {l:?}");
            assert!(((l.panel.x + l.panel.w / 2.0) - w / 2.0).abs() <= 1.0);
            for part in [l.edge, l.mark, l.title, l.line, l.hint, l.track, l.filled(0.5), l.filled(7.0)] {
                assert!(inside(part, l.panel), "{w}x{h}: {part:?}");
            }
            assert!(l.title.y + l.title.h <= l.line.y + 0.01 && l.line.y + l.line.h <= l.hint.y + 0.01 && l.hint.y + l.hint.h <= l.track.y);
            assert_eq!(l.filled(0.0).w, 0.0);
        }
    }

    #[test]
    fn with_the_overlay_off_the_window_shows_only_for_the_panel() {
        let mut f = Frame::default();
        assert!(f.is_blank());
        f.rejoin = Some(Panel::default());
        assert!(!f.is_blank());
    }
}
