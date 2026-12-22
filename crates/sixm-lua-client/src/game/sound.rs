//! SixM v0.2 (protocol 15): game sounds for client scripts (`N.sound_*`, wrapped in FiveM's names by `client.lua`):
//! `GetSoundId`, `ReleaseSoundId`, `PlaySound`, `PlaySoundFrontend`, `PlaySoundFromCoord`, `PlaySoundFromEntity`,
//! `StopSound`, `HasSoundFinished` and `SetVariableOnSound`, written from FiveM's public native reference.
//!
//! A coordinate or entity sound played with `isNetwork` set is also sent to the server ([`Event::SoundPlay`]),
//! which tells the players of the same routing bucket within its range; it sends [`Event::SoundStop`] when the
//! script stops or releases it, when it finishes, and when its resource stops. Sounds other players' scripts play
//! come in the same way and are played through the host under handles of their own. Same rules as the rest of
//! `game.rs`: a refusal does nothing, returns FiveM's empty value and logs once per native and resource.

use std::collections::BTreeMap;
use std::rc::Rc;

use revived_net::proto::sound::{valid_pos, MAX_SOUND_NAME, MAX_SOUND_RANGE};
use revived_net::proto::{Event, SoundAt};
use sixm_lua_core::mlua::{self, Lua, Table, Value};

use super::{entity, num, Ctx};
use crate::host::{HostError, SoundHandle, SoundSource, SoundSpec, LOCAL_PED};
use crate::ClientSide;

/// Sound ids all resources may hold at once (`GetSoundId`), like the game's own small pool.
pub const MAX_SCRIPT_SOUNDS: usize = 100;
/// First handle of sounds other players play here; scripts' ids are below it (and fit the wire's u16).
pub const FIRST_REMOTE_SOUND: SoundHandle = 0x1_0000;
/// Sounds from other players this client plays at once; more are dropped (the server sends at most 32 per player).
pub const MAX_REMOTE_SOUNDS: usize = 256;
/// When the host can't tell whether a sound finished, a fire-and-forget sound (id -1) counts as finished this
/// long after it started, and `HasSoundFinished` says so for a held one (its network copy plays on until the
/// script stops or releases it).
pub const GUESSED_SOUND_MS: u64 = 10_000;

#[derive(Clone, Debug)]
struct Playing {
    net: bool,
    started_ms: u64,
}

#[derive(Clone, Debug)]
struct ScriptSound {
    resource: String,
    /// From `GetSoundId` (kept until `ReleaseSoundId`); false for one played with id -1 (freed when it ends).
    held: bool,
    playing: Option<Playing>,
}

/// Client sounds: scripts' ids, sounds other players play here, and events for the server.
#[derive(Debug)]
pub(crate) struct Sounds {
    script: BTreeMap<SoundHandle, ScriptSound>,
    next: SoundHandle,
    remote: BTreeMap<(u8, u16), SoundHandle>,
    next_remote: SoundHandle,
    out: Vec<Event>,
    log: Vec<String>,
    said_remote: bool,
    now_ms: u64,
}

impl Default for Sounds {
    fn default() -> Self {
        Self { script: BTreeMap::new(), next: 1, remote: BTreeMap::new(), next_remote: FIRST_REMOTE_SOUND, out: Vec::new(), log: Vec::new(), said_remote: false, now_ms: 0 }
    }
}

impl Sounds {
    fn alloc(&mut self, resource: &str, held: bool) -> Option<SoundHandle> {
        if self.script.len() >= MAX_SCRIPT_SOUNDS {
            return None;
        }
        for _ in 0..=u16::MAX {
            let id = self.next;
            self.next = if self.next >= SoundHandle::from(u16::MAX) { 1 } else { self.next + 1 };
            if !self.script.contains_key(&id) {
                self.script.insert(id, ScriptSound { resource: resource.to_string(), held, playing: None });
                return Some(id);
            }
        }
        None
    }

