//! SixM v0.2 (protocol 13): client scripts' animations, scenarios, props and attachments, kept in step with
//! the other players' games (docs/sixm/animations.md).
//!
//! A script's `TaskPlayAnim`, `TaskStartScenarioInPlace`, `AttachEntityToEntity`... go to the game through
//! [`GameHost`] and, when they concern something other players see, to the server as wire events:
//!
//! - the local ped (`PlayerPedId()`) is `EntityRef::Player(me)`;
//! - an object a script made (`CreateObject`) becomes a *prop* when it is attached to something others see: it
//!   gets a key, and other games make their own copy of its model while it hangs there;
//! - other players' peds (`GetPlayerPed(player)`, [`remote_ped`]) can be attached to, and their animations read.
//!
//! What arrives from the server is applied to the same handles: another player's ped, our own ped (a server
//! script's `TaskPlayAnim`), or a copy of another player's prop, made once its model has loaded.
//!
//! `IsEntityPlayingAnim` answers from what this side knows was started: looping and held clips until stopped,
//! timed ones for their time, one-shots of the clip's own length for [`ONE_SHOT_MS`] (the host doesn't read the
//! game's clip lengths back).

use std::collections::BTreeMap;
use std::rc::Rc;

use revived_net::proto::anim::{self as an, anim_flags, clear_how};
use revived_net::proto::{EntityRef, Event};
use sixm_lua_core::mlua::{self, Lua, Table, Value};
use sixm_lua_core::script_error as lua_err;

use super::{entity, num, Ctx};
use crate::host::{remote_ped, remote_player, AnimPlay, AttachTo, Entity, EntityKind, GameHost, ScenarioPlay, BONE_TAG, LOCAL_PED};
use crate::ClientSide;

/// How long `IsEntityPlayingAnim` reads true for a one-shot clip of its own length.
pub const ONE_SHOT_MS: u64 = 3000;
/// How long a copy of another player's prop may wait for its model before it is given up.
const COPY_WAIT_MS: u64 = 10_000;
/// Most prop copies waiting for their model.
const MAX_WAITING: usize = 64;

#[derive(Clone, Debug)]
struct Playing {
    play: AnimPlay,
    started_ms: u64,
    resource: String,
}

impl Playing {
    fn active(&self, now_ms: u64) -> bool {
        let p = &self.play;
        if p.duration_ms > 0 {
            return now_ms < self.started_ms + p.duration_ms as u64;
        }
        p.flags & (anim_flags::LOOP | anim_flags::HOLD_LAST_FRAME) != 0 || now_ms < self.started_ms + ONE_SHOT_MS
    }
}

/// What one entity does and hangs on, as far as this side knows.
#[derive(Clone, Debug, Default)]
struct Tasks {
    anims: Vec<Playing>,
    /// (scenario, resource).
    scenario: Option<(String, String)>,
    /// (what it hangs on, resource).
    attach: Option<(AttachTo, String)>,
}

impl Tasks {
    fn is_empty(&self) -> bool {
        self.anims.is_empty() && self.scenario.is_none() && self.attach.is_none()
    }

    fn play(&mut self, p: Playing) {
        if p.play.flags & anim_flags::UPPERBODY == 0 {
            self.scenario = None;
            self.anims.retain(|a| a.play.flags & anim_flags::UPPERBODY != 0);
        }
        self.anims.retain(|a| (a.play.dict.as_str(), a.play.name.as_str()) != (p.play.dict.as_str(), p.play.name.as_str()));
        self.anims.push(p);
        if self.anims.len() > an::MAX_ANIMS_PER_PED {
            self.anims.remove(0);
        }
    }

    fn stop(&mut self, dict: &str, name: &str) {
        self.anims.retain(|a| (a.play.dict.as_str(), a.play.name.as_str()) != (dict, name));
    }

    fn clear(&mut self, how: u8) {
        if how == clear_how::SECONDARY {
            self.anims.retain(|a| a.play.flags & anim_flags::UPPERBODY == 0);
        } else {
            self.anims.clear();
            self.scenario = None;
        }
    }
}

