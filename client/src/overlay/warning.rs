//! SixM v0.6: a moderator's warning in the middle of the screen, until the player confirms it
//! (docs/sixm/player-records.md). This file is the layout, plain math tested on any OS; `win.rs` paints it, also with the
//! overlay turned off. The game keeps its input: the panel only says which key to hold.

use super::Rect;

pub const TITLE: &str = "You have been warned";
/// The keys `sixm::input::panel_key_down` reads.
pub const HINT: &str = "Hold Backspace, or View on a controller, for 3 seconds to confirm that you read this";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Panel {
    /// The moderator, as the server names them.
    pub by: String,
    pub reason: String,
    /// How long the key has been held, 0..1 of what it takes.
    pub held: f32,
}

impl Panel {
    pub fn from(&self) -> String {
        if self.by.is_empty() {
            "From this server's moderators".into()
        } else {
            format!("From {}", self.by)
        }
    }
}

/// Where the parts go, in client pixels of the game's window.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Layout {
    pub panel: Rect,
    /// The coloured edge along the top.
    pub edge: Rect,
    /// SixM's split six.
    pub mark: Rect,
    pub title: Rect,
    pub by: Rect,
    /// Behind the reason.
    pub reason_card: Rect,
    /// Several lines.
    pub reason: Rect,
    pub hint: Rect,
    /// The bar along the bottom that fills while the key is held.
    pub track: Rect,
    pub title_px: f32,
    pub by_px: f32,
    pub reason_px: f32,
    pub hint_px: f32,
}

impl Layout {
    pub fn filled(&self, held: f32) -> Rect {
        Rect { w: self.track.w * held.clamp(0.0, 1.0), ..self.track }
    }
}

/// Lays the panel out in the middle of the game's picture.
pub fn layout(pic: Rect) -> Layout {
    // Sizes are for a 1080 pixel high picture; small windows keep the text readable.
    let s = (pic.h / 1080.0).clamp(0.7, 4.0);
    let (w, h) = ((760.0 * s).min(pic.w - 16.0).max(1.0), 344.0 * s);
    let panel = Rect { x: (pic.x + (pic.w - w) / 2.0).round(), y: (pic.y + (pic.h - h) / 2.0).round(), w, h };
    let mark = Rect { x: panel.x + 28.0 * s, y: panel.y + 30.0 * s, w: 60.0 * s, h: 60.0 * s };
    let row = |x: f32, y: f32, h: f32| Rect { x, y: panel.y + y * s, w: (panel.x + w - 28.0 * s - x).max(1.0), h: h * s };
    let beside = mark.x + mark.w + 22.0 * s;
    let card = row(panel.x + 28.0 * s, 112.0, 156.0);
    Layout {
        panel,
        edge: Rect { h: 5.0 * s, ..panel },
        mark,
        title: row(beside, 24.0, 42.0),
        by: row(beside, 66.0, 28.0),
        reason_card: card,
        reason: Rect { x: card.x + 16.0 * s, y: card.y + 12.0 * s, w: (card.w - 32.0 * s).max(1.0), h: card.h - 24.0 * s },
        hint: row(panel.x + 28.0 * s, 286.0, 28.0),
        track: Rect { y: panel.y + h - 8.0 * s, h: 8.0 * s, ..panel },
        title_px: 31.0 * s,
        by_px: 19.0 * s,
        reason_px: 24.0 * s,
        hint_px: 18.0 * s,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::{picture, Frame};

    #[test]
    fn the_panel_fits_the_picture_and_its_parts_do_not_overlap() {
        let inside = |a: Rect, b: Rect| a.x >= b.x - 0.01 && a.y >= b.y - 0.01 && a.x + a.w <= b.x + b.w + 0.01 && a.y + a.h <= b.y + b.h + 0.01;
        for (w, h) in [(1920.0, 1080.0), (2560.0, 1080.0), (1920.0, 1200.0), (3840.0, 2160.0), (1280.0, 720.0), (640.0, 360.0)] {
            let pic = picture(w, h);
            let l = layout(pic);
            assert!(inside(l.panel, pic), "{w}x{h}: {l:?}");
            for part in [l.edge, l.mark, l.title, l.by, l.reason_card, l.hint, l.track, l.filled(0.5), l.filled(7.0)] {
                assert!(inside(part, l.panel), "{w}x{h}: {part:?}");
            }
            assert!(inside(l.reason, l.reason_card));
            let rows = [l.edge, l.title, l.by, l.reason_card, l.hint, l.track];
            assert!(rows.windows(2).all(|r| r[0].y + r[0].h <= r[1].y + 0.01), "{w}x{h}");
            // Four lines of it, which is what the longest reason takes.
            assert!(l.reason.h >= 4.0 * 1.2 * l.reason_px);
        }
    }

    #[test]
    fn it_shows_outside_the_world_and_with_the_overlay_off() {
        let f = Frame { warning: Some(Panel::default()), ..Frame::default() };
        assert!(!f.is_blank());
        assert_eq!(Panel { by: "Mo".into(), ..Panel::default() }.from(), "From Mo");
    }
}
