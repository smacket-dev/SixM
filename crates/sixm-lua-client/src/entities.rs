//! SixM v0.2: the world's network entities in this game (docs/sixm/entity-sync.md).
//!
//! The server names every network vehicle, ped and prop and says who owns it ([`NetView`]). This module gives the
//! ones near the player a real copy through [`GameHost`](crate::GameHost) and binds each [`NetId`] to its local
//! handle. A copy someone else owns follows that owner's writes; one this player owns is this game's to simulate,
//! and where it goes is reported under the ownership epoch the server gave.
//!
//! Every choice is made here, in code that runs against the mock game. The host only reads and moves things.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use revived_net::netview::{NetEntityView, NetView};
use revived_net::proto::car::CarRef;
use revived_net::proto::{net_kind, veh_class, EntityWrite, Event, NetId, VehicleExt, HEALTH_UNKNOWN};

use crate::host::{Entity, EntityKind, Feature, HostError, Motion, LOCAL_PED};
use crate::cars::{OwnCar, Pace, Track};
use crate::ClientSide;

/// Copies are made within this distance of the player, nearest first, and stay until the second one.
pub const SHOW_M: f64 = 300.0;
pub const KEEP_M: f64 = 350.0;
/// Most copies at once: scripts share the game's room for made entities.
pub const MAX_SHOWN: usize = 128;
/// Most made and removed in one frame.
pub const MAKES_PER_FRAME: usize = 2;
pub const REMOVES_PER_FRAME: usize = 4;
/// Models streaming in at once, and how long one may take before others get its place for [`RETRY_MS`].
const MAX_LOADING: usize = 8;
const LOAD_MS: u64 = 15_000;
const RETRY_MS: u64 = 30_000;
/// A copy the game doesn't have for this long is made again, after longer and longer waits.
const LOST_MS: u64 = 5_000;
const MAX_WAIT_MS: u64 = 60_000;
/// Others' entities are shown this far in the past, so there is usually a newer write to move towards, and go on by
/// their speed for this long when there isn't.
const DELAY_US: i64 = 150_000;
const EXTRAPOLATE_US: i64 = 250_000;
const MAX_SAMPLES: usize = 16;
/// A copy eases into its place over about this long, and jumps when it is further off than this.
const EASE_S: f64 = 0.15;
const JUMP_M: f64 = 20.0;
/// The owner's reports: how often while the player rides it, while it moves, how a stop is repeated (writes can get
/// lost), and how often one at rest is mentioned.
const RIDE_MS: u64 = 50;
const MOVE_MS: u64 = 100;
const REPEATS: u8 = 5;
const REPEAT_MS: u64 = 200;
const REST_MS: u64 = 5_000;
const WRITES_PER_FRAME: usize = 32;
const VEHICLE_MS: u64 = 200;
/// How long after bringing a vehicle in line its state isn't reported (the game takes a moment to show it).
const APPLIED_MS: u64 = 500;
/// A place from the server this soon after taking over an entity, and this near, is where its last owner had it.
const TAKEOVER_MS: u64 = 1_500;
const TAKEOVER_M: f64 = 10.0;
/// How long the owner of an entity nobody has written yet waits to hear where the server put it (a spawn names no
/// heading) before it reports what it has.
const FIRST_PLACE_MS: u64 = 3_000;
/// The server repeats a script's move until the owner's writes show it.
const REPEATED_MOVE_MS: u64 = 600;
/// After the player leaves the driver's seat of a vehicle that isn't theirs (yet), it stays where they left it.
const SEAT_MS: u64 = 2_000;
/// The player gets out of a vehicle that is gone; after this long it goes anyway.
const LEAVE_MS: u64 = 2_000;
const LEAVE_AGAIN_MS: u64 = 500;
/// Another player at the wheel drives a network vehicle this near to where they say theirs is, plus what it covers
/// in the time writes take. Until the server made them its owner that counts for this long.
const DRIVER_M: f64 = 3.5;
const DRIVER_LAG_S: f64 = 0.6;
const DRIVER_WAIT_MS: u64 = 3_000;
const BOARD_SPEED: f64 = 8.0;

/// A vehicle another player sits in, from their state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RemoteVehicle {
    /// The player's server ID.
    pub player: u8,
    pub model: u32,
    /// 0 is the driver's.
    pub seat: u8,
    pub pos: [f64; 3],
    pub vel: [f32; 3],
}

/// Reports of an entity this player owns.
#[derive(Clone, Debug)]
struct Mine {
    epoch: u16,
    since_ms: u64,
    /// The copy was here before, moved by another owner.
    inherited: bool,
    last: Option<EntityWrite>,
    sent_ms: u64,
    repeats: u8,
    /// The newest move from the server applied, and when.
    moved: Option<(Motion, u64)>,
}