/// The client's book of animations and attachments.
#[derive(Default)]
pub(crate) struct Book {
    now_ms: u64,
    /// By this game's handle: the local ped, script entities, other players' peds and prop copies.
    tasks: BTreeMap<Entity, Tasks>,
    /// Our objects the server knows as props: handle -> key.
    prop_keys: BTreeMap<Entity, u16>,
    next_key: u16,
    /// Copies of other players' props (by `EntityRef::key()`), and the attachments waiting for a copy's model.
    copies: BTreeMap<EntityRef, Entity>,
    waiting: Vec<(Event, u64)>,
    /// Wire events for the server.
    out: Vec<Event>,
    /// Events from the server that named nothing this game has (a network entity, a ped not here).
    pub(crate) unresolved: u64,
}

fn me(side: &ClientSide) -> Option<u8> {
    side.me.get()
}

/// The wire name of a handle of ours, if other games can know it. `attach_subject`: an unkeyed object gets a key
/// (it is about to hang on something others see).
fn to_ref(side: &ClientSide, e: Entity, attach_subject: bool) -> Option<EntityRef> {
    let me = me(side)?;
    if e == LOCAL_PED {
        return Some(EntityRef::Player(me));
    }
    if let Some(id) = remote_player(e) {
        return Some(EntityRef::Player(id));
    }
    // SixM v0.2: a network entity has a name of its own.
    if let Some(net) = side.net.borrow().net_id(e) {
        return Some(EntityRef::Net(net));
    }
    let mut b = side.anims.borrow_mut();
    if let Some(key) = b.prop_keys.get(&e).copied() {
        let model = side.host.borrow().entity(e).map(|i| i.model)?;
        return Some(EntityRef::Prop { owner: me, key, model });
    }
    if !attach_subject {
        return None;
    }
    let info = side.host.borrow().entity(e)?;
    if info.kind != EntityKind::Object || info.model == 0 || b.prop_keys.len() >= an::MAX_PROPS_PER_PLAYER {
        return None;
    }
    b.next_key = b.next_key.checked_add(1).unwrap_or(1);
    let key = b.next_key;
    b.prop_keys.insert(e, key);
    Some(EntityRef::Prop { owner: me, key, model: info.model })
}

/// This game's handle for a wire name.
fn from_ref(side: &ClientSide, r: EntityRef) -> Option<Entity> {
    let me = me(side);
    match r {
        EntityRef::Player(id) if Some(id) == me => Some(LOCAL_PED),
        EntityRef::Player(id) => Some(remote_ped(id)),
        EntityRef::Prop { owner, key, .. } if Some(owner) == me => side.anims.borrow().prop_keys.iter().find(|(_, k)| **k == key).map(|(e, _)| *e),
        EntityRef::Prop { .. } => side.anims.borrow().copies.get(&r.key()).copied(),
        EntityRef::Net(net) => side.net.borrow().entity(net),
    }
}

fn send(side: &ClientSide, ev: Event) {
    side.anims.borrow_mut().out.push(ev);
}

/// Wire events to send, in order.
pub(crate) fn take_out(side: &ClientSide) -> Vec<Event> {
    std::mem::take(&mut side.anims.borrow_mut().out)
}

fn host(side: &ClientSide) -> std::cell::RefMut<'_, Box<dyn GameHost>> {
    side.host.borrow_mut()
}

/// An entity a script deleted: a prop comes off for everyone, and its book goes.
pub(crate) fn forget_entity(side: &ClientSide, e: Entity) {
    let me = me(side);
    let mut b = side.anims.borrow_mut();
    b.tasks.remove(&e);
    if let (Some(key), Some(me)) = (b.prop_keys.remove(&e), me) {
        b.out.push(Event::Detach { id: 0, entity: EntityRef::Prop { owner: me, key, model: 1 }, flags: 0 });
    }
    // Whatever hung on it falls off here too.
    for t in b.tasks.values_mut() {
        if t.attach.as_ref().is_some_and(|(a, _)| a.to == e) {
            t.attach = None;
        }
    }
}

