//! SixM v0.2 (protocol 18): client scripts' explosion, fire and particle effect natives, written from FiveM's
//! public native reference (`AddExplosion`, `AddOwnedExplosion`, `StartScriptFire`, `RemoveScriptFire`,
//! `StopFireInRange`, `GetNumberOfFiresInRange`, `GetClosestFirePos`, `RequestNamedPtfxAsset`,
//! `UseParticleFxAsset`, `StartParticleFx*` and `StartNetworkedParticleFx*`, `StopParticleFxLooped`), and what the
//! server sends of others' (docs/sixm/effects.md).
//!
//! - The game shows a script's explosion, fire or effect at once (through [`GameHost`]) and the runtime tells the
//!   server, which checks it, runs `explosionEvent`, `fireEvent` or `ptFxEvent` and relays it. Non-networked
//!   effects (`StartParticleFx*` without `Networked`) stay in this game.
//! - Fires are the server's: a fire this client started is bound to the server's number when the server
//!   confirms it, and put out here if the server or a script refuses it. Fires others started (and the server's
//!   own) start and go out as the server says. `GetNumberOfFiresInRange` and `GetClosestFirePos` count the script
//!   fires SixM knows of, not the game's own (a burning car).
//! - A resource's fires and looped effects end when it stops.

use std::collections::BTreeMap;
use std::rc::Rc;

use revived_net::proto::effects::{ptfx_axis, ptfx_flags, MAX_FIRE_CHILDREN, MAX_FIRE_CLEAR_RADIUS, MAX_PTFX_SCALE};
use revived_net::proto::{explosion_flags, Event};
use sixm_lua_core::mlua::{self, Lua, MultiValue, Table, Value};
use sixm_lua_core::{script_error as lua_err, ResHandle};

use crate::game::hash_key;
use crate::host::{Explosion, FxAt, GameHost, HostError, Ptfx, LOCAL_PED};
use crate::ClientSide;

/// The last explosion type the game has.
const MAX_EXPLOSION_KIND: u16 = 82;
/// The asset `StartParticleFx*` uses when no `UseParticleFxAsset` came first (GTA's shared "core" asset).
pub const DEFAULT_PTFX_ASSET: &str = "core";
/// Fires and looped effects one client keeps track of; past that, new ones play locally only.
pub const MAX_TRACKED: usize = 256;

/// A fire this client's scripts started.
#[derive(Debug, Clone)]
struct MyFire {
    resource: String,
    host: Option<u32>,
    pos: [f64; 3],
}

/// A fire another player or the server started.
#[derive(Debug, Clone)]
struct OtherFire {
    host: Option<u32>,
    pos: [f64; 3],
}

/// A looped effect this client's scripts started.
#[derive(Debug, Clone)]
struct MyLoop {
    resource: String,
    host: Option<u32>,
    networked: bool,
}

/// Effects state shared by every resource's natives and the link.
#[derive(Debug, Default)]
pub(crate) struct Fx {
    /// The last wire handle given (fires and effects share them; never 0).
    last: u16,
    /// `UseParticleFxAsset` for the next effect call: (resource, asset hash).
    next_asset: Option<(String, u32)>,
    mine: BTreeMap<u16, MyFire>,
    /// The server's fire number for each of `mine` it confirmed.
    bound: BTreeMap<u32, u16>,
    others: BTreeMap<u32, OtherFire>,
    loops: BTreeMap<u16, MyLoop>,
    other_loops: BTreeMap<(u8, u16), Option<u32>>,
    /// Particle assets each resource asked for (released when it stops).
    assets: BTreeMap<String, std::collections::BTreeSet<u32>>,
    /// Events for the server, taken by the runtime's flush.
    pub(crate) out: Vec<Event>,
}

impl Fx {
    fn handle(&mut self) -> Option<u16> {
        for _ in 0..=u16::MAX {
            self.last = self.last.wrapping_add(1).max(1);
            if !self.mine.contains_key(&self.last) && !self.loops.contains_key(&self.last) {
                return Some(self.last);
            }
        }
        None
    }

    /// Whether a resource still holds a particle asset.
    fn asset_wanted(&self, asset: u32) -> bool {
        self.assets.values().any(|s| s.contains(&asset))
    }

