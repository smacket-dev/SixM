//! The game control natives client scripts get (`N.*`, wrapped in FiveM's names by `client.lua`): entities,
//! health and armour, weapons, models, spawning, vehicles, clock, weather and on-screen text, all through
//! [`GameHost`].
//!
//! A native whose group the host has turned off ([`HostError::Unsupported`]) does nothing and returns FiveM's
//! "nothing" value (0, false, a zero vector); the first such call of each native in a resource logs why. A call
//! the game can't do now ([`HostError::Failed`]: no such entity, model not loaded) behaves the same way and logs
//! once per native and resource too, so a script in a loop can't flood the log.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use revived_net::proto::{flags, NetId, PlayerState};
use sixm_lua_core::mlua::{self, Lua, Table, Value};
use sixm_lua_core::{script_error as lua_err, ResHandle};

use crate::host::{remote_ped, remote_player, Entity, EntityInfo, EntityKind, GameHost, HostError, HostResult, LOCAL_PED};
use crate::ClientSide;

mod clothes; // SixM v0.4 (protocol 35): what peds wear
pub(crate) mod anim; // SixM v0.2 (protocol 13): animations, scenarios, props and attachments
mod map; // SixM v0.2 (protocol 12)
pub(crate) mod pickup; // SixM v0.2 (protocol 26): props of the server's pickups
mod screen;
pub(crate) mod checkpoint; // SixM v0.4: checkpoints, drawn by SixM
pub(crate) mod gamertag; // SixM v0.4: gamer tags, drawn by SixM
mod hud_colours;
mod fade; // SixM v0.4
pub(crate) use fade::Fade;
pub(crate) mod sound; // SixM v0.2 (protocol 15): game sounds, networked ones too
mod population; // SixM v0.2
pub(crate) use population::take_density;
pub use checkpoint::{MAX_CHECKPOINTS, MAX_CHECKPOINTS_PER_RESOURCE};
pub use gamertag::{MAX_TAGS, MAX_TAGS_PER_RESOURCE};
pub use screen::{MAX_BLIPS, MAX_DRAWS};

/// Logged reasons per resource state, at most this many lines.
const MAX_NOTES: usize = 64;

/// Jenkins one-at-a-time over lowercase ASCII: GTA's name hash (`GetHashKey`), as a signed 32-bit number the
/// way FiveM's Lua returns it.
pub fn hash_key(s: &[u8]) -> i32 {
    sixm_lua_core::dialect::joaat(s)
}

/// An entity argument: an integer or an integral float. Anything else is no entity (0).
pub(crate) fn entity(v: &Value) -> Entity {
    match v {
        Value::Integer(i) => *i,
        Value::Number(n) if n.fract() == 0.0 && n.abs() < 9.0e15 => *n as i64,
        _ => 0,
    }
}

/// A 32-bit name hash (weapons, weather): a number (signed or unsigned 32-bit) or a name, hashed.
fn hash32(v: &Value) -> Option<u32> {
    match v {
        Value::Integer(i) if (i32::MIN as i64..=u32::MAX as i64).contains(i) => Some(*i as u32),
        Value::Number(n) if n.fract() == 0.0 && (i32::MIN as f64..=u32::MAX as f64).contains(n) => Some(*n as i64 as u32),
        Value::String(s) => Some(hash_key(&s.as_bytes()) as u32),
        _ => None,
    }
}

/// A finite number argument (integers too); nil reads as `default`.
fn num(v: &Value, default: f64) -> Option<f64> {
    match v {
        Value::Nil => Some(default),
        Value::Integer(i) => Some(*i as f64),
        Value::Number(n) if n.is_finite() => Some(*n),
        _ => None,
    }
}

/// A Lua number for a 32-bit hash, signed as `GetHashKey` returns them, so `==` between the two works.
fn signed(h: u32) -> i64 {
    i64::from(h as i32)
}

/// A model hash as a script sees it: a 64-bit hash bit for bit; a 32-bit one as `GetHashKey` would give it.
fn model_out(h: u64) -> i64 {
    if h <= u64::from(u32::MAX) {
        signed(h as u32)
    } else {
        h as i64
    }
}

/// SixM v0.4: another player's ped, from the state this game shows. Health is the server's (at most 200); scripts have
/// no handle for the vehicle.
fn remote_info(s: &PlayerState) -> EntityInfo {
    EntityInfo {
        kind: EntityKind::Ped,
        model: u64::from(s.model),
        pos: s.pos,
        heading: f64::from(s.heading).to_degrees().rem_euclid(360.0),
        health: if s.has(flags::DEAD) { 0 } else { i32::from(s.health) },
        max_health: 200,
        armour: i32::from(s.armor),
        vehicle: 0,
        weapon: s.weapon,
        upright: 1.0,
    }
}

/// An entity as this game has it now, other players' peds too.
fn look_up(side: &ClientSide, e: Entity) -> Option<EntityInfo> {
    match remote_player(e) {
        Some(id) => side.remotes.borrow().get(&id).map(remote_info),
        None if e == 0 => None,
        None => side.host.borrow().entity(e),
    }
}