struct Bound {
    entity: Entity,
    made_ms: u64,
    /// The game has shown it since it was made, and when it was last there.
    seen_ms: Option<u64>,
    /// Others' writes to follow: (server time, place).
    samples: VecDeque<(i64, Motion)>,
    /// Where it was put last frame, while it follows.
    shown: Option<Motion>,
    /// A place from the server for an entity this player owns.
    moved: Option<EntityWrite>,
    health: Option<u16>,
    vehicle: Option<(u8, VehicleExt)>,
    vehicle_ms: u64,
    /// SixM v0.2 (protocol 38): its damage, parts, plate and fuel.
    car: Track,
    seat_until_ms: u64,
    mine: Option<Mine>,
    /// A write of the entity was here before the copy or since: its place is known.
    placed: bool,
}

struct Doomed {
    entity: Entity,
    since_ms: u64,
    left_ms: Option<u64>,
}

#[derive(Default)]
pub(crate) struct NetEntities {
    view: NetView,
    bound: BTreeMap<NetId, Bound>,
    /// Handles of `bound`.
    ids: BTreeMap<Entity, NetId>,
    doomed: Vec<Doomed>,
    /// Models asked of the game for copies still to be made (full hash), and since when.
    requested: BTreeMap<u64, u64>,
    /// Models (wire hash) not to be tried before a time, and entities whose copies failed: (failures, until).
    no_model: BTreeMap<u32, u64>,
    failed: BTreeMap<NetId, (u32, u64)>,
    said: BTreeSet<String>,
    now_ms: u64,
    /// Server times of writes that arrived since the last tick, and the smallest (own clock - server clock) seen.
    arrived: Vec<u64>,
    offset_us: Option<i64>,
    remotes: Vec<RemoteVehicle>,
    /// Player -> the network vehicle they drive, and since when.
    drivers: BTreeMap<u8, (NetId, u64)>,
    /// Player -> one they seemed to drive and never became the owner of, until they get out.
    not_theirs: BTreeMap<u8, NetId>,
    /// The handles the game was last told of.
    told: BTreeMap<NetId, Entity>,
    /// SixM v0.2 (protocol 38): this player's own car, and when it may report cars again.
    own_car: OwnCar,
    pace: Pace,
    pub(crate) writes: Vec<EntityWrite>,
    pub(crate) out: Vec<Event>,
    pub(crate) log: Vec<String>,
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
}

fn speed(v: [f32; 3]) -> f64 {
    v.iter().map(|c| f64::from(*c).powi(2)).sum::<f64>().sqrt()
}

/// Between two rotations, the short way round.
fn turn(a: [f32; 4], b: [f32; 4], t: f64) -> [f32; 4] {
    let dot: f32 = (0..4).map(|i| a[i] * b[i]).sum();
    let s = if dot < 0.0 { -1.0 } else { 1.0 };
    let q: [f64; 4] = std::array::from_fn(|i| f64::from(a[i]) * (1.0 - t) + f64::from(b[i] * s) * t);
    let n = q.iter().map(|c| c * c).sum::<f64>().sqrt();
    if n < 1e-6 {
        return b;
    }
    q.map(|c| (c / n) as f32)
}

/// The angle between two rotations, in degrees.
fn angle(a: [f32; 4], b: [f32; 4]) -> f64 {
    let dot: f64 = (0..4).map(|i| f64::from(a[i]) * f64::from(b[i])).sum();
    (2.0 * dot.abs().min(1.0).acos()).to_degrees()
}

fn motion_of(w: &EntityWrite) -> Motion {
    // A rotation nobody set is upright; the game never gets one that isn't a rotation.
    let n = w.rot.iter().map(|c| c * c).sum::<f32>().sqrt();
    let rot = if n.is_finite() && n > 1e-3 { w.rot.map(|c| c / n) } else { [0.0, 0.0, 0.0, 1.0] };
    Motion { pos: w.pos, rot, vel: w.vel }
}

/// Where an entity was at server time `t` by its owner's writes.
fn sample(s: &VecDeque<(i64, Motion)>, t: i64) -> Option<Motion> {
    let (last_t, last) = *s.back()?;
    if t >= last_t {
        let ahead = (t - last_t).min(EXTRAPOLATE_US) as f64 / 1e6;
        return Some(Motion { pos: std::array::from_fn(|i| last.pos[i] + f64::from(last.vel[i]) * ahead), ..last });
    }
    let i = s.iter().position(|(at, _)| *at > t)?;
    let Some(i0) = i.checked_sub(1) else { return s.front().map(|(_, m)| *m) };
    let ((ta, a), (tb, b)) = (s[i0], s[i]);
    // Put somewhere else, not driven there: it goes at once.
    if dist(a.pos, b.pos) > JUMP_M + speed(a.vel).max(speed(b.vel)) * (tb - ta) as f64 / 1e6 * 2.0 {
        return Some(b);
    }
    let f = (t - ta) as f64 / (tb - ta).max(1) as f64;
    Some(Motion {
        pos: std::array::from_fn(|i| a.pos[i] + (b.pos[i] - a.pos[i]) * f),
        rot: turn(a.rot, b.rot, f),
        vel: std::array::from_fn(|i| a.vel[i] + (b.vel[i] - a.vel[i]) * f as f32),
    })
}

