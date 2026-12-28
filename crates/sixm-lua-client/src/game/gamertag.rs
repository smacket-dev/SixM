//! Gamer tags (`CreateFakeMpGamerTag`, `CreateMpGamerTagWithCrewColor` and the `...MpGamerTag...` functions), written from
//! FiveM's documentation of their components and its native reference. SixM draws them itself: names as text, a health
//! bar, and icons of its own over a ped's head, smaller with distance. Those too far from the camera or behind a wall
//! aren't drawn, where the game can tell ([`Feature::Sight`]).

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use sixm_lua_core::mlua::{self, Lua, Table, Value};
use sixm_lua_core::script_error as lua_err;

use super::hud_colours::HUD_COLOURS;
use super::screen::{channel, clean, f};
use super::{entity, look_up, num, Ctx};
use crate::host::{remote_ped, remote_player, Align, Anchor, Draw, Entity, EntityInfo, Feature, HostError, Stroke, TextStyle, LOCAL_PED};
use crate::{player_arg, ClientSide};

pub const MAX_TAGS: usize = 1024;
/// Tags one resource may have at once.
pub const MAX_TAGS_PER_RESOURCE: usize = 256;
/// Tags of peds that are no player's: past every player's id.
const FIRST_FAKE: i64 = 256;
const MAX_NAME: usize = 128;
/// The nearest this many are drawn.
const MAX_SHOWN: usize = 64;
/// How far tags show until a script says (`SetMpGamerTagsVisibleDistance`).
const DISTANCE_M: f64 = 100.0;
/// A tag's lower edge over the ped's position.
const HEAD_M: f64 = 1.15;

const COMPONENTS: usize = 30;
const NAME: usize = 0;
const CREW: usize = 1;
const HEALTH: usize = 2;
const BIG_TEXT: usize = 3;
const WANTED: usize = 7;
const NAME_NEARBY: usize = 11;
const RANK: usize = 15;
const BAG: usize = 17;

const WHITE: [u8; 3] = [240, 240, 240];
const GREEN: [u8; 3] = [114, 204, 114];
const ARMOUR: [u8; 3] = [93, 182, 229];
const BACK: [u8; 3] = [32, 32, 32];

#[derive(Clone, Copy, Debug)]
struct Component {
    visible: bool,
    alpha: u8,
    rgb: [u8; 3],
}

#[derive(Clone, Debug)]
pub(crate) struct Tag {
    resource: String,
    ped: Entity,
    name: String,
    crew: String,
    rank: i64,
    big_text: String,
    wanted: i64,
    bags: i64,
    components: [Component; COMPONENTS],
    health_rgb: [u8; 3],
    /// Health a script gave (share of the bar), shown while `own_health`.
    own_health: bool,
    given: f32,
    vehicle_health: bool,
}

#[derive(Default)]
pub(crate) struct Tags {
    made: i64,
    all: BTreeMap<i64, Tag>,
    /// The distance and the resource that set it.
    distance: Option<(f64, String)>,
}

impl Tags {
    /// A resource stopped. How many it had.
    pub(super) fn forget(&mut self, resource: &str) -> usize {
        let before = self.all.len();
        self.all.retain(|_, t| t.resource != resource);
        self.distance.take_if(|(_, r)| r == resource);
        before - self.all.len()
    }

    /// The next player with this id starts without a tag.
    pub(crate) fn player_left(&mut self, id: u8) {
        self.all.remove(&i64::from(id));
    }
}

/// How large a tag is, `far` metres away: the scale of its text.
fn size(far: f64) -> f32 {
    (0.42 - far * 0.004).max(0.24) as f32
}