    fn fire_places(&self) -> impl Iterator<Item = [f64; 3]> + '_ {
        self.mine.values().map(|f| f.pos).chain(self.others.values().map(|f| f.pos))
    }

    /// Forgets every fire within `radius` of `pos` (the host already put them out).
    fn forget_fires_near(&mut self, pos: [f64; 3], radius: f64) {
        let near = |p: &[f64; 3]| dist(*p, pos) <= radius;
        let gone: Vec<u16> = self.mine.iter().filter(|(_, f)| near(&f.pos)).map(|(h, _)| *h).collect();
        for h in gone {
            self.mine.remove(&h);
            self.bound.retain(|_, b| *b != h);
        }
        self.others.retain(|_, f| !near(&f.pos));
    }
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
}

fn num(v: &Value, default: f64) -> Option<f64> {
    match v {
        Value::Nil => Some(default),
        Value::Integer(i) => Some(*i as f64),
        Value::Number(n) if n.is_finite() => Some(*n),
        Value::String(s) => s.to_str().ok().and_then(|s| s.trim().parse().ok()).filter(|n: &f64| n.is_finite()),
        _ => None,
    }
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Boolean(b) => *b,
        Value::Integer(i) => *i != 0,
        Value::Number(n) => *n != 0.0,
        _ => false,
    }
}

