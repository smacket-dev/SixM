//! Checkpoints (`CreateCheckpoint` and its setters), written from FiveM's native reference and its picture of every
//! type. No checkpoint function has a name in GTA VI yet, so SixM draws them itself, each frame until they are deleted:
//! a cylinder or a ring, and an icon that turns to the camera or points at the next checkpoint.

use std::f64::consts::TAU;
use std::rc::Rc;

use sixm_lua_core::mlua::{self, Lua, Table, Value};
use sixm_lua_core::script_error as lua_err;

use super::screen::{channel, f, point};
use super::{entity, num, Ctx};
use crate::host::{Draw, Feature, HostError, Marker, Stroke, LOCAL_PED};
use crate::ClientSide;

pub const MAX_CHECKPOINTS: usize = 512;
/// Checkpoints one resource may have at once.
pub const MAX_CHECKPOINTS_PER_RESOURCE: usize = 128;
/// The nearest this many are drawn, as far as this from the camera.
const MAX_SHOWN: usize = 64;
const SHOW_M: f64 = 1000.0;
/// How high a cylinder is until a script says. FiveM's reference doesn't tell.
const HEIGHT_M: f32 = 5.0;
/// "The default height of about 2 units above the checkpoint's coordinates".
const ICON_M: f64 = 2.0;

#[derive(Clone, Debug)]
pub(crate) struct Checkpoint {
    resource: String,
    kind: i64,
    pos: [f64; 3],
    next: [f64; 3],
    diameter: f32,
    rgba: [u8; 4],
    icon_rgba: [u8; 4],
    /// The number, or the shape and number, of types 44 to 46.
    reserved: i64,
    /// The cylinder's height with the player within `radius`, and outside.
    near: f32,
    far: f32,
    radius: f32,
    icon_height: f32,
    icon_scale: f32,
}

#[derive(Default)]
pub(crate) struct Checkpoints {
    made: i64,
    all: std::collections::BTreeMap<i64, Checkpoint>,
}

impl Checkpoints {
    /// A resource stopped. How many it had.
    pub(super) fn forget(&mut self, resource: &str) -> usize {
        let before = self.all.len();
        self.all.retain(|_, c| c.resource != resource);
        before - self.all.len()
    }

    /// What to draw, seen from `eye`, for a player at `me`.
    pub(super) fn draw(&self, eye: [f64; 3], me: [f64; 3]) -> Vec<Draw> {
        let mut near: Vec<(f64, &Checkpoint)> = self.all.values().map(|c| (apart(c.pos, eye), c)).filter(|(d, _)| *d <= SHOW_M).collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        near.truncate(MAX_SHOWN);
        let mut out = Vec::new();
        // Far ones first: the near ones cover them.
        for (_, c) in near.iter().rev() {
            c.draw(eye, me, &mut out);
        }
        out
    }
}

