//! Ghost overlay: name tags with distance over other players, arrows at the screen
//! edge for players off screen or behind the camera, and a one-line HUD.
//!
//! **v0 draws in its own window** (`win`, Windows only): click-through and see-through, owned by
//! larp's window so it stays just above it (and stays out of `Process.MainWindowHandle`, which the
//! runner uses). larp only runs windowed or borderless (its "fullscreen" is borderless,
//! `larp-gpu` host.rs), so such a window always shows over the game, and the runner's screenshots,
//! copied from the screen while larp is in front, include it. A Present hook can replace
//! the window later; this layout stays.
//!
//! This file is the layout: plain math on [`Frame`], tested on any OS.

pub mod chat; // SixM v0.6: the chat while playing
pub mod console; // SixM v0.4: the player's console window
pub mod figures; // SixM: resmon, netgraph and the frame time
pub mod warning; // SixM v0.6: a moderator's warning, until the player confirms it
pub mod rejoin; // SixM: the panel while the player is taken back to a lost server
pub mod text_box; // SixM v0.5: the on-screen text box
#[cfg(windows)]
pub mod win;

use crate::core::session::GhostView;
use sixm_nui::raster::Vertex;

/// Whether the player types into a window of SixM's: the text box or the console. The menu, key mappings and
/// push-to-talk leave the keys alone.
pub fn typing() -> bool {
    text_box::open() || console::open()
}

/// What the tick hands the overlay each frame.
#[derive(Clone, Debug, Default)]
pub struct Frame {
    /// False outside the world (loading, menus, cutscenes): draw nothing but the HUD.
    pub in_world: bool,
    pub hud: String,
    pub ghosts: Vec<GhostView>,
    /// SixM v0.4: the game camera, for client scripts' 3D text and markers.
    pub camera: Option<crate::game::Camera>,
    /// SixM: shown over everything, in the world or not.
    pub rejoin: Option<rejoin::Panel>,
    /// SixM v0.6: a moderator's warning, over everything too.
    pub warning: Option<warning::Panel>,
    /// SixM: the player's figures, in the world or not.
    pub figures: Option<figures::Figures>,
}

impl Frame {
    /// Nothing to draw: the window hides.
    pub fn is_blank(&self) -> bool {
        !self.in_world && self.hud.is_empty() && self.rejoin.is_none() && self.warning.is_none() && self.figures.is_none()
    }
}

/// A rectangle in window client pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// The title draws 16:9 and larp letterboxes any other window shape: the picture's rectangle in a
/// client area of `w` × `h`.
pub fn picture(w: f32, h: f32) -> Rect {
    const ASPECT: f32 = 16.0 / 9.0;
    if w <= 0.0 || h <= 0.0 {
        return Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };
    }
    if w / h > ASPECT {
        let pw = h * ASPECT;
        Rect { x: (w - pw) / 2.0, y: 0.0, w: pw, h }
    } else {
        let ph = w / ASPECT;
        Rect { x: 0.0, y: (h - ph) / 2.0, w, h: ph }
    }
}

/// Which edge an off-screen marker sits on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Top,
    /// Behind the camera.
    Bottom,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    /// A name tag centred on (x, y) in client pixels: `name` over `dist`.
    Tag { x: f32, y: f32, name: String, dist: String, faded: bool },
    /// A marker at the picture's edge for someone off screen.
    Arrow { x: f32, y: f32, edge: Edge, label: String },
}

/// Tags further than this are hidden (too small to matter); arrows still show.
pub const MAX_TAG_DIST: f64 = 500.0;
/// Margin between edge markers and the picture's border, pixels.
pub const EDGE_MARGIN: f32 = 28.0;

fn dist_text(d: f64) -> String {
    if !d.is_finite() {
        String::new()
    } else if d < 1000.0 {
        format!("{d:.0} m")
    } else {
        format!("{:.1} km", d / 1000.0)
    }
}

