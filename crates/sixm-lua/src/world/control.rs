//! SixM v0.4 (protocol 31): functions that act on a player's own game (docs/sixm/player-control.md): FiveM's
//! `SetEntityCoords` and the others on a player's ped, `SetPlayerModel`, `TaskWarpPedIntoVehicle`..., with names and
//! arguments from the public native reference.
//!
//! The server hands each call to that player's game as an order. Scripts read the new value at once; the next sync
//! brings what the server holds, which is the old value again once the game refused.

use std::rc::Rc;

use revived_proto::order::{PlayerOrder, DRIVER_SEAT, MAX_ORDER_COORD, MAX_ORDER_SPEED, MAX_SEAT};
use revived_proto::NetId;
use sixm_lua_core::mlua::{self, Lua, Table, Value};
use sixm_lua_core::ResHandle;

use super::{degrees, int, lua_err, model, net_kind, num, player, Shared, World, WorldOp};

/// What the server holds of a player's ped beside its place and health.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ControlInfo {
    pub frozen: bool,
    pub model: u32,
    /// Handles of the script-made vehicle it sits in and the last one it sat in; 0 for none.
    pub vehicle: u32,
    pub last_vehicle: u32,
}

/// A place an order may name.
pub(super) fn place(pos: [f64; 3]) -> mlua::Result<[f64; 3]> {
    if pos.iter().all(|c| c.abs() <= MAX_ORDER_COORD) {
        Ok(pos)
    } else {
        Err(lua_err("a player can only be moved within 1000 km of the origin"))
    }
}

fn truthy(v: &Value) -> bool {
    matches!(v, Value::Boolean(true)) || int(v).is_some_and(|i| i != 0)
}

fn handle_of(v: &Value) -> Option<u32> {
    int(v).and_then(|i| u32::try_from(i).ok())
}

impl World {
    pub(crate) fn set_control(&mut self, id: u8, info: ControlInfo) {
        if self.players.contains_key(&id) {
            self.control.insert(id, info);
        }
    }

    pub(super) fn control_of(&self, id: u8) -> ControlInfo {
        self.control.get(&id).copied().unwrap_or_default()
    }

    pub(super) fn order(&mut self, player: u8, resource: &str, order: PlayerOrder) {
        self.ops.push(WorldOp::PlayerOrder { player, resource: resource.to_owned(), order, vehicle: 0 });
    }
}

