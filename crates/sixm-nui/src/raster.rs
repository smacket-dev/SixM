//! SixM v0.5: draws a page's picture on a triangle in the world, on the processor: SixM's overlay is a plain
//! window with no 3D of its own. Perspective-correct, clipped at the camera, one picture level per triangle.
//!
//! [`Painter`] holds the frame budget: past [`FULL_DETAIL`] pixels a repaint draws in 2x2 blocks, and past
//! [`MAX_SAMPLES`] it leaves the rest out, so the overlay's thread never falls far behind however many screens
//! a script puts in front of the camera.

use crate::surface::Frame;

/// Pixels a repaint may draw one by one.
pub const FULL_DETAIL: usize = 1_500_000;
/// Samples a repaint may take at all.
pub const MAX_SAMPLES: usize = 3_000_000;
/// Points nearer than this (metres in front of the camera) are clipped.
const NEAR: f64 = 0.05;
/// A page's pixel less solid than this isn't drawn: the overlay can't blend with the game.
const MIN_ALPHA: u32 = 0x80;

/// A corner: where the camera puts it (clip space, Direct3D's) and where it is on the page (0..1, top left first).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vertex {
    pub clip: [f32; 4],
    pub uv: [f32; 2],
}

/// Pixels to draw into: `0x00RRGGBB`, top row first. Zero is see-through, so nothing is ever drawn as zero.
pub struct Target<'a> {
    pub px: &'a mut [u32],
    pub width: usize,
    pub height: usize,
    /// The game's picture inside it: x, y, width, height.
    pub view: [f32; 4],
}

/// One repaint's budget.
#[derive(Debug, Default)]
pub struct Painter {
    spent: usize,
}

#[derive(Clone, Copy)]
struct Point {
    x: f64,
    y: f64,
    /// 1/w and u/w, v/w: what is linear on screen.
    q: [f64; 3],
}

impl Painter {
    /// Draws one triangle, tinted by `rgb`; with `under`, only where nothing was drawn yet, so the nearest
    /// screens can be drawn first and the budget goes to them. Returns the samples taken.
    pub fn triangle(&mut self, t: &mut Target, v: [Vertex; 3], frame: &Frame, rgb: [u8; 3], under: bool) -> usize {
        let before = self.spent;
        if t.px.len() < t.width * t.height {
            return 0;
        }
        let (poly, n) = clip(v);
        let pts = poly.map(|c| project(c, t.view));
        for i in 2..n {
            self.fill(t, [pts[0], pts[i - 1], pts[i]], frame, rgb, under);
        }
        self.spent - before
    }