/// A name or a hash, as joaat.
fn name_hash(v: &Value) -> Option<u32> {
    match v {
        Value::String(s) => Some(hash_key(&s.as_bytes()) as u32),
        Value::Integer(i) if (i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(i) => Some(*i as u32),
        _ => None,
    }
}

fn entity(v: &Value) -> i64 {
    match v {
        Value::Integer(i) => *i,
        Value::Number(n) if n.fract() == 0.0 && n.abs() < 9.0e15 => *n as i64,
        _ => 0,
    }
}

/// What a resource's effect natives share.
struct Ctx {
    side: std::rc::Weak<ClientSide>,
    res: ResHandle,
    said: std::cell::RefCell<std::collections::BTreeSet<String>>,
}

impl Ctx {
    fn get(&self) -> mlua::Result<Rc<ClientSide>> {
        self.res.check()?;
        self.side.upgrade().ok_or_else(|| lua_err("the script runtime has shut down"))
    }

    fn note(&self, native: &str, e: &HostError) {
        let mut said = self.said.borrow_mut();
        if said.len() >= 64 || !said.insert(native.to_string()) {
            return;
        }
        match e {
            HostError::Unsupported(why) => self.res.log(false, format!("{native} is turned off in this game ({why}); the game shows nothing, the server still hears it")),
            HostError::Failed(why) => self.res.log(false, format!("{native}: {why} (logged once)")),
        }
    }

    fn host<T>(&self, side: &ClientSide, native: &str, f: impl FnOnce(&mut dyn GameHost) -> Result<T, HostError>) -> Option<T> {
        let r = f(&mut **side.host.borrow_mut());
        match r {
            Ok(v) => Some(v),
            Err(e) => {
                self.note(native, &e);
                None
            }
        }
    }
}

/// Adds the effect natives to `n` for one resource.
pub(crate) fn install(side: &Rc<ClientSide>, res: &ResHandle, lua: &Lua, n: &Table) -> mlua::Result<()> {
    let cx = Rc::new(Ctx { side: Rc::downgrade(side), res: res.clone(), said: Default::default() });

    // AddExplosion(x, y, z, type, scale, audible, invisible, shake, noDamage) and AddOwnedExplosion(ped, ...).
    let c = cx.clone();
    n.set("fx_explode", lua.create_function(move |_, args: MultiValue| {
        let side = c.get()?;
        let a: Vec<Value> = args.into_iter().collect();
        let arg = |i: usize| a.get(i).cloned().unwrap_or(Value::Nil);
        let native = if matches!(arg(9), Value::Nil) { "AddExplosion" } else { "AddOwnedExplosion" };
        let coord = |i: usize| num(&arg(i), f64::NAN).filter(|n| n.is_finite()).ok_or_else(|| lua_err(format!("{native}: coordinates must be numbers")));
        let pos = [coord(0)?, coord(1)?, coord(2)?];
        let kind = num(&arg(3), f64::NAN).filter(|k| k.fract() == 0.0 && (0.0..=65535.0).contains(k)).ok_or_else(|| lua_err(format!("{native}: explosionType must be 0 to 65535")))? as u16;
        let scale = num(&arg(4), 1.0).unwrap_or(1.0) as f32;
        let shake = num(&arg(7), 1.0).unwrap_or(1.0) as f32;
        let owner = match arg(9) {
            Value::Nil => None,
            v => Some(entity(&v)),
        };
        let e = Explosion { kind, pos, scale, audible: truthy(&arg(5)), invisible: truthy(&arg(6)), shake, no_damage: truthy(&arg(8)), owner };
        c.host(&side, native, |h| h.add_explosion(&e));
        // The server relays it to players near it (who see it without damage: this game deals and reports it).
        if let Some(me) = side.me.get() {
            let mut flags = 0;
            if e.audible {
                flags |= explosion_flags::AUDIBLE;
            }
            if e.invisible {
                flags |= explosion_flags::INVISIBLE;
            }
            side.fx.borrow_mut().out.push(Event::Explosion { id: 0, kind, pos, scale, shake, flags, owner: u32::from(me) });
        }
        Ok(())
    })?)?;

    let c = cx.clone();
    n.set("fx_fire", lua.create_function(move |_, (x, y, z, children, gas): (Value, Value, Value, Value, Value)| {
        let side = c.get()?;
        let pos = [num(&x, f64::NAN), num(&y, f64::NAN), num(&z, f64::NAN)];
        let Some(pos) = pos.iter().all(|p| p.is_some_and(f64::is_finite)).then(|| pos.map(|p| p.unwrap_or_default())) else {
            return Err(lua_err("StartScriptFire: coordinates must be numbers"));
        };
        let children = num(&children, 0.0).unwrap_or(0.0).clamp(0.0, f64::from(MAX_FIRE_CHILDREN)) as u8;
        let gas = truthy(&gas);
        if side.fx.borrow().mine.len() >= MAX_TRACKED {
            c.note("StartScriptFire", &HostError::failed(format!("this client already has {MAX_TRACKED} script fires")));
            return Ok(0);
        }
        let host = c.host(&side, "StartScriptFire", |h| h.start_fire(pos, children, gas));
        let mut fx = side.fx.borrow_mut();
        let Some(handle) = fx.handle() else { return Ok(0) };
        fx.mine.insert(handle, MyFire { resource: c.res.name().to_string(), host, pos });
        if side.me.get().is_some() {
            fx.out.push(Event::Fire { id: 0, fire: 0, handle, pos, children, gas });
        }
        Ok(i64::from(handle))
    })?)?;

    let c = cx.clone();
    n.set("fx_fire_out", lua.create_function(move |_, h: Value| {
        let side = c.get()?;
        let Ok(handle) = u16::try_from(entity(&h)) else { return Ok(()) };
        let mut fx = side.fx.borrow_mut();
        if let Some(f) = fx.mine.remove(&handle) {
            fx.bound.retain(|_, b| *b != handle);
            if let Some(hf) = f.host {
                side.host.borrow_mut().remove_fire(hf);
            }
            fx.out.push(Event::FireOut { id: 0, fire: 0, handle });
        }
        Ok(())
    })?)?;

    let c = cx.clone();
    n.set("fx_fire_clear", lua.create_function(move |_, (x, y, z, r): (Value, Value, Value, Value)| {
        let side = c.get()?;
        let (Some(x), Some(y), Some(z)) = (num(&x, f64::NAN), num(&y, f64::NAN), num(&z, f64::NAN)) else { return Ok(()) };
        let pos = [x, y, z];
        if !pos.iter().all(|p| p.is_finite()) {
            return Ok(());
        }
        let radius = num(&r, 0.0).unwrap_or(0.0).clamp(0.0, f64::from(MAX_FIRE_CLEAR_RADIUS)) as f32;
        c.host(&side, "StopFireInRange", |h| h.stop_fire_in_range(pos, radius));
        let mut fx = side.fx.borrow_mut();
        fx.forget_fires_near(pos, f64::from(radius));
        if side.me.get().is_some() {
            fx.out.push(Event::FireClear { id: 0, pos, radius });
        }
        Ok(())
    })?)?;

    let c = cx.clone();
    n.set("fx_fires_near", lua.create_function(move |_, (x, y, z, r): (Value, Value, Value, Value)| {
        let side = c.get()?;
        let pos = [num(&x, 0.0).unwrap_or(0.0), num(&y, 0.0).unwrap_or(0.0), num(&z, 0.0).unwrap_or(0.0)];
        let r = num(&r, 0.0).unwrap_or(0.0);
        let fx = side.fx.borrow();
        Ok(fx.fire_places().filter(|p| dist(*p, pos) <= r).count() as i64)
    })?)?;

    let c = cx.clone();
    n.set("fx_closest_fire", lua.create_function(move |_, (x, y, z): (Value, Value, Value)| {
        let side = c.get()?;
        let pos = [num(&x, 0.0).unwrap_or(0.0), num(&y, 0.0).unwrap_or(0.0), num(&z, 0.0).unwrap_or(0.0)];
        let fx = side.fx.borrow();
        let best = fx.fire_places().min_by(|a, b| dist(*a, pos).total_cmp(&dist(*b, pos)));
        Ok(match best {
            Some(p) => (true, p[0], p[1], p[2]),
            None => (false, 0.0, 0.0, 0.0),
        })
    })?)?;

    // Particle assets: request, loaded?, remove, use for the next call.
    let c = cx.clone();
    n.set("fx_asset", lua.create_function(move |_, (op, name): (String, Value)| -> mlua::Result<Value> {
        let side = c.get()?;
        let Some(asset) = name_hash(&name) else { return Err(lua_err(format!("{op}: the asset must be a name"))) };
        let res = c.res.name().to_string();
        Ok(match op.as_str() {
            "RequestNamedPtfxAsset" => {
                if c.host(&side, &op, |h| h.request_ptfx_asset(asset)).is_some() {
                    side.fx.borrow_mut().assets.entry(res).or_default().insert(asset);
                }
                Value::Nil
            }
            "HasNamedPtfxAssetLoaded" => Value::Boolean(c.host(&side, &op, |h| h.ptfx_asset_loaded(asset)).unwrap_or(false)),
            "RemoveNamedPtfxAsset" => {
                let mut fx = side.fx.borrow_mut();
                if fx.assets.get_mut(&res).is_some_and(|s| s.remove(&asset)) && !fx.asset_wanted(asset) {
                    side.host.borrow_mut().release_ptfx_asset(asset);
                }
                Value::Nil
            }
            "UseParticleFxAsset" => {
                side.fx.borrow_mut().next_asset = Some((res, asset));
                Value::Nil
            }
            other => return Err(lua_err(format!("unknown particle asset call {other}"))),
        })
    })?)?;

    // fx_start(native, networked, looped, onEntity, effectName, entity, x, y, z, rx, ry, rz, scale, xAxis, yAxis, zAxis)
    let c = cx.clone();
    n.set("fx_start", lua.create_function(move |_, args: MultiValue| -> mlua::Result<Value> {
        let side = c.get()?;
        let a: Vec<Value> = args.into_iter().collect();
        let arg = |i: usize| a.get(i).cloned().unwrap_or(Value::Nil);
        let native = match arg(0) {
            Value::String(s) => s.to_str().map(|s| s.to_string()).unwrap_or_default(),
            _ => "StartParticleFx".into(),
        };
        let (networked, looped, on_entity) = (truthy(&arg(1)), truthy(&arg(2)), truthy(&arg(3)));
        let effect = name_hash(&arg(4)).ok_or_else(|| lua_err(format!("{native}: the effect must be a name")))?;
        let f = |i: usize, d: f64| num(&arg(i), d).ok_or_else(|| lua_err(format!("{native}: positions, rotations and scale must be numbers")));
        let pos = [f(6, 0.0)?, f(7, 0.0)?, f(8, 0.0)?];
        let rot = [f(9, 0.0)? as f32, f(10, 0.0)? as f32, f(11, 0.0)? as f32];
        let scale = (f(12, 1.0)? as f32).clamp(0.0, MAX_PTFX_SCALE);
        let mut axis = 0;
        for (i, bit) in [(13, ptfx_axis::X), (14, ptfx_axis::Y), (15, ptfx_axis::Z)] {
            if truthy(&arg(i)) {
                axis |= bit;
            }
        }
        let res = c.res.name().to_string();
        let asset = {
            let mut fx = side.fx.borrow_mut();
            match fx.next_asset.take() {
                Some((r, asset)) if r == res => asset,
                _ => hash_key(DEFAULT_PTFX_ASSET.as_bytes()) as u32,
            }
        };
        let target = entity(&arg(5));
        let at = if on_entity { FxAt::Entity(target) } else { FxAt::World };
        let ptfx = Ptfx { asset, effect, at, pos, rot, scale, axis, looped };
        let host = c.host(&side, &native, |h| h.start_ptfx(&ptfx));
        // Networked effects go to the server: on the player's own ped (the only entity others can find), or at a place.
        let me = side.me.get();
        let wire_entity = match at {
            FxAt::Entity(e) if e == LOCAL_PED => me.map(u32::from),
            FxAt::Entity(_) => None,
            _ => Some(0),
        };
        if networked && wire_entity.is_none() && me.is_some() {
            c.note(&format!("{native}:entity"), &HostError::failed("networked effects play for others only on the player's own ped (PlayerPedId) or at a place; this one plays here only"));
        }
        let networked = networked && me.is_some() && wire_entity.is_some();
        let mut fx = side.fx.borrow_mut();
        if !looped {
            if networked {
                if let Some(handle) = fx.handle() {
                    let flags = if on_entity { ptfx_flags::ON_ENTITY } else { 0 };
                    fx.out.push(Event::Ptfx { id: 0, handle, asset, effect, pos, rot, scale, entity: wire_entity.unwrap_or(0), axis, flags });
                }
            }
            return Ok(Value::Boolean(host.is_some()));
        }
        if fx.loops.len() >= MAX_TRACKED {
            c.note(&native, &HostError::failed(format!("this client already has {MAX_TRACKED} looped effects")));
            if let Some(h) = host {
                side.host.borrow_mut().stop_ptfx(h);
            }
            return Ok(Value::Integer(0));
        }
        let Some(handle) = fx.handle() else { return Ok(Value::Integer(0)) };
        fx.loops.insert(handle, MyLoop { resource: res, host, networked });
        if networked {
            let flags = ptfx_flags::LOOPED | if on_entity { ptfx_flags::ON_ENTITY } else { 0 };
            fx.out.push(Event::Ptfx { id: 0, handle, asset, effect, pos, rot, scale, entity: wire_entity.unwrap_or(0), axis, flags });
        }
        Ok(Value::Integer(i64::from(handle)))
    })?)?;

    let c = cx.clone();
    n.set("fx_stop", lua.create_function(move |_, h: Value| {
        let side = c.get()?;
        let Ok(handle) = u16::try_from(entity(&h)) else { return Ok(()) };
        let mut fx = side.fx.borrow_mut();
        if let Some(l) = fx.loops.remove(&handle) {
            if let Some(hh) = l.host {
                side.host.borrow_mut().stop_ptfx(hh);
            }
            if l.networked {
                fx.out.push(Event::PtfxStop { id: 0, handle });
            }
        }
        Ok(())
    })?)?;

    let c = cx;
    n.set("fx_exists", lua.create_function(move |_, h: Value| {
        let side = c.get()?;
        Ok(u16::try_from(entity(&h)).is_ok_and(|h| side.fx.borrow().loops.contains_key(&h)))
    })?)?;
    Ok(())
}

/// What the server said about explosions, fires and effects (`ClientScripts::on_link_event`).
pub(crate) fn on_event(side: &ClientSide, ev: &Event) {
    let me = side.me.get();
    let mut host = side.host.borrow_mut();
    let mut fx = side.fx.borrow_mut();
    match ev {
        Event::Explosion { id, kind, pos, scale, shake, flags, .. } => {
            if Some(*id) == me && *id != 0 {
                return;
            }
            // What another player's game says is kept to what a game does by itself, as VI:MP keeps it: a bigger blast would
            // reach past those kept from its harm (client/src/sixm/boom.rs).
            let theirs = *id != 0;
            let e = Explosion {
                kind: if theirs && *kind > MAX_EXPLOSION_KIND { 2 } else { *kind },
                pos: *pos,
                scale: if theirs { scale.clamp(0.0, 1.0) } else { *scale },
                audible: flags & explosion_flags::AUDIBLE != 0,
                invisible: flags & explosion_flags::INVISIBLE != 0,
                shake: if theirs { shake.clamp(0.0, 1.0) } else { *shake },
                // A player's explosion: its game deals the damage. A server script's (id 0 with the flag, which the
                // server strips from players'): every game does.
                no_damage: *id != 0 || flags & explosion_flags::SERVER == 0,
                owner: None,
            };
            let _ = host.add_explosion(&e);
        }
        Event::Fire { id, fire, handle, pos, children, gas } => {
            if Some(*id) == me && *id != 0 {
                if fx.mine.contains_key(handle) {
                    fx.bound.insert(*fire, *handle);
                }
                return;
            }
            if fx.others.contains_key(fire) || fx.others.len() >= MAX_TRACKED {
                return;
            }
            let h = host.start_fire(*pos, *children, *gas).ok();
            fx.others.insert(*fire, OtherFire { host: h, pos: *pos });
        }
        Event::FireOut { id, fire, handle } => {
            if Some(*id) == me && *id != 0 {
                // Refused by the server or a script, put out by a server script, or burnt out on the server.
                if let Some(f) = fx.mine.remove(handle) {
                    fx.bound.retain(|_, b| b != handle);
                    if let Some(h) = f.host {
                        host.remove_fire(h);
                    }
                }
                return;
            }
            if let Some(f) = fx.others.remove(fire) {
                if let Some(h) = f.host {
                    host.remove_fire(h);
                }
            }
        }
        Event::FireClear { pos, radius, .. } => {
            let _ = host.stop_fire_in_range(*pos, *radius);
            fx.forget_fires_near(*pos, f64::from(*radius));
        }
        Event::Ptfx { id, handle, asset, effect, pos, rot, scale, entity, axis, flags } => {
            if Some(*id) == me {
                return;
            }
            let looped = flags & ptfx_flags::LOOPED != 0;
            let at = if flags & ptfx_flags::ON_ENTITY != 0 {
                // A player's ped is its player id; other entities aren't networked to client scripts yet.
                match u8::try_from(*entity) {
                    Ok(p) if p != 0 && Some(p) != me => FxAt::Player(p),
                    Ok(p) if p != 0 => FxAt::Entity(LOCAL_PED),
                    _ => return,
                }
            } else {
                FxAt::World
            };
            let p = Ptfx { asset: *asset, effect: *effect, at, pos: *pos, rot: *rot, scale: *scale, axis: *axis, looped };
            // Others' assets load on demand: the host asks for the asset and plays the effect once it is in.
            if looped {
                // Sent again under the same number: the first one ends.
                if let Some(Some(h)) = fx.other_loops.remove(&(*id, *handle)) {
                    host.stop_ptfx(h);
                }
                if fx.other_loops.len() >= MAX_TRACKED {
                    return;
                }
            }
            let h = host.start_ptfx(&p).ok();
            if looped {
                fx.other_loops.insert((*id, *handle), h);
            }
        }
        Event::PtfxStop { id, handle } => {
            if let Some(Some(h)) = fx.other_loops.remove(&(*id, *handle)) {
                host.stop_ptfx(h);
            }
        }
        _ => {}
    }
}

/// The session ended or started over: what others started is gone from the server's view of this client;
/// this client's own fires and networked loops are forgotten too (the server put them out).
pub(crate) fn reset(side: &ClientSide) {
    let mut host = side.host.borrow_mut();
    let mut fx = side.fx.borrow_mut();
    for (_, f) in std::mem::take(&mut fx.others) {
        if let Some(h) = f.host {
            host.remove_fire(h);
        }
    }
    for (_, h) in std::mem::take(&mut fx.other_loops) {
        if let Some(h) = h {
            host.stop_ptfx(h);
        }
    }
    // The server put this client's fires out with its old session: they go out here too.
    for (_, f) in std::mem::take(&mut fx.mine) {
        if let Some(h) = f.host {
            host.remove_fire(h);
        }
    }
    // Its looped effects keep playing here, for this game only.
    for l in fx.loops.values_mut() {
        l.networked = false;
    }
    fx.bound.clear();
    fx.out.clear();
}

/// A resource stopped: its fires go out and its looped effects stop, here and for everyone; its assets are
/// released. Returns how many fires and effects ended.
pub(crate) fn cleanup(side: &ClientSide, resource: &str) -> usize {
    let mut host = side.host.borrow_mut();
    let mut fx = side.fx.borrow_mut();
    let fires: Vec<u16> = fx.mine.iter().filter(|(_, f)| f.resource == resource).map(|(h, _)| *h).collect();
    let loops: Vec<u16> = fx.loops.iter().filter(|(_, l)| l.resource == resource).map(|(h, _)| *h).collect();
    let n = fires.len() + loops.len();
    for handle in fires {
        if let Some(f) = fx.mine.remove(&handle) {
            fx.bound.retain(|_, b| *b != handle);
            if let Some(h) = f.host {
                host.remove_fire(h);
            }
            fx.out.push(Event::FireOut { id: 0, fire: 0, handle });
        }
    }
    for handle in loops {
        if let Some(l) = fx.loops.remove(&handle) {
            if let Some(h) = l.host {
                host.stop_ptfx(h);
            }
            if l.networked {
                fx.out.push(Event::PtfxStop { id: 0, handle });
            }
        }
    }
    if let Some(assets) = fx.assets.remove(resource) {
        for a in assets.into_iter().filter(|a| !fx.asset_wanted(*a)) {
            host.release_ptfx_asset(a);
        }
    }
    if fx.next_asset.as_ref().is_some_and(|(r, _)| r == resource) {
        fx.next_asset = None;
    }
    n
}