/// From where the copy is towards where its owner has it.
fn ease(shown: Motion, target: Motion, dt_s: f64) -> Motion {
    let guess: [f64; 3] = std::array::from_fn(|i| shown.pos[i] + f64::from(shown.vel[i]) * dt_s);
    let off = dist(guess, target.pos);
    if off > JUMP_M || !off.is_finite() {
        return target;
    }
    let k = (-dt_s / EASE_S).exp();
    let k = if off * k < 0.005 { 0.0 } else { k };
    Motion {
        pos: std::array::from_fn(|i| target.pos[i] + (guess[i] - target.pos[i]) * k),
        rot: turn(target.rot, shown.rot, (-dt_s / EASE_S).exp()),
        vel: target.vel,
    }
}

impl NetEntities {
    fn note(&mut self, why: String) {
        if self.said.len() < 64 && self.said.insert(why.clone()) {
            self.log.push(format!("network entities: {why}"));
        }
    }

    /// The copy no longer stands for a network entity; it is removed as frames allow.
    fn unbind(&mut self, net: NetId) {
        if let Some(b) = self.bound.remove(&net) {
            self.ids.remove(&b.entity);
            self.doomed.push(Doomed { entity: b.entity, since_ms: self.now_ms, left_ms: None });
        }
        self.drivers.retain(|_, (n, _)| *n != net);
    }

    fn fail(&mut self, net: NetId) {
        let n = self.failed.get(&net).map_or(0, |f| f.0) + 1;
        self.failed.insert(net, (n, self.now_ms + (1_000u64 << n.min(6)).min(MAX_WAIT_MS)));
    }

    pub(crate) fn entity(&self, net: NetId) -> Option<Entity> {
        self.bound.get(&net).map(|b| b.entity)
    }

    /// SixM v0.2 (protocol 38): whether `e` is a network entity whose owner is someone else.
    pub(crate) fn is_others(&self, e: Entity) -> bool {
        self.ids.get(&e).and_then(|n| self.bound.get(n)).is_some_and(|b| b.mine.is_none())
    }

    pub(crate) fn net_id(&self, e: Entity) -> Option<NetId> {
        self.ids.get(&e).copied()
    }

    pub(crate) fn view(&self) -> &NetView {
        &self.view
    }
}

/// The session started or ended: every copy goes at once, whoever sits in it getting out first.
pub(crate) fn reset(side: &ClientSide) {
    let old = std::mem::take(&mut *side.net.borrow_mut());
    let all: Vec<Entity> = old.bound.values().map(|b| b.entity).chain(old.doomed.iter().map(|d| d.entity)).collect();
    let mut host = side.host.borrow_mut();
    old.view.player_cars().for_each(|id| host.player_car(id, None));
    if !all.is_empty() {
        host.follow(&[]);
        host.net_drivers(&[]);
        host.networked(&BTreeMap::new());
        let riding = host.entity(LOCAL_PED).map_or(0, |i| i.vehicle);
        for e in all {
            if riding == e {
                let _ = host.eject(LOCAL_PED, e);
            }
            let _ = host.delete_entity(e);
        }
    }
    drop(host);
    for m in old.requested.keys() {
        release(side, *m);
    }
}

/// Lets a model go unless a script, a pickup or another network entity still waits for it.
fn release(side: &ClientSide, model: u64) {
    if !side.models.borrow().values().any(|held| held.contains(&model)) && !crate::game::pickup::wants(side, model) {
        side.host.borrow_mut().release_model(model);
    }
}

/// Whether a copy waits for this model (full hash).
pub(crate) fn wants(side: &ClientSide, model: u64) -> bool {
    side.net.borrow().requested.contains_key(&model)
}

/// A `NetSpawn`, `NetOwner`, `NetDelete` or `NetVehicle` from the server; anything else is ignored.
pub(crate) fn on_event(side: &ClientSide, ev: &Event) {
    let mut n = side.net.borrow_mut();
    if let Event::NetSpawn { net, .. } = ev {
        // The slot's last entity is gone, even if its delete never came (a new session's backlog).
        let old: Vec<NetId> = n.bound.keys().filter(|b| b.index == net.index && *b != net).copied().collect();
        old.into_iter().for_each(|o| n.unbind(o));
    }
    if !n.view.apply_event(ev) {
        // Whoever had this number before took their car along.
        if let Event::Join { id, .. } | Event::Leave { id } = ev {
            side.host.borrow_mut().player_car(*id, None);
        }
        return;
    }
    // SixM v0.2 (protocol 38).
    match ev {
        Event::CarSet { net, change, .. } => {
            let now = n.now_ms;
            if let Some(b) = n.bound.get_mut(net) {
                b.car.change(&mut **side.host.borrow_mut(), b.entity, *change, now);
            }
        }
        Event::CarPlate { car: CarRef::Player { id, .. }, .. } | Event::CarDents { car: CarRef::Player { id, .. }, .. } => {
            if let Some(c) = n.view.player_car(*id) {
                side.host.borrow_mut().player_car(*id, Some(c));
            }
        }
        _ => {}
    }
    if let Event::NetDelete { net } = ev {
        // At once: in another routing bucket the same id can name another entity, in this very batch.
        n.unbind(*net);
        n.failed.remove(net);
    }
}

