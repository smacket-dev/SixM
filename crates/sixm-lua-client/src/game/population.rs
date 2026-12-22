//! SixM v0.2: population control for client scripts (`N.*`, wrapped in FiveM's names by `client.lua`): the
//! per-frame density multipliers, scenario types, and clearing an area of NPCs and traffic. Same rules as the rest
//! of `game.rs`: a refusal does nothing, returns FiveM's empty value and logs once per native and resource.
//!
//! The multipliers last one frame, as in FiveM: the lowest value any script set this frame is given to the host
//! at the end of the tick ([`crate::ClientScripts::tick`]); a frame where no script sets one goes back to 1.0.
//! Values above 1 count as 1: SixM removes the game's own NPCs and cars to thin them, it can't add more.

use std::rc::Rc;

use sixm_lua_core::mlua::{self, Lua, Table, Value};
use sixm_lua_core::script_error as lua_err;

use super::{hash32, num, Ctx};
use crate::host::{ClearArea, Density, Feature, HostError};

/// A multiplier argument: a finite number, clamped to 0..1.
fn mult(native: &str, v: &Value) -> mlua::Result<f32> {
    match num(v, f64::NAN) {
        Some(x) if x.is_finite() => Ok(x.clamp(0.0, 1.0) as f32),
        _ => Err(lua_err(format!("{native}: the multiplier must be a number"))),
    }
}

fn point(native: &str, x: &Value, y: &Value, z: &Value) -> mlua::Result<[f64; 3]> {
    match (num(x, f64::NAN), num(y, f64::NAN), num(z, f64::NAN)) {
        (Some(x), Some(y), Some(z)) if x.is_finite() && y.is_finite() && z.is_finite() => Ok([x, y, z]),
        _ => Err(lua_err(format!("{native}: coordinates must be finite numbers"))),
    }
}

impl Ctx {
    /// Whether `group` works here; a refusal is noted under `native`.
    fn feature_on(&self, native: &str, group: Feature) -> mlua::Result<bool> {
        let side = self.get()?;
        let r = side.host.borrow().feature(group);
        Ok(match r {
            Ok(()) => true,
            Err(why) => {
                self.note(native, &HostError::Unsupported(why));
                false
            }
        })
    }
}

pub(super) fn natives(cx: &Rc<Ctx>, lua: &Lua, n: &Table) -> mlua::Result<()> {
    // (native, which multipliers, value): `which` is a set of letters: p peds, s scenario peds, v traffic, k parked.
    let c = cx.clone();
    n.set("density", lua.create_function(move |_, (native, which, v): (String, String, Value)| {
        let m = mult(&native, &v)?;
        if !c.feature_on(&native, Feature::Population)? {
            return Ok(());
        }
        let side = c.get()?;
        let mut d = side.density.borrow_mut();
        for w in which.chars() {
            let slot = match w {
                'p' => &mut d.peds,
                's' => &mut d.scenario_peds,
                'v' => &mut d.vehicles,
                'k' => &mut d.parked,
                _ => continue,
            };
            *slot = slot.min(m);
        }
        Ok(())
    })?)?;

    // (native, x, y, z, radius, peds, vehicles)
    let c = cx.clone();
    n.set("clear_area", lua.create_function(move |_, (native, x, y, z, r, peds, vehicles): (String, Value, Value, Value, Value, bool, bool)| {
        let pos = point(&native, &x, &y, &z)?;
        let radius = match num(&r, f64::NAN) {
            Some(r) if r.is_finite() && r >= 0.0 => r.min(10_000.0) as f32,
            _ => return Err(lua_err(format!("{native}: the radius must be a number from 0"))),
        };
        Ok(c.host(&native, |h| h.clear_area(ClearArea { pos, radius, peds, vehicles }))?.is_some())
    })?)?;

    // Scenario types are named (WORLD_HUMAN_SMOKING ...) and hashed as GetHashKey; a hash works too.
    let c = cx.clone();
    n.set("set_scenario_type", lua.create_function(move |_, (native, name, on): (String, Value, bool)| {
        let hash = hash32(&name).ok_or_else(|| lua_err(format!("{native}: the scenario type must be a name or a hash")))?;
        let side = c.get()?;
        let changed = if on { side.scenarios_off.borrow_mut().remove(&hash) } else { side.scenarios_off.borrow_mut().insert(hash) };
        if changed {
            let off = side.scenarios_off.borrow().clone();
            c.host(&native, |h| h.set_scenarios_off(&off))?;
        }
        Ok(())
    })?)?;
    let c = cx.clone();
    n.set("scenario_type_on", lua.create_function(move |_, name: Value| {
        let Some(hash) = hash32(&name) else { return Ok(true) };
        Ok(!c.get()?.scenarios_off.borrow().contains(&hash))
    })?)?;
    let c = cx.clone();
    n.set("reset_scenario_types", lua.create_function(move |_, native: String| {
        let side = c.get()?;
        if side.scenarios_off.borrow().is_empty() {
            return Ok(());
        }
        side.scenarios_off.borrow_mut().clear();
        let off = side.scenarios_off.borrow().clone();
        c.host(&native, |h| h.set_scenarios_off(&off))?;
        Ok(())
    })?)?;
    let c = cx.clone();
    n.set("set_scenario_group", lua.create_function(move |_, (native, name, on): (String, Value, bool)| {
        let hash = hash32(&name).ok_or_else(|| lua_err(format!("{native}: the scenario group must be a name or a hash")))?;
        Ok(c.host(&native, |h| h.set_scenario_group(hash, on))?.is_some())
    })?)?;
    Ok(())
}

/// The density to give the host at the end of a tick, if it changed since the last one given.
pub(crate) fn take_density(side: &crate::ClientSide) -> Option<Density> {
    let now = std::mem::take(&mut *side.density.borrow_mut());
    (side.density_sent.replace(now) != now).then_some(now)
}
