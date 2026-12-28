//! Map and screen helpers for client scripts (`N.*`, wrapped in FiveM's names by `client.lua`): blips, per-frame
//! drawing (markers, text, rectangles), world-to-screen, subtitles and key mappings. Same rules as the rest of
//! `game.rs`: a refusal does nothing, returns FiveM's empty value and logs once per native and resource.

use std::rc::Rc;

use sixm_lua_core::mlua::{self, Lua, Table, Value};
use sixm_lua_core::script_error as lua_err;

use super::{entity, num, Ctx};
use crate::controls;
use crate::host::{Align, Anchor, Blip, BlipAt, BlipInfo, Draw, Feature, HostError, Marker, TextStyle, FIRST_BLIP};

/// Draw calls all resources may make in one tick; more are dropped (and logged once).
pub const MAX_DRAWS: usize = 2048;
/// Blips all resources may have at once.
pub const MAX_BLIPS: usize = 1024;
/// Longest text one draw, subtitle or blip name takes (characters).
const MAX_TEXT: usize = 400;

pub(super) fn clean(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control() || *c == '\n').take(max).collect()
}

/// A colour channel: 0..255, anything else clamped; nil is 255.
pub(super) fn channel(v: &Value) -> u8 {
    num(v, 255.0).filter(|x| x.is_finite()).unwrap_or(255.0).clamp(0.0, 255.0) as u8
}

pub(super) fn f(v: &Value, default: f64) -> f32 {
    num(v, default).filter(|x| x.is_finite()).unwrap_or(default) as f32
}

fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Nil | Value::Boolean(false))
}

/// A world point from three finite numbers, or an error naming the native.
pub(super) fn point(native: &str, x: &Value, y: &Value, z: &Value) -> mlua::Result<[f64; 3]> {
    match (num(x, f64::NAN), num(y, f64::NAN), num(z, f64::NAN)) {
        (Some(x), Some(y), Some(z)) if x.is_finite() && y.is_finite() && z.is_finite() => Ok([x, y, z]),
        _ => Err(lua_err(format!("{native}: coordinates must be finite numbers"))),
    }
}

/// The draw origin a script set (`SetDrawOrigin`), if any: a world point.
fn origin(v: &Value) -> Option<[f64; 3]> {
    let Value::Table(t) = v else { return None };
    let get = |k: &str| t.get::<Value>(k).ok().and_then(|v| num(&v, f64::NAN)).filter(|x| x.is_finite());
    Some([get("x")?, get("y")?, get("z")?])
}

fn anchor(at: [f32; 2], origin: Option<[f64; 3]>) -> Anchor {
    match origin {
        Some(o) => Anchor::World(o, at),
        None => Anchor::Screen(at),
    }
}

impl Ctx {
    /// Queues a draw for this tick if drawing works here.
    fn draw(&self, native: &str, d: Draw) -> mlua::Result<()> {
        let side = self.get()?;
        if let Err(why) = side.host.borrow().feature(Feature::Draw) {
            self.note(native, &HostError::Unsupported(why));
            return Ok(());
        }
        let mut draws = side.draws.borrow_mut();
        if draws.len() >= MAX_DRAWS {
            drop(draws);
            self.note(native, &HostError::failed(format!("more than {MAX_DRAWS} draws in one frame; the rest are dropped")));
            return Ok(());
        }
        draws.push(d);
        Ok(())
    }

    /// The surface behind a texture name; `None` (noted once) if it isn't an open in-world page's.
    fn surface(&self, native: &str, dict: &str, texture: &str) -> mlua::Result<Option<u32>> {
        let side = self.get()?;
        let found = side.nui.borrow().texture_surface(dict, texture);
        if found.is_none() {
            self.note(native, &HostError::failed("the texture isn't an open in-world page's (CreateRuntimeTextureFromDuiHandle); the game's own textures can't be drawn yet"));
        }
        Ok(found)
    }