fn apart(a: [f64; 3], b: [f64; 3]) -> f64 {
    a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum::<f64>().sqrt()
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Body {
    Cylinder,
    Ring,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Icon {
    Arrows(u8),
    Again,
    Finish,
    Repair,
    /// A plane, rolled by this many quarter turns to the left.
    Plane(u8),
    Number,
    None,
}

/// FiveM's types as of game build 2189.
fn look(kind: i64) -> (Body, Icon) {
    const PLAIN: [Icon; 5] = [Icon::Arrows(1), Icon::Arrows(2), Icon::Arrows(3), Icon::Again, Icon::Finish];
    let of = |from: i64| PLAIN[(kind - from) as usize];
    match kind {
        5 | 11 => (Body::Cylinder, Icon::Repair),
        0..=4 => (Body::Cylinder, of(0)),
        6..=10 => (Body::Cylinder, of(6)),
        12..=16 => (Body::Ring, of(12)),
        17..=21 => (Body::None, of(17)),
        22..=36 => (Body::Cylinder, PLAIN[((kind - 22) % 5) as usize]),
        37 => (Body::Ring, Icon::Plane(0)),
        38 => (Body::Ring, Icon::Plane(1)),
        39 => (Body::Ring, Icon::Plane(3)),
        40 => (Body::Ring, Icon::Plane(2)),
        42 => (Body::Ring, Icon::None),
        44..=46 => (Body::Cylinder, Icon::Number),
        _ => (Body::Cylinder, Icon::None),
    }
}

/// The strokes of a digit in a box half as wide as it is high, from the bottom left.
fn digit(d: u8) -> &'static [&'static [[f64; 2]]] {
    match d {
        0 => &[&[[0.0, 0.0], [0.0, 1.0], [0.5, 1.0], [0.5, 0.0], [0.0, 0.0]]],
        1 => &[&[[0.1, 0.8], [0.3, 1.0], [0.3, 0.0]]],
        2 => &[&[[0.0, 1.0], [0.5, 1.0], [0.5, 0.5], [0.0, 0.5], [0.0, 0.0], [0.5, 0.0]]],
        3 => &[&[[0.0, 1.0], [0.5, 1.0], [0.5, 0.0], [0.0, 0.0]], &[[0.1, 0.5], [0.5, 0.5]]],
        4 => &[&[[0.0, 1.0], [0.0, 0.5], [0.5, 0.5]], &[[0.5, 1.0], [0.5, 0.0]]],
        5 => &[&[[0.5, 1.0], [0.0, 1.0], [0.0, 0.5], [0.5, 0.5], [0.5, 0.0], [0.0, 0.0]]],
        6 => &[&[[0.5, 1.0], [0.0, 1.0], [0.0, 0.0], [0.5, 0.0], [0.5, 0.5], [0.0, 0.5]]],
        7 => &[&[[0.0, 1.0], [0.5, 1.0], [0.2, 0.0]]],
        8 => &[&[[0.0, 0.0], [0.0, 1.0], [0.5, 1.0], [0.5, 0.0], [0.0, 0.0]], &[[0.0, 0.5], [0.5, 0.5]]],
        _ => &[&[[0.5, 0.5], [0.0, 0.5], [0.0, 1.0], [0.5, 1.0], [0.5, 0.0], [0.0, 0.0]]],
    }
}

/// A flat picture standing in the world, turned to the camera: 1.0 is `size` metres right of or above `at`.
struct Sign<'a> {
    at: [f64; 3],
    right: [f64; 2],
    size: f64,
    rgba: [u8; 4],
    out: &'a mut Vec<Draw>,
}

impl Sign<'_> {
    fn path(&mut self, how: Stroke, points: impl IntoIterator<Item = [f64; 2]>) {
        let (at, r, s) = (self.at, self.right, self.size);
        let points = points.into_iter().map(|[u, v]| [at[0] + r[0] * u * s, at[1] + r[1] * u * s, at[2] + v * s]).collect();
        self.out.push(Draw::Path { points, rgba: self.rgba, how });
    }

    /// A circle, or the part of one from `from` to `to` turns, counter-clockwise from the right.
    fn arc(&mut self, [u, v]: [f64; 2], [w, h]: [f64; 2], from: f64, to: f64) {
        let how = if to - from >= 1.0 { Stroke::Closed } else { Stroke::Open };
        let n = 20;
        let last = if how == Stroke::Closed { n } else { n + 1 };
        self.path(how, (0..last).map(|i| {
            let (sin, cos) = ((from + (to - from) * f64::from(i) / f64::from(n)) * TAU).sin_cos();
            [u + w * cos, v + h * sin]
        }));
    }

    /// The way round again: an oval with an arrow's head on its open end.
    fn again(&mut self, [u, v]: [f64; 2], s: f64) {
        self.arc([u, v], [s, 0.6 * s], 0.32, 1.17);
        self.path(Stroke::Filled, [[u - 0.05 * s, v + 0.6 * s], [u + 0.4 * s, v + 0.95 * s], [u + 0.4 * s, v + 0.25 * s]]);
    }
}