/// A stopping resource's animations, scenarios and attachments on what outlives it (the local ped, other
/// resources' entities) end, here and for everyone. Returns how many.
pub(crate) fn cleanup(side: &ClientSide, resource: &str) -> usize {
    let mut n = 0;
    let entities: Vec<Entity> = side.anims.borrow().tasks.keys().copied().collect();
    for e in entities {
        let Some(t) = side.anims.borrow().tasks.get(&e).cloned() else { continue };
        let wire = to_ref(side, e, false).filter(|r| !matches!(r, EntityRef::Player(id) if remote_player(e) == Some(*id)));
        for a in t.anims.iter().filter(|a| a.resource == resource) {
            n += 1;
            let _ = host(side).stop_anim(e, &a.play.dict, &a.play.name, a.play.blend_out);
            if let Some(r) = wire {
                send(side, Event::AnimStop { id: 0, ped: r, dict: a.play.dict.clone(), name: a.play.name.clone(), blend_out: a.play.blend_out });
            }
        }
        if t.scenario.as_ref().is_some_and(|(_, r)| r == resource) {
            n += 1;
            let _ = host(side).clear_tasks(e, clear_how::TASKS);
            if let Some(r) = wire {
                send(side, Event::TaskClear { id: 0, ped: r, how: clear_how::TASKS });
            }
        }
        if t.attach.as_ref().is_some_and(|(_, r)| r == resource) {
            n += 1;
            let _ = host(side).detach(e, 0);
            if let Some(r) = wire {
                send(side, Event::Detach { id: 0, entity: r, flags: 0 });
            }
        }
        let mut b = side.anims.borrow_mut();
        if let Some(t) = b.tasks.get_mut(&e) {
            t.anims.retain(|a| a.resource != resource);
            if t.scenario.as_ref().is_some_and(|(_, r)| r == resource) {
                t.scenario = None;
            }
            if t.attach.as_ref().is_some_and(|(_, r)| r == resource) {
                t.attach = None;
            }
            if t.is_empty() {
                b.tasks.remove(&e);
            }
        }
    }
    n
}

fn delete_copies(side: &ClientSide, which: impl Fn(&EntityRef) -> bool) {
    let gone: Vec<(EntityRef, Entity)> = side.anims.borrow().copies.iter().filter(|(k, _)| which(k)).map(|(k, e)| (*k, *e)).collect();
    for (k, e) in gone {
        let _ = host(side).delete_entity(e);
        let mut b = side.anims.borrow_mut();
        b.copies.remove(&k);
        b.tasks.remove(&e);
    }
    side.anims.borrow_mut().waiting.retain(|(ev, _)| !matches!(ev, Event::Attach { entity, .. } if which(&entity.key())));
}

/// The session started or ended: other players' copies and everything learnt from the server go.
pub(crate) fn reset(side: &ClientSide) {
    delete_copies(side, |_| true);
    let mut b = side.anims.borrow_mut();
    b.tasks.retain(|e, _| remote_player(*e).is_none());
    b.prop_keys.clear();
    b.waiting.clear();
    b.out.clear();
}

/// Player `id` left: its ped's book and its props' copies go.
pub(crate) fn player_left(side: &ClientSide, id: u8) {
    delete_copies(side, |k| matches!(k, EntityRef::Prop { owner, .. } if *owner == id));
    let mut b = side.anims.borrow_mut();
    b.tasks.remove(&remote_ped(id));
    for t in b.tasks.values_mut() {
        if t.attach.as_ref().is_some_and(|(a, _)| a.to == remote_ped(id)) {
            t.attach = None;
        }
    }
}