/// Other owners' writes, or the server's for an entity this player owns.
pub(crate) fn on_writes(side: &ClientSide, server_time_us: u64, writes: &[EntityWrite]) {
    let me = side.me.get();
    let n = &mut *side.net.borrow_mut();
    n.arrived.push(server_time_us);
    for w in writes.iter().filter(|w| w.is_sane()) {
        if !n.view.apply_write(server_time_us, w) {
            continue;
        }
        let mine = n.view.get(w.net).is_some_and(|e| Some(e.owner) == me);
        let Some(b) = n.bound.get_mut(&w.net) else { continue };
        b.placed = true;
        if mine {
            b.moved = Some(*w);
        } else if b.samples.back().is_none_or(|(t, _)| (server_time_us as i64) > *t) {
            b.samples.push_back((server_time_us as i64, motion_of(w)));
            if b.samples.len() > MAX_SAMPLES {
                b.samples.pop_front();
            }
        }
    }
}

/// The vehicles other players sit in, before every tick.
pub(crate) fn set_remote_vehicles(side: &ClientSide, all: Vec<RemoteVehicle>) {
    side.net.borrow_mut().remotes = all;
}

/// Known here and shown in this game.
pub(crate) fn counts(side: &ClientSide) -> (usize, usize) {
    let n = side.net.borrow();
    (n.view.len(), n.bound.len())
}

/// A script's `DeleteEntity` on a network entity: its owner asks the server. `None`: not a network entity;
/// `Some(false)`: another player's.
pub(crate) fn delete(side: &ClientSide, e: Entity) -> Option<bool> {
    let mut n = side.net.borrow_mut();
    let net = n.net_id(e)?;
    let mine = n.view.get(net).is_some_and(|v| Some(v.owner) == side.me.get());
    if mine {
        n.out.push(Event::NetDelete { net });
    }
    Some(mine)
}

/// Once a frame, before scripts run.
pub(crate) fn tick(side: &ClientSide, now_ms: u64) {
    step(side, now_ms);
    let n = &mut *side.net.borrow_mut();
    if n.told.len() != n.bound.len() || n.told.iter().zip(&n.bound).any(|((a, e), (b, x))| a != b || *e != x.entity) {
        n.told = n.bound.iter().map(|(net, b)| (*net, b.entity)).collect();
        side.host.borrow_mut().networked(&n.told);
    }
}

fn step(side: &ClientSide, now_ms: u64) {
    let dt_ms = {
        let mut n = side.net.borrow_mut();
        let dt = now_ms.saturating_sub(n.now_ms);
        n.now_ms = now_ms;
        n.clock(dt);
        // SixM v0.2 (protocol 38): this player's own car, whether there are network entities or not.
        let NetEntities { own_car, pace, out, .. } = &mut *n;
        out.extend(own_car.report(&**side.host.borrow(), pace, now_ms));
        if n.view.is_empty() && n.bound.is_empty() && n.doomed.is_empty() && n.requested.is_empty() {
            return;
        }
        dt
    };
    let Some(me) = side.me.get() else { return };
    let player = side.host.borrow().local_player();
    let riding = side.host.borrow().entity(LOCAL_PED).map_or(0, |i| i.vehicle);
    let driving = if player.and_then(|p| p.vehicle).is_some_and(|v| v.seat == 0) { riding } else { 0 };
    remove_doomed(side, riding);
    let off = [Feature::Entities, Feature::Models, Feature::Spawning].into_iter().find_map(|f| side.host.borrow().feature(f).err().map(|why| (f, why)));
    if let Some((f, why)) = off {
        side.net.borrow_mut().note(format!("this game can't show them ({}: {why})", f.name()));
        return;
    }
    scope(side, me, player.map(|p| p.pos), riding);
    drivers(side, driving);
    follow(side, me, driving, dt_ms);
    report(side, me, riding, driving);
}

fn remove_doomed(side: &ClientSide, riding: Entity) {
    let mut n = side.net.borrow_mut();
    let now = n.now_ms;
    let mut host = side.host.borrow_mut();
    let mut gone = 0;
    n.doomed.retain_mut(|d| {
        if gone >= REMOVES_PER_FRAME {
            return true;
        }
        if riding == d.entity && riding != 0 && now.saturating_sub(d.since_ms) < LEAVE_MS {
            if d.left_ms.is_none_or(|t| now.saturating_sub(t) >= LEAVE_AGAIN_MS) {
                let _ = host.eject(LOCAL_PED, d.entity);
                d.left_ms = Some(now);
            }
            return true;
        }
        let _ = host.delete_entity(d.entity);
        gone += 1;
        false
    });
}

