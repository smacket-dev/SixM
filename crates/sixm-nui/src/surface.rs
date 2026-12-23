//! SixM v0.5: the pictures of in-world pages (FiveM's DUI), between the browser that draws them and the
//! overlay that shows them, and the frame budget that keeps them cheap.
//!
//! - **Only what is looked at costs anything.** The overlay says which surfaces it drew ([`Surfaces::want`]);
//!   one that nobody drew for [`IDLE_MS`] is hidden, so its browser stops rendering and nothing is copied.
//! - **A shared copy budget.** New pictures are copied from the GPU at most every [`FRAME_MS`] per surface
//!   and [`PIXELS_PER_SECOND`] over all of them, the longest-waiting first, so more or larger surfaces lower
//!   each other's frame rate and not the game's.
//!
//! No I/O and no clock: callers pass the time.

use std::collections::BTreeMap;
use std::sync::Arc;

/// A surface nobody drew for this long is hidden.
pub const IDLE_MS: u64 = 1_000;
/// The least time between two pictures of one surface (30 a second).
pub const FRAME_MS: u64 = 33;
/// Pixels copied a second, over all surfaces: one 1920x1080 page at 30 pictures a second, or more smaller ones.
pub const PIXELS_PER_SECOND: u64 = 1920 * 1080 * 30;
/// Unspent budget kept for later: a tenth of a second.
const BURST: i64 = (PIXELS_PER_SECOND / 10) as i64;

/// One level of a picture: `0xAARRGGBB` pixels, premultiplied, top row first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Level {
    pub width: u32,
    pub height: u32,
    pub px: Vec<u32>,
}

/// A page's picture with smaller copies of itself, so a far-away screen stays readable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    levels: Vec<Level>,
}

impl Frame {
    /// `None` unless `px` holds exactly `width` x `height` pixels.
    pub fn new(width: u32, height: u32, px: Vec<u32>) -> Option<Self> {
        if width == 0 || height == 0 || px.len() != width as usize * height as usize {
            return None;
        }
        let mut levels = vec![Level { width, height, px }];
        while let Some(l) = levels.last().filter(|l| l.width.min(l.height) >= 32) {
            let next = halve(l);
            levels.push(next);
        }
        Some(Self { levels })
    }

    pub fn full(&self) -> &Level {
        &self.levels[0]
    }

    /// The level to use where `ratio` picture pixels (by area) fall on one screen pixel.
    pub fn level(&self, ratio: f64) -> &Level {
        let n = if ratio.is_finite() && ratio > 1.0 { (ratio.log2() / 2.0).round() as usize } else { 0 };
        &self.levels[n.min(self.levels.len() - 1)]
    }
}

fn halve(l: &Level) -> Level {
    let (w, h) = (l.width as usize / 2, l.height as usize / 2);
    let stride = l.width as usize;
    let mut px = Vec::with_capacity(w * h);
    for y in 0..h {
        let (a, b) = (&l.px[y * 2 * stride..][..stride], &l.px[(y * 2 + 1) * stride..][..stride]);
        for x in 0..w {
            // Four pixels, two channels at a time (each sum fits its 16 bits).
            let four = [a[x * 2], a[x * 2 + 1], b[x * 2], b[x * 2 + 1]];
            let even: u32 = four.iter().map(|p| p & 0x00FF_00FF).sum::<u32>() + 0x0002_0002;
            let odd: u32 = four.iter().map(|p| (p >> 8) & 0x00FF_00FF).sum::<u32>() + 0x0002_0002;
            px.push((even >> 2) & 0x00FF_00FF | ((odd >> 2) & 0x00FF_00FF) << 8);
        }
    }
    Level { width: w as u32, height: h as u32, px }
}

#[derive(Debug, Default)]
struct Entry {
    frame: Option<Arc<Frame>>,
    wanted: u64,
    copied: Option<u64>,
}

/// The open surfaces' pictures and the budget. Shared by the browser thread and the overlay's.
#[derive(Debug)]
pub struct Surfaces {
    map: BTreeMap<u32, Entry>,
    tokens: i64,
    filled: u64,
}

impl Surfaces {
    pub const fn new() -> Self {
        Self { map: BTreeMap::new(), tokens: BURST, filled: 0 }
    }

    /// A surface opened. It counts as wanted, so its first picture is ready early.
    pub fn open(&mut self, id: u32, now: u64) {
        self.map.insert(id, Entry { wanted: now, ..Entry::default() });
    }

    /// Its picture is freed.
    pub fn close(&mut self, id: u32) {
        self.map.remove(&id);
    }