/// An animation event from the server, applied to this game. `false`: not an animation event.
pub(crate) fn server_event(side: &ClientSide, ev: &Event) -> bool {
    let now = side.anims.borrow().now_ms;
    let Some(subject) = (match ev {
        Event::Anim { ped, .. } | Event::AnimStop { ped, .. } | Event::TaskClear { ped, .. } | Event::Scenario { ped, .. } => Some(*ped),
        Event::Attach { entity, .. } | Event::Detach { entity, .. } => Some(*entity),
        _ => None,
    }) else {
        return false;
    };
    if let Event::Attach { entity: EntityRef::Prop { owner, model, .. }, .. } = ev {
        if Some(*owner) != me(side) && from_ref(side, subject).is_none() {
            // A copy is made once its model is in.
            let _ = host(side).request_model(*model);
            let mut b = side.anims.borrow_mut();
            b.waiting.retain(|(w, _)| !matches!(w, Event::Attach { entity, .. } if entity.key() == subject.key()));
            if b.waiting.len() < MAX_WAITING {
                b.waiting.push((ev.clone(), now));
            }
            drop(b);
            copies_step(side);
            return true;
        }
    }
    if let Event::Detach { entity: EntityRef::Prop { owner, .. }, .. } = ev {
        if Some(*owner) != me(side) {
            delete_copies(side, |k| *k == subject.key());
            return true;
        }
    }
    let Some(e) = from_ref(side, subject) else {
        side.anims.borrow_mut().unresolved += 1;
        return true;
    };
    apply(side, e, ev, "", now);
    true
}

/// Plays `ev` on this game's `e` and books it under `resource` ("" for what the server sent).
fn apply(side: &ClientSide, e: Entity, ev: &Event, resource: &str, now: u64) {
    let res = resource.to_string();
    match ev {
        Event::Anim { dict, name, blend_in, blend_out, duration_ms, flags, rate, .. } => {
            let play = AnimPlay { dict: dict.clone(), name: name.clone(), blend_in: *blend_in, blend_out: *blend_out, duration_ms: *duration_ms, flags: *flags, rate: *rate };
            let _ = host(side).play_anim(e, &play);
            side.anims.borrow_mut().tasks.entry(e).or_default().play(Playing { play, started_ms: now, resource: res });
        }
        Event::AnimStop { dict, name, blend_out, .. } => {
            let _ = host(side).stop_anim(e, dict, name, *blend_out);
            side.anims.borrow_mut().tasks.entry(e).or_default().stop(dict, name);
        }
        Event::TaskClear { how, .. } => {
            let _ = host(side).clear_tasks(e, *how);
            side.anims.borrow_mut().tasks.entry(e).or_default().clear(*how);
        }
        Event::Scenario { name, pos, heading, flags, .. } => {
            let s = ScenarioPlay { name: name.clone(), at: (flags & an::scenario_flags::AT_POSITION != 0).then_some((*pos, *heading)), play_enter: flags & an::scenario_flags::PLAY_ENTER != 0 };
            let _ = host(side).start_scenario(e, &s);
            let mut b = side.anims.borrow_mut();
            let t = b.tasks.entry(e).or_default();
            t.anims.retain(|a| a.play.flags & anim_flags::UPPERBODY != 0);
            t.scenario = Some((name.clone(), res));
        }
        Event::Attach { to, bone, offset, rot, flags, .. } => {
            let Some(to) = from_ref(side, *to) else {
                side.anims.borrow_mut().unresolved += 1;
                return;
            };
            let a = AttachTo { to, bone: *bone, offset: *offset, rot: *rot, flags: *flags };
            if host(side).attach(e, &a).is_ok() {
                side.anims.borrow_mut().tasks.entry(e).or_default().attach = Some((a, res));
            }
        }
        Event::Detach { flags, .. } => {
            let _ = host(side).detach(e, *flags);
            if let Some(t) = side.anims.borrow_mut().tasks.get_mut(&e) {
                t.attach = None;
            }
        }
        _ => {}
    }
    let mut b = side.anims.borrow_mut();
    if b.tasks.get(&e).is_some_and(Tasks::is_empty) {
        b.tasks.remove(&e);
    }
}