/// Decides which entities have copies, and makes the missing ones.
fn scope(side: &ClientSide, me: u8, at: Option<[f64; 3]>, riding: Entity) {
    let now = side.net.borrow().now_ms;
    {
        // What the game lost comes back later.
        let mut n = side.net.borrow_mut();
        let (mut lost, mut stayed) = (Vec::new(), Vec::new());
        for (net, b) in &mut n.bound {
            if side.host.borrow().entity(b.entity).is_some() {
                b.seen_ms = Some(now);
                if now.saturating_sub(b.made_ms) >= LOST_MS {
                    stayed.push(*net);
                }
            } else if now.saturating_sub(b.seen_ms.unwrap_or(b.made_ms)) >= LOST_MS {
                lost.push(*net);
            }
        }
        for net in stayed {
            n.failed.remove(&net);
        }
        for net in lost {
            n.unbind(net);
            n.fail(net);
        }
    }
    // Dead or loading: everything stays, nothing is made.
    let Some(at) = at else { return };
    let mut near: Vec<(f64, NetId)> = {
        let n = side.net.borrow();
        let host = side.host.borrow();
        n.view
            .entities()
            .filter_map(|e| {
                let b = n.bound.get(&e.id);
                if b.is_some_and(|b| b.entity == riding) {
                    return Some((-1.0, e.id));
                }
                // This game knows best where its own entities are.
                let pos = b.filter(|_| e.owner == me).and_then(|b| host.motion(b.entity)).map_or(e.pos, |m| m.pos);
                let d = dist(pos, at);
                // Those already shown win a tie, so two at the limit don't swap places every frame.
                (d <= if b.is_some() { KEEP_M } else { SHOW_M }).then_some((if b.is_some() { d * 0.85 } else { d }, e.id))
            })
            .collect()
    };
    near.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    near.truncate(MAX_SHOWN);
    let wanted: BTreeSet<NetId> = near.iter().map(|(_, n)| *n).collect();
    let mut loading = BTreeSet::new();
    {
        let mut n = side.net.borrow_mut();
        let out: Vec<NetId> = n.bound.keys().filter(|b| !wanted.contains(b)).copied().collect();
        out.into_iter().for_each(|o| n.unbind(o));
    }
    let mut made = 0;
    for (_, net) in near {
        let e = {
            let n = side.net.borrow();
            if made >= MAKES_PER_FRAME || n.bound.len() + n.doomed.len() >= MAX_SHOWN {
                // Models that were asked for stay asked for while their entities wait.
                loading.extend(n.requested.keys().copied());
                break;
            }
            let waits = n.failed.get(&net).is_some_and(|f| now < f.1);
            match n.view.get(net) {
                Some(e) if !waits && !n.bound.contains_key(&net) && n.no_model.get(&e.model).is_none_or(|t| now >= *t) => e.clone(),
                _ => continue,
            }
        };
        match make(side, &e, now, &mut loading) {
            Ok(Some(entity)) => {
                made += 1;
                bind(side, me, &e, entity, now);
            }
            Ok(None) => {}
            Err(HostError::Unsupported(why) | HostError::Failed(why)) => {
                let mut n = side.net.borrow_mut();
                n.note(why);
                n.fail(net);
            }
        }
    }
    let done: Vec<u64> = side.net.borrow().requested.keys().filter(|m| !loading.contains(m)).copied().collect();
    for m in done {
        side.net.borrow_mut().requested.remove(&m);
        release(side, m);
    }
}

/// Makes a copy of `e`, or asks for its model first.
fn make(side: &ClientSide, e: &NetEntityView, now: u64, loading: &mut BTreeSet<u64>) -> Result<Option<Entity>, HostError> {
    let kind = match e.kind {
        net_kind::VEHICLE => EntityKind::Vehicle,
        net_kind::PED => EntityKind::Ped,
        _ => EntityKind::Object,
    };
    let mut host = side.host.borrow_mut();
    if kind == EntityKind::Object {
        host.feature(Feature::Objects).map_err(|why| HostError::Unsupported(format!("props are off ({why})")))?;
    }
    let info = match host.model(u64::from(e.model)) {
        // The game hasn't started far enough to say what models it has.
        Err(HostError::Failed(_)) => return Ok(None),
        m => m?,
    };
    let Some(info) = info.filter(|m| m.kind == kind) else {
        let mut n = side.net.borrow_mut();
        n.no_model.insert(e.model, now + RETRY_MS);
        n.note(format!("{:#x} is no {} of this game, so those with it aren't shown", e.model, format!("{kind:?}").to_lowercase()));
        return Ok(None);
    };
    if !info.loaded {
        let mut n = side.net.borrow_mut();
        match n.requested.get(&info.hash) {
            Some(since) if now.saturating_sub(*since) < LOAD_MS => {}
            Some(_) => {
                n.no_model.insert(e.model, now + RETRY_MS);
                n.note(format!("model {:#x} doesn't load", e.model));
                return Ok(None);
            }
            None if n.requested.len() >= MAX_LOADING => return Ok(None),
            None => {
                host.request_model(info.hash)?;
                n.requested.insert(info.hash, now);
            }
        }
        loading.insert(info.hash);
        return Ok(None);
    }
    let m = e.last.map_or(Motion::still(e.pos, 0.0), |(_, w)| motion_of(&w));
    let made = match kind {
        EntityKind::Vehicle => host.create_vehicle(info.hash, m.pos, m.heading()),
        EntityKind::Ped => host.create_ped(info.hash, m.pos, m.heading()),
        EntityKind::Object => host.create_object(info.hash, m.pos, m.heading()),
    }?;
    if e.last.is_some() {
        let _ = host.place(made, &m);
    }
    Ok(Some(made))
}