/// The items to draw for `frame` in a client area of `w` × `h`.
pub fn layout(frame: &Frame, w: f32, h: f32) -> Vec<Item> {
    let mut items = Vec::new();
    if !frame.in_world {
        return items;
    }
    let pic = picture(w, h);
    if pic.w < 50.0 {
        return items;
    }
    let to_px = |p: [f32; 2]| (pic.x + p[0] * pic.w, pic.y + p[1] * pic.h);
    let clamp_x = |x: f32| x.clamp(pic.x + EDGE_MARGIN, pic.x + pic.w - EDGE_MARGIN);
    let clamp_y = |y: f32| y.clamp(pic.y + EDGE_MARGIN, pic.y + pic.h - EDGE_MARGIN);
    for g in &frame.ghosts {
        let dist = dist_text(g.dist);
        let label = format!("{} {dist}", g.name).trim().to_string();
        let faded = !matches!(g.kind, revived_net::SampleKind::Interpolated | revived_net::SampleKind::Extrapolated);
        match g.tag.or(g.screen) {
            Some(p) if (0.0..=1.0).contains(&p[0]) && (0.0..=1.0).contains(&p[1]) => {
                if g.dist <= MAX_TAG_DIST || !g.dist.is_finite() {
                    let (x, y) = to_px(p);
                    items.push(Item::Tag { x, y, name: g.name.clone(), dist, faded });
                }
            }
            Some(p) => {
                // In front but off the picture: on the nearest edge, along the line from the centre.
                let (cx, cy) = (p[0] - 0.5, p[1] - 0.5);
                let edge = if cx.abs() * pic.w >= cy.abs() * pic.h {
                    if cx < 0.0 { Edge::Left } else { Edge::Right }
                } else if cy < 0.0 {
                    Edge::Top
                } else {
                    Edge::Bottom
                };
                let s = 0.5 / cx.abs().max(cy.abs()).max(1e-6);
                let (x, y) = to_px([0.5 + cx * s, 0.5 + cy * s]);
                items.push(Item::Arrow { x: clamp_x(x), y: clamp_y(y), edge, label });
            }
            None => {
                // Behind the camera: along the bottom, on the side they're on.
                let x = pic.x + g.side * pic.w;
                items.push(Item::Arrow { x: clamp_x(x), y: pic.y + pic.h - EDGE_MARGIN, edge: Edge::Bottom, label });
            }
        }
    }
    items
}

/// SixM v0.4: what client scripts draw this frame (FiveM's `DrawMarker`, `EndTextCommandDisplayText`, `DrawRect`),
/// in client pixels. Markers are outlines (rings, a cylinder's two rings and sides, a pin), not the game's 3D
/// models. GDI can't blend: a colour shows solid at alpha 40 and up and not at all below it.
#[derive(Clone, Debug, PartialEq)]
pub enum ScriptItem {
    Text { x: f32, y: f32, text: String, px: f32, rgb: [u8; 3], align: sixm_lua_client::Align, wrap: [f32; 2], outline: bool },
    Rect { x: f32, y: f32, w: f32, h: f32, rgb: [u8; 3] },
    Lines { pts: Vec<(f32, f32)>, rgb: [u8; 3], closed: bool },
    /// SixM v0.4: a filled area.
    Area { pts: Vec<(f32, f32)>, rgb: [u8; 3] },
    /// SixM v0.5: half of an in-world page, for `sixm_nui::raster`. `under`: only where nothing is drawn yet.
    Page { surface: u32, corners: [Vertex; 3], rgb: [u8; 3], under: bool },
}

/// Alpha below this isn't drawn (GDI has no blending here).
pub const MIN_ALPHA: u8 = 40;