    /// Events for the server, in order.
    pub(crate) fn take_out(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.out)
    }

    pub(crate) fn take_log(&mut self) -> Vec<String> {
        std::mem::take(&mut self.log)
    }

    /// Sounds other players' scripts are playing here now: (player, their sound number) -> local handle.
    pub(crate) fn remote(&self) -> Vec<((u8, u16), SoundHandle)> {
        self.remote.iter().map(|(k, h)| (*k, *h)).collect()
    }
}

/// Ends script sound `id` if it plays: the host stops it and the server hears of a networked one.
fn end(side: &ClientSide, id: SoundHandle) {
    let mut s = side.sounds.borrow_mut();
    let Some(snd) = s.script.get_mut(&id) else { return };
    let Some(p) = snd.playing.take() else { return };
    if p.net {
        s.out.push(Event::SoundStop { id: 0, sound: id as u16 });
    }
    drop(s);
    side.host.borrow_mut().stop_sound(id);
}

/// Once a tick, before scripts run: sounds that finished on their own end (and free their id if it was -1).
pub(crate) fn tick(side: &ClientSide, now_ms: u64) {
    side.sounds.borrow_mut().now_ms = now_ms;
    let playing: Vec<(SoundHandle, bool, u64)> =
        side.sounds.borrow().script.iter().filter_map(|(id, s)| s.playing.as_ref().map(|p| (*id, s.held, p.started_ms))).collect();
    for (id, held, started) in playing {
        let done = match side.host.borrow().sound_finished(id) {
            Ok(done) => done,
            // The host can't tell: a fire-and-forget sound is guessed finished; a held one waits for its script.
            Err(_) => !held && now_ms.saturating_sub(started) >= GUESSED_SOUND_MS,
        };
        if done {
            end(side, id);
            let mut s = side.sounds.borrow_mut();
            if !held {
                s.script.remove(&id);
            }
        }
    }
    // Other players' sounds that ended here: forget their handle (the server's stop then finds nothing).
    let remote = side.sounds.borrow().remote();
    for (key, h) in remote {
        if matches!(side.host.borrow().sound_finished(h), Ok(true)) {
            side.sounds.borrow_mut().remote.remove(&key);
            side.host.borrow_mut().stop_sound(h);
        }
    }
}

/// Sound events from the server, and leaving players and sessions.
pub(crate) fn on_event(side: &ClientSide, ev: &Event) {
    match ev {
        Event::SoundPlay { id, sound, at, name, set, range } => {
            if side.me.get() == Some(*id) {
                return; // our own (never sent, but harmless)
            }
            stop_remote(side, *id, *sound);
            let mut s = side.sounds.borrow_mut();
            if s.remote.len() >= MAX_REMOTE_SOUNDS {
                return;
            }
            let h = s.next_remote;
            s.next_remote = if s.next_remote >= i32::MAX - 1 { FIRST_REMOTE_SOUND } else { s.next_remote + 1 };
            let p = |p: [f32; 3]| p.map(f64::from);
            // Client scripts have no handles for network entities yet: their sounds play where the server has them.
            let source = match *at {
                SoundAt::Coord(pos) | SoundAt::Entity { pos, .. } => SoundSource::Coord(p(pos)),
                SoundAt::Player { id, pos } => SoundSource::Player { id, pos: p(pos) },
            };
            let spec = SoundSpec { name: name.clone(), set: set.clone(), source, range: *range };
            drop(s);
            let r = side.host.borrow_mut().play_sound(h, &spec);
            let mut s = side.sounds.borrow_mut();
            match r {
                Ok(()) => {
                    s.remote.insert((*id, *sound), h);
                }
                Err(e) if !s.said_remote => {
                    s.said_remote = true;
                    let why = match e {
                        HostError::Unsupported(w) | HostError::Failed(w) => w,
                    };
                    s.log.push(format!("sounds from other players' scripts can't play here ({why}); logged once"));
                }
                Err(_) => {}
            }
        }
        Event::SoundStop { id, sound } => stop_remote(side, *id, *sound),
        Event::Leave { id } => {
            let keys: Vec<(u8, u16)> = side.sounds.borrow().remote.keys().filter(|(p, _)| p == id).copied().collect();
            for (p, snd) in keys {
                stop_remote(side, p, snd);
            }
        }
        _ => {}
    }
}