/// What a resource's natives share: the runtime side and the lines already logged.
pub(crate) struct Ctx {
    side: std::rc::Weak<ClientSide>,
    res: ResHandle,
    said: RefCell<BTreeSet<String>>,
}

impl Ctx {
    pub(crate) fn get(&self) -> mlua::Result<Rc<ClientSide>> {
        self.res.check()?;
        self.side.upgrade().ok_or_else(|| lua_err("the script runtime has shut down"))
    }

    /// Logs a host refusal once per native (and per reason for unsupported groups).
    fn note(&self, native: &str, e: &HostError) {
        let mut said = self.said.borrow_mut();
        if said.len() >= MAX_NOTES || !said.insert(native.to_string()) {
            return;
        }
        match e {
            HostError::Unsupported(why) => self.res.log(false, format!("{native} is turned off in this game ({why}); calls do nothing")),
            HostError::Failed(why) => self.res.log(false, format!("{native}: {why} (logged once)")),
        }
    }

    /// Runs `f` on the host; a refusal is noted and gives `None`.
    pub(crate) fn host<T>(&self, native: &str, f: impl FnOnce(&mut dyn GameHost) -> HostResult<T>) -> mlua::Result<Option<T>> {
        let side = self.get()?;
        let r = f(&mut **side.host.borrow_mut());
        Ok(match r {
            Ok(v) => Some(v),
            Err(e) => {
                self.note(native, &e);
                None
            }
        })
    }

    /// An entity as the host has it now.
    fn ent(&self, e: Entity) -> mlua::Result<Option<EntityInfo>> {
        Ok(look_up(&*self.get()?, e))
    }

    /// A model argument as the host's hash: an integer (64-bit hash, or 32-bit as `GetHashKey` gives) or a
    /// name the host knows.
    fn model(&self, native: &str, v: &Value) -> mlua::Result<Option<u64>> {
        Ok(match v {
            Value::Integer(i) if (i32::MIN as i64..0).contains(i) => Some(u64::from(*i as u32)),
            Value::Integer(i) => Some(*i as u64),
            Value::Number(n) if n.fract() == 0.0 && n.abs() < 9.0e15 => Some(*n as i64 as u64),
            Value::String(s) => {
                let name = s.to_str().map(|s| s.to_string()).unwrap_or_default();
                match self.host(native, |h| h.model_by_name(&name))? {
                    Some(Some(h)) => Some(h),
                    Some(None) => {
                        self.note(native, &HostError::failed(format!("no model named {name:?} (GTA VI models are 64-bit hashes; pass one)")));
                        None
                    }
                    None => None,
                }
            }
            _ => None,
        })
    }
}

