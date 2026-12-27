//! The player's figures in the top right corner (`resmon`, `cl_drawfps`, `cl_drawperf`, `netgraph`; `sixm::perf` fills
//! them in). This file is the layout, plain math tested on any OS; `win.rs` paints it, also with the overlay turned off.

use super::Rect;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    /// A name, and two figures.
    pub cells: [String; 3],
    pub head: bool,
    /// A resource over its time or memory limit.
    pub hot: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Figures {
    pub rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub panel: Rect,
    /// The coloured edge on top.
    pub edge: Rect,
    /// Each row's three cells.
    pub rows: Vec<[Rect; 3]>,
    pub px: f32,
}

/// Lays `n` rows out in the top right corner of the game's picture.
pub fn layout(pic: Rect, n: usize) -> Layout {
    let s = (pic.h / 1080.0).clamp(0.7, 4.0);
    let (w, line, pad) = ((380.0 * s).min(pic.w - 16.0).max(1.0), 24.0 * s, 12.0 * s);
    // As many rows as the picture holds.
    let n = n.min(((pic.h - 32.0 * s - 2.0 * pad) / line).max(0.0) as usize);
    let panel = Rect { x: pic.x + pic.w - w - 8.0, y: pic.y + 16.0 * s, w, h: n as f32 * line + 2.0 * pad };
    let inner = w - 2.0 * pad;
    let rows = (0..n)
        .map(|i| {
            let y = panel.y + pad + i as f32 * line;
            let cell = |from: f32, to: f32| Rect { x: panel.x + pad + inner * from, y, w: inner * (to - from), h: line };
            [cell(0.0, 0.48), cell(0.48, 0.73), cell(0.73, 1.0)]
        })
        .collect();
    Layout { panel, edge: Rect { h: 3.0 * s, ..panel }, rows, px: 16.0 * s }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::overlay::{picture, Frame};

    #[test]
    fn the_figures_fit_the_picture() {
        for (w, h) in [(1920.0, 1080.0), (2560.0, 1080.0), (3840.0, 2160.0), (640.0, 360.0), (200.0, 120.0)] {
            let pic = picture(w, h);
            for n in [1, 6, 20] {
                let l = layout(pic, n);
                assert!(l.panel.x >= pic.x && l.panel.x + l.panel.w <= pic.x + pic.w && l.panel.y + l.panel.h <= pic.y + pic.h, "{w}x{h}, {n}: {l:?}");
                assert!(l.rows.len() <= n && l.rows.iter().flatten().all(|c| c.x + c.w <= l.panel.x + l.panel.w && c.y + c.h <= l.panel.y + l.panel.h + 0.01));
            }
        }
        assert_eq!(layout(picture(1920.0, 1080.0), 19).rows.len(), 19);
    }

    #[test]
    fn the_window_shows_for_the_figures_alone() {
        assert!(!Frame { figures: Some(Figures::default()), ..Default::default() }.is_blank());
    }
}