fn stop_remote(side: &ClientSide, id: u8, sound: u16) {
    let h = side.sounds.borrow_mut().remote.remove(&(id, sound));
    if let Some(h) = h {
        side.host.borrow_mut().stop_sound(h);
    }
}

/// The session ended or started again: every sound from other players stops.
pub(crate) fn reset_remote(side: &ClientSide) {
    let hs: Vec<SoundHandle> = std::mem::take(&mut side.sounds.borrow_mut().remote).into_values().collect();
    for h in hs {
        side.host.borrow_mut().stop_sound(h);
    }
}

/// A resource stopped: its sounds stop (for other players too) and its ids are freed. Returns how many.
pub(crate) fn cleanup(side: &ClientSide, resource: &str) -> usize {
    let ids: Vec<SoundHandle> = side.sounds.borrow().script.iter().filter(|(_, s)| s.resource == resource).map(|(id, _)| *id).collect();
    for id in &ids {
        end(side, *id);
        side.sounds.borrow_mut().script.remove(id);
    }
    ids.len()
}

/// A sound or sound set name: a string of at most [`MAX_SOUND_NAME`] bytes. FiveM scripts pass 0 or nil for
/// "no sound set", and `true` for some sets; those are the empty set.
fn name_arg(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => s.to_str().ok().map(|s| s.to_string()).filter(|s| s.len() <= MAX_SOUND_NAME),
        Value::Nil | Value::Boolean(_) | Value::Integer(_) | Value::Number(_) => Some(String::new()),
        _ => None,
    }
}

fn truthy(v: &Value) -> bool {
    !matches!(v, Value::Nil | Value::Boolean(false))
}

fn id_arg(v: &Value) -> Option<SoundHandle> {
    match v {
        Value::Integer(i) => SoundHandle::try_from(*i).ok(),
        Value::Number(n) if n.fract() == 0.0 => SoundHandle::try_from(*n as i64).ok(),
        _ => None,
    }
}