/// An icon's parts in a square from -1 to 1, y down.
enum Part {
    Fill(&'static [[f32; 2]]),
    Line(&'static [[f32; 2]]),
    Loop(&'static [[f32; 2]]),
    Word(&'static str),
}

const RING: &[[f32; 2]] = &[[0.8, 0.0], [0.69, 0.4], [0.4, 0.69], [0.0, 0.8], [-0.4, 0.69], [-0.69, 0.4], [-0.8, 0.0], [-0.69, -0.4], [-0.4, -0.69], [0.0, -0.8], [0.4, -0.69], [0.69, -0.4]];
const DOWN: &[Part] = &[Part::Fill(&[[-0.8, -0.5], [0.8, -0.5], [0.0, 0.7]])];

fn icon(component: usize) -> &'static [Part] {
    use Part::*;
    match component {
        // A loudspeaker.
        4 => &[
            Fill(&[[-0.9, -0.3], [-0.45, -0.3], [0.05, -0.8], [0.05, 0.8], [-0.45, 0.3], [-0.9, 0.3]]),
            Line(&[[0.3, -0.35], [0.45, 0.0], [0.3, 0.35]]),
            Line(&[[0.6, -0.65], [0.85, 0.0], [0.6, 0.65]]),
        ],
        // In a menu: three lines.
        5 => &[
            Fill(&[[-0.8, -0.7], [0.8, -0.7], [0.8, -0.4], [-0.8, -0.4]]),
            Fill(&[[-0.8, -0.15], [0.8, -0.15], [0.8, 0.15], [-0.8, 0.15]]),
            Fill(&[[-0.8, 0.4], [0.8, 0.4], [0.8, 0.7], [-0.8, 0.7]]),
        ],
        // Passive: a shield.
        6 => &[Loop(&[[0.0, -0.9], [0.75, -0.6], [0.7, 0.2], [0.0, 0.9], [-0.7, 0.2], [-0.75, -0.6]])],
        WANTED => &[Fill(&[[0.0, -0.95], [0.24, -0.32], [0.9, -0.29], [0.38, 0.12], [0.56, 0.77], [0.0, 0.4], [-0.56, 0.77], [-0.38, 0.12], [-0.9, -0.29], [-0.24, -0.32]])],
        // Driver: a steering wheel. Co-driver: a seat.
        8 => &[Loop(RING), Line(&[[-0.8, 0.0], [0.8, 0.0]]), Line(&[[0.0, 0.0], [0.0, 0.8]])],
        9 => &[Line(&[[-0.6, -0.9], [-0.4, 0.4], [0.6, 0.4], [0.6, 0.9]]), Loop(&[[-0.3, -0.3], [0.0, -0.3], [0.1, 0.1], [-0.2, 0.1]])],
        // Tagged: cross hairs.
        10 => &[Loop(RING), Line(&[[-1.0, 0.0], [-0.4, 0.0]]), Line(&[[0.4, 0.0], [1.0, 0.0]]), Line(&[[0.0, -1.0], [0.0, -0.4]]), Line(&[[0.0, 0.4], [0.0, 1.0]])],
        12 | 18 | 21 => DOWN,
        // A parcel.
        13 => &[Loop(&[[-0.8, -0.7], [0.8, -0.7], [0.8, 0.8], [-0.8, 0.8]]), Line(&[[0.0, -0.7], [0.0, 0.8]]), Line(&[[-0.8, -0.2], [0.8, -0.2]])],
        // Following: two arrowheads up.
        14 => &[Line(&[[-0.7, 0.0], [0.0, -0.7], [0.7, 0.0]]), Line(&[[-0.7, 0.7], [0.0, 0.0], [0.7, 0.7]])],
        // Typing: a speech bubble.
        16 => &[
            Loop(&[[-0.9, -0.7], [0.9, -0.7], [0.9, 0.4], [-0.2, 0.4], [-0.5, 0.85], [-0.5, 0.4], [-0.9, 0.4]]),
            Fill(&[[-0.6, -0.3], [-0.3, -0.3], [-0.3, 0.0], [-0.6, 0.0]]),
            Fill(&[[-0.15, -0.3], [0.15, -0.3], [0.15, 0.0], [-0.15, 0.0]]),
            Fill(&[[0.3, -0.3], [0.6, -0.3], [0.6, 0.0], [0.3, 0.0]]),
        ],
        BAG => &[Fill(&[[-0.9, -0.2], [0.9, -0.2], [0.7, 0.8], [-0.7, 0.8]]), Line(&[[-0.4, -0.2], [-0.3, -0.75], [0.3, -0.75], [0.4, -0.2]])],
        19 => &[Word("CEO")],
        20 => &[Word("MC")],
        22 => &[Word("P")],
        23 => &[Word("VP")],
        24 => &[Word("RC")],
        25 => &[Word("SGT")],
        26 => &[Word("ENF")],
        27 => &[Word("PRO")],
        // A transmitter: a mast and its waves.
        28 => &[Line(&[[0.0, 0.9], [0.0, -0.2]]), Line(&[[-0.35, -0.6], [-0.5, -0.2], [-0.35, 0.2]]), Line(&[[0.35, -0.6], [0.5, -0.2], [0.35, 0.2]]), Line(&[[-0.7, -0.9], [-0.95, -0.2], [-0.7, 0.5]]), Line(&[[0.7, -0.9], [0.95, -0.2], [0.7, 0.5]])],
        29 => &[Fill(&[[0.3, -0.3], [0.6, 0.1], [0.5, 0.6], [0.0, 0.85], [-0.5, 0.6], [-0.7, 0.1], [-0.4, -0.3]]), Line(&[[0.1, -0.3], [0.3, -0.8], [0.8, -0.8]])],
        _ => &[],
    }
}

impl Tag {
    /// One component's colour, if it shows.
    fn shows(&self, component: usize) -> Option<[u8; 4]> {
        let c = self.components[component];
        (c.visible && c.alpha > 0).then_some([c.rgb[0], c.rgb[1], c.rgb[2], c.alpha])
    }

    /// Draws the tag over `ped`, `far` metres from the camera, from the head up.
    fn draw(&self, ped: &EntityInfo, health: f32, far: f64, out: &mut Vec<Draw>) {
        let scale = size(far);
        // Shares of the picture's height, and of its width (it is always 16:9).
        let line = scale * 0.065 * 1.35;
        let wide = 9.0 / 16.0;
        let head = [ped.pos[0], ped.pos[1], ped.pos[2] + HEAD_M];
        let at = |x: f32, y: f32| Anchor::World(head, [x, y]);
        let mut y = 0.0;
        fn text(out: &mut Vec<Draw>, at: Anchor, text: &str, scale: f32, rgba: [u8; 4]) {
            let style = TextStyle { font: 4, scale, rgba, align: Align::Centre, wrap: [0.0, 1.0], outline: true, shadow: false };
            out.push(Draw::Text { text: text.to_string(), at, style });
        }

        if let Some([.., alpha]) = self.shows(HEALTH) {
            let (w, h) = (line * 3.2 * wide, line * 0.22);
            let mut bar = |share: f32, rgb: [u8; 3]| {
                y -= h * 1.5;
                out.push(Draw::Rect { at: at(0.0, y), size: [w + 0.2 * h * wide, h * 1.2], rgba: [BACK[0], BACK[1], BACK[2], alpha] });
                if share > 0.0 {
                    out.push(Draw::Rect { at: at(w * (share - 1.0) / 2.0, y), size: [w * share, h * 0.8], rgba: [rgb[0], rgb[1], rgb[2], alpha] });
                }
            };
            if ped.armour > 0 {
                bar((ped.armour as f32 / 100.0).min(1.0), ARMOUR);
            }
            bar(health, self.health_rgb);
            y -= h;
        }
        if let Some(rgba) = self.shows(CREW).filter(|_| !self.crew.is_empty()) {
            y -= line * 0.75;
            text(out, at(0.0, y), &format!("[{}]", self.crew), scale * 0.75, rgba);
        }
        if let Some(rgba) = self.shows(NAME).or(self.shows(NAME_NEARBY)).filter(|_| !self.name.is_empty()) {
            y -= line;
            text(out, at(0.0, y), &self.name, scale, rgba);
        }
        if let Some(rgba) = self.shows(BIG_TEXT).filter(|_| !self.big_text.is_empty()) {
            y -= line * 1.3;
            text(out, at(0.0, y), &self.big_text, scale * 1.3, rgba);
        }

        // The icons in a row, each with its number.
        let number = |c: usize| match c {
            WANTED => self.wanted,
            RANK => self.rank,
            BAG => self.bags,
            _ => 0,
        };
        let row: Vec<(usize, [u8; 4])> = (0..COMPONENTS)
            .filter(|c| !icon(*c).is_empty() || *c == RANK)
            .filter(|c| !matches!(*c, WANTED | RANK) || number(*c) > 0)
            .filter_map(|c| Some((c, self.shows(c)?)))
            .collect();
        let half = line * 0.42;
        let step = half * 2.6 * wide;
        for (i, (c, rgba)) in row.iter().enumerate() {
            let x = (i as f32 - (row.len() as f32 - 1.0) / 2.0) * step;
            let middle = y - half * 1.4;
            let word = |out: &mut Vec<Draw>, s: &str, rgba: [u8; 4]| text(out, at(x, middle - line * 0.32), s, scale * 0.6, rgba);
            let digits = if number(*c) > 0 { number(*c).to_string() } else { String::new() };
            if *c == RANK {
                word(out, &digits, *rgba);
                continue;
            }
            for part in icon(*c) {
                let (how, points) = match part {
                    Part::Fill(p) => (Stroke::Filled, p),
                    Part::Line(p) => (Stroke::Open, p),
                    Part::Loop(p) => (Stroke::Closed, p),
                    Part::Word(s) => {
                        word(out, s, *rgba);
                        continue;
                    }
                };
                let points = points.iter().map(|[px, py]| [px * half * wide, py * half]).collect();
                out.push(Draw::Shape { at: at(x, middle), points, rgba: *rgba, how });
            }
            if !digits.is_empty() {
                word(out, &digits, [255, 255, 255, rgba[3]]);
            }
        }
    }
}

/// This frame's tags; empty where nothing can be drawn.
pub(crate) fn tick(side: &ClientSide) -> Vec<Draw> {
    let tags = side.tags.borrow();
    let mut watched = BTreeSet::new();
    let mut near = Vec::new();
    let me = side.host.borrow().entity(LOCAL_PED).map(|e| e.pos).filter(|_| side.host.borrow().feature(Feature::Draw).is_ok());
    if let Some(me) = me.filter(|_| !tags.all.is_empty()) {
        let eye = side.host.borrow().camera_pos().unwrap_or(me);
        let reach = tags.distance.as_ref().map_or(DISTANCE_M, |(d, _)| *d);
        for tag in tags.all.values() {
            let Some(ped) = look_up(side, tag.ped) else { continue };
            let far = (0..3).map(|i| (ped.pos[i] - eye[i]).powi(2)).sum::<f64>().sqrt();
            if far <= reach && (0..COMPONENTS).any(|c| tag.shows(c).is_some()) {
                near.push((far, tag, ped));
            }
        }
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        near.truncate(MAX_SHOWN);
        near.reverse(); // the near ones cover the far ones
        watched.extend(near.iter().map(|(_, tag, _)| tag.ped));
    }
    watched.remove(&LOCAL_PED);
    if *side.watched.borrow() != watched {
        side.host.borrow_mut().watch(&watched);
        *side.watched.borrow_mut() = watched;
    }
    let mut out = Vec::new();
    for (far, tag, ped) in near {
        if tag.ped != LOCAL_PED && side.host.borrow().behind_wall(tag.ped) {
            continue;
        }
        let share = |h: i32, max: i32| if max > 0 { (h as f32 / max as f32).clamp(0.0, 1.0) } else { 0.0 };
        let vehicle = if tag.vehicle_health && ped.vehicle != 0 { look_up(side, ped.vehicle) } else { None };
        let health = match vehicle {
            Some(v) => share(v.health, v.max_health),
            None if tag.own_health => tag.given,
            None => share(ped.health, ped.max_health),
        };
        tag.draw(&ped, health, far, &mut out);
    }
    out
}

/// A yes or no as FiveM's natives take it: 0 is no.
fn on(v: &Value) -> bool {
    !matches!(v, Value::Nil | Value::Boolean(false) | Value::Integer(0)) && !matches!(v, Value::Number(n) if *n == 0.0)
}

/// Text on a tag. Nothing is asked of a table: its `__tostring` would run script code while the tags are borrowed.
fn words(v: &Value, max: usize) -> String {
    match v {
        Value::String(s) => clean(&s.to_string_lossy(), max).replace('\n', " "),
        Value::Integer(i) => i.to_string(),
        Value::Number(n) => clean(&n.to_string(), max),
        _ => String::new(),
    }
}

fn hud_colour(v: &Value) -> Option<[u8; 3]> {
    usize::try_from(entity(v)).ok().and_then(|i| HUD_COLOURS.get(i)).copied()
}

pub(super) fn natives(cx: &Rc<Ctx>, lua: &Lua, n: &Table) -> mlua::Result<()> {
    let c = cx.clone();
    n.set("tag_add", lua.create_function(move |_, (native, player, who, name, crew, rank, r, g, b): (String, bool, Value, Value, Value, Value, Value, Value, Value)| {
        let side = c.get()?;
        let refuse = |why: String| {
            c.note(&native, &HostError::failed(why));
            Ok(-1)
        };
        // A player's tag has the player's id. FiveM's own example gives this function a ped, so another player's ped will do.
        let (id, ped) = if player {
            let id = match (remote_player(entity(&who)), player_arg(&who)) {
                (Some(id), _) => Some(id),
                (None, Some(-1)) => side.me.get(),
                (None, id) => id.and_then(|id| u8::try_from(id).ok()),
            };
            match id.filter(|id| side.players.borrow().contains_key(id)) {
                Some(id) if side.me.get() == Some(id) => (Some(i64::from(id)), LOCAL_PED),
                Some(id) => (Some(i64::from(id)), remote_ped(id)),
                None => return refuse("there is no such player".into()),
            }
        } else {
            let e = entity(&who);
            if c.ent(e)?.is_none() {
                return refuse(format!("no ped {e}"));
            }
            (None, e)
        };
        for (feature, what) in [(Feature::Draw, native.as_str()), (Feature::Sight, "Hiding gamer tags behind walls")] {
            if let Err(why) = side.host.borrow().feature(feature) {
                c.note(what, &HostError::Unsupported(why));
            }
        }
        let mut tags = side.tags.borrow_mut();
        let known = id.is_some_and(|id| tags.all.get(&id).is_some_and(|t| t.resource == c.res.name()));
        let theirs = tags.all.values().filter(|t| t.resource == c.res.name()).count();
        if !known && (theirs >= MAX_TAGS_PER_RESOURCE || tags.all.len() >= MAX_TAGS) {
            return refuse(format!("this resource has {theirs} gamer tags and all have {}: the limits are {MAX_TAGS_PER_RESOURCE} and {MAX_TAGS}", tags.all.len()));
        }
        let id = id.unwrap_or_else(|| {
            tags.made += 1;
            FIRST_FAKE + tags.made - 1
        });
        let mut components = [Component { visible: false, alpha: 255, rgb: WHITE }; COMPONENTS];
        // As FiveM's reference has it: a player's tag starts with nothing visible, and the health bar with no alpha.
        components[NAME].visible = !player;
        components[HEALTH].alpha = 0;
        if player {
            components[CREW].rgb = [channel(&r), channel(&g), channel(&b)];
        }
        tags.all.insert(id, Tag {
            resource: c.res.name().to_string(),
            ped,
            name: words(&name, MAX_NAME),
            crew: words(&crew, 16),
            rank: entity(&rank).clamp(0, 9999),
            big_text: String::new(),
            wanted: 0,
            bags: 0,
            components,
            health_rgb: GREEN,
            own_health: false,
            given: 1.0,
            vehicle_health: false,
        });
        Ok(id)
    })?)?;
    let c = cx.clone();
    n.set("tag_remove", lua.create_function(move |_, id: Value| {
        c.get()?.tags.borrow_mut().all.remove(&entity(&id));
        Ok(())
    })?)?;
    let c = cx.clone();
    n.set("tag_active", lua.create_function(move |_, id: Value| Ok(c.get()?.tags.borrow().all.contains_key(&entity(&id))))?)?;
    let c = cx.clone();
    n.set("tag_distance", lua.create_function(move |_, d: Value| {
        let d = num(&d, DISTANCE_M).filter(|d| *d >= 0.0).ok_or_else(|| lua_err("SetMpGamerTagsVisibleDistance: the distance must be a number from 0"))?;
        c.get()?.tags.borrow_mut().distance = Some((d, c.res.name().to_string()));
        Ok(())
    })?)?;
    let c = cx.clone();
    n.set("tag_set", lua.create_function(move |_, (id, field, a): (Value, String, mlua::Variadic<Value>)| {
        let v = |i: usize| a.get(i).cloned().unwrap_or(Value::Nil);
        let side = c.get()?;
        let mut tags = side.tags.borrow_mut();
        let Some(tag) = tags.all.get_mut(&entity(&id)) else { return Ok(()) };
        // Those that are about one component; a number that is none changes nothing.
        let component = usize::try_from(entity(&v(0))).ok().filter(|i| *i < COMPONENTS);
        match (field.as_str(), component) {
            ("name", _) => tag.name = words(&v(0), MAX_NAME),
            ("big_text", _) => tag.big_text = words(&v(0), MAX_NAME),
            ("wanted", _) => tag.wanted = entity(&v(0)).clamp(0, 9),
            ("bags", _) => tag.bags = entity(&v(0)).clamp(0, 999),
            ("health_colour", _) => tag.health_rgb = hud_colour(&v(0)).unwrap_or(tag.health_rgb),
            ("own_health", _) => tag.own_health = on(&v(0)),
            ("health", _) => {
                let max = f(&v(1), 0.0);
                tag.given = if max > 0.0 { (f(&v(0), 0.0) / max).clamp(0.0, 1.0) } else { 0.0 };
            }
            ("vehicle_health", _) => tag.vehicle_health = on(&v(0)),
            ("visible_all", _) => tag.components.iter_mut().for_each(|x| x.visible = on(&v(0))),
            ("visible", Some(i)) => tag.components[i].visible = on(&v(1)),
            ("alpha", Some(i)) => tag.components[i].alpha = channel(&v(1)),
            ("colour", Some(i)) => tag.components[i].rgb = hud_colour(&v(1)).unwrap_or(tag.components[i].rgb),
            ("rgb", Some(i)) => tag.components[i].rgb = [channel(&v(1)), channel(&v(2)), channel(&v(3))],
            ("visible" | "alpha" | "colour" | "rgb", None) => {}
            _ => return Err(lua_err(format!("unknown gamer tag field {field}"))),
        }
        Ok(())
    })?)?;
    Ok(())
}