fn bind(side: &ClientSide, me: u8, e: &NetEntityView, entity: Entity, now: u64) {
    let mut n = side.net.borrow_mut();
    let samples = e.last.filter(|_| e.owner != me).map(|(t, w)| (t as i64, motion_of(&w))).into_iter().collect();
    n.bound.insert(
        e.id,
        Bound {
            entity,
            made_ms: now,
            seen_ms: None,
            samples,
            shown: None,
            moved: None,
            health: None,
            vehicle: None,
            vehicle_ms: 0,
            car: Track::default(),
            seat_until_ms: 0,
            mine: None,
            placed: e.last.is_some(),
        },
    );
    n.ids.insert(entity, e.id);
}

/// Which other players drive a network vehicle. Their own states move it then, more often than the owner's writes.
fn drivers(side: &ClientSide, driving: Entity) {
    let n = &mut *side.net.borrow_mut();
    let now = n.now_ms;
    let old = std::mem::take(&mut n.drivers);
    let mut taken: BTreeSet<NetId> = BTreeSet::new();
    let seated: BTreeSet<u8> = n.remotes.iter().filter(|r| r.seat == 0).map(|r| r.player).collect();
    n.not_theirs.retain(|p, _| seated.contains(p));
    let host = side.host.borrow();
    let mut found: Vec<(bool, f64, u8, NetId)> = Vec::new();
    for r in n.remotes.iter().filter(|r| r.seat == 0 && r.model != 0) {
        let had = old.get(&r.player);
        for (net, b) in &n.bound {
            let Some(e) = n.view.get(*net).filter(|e| e.kind == net_kind::VEHICLE && e.model == r.model) else { continue };
            let held = had.is_some_and(|h| h.0 == *net);
            if b.entity == driving && driving != 0 {
                continue; // this player is at its wheel
            }
            // Being near one doesn't make a player its driver for long: the server gives it to who drives it.
            if e.owner != r.player {
                if had.is_some_and(|h| held && now.saturating_sub(h.1) >= DRIVER_WAIT_MS) {
                    n.not_theirs.insert(r.player, *net);
                }
                // Nobody gets into one at speed: that is a car of the same model going past.
                if n.not_theirs.get(&r.player) == Some(net) || !held && speed(r.vel) > BOARD_SPEED {
                    continue;
                }
            }
            let near = |p: [f64; 3]| dist(p, r.pos);
            let d = host.motion(b.entity).map_or(f64::INFINITY, |m| near(m.pos)).min(near(e.pos));
            let reach = DRIVER_M + if e.owner == r.player { speed(r.vel) * DRIVER_LAG_S } else { 0.0 };
            if d <= if held { reach * 2.0 } else { reach } {
                found.push((e.owner != r.player, if held { 0.0 } else { d }, r.player, *net));
            }
        }
    }
    drop(host);
    found.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)).then(a.2.cmp(&b.2)));
    for (_, _, player, net) in found {
        if n.drivers.contains_key(&player) || !taken.insert(net) {
            continue;
        }
        let since = old.get(&player).filter(|h| h.0 == net).map_or(now, |h| h.1);
        n.drivers.insert(player, (net, since));
    }
    let list: Vec<(u8, Entity)> = n.drivers.iter().filter_map(|(p, (net, _))| Some((*p, n.bound.get(net)?.entity))).collect();
    side.host.borrow_mut().net_drivers(&list);
}

impl NetEntities {
    /// Keeps the difference between this clock and the server's: the smallest seen (the fastest relay), let go
    /// slowly so a clock that runs fast doesn't stay wrong.
    fn clock(&mut self, dt_ms: u64) {
        if let Some(o) = &mut self.offset_us {
            *o += dt_ms as i64;
        }
        for t in std::mem::take(&mut self.arrived) {
            let d = (self.now_ms * 1000) as i64 - t as i64;
            // A server that started over has another clock.
            if self.offset_us.is_none_or(|o| d < o || d - o > 5_000_000) {
                self.offset_us = Some(d);
            }
        }
    }
}