/// Makes the prop copies whose models have loaded, gives up on old ones.
fn copies_step(side: &ClientSide) {
    let now = side.anims.borrow().now_ms;
    let waiting = std::mem::take(&mut side.anims.borrow_mut().waiting);
    let mut keep = Vec::new();
    for (ev, since) in waiting {
        let Event::Attach { entity, to, .. } = &ev else { continue };
        let EntityRef::Prop { model, .. } = *entity else { continue };
        let loaded = host(side).model(model).ok().flatten().is_some_and(|m| m.loaded);
        if !loaded {
            if now.saturating_sub(since) < COPY_WAIT_MS {
                keep.push((ev, since));
            }
            continue;
        }
        let at = from_ref(side, *to).and_then(|t| host(side).entity(t)).map_or([0.0; 3], |i| i.pos);
        let made = host(side).create_object(model, at, 0.0);
        if let Ok(copy) = made {
            side.anims.borrow_mut().copies.insert(entity.key(), copy);
            apply(side, copy, &ev, "", now);
            let attached = side.anims.borrow().tasks.get(&copy).is_some_and(|t| t.attach.is_some());
            if !attached {
                // Its parent isn't here (yet): no copy floating in the world.
                let _ = host(side).delete_entity(copy);
                side.anims.borrow_mut().copies.remove(&entity.key());
            }
        }
        let _ = host(side).release_model(model);
    }
    side.anims.borrow_mut().waiting.extend(keep);
}

/// Once a frame, before scripts run.
pub(crate) fn tick(side: &ClientSide, now_ms: u64) {
    side.anims.borrow_mut().now_ms = now_ms;
    if !side.anims.borrow().waiting.is_empty() {
        copies_step(side);
    }
    let mut b = side.anims.borrow_mut();
    for t in b.tasks.values_mut() {
        t.anims.retain(|a| a.active(now_ms));
    }
    b.tasks.retain(|_, t| !t.is_empty());
}

/// Copies of other players' props this game shows now.
pub(crate) fn copies(side: &ClientSide) -> usize {
    side.anims.borrow().copies.len()
}

fn name_arg(v: &Value, native: &str, what: &str) -> mlua::Result<String> {
    match v {
        Value::String(s) => {
            let s = s.to_str().map(|s| s.to_string()).unwrap_or_default();
            if an::valid_name(&s) {
                Ok(s)
            } else {
                Err(lua_err(format!("{native}: {what} must be 1 to {} printable ASCII characters", an::MAX_ANIM_NAME)))
            }
        }
        _ => Err(lua_err(format!("{native}: {what} must be a string"))),
    }
}

fn f32_arg(v: &Value, default: f64, native: &str) -> mlua::Result<f32> {
    num(v, default).filter(|n| n.is_finite()).map(|n| n as f32).ok_or_else(|| lua_err(format!("{native}: arguments must be finite numbers")))
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Boolean(b) => *b,
        Value::Integer(i) => *i != 0,
        Value::Number(n) => *n != 0.0,
        _ => false,
    }
}