impl Checkpoint {
    fn draw(&self, eye: [f64; 3], me: [f64; 3], out: &mut Vec<Draw>) {
        let (body, icon) = look(self.kind);
        // The way to the next checkpoint. Without one, north.
        let mut way = [0, 1, 2].map(|i| self.next[i] - self.pos[i]);
        let len = apart(way, [0.0; 3]);
        way = if len > 0.01 { way.map(|w| w / len) } else { [0.0, 1.0, 0.0] };
        let radius = f64::from(self.diameter) / 2.0;
        let at = if body == Body::Ring { self.pos } else { [self.pos[0], self.pos[1], self.pos[2] + ICON_M * f64::from(self.icon_height)] };
        let flat = (eye[0] - at[0]).hypot(eye[1] - at[1]);
        // The camera's right, for one that looks here from where it is.
        let right = if flat > 0.01 { [-(eye[1] - at[1]) / flat, (eye[0] - at[0]) / flat] } else { [1.0, 0.0] };

        match body {
            Body::Cylinder => {
                let inside = (me[0] - self.pos[0]).hypot(me[1] - self.pos[1]) <= f64::from(self.radius);
                let height = if inside { self.near } else { self.far };
                let scale = [self.diameter, self.diameter, height];
                out.push(Draw::Marker(Marker { kind: 1, pos: self.pos, dir: [0.0; 3], rot: [0.0; 3], scale, rgba: self.rgba, bob: false, face_camera: false, rotate: false }));
            }
            // Flown through on the way to the next one, so it stands across that way.
            Body::Ring => {
                let across = way[0].hypot(way[1]);
                let right = if len > 0.01 && across > 0.01 { [way[1] / across, -way[0] / across] } else { right };
                let mut ring = Sign { at, right, size: radius, rgba: self.rgba, out: &mut *out };
                ring.arc([0.0; 2], [1.0; 2], 0.0, 1.0);
                ring.arc([0.0; 2], [0.85; 2], 0.0, 1.0);
            }
            Body::None => {}
        }

        let size = (f64::from(self.diameter) * 0.15).clamp(0.4, 2.0) * f64::from(self.icon_scale);
        let mut sign = Sign { at, right, size, rgba: self.icon_rgba, out };
        match icon {
            Icon::Arrows(n) => arrows(n, at, way, size, self.icon_rgba, sign.out),
            Icon::Again => sign.again([0.0; 2], 1.0),
            Icon::Finish => {
                const ACROSS: usize = 8;
                const DOWN: usize = 4;
                let side = 2.0 / ACROSS as f64;
                for i in (0..ACROSS * DOWN).filter(|i| (i % ACROSS + i / ACROSS) % 2 == 0) {
                    let (u, v) = (-1.0 + (i % ACROSS) as f64 * side, 0.5 - (i / ACROSS) as f64 * side);
                    sign.path(Stroke::Filled, [[u, v], [u + side, v], [u + side, v - side], [u, v - side]]);
                }
                sign.path(Stroke::Closed, [[-1.0, 0.5], [1.0, 0.5], [1.0, -0.5], [-1.0, -0.5]]);
            }
            Icon::Repair => {
                sign.path(Stroke::Filled, [[-0.65, -0.85], [-0.85, -0.65], [0.15, 0.35], [0.35, 0.15]]);
                sign.path(Stroke::Filled, [[0.15, 0.35], [0.1, 0.7], [0.4, 0.95], [0.45, 0.6], [0.6, 0.45], [0.95, 0.4], [0.7, 0.1], [0.35, 0.15]]);
            }
            Icon::Plane(turns) => {
                let turn = |[u, v]: [f64; 2]| (0..turns).fold([u, v], |[u, v], _| [-v, u]);
                sign.path(Stroke::Filled, [[-0.7, 0.05], [0.0, 0.12], [0.7, 0.05], [0.0, -0.08]].map(turn));
                sign.path(Stroke::Filled, [[-0.05, 0.1], [0.0, 0.45], [0.05, 0.1]].map(turn));
                sign.path(Stroke::Filled, [[-0.1, 0.0], [0.0, 0.14], [0.1, 0.0], [0.0, -0.14]].map(turn));
            }
            Icon::Number => {
                let (shape, number) = if self.reserved < 100 { (0, self.reserved.max(0)) } else { (self.reserved / 10, self.reserved % 10) };
                let digits: Vec<u8> = number.to_string().bytes().map(|b| b - b'0').collect();
                let mut u = -0.35 * digits.len() as f64 + 0.1 + if shape > 0 { 0.4 } else { 0.0 };
                for d in digits {
                    for stroke in digit(d) {
                        sign.path(Stroke::Open, stroke.iter().map(|[x, y]| [u + x, y - 0.5]));
                    }
                    u += 0.7;
                }
                let beside = [-0.45, 0.0];
                match shape {
                    10..=12 => {
                        for i in 0..shape - 9 {
                            let v = 0.3 * i as f64 - 0.4;
                            sign.path(Stroke::Open, [[-0.75, v], [-0.45, v + 0.3], [-0.15, v]]);
                        }
                    }
                    14 => sign.again(beside, 0.35),
                    13 | 15..=18 => sign.arc(beside, [0.3; 2], 0.0, 1.0),
                    _ => {}
                }
            }
            Icon::None => {}
        }
    }
}