/// Adds the game control natives to `n` for one resource.
pub(crate) fn natives(side: &Rc<ClientSide>, res: &ResHandle, lua: &Lua, n: &Table) -> mlua::Result<()> {
    let cx = Rc::new(Ctx { side: Rc::downgrade(side), res: res.clone(), said: RefCell::default() });
    crate::cars::natives(&cx, lua, n)?; // SixM v0.2 (protocol 38)

    n.set("hash", lua.create_function(|_, s: mlua::LuaString| Ok(i64::from(hash_key(&s.as_bytes()))))?)?;

    // Reading entities.
    let c = cx.clone();
    n.set("ped", lua.create_function(move |_, ()| {
        let in_world = c.get()?.host.borrow().entity(crate::LOCAL_PED).is_some();
        Ok(if in_world { crate::LOCAL_PED } else { 0 })
    })?)?;
    let c = cx.clone();
    n.set("exists", lua.create_function(move |_, e: Value| Ok(c.ent(entity(&e))?.is_some()))?)?;
    let c = cx.clone();
    n.set("coords", lua.create_function(move |_, e: Value| {
        let p = c.ent(entity(&e))?.map_or([0.0; 3], |i| i.pos);
        Ok((p[0], p[1], p[2]))
    })?)?;
    // One accessor per field: (entity) -> value, with FiveM's value for no entity.
    macro_rules! field {
        ($name:literal, $none:expr, |$i:ident| $get:expr) => {{
            let c = cx.clone();
            n.set($name, lua.create_function(move |_, e: Value| Ok(c.ent(entity(&e))?.map_or($none, |$i| $get)))?)?;
        }};
    }
    field!("heading", 0.0, |i| i.heading);
    field!("health", 0, |i| i64::from(i.health));
    field!("max_health", 0, |i| i64::from(i.max_health));
    field!("armour", 0, |i| i64::from(i.armour));
    field!("model", 0, |i| model_out(i.model));
    field!("kind", 0, |i| i.kind as i64);
    field!("vehicle_of", 0, |i| i.vehicle);
    // SixM v0.4: what a player's ped sits in, also a car scripts have no handle for: (in one, handle, seat, model).
    let c = cx.clone();
    n.set("seat_of", lua.create_function(move |_, e: Value| {
        let side = c.get()?;
        let e = entity(&e);
        let state = match remote_player(e) {
            Some(id) => side.remotes.borrow().get(&id).copied(),
            None if e == LOCAL_PED => side.host.borrow().local_player(),
            None => None,
        };
        let handle = c.ent(e)?.map_or(0, |i| i.vehicle);
        // A state counts seats from the driver's, 0; scripts from -1.
        Ok(match state.and_then(|s| s.vehicle) {
            Some(v) => (true, handle, Some(i64::from(v.seat) - 1), model_out(u64::from(v.model))),
            None => (handle != 0, handle, None, 0),
        })
    })?)?;
    field!("weapon", signed(hash_key(b"WEAPON_UNARMED") as u32), |i| if i.weapon == 0 { signed(hash_key(b"WEAPON_UNARMED") as u32) } else { signed(i.weapon) });

    // Moving and changing entities.
    let c = cx.clone();
    n.set("set_coords", lua.create_function(move |_, (native, e, x, y, z): (String, Value, Value, Value, Value)| {
        let (Some(x), Some(y), Some(z)) = (num(&x, f64::NAN), num(&y, f64::NAN), num(&z, f64::NAN)) else {
            return Err(lua_err(format!("{native}: coordinates must be numbers")));
        };
        if ![x, y, z].iter().all(|v| v.is_finite()) {
            return Err(lua_err(format!("{native}: coordinates must be finite numbers")));
        }
        Ok(c.host(&native, |h| h.set_coords(entity(&e), [x, y, z]))?.is_some())
    })?)?;
    let c = cx.clone();
    n.set("set_heading", lua.create_function(move |_, (e, deg): (Value, Value)| {
        let deg = num(&deg, f64::NAN).filter(|d| d.is_finite()).ok_or_else(|| lua_err("SetEntityHeading: heading must be a number"))?;
        Ok(c.host("SetEntityHeading", |h| h.set_heading(entity(&e), deg.rem_euclid(360.0)))?.is_some())
    })?)?;
    // SixM v0.6: FreezeEntityPosition, and watching another player (SixM.SpectatePlayer).
    let c = cx.clone();
    n.set("freeze", lua.create_function(move |_, (e, on): (Value, Value)| {
        let on = matches!(on, Value::Boolean(true)) || matches!(on, Value::Integer(i) if i != 0);
        Ok(c.host("FreezeEntityPosition", |h| h.freeze(entity(&e), on))?.is_some())
    })?)?;
    // SixM v0.2 (protocol 11): boats, aircraft and trains. `vehicle_control` takes the native's name (for the log),
    // the vehicle, what to change and its value; `vehicle_state` reads a vehicle's class state as a table.
    let c = cx.clone();
    n.set("vehicle_control", lua.create_function(move |_, (native, e, what, v, v2): (String, Value, String, Value, Value)| {
        use crate::host::VehicleControl as V;
        let truthy = |v: &Value| matches!(v, Value::Boolean(true)) || matches!(v, Value::Integer(i) if *i != 0);
        let number = |v: &Value| num(v, f64::NAN).filter(|n| n.is_finite()).ok_or_else(|| lua_err(format!("{native}: expected a number")));
        let control = match what.as_str() {
            "gear" => {
                let g = number(&v)?;
                if !(0.0..=3.0).contains(&g) || g.fract() != 0.0 {
                    return Err(lua_err(format!("{native}: the state is 0 (deploy), 1 (retract), 2 (deploy) or 3 (retract)")));
                }
                V::Gear(g as u8)
            }
            "rotor" => V::Rotor(number(&v)?.clamp(0.0, 1.0) as f32),
            "nozzle" => V::Nozzle(number(&v)?.clamp(0.0, 1.0) as f32),
            "anchor" => V::Anchor(truthy(&v)),
            "engine" => V::Engine { on: truthy(&v), instantly: truthy(&v2) },
            "train_speed" => V::TrainSpeed(number(&v)? as f32),
            "train_cruise" => V::TrainCruise(number(&v)? as f32),
            "train_stops" => V::TrainStops(truthy(&v)),
            "siren" => V::Siren(truthy(&v)),
            "siren_muted" => V::SirenMuted(truthy(&v)),
            "headlights" => {
                let l = number(&v)?;
                if ![0.0, 1.0, 2.0].contains(&l) {
                    return Err(lua_err(format!("{native}: the state is 0 (up to the game), 1 (off) or 2 (on)")));
                }
                V::Headlights(l as u8)
            }
            "fullbeam" => V::Fullbeam(truthy(&v)),
            // FiveM: 1 is the left indicator, 0 the right.
            "indicator" => V::Indicator { left: truthy(&v), on: truthy(&v2) },
            "on_ground" => V::OnGround,
            "create_train" => {
                c.get()?;
                c.note(&native, &HostError::unsupported("GTA VI's train natives aren't named yet; trains made by the game or by other players still sync"));
                return Ok(false);
            }
            _ => return Err(lua_err(format!("{native}: unknown vehicle control {what:?}"))),
        };
        Ok(c.host(&native, |h| h.control_vehicle(entity(&e), control))?.is_some())
    })?)?;
    let c = cx.clone();
    n.set("vehicle_state", lua.create_function(move |lua, (native, e): (String, Value)| {
        use revived_net::proto::{ext_bits, gear, light_bits, veh_class};
        let Some((class, x)) = c.host(&native, |h| h.vehicle_class_state(entity(&e)))? else { return Ok(Value::Nil) };
        let t = lua.create_table()?;
        t.set("class", class)?;
        if let Some(name) = veh_class::fivem_name(class) {
            t.set("type", name)?;
        }
        t.set("gear", if x.gear == gear::NONE { -1 } else { i64::from(x.gear) })?;
        t.set("rotor", f64::from(x.rotor_speed()))?;
        t.set("nozzle", f64::from(x.nozzle_position()))?;
        t.set("engineOn", x.has(ext_bits::ENGINE_ON))?;
        t.set("anchored", x.has(ext_bits::ANCHORED))?;
        t.set("headlights", x.headlights())?;
        t.set("fullbeam", x.lit(light_bits::FULLBEAM))?;
        t.set("left", x.lit(light_bits::LEFT))?;
        t.set("right", x.lit(light_bits::RIGHT))?;
        t.set("siren", x.lit(light_bits::SIREN))?;
        t.set("sirenMuted", x.lit(light_bits::SIREN_MUTED))?;
        t.set("cruise", f64::from(x.cruise))?;
        t.set("stops", x.has(ext_bits::TRAIN_STOPS))?;
        t.set("carriage", if x.carriage == 0xff { -1 } else { i64::from(x.carriage) })?;
        Ok(Value::Table(t))
    })?)?;
    // SixM v0.2 (protocol 25): how upright an entity is (1 upright, -1 upside down), and long guns on the back: hidden
    // while any resource hides them.
    let c = cx.clone();
    n.set("upright", lua.create_function(move |_, (native, e): (String, Value)| {
        Ok(c.host(&native, |h| {
            h.feature(crate::host::Feature::Entities).map_err(HostError::Unsupported)?;
            Ok(h.entity(entity(&e)).map(|i| f64::from(i.upright)))
        })?.flatten())
    })?)?;
    let c = cx.clone();
    n.set("show_back", lua.create_function(move |_, on: Value| {
        let side = c.get()?;
        let on = matches!(on, Value::Boolean(true)) || matches!(on, Value::Integer(i) if i != 0);
        let mut hidden = side.back_hidden.borrow_mut();
        if on {
            hidden.remove(c.res.name());
        } else {
            hidden.insert(c.res.name().to_string());
        }
        side.host.borrow_mut().show_back_weapons(hidden.is_empty());
        Ok(())
    })?)?;
    // SixM v0.4: SixM's own name tags over other players, off while any resource hides them.
    let c = cx.clone();
    n.set("show_tags", lua.create_function(move |_, on: Value| {
        let side = c.get()?;
        let on = matches!(on, Value::Boolean(true)) || matches!(on, Value::Integer(i) if i != 0);
        let mut hidden = side.tags_hidden.borrow_mut();
        if on {
            hidden.remove(c.res.name());
        } else {
            hidden.insert(c.res.name().to_string());
        }
        side.host.borrow_mut().show_name_tags(hidden.is_empty());
        Ok(())
    })?)?;
    let c = cx.clone();
    n.set("model_class", lua.create_function(move |_, (native, m): (String, Value)| {
        let Some(model) = c.model(&native, &m)? else { return Ok(-1) };
        Ok(c.host(&native, |h| h.model_class(model))?.map_or(-1, i64::from))
    })?)?;
    // SixM v0.2 (protocol 17): wanted levels and police. The server's rules for this player's routing bucket
    // (`WantedRules`) cap what scripts ask for: a script may lower the maximum or turn services off, never undo the
    // server's. Only the local player's level can be set; other players' are read as the server relays them.
    let c = cx.clone();
    n.set("wanted", lua.create_function(move |_, p: Value| {
        let side = c.get()?;
        let me = side.me.get();
        let id = match entity(&p) {
            -1 => me,
            id => u8::try_from(id).ok(),
        };
        if id.is_some() && id == me {
            return Ok(c.host("GetPlayerWantedLevel", |h| h.wanted_level())?.unwrap_or(0));
        }
        Ok(id.and_then(|id| side.wanted_seen.borrow().get(&id).copied()).unwrap_or(0))
    })?)?;
    let c = cx.clone();
    n.set("set_wanted", lua.create_function(move |_, (native, p, l): (String, Value, Value)| {
        let side = c.get()?;
        let me = side.me.get();
        let id = match entity(&p) {
            -1 => me,
            id => u8::try_from(id).ok(),
        };
        if id.is_none() || id != me {
            c.note(&native, &HostError::failed("only the local player's wanted level can be set here (a server script sets anyone's)"));
            return Ok(false);
        }
        let level = num(&l, 0.0).ok_or_else(|| lua_err(format!("{native}: expected a number")))?;
        let cap = side.wanted_server.get().0.min(side.wanted_script.get().0);
        let level = (level.clamp(0.0, f64::from(revived_net::proto::MAX_WANTED_LEVEL)) as u8).min(cap);
        Ok(c.host(&native, |h| h.set_wanted_level(level))?.is_some())
    })?)?;
    let c = cx.clone();
    n.set("set_max_wanted", lua.create_function(move |_, l: Value| {
        let side = c.get()?;
        let level = num(&l, 0.0).ok_or_else(|| lua_err("SetMaxWantedLevel: expected a number"))?;
        let level = level.clamp(0.0, f64::from(revived_net::proto::MAX_WANTED_LEVEL)) as u8;
        let (_, off) = side.wanted_script.get();
        side.wanted_script.set((level, off));
        Ok(c.host("SetMaxWantedLevel", |h| h.set_wanted_limits(level, off))?.is_some())
    })?)?;
    let c = cx.clone();
    n.set("max_wanted", lua.create_function(move |_, ()| {
        let side = c.get()?;
        Ok(side.wanted_server.get().0.min(side.wanted_script.get().0))
    })?)?;
    let c = cx.clone();
    n.set("set_dispatch", lua.create_function(move |_, (s, on): (Value, Value)| {
        let side = c.get()?;
        let service = match entity(&s) {
            s @ 1..=15 => s as u32,
            _ => return Err(lua_err("EnableDispatchService: dispatchService must be 1 to 15 (FiveM's dispatch service numbers)")),
        };
        let active = matches!(on, Value::Boolean(true)) || matches!(on, Value::Integer(i) if i != 0);
        let (max, mut off) = side.wanted_script.get();
        if active {
            off &= !(1 << service);
        } else {
            off |= 1 << service;
        }
        side.wanted_script.set((max, off));
        Ok(c.host("EnableDispatchService", |h| h.set_wanted_limits(max, off))?.is_some())
    })?)?;
    let c = cx.clone();
    n.set("dispatch_active", lua.create_function(move |_, s: Value| {
        let side = c.get()?;
        let service = match entity(&s) {
            s @ 1..=15 => s as u32,
            _ => return Ok(false),
        };
        Ok((side.wanted_server.get().1 | side.wanted_script.get().1) & (1 << service) == 0)
    })?)?;
    let c = cx.clone();
    n.set("frozen", lua.create_function(move |_, e: Value| {
        let side = c.get()?;
        let host = side.host.borrow();
        Ok(host.frozen(entity(&e)))
    })?)?;
    let c = cx.clone();
    n.set("spectate", lua.create_function(move |_, target: Value| {
        let target = match target {
            Value::Nil | Value::Boolean(false) => None,
            Value::Integer(i @ 1..=255) => Some(i as u8),
            Value::Number(n) if n.fract() == 0.0 && (1.0..=255.0).contains(&n) => Some(n as u8),
            _ => return Err(lua_err("SixM.SpectatePlayer: the target must be a player's server ID (1 to 255)")),
        };
        Ok(c.host("SixM.SpectatePlayer", |h| h.spectate(target))?.is_some())
    })?)?;
    let c = cx.clone();
    n.set("spectating", lua.create_function(move |_, ()| {
        let side = c.get()?;
        let host = side.host.borrow();
        Ok(host.spectating().map_or(0, i64::from))
    })?)?;

    let c = cx.clone();
    n.set("set_health", lua.create_function(move |_, (e, v): (Value, Value)| {
        let v = num(&v, f64::NAN).filter(|d| d.is_finite()).ok_or_else(|| lua_err("SetEntityHealth: health must be a number"))?;
        Ok(c.host("SetEntityHealth", |h| h.set_health(entity(&e), v.clamp(0.0, 1.0e6) as i32))?.is_some())
    })?)?;
    let c = cx.clone();
    n.set("set_armour", lua.create_function(move |_, (native, e, v): (String, Value, Value)| {
        let v = num(&v, f64::NAN).filter(|d| d.is_finite()).ok_or_else(|| lua_err(format!("{native}: armour must be a number")))?;
        Ok(c.host(&native, |h| h.set_armour(entity(&e), v.clamp(0.0, 1.0e6) as i32))?.is_some())
    })?)?;

    // Weapons.
    let c = cx.clone();
    n.set("give_weapon", lua.create_function(move |_, (e, w, ammo, equip): (Value, Value, Value, bool)| {
        let w = hash32(&w).ok_or_else(|| lua_err("GiveWeaponToPed: the weapon must be a hash or a name"))?;
        let ammo = num(&ammo, 0.0).unwrap_or(0.0).clamp(0.0, 1.0e6) as i32;
        Ok(c.host("GiveWeaponToPed", |h| h.give_weapon(entity(&e), w, ammo, equip))?.is_some())
    })?)?;
    let c = cx.clone();
    n.set("remove_weapon", lua.create_function(move |_, (e, w): (Value, Value)| {
        let w = hash32(&w).ok_or_else(|| lua_err("RemoveWeaponFromPed: the weapon must be a hash or a name"))?;
        Ok(c.host("RemoveWeaponFromPed", |h| h.remove_weapon(entity(&e), w))?.is_some())
    })?)?;
    let c = cx.clone();
    n.set("remove_all_weapons", lua.create_function(move |_, e: Value| Ok(c.host("RemoveAllPedWeapons", |h| h.remove_all_weapons(entity(&e)))?.is_some()))?)?;
    let c = cx.clone();
    n.set("has_weapon", lua.create_function(move |_, (e, w): (Value, Value)| {
        let Some(w) = hash32(&w) else { return Ok(false) };
        Ok(c.host("HasPedGotWeapon", |h| h.has_weapon(entity(&e), w))?.unwrap_or(false))
    })?)?;
    let c = cx.clone();
    n.set("ammo", lua.create_function(move |_, (e, w): (Value, Value)| {
        let side = c.get()?;
        let (LOCAL_PED, Some(w)) = (entity(&e), hash32(&w)) else { return Ok(0) }; // other peds' aren't known
        let body = side.host.borrow().local_body();
        Ok(body.and_then(|b| b.weapons).and_then(|all| all.get(&w).copied()).unwrap_or(0))
    })?)?;
    let c = cx.clone();
    n.set("select_weapon", lua.create_function(move |_, (e, w): (Value, Value)| {
        let w = hash32(&w).ok_or_else(|| lua_err("SetCurrentPedWeapon: the weapon must be a hash or a name"))?;
        let w = if w == hash_key(b"WEAPON_UNARMED") as u32 { 0 } else { w };
        Ok(c.host("SetCurrentPedWeapon", |h| h.select_weapon(entity(&e), w))?.is_some())
    })?)?;

    // Models.
    let c = cx.clone();
    n.set("model_info", lua.create_function(move |_, (native, m): (String, Value)| {
        let Some(hash) = c.model(&native, &m)? else { return Ok((0, false)) };
        Ok(match c.host(&native, |h| h.model(hash))? {
            Some(Some(info)) => (info.kind as i64, info.loaded),
            _ => (0, false),
        })
    })?)?;
    let c = cx.clone();
    n.set("request_model", lua.create_function(move |_, m: Value| {
        let side = c.get()?;
        let Some(hash) = c.model("RequestModel", &m)? else { return Ok(()) };
        // Held under the game's full hash, so a 32-bit and a 64-bit request for one model are one request.
        let hash = side.host.borrow().model(hash).ok().flatten().map_or(hash, |i| i.hash);
        if c.host("RequestModel", |h| h.request_model(hash))?.is_some() {
            side.models.borrow_mut().entry(c.res.name().to_string()).or_default().insert(hash);
        }
        Ok(())
    })?)?;
    let c = cx.clone();
    n.set("release_model", lua.create_function(move |_, m: Value| {
        let side = c.get()?;
        let Some(hash) = c.model("SetModelAsNoLongerNeeded", &m)? else { return Ok(()) };
        let hash = side.host.borrow().model(hash).ok().flatten().map_or(hash, |i| i.hash);
        let held = side.models.borrow_mut().get_mut(c.res.name()).is_some_and(|s| s.remove(&hash));
        if held {
            side.host.borrow_mut().release_model(hash);
        }
        Ok(())
    })?)?;

    // Spawning.
    let c = cx.clone();
    n.set("create", lua.create_function(move |_, (kind, m, x, y, z, heading): (u8, Value, Value, Value, Value, Value)| {
        let native = match kind {
            k if k == EntityKind::Vehicle as u8 => "CreateVehicle",
            k if k == EntityKind::Object as u8 => "CreateObject",
            _ => "CreatePed",
        };
        let (Some(x), Some(y), Some(z), Some(heading)) = (num(&x, f64::NAN), num(&y, f64::NAN), num(&z, f64::NAN), num(&heading, 0.0)) else {
            return Err(lua_err(format!("{native}: coordinates and heading must be numbers")));
        };
        if ![x, y, z, heading].iter().all(|v| v.is_finite()) {
            return Err(lua_err(format!("{native}: coordinates and heading must be finite")));
        }
        let side = c.get()?;
        let Some(model) = c.model(native, &m)? else { return Ok(0) };
        let heading = heading.rem_euclid(360.0);
        let made = c.host(native, |h| match kind {
            k if k == EntityKind::Vehicle as u8 => h.create_vehicle(model, [x, y, z], heading),
            k if k == EntityKind::Object as u8 => h.create_object(model, [x, y, z], heading),
            _ => h.create_ped(model, [x, y, z], heading),
        })?;
        Ok(match made {
            Some(e) => {
                side.owned.borrow_mut().entry(c.res.name().to_string()).or_default().insert(e);
                e
            }
            None => 0,
        })
    })?)?;
    let c = cx.clone();
    n.set("delete", lua.create_function(move |_, (native, e): (String, Value)| {
        let side = c.get()?;
        let e = entity(&e);
        // SixM v0.2: a network entity goes for everyone, once the server says so; only its owner may ask.
        match crate::entities::delete(&side, e) {
            Some(true) => return Ok(true),
            Some(false) => {
                c.host(&native, |_| Err::<(), _>(HostError::failed("another player owns this network entity (NetworkHasControlOfEntity); the server can delete it")))?;
                return Ok(false);
            }
            None => {}
        }
        let done = c.host(&native, |h| h.delete_entity(e))?.is_some();
        if done {
            anim::forget_entity(&side, e); // SixM v0.2: a prop comes off for everyone
            for set in side.owned.borrow_mut().values_mut() {
                set.remove(&e);
            }
        }
        Ok(done)
    })?)?;
    let c = cx.clone();
    n.set("enter_vehicle", lua.create_function(move |_, (native, ped, veh, seat, warp): (String, Value, Value, Value, bool)| {
        let seat = num(&seat, -1.0).unwrap_or(-1.0).clamp(-2.0, 32.0) as i32;
        Ok(c.host(&native, |h| h.enter_vehicle(entity(&ped), entity(&veh), seat, warp))?.is_some())
    })?)?;

    // SixM v0.2: network entities (docs/sixm/entity-sync.md). A player's ped goes by the player's server ID, as on
    // the server.
    let c = cx.clone();
    n.set("net_id", lua.create_function(move |_, e: Value| {
        let side = c.get()?;
        let e = entity(&e);
        if e == LOCAL_PED {
            return Ok(side.me.get().map_or(0, i64::from));
        }
        if let Some(id) = remote_player(e) {
            return Ok(i64::from(id));
        }
        let id = side.net.borrow().net_id(e).map_or(0, |n| n.to_script());
        Ok(id)
    })?)?;
    let c = cx.clone();
    n.set("net_entity", lua.create_function(move |_, id: Value| {
        let side = c.get()?;
        let id = entity(&id);
        if let Ok(p) = u8::try_from(id) {
            return Ok(if side.me.get() == Some(p) {
                LOCAL_PED
            } else if side.players.borrow().contains_key(&p) {
                remote_ped(p)
            } else {
                0
            });
        }
        let e = NetId::from_script(id).and_then(|n| side.net.borrow().entity(n)).unwrap_or(0);
        Ok(e)
    })?)?;
    // Whether the server has it, shown here or not.
    let c = cx.clone();
    n.set("net_known", lua.create_function(move |_, id: Value| {
        let side = c.get()?;
        let id = entity(&id);
        if let Ok(p) = u8::try_from(id) {
            return Ok(side.players.borrow().contains_key(&p));
        }
        let known = NetId::from_script(id).is_some_and(|n| side.net.borrow().view().get(n).is_some());
        Ok(known)
    })?)?;
    // The owner's server ID by network ID; -1 for nobody or no such entity.
    let c = cx.clone();
    n.set("net_owner", lua.create_function(move |_, id: Value| {
        let side = c.get()?;
        let id = entity(&id);
        if let Ok(p) = u8::try_from(id) {
            return Ok(if side.players.borrow().contains_key(&p) { i64::from(p) } else { -1 });
        }
        let owner = NetId::from_script(id).and_then(|n| side.net.borrow().view().get(n).map(|e| e.owner)).filter(|o| *o != 0);
        Ok(owner.map_or(-1, i64::from))
    })?)?;

    // Clock.
    let c = cx.clone();
    n.set("clock", lua.create_function(move |_, ()| {
        let t = c.host("GetClockHours", |h| h.clock())?.unwrap_or([0; 3]);
        Ok((i64::from(t[0]), i64::from(t[1]), i64::from(t[2])))
    })?)?;
    let c = cx.clone();
    n.set("set_clock", lua.create_function(move |_, (native, hh, mm, ss): (String, Value, Value, Value)| {
        let part = |v: &Value, max: f64| num(v, 0.0).filter(|x| x.is_finite()).map(|x| x.clamp(0.0, max) as u8);
        let (Some(hh), Some(mm), Some(ss)) = (part(&hh, 23.0), part(&mm, 59.0), part(&ss, 59.0)) else {
            return Err(lua_err(format!("{native}: hours, minutes and seconds must be numbers")));
        };
        Ok(c.host(&native, |h| h.set_clock([hh, mm, ss]))?.is_some())
    })?)?;
    let c = cx.clone();
    n.set("release_clock", lua.create_function(move |_, ()| {
        c.get()?.host.borrow_mut().release_clock();
        Ok(())
    })?)?;

    // Weather.
    let c = cx.clone();
    n.set("weather", lua.create_function(move |_, native: String| {
        Ok(match c.host(&native, |h| h.weather())? {
            Some(w) => (signed(w.from), signed(w.to), f64::from(w.blend)),
            None => (0, 0, 0.0),
        })
    })?)?;
    let c = cx.clone();
    n.set("set_weather", lua.create_function(move |_, (native, w, secs): (String, Value, Value)| {
        let w = hash32(&w).ok_or_else(|| lua_err(format!("{native}: the weather must be a name or a hash")))?;
        let secs = num(&secs, 0.0).filter(|s| s.is_finite()).unwrap_or(0.0).clamp(0.0, 3600.0) as f32;
        Ok(c.host(&native, |h| h.set_weather(w, secs))?.is_some())
    })?)?;
    let c = cx.clone();
    n.set("release_weather", lua.create_function(move |_, ()| {
        c.get()?.host.borrow_mut().release_weather();
        Ok(())
    })?)?;

    // On-screen text.
    let c = cx.clone();
    n.set("notify", lua.create_function(move |_, text: String| Ok(c.host("EndTextCommandThefeedPostTicker", |h| h.notify(&text))?.is_some()))?)?;
    screen::natives(&cx, lua, n)?;
    checkpoint::natives(&cx, lua, n)?;
    gamertag::natives(&cx, lua, n)?;
    fade::install(lua, n, &cx)?;
    clothes::install(lua, n, &cx)?;
    sound::natives(&cx, lua, n)?;
    anim::natives(&cx, lua, n)?;
    map::natives(&cx, lua, n)?; // SixM v0.2 (protocol 12)
    population::natives(&cx, lua, n)?;
    let c = cx;
    n.set("help", lua.create_function(move |_, (text, ms): (String, Value)| {
        let ms = num(&ms, -1.0).filter(|x| x.is_finite()).unwrap_or(-1.0).clamp(-1.0, 600_000.0) as i32;
        Ok(c.host("EndTextCommandDisplayHelp", |h| h.help_text(&text, ms))?.is_some())
    })?)?;
    Ok(())
}