/// Runs a local animation call: the game does it, the book keeps it, the server hears it if it concerns the
/// local ped. `false`: the game refused.
fn local(cx: &Ctx, native: &str, e: Entity, ev: Event) -> mlua::Result<bool> {
    let side = cx.get()?;
    // The game's answer decides; `apply` books what the game took.
    let ok = {
        let mut h = side.host.borrow_mut();
        match &ev {
            Event::Anim { dict, name, blend_in, blend_out, duration_ms, flags, rate, .. } => {
                h.play_anim(e, &AnimPlay { dict: dict.clone(), name: name.clone(), blend_in: *blend_in, blend_out: *blend_out, duration_ms: *duration_ms, flags: *flags, rate: *rate })
            }
            Event::AnimStop { dict, name, blend_out, .. } => h.stop_anim(e, dict, name, *blend_out),
            Event::TaskClear { how, .. } => h.clear_tasks(e, *how),
            Event::Scenario { name, pos, heading, flags, .. } => h.start_scenario(
                e,
                &ScenarioPlay { name: name.clone(), at: (flags & an::scenario_flags::AT_POSITION != 0).then_some((*pos, *heading)), play_enter: flags & an::scenario_flags::PLAY_ENTER != 0 },
            ),
            _ => Ok(()),
        }
    };
    if let Err(why) = ok {
        cx.note(native, &why);
        return Ok(false);
    }
    // Booked without playing it twice: the host already has it.
    let now = side.anims.borrow().now_ms;
    let res = cx.res.name().to_string();
    {
        let mut b = side.anims.borrow_mut();
        let t = b.tasks.entry(e).or_default();
        match &ev {
            Event::Anim { dict, name, blend_in, blend_out, duration_ms, flags, rate, .. } => t.play(Playing {
                play: AnimPlay { dict: dict.clone(), name: name.clone(), blend_in: *blend_in, blend_out: *blend_out, duration_ms: *duration_ms, flags: *flags, rate: *rate },
                started_ms: now,
                resource: res.clone(),
            }),
            Event::AnimStop { dict, name, .. } => t.stop(dict, name),
            Event::TaskClear { how, .. } => t.clear(*how),
            Event::Scenario { name, .. } => {
                t.anims.retain(|a| a.play.flags & anim_flags::UPPERBODY != 0);
                t.scenario = Some((name.clone(), res));
            }
            _ => {}
        }
        if t.is_empty() {
            b.tasks.remove(&e);
        }
    }
    // Only the local ped's tasks reach other games (script peds and other players' peds are this game's own view).
    if e == LOCAL_PED {
        if let Some(me) = me(&side) {
            let mut ev = ev;
            match &mut ev {
                Event::Anim { ped, .. } | Event::AnimStop { ped, .. } | Event::TaskClear { ped, .. } | Event::Scenario { ped, .. } => *ped = EntityRef::Player(me),
                _ => {}
            }
            send(&side, ev);
        }
    }
    Ok(true)
}