    /// The overlay draws surface `id` now: its newest picture, if there is one yet.
    pub fn want(&mut self, id: u32, now: u64) -> Option<Arc<Frame>> {
        let e = self.map.get_mut(&id)?;
        e.wanted = now;
        e.frame.clone()
    }

    /// Whether somebody looks at `id` (the browser hides it otherwise).
    pub fn visible(&self, id: u32, now: u64) -> bool {
        self.map.get(&id).is_some_and(|e| now.saturating_sub(e.wanted) < IDLE_MS)
    }

    /// Which of `ready` (surface, pixels: those with a new picture) to copy now, within the budget.
    pub fn pick(&mut self, ready: &[(u32, u64)], now: u64) -> Vec<u32> {
        let ms = now.saturating_sub(self.filled).min(1_000);
        self.filled = now;
        self.tokens = (self.tokens + (ms * PIXELS_PER_SECOND / 1_000) as i64).min(BURST);
        let mut due: Vec<(u64, u32, u64)> = ready
            .iter()
            .filter(|(id, _)| self.visible(*id, now))
            .filter_map(|(id, px)| {
                let last = self.map.get(id)?.copied;
                // The browser's timer isn't exact: half a frame early is on time.
                last.is_none_or(|t| now.saturating_sub(t) >= FRAME_MS / 2).then_some((last.map_or(0, |t| t + 1), *id, *px))
            })
            .collect();
        due.sort_unstable();
        let mut out = Vec::new();
        for (_, id, px) in due {
            // Going below zero lets a page larger than what's left through; the debt delays the next ones.
            if self.tokens <= 0 {
                break;
            }
            self.tokens -= px as i64;
            if let Some(e) = self.map.get_mut(&id) {
                e.copied = Some(now);
            }
            out.push(id);
        }
        out
    }

    /// A new picture. Dropped if the surface closed meanwhile.
    pub fn publish(&mut self, id: u32, frame: Arc<Frame>) {
        if let Some(e) = self.map.get_mut(&id) {
            e.frame = Some(frame);
        }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

impl Default for Surfaces {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smaller_levels_average_and_are_chosen_by_scale() {
        assert!(Frame::new(2, 2, vec![0; 3]).is_none());
        let f = Frame::new(64, 64, (0..64 * 64).map(|i| if i % 2 == 0 { 0xFF00_00FF } else { 0xFFFF_0001 }).collect()).unwrap();
        assert_eq!(f.levels.iter().map(|l| l.width).collect::<Vec<_>>(), [64, 32, 16]);
        assert_eq!(f.levels[1].px[0], 0xFF80_0080);
        assert_eq!((f.level(0.1).width, f.level(1.2).width, f.level(4.0).width, f.level(1e9).width), (64, 64, 32, 16));
        assert_eq!(f.level(f64::NAN).width, 64);
    }

    #[test]
    fn only_wanted_surfaces_are_copied_and_closing_frees_them() {
        let mut s = Surfaces::new();
        s.open(1, 0);
        assert_eq!(s.pick(&[(1, 100), (2, 100)], 10), [1], "an unknown surface is never copied");
        assert!(s.pick(&[(1, 100)], 20).is_empty(), "too soon");
        assert_eq!(s.pick(&[(1, 100)], 45), [1]);
        assert!(!s.visible(1, IDLE_MS) && s.pick(&[(1, 100)], IDLE_MS).is_empty(), "nobody looks at it");
        let f = Arc::new(Frame::new(1, 1, vec![7]).unwrap());
        s.publish(1, f.clone());
        assert_eq!(s.want(1, 2_000), Some(f.clone()));
        assert!(s.visible(1, 2_500));
        s.close(1);
        s.publish(1, f);
        assert!(s.want(1, 2_600).is_none() && s.is_empty());
    }

    #[test]
    fn the_budget_is_shared_fairly() {
        let mut s = Surfaces::new();
        let ready: Vec<(u32, u64)> = (1..=4).map(|i| (i, 1920 * 1080)).collect();
        for (id, _) in &ready {
            s.open(*id, 0);
        }
        let mut n = [0u32; 5];
        for t in (0..10_000).step_by(16) {
            for (id, _) in &ready {
                s.want(*id, t);
            }
            for id in s.pick(&ready, t) {
                n[id as usize] += 1;
            }
        }
        let total: u32 = n.iter().sum();
        assert!((290..=310).contains(&total), "10 s at 30 full pages a second: {n:?}");
        assert!(n[1..].iter().all(|c| (70..=80).contains(c)), "{n:?}");
    }
}