/// What a stopped resource left behind and [`cleanup`] took away.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Cleanup {
    pub entities: usize,
    pub models: usize,
    pub blips: usize,
    /// SixM v0.2: animations, scenarios and attachments it had started on what outlived it.
    pub anims: usize,
    /// SixM v0.4: checkpoints, gamer tags and voice submixes it had made.
    pub drawn: [usize; 3],
}

/// After a resource stops: deletes the entities it made that still exist, drops its model requests, takes its
/// blips off the map and forgets its key mappings, as FiveM cleans up after a stopped resource.
pub(crate) fn cleanup(side: &ClientSide, resource: &str) -> Cleanup {
    // SixM v0.2: its animations and attachments on what outlives it end first, for everyone.
    let anims = anim::cleanup(side, resource);
    let owned = side.owned.borrow_mut().remove(resource).unwrap_or_default();
    let models = side.models.borrow_mut().remove(resource).unwrap_or_default();
    let blips: Vec<crate::host::Blip> = side.blips.borrow().iter().filter(|(_, (r, _))| r == resource).map(|(id, _)| *id).collect();
    side.blips.borrow_mut().retain(|_, (r, _)| r != resource);
    side.keys.borrow_mut().forget(resource);
    side.blocked.borrow_mut().forget(resource);
    side.fade.borrow_mut().forget(resource);
    side.clothing.borrow_mut().forget(resource);
    side.clothes.borrow_mut().forget(resource);
    sound::cleanup(side, resource);
    let submixes = side.voice.borrow().lock().submixes.forget(resource);
    let drawn = [side.checkpoints.borrow_mut().forget(resource), side.tags.borrow_mut().forget(resource), submixes];
    let mut host = side.host.borrow_mut();
    let mut hidden = side.back_hidden.borrow_mut();
    if hidden.remove(resource) {
        host.show_back_weapons(hidden.is_empty());
    }
    let mut untagged = side.tags_hidden.borrow_mut();
    if untagged.remove(resource) {
        host.show_name_tags(untagged.is_empty());
    }
    for b in &blips {
        host.remove_blip(*b);
    }
    let mut deleted = 0;
    for e in owned {
        if host.entity(e).is_some() && host.delete_entity(e).is_ok() {
            deleted += 1;
            anim::forget_entity(side, e);
        }
    }
    for m in &models {
        host.release_model(*m);
    }
    Cleanup { entities: deleted, models: models.len(), blips: blips.len(), anims, drawn }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_key_matches_the_public_one_at_a_time_hash() {
        assert_eq!(hash_key(b"") as u32, 0);
        // Reference values of Jenkins' one-at-a-time hash over lowercase input (GTA's joaat).
        assert_eq!(hash_key(b"WEAPON_PISTOL") as u32, 0x1B06_D571);
        assert_eq!(hash_key(b"weapon_pistol") as u32, 0x1B06_D571);
        assert_eq!(hash_key(b"WEAPON_UNARMED") as u32, 0xA271_9263);
    }

    #[test]
    fn number_arguments() {
        assert_eq!(entity(&Value::Number(3.0)), 3);
        assert_eq!(entity(&Value::Number(3.5)), 0);
        assert_eq!(entity(&Value::Nil), 0);
        assert_eq!(hash32(&Value::Integer(-1)), Some(u32::MAX));
        assert_eq!(hash32(&Value::Integer(i64::from(u32::MAX) + 1)), None);
        assert_eq!(signed(0xA271_9263), -1_569_615_261);
        assert_eq!(model_out(0xA271_9263), -1_569_615_261);
        assert_eq!(model_out(0x1234_5678_9ABC_DEF0), 0x1234_5678_9ABC_DEF0);
    }
}