/// Adds the animation, scenario, object and attachment natives to `n` (wrapped by `client.lua`).
pub(super) fn natives(cx: &Rc<Ctx>, lua: &Lua, n: &Table) -> mlua::Result<()> {
    let placeholder = EntityRef::Player(0);

    let c = cx.clone();
    n.set("anim_dict", lua.create_function(move |_, (op, dict): (String, Value)| {
        let native = match op.as_str() {
            "request" => "RequestAnimDict",
            "loaded" => "HasAnimDictLoaded",
            "remove" => "RemoveAnimDict",
            _ => "DoesAnimDictExist",
        };
        let dict = name_arg(&dict, native, "the dictionary")?;
        Ok(match op.as_str() {
            "request" => c.host(native, |h| h.request_anim_dict(&dict))?.is_some(),
            "loaded" => c.host(native, |h| h.anim_dict_loaded(&dict))?.unwrap_or(false),
            "remove" => {
                c.get()?.host.borrow_mut().remove_anim_dict(&dict);
                true
            }
            // GTA VI has no dictionary list SixM reads: any well-formed name may exist.
            _ => true,
        })
    })?)?;

    let c = cx.clone();
    n.set("play", lua.create_function(move |_, (ped, dict, name, bin, bout, dur, flags, rate): (Value, Value, Value, Value, Value, Value, Value, Value)| {
        let native = "TaskPlayAnim";
        let ev = Event::Anim {
            id: 0,
            ped: placeholder,
            dict: name_arg(&dict, native, "the dictionary")?,
            name: name_arg(&name, native, "the clip name")?,
            blend_in: f32_arg(&bin, 8.0, native)?,
            blend_out: f32_arg(&bout, 8.0, native)?,
            duration_ms: num(&dur, -1.0).filter(|d| d.is_finite()).unwrap_or(-1.0).clamp(-1.0, i32::MAX as f64) as i32,
            flags: num(&flags, 0.0).filter(|f| f.is_finite()).unwrap_or(0.0) as i64 as u32,
            rate: f32_arg(&rate, 0.0, native)?.clamp(0.0, an::MAX_ANIM_RATE),
        };
        local(&c, native, entity(&ped), ev)
    })?)?;

    let c = cx.clone();
    n.set("stop", lua.create_function(move |_, (ped, dict, name, bout): (Value, Value, Value, Value)| {
        let native = "StopAnimTask";
        let ev = Event::AnimStop { id: 0, ped: placeholder, dict: name_arg(&dict, native, "the dictionary")?, name: name_arg(&name, native, "the clip name")?, blend_out: f32_arg(&bout, 8.0, native)? };
        local(&c, native, entity(&ped), ev)
    })?)?;

    let c = cx.clone();
    n.set("clear", lua.create_function(move |_, (ped, how): (Value, u8)| {
        let native = ["ClearPedTasks", "ClearPedTasksImmediately", "ClearPedSecondaryTask"][usize::from(how.min(2))];
        local(&c, native, entity(&ped), Event::TaskClear { id: 0, ped: placeholder, how: how.min(clear_how::SECONDARY) })
    })?)?;

    let c = cx.clone();
    n.set("playing", lua.create_function(move |_, (e, dict, name): (Value, Value, Value)| {
        let side = c.get()?;
        let (Value::String(d), Value::String(nm)) = (&dict, &name) else { return Ok(false) };
        let (d, nm) = (d.to_str().map(|s| s.to_string()).unwrap_or_default(), nm.to_str().map(|s| s.to_string()).unwrap_or_default());
        let b = side.anims.borrow();
        let now = b.now_ms;
        Ok(b.tasks.get(&entity(&e)).is_some_and(|t| t.anims.iter().any(|a| a.play.dict == d && a.play.name == nm && a.active(now))))
    })?)?;

    let c = cx.clone();
    n.set("scenario", lua.create_function(move |_, (ped, name, x, y, z, heading, enter): (Value, Value, Value, Value, Value, Value, Value)| {
        let native = if x.is_nil() { "TaskStartScenarioInPlace" } else { "TaskStartScenarioAtPosition" };
        let at = !x.is_nil();
        let pos = if at { [f32_arg(&x, 0.0, native)?, f32_arg(&y, 0.0, native)?, f32_arg(&z, 0.0, native)?] } else { [0.0; 3] };
        let mut flags = if at { an::scenario_flags::AT_POSITION } else { 0 };
        if truthy(&enter) {
            flags |= an::scenario_flags::PLAY_ENTER;
        }
        let ev = Event::Scenario { id: 0, ped: placeholder, name: name_arg(&name, native, "the scenario")?, pos, heading: f32_arg(&heading, 0.0, native)?.rem_euclid(360.0), flags };
        local(&c, native, entity(&ped), ev)
    })?)?;

    let c = cx.clone();
    n.set("using_scenario", lua.create_function(move |_, (ped, name): (Value, Value)| {
        let side = c.get()?;
        let b = side.anims.borrow();
        let want = match &name {
            Value::String(s) => Some(s.to_str().map(|s| s.to_string()).unwrap_or_default()),
            _ => None,
        };
        Ok(b.tasks.get(&entity(&ped)).and_then(|t| t.scenario.as_ref()).is_some_and(|(s, _)| want.as_ref().is_none_or(|w| w.eq_ignore_ascii_case(s))))
    })?)?;

    // GetPedBoneIndex: the bone's id, tagged; each game finds its own index when it attaches (host.rs).
    let c = cx.clone();
    n.set("bone", lua.create_function(move |_, (ped, id): (Value, Value)| {
        let side = c.get()?;
        let e = entity(&ped);
        let known = e == LOCAL_PED || remote_player(e).is_some() || side.host.borrow().entity(e).is_some();
        let id = num(&id, f64::NAN).filter(|v| v.is_finite() && (0.0..f64::from(BONE_TAG)).contains(v));
        Ok(match (known, id) {
            (true, Some(id)) => i64::from(BONE_TAG | id as i32),
            _ => -1,
        })
    })?)?;

    let c = cx.clone();
    n.set("attach", lua.create_function(move |_, args: mlua::Variadic<Value>| {
        let native = "AttachEntityToEntity";
        let a = |i: usize| args.get(i).cloned().unwrap_or(Value::Nil);
        let side = c.get()?;
        let (e, to) = (entity(&a(0)), entity(&a(1)));
        if e == 0 || to == 0 || e == to {
            return Ok(false);
        }
        let offset = [f32_arg(&a(3), 0.0, native)?, f32_arg(&a(4), 0.0, native)?, f32_arg(&a(5), 0.0, native)?];
        if offset.iter().any(|v| v.abs() > an::MAX_ATTACH_OFFSET) {
            return Err(lua_err(format!("{native}: offsets are at most {} m", an::MAX_ATTACH_OFFSET)));
        }
        let mut flags = 0;
        for (i, bit) in [(6 + 4, an::attach_flags::SOFT_PINNING), (11, an::attach_flags::COLLISION), (12, an::attach_flags::IS_PED), (14, an::attach_flags::FIXED_ROT)] {
            if truthy(&a(i)) {
                flags |= bit;
            }
        }
        let bone = num(&a(2), 0.0).filter(|b| b.is_finite()).unwrap_or(0.0).clamp(-1.0, i32::MAX as f64) as i32;
        let at = AttachTo { to, bone, offset, rot: [f32_arg(&a(6), 0.0, native)?, f32_arg(&a(7), 0.0, native)?, f32_arg(&a(8), 0.0, native)?], flags };
        if let Err(why) = side.host.borrow_mut().attach(e, &at) {
            c.note(native, &why);
            return Ok(false);
        }
        side.anims.borrow_mut().tasks.entry(e).or_default().attach = Some((at, c.res.name().to_string()));
        // Others see it when both ends are things they have: our ped or a prop, on our ped, a prop of ours or
        // another player's ped. Otherwise it is this game's own (and a synced one before it comes off).
        let target = to_ref(&side, to, false);
        let subject = if target.is_some() && remote_player(e).is_none() { to_ref(&side, e, true) } else { to_ref(&side, e, false) };
        match (subject, target) {
            (Some(s), Some(t)) if remote_player(e).is_none() => send(&side, Event::Attach { id: 0, entity: s, to: t, bone, offset, rot: at.rot, flags }),
            (Some(s), None) if remote_player(e).is_none() => send(&side, Event::Detach { id: 0, entity: s, flags: 0 }),
            _ => {}
        }
        Ok(true)
    })?)?;

    let c = cx.clone();
    n.set("detach", lua.create_function(move |_, (e, dynamic, collision): (Value, Value, Value)| {
        let native = "DetachEntity";
        let side = c.get()?;
        let e = entity(&e);
        let mut flags = 0;
        if truthy(&dynamic) {
            flags |= an::detach_flags::DYNAMIC;
        }
        if truthy(&collision) {
            flags |= an::detach_flags::COLLISION;
        }
        if let Err(why) = side.host.borrow_mut().detach(e, flags) {
            c.note(native, &why);
            return Ok(false);
        }
        let was = side.anims.borrow_mut().tasks.get_mut(&e).and_then(|t| t.attach.take()).is_some();
        if was && remote_player(e).is_none() {
            if let Some(r) = to_ref(&side, e, false) {
                send(&side, Event::Detach { id: 0, entity: r, flags });
            }
        }
        // A prop that hangs on nothing is this game's own object again.
        if was {
            side.anims.borrow_mut().prop_keys.remove(&e);
        }
        Ok(true)
    })?)?;

    let c = cx.clone();
    n.set("attached_to", lua.create_function(move |_, e: Value| {
        let side = c.get()?;
        let b = side.anims.borrow();
        Ok(b.tasks.get(&entity(&e)).and_then(|t| t.attach.as_ref()).map_or(0, |(a, _)| a.to))
    })?)?;
    Ok(())
}