/// The functions behind natives.lua's player control section.
pub(super) fn install(n: &Table, lua: &Lua, handle: &ResHandle, ctx: impl Fn() -> mlua::Result<(Rc<Shared>, String)> + Clone + 'static) -> mlua::Result<()> {
    let c = ctx.clone();
    let log = handle.clone();
    // N.ped_order(function, ped, a, b, c): on a player's ped. Another entity gets a line in the log.
    n.set("ped_order", lua.create_function(move |_, (function, ped, a, b, d): (String, Value, Value, Value, Value)| {
        let (sh, res) = c()?;
        let mut w = sh.world.borrow_mut();
        let Some(h) = handle_of(&ped) else { return Ok(()) };
        let Some(id) = w.ped_player(h) else {
            let known = w.has_script_entity(h);
            drop(w);
            if known {
                log.log(true, format!("{function}: SixM's server does this to players' peds only (GetPlayerPed); nothing was changed"));
            }
            return Ok(());
        };
        let order = match function.as_str() {
            "FreezeEntityPosition" => {
                let on = truthy(&a);
                w.control.entry(id).or_default().frozen = on;
                PlayerOrder::Freeze { on }
            }
            "SetEntityVelocity" => {
                let vel = [num(&a, "x")? as f32, num(&b, "y")? as f32, num(&d, "z")? as f32];
                let order = PlayerOrder::Velocity { vel };
                if !order.valid() {
                    return Err(lua_err(format!("SetEntityVelocity: at most {MAX_ORDER_SPEED} m/s")));
                }
                order
            }
            "TaskLeaveVehicle" => {
                // `vehicle` 0 stands for whatever it sits in. Another one than that: it has left it already.
                let (vehicle, sits_in) = (handle_of(&a).unwrap_or(0), w.control_of(id).vehicle);
                if vehicle != 0 && sits_in != 0 && vehicle != sits_in {
                    return Ok(());
                }
                PlayerOrder::Leave { flags: int(&b).unwrap_or(0) as u32 }
            }
            _ => return Err(lua_err(format!("unknown player function {function}"))),
        };
        w.order(id, &res, order);
        Ok(())
    })?)?;

    let c = ctx.clone();
    let log = handle.clone();
    // N.ped_warp(function, ped, vehicle, seat)
    n.set("ped_warp", lua.create_function(move |_, (function, ped, vehicle, seat): (String, Value, Value, Value)| {
        let (sh, res) = c()?;
        let seat = if seat.is_nil() { i64::from(DRIVER_SEAT) } else { int(&seat).unwrap_or(i64::MIN) };
        let mut w = sh.world.borrow_mut();
        let why = match (handle_of(&ped).and_then(|h| w.ped_player(h)), handle_of(&vehicle)) {
            (None, _) => "the ped isn't a player's (GetPlayerPed)",
            (Some(_), v) if !v.and_then(|v| w.entities.get(&v)).is_some_and(|e| e.info.kind == net_kind::VEHICLE) => "the vehicle isn't one a server script made",
            // -2 is FiveM's "any free seat", which only the game could pick.
            _ if !(i64::from(DRIVER_SEAT)..=i64::from(MAX_SEAT)).contains(&seat) => "the seat must be -1 (driver) to 15",
            (Some(player), v) => {
                let order = PlayerOrder::Warp { net: NetId::NONE, seat: seat as i8 };
                w.ops.push(WorldOp::PlayerOrder { player, resource: res, order, vehicle: v.unwrap_or(0) });
                return Ok(());
            }
        };
        drop(w);
        log.log(true, format!("{function}: {why}; nothing was changed"));
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("player_model", lua.create_function(move |_, (p, m): (Value, Value)| {
        let (sh, res) = c()?;
        let model = model(&m)?;
        let mut w = sh.world.borrow_mut();
        let Some(id) = player(&p).filter(|id| w.players.contains_key(id)) else { return Ok(()) };
        w.control.entry(id).or_default().model = model;
        w.order(id, &res, PlayerOrder::Model { model });
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("player_control", lua.create_function(move |_, (p, on, flags): (Value, Value, Value)| {
        let (sh, res) = c()?;
        let mut w = sh.world.borrow_mut();
        let Some(id) = player(&p).filter(|id| w.players.contains_key(id)) else { return Ok(()) };
        w.order(id, &res, PlayerOrder::Control { on: truthy(&on), flags: int(&flags).unwrap_or(0) as u32 });
        Ok(())
    })?)?;

    let c = ctx.clone();
    // N.ped_control(ped) -> frozen, vehicle, last vehicle; nothing for another handle.
    n.set("ped_control", lua.create_function(move |_, ped: Value| {
        let (sh, _) = c()?;
        let w = sh.world.borrow();
        let i = handle_of(&ped).and_then(|h| w.ped_player(h)).map(|id| w.control_of(id)).unwrap_or_default();
        let live = |h: u32| if w.has_live_script_entity(h) { h } else { 0 };
        Ok((i.frozen, live(i.vehicle), live(i.last_vehicle)))
    })?)?;
    Ok(())
}

/// `SetEntityCoords` and `SetEntityHeading` on a player's ped: N.move's part for it.
pub(super) fn move_ped(w: &mut World, id: u8, resource: &str, pos: Option<[f64; 3]>, heading: Option<f32>) -> mlua::Result<()> {
    let pos = pos.map(place).transpose()?;
    if let Some(p) = w.players.get_mut(&id) {
        p.pos = pos.or(p.pos);
        p.heading = heading.unwrap_or(p.heading);
    }
    if let Some(pos) = pos {
        w.order(id, resource, PlayerOrder::Coords { pos });
    }
    if let Some(h) = heading {
        w.order(id, resource, PlayerOrder::Heading { degrees: degrees(f64::from(h)) % 360.0 });
    }
    Ok(())
}