/// `n` arrowheads behind each other along `way`: four edges to the tip, so they read from every side.
fn arrows(n: u8, at: [f64; 3], way: [f64; 3], size: f64, rgba: [u8; 4], out: &mut Vec<Draw>) {
    let flat = way[0].hypot(way[1]);
    let side = if flat > 1e-3 { [way[1] / flat, -way[0] / flat, 0.0] } else { [1.0, 0.0, 0.0] };
    let up = [side[1] * way[2] - side[2] * way[1], side[2] * way[0] - side[0] * way[2], side[0] * way[1] - side[1] * way[0]];
    for i in 0..n {
        let along = (f64::from(i) - f64::from(n - 1) / 2.0) * size * 0.9;
        let p = |w: f64, s: f64, u: f64| [0, 1, 2].map(|k| at[k] + way[k] * (along + w * size) + side[k] * s * size + up[k] * u * size);
        let (tip, wings) = (p(0.7, 0.0, 0.0), [p(-0.5, -0.7, 0.0), p(-0.5, 0.0, 0.5), p(-0.5, 0.7, 0.0), p(-0.5, 0.0, -0.5)]);
        out.push(Draw::Path { points: vec![wings[0], tip, wings[2]], rgba, how: Stroke::Open });
        out.push(Draw::Path { points: vec![wings[1], tip, wings[3]], rgba, how: Stroke::Open });
        out.push(Draw::Path { points: wings.to_vec(), rgba, how: Stroke::Closed });
    }
}

/// This frame's checkpoints; empty where nothing can be drawn.
pub(crate) fn tick(side: &ClientSide) -> Vec<Draw> {
    let all = side.checkpoints.borrow();
    if all.all.is_empty() {
        return Vec::new();
    }
    let host = side.host.borrow();
    let Some(me) = host.entity(LOCAL_PED).map(|e| e.pos).filter(|_| host.feature(Feature::Draw).is_ok()) else { return Vec::new() };
    all.draw(host.camera_pos().unwrap_or(me), me)
}

