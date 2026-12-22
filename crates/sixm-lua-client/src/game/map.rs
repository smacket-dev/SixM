//! SixM v0.2 (protocol 12): client scripts' map natives (`N.*`, wrapped in FiveM's names by `client.lua`): IPLs,
//! interiors and their entity sets, and the door system. As in FiveM they act on this player's game only; the
//! server's own per-bucket map state reaches every player through [`crate::MapSync`]. Same rules as the rest of
//! `game.rs`: a refusal does nothing, returns FiveM's empty value and logs once per native and resource.

use std::rc::Rc;

use sixm_lua_core::mlua::{self, Lua, Table, Value};
use sixm_lua_core::script_error as lua_err;

use super::{hash32, num, Ctx};
use revived_net::proto::map::{door_state, MAX_MAP_NAME};

fn name(native: &str, v: &str) -> mlua::Result<String> {
    if v.is_empty() || v.len() > MAX_MAP_NAME || v.chars().any(char::is_control) {
        return Err(lua_err(format!("{native}: a name must be 1 to {MAX_MAP_NAME} bytes without control characters")));
    }
    Ok(v.to_string())
}

fn hash(native: &str, v: &Value) -> mlua::Result<u32> {
    hash32(v).ok_or_else(|| lua_err(format!("{native}: expected a hash or a name")))
}

fn interior(v: &Value) -> i64 {
    super::entity(v)
}

pub(super) fn natives(cx: &Rc<Ctx>, lua: &Lua, n: &Table) -> mlua::Result<()> {
    // IPLs.
    let c = cx.clone();
    n.set("ipl_set", lua.create_function(move |_, (native, ipl, active): (String, String, bool)| {
        let ipl = name(&native, &ipl)?;
        Ok(c.host(&native, |h| h.set_ipl(&ipl, active))?.is_some())
    })?)?;
    let c = cx.clone();
    n.set("ipl_active", lua.create_function(move |_, ipl: String| {
        let ipl = name("IsIplActive", &ipl)?;
        Ok(c.host("IsIplActive", |h| h.ipl_active(&ipl))?.unwrap_or(false))
    })?)?;

    // Interiors.
    let c = cx.clone();
    n.set("interior_at", lua.create_function(move |_, (x, y, z): (Value, Value, Value)| {
        let p = match (num(&x, f64::NAN), num(&y, f64::NAN), num(&z, f64::NAN)) {
            (Some(x), Some(y), Some(z)) if x.is_finite() && y.is_finite() && z.is_finite() => [x, y, z],
            _ => return Err(lua_err("GetInteriorAtCoords: coordinates must be finite numbers")),
        };
        Ok(c.host("GetInteriorAtCoords", |h| h.interior_at(p))?.unwrap_or(0))
    })?)?;
    let c = cx.clone();
    n.set("entity_set", lua.create_function(move |_, (native, i, set, active): (String, Value, String, bool)| {
        let set = name(&native, &set)?;
        Ok(c.host(&native, |h| h.set_entity_set(interior(&i), &set, active))?.is_some())
    })?)?;
    let c = cx.clone();
    n.set("entity_set_active", lua.create_function(move |_, (i, set): (Value, String)| {
        let set = name("IsInteriorEntitySetActive", &set)?;
        Ok(c.host("IsInteriorEntitySetActive", |h| h.entity_set_active(interior(&i), &set))?.unwrap_or(false))
    })?)?;
    let c = cx.clone();
    n.set("refresh_interior", lua.create_function(move |_, i: Value| Ok(c.host("RefreshInterior", |h| h.refresh_interior(interior(&i)))?.is_some()))?)?;

    // The door system.
    let c = cx.clone();
    n.set("door_add", lua.create_function(move |_, (d, m, x, y, z): (Value, Value, Value, Value, Value)| {
        let native = "AddDoorToSystem";
        let (d, m) = (hash(native, &d)?, hash(native, &m)?);
        let p = match (num(&x, f64::NAN), num(&y, f64::NAN), num(&z, f64::NAN)) {
            (Some(x), Some(y), Some(z)) if x.is_finite() && y.is_finite() && z.is_finite() => [x, y, z],
            _ => return Err(lua_err("AddDoorToSystem: coordinates must be finite numbers")),
        };
        Ok(c.host(native, |h| h.add_door(d, m, p))?.is_some())
    })?)?;
    let c = cx.clone();
    n.set("door_remove", lua.create_function(move |_, d: Value| {
        let d = hash("RemoveDoorFromSystem", &d)?;
        Ok(c.host("RemoveDoorFromSystem", |h| h.remove_door(d))?.is_some())
    })?)?;
    let c = cx.clone();
    n.set("door_state", lua.create_function(move |_, (d, state): (Value, Value)| {
        let native = "DoorSystemSetDoorState";
        let d = hash(native, &d)?;
        let state = num(&state, f64::NAN).filter(|s| s.fract() == 0.0 && (0.0..=f64::from(door_state::MAX)).contains(s)).ok_or_else(|| {
            lua_err(format!("{native}: the state must be 0 to {}", door_state::MAX))
        })? as u8;
        Ok(c.host(native, |h| h.set_door_state(d, state))?.is_some())
    })?)?;
    let c = cx.clone();
    n.set("door_ratio", lua.create_function(move |_, (d, ratio): (Value, Value)| {
        let native = "DoorSystemSetOpenRatio";
        let d = hash(native, &d)?;
        let r = num(&ratio, f64::NAN).filter(|r| r.is_finite()).ok_or_else(|| lua_err(format!("{native}: the ratio must be a number")))?;
        Ok(c.host(native, |h| h.set_door_ratio(d, r.clamp(-1.0, 1.0) as f32))?.is_some())
    })?)?;
    // N.door_get(native, hash) -> state, ratio; nil if the door isn't in the door system.
    let c = cx.clone();
    n.set("door_get", lua.create_function(move |_, (native, d): (String, Value)| {
        let d = hash(&native, &d)?;
        Ok(match c.host(&native, |h| h.door(d))?.flatten() {
            Some((s, r)) => (Value::Integer(i64::from(s)), Value::Number(f64::from(r))),
            None => (Value::Nil, Value::Nil),
        })
    })?)?;
    Ok(())
}