    /// Applies `change` to blip `id` and shows it; `false` if there's no such blip or the host refused.
    fn blip(&self, native: &str, id: Blip, change: impl FnOnce(&mut BlipInfo)) -> mlua::Result<bool> {
        let side = self.get()?;
        let Some(mut info) = side.blips.borrow().get(&id).map(|(_, b)| b.clone()) else { return Ok(false) };
        let before = info.clone();
        change(&mut info);
        if info == before {
            return Ok(true);
        }
        // A route the game can't draw is noted and left off; the rest of the blip still changes.
        if info.route && !before.route {
            if let Err(why) = side.host.borrow().feature(Feature::BlipRoutes) {
                self.note(native, &HostError::Unsupported(why));
                info.route = false;
            }
        }
        let r = side.host.borrow_mut().set_blip(id, &info);
        if let Err(e) = r {
            self.note(native, &e);
            return Ok(false);
        }
        if let Some(b) = side.blips.borrow_mut().get_mut(&id) {
            b.1 = info;
        }
        Ok(true)
    }
}

pub(super) fn natives(cx: &Rc<Ctx>, lua: &Lua, n: &Table) -> mlua::Result<()> {
    // Blips.
    let c = cx.clone();
    n.set("blip_add", lua.create_function(move |_, (native, kind, a, b, cc, d): (String, String, Value, Value, Value, Value)| {
        let side = c.get()?;
        let at = match kind.as_str() {
            "entity" => {
                let e = entity(&a);
                if c.ent(e)?.is_none() {
                    c.note(&native, &HostError::failed(format!("no entity {e}")));
                    return Ok(0);
                }
                BlipAt::Entity(e)
            }
            "radius" => {
                let r = num(&d, f64::NAN).filter(|r| r.is_finite() && *r > 0.0).ok_or_else(|| lua_err(format!("{native}: the radius must be a positive number")))?;
                BlipAt::Radius(point(&native, &a, &b, &cc)?, r.min(100_000.0) as f32)
            }
            _ => BlipAt::Coord(point(&native, &a, &b, &cc)?),
        };
        if side.blips.borrow().len() >= MAX_BLIPS {
            c.note(&native, &HostError::failed(format!("scripts already have {MAX_BLIPS} blips")));
            return Ok(0);
        }
        let id = side.next_blip.get().max(FIRST_BLIP);
        let info = BlipInfo::new(at);
        let r = side.host.borrow_mut().set_blip(id, &info);
        if let Err(e) = r {
            c.note(&native, &e);
            return Ok(0);
        }
        side.next_blip.set(id + 1);
        side.blips.borrow_mut().insert(id, (c.res.name().to_string(), info));
        Ok(id)
    })?)?;
    let c = cx.clone();
    n.set("blip_remove", lua.create_function(move |_, b: Value| {
        let side = c.get()?;
        let id = entity(&b);
        if side.blips.borrow_mut().remove(&id).is_some() {
            side.host.borrow_mut().remove_blip(id);
        }
        Ok(())
    })?)?;
    let c = cx.clone();
    n.set("blip_exists", lua.create_function(move |_, b: Value| Ok(c.get()?.blips.borrow().contains_key(&entity(&b))))?)?;
    let c = cx.clone();
    n.set("blip_of_entity", lua.create_function(move |_, e: Value| {
        let e = entity(&e);
        let side = c.get()?;
        let found = side.blips.borrow().iter().find(|(_, (_, b))| b.at == BlipAt::Entity(e)).map(|(id, _)| *id);
        Ok(found.unwrap_or(0))
    })?)?;
    let c = cx.clone();
    n.set("blip_set", lua.create_function(move |_, (native, b, field, v, w, x): (String, Value, String, Value, Value, Value)| {
        let id = entity(&b);
        let int = |v: &Value| num(v, 0.0).filter(|x| x.is_finite()).unwrap_or(0.0).clamp(-1.0e9, 1.0e9) as i32;
        match field.as_str() {
            "sprite" => c.blip(&native, id, |i| i.sprite = int(&v)),
            "colour" => c.blip(&native, id, |i| i.colour = int(&v)),
            "route_colour" => c.blip(&native, id, |i| i.route_colour = int(&v)),
            "display" => c.blip(&native, id, |i| i.display = int(&v)),
            "scale" => c.blip(&native, id, |i| i.scale = f(&v, 1.0).clamp(0.0, 100.0)),
            "alpha" => c.blip(&native, id, |i| i.alpha = channel(&v)),
            "short_range" => c.blip(&native, id, |i| i.short_range = truthy(&v)),
            "route" => c.blip(&native, id, |i| i.route = truthy(&v)),
            "flashes" => c.blip(&native, id, |i| i.flashes = truthy(&v)),
            "name" => {
                let name = match &v {
                    Value::String(s) => clean(&s.to_string_lossy(), 64),
                    _ => String::new(),
                };
                c.blip(&native, id, |i| i.name = name)
            }
            "coords" => {
                let p = point(&native, &v, &w, &x)?;
                c.blip(&native, id, |i| match &mut i.at {
                    BlipAt::Coord(at) | BlipAt::Radius(at, _) => *at = p,
                    BlipAt::Entity(_) => {}
                })
            }
            _ => Err(lua_err(format!("{native}: unknown blip field {field}"))),
        }
    })?)?;
    let c = cx.clone();
    n.set("blip_get", lua.create_function(move |lua, (b, field): (Value, String)| {
        let side = c.get()?;
        let info = side.blips.borrow().get(&entity(&b)).map(|(_, i)| i.clone());
        let Some(i) = info else {
            return Ok(mlua::MultiValue::from_vec(match field.as_str() {
                "coords" => vec![Value::Number(0.0), Value::Number(0.0), Value::Number(0.0)],
                "route" | "flashes" | "short_range" => vec![Value::Boolean(false)],
                _ => vec![Value::Integer(0)],
            }));
        };
        Ok(mlua::MultiValue::from_vec(match field.as_str() {
            "sprite" => vec![Value::Integer(i64::from(i.sprite))],
            "colour" => vec![Value::Integer(i64::from(i.colour))],
            "alpha" => vec![Value::Integer(i64::from(i.alpha))],
            "display" => vec![Value::Integer(i64::from(i.display))],
            "route" => vec![Value::Boolean(i.route)],
            "flashes" => vec![Value::Boolean(i.flashes)],
            "short_range" => vec![Value::Boolean(i.short_range)],
            "name" => vec![Value::String(lua.create_string(&i.name)?)],
            "coords" => {
                let p = match i.at {
                    BlipAt::Coord(p) | BlipAt::Radius(p, _) => p,
                    BlipAt::Entity(e) => c.ent(e)?.map_or([0.0; 3], |e| e.pos),
                };
                p.iter().map(|v| Value::Number(*v)).collect()
            }
            _ => return Err(lua_err(format!("unknown blip field {field}"))),
        }))
    })?)?;

    // Drawing, this frame only.
    let c = cx.clone();
    n.set("draw_marker", lua.create_function(move |_, a: mlua::Variadic<Value>| {
        let g = |i: usize| a.get(i).cloned().unwrap_or(Value::Nil);
        let pos = point("DrawMarker", &g(1), &g(2), &g(3))?;
        let v3 = |i: usize, d: f64| [f(&g(i), d), f(&g(i + 1), d), f(&g(i + 2), d)];
        let m = Marker {
            kind: num(&g(0), 0.0).filter(|x| x.is_finite()).unwrap_or(0.0).clamp(-1.0, 1000.0) as i32,
            pos,
            dir: v3(4, 0.0),
            rot: v3(7, 0.0),
            scale: v3(10, 1.0).map(|s| s.clamp(0.0, 1000.0)),
            rgba: [channel(&g(13)), channel(&g(14)), channel(&g(15)), channel(&g(16))],
            bob: truthy(&g(17)),
            face_camera: truthy(&g(18)),
            rotate: truthy(&g(20)),
        };
        c.draw("DrawMarker", Draw::Marker(m))
    })?)?;
    let c = cx.clone();
    n.set("draw_text", lua.create_function(move |_, (text, x, y, style, org): (String, Value, Value, Table, Value)| {
        let get = |k: &str| style.get::<Value>(k).unwrap_or(Value::Nil);
        let style = TextStyle {
            font: num(&get("font"), 0.0).filter(|x| x.is_finite()).unwrap_or(0.0).clamp(0.0, 100.0) as i32,
            scale: f(&get("scale"), 0.35).clamp(0.0, 10.0),
            rgba: [channel(&get("r")), channel(&get("g")), channel(&get("b")), channel(&get("a"))],
            align: match num(&get("align"), 1.0).unwrap_or(1.0) as i32 {
                0 => Align::Centre,
                2 => Align::Right,
                _ => Align::Left,
            },
            wrap: [f(&get("wl"), 0.0).clamp(-1.0, 2.0), f(&get("wr"), 1.0).clamp(-1.0, 2.0)],
            outline: truthy(&get("outline")),
            shadow: truthy(&get("shadow")),
        };
        let at = anchor([f(&x, 0.0).clamp(-10.0, 10.0), f(&y, 0.0).clamp(-10.0, 10.0)], origin(&org));
        c.draw("EndTextCommandDisplayText", Draw::Text { text: clean(&text, MAX_TEXT), at, style })
    })?)?;
    let c = cx.clone();
    n.set("draw_rect", lua.create_function(move |_, a: mlua::Variadic<Value>| {
        let g = |i: usize| a.get(i).cloned().unwrap_or(Value::Nil);
        let at = anchor([f(&g(0), 0.0).clamp(-10.0, 10.0), f(&g(1), 0.0).clamp(-10.0, 10.0)], origin(&g(8)));
        let size = [f(&g(2), 0.0).clamp(0.0, 10.0), f(&g(3), 0.0).clamp(0.0, 10.0)];
        c.draw("DrawRect", Draw::Rect { at, size, rgba: [channel(&g(4)), channel(&g(5)), channel(&g(6)), channel(&g(7))] })
    })?)?;
    // SixM v0.5: in-world pages' textures (nui.rs, crates/sixm-nui/src/dui.rs).
    let c = cx.clone();
    n.set("draw_sprite", lua.create_function(move |_, (dict, texture, org, a): (String, String, Value, mlua::Variadic<Value>)| {
        let g = |i: usize| a.get(i).cloned().unwrap_or(Value::Nil);
        let Some(surface) = c.surface("DrawSprite", &dict, &texture)? else { return Ok(()) };
        let at = anchor([f(&g(0), 0.0).clamp(-10.0, 10.0), f(&g(1), 0.0).clamp(-10.0, 10.0)], origin(&org));
        let size = [f(&g(2), 0.0).clamp(0.0, 10.0), f(&g(3), 0.0).clamp(0.0, 10.0)];
        let rgba = [channel(&g(5)), channel(&g(6)), channel(&g(7)), channel(&g(8))];
        c.draw("DrawSprite", Draw::Sprite { surface, at, size, heading: f(&g(4), 0.0) % 360.0, rgba })
    })?)?;
    let c = cx.clone();
    n.set("draw_sprite_poly", lua.create_function(move |_, (dict, texture, a): (String, String, mlua::Variadic<Value>)| {
        let g = |i: usize| a.get(i).cloned().unwrap_or(Value::Nil);
        let corner = |i: usize| point("DrawSpritePoly", &g(i), &g(i + 1), &g(i + 2));
        let corners = [corner(0)?, corner(3)?, corner(6)?];
        let Some(surface) = c.surface("DrawSpritePoly", &dict, &texture)? else { return Ok(()) };
        let uv = [13, 16, 19].map(|i| [f(&g(i), 0.0), f(&g(i + 1), 0.0)]);
        let rgba = [channel(&g(9)), channel(&g(10)), channel(&g(11)), channel(&g(12))];
        c.draw("DrawSpritePoly", Draw::SpritePoly { surface, corners, uv, rgba })
    })?)?;
    let c = cx.clone();
    n.set("world_to_screen", lua.create_function(move |_, (native, x, y, z): (String, Value, Value, Value)| {
        let p = point(&native, &x, &y, &z)?;
        let side = c.get()?;
        let host = side.host.borrow();
        if let Err(why) = host.feature(Feature::Draw) {
            drop(host);
            c.note(&native, &HostError::Unsupported(why));
            return Ok((false, -1.0, -1.0));
        }
        Ok(match host.world_to_screen(p) {
            // f32 on the host side: rounded so 0.6 reads back as 0.6.
            Some([sx, sy]) => (true, (f64::from(sx) * 1e6).round() / 1e6, (f64::from(sy) * 1e6).round() / 1e6),
            None => (false, -1.0, -1.0),
        })
    })?)?;
    let c = cx.clone();
    n.set("subtitle", lua.create_function(move |_, (text, ms): (String, Value)| {
        let ms = num(&ms, 2500.0).filter(|x| x.is_finite()).unwrap_or(2500.0).clamp(0.0, 600_000.0) as i32;
        Ok(c.host("EndTextCommandPrint", |h| h.subtitle(&clean(&text, MAX_TEXT), ms))?.is_some())
    })?)?;

    // Key mappings.
    let c = cx.clone();
    n.set("key_mapping", lua.create_function(move |_, (cmd, desc, mapper, key): (String, Value, String, Value)| {
        let side = c.get()?;
        let desc = match desc {
            Value::String(s) => s.to_string_lossy(),
            _ => cmd.clone(),
        };
        let key = match key {
            Value::String(s) => s.to_string_lossy(),
            _ => String::new(),
        };
        let r = side.keys.borrow_mut().register(c.res.name(), &cmd, &desc, &mapper, &key);
        if let Err(why) = r {
            c.res.log(false, why);
        }
        Ok(())
    })?)?;
    let c = cx.clone();
    n.set("control", lua.create_function(move |_, control: f64| {
        let side = c.get()?;
        let typing = side.boxes.borrow().is_open();
        let state = side.controls.borrow_mut().read(control as i64, |k| !typing && side.host.borrow().key_down(k).unwrap_or(false));
        if state.is_none() && side.keys_said.borrow_mut().insert(format!("control:{}", control as i64)) {
            c.res.log(false, format!("control {} has no key in SixM, so it is never pressed (RegisterKeyMapping can bind any key)", control as i64));
        }
        Ok(state.unwrap_or_default())
    })?)?;
    // SixM v0.4: controls taken from the game for a frame.
    let c = cx.clone();
    n.set("control_off", lua.create_function(move |_, control: f64| Ok(c.get()?.blocked.borrow().is_off(control as i64)))?)?;
    let c = cx.clone();
    n.set("disable_control", lua.create_function(move |_, (pad, control, disable, related): (f64, f64, bool, bool)| {
        let (side, pad, control) = (c.get()?, pad as i64, control as i64);
        if disable {
            side.blocked.borrow_mut().disable(c.res.name(), pad, control, related);
        } else {
            side.blocked.borrow_mut().enable(c.res.name(), pad, control);
        }
        let native = if disable { "DisableControlAction" } else { "EnableControlAction" };
        if c.host(native, |h| h.feature(Feature::Controls).map_err(HostError::Unsupported))?.is_some()
            && controls::action(control).is_none()
            && side.keys_said.borrow_mut().insert(format!("action:{control}"))
        {
            c.res.log(false, format!("control {control} has no known action in GTA VI: {native} hides it from scripts, but the game keeps it"));
        }
        Ok(())
    })?)?;
    let c = cx.clone();
    n.set("disable_all_controls", lua.create_function(move |_, pad: f64| {
        c.get()?.blocked.borrow_mut().disable_all(c.res.name(), pad as i64);
        c.host("DisableAllControlActions", |h| h.feature(Feature::Controls).map_err(HostError::Unsupported)).map(|_| ())
    })?)?;
    let c = cx.clone();
    n.set("key_label", lua.create_function(move |_, hash: i64| Ok(c.get()?.keys.borrow().label_for_hash(hash as u32)))?)?;
    Ok(())
}