    fn fill(&mut self, t: &mut Target, p: [Point; 3], frame: &Frame, rgb: [u8; 3], under: bool) {
        let area = (p[1].x - p[0].x) * (p[2].y - p[0].y) - (p[1].y - p[0].y) * (p[2].x - p[0].x);
        if !area.is_finite() || area.abs() < 0.5 {
            return;
        }
        // The part of the target the triangle can touch.
        let [vx, vy, vw, vh] = t.view.map(f64::from);
        let bound = |lo: f64, hi: f64, a: f64, b: f64, max: usize| {
            let lo = lo.floor().max(a.ceil()).max(0.0);
            let hi = hi.min(b).min(max as f64).ceil();
            (lo as usize, hi.max(0.0) as usize)
        };
        let min = |f: fn(&Point) -> f64| p.iter().map(f).fold(f64::INFINITY, f64::min);
        let max = |f: fn(&Point) -> f64| p.iter().map(f).fold(f64::NEG_INFINITY, f64::max);
        let (x0, x1) = bound(min(|p| p.x), max(|p| p.x), vx, vx + vw, t.width);
        let (y0, y1) = bound(min(|p| p.y), max(|p| p.y), vy, vy + vh, t.height);
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        let covers = ((area.abs() / 2.0).min(((x1 - x0) * (y1 - y0)) as f64)) as usize;
        let step = if self.spent + covers > FULL_DETAIL { 2 } else { 1 };
        // Each edge as a*x + b*y + c, positive inside; q as a plane over the screen.
        let s = area.signum();
        let edge = |a: Point, b: Point| {
            let (dx, dy) = ((b.x - a.x) * s, (b.y - a.y) * s);
            [-dy, dx, dy * a.x - dx * a.y]
        };
        let e = [edge(p[1], p[2]), edge(p[2], p[0]), edge(p[0], p[1])];
        let plane = |k: usize| {
            let m = |j: usize| (0..3).map(|i| e[i][j] * p[i].q[k]).sum::<f64>() / area.abs();
            [m(0), m(1), m(2)]
        };
        let q = [plane(0), plane(1), plane(2)];
        // One level for the triangle: the page's pixels it shows over the screen's it covers.
        let uv = p.map(|p| [p.q[1] / p.q[0], p.q[2] / p.q[0]]);
        let shown = ((uv[1][0] - uv[0][0]) * (uv[2][1] - uv[0][1]) - (uv[1][1] - uv[0][1]) * (uv[2][0] - uv[0][0])).abs();
        let full = frame.full();
        let level = frame.level(shown * f64::from(full.width) * f64::from(full.height) / area.abs());
        let (tw, th) = (level.width as usize, level.height as usize);
        let half = step as f64 / 2.0;
        let white = rgb == [255; 3];
        let mut y = y0 - y0 % step;
        while y < y1 {
            if self.spent >= MAX_SAMPLES {
                return;
            }
            let cy = y as f64 + half;
            // Where this row crosses the triangle.
            let (mut lo, mut hi) = (x0 as f64, x1 as f64);
            for [a, b, c] in e {
                let r = b * cy + c;
                if a > 0.0 {
                    lo = lo.max(-r / a - half);
                } else if a < 0.0 {
                    hi = hi.min(-r / a - half + 1e-9);
                } else if r < 0.0 {
                    hi = f64::NEG_INFINITY;
                }
            }
            let mut x = lo.ceil().max(x0 as f64) as usize;
            x = x.div_ceil(step) * step;
            let end = (hi.floor() as usize + 1).min(x1);
            if hi >= lo {
                let row = |k: usize, x: usize| q[k][0] * (x as f64 + half) + q[k][1] * cy + q[k][2];
                let (mut iw, mut uw, mut vw) = (row(0, x), row(1, x), row(2, x));
                let (di, du, dv) = (q[0][0] * step as f64, q[1][0] * step as f64, q[2][0] * step as f64);
                while x < end {
                    self.spent += 1;
                    let w = 1.0 / iw;
                    // `as` clamps below zero and turns NaN into 0.
                    let tx = ((uw * w * tw as f64) as usize).min(tw - 1);
                    let ty = ((vw * w * th as f64) as usize).min(th - 1);
                    let c = level.px[ty * tw + tx];
                    if c >> 24 >= MIN_ALPHA {
                        let c = if white { c & 0x00FF_FFFF } else { tint(c, rgb) };
                        let c = if c == 0 { 0x0001_0101 } else { c };
                        for yy in y.max(y0)..(y + step).min(y1) {
                            for xx in x..(x + step).min(x1) {
                                let px = &mut t.px[yy * t.width + xx];
                                if !under || *px == 0 {
                                    *px = c;
                                }
                            }
                        }
                    }
                    x += step;
                    iw += di;
                    uw += du;
                    vw += dv;
                }
            }
            y += step;
        }
    }
}

fn tint(c: u32, rgb: [u8; 3]) -> u32 {
    let m = |shift: u32, by: u8| ((c >> shift & 0xFF) * u32::from(by) / 255) << shift;
    m(16, rgb[0]) | m(8, rgb[1]) | m(0, rgb[2])
}

/// The part of the triangle in front of the camera: up to four corners.
fn clip(v: [Vertex; 3]) -> ([[f64; 6]; 4], usize) {
    let v = v.map(|v| [v.clip[0], v.clip[1], v.clip[2], v.clip[3], v.uv[0], v.uv[1]].map(f64::from));
    let mut out = [[0.0; 6]; 4];
    let mut n = 0;
    if v.iter().flatten().any(|x| !x.is_finite()) {
        return (out, 0);
    }
    for i in 0..3 {
        let (a, b) = (v[i], v[(i + 1) % 3]);
        if a[3] >= NEAR {
            out[n] = a;
            n += 1;
        }
        if (a[3] >= NEAR) != (b[3] >= NEAR) {
            let t = (NEAR - a[3]) / (b[3] - a[3]);
            out[n] = std::array::from_fn(|k| a[k] + (b[k] - a[k]) * t);
            n += 1;
        }
    }
    (out, n)
}