pub(super) fn natives(cx: &Rc<Ctx>, lua: &Lua, n: &Table) -> mlua::Result<()> {
    let c = cx.clone();
    n.set("sound_id", lua.create_function(move |_, ()| {
        let side = c.get()?;
        let id = side.sounds.borrow_mut().alloc(c.res.name(), true);
        Ok(id.map_or_else(
            || {
                c.note("GetSoundId", &HostError::failed(format!("all {MAX_SCRIPT_SOUNDS} sound ids are taken (ReleaseSoundId frees one)")));
                -1
            },
            i64::from,
        ))
    })?)?;

    let c = cx.clone();
    n.set("sound_release", lua.create_function(move |_, id: Value| {
        let side = c.get()?;
        let Some(id) = id_arg(&id) else { return Ok(()) };
        end(&side, id);
        side.sounds.borrow_mut().script.remove(&id);
        Ok(())
    })?)?;

    // (native, id, name, set, kind, a, b, c, network, range). kind: 'frontend' (no place), 'coord' (a, b, c are
    // x, y, z), 'entity' (a is the entity).
    let c = cx.clone();
    n.set(
        "sound_play",
        lua.create_function(move |_, (native, id, name, set, kind, a, b, z, net, range): (String, Value, Value, Value, String, Value, Value, Value, Value, Value)| {
            let side = c.get()?;
            let (Some(name), Some(set)) = (name_arg(&name).filter(|n| !n.is_empty()), name_arg(&set)) else {
                c.note(&native, &HostError::failed(format!("a sound name is a string of 1 to {MAX_SOUND_NAME} bytes")));
                return Ok(());
            };
            // Where it plays, here and for others.
            let (source, wire) = match kind.as_str() {
                "coord" => {
                    let p = match (num(&a, f64::NAN), num(&b, f64::NAN), num(&z, f64::NAN)) {
                        (Some(x), Some(y), Some(z)) if [x, y, z].iter().all(|v| v.is_finite()) => [x, y, z],
                        _ => {
                            c.note(&native, &HostError::failed("coordinates must be finite numbers"));
                            return Ok(());
                        }
                    };
                    (SoundSource::Coord(p), Some(SoundAt::Coord(p.map(|v| v as f32))))
                }
                "entity" => {
                    let e = entity(&a);
                    let Some(info) = c.ent(e)? else {
                        c.note(&native, &HostError::failed(format!("no entity {e}")));
                        return Ok(());
                    };
                    let pos = info.pos.map(|v| v as f32);
                    // The player's own ped is one others can name; any other entity is sent as its place now.
                    let wire = match side.me.get() {
                        Some(me) if e == LOCAL_PED => SoundAt::Player { id: me, pos },
                        _ => SoundAt::Coord(pos),
                    };
                    (SoundSource::Entity(e), Some(wire))
                }
                _ => (SoundSource::Frontend, None),
            };
            let range = num(&range, 0.0).filter(|r| r.is_finite() && *r >= 0.0).map_or(0.0, |r| r.min(f64::from(MAX_SOUND_RANGE)) as f32);
            // The id: one from GetSoundId, or -1 for a sound nobody holds (freed when it ends).
            let id = match id_arg(&id) {
                Some(-1) | None => match side.sounds.borrow_mut().alloc(c.res.name(), false) {
                    Some(id) => id,
                    None => {
                        c.note(&native, &HostError::failed(format!("all {MAX_SCRIPT_SOUNDS} sound ids are taken")));
                        return Ok(());
                    }
                },
                Some(id) if side.sounds.borrow().script.contains_key(&id) => id,
                Some(id) => {
                    c.note(&native, &HostError::failed(format!("sound id {id} isn't one GetSoundId gave")));
                    return Ok(());
                }
            };
            // Playing again under the same id stops what played there first.
            end(&side, id);
            let spec = SoundSpec { name: name.clone(), set: set.clone(), source, range };
            if let Err(e) = side.host.borrow_mut().play_sound(id, &spec) {
                c.note(&native, &e); // others may still hear it
            }
            let net = truthy(&net) && side.me.get().is_some() && wire.is_some_and(|w| valid_pos(w.pos()));
            let mut s = side.sounds.borrow_mut();
            let now_ms = s.now_ms;
            if let Some(snd) = s.script.get_mut(&id) {
                snd.playing = Some(Playing { net, started_ms: now_ms });
            }
            if net {
                if let Some(at) = wire {
                    s.out.push(Event::SoundPlay { id: 0, sound: id as u16, at, name, set, range });
                }
            }
            Ok(())
        })?,
    )?;

    let c = cx.clone();
    n.set("sound_stop", lua.create_function(move |_, id: Value| {
        let side = c.get()?;
        if let Some(id) = id_arg(&id) {
            end(&side, id);
        }
        Ok(())
    })?)?;

    let c = cx.clone();
    n.set("sound_finished", lua.create_function(move |_, id: Value| {
        let side = c.get()?;
        let Some(id) = id_arg(&id) else { return Ok(true) };
        let s = side.sounds.borrow();
        let Some(Playing { started_ms, .. }) = s.script.get(&id).and_then(|s| s.playing.clone()) else { return Ok(true) };
        let now = s.now_ms;
        drop(s);
        let r = side.host.borrow().sound_finished(id);
        Ok(match r {
            Ok(done) => done,
            Err(_) => now.saturating_sub(started_ms) >= GUESSED_SOUND_MS,
        })
    })?)?;

    let c = cx.clone();
    n.set("sound_var", lua.create_function(move |_, (id, var, value): (Value, String, Value)| {
        let side = c.get()?;
        let (Some(id), Some(value)) = (id_arg(&id), num(&value, f64::NAN).filter(|v| v.is_finite())) else { return Ok(()) };
        if side.sounds.borrow().script.get(&id).is_some_and(|s| s.playing.is_some()) {
            c.host("SetVariableOnSound", |h| h.set_sound_variable(id, &var, value as f32))?;
        }
        Ok(())
    })?)?;
    Ok(())
}