/// Moves the copies others own to where their owners have them.
fn follow(side: &ClientSide, me: u8, driving: Entity, dt_ms: u64) {
    let n = &mut *side.net.borrow_mut();
    let (now, dt_s) = (n.now_ms, dt_ms.clamp(1, 250) as f64 / 1000.0);
    let mut host = side.host.borrow_mut();
    let mut all = Vec::new();
    for (net, b) in &mut n.bound {
        let Some(e) = n.view.get(*net) else { continue };
        if b.entity == driving && driving != 0 {
            b.seat_until_ms = now + SEAT_MS;
        }
        if e.owner == me {
            b.shown = None;
            b.seat_until_ms = 0;
            continue;
        }
        b.mine = None;
        b.moved = None;
        // One someone drives is listed too: the game follows this while it can't show them at the wheel.
        if now < b.seat_until_ms {
            b.shown = None;
        } else if let Some(target) = n.offset_us.and_then(|o| sample(&b.samples, now as i64 * 1000 - o - DELAY_US)) {
            let from = b.shown.or_else(|| host.motion(b.entity));
            let m = from.map_or(target, |f| ease(f, target, dt_s));
            b.shown = Some(m);
            all.push((b.entity, m));
        }
        if let Some(h) = e.last.map(|(_, w)| w.health).filter(|h| *h != HEALTH_UNKNOWN && b.health != Some(*h)) {
            if host.entity(b.entity).is_some() {
                let _ = host.set_health(b.entity, i32::from(h));
                b.health = Some(h);
            }
        }
    }
    host.follow(&all);
    // What the owner, or a script, last said about each vehicle.
    for (net, b) in &mut n.bound {
        let Some((class, ext, _)) = n.view.get(*net).and_then(|e| e.vehicle) else { continue };
        if b.vehicle.is_some_and(|(c, x)| c == class && x == ext) || host.entity(b.entity).is_none() {
            continue;
        }
        b.vehicle = Some((class, ext));
        b.vehicle_ms = now;
        let _ = host.set_vehicle_state(b.entity, class, &ext);
    }
    // SixM v0.2 (protocol 38): and its damage, parts, plate and fuel.
    for (net, b) in &mut n.bound {
        let Some(e) = n.view.get(*net).filter(|e| !e.sheet.is_empty()) else { continue };
        if host.entity(b.entity).is_some() {
            b.car.follow(&mut **host, b.entity, &e.sheet, now);
        }
    }
}