/// Whether the camera sees a triangle's front: the side its corners go round counter-clockwise, as FiveM's
/// `DrawSpritePoly` draws it.
fn faces(c: &[[f64; 3]; 3], eye: [f64; 3]) -> bool {
    let d = |a: [f64; 3], b: [f64; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let (u, v, e) = (d(c[1], c[0]), d(c[2], c[0]), d(eye, c[0]));
    let n = [u[1] * v[2] - u[2] * v[1], u[2] * v[0] - u[0] * v[2], u[0] * v[1] - u[1] * v[0]];
    n[0] * e[0] + n[1] * e[1] + n[2] * e[2] > 0.0
}

/// How far inside a point (in clip space) is of what is drawn: in front of the camera, and not further off screen than
/// half the picture on each side. Negative is outside.
fn inside([x, y, _, w]: [f32; 4]) -> [f32; 5] {
    [w - 0.05, 2.0 * w - x, 2.0 * w + x, 2.0 * w - y, 2.0 * w + y]
}

fn mix(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn on_picture(c: [f32; 4]) -> [f32; 2] {
    [(c[0] / c[3] + 1.0) * 0.5, (1.0 - c[1] / c[3]) * 0.5]
}

/// The parts of a line in the world that can be drawn. One that is seen whole stays one line; whether it is still closed.
fn clip_line(cam: &crate::game::Camera, points: &[[f64; 3]], closed: bool) -> Vec<(Vec<[f32; 2]>, bool)> {
    let c: Vec<[f32; 4]> = points.iter().map(|p| cam.clip(*p)).collect();
    if c.len() < 2 || c.iter().flatten().any(|v| !v.is_finite()) {
        return Vec::new();
    }
    if c.iter().all(|p| inside(*p).iter().all(|d| *d >= 0.0)) {
        return vec![(c.into_iter().map(on_picture).collect(), closed)];
    }
    let mut out: Vec<(Vec<[f32; 2]>, bool)> = Vec::new();
    // Whether the last piece goes on: the segment before this one was seen to its end.
    let mut open = false;
    for i in 0..if closed { c.len() } else { c.len() - 1 } {
        let (a, b) = (c[i], c[(i + 1) % c.len()]);
        let (mut from, mut to) = (0.0f32, 1.0f32);
        for (da, db) in inside(a).into_iter().zip(inside(b)) {
            match (da >= 0.0, db >= 0.0) {
                (true, true) => {}
                (false, false) => to = -1.0,
                (true, false) => to = to.min(da / (da - db)),
                (false, true) => from = from.max(da / (da - db)),
            }
        }
        if from > to {
            open = false;
            continue;
        }
        if !(open && from == 0.0) {
            out.push((vec![on_picture(mix(a, b, from))], false));
        }
        if let Some((line, _)) = out.last_mut() {
            line.push(on_picture(mix(a, b, to)));
        }
        open = to == 1.0;
    }
    out
}

/// The part of an area in the world that can be drawn; fewer than three corners is none.
fn clip_area(cam: &crate::game::Camera, points: &[[f64; 3]]) -> Vec<[f32; 2]> {
    let mut c: Vec<[f32; 4]> = points.iter().map(|p| cam.clip(*p)).collect();
    if c.iter().flatten().any(|v| !v.is_finite()) {
        return Vec::new();
    }
    for side in 0..5 {
        let was = std::mem::take(&mut c);
        for (i, a) in was.iter().enumerate() {
            let b = was[(i + 1) % was.len()];
            let (da, db) = (inside(*a)[side], inside(b)[side]);
            if da >= 0.0 {
                c.push(*a);
            }
            if (da >= 0.0) != (db >= 0.0) {
                c.push(mix(*a, b, da / (da - db)));
            }
        }
    }
    c.into_iter().map(on_picture).collect()
}

/// Lays out scripts' draws for a client area of `w` × `h`. `t` (seconds) bobs markers that ask for it.
pub fn script_items(draws: &[sixm_lua_client::Draw], camera: Option<&crate::game::Camera>, w: f32, h: f32, t: f32) -> Vec<ScriptItem> {
    use sixm_lua_client::{Anchor, Draw, Stroke};
    let pic = picture(w, h);
    let mut out = Vec::new();
    if pic.w < 50.0 {
        return out;
    }
    let px = |p: [f32; 2]| (pic.x + p[0] * pic.w, pic.y + p[1] * pic.h);
    let project = |world: [f64; 3]| camera.and_then(|c| c.project(world)).filter(|p| p.iter().all(|v| (-0.5..=1.5).contains(v)));
    let place = |a: &Anchor| match a {
        Anchor::Screen(p) => Some(*p),
        Anchor::World(o, off) => project(*o).map(|p| [p[0] + off[0], p[1] + off[1]]),
    };
    let lines = |points: &[[f64; 3]], closed: bool, rgb: [u8; 3]| -> Vec<ScriptItem> {
        let parts = camera.map(|c| clip_line(c, points, closed)).unwrap_or_default();
        parts.into_iter().map(|(pts, closed)| ScriptItem::Lines { pts: pts.into_iter().map(px).collect(), rgb, closed }).collect()
    };
    // In-world pages first, the nearest first and each under what's there, so the pixel budget goes to the near
    // ones; everything else covers them. The overlay can't see the game's depth, so walls don't.
    let mut pages: Vec<(f64, ScriptItem)> = Vec::new();
    if let Some(cam) = camera {
        for d in draws {
            let Draw::SpritePoly { surface, corners, uv, rgba } = d else { continue };
            if rgba[3] < MIN_ALPHA || !faces(corners, cam.pos) {
                continue;
            }
            let v = std::array::from_fn(|i| Vertex { clip: cam.clip(corners[i]), uv: uv[i] });
            let centre = std::array::from_fn(|k| corners.iter().map(|c| c[k]).sum::<f64>() / 3.0);
            pages.push((cam.distance(centre), ScriptItem::Page { surface: *surface, corners: v, rgb: [rgba[0], rgba[1], rgba[2]], under: true }));
        }
    }
    pages.sort_by(|a, b| a.0.total_cmp(&b.0));
    out.extend(pages.into_iter().map(|p| p.1));
    for d in draws {
        match d {
            Draw::Sprite { surface, at, size, heading, rgba } if rgba[3] >= MIN_ALPHA => {
                let Some(p) = place(at) else { continue };
                // Turned in pixels, so a turned page keeps its shape.
                let (sin, cos) = heading.to_radians().sin_cos();
                let (hw, hh) = (size[0] * pic.w / 2.0, size[1] * pic.h / 2.0);
                let corner = |u: f32, v: f32| {
                    let (x, y) = ((u * 2.0 - 1.0) * hw, (v * 2.0 - 1.0) * hh);
                    let (x, y) = (p[0] * pic.w + x * cos - y * sin, p[1] * pic.h + x * sin + y * cos);
                    Vertex { clip: [x / pic.w * 2.0 - 1.0, 1.0 - y / pic.h * 2.0, 0.0, 1.0], uv: [u, v] }
                };
                let (a, b, c, d) = (corner(0.0, 0.0), corner(1.0, 0.0), corner(1.0, 1.0), corner(0.0, 1.0));
                for corners in [[a, b, c], [a, c, d]] {
                    out.push(ScriptItem::Page { surface: *surface, corners, rgb: [rgba[0], rgba[1], rgba[2]], under: false });
                }
            }
            Draw::Text { text, at, style } if style.rgba[3] >= MIN_ALPHA && !text.is_empty() => {
                let Some(p) = place(at) else { continue };
                let (x, y) = px(p);
                let wrap = [pic.x + style.wrap[0] * pic.w, pic.x + style.wrap[1] * pic.w];
                out.push(ScriptItem::Text {
                    x,
                    y,
                    text: text.clone(),
                    px: (style.scale * pic.h * 0.065).clamp(6.0, 200.0),
                    rgb: [style.rgba[0], style.rgba[1], style.rgba[2]],
                    align: style.align,
                    wrap,
                    outline: style.outline || style.shadow,
                });
            }
            Draw::Rect { at, size, rgba } if rgba[3] >= MIN_ALPHA => {
                let Some(p) = place(at) else { continue };
                let (cx, cy) = px(p);
                let (rw, rh) = (size[0] * pic.w, size[1] * pic.h);
                out.push(ScriptItem::Rect { x: cx - rw / 2.0, y: cy - rh / 2.0, w: rw, h: rh, rgb: [rgba[0], rgba[1], rgba[2]] });
            }
            Draw::Marker(m) if m.rgba[3] >= MIN_ALPHA => {
                let rgb = [m.rgba[0], m.rgba[1], m.rgba[2]];
                let bob = if m.bob { (t * 2.0).sin() as f64 * 0.15 } else { 0.0 };
                let base = [m.pos[0], m.pos[1], m.pos[2] + bob];
                let (rx, ry, hz) = (f64::from(m.scale[0]) / 2.0, f64::from(m.scale[1]) / 2.0, f64::from(m.scale[2]));
                let ring = |z: f64| -> Vec<[f64; 3]> {
                    (0..20)
                        .map(|i| {
                            let a = i as f64 / 20.0 * std::f64::consts::TAU;
                            [base[0] + rx * a.cos(), base[1] + ry * a.sin(), z]
                        })
                        .collect()
                };
                // Cut where they leave the picture: the player often stands in one.
                let mut line = |points: &[[f64; 3]], closed: bool| out.extend(lines(points, closed, rgb));
                match m.kind {
                    // Cylinders: both rings and four sides.
                    1 | 23 | 24 => {
                        let (lo, hi) = (ring(base[2]), ring(base[2] + hz));
                        for i in [0, 5, 10, 15] {
                            line(&[lo[i], hi[i]], false);
                        }
                        line(&lo, true);
                        line(&hi, true);
                    }
                    // Flat rings and circles.
                    6 | 25..=27 => line(&ring(base[2]), true),
                    // Everything else (cones, chevrons, arrows, numbers...): a pin, point down at the position.
                    _ => {
                        let top = [base[0], base[1], base[2] + hz.max(0.5)];
                        if let (Some(a), Some(b)) = (project(base).map(px), project(top).map(px)) {
                            let half = ((b.1 - a.1).abs() * 0.35).clamp(3.0, 60.0);
                            out.push(ScriptItem::Lines { pts: vec![a, (b.0 - half, b.1), (b.0 + half, b.1)], rgb, closed: true });
                        }
                    }
                }
            }
            Draw::Path { points, rgba, how } if rgba[3] >= MIN_ALPHA => {
                let rgb = [rgba[0], rgba[1], rgba[2]];
                match how {
                    Stroke::Filled => {
                        let pts: Vec<_> = camera.map(|c| clip_area(c, points)).unwrap_or_default().into_iter().map(px).collect();
                        if pts.len() >= 3 {
                            out.push(ScriptItem::Area { pts, rgb });
                        }
                    }
                    how => out.extend(lines(points, *how == Stroke::Closed, rgb)),
                }
            }
            Draw::Shape { at, points, rgba, how } if rgba[3] >= MIN_ALPHA && points.len() >= 2 => {
                let Some(p) = place(at) else { continue };
                let rgb = [rgba[0], rgba[1], rgba[2]];
                let pts = points.iter().map(|o| px([p[0] + o[0], p[1] + o[1]])).collect();
                out.push(if *how == Stroke::Filled { ScriptItem::Area { pts, rgb } } else { ScriptItem::Lines { pts, rgb, closed: *how == Stroke::Closed } });
            }
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use revived_net::proto::PlayerState;
    use revived_net::SampleKind;

    fn ghost(name: &str, tag: Option<[f32; 2]>, side: f32, dist: f64) -> GhostView {
        GhostView {
            id: 1,
            name: name.into(),
            state: PlayerState::default(),
            kind: SampleKind::Interpolated,
            dist,
            screen: tag,
            tag,
            side,
        }
    }

    #[test]
    fn letterbox() {
        assert_eq!(picture(1920.0, 1080.0), Rect { x: 0.0, y: 0.0, w: 1920.0, h: 1080.0 });
        let wide = picture(2560.0, 1080.0);
        assert_eq!((wide.x, wide.w), (320.0, 1920.0));
        let tall = picture(1920.0, 1200.0);
        assert_eq!((tall.y, tall.h), (60.0, 1080.0));
    }

    #[test]
    fn tags_arrows_and_behind() {
        let frame = Frame {
            in_world: true,
            hud: String::new(),
            camera: None,
            rejoin: None,
            warning: None,
            figures: None,
            ghosts: vec![
                ghost("on", Some([0.8, 0.54]), 0.8, 9.3),
                ghost("left", Some([-0.5, 0.5]), 0.0, 17.0),
                ghost("behind", None, 0.9, 4.0),
                ghost("far", Some([0.5, 0.5]), 0.5, 2500.0),
            ],
        };
        let items = layout(&frame, 1920.0, 1080.0);
        assert_eq!(items.len(), 3, "{items:?}");
        assert!(matches!(&items[0], Item::Tag { x, y, name, dist, .. } if (*x - 1536.0).abs() < 0.5 && (*y - 583.2).abs() < 0.5 && name == "on" && dist == "9 m"));
        assert!(matches!(&items[1], Item::Arrow { x, edge: Edge::Left, label, .. } if *x == EDGE_MARGIN && label == "left 17 m"));
        assert!(matches!(&items[2], Item::Arrow { x, y, edge: Edge::Bottom, .. } if (*x - 1728.0).abs() < 0.5 && *y == 1080.0 - EDGE_MARGIN));
    }

    /// At the origin looking along +y: x right, z up, 90 degrees wide.
    const NORTH: crate::game::Camera =
        crate::game::Camera { pos: [0.0; 3], view_proj: [[1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.0]] };

    #[test]
    fn paths_and_shapes_land_in_pixels_and_are_cut_behind_the_camera() {
        use sixm_lua_client::{Anchor, Draw, Marker, Stroke};
        let show = |d: Draw| script_items(&[d], Some(&NORTH), 1600.0, 900.0, 0.0);
        let rgba = [1, 2, 3, 255];
        let square = |y: f64| vec![[-1.0, y, -1.0], [1.0, y, -1.0], [1.0, y, 1.0], [-1.0, y, 1.0]];
        let all = vec![(720.0, 495.0), (880.0, 495.0), (880.0, 405.0), (720.0, 405.0)];
        assert_eq!(show(Draw::Path { points: square(10.0), rgba, how: Stroke::Filled }), [ScriptItem::Area { pts: all.clone(), rgb: [1, 2, 3] }]);
        assert_eq!(show(Draw::Path { points: square(10.0), rgba, how: Stroke::Closed }), [ScriptItem::Lines { pts: all, rgb: [1, 2, 3], closed: true }]);
        assert_eq!(show(Draw::Path { points: square(-10.0), rgba, how: Stroke::Closed }), []);
        assert_eq!(show(Draw::Path { points: square(-10.0), rgba, how: Stroke::Filled }), []);
        assert_eq!(show(Draw::Path { points: square(10.0), rgba: [1, 2, 3, 10], how: Stroke::Filled }), []);
        assert!(script_items(&[Draw::Path { points: square(10.0), rgba, how: Stroke::Open }], None, 1600.0, 900.0, 0.0).is_empty(), "no camera");

        // From in front of the camera to behind it: what is seen stays, and stays within twice the picture.
        let on = |pts: &[(f32, f32)]| pts.iter().all(|(x, y)| (-801.0..=2401.0).contains(x) && (-451.0..=1351.0).contains(y));
        let floor = vec![[-1.0, 10.0, -1.0], [1.0, 10.0, -1.0], [1.0, -10.0, -1.0], [-1.0, -10.0, -1.0]];
        let items = show(Draw::Path { points: floor.clone(), rgba, how: Stroke::Filled });
        assert!(matches!(&items[..], [ScriptItem::Area { pts, .. }] if pts.len() >= 4 && on(pts)), "{items:?}");
        let items = show(Draw::Path { points: floor, rgba, how: Stroke::Closed });
        assert!(!items.is_empty() && items.iter().all(|i| matches!(i, ScriptItem::Lines { pts, closed: false, .. } if pts.len() >= 2 && on(pts))), "{items:?}");
        // A player who stands in a checkpoint sees it around them.
        let m = Marker { kind: 1, pos: [0.0, 0.0, -1.0], dir: [0.0; 3], rot: [0.0; 3], scale: [8.0, 8.0, 3.0], rgba, bob: false, face_camera: false, rotate: false };
        let items = show(Draw::Marker(m));
        assert!(items.len() >= 3 && items.iter().all(|i| matches!(i, ScriptItem::Lines { pts, .. } if on(pts))), "{items:?}");
        assert!(show(Draw::Path { points: vec![[f64::NAN; 3]; 3], rgba, how: Stroke::Filled }).is_empty());

        let shape = |how| Draw::Shape { at: Anchor::World([0.0, 10.0, 0.0], [0.1, 0.0]), points: vec![[0.0, 0.0], [0.01, 0.0], [0.0, 0.02]], rgba, how };
        let items = show(shape(Stroke::Filled));
        let ScriptItem::Area { pts, .. } = &items[0] else { panic!("{items:?}") };
        for (p, want) in pts.iter().zip([(960.0, 450.0), (976.0, 450.0), (960.0, 468.0)]) {
            assert!((p.0 - want.0).abs() < 0.01 && (p.1 - want.1).abs() < 0.01, "{pts:?}");
        }
        assert!(matches!(&show(shape(Stroke::Closed))[0], ScriptItem::Lines { closed: true, .. }));
    }

    #[test]
    fn script_text_rects_and_markers_land_in_pixels() {
        use sixm_lua_client::{Align, Anchor, Draw, Marker, TextStyle};
        // A camera at the origin looking along +y: x right, z up, 90 degree wide.
        let cam = crate::game::Camera {
            pos: [0.0, 0.0, 0.0],
            view_proj: [[1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.0]],
        };
        let style = TextStyle { align: Align::Centre, scale: 0.5, ..Default::default() };
        let draws = vec![
            Draw::Text { text: "hi".into(), at: Anchor::Screen([0.5, 0.9]), style },
            Draw::Text { text: "3d".into(), at: Anchor::World([0.0, 10.0, 0.0], [0.0, -0.1]), style },
            Draw::Text { text: "behind".into(), at: Anchor::World([0.0, -10.0, 0.0], [0.0, 0.0]), style },
            Draw::Rect { at: Anchor::Screen([0.5, 0.5]), size: [0.1, 0.1], rgba: [0, 0, 0, 200] },
            Draw::Rect { at: Anchor::Screen([0.5, 0.5]), size: [0.1, 0.1], rgba: [0, 0, 0, 10] },
            Draw::Marker(Marker { kind: 1, pos: [0.0, 10.0, -1.0], dir: [0.0; 3], rot: [0.0; 3], scale: [2.0, 2.0, 1.0], rgba: [255, 0, 0, 100], bob: false, face_camera: false, rotate: false }),
        ];
        let items = script_items(&draws, Some(&cam), 1920.0, 1080.0, 0.0);
        assert!(matches!(&items[0], ScriptItem::Text { x, y, px, .. } if *x == 960.0 && (*y - 972.0).abs() < 0.5 && (*px - 35.1).abs() < 0.1));
        assert!(matches!(&items[1], ScriptItem::Text { x, y, text, .. } if text == "3d" && *x == 960.0 && (*y - 432.0).abs() < 0.5));
        assert!(matches!(&items[2], ScriptItem::Rect { x, w, .. } if *x == 864.0 && *w == 192.0));
        // A cylinder: four sides and two rings.
        assert_eq!(items.len(), 3 + 6, "{items:?}");
        assert!(script_items(&draws, None, 1920.0, 1080.0, 0.0).len() == 2, "no camera: only screen items");
    }

    #[test]
    fn in_world_pages_face_the_camera_and_sort_by_distance() {
        use sixm_lua_client::{Anchor, Draw};
        let cam = crate::game::Camera {
            pos: [0.0, 0.0, 0.0],
            view_proj: [[1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 0.0, 0.0]],
        };
        let uv = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];
        // Bottom left, bottom right, top right as the camera sees it.
        let at = |surface: u32, y: f64| Draw::SpritePoly { surface, corners: [[-1.0, y, -1.0], [1.0, y, -1.0], [1.0, y, 1.0]], uv, rgba: [255; 4] };
        let back = Draw::SpritePoly { surface: 9, corners: [[1.0, 5.0, 1.0], [1.0, 5.0, -1.0], [-1.0, 5.0, -1.0]], uv, rgba: [255; 4] };
        let rect = Draw::Rect { at: Anchor::Screen([0.5, 0.5]), size: [0.1, 0.1], rgba: [255; 4] };
        let sprite = Draw::Sprite { surface: 3, at: Anchor::Screen([0.5, 0.5]), size: [0.5, 0.5], heading: 90.0, rgba: [255; 4] };
        let items = script_items(&[rect, at(1, 4.0), at(2, 8.0), back, sprite], Some(&cam), 1600.0, 900.0, 0.0);
        let order: Vec<u32> = items.iter().filter_map(|i| if let ScriptItem::Page { surface, .. } = i { Some(*surface) } else { None }).collect();
        assert_eq!(order, [1, 2, 3, 3], "near to far, the back side not at all, 2D last");
        assert!(matches!(items[2], ScriptItem::Rect { .. }), "drawn over the world's pages");
        let ScriptItem::Page { corners, .. } = &items[0] else { panic!() };
        assert_eq!((corners[2].clip, corners[2].uv), ([1.0, 1.0, 0.0, 4.0], [1.0, 0.0]));
        // Turned a quarter clockwise, the page's top left is at the top right: 225 px right, 400 px up of the middle.
        let ScriptItem::Page { corners, .. } = &items[3] else { panic!() };
        let [x, y, ..] = corners[0].clip;
        assert!((x - 225.0 / 800.0).abs() < 1e-5 && (y - 400.0 / 450.0).abs() < 1e-5, "{x} {y}");
        assert!(script_items(&[at(1, 4.0)], None, 1600.0, 900.0, 0.0).is_empty());
    }

    #[test]
    fn nothing_outside_the_world() {
        let frame = Frame { in_world: false, hud: "x".into(), ghosts: vec![ghost("a", Some([0.5, 0.5]), 0.5, 1.0)], camera: None, rejoin: None, warning: None, figures: None };
        assert!(layout(&frame, 1920.0, 1080.0).is_empty());
        assert_eq!(dist_text(1234.0), "1.2 km");
    }
}