pub(super) fn natives(cx: &Rc<Ctx>, lua: &Lua, n: &Table) -> mlua::Result<()> {
    let c = cx.clone();
    n.set("checkpoint_add", lua.create_function(move |_, a: mlua::Variadic<Value>| {
        const NAME: &str = "CreateCheckpoint";
        let g = |i: usize| a.get(i).cloned().unwrap_or(Value::Nil);
        let side = c.get()?;
        let int = |v: Value| num(&v, 0.0).unwrap_or(0.0).clamp(-1.0, 1.0e6) as i64;
        let pos = point(NAME, &g(1), &g(2), &g(3))?;
        let next = point(NAME, &g(4), &g(5), &g(6))?;
        let diameter = num(&g(7), f64::NAN).filter(|d| (0.0..=1000.0).contains(d)).ok_or_else(|| lua_err("CreateCheckpoint: the diameter must be 0 to 1000 metres"))? as f32;
        let rgba = [channel(&g(8)), channel(&g(9)), channel(&g(10)), channel(&g(11))];
        if let Err(why) = side.host.borrow().feature(Feature::Draw) {
            c.note(NAME, &HostError::Unsupported(why));
        }
        let mut all = side.checkpoints.borrow_mut();
        let theirs = all.all.values().filter(|x| x.resource == c.res.name()).count();
        if theirs >= MAX_CHECKPOINTS_PER_RESOURCE || all.all.len() >= MAX_CHECKPOINTS {
            c.note(NAME, &HostError::failed(format!("this resource has {theirs} checkpoints and all have {}: the limits are {MAX_CHECKPOINTS_PER_RESOURCE} and {MAX_CHECKPOINTS}", all.all.len())));
            return Ok(0);
        }
        all.made += 1;
        let id = all.made;
        all.all.insert(id, Checkpoint {
            resource: c.res.name().to_string(),
            kind: int(g(0)),
            pos,
            next,
            diameter,
            rgba,
            icon_rgba: rgba,
            reserved: int(g(12)),
            near: HEIGHT_M,
            far: HEIGHT_M,
            radius: diameter / 2.0,
            icon_height: 1.0,
            icon_scale: 1.0,
        });
        Ok(id)
    })?)?;
    let c = cx.clone();
    n.set("checkpoint_remove", lua.create_function(move |_, id: Value| {
        c.get()?.checkpoints.borrow_mut().all.remove(&entity(&id));
        Ok(())
    })?)?;
    let c = cx.clone();
    n.set("checkpoint_set", lua.create_function(move |_, (id, field, a): (Value, String, mlua::Variadic<Value>)| {
        let g = |i: usize| a.get(i).cloned().unwrap_or(Value::Nil);
        let side = c.get()?;
        let mut all = side.checkpoints.borrow_mut();
        let Some(x) = all.all.get_mut(&entity(&id)) else { return Ok(()) };
        let metres = |i: usize, default: f32| f(&g(i), f64::from(default)).clamp(0.0, 1000.0);
        match field.as_str() {
            "height" => (x.near, x.far, x.radius) = (metres(0, x.near), metres(1, x.far), metres(2, x.radius)),
            "rgba" => x.rgba = [0, 1, 2, 3].map(|i| channel(&g(i))),
            "icon_rgba" => x.icon_rgba = [0, 1, 2, 3].map(|i| channel(&g(i))),
            "icon_height" => x.icon_height = f(&g(0), 1.0).clamp(-100.0, 100.0),
            "icon_scale" => x.icon_scale = f(&g(0), 1.0).clamp(0.0, 100.0),
            _ => return Err(lua_err(format!("unknown checkpoint field {field}"))),
        }
        Ok(())
    })?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn types_as_fivems_pictures_show_them() {
        assert_eq!(look(0), (Body::Cylinder, Icon::Arrows(1)));
        assert_eq!(look(4), (Body::Cylinder, Icon::Finish));
        assert_eq!(look(11), (Body::Cylinder, Icon::Repair));
        assert_eq!(look(16), (Body::Ring, Icon::Finish));
        assert_eq!(look(19), (Body::None, Icon::Arrows(3)));
        assert_eq!((look(25), look(31), look(33)), ((Body::Cylinder, Icon::Again), (Body::Cylinder, Icon::Finish), (Body::Cylinder, Icon::Arrows(2))));
        assert_eq!(look(40), (Body::Ring, Icon::Plane(2)));
        assert_eq!(look(45), (Body::Cylinder, Icon::Number));
        for kind in [-1, 41, 43, 47, 49, 50, 1_000_000] {
            assert_eq!(look(kind), (Body::Cylinder, Icon::None), "{kind}");
        }
    }
}