fn project(c: [f64; 6], view: [f32; 4]) -> Point {
    let [vx, vy, vw, vh] = view.map(f64::from);
    let iw = 1.0 / c[3];
    Point { x: vx + (c[0] * iw + 1.0) * 0.5 * vw, y: vy + (1.0 - c[1] * iw) * 0.5 * vh, q: [iw, c[4] * iw, c[5] * iw] }
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 200;
    const H: usize = 100;

    /// Left half red, right half green, bottom right quarter see-through.
    fn page() -> Frame {
        let px = (0..64 * 64).map(|i| match (i % 64 < 32, i / 64 < 32) {
            (true, _) => 0xFFFF_0000,
            (false, true) => 0xFF00_FF00,
            (false, false) => 0x4000_4000,
        });
        Frame::new(64, 64, px.collect()).unwrap()
    }

    /// A page between two x positions at depth `w`s, `h` tall each side of the middle.
    fn quad(l: (f32, f32), r: (f32, f32), h: f32) -> [[Vertex; 3]; 2] {
        let v = |(x, w): (f32, f32), y: f32, uv: [f32; 2]| Vertex { clip: [x, y, 0.0, w], uv };
        let (a, b, c, d) = (v(l, h, [0.0, 0.0]), v(r, h, [1.0, 0.0]), v(r, -h, [1.0, 1.0]), v(l, -h, [0.0, 1.0]));
        [[a, b, c], [a, c, d]]
    }

    fn paint(tris: &[[Vertex; 3]], frame: &Frame, rgb: [u8; 3]) -> (Vec<u32>, usize) {
        let mut px = vec![0; W * H];
        let mut p = Painter::default();
        for t in tris {
            p.triangle(&mut Target { px: &mut px, width: W, height: H, view: [0.0, 0.0, W as f32, H as f32] }, *t, frame, rgb, false);
        }
        (px, p.spent)
    }

    #[test]
    fn a_flat_page_lands_where_it_should_without_gaps() {
        let (px, n) = paint(&quad((-0.5, 1.0), (0.5, 1.0), 0.5), &page(), [255; 3]);
        let at = |x: usize, y: usize| px[y * W + x];
        assert_eq!((at(50, 25), at(99, 74), at(100, 25), at(149, 49)), (0xFF0000, 0xFF0000, 0x00FF00, 0x00FF00));
        assert_eq!((at(49, 50), at(150, 30), at(75, 24), at(75, 75)), (0, 0, 0, 0), "outside");
        assert_eq!(at(140, 60), 0, "see-through");
        assert_eq!(px.iter().filter(|p| **p == 0xFF0000).count(), 50 * 50);
        assert!((5000..5100).contains(&n), "{n}");
        let (px, _) = paint(&quad((-0.5, 1.0), (0.5, 1.0), 0.5), &page(), [128, 0, 0]);
        assert_eq!((px[50 * W + 60], px[30 * W + 120]), (0x800000, 0x010101), "tinted, and black never turns see-through");
    }

    #[test]
    fn perspective_puts_the_middle_of_the_page_nearer_the_far_side() {
        // Left edge 1 m away, right edge 4 m away: the page's middle is at x = (−0.8 + 3.2)/(1 + 4) = 0.48.
        let (px, _) = paint(&quad((-0.8, 1.0), (3.2, 4.0), 0.9), &page(), [255; 3]);
        let row = &px[45 * W..46 * W];
        let edge = row.iter().position(|p| *p == 0x00FF00).unwrap();
        assert_eq!(edge, 148, "not the screen's middle between the edges");
    }

    #[test]
    fn a_page_that_passes_the_camera_is_clipped() {
        let (px, n) = paint(&quad((-0.5, 1.0), (0.6, -1.0), 0.5), &page(), [255; 3]);
        assert!(n > 0 && px[50 * W + 60] == 0xFF0000, "{n}");
        assert_eq!(paint(&quad((-0.5, -1.0), (0.5, -1.0), 0.5), &page(), [255; 3]).1, 0, "behind");
        assert_eq!(paint(&quad((f32::NAN, 1.0), (0.5, 1.0), 0.5), &page(), [255; 3]).1, 0);
        assert_eq!(paint(&quad((-0.5, 0.0), (0.5, 0.0), 0.5), &page(), [255; 3]).1, 0);
        // Huge numbers stay inside the target.
        let (_, n) = paint(&quad((-1e30, 1.0), (1e30, 1.0), 1e30), &page(), [255; 3]);
        assert!(n <= W * H * 2 + W + H);
    }

    #[test]
    fn the_game_picture_bounds_what_is_drawn() {
        let mut px = vec![0; W * H];
        let mut t = Target { px: &mut px, width: W, height: H, view: [50.0, 0.0, 100.0, 100.0] };
        for v in quad((-3.0, 1.0), (3.0, 1.0), 3.0) {
            Painter::default().triangle(&mut t, v, &page(), [255; 3], false);
        }
        assert!(px.iter().enumerate().all(|(i, p)| (50..150).contains(&(i % W)) || *p == 0));
        assert_eq!(px[50 * W + 50], 0xFF0000);
    }

    #[test]
    fn neighbours_meet_and_edges_are_exact() {
        // Two pages side by side on a border inside a pixel, wherever it is.
        for k in 0..40 {
            let (l, m, r) = (-0.9 + k as f32 * 0.001, 0.1 + k as f32 * 0.0007, 0.9);
            let top = 0.5 + k as f32 * 0.0013;
            let solid = Frame::new(1, 1, vec![0xFFFF_FFFF]).unwrap();
            let tris = [quad((l, 1.0), (m, 1.0), top), quad((m, 1.0), (r, 1.0), top)].concat();
            let (px, _) = paint(&tris, &solid, [255; 3]);
            let inside = |v: f32, lo: f32, hi: f32| v > lo + 1e-3 && v < hi - 1e-3;
            for (i, p) in px.iter().enumerate() {
                let (x, y) = (((i % W) as f32 + 0.5) / 100.0 - 1.0, 1.0 - ((i / W) as f32 + 0.5) / 50.0);
                if inside(x, l, r) && inside(y, -top, top) {
                    assert_ne!(*p, 0, "gap at {x} {y}, {k}");
                } else if !(inside(x, l - 2e-3, r + 2e-3) && inside(y, -top - 2e-3, top + 2e-3)) {
                    assert_eq!(*p, 0, "stray at {x} {y}, {k}");
                }
            }
        }
    }

    #[test]
    fn drawing_under_keeps_what_is_there() {
        let mut px = vec![0; W * H];
        let mut t = Target { px: &mut px, width: W, height: H, view: [0.0, 0.0, W as f32, H as f32] };
        let (near, far) = (Frame::new(1, 1, vec![0xFF11_1111]).unwrap(), Frame::new(1, 1, vec![0xFF22_2222]).unwrap());
        let mut p = Painter::default();
        quad((-0.5, 1.0), (0.5, 1.0), 0.5).map(|v| p.triangle(&mut t, v, &near, [255; 3], true));
        quad((-1.0, 1.0), (1.0, 1.0), 1.0).map(|v| p.triangle(&mut t, v, &far, [255; 3], true));
        assert_eq!((px[50 * W + 100], px[50 * W + 10]), (0x111111, 0x222222));
    }

    #[test]
    fn many_screens_get_coarser_then_stop() {
        let (w, h) = (1920, 1080);
        let mut px = vec![0; w * h];
        let mut p = Painter::default();
        let tris = quad((-1.0, 1.0), (1.0, 1.0), 1.0);
        let mut taken = Vec::new();
        for i in 0..20 {
            taken.push(p.triangle(&mut Target { px: &mut px, width: w, height: h, view: [0.0, 0.0, w as f32, h as f32] }, tris[i % 2], &page(), [255; 3], false));
        }
        assert!(taken[0] >= w * h / 2 && taken[1] <= w * h / 4, "{taken:?}");
        assert!(p.spent <= MAX_SAMPLES + w && *taken.last().unwrap() == 0, "{taken:?}");
        assert!(px[..w * 500].iter().all(|p| *p != 0), "blocks leave no holes");
    }
}