/// Reports the entities this player owns.
fn report(side: &ClientSide, me: u8, riding: Entity, driving: Entity) {
    let n = &mut *side.net.borrow_mut();
    let now = n.now_ms;
    let mut host = side.host.borrow_mut();
    let mut due: Vec<(u64, EntityWrite)> = Vec::new();
    for (net, b) in &mut n.bound {
        let Some(e) = n.view.get(*net).filter(|e| e.owner == me) else { continue };
        let (epoch, known) = (e.epoch, e.vehicle);
        if b.mine.as_ref().is_none_or(|m| m.epoch != epoch) {
            let inherited = b.mine.is_some() || !b.samples.is_empty();
            b.samples.clear();
            b.mine = Some(Mine { epoch, since_ms: now, inherited, last: None, sent_ms: 0, repeats: 0, moved: None });
        }
        let mine = b.mine.as_mut().expect("just set");
        let Some(mut m) = host.motion(b.entity) else { continue };
        if let Some(w) = b.moved.take() {
            let to = motion_of(&w);
            let stale = mine.inherited
                && now.saturating_sub(mine.since_ms) < TAKEOVER_MS
                && dist(m.pos, to.pos) <= TAKEOVER_M + speed(m.vel)
                && angle(m.rot, to.rot) < 30.0;
            let again = mine.moved.is_some_and(|(p, t)| p.pos == to.pos && p.rot == to.rot && now.saturating_sub(t) < REPEATED_MOVE_MS);
            if !stale && !again {
                let to = Motion { vel: [0.0; 3], ..to };
                if host.place(b.entity, &to).is_ok() {
                    mine.moved = Some((to, now));
                    mine.last = None;
                    m = to;
                }
            }
        }
        if !b.placed && now.saturating_sub(b.made_ms) < FIRST_PLACE_MS {
            continue;
        }
        if !m.pos.iter().all(|c| c.is_finite()) || !m.vel.iter().chain(&m.rot).all(|c| c.is_finite()) {
            continue;
        }
        let health = host.entity(b.entity).map_or(HEALTH_UNKNOWN, |i| i.health.clamp(0, i32::from(HEALTH_UNKNOWN) - 1) as u16);
        let w = EntityWrite { net: *net, epoch, pos: m.pos, rot: m.rot, vel: m.vel, health };
        let passed = now.saturating_sub(mine.sent_ms);
        let changed = mine.last.is_none_or(|l| {
            dist(l.pos, w.pos) > 0.05 || angle(l.rot, w.rot) > 1.0 || speed(std::array::from_fn(|i| l.vel[i] - w.vel[i])) > 0.2 || l.health != w.health
        });
        let every = if b.entity == riding && riding != 0 { RIDE_MS } else { MOVE_MS };
        let send = mine.last.is_none() || changed && passed >= every || mine.repeats > 0 && passed >= REPEAT_MS || passed >= REST_MS;
        if send {
            mine.repeats = if changed { REPEATS } else { mine.repeats.saturating_sub(1) };
            // The one being driven first, then whichever waited longest.
            due.push((if b.entity == driving && driving != 0 { 0 } else { mine.sent_ms.max(1) }, w));
        }
        // Its class, engine, lights and the rest.
        if e.kind == net_kind::VEHICLE && now.saturating_sub(b.vehicle_ms) >= if b.vehicle.is_some() { APPLIED_MS } else { VEHICLE_MS } {
            let Ok((class, ext)) = host.vehicle_class_state(b.entity) else { continue };
            // A trailer has no class of its own in the game.
            let class = if class == veh_class::UNKNOWN { known.map_or(class, |k| k.0) } else { class };
            if known.is_none_or(|(c, x, _)| c != class || x.differs(&ext)) {
                let engine = known.map_or(NetId::NONE, |k| k.2);
                n.out.push(Event::NetVehicle { net: *net, epoch, class, ext, engine });
                b.vehicle = Some((class, ext));
                b.vehicle_ms = now.saturating_sub(APPLIED_MS - VEHICLE_MS);
            }
        }
    }
    // SixM v0.2 (protocol 38): what became of its damage, parts, plate and fuel.
    for (net, b) in n.bound.iter_mut().filter(|(_, b)| b.mine.is_some() && now.saturating_sub(b.made_ms) >= APPLIED_MS) {
        let Some(e) = n.view.get(*net).filter(|e| e.kind == net_kind::VEHICLE && e.owner == me) else { continue };
        let (mut said, about) = (e.sheet.clone(), (*net, e.epoch, e.rev));
        let evs = b.car.report(&mut **host, b.entity, &mut said, about, &mut n.pace, now);
        if !evs.is_empty() {
            n.out.extend(evs);
            n.view.own_sheet(*net, said);
        }
    }
    // Noted in the view too, for when someone else takes over or the entity goes out of range.
    for (net, b) in &n.bound {
        if let Some((class, ext)) = b.vehicle.filter(|_| b.mine.is_some()) {
            n.view.own_vehicle(*net, class, ext);
        }
    }
    due.sort_by_key(|(at, _)| *at);
    for (_, w) in due.into_iter().take(WRITES_PER_FRAME) {
        if let Some(m) = n.bound.get_mut(&w.net).and_then(|b| b.mine.as_mut()) {
            m.last = Some(w);
            m.sent_ms = now;
        }
        n.view.apply_own(&w);
        n.writes.push(w);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_owners_path_is_followed_between_writes_and_a_little_past_the_last() {
        let at = |x: f64| Motion { pos: [x, 0.0, 0.0], rot: [0.0, 0.0, 0.0, 1.0], vel: [10.0, 0.0, 0.0] };
        let s: VecDeque<_> = [(100_000, at(1.0)), (200_000, at(2.0))].into();
        assert_eq!(sample(&s, 0).unwrap().pos[0], 1.0);
        assert_eq!(sample(&s, 150_000).unwrap().pos[0], 1.5);
        assert_eq!(sample(&s, 300_000).unwrap().pos[0], 3.0);
        assert_eq!(sample(&s, 9_000_000).unwrap().pos[0], 4.5, "and no further");
        assert!(sample(&VecDeque::new(), 0).is_none());
    }

    #[test]
    fn a_copy_eases_in_when_near_and_jumps_when_far() {
        let still = |x: f64| Motion::still([x, 0.0, 0.0], 0.0);
        let mut m = still(0.0);
        let first = ease(m, still(5.0), 0.05).pos[0];
        assert!(first > 0.5 && first < 4.0, "{first}");
        for _ in 0..40 {
            m = ease(m, still(5.0), 0.05);
        }
        assert_eq!(m.pos[0], 5.0);
        assert_eq!(ease(m, still(500.0), 0.05).pos[0], 500.0);
    }

    #[test]
    fn rotations_turn_the_short_way() {
        let (a, b) = (Motion::still([0.0; 3], 350.0).rot, Motion::still([0.0; 3], 10.0).rot);
        let half = Motion { rot: turn(a, b, 0.5), ..Default::default() }.heading();
        assert!(!(0.5..=359.5).contains(&half), "{half}");
        assert!((angle(a, b) - 20.0).abs() < 0.1);
        let junk = EntityWrite { rot: [0.0; 4], ..Default::default() };
        assert_eq!(motion_of(&junk).rot, [0.0, 0.0, 0.0, 1.0]);
    }
}
