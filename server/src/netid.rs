//! SixM v0.2: the server's registry of network entities (docs/protocol.md "Network entities").
//!
//! The server issues every [`NetId`]: a slot index and that slot's lifetime generation. Clients bind ids to
//! their own local handles; no local handle is ever trusted on the wire. Each entity has one owner (a player
//! id, or 0 = the server, nobody yet) and an ownership `epoch` that rises with every owner change. Only the
//! current owner may write, and only under the current epoch: a write from a previous owner, a write that
//! was delayed past a migration, and a write for an id whose slot was freed (and maybe reused) are refused
//! and counted.
//!
//! Behaviour follows FiveM's public documentation of OneSync network ids, entity ownership and orphan
//! modes, not its source. Freed slots cool down for [`REUSE_DELAY_US`] before reuse, and their generation
//! rises on every free, so a stale id stays recognisable for 65535 lifetimes of its slot.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};

use revived_net::proto::{in_world, net_kind, net_refuse, veh_class, EntityWrite, NetId, VehicleExt, HEALTH_UNKNOWN, MAX_NET_ENTITIES, MAX_TRAIN_CARRIAGES};

/// Most entities one player may own at once (creations past this are refused; migrations still land).
pub const MAX_PER_OWNER: usize = 256;
/// A freed slot is not handed out again for this long, so late packets about its last entity drain first.
pub const REUSE_DELAY_US: u64 = 5_000_000;

/// SixM v0.2: a move by the server is repeated to the entity's owner this often until the owner's writes show it,
/// for at most [`MOVE_FOR_US`]: entity writes can get lost, and an owner that missed it would write the old place back.
const MOVE_EVERY_US: u64 = 300_000;
const MOVE_FOR_US: u64 = 2_000_000;
/// An owner's write shows a move when it is this near to it (plus what it may have covered since) and turned
/// about the same way.
const MOVE_NEAR_M: f64 = 5.0;
const MOVE_TURN: f32 = 0.5;

/// An entity not written for this long is at rest, for [`Registry::refresh`].
const REFRESH_AFTER_US: u64 = 1_000_000;

/// What happens to an entity when its owner leaves (FiveM's documented orphan modes, adapted).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Orphan {
    /// Moves to the nearest remaining player; deleted when nobody is left. Client-created entities.
    #[default]
    Migrate,
    /// Deleted with its owner.
    DeleteWithOwner,
    /// Moves to the nearest remaining player; with nobody left the server keeps it unowned and hands it to
    /// the next player that joins. Server-created entities.
    Keep,
}

#[derive(Clone, Debug, PartialEq)]
pub struct NetEntity {
    pub id: NetId,
    // Server-only logical identity. Unlike the network ID, it follows a routing bucket move.
    pub(crate) identity: u64,
    pub kind: u8,
    pub model: u32,
    /// Player id, or 0: the server holds it and nobody may write.
    pub owner: u8,
    pub epoch: u16,
    pub orphan: Orphan,
    /// Newest accepted write, if any, and the server time it arrived.
    pub state: Option<(u64, EntityWrite)>,
    /// Where it was created, or where its newest write put it.
    pub pos: [f64; 3],
    /// SixM v0.2 (protocol 11): a vehicle's class and boat, aircraft or train state, once its owner or a
    /// script said.
    pub vehicle: Option<VehicleInfo>,
    /// SixM v0.2 (protocol 38): a vehicle's locks, damage, parts, plate, dents and fuel, once someone said (cars.rs).
    pub(crate) car: Option<Box<crate::cars::Car>>,
    /// SixM v0.2 (protocol 25): its owner got it by flying it ([`Registry::set_pilot`]).
    pub(crate) flown: bool,
    /// SixM v0.2: `state` is the server's own ([`Registry::server_move`]): its owner hasn't written since.
    pub(crate) placed: bool,
}

/// SixM v0.2: a move by the server its owner hasn't shown yet.
struct PendingMove {
    to: EntityWrite,
    since_us: u64,
    next_us: u64,
}

impl PendingMove {
    fn shown_by(&self, w: &EntityWrite, now_us: u64) -> bool {
        let v = w.vel.iter().map(|c| f64::from(*c).powi(2)).sum::<f64>().sqrt();
        let reach = MOVE_NEAR_M + v * now_us.saturating_sub(self.since_us) as f64 / 1e6;
        let turned = (quat_yaw(w.rot) - quat_yaw(self.to.rot) + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI;
        dist2(w.pos, self.to.pos) <= reach * reach && turned.abs() <= MOVE_TURN
    }
}

/// SixM v0.2 (protocol 11): what [`revived_net::proto::Event::NetVehicle`] carries for one vehicle.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VehicleInfo {
    /// [`veh_class`].
    pub class: u8,
    pub ext: VehicleExt,
    /// The engine of the train this carriage belongs to; `NetId::NONE` otherwise.
    pub engine: NetId,
}

impl NetEntity {
    pub fn pos_f32(&self) -> [f32; 3] {
        self.pos.map(|c| c as f32)
    }
}

/// Why a write was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteReject {
    /// No live entity in that slot (deleted, never created, or out of range).
    Unknown,
    /// The slot holds a newer entity than the id names (the id was freed and its slot reused or cooling).
    StaleGeneration,
    /// The sender doesn't own it.
    NotOwner,
    /// The sender owns it, but the write carries an earlier epoch (sent before a migration away and back).
    StaleEpoch,
    /// Not finite, or far past any map or speed.
    BadValue,
    /// SixM v0.2: the server moved the entity, and this was sent before its owner heard.
    BeforeMove,
}

/// A change every player in the world must hear about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    Owner { net: NetId, owner: u8, epoch: u16 },
    Deleted { net: NetId },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NetStats {
    pub created: u64,
    pub create_refused: u64,
    pub deleted: u64,
    pub migrations: u64,
    pub writes_accepted: u64,
    pub writes_unknown: u64,
    pub writes_stale_generation: u64,
    pub writes_not_owner: u64,
    pub writes_stale_epoch: u64,
    pub writes_bad: u64,
    pub writes_before_move: u64,
    /// SixM v0.2 (protocol 11): vehicle state accepted, refused, and train links dropped as invalid.
    pub vehicle_accepted: u64,
    pub vehicle_refused: u64,
    pub train_links_dropped: u64,
    /// SixM v0.2 (protocol 38): owners' reports of their cars.
    pub car_accepted: u64,
    pub car_refused: u64,
}

#[derive(Default)]
pub struct Registry {
    /// Generation of each slot (index - 1). A live slot's generation is its entity's; a free one's is the
    /// next entity's.
    gens: Vec<u16>,
    live: BTreeMap<u16, NetEntity>,
    /// Freed slots and when they were freed, oldest first.
    free: VecDeque<(u16, u64)>,
    /// Entities with a write not yet relayed.
    dirty: BTreeSet<NetId>,
    /// SixM v0.4: of those, the ones the server itself moved (relayed to their owner too).
    moved: BTreeSet<NetId>,
    /// SixM v0.2: moves by the server to repeat until their owners' writes show them.
    moves: BTreeMap<NetId, PendingMove>,
    /// SixM v0.2 (protocol 11): vehicles whose class state changed since the last relay, and who not to send it
    /// to (its owner; 0 when a script set it, so the owner hears it too).
    vehicle_dirty: BTreeMap<NetId, u8>,
    /// SixM v0.2 (protocol 38): what of cars wasn't told yet (cars.rs).
    pub(crate) car_news: BTreeMap<NetId, crate::cars::News>,
    pub stats: NetStats,
}

fn next_nonzero(v: u16) -> u16 {
    match v.wrapping_add(1) {
        0 => 1,
        n => n,
    }
}

/// SixM v0.4: a rotation of `yaw` radians about +z, as an (x, y, z, w) quaternion.
pub fn yaw_quat(yaw: f32) -> [f32; 4] {
    let h = yaw * 0.5;
    [0.0, 0.0, h.sin(), h.cos()]
}

/// SixM v0.4: the yaw (radians, -pi..pi, 0 = +y, counter-clockwise) of an (x, y, z, w) quaternion.
pub fn quat_yaw(q: [f32; 4]) -> f32 {
    let [x, y, z, w] = q;
    (2.0 * (w * z + x * y)).atan2(1.0 - 2.0 * (y * y + z * z))
}

impl NetEntity {
    /// SixM v0.4: its heading in degrees (0..360) from its newest write, 0 before any.
    pub fn heading_degrees(&self) -> f32 {
        self.state.map_or(0.0, |(_, w)| quat_yaw(w.rot).to_degrees().rem_euclid(360.0))
    }
}

fn dist2(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]) * (a[i] - b[i])).sum()
}

impl Registry {
    pub fn len(&self) -> usize {
        self.live.len()
    }

    pub fn is_empty(&self) -> bool {
        self.live.is_empty()
    }

    pub fn get(&self, net: NetId) -> Option<&NetEntity> {
        self.live.get(&net.index).filter(|e| e.id == net)
    }

    /// SixM v0.2 (protocol 38): what is held of vehicle `net`, made if there was nothing.
    pub(crate) fn car_mut(&mut self, net: NetId) -> Option<&mut crate::cars::Car> {
        let e = self.live.get_mut(&net.index).filter(|e| e.id == net && e.kind == net_kind::VEHICLE)?;
        Some(e.car.get_or_insert_default())
    }

    pub(crate) fn inherit_identity(&mut self, net: NetId, identity: u64) {
        let e = self.live.get_mut(&net.index).filter(|e| e.id == net).expect("freshly created entity");
        e.identity = identity;
    }

    pub fn entities(&self) -> impl Iterator<Item = &NetEntity> {
        self.live.values()
    }

    /// How many entities `owner` has that a player's game networked, not the server.
    fn networked_by(&self, owner: u8) -> usize {
        self.live.values().filter(|e| e.owner == owner && e.orphan != Orphan::Keep).count()
    }

    fn alloc(&mut self, now_us: u64) -> Option<u16> {
        if let Some(&(index, freed)) = self.free.front() {
            if now_us.saturating_sub(freed) >= REUSE_DELAY_US {
                self.free.pop_front();
                return Some(index);
            }
        }
        if self.gens.len() < MAX_NET_ENTITIES {
            self.gens.push(1);
            return Some(self.gens.len() as u16);
        }
        None
    }

    /// Creates an entity owned by `owner` (0 = the server). Errors with a [`net_refuse`] code.
    pub fn create(&mut self, owner: u8, kind: u8, model: u32, pos: [f64; 3], orphan: Orphan, now_us: u64) -> Result<NetId, u8> {
        let refused = |s: &mut Self, why| {
            s.stats.create_refused += 1;
            Err(why)
        };
        if !(1..=net_kind::MAX).contains(&kind) || !in_world(pos) {
            return refused(self, net_refuse::BAD_VALUE);
        }
        // What the server makes has its owner chosen for it: only what players network counts.
        if owner != 0 && orphan != Orphan::Keep && self.networked_by(owner) >= MAX_PER_OWNER {
            return refused(self, net_refuse::OWNER_LIMIT);
        }
        // Shared across routing registries; never wrap back to a stale server-side binding.
        static NEXT_IDENTITY: AtomicU64 = AtomicU64::new(1);
        let mut identity = NEXT_IDENTITY.load(Ordering::Relaxed);
        loop {
            let Some(next) = identity.checked_add(1) else {
                return refused(self, net_refuse::WORLD_FULL);
            };
            match NEXT_IDENTITY.compare_exchange_weak(identity, next, Ordering::Relaxed, Ordering::Relaxed) {
                Ok(_) => break,
                Err(found) => identity = found,
            }
        }
        let Some(index) = self.alloc(now_us) else { return refused(self, net_refuse::WORLD_FULL) };
        let id = NetId { index, gen: self.gens[index as usize - 1] };
        self.live.insert(index, NetEntity { id, identity, kind, model, owner, epoch: 1, orphan, state: None, pos, vehicle: None, car: None, flown: false, placed: false });
        self.stats.created += 1;
        Ok(id)
    }

    /// Checks and applies an owner write from player `from`.
    pub fn write(&mut self, from: u8, w: &EntityWrite, now_us: u64) -> Result<(), WriteReject> {
        let r = self.check_write(from, w).and_then(|()| match self.moves.get(&w.net) {
            Some(m) if now_us.saturating_sub(m.since_us) < MOVE_FOR_US && !m.shown_by(w, now_us) => Err(WriteReject::BeforeMove),
            _ => Ok(()),
        });
        let s = &mut self.stats;
        match r {
            Ok(()) => s.writes_accepted += 1,
            Err(WriteReject::Unknown) => s.writes_unknown += 1,
            Err(WriteReject::StaleGeneration) => s.writes_stale_generation += 1,
            Err(WriteReject::NotOwner) => s.writes_not_owner += 1,
            Err(WriteReject::StaleEpoch) => s.writes_stale_epoch += 1,
            Err(WriteReject::BadValue) => s.writes_bad += 1,
            Err(WriteReject::BeforeMove) => s.writes_before_move += 1,
        }
        r?;
        self.moves.remove(&w.net);
        let e = self.live.get_mut(&w.net.index).expect("checked");
        e.pos = w.pos;
        e.placed = false;
        if e.state.is_none_or(|(t, _)| now_us >= t) {
            e.state = Some((now_us, *w));
        }
        self.dirty.insert(w.net);
        Ok(())
    }

    fn check_write(&self, from: u8, w: &EntityWrite) -> Result<(), WriteReject> {
        let e = self.live.get(&w.net.index).ok_or(WriteReject::Unknown)?;
        if e.id.gen != w.net.gen {
            return Err(WriteReject::StaleGeneration);
        }
        if from == 0 || e.owner != from {
            return Err(WriteReject::NotOwner);
        }
        if w.epoch != e.epoch {
            return Err(WriteReject::StaleEpoch);
        }
        if !w.is_sane() {
            return Err(WriteReject::BadValue);
        }
        Ok(())
    }

    /// Deletes `net` for player `from` (its owner) or the server (`from` 0). Frees the slot. Flying the server's own
    /// aircraft doesn't make it the pilot's to delete.
    pub fn delete(&mut self, from: u8, net: NetId, now_us: u64) -> Option<Change> {
        let e = self.get(net)?;
        if from != 0 && (e.owner != from || e.flown && e.orphan == Orphan::Keep) {
            return None;
        }
        self.free_slot(net, now_us);
        Some(Change::Deleted { net })
    }

    fn free_slot(&mut self, net: NetId, now_us: u64) {
        self.live.remove(&net.index);
        let g = &mut self.gens[net.index as usize - 1];
        *g = next_nonzero(*g);
        self.free.push_back((net.index, now_us));
        self.dirty.remove(&net);
        self.moved.remove(&net);
        self.moves.remove(&net);
        self.vehicle_dirty.remove(&net);
        self.car_news.remove(&net);
        // SixM v0.2 (protocol 11): carriages of a deleted engine are no longer part of a train.
        for e in self.live.values_mut() {
            if let Some(v) = e.vehicle.as_mut().filter(|v| v.engine == net) {
                v.engine = NetId::NONE;
            }
        }
        self.stats.deleted += 1;
    }

    /// Gives `net` to `owner` (0 = the server) under a new epoch, as the server's own decision (FiveM's
    /// documented server-side owner change). `None` for a stale id or no change.
    pub fn set_owner(&mut self, net: NetId, owner: u8) -> Option<Change> {
        let e = self.live.get_mut(&net.index).filter(|e| e.id == net)?;
        if e.owner == owner {
            return None;
        }
        let former = std::mem::replace(&mut e.owner, owner);
        e.flown = false;
        e.epoch = next_nonzero(e.epoch);
        // The next owner may not have heard the server's last move: it does now, and until it shows it.
        if owner == 0 {
            self.moves.remove(&net);
        } else if let Some(m) = self.moves.get_mut(&net) {
            m.to.epoch = e.epoch;
            m.next_us = 0;
        }
        self.stats.migrations += 1;
        let epoch = e.epoch;
        self.car_new_owner(net, former);
        Some(Change::Owner { net, owner, epoch })
    }

    /// SixM v0.2 (protocol 25): [`Registry::set_owner`] for a player who took the pilot's seat of `net`.
    pub fn set_pilot(&mut self, net: NetId, pilot: u8) -> Option<Change> {
        let change = self.set_owner(net, pilot)?;
        // They sit in it, so it is where the server put it.
        self.moves.remove(&net);
        let e = self.live.get_mut(&net.index).expect("changed above");
        e.flown = e.vehicle.is_some_and(|v| veh_class::is_aircraft(v.class));
        Some(change)
    }

    /// SixM v0.4: changes what happens to `net` when its owner leaves.
    pub fn set_orphan(&mut self, net: NetId, orphan: Orphan) {
        if let Some(e) = self.live.get_mut(&net.index).filter(|e| e.id == net) {
            e.orphan = orphan;
        }
    }

    /// Player `id` left: its entities move to the nearest remaining player in `players` (id, place; the
    /// lowest id when nobody has a place), or are deleted or kept by their [`Orphan`] mode.
    pub fn player_left(&mut self, id: u8, players: &[(u8, Option<[f64; 3]>)], now_us: u64) -> Vec<Change> {
        let owned: Vec<(NetId, [f64; 3], Orphan)> = self.live.values().filter(|e| e.owner == id).map(|e| (e.id, e.pos, e.orphan)).collect();
        let others: Vec<_> = players.iter().filter(|(p, _)| *p != id && *p != 0).collect();
        let mut changes = Vec::new();
        for (net, pos, orphan) in owned {
            let heir = others
                .iter()
                .min_by(|a, b| {
                    let d = |p: &Option<[f64; 3]>| p.map_or(f64::INFINITY, |p| dist2(p, pos));
                    d(&a.1).total_cmp(&d(&b.1)).then(a.0.cmp(&b.0))
                })
                .map(|(p, _)| *p);
            match (orphan, heir) {
                (Orphan::DeleteWithOwner, _) | (Orphan::Migrate, None) => {
                    self.free_slot(net, now_us);
                    changes.push(Change::Deleted { net });
                }
                (_, Some(h)) => changes.extend(self.set_owner(net, h)),
                (Orphan::Keep, None) => changes.extend(self.set_owner(net, 0)),
            }
        }
        changes
    }

    /// A player joined: unowned entities kept by the server go to it.
    pub fn adopt_orphans(&mut self, id: u8) -> Vec<Change> {
        let orphans: Vec<NetId> = self.live.values().filter(|e| e.owner == 0).map(|e| e.id).collect();
        orphans.into_iter().filter_map(|n| self.set_owner(n, id)).collect()
    }

    /// SixM v0.4: the server places `net` (`SetEntityCoords`, `SetEntityHeading`, a script's create):
    /// a write under the current epoch, relayed to everyone, its owner included, which FiveM's docs
    /// describe as the server asking the owner to move it. `heading` in radians (0 = +y,
    /// counter-clockwise). False for a stale id or a value that isn't finite.
    pub fn server_move(&mut self, net: NetId, pos: Option<[f64; 3]>, heading: Option<f32>, now_us: u64) -> bool {
        let Some(e) = self.live.get_mut(&net.index).filter(|e| e.id == net) else { return false };
        let mut w = e.state.map_or(EntityWrite { net, rot: [0.0, 0.0, 0.0, 1.0], health: HEALTH_UNKNOWN, ..Default::default() }, |(_, w)| w);
        w.epoch = e.epoch;
        w.pos = pos.unwrap_or(e.pos);
        if let Some(h) = heading {
            w.rot = yaw_quat(h);
        }
        if !w.is_sane() {
            return false;
        }
        e.pos = w.pos;
        w.vel = [0.0; 3];
        e.state = Some((now_us, w));
        e.placed = true;
        if e.owner != 0 {
            self.moves.insert(net, PendingMove { to: w, since_us: now_us, next_us: now_us + MOVE_EVERY_US });
        }
        self.dirty.insert(net);
        self.moved.insert(net);
        true
    }

    /// SixM v0.2: moves due to be repeated, by owner, at most `most` for each; the rest are due next time.
    pub fn repeat_moves(&mut self, now_us: u64, most: usize) -> BTreeMap<u8, Vec<EntityWrite>> {
        self.moves.retain(|_, m| now_us.saturating_sub(m.since_us) < MOVE_FOR_US);
        let mut out: BTreeMap<u8, Vec<EntityWrite>> = BTreeMap::new();
        for (net, m) in self.moves.iter_mut().filter(|(_, m)| now_us >= m.next_us) {
            let Some(e) = self.live.get(&net.index).filter(|e| e.id == *net) else { continue };
            let theirs = out.entry(e.owner).or_default();
            if theirs.len() < most {
                m.next_us = now_us + MOVE_EVERY_US;
                theirs.push(m.to);
            }
        }
        out
    }

    /// SixM: where `net` is, as `player` is to hear it. `None` when it says so itself, or nothing is known.
    pub fn place_for(&self, player: u8, net: NetId) -> Option<EntityWrite> {
        let e = self.get(net)?;
        let (_, w) = e.state?;
        (e.owner != player || e.placed || w.epoch != e.epoch).then_some(EntityWrite { epoch: e.epoch, vel: [0.0; 3], ..w })
    }

    /// SixM v0.2: up to `most` entities at rest after slot `after`, for `player` to hear of again: a write can get
    /// lost, and a joiner never got the last one (its spawn names no heading). Returns the writes and the slot to go on after.
    pub fn refresh(&self, player: u8, after: u16, most: usize, now_us: u64, tell: impl Fn(NetId) -> bool) -> (Vec<EntityWrite>, u16) {
        let mut out = Vec::new();
        for (index, e) in self.live.range(after.saturating_add(1)..) {
            let Some((at, w)) = e.state else { continue };
            // Its owner knows better, unless it has never written.
            let news = e.owner != player || e.placed || w.epoch != e.epoch;
            if news && now_us.saturating_sub(at) >= REFRESH_AFTER_US && tell(e.id) {
                out.push(EntityWrite { epoch: e.epoch, vel: [0.0; 3], ..w });
                if out.len() >= most {
                    return (out, *index);
                }
            }
        }
        (out, 0)
    }

    /// SixM v0.2 (protocol 11): vehicle `net`'s class and boat, aircraft or train state, from its owner `from`
    /// under `epoch`, or from the server (`from` 0, any epoch: a script). A train link to something that isn't a
    /// live vehicle of this world (or to itself) is dropped, not refused, so the rest of the state still lands.
    pub fn set_vehicle(&mut self, from: u8, net: NetId, epoch: u16, info: VehicleInfo) -> Result<(), WriteReject> {
        let r = self.check_vehicle(from, net, epoch, &info);
        if r.is_err() {
            self.stats.vehicle_refused += 1;
        }
        r?;
        let mut info = info;
        if !info.engine.is_none() {
            let ok = info.engine != net
                && self.get(info.engine).is_some_and(|e| {
                    e.kind == net_kind::VEHICLE && e.vehicle.is_none_or(|v| v.class == veh_class::UNKNOWN || veh_class::is_train(v.class))
                });
            if !ok {
                info.engine = NetId::NONE;
                self.stats.train_links_dropped += 1;
            }
        }
        let e = self.live.get_mut(&net.index).expect("checked");
        // A script that names only the class keeps the state the owner reported.
        if e.vehicle == Some(info) {
            return Ok(());
        }
        e.vehicle = Some(info);
        self.stats.vehicle_accepted += 1;
        let skip = if from == 0 { 0 } else { e.owner };
        // A script's change reaches the owner even if the owner changes it again before the relay.
        let slot = self.vehicle_dirty.entry(net).or_insert(skip);
        if skip == 0 {
            *slot = 0;
        }
        Ok(())
    }

    fn check_vehicle(&self, from: u8, net: NetId, epoch: u16, info: &VehicleInfo) -> Result<(), WriteReject> {
        let e = self.live.get(&net.index).ok_or(WriteReject::Unknown)?;
        if e.id.gen != net.gen {
            return Err(WriteReject::StaleGeneration);
        }
        if e.kind != net_kind::VEHICLE || !info.ext.is_valid() || (info.ext.carriage != 0xff && info.ext.carriage >= MAX_TRAIN_CARRIAGES) {
            return Err(WriteReject::BadValue);
        }
        if from != 0 {
            if e.owner != from {
                return Err(WriteReject::NotOwner);
            }
            if epoch != e.epoch {
                return Err(WriteReject::StaleEpoch);
            }
        }
        Ok(())
    }

    /// SixM v0.2 (protocol 11): vehicle state changed since the last call, for the relay: (who not to send it to,
    /// entity, its newest state).
    pub fn take_vehicle_dirty(&mut self) -> Vec<(u8, NetId, u16, VehicleInfo)> {
        std::mem::take(&mut self.vehicle_dirty)
            .into_iter()
            .filter_map(|(n, skip)| self.get(n).and_then(|e| e.vehicle.map(|v| (skip, n, e.epoch, v))))
            .collect()
    }

    /// Accepted writes since the last call, newest state of each, for the relay: (who not to send it to
    /// (its owner; 0 for a move by the server), write).
    pub fn take_dirty(&mut self) -> Vec<(u8, EntityWrite)> {
        let dirty = std::mem::take(&mut self.dirty);
        let moved = std::mem::take(&mut self.moved);
        dirty
            .into_iter()
            .filter_map(|n| self.get(n).and_then(|e| e.state.map(|(_, w)| (if moved.contains(&n) { 0 } else { e.owner }, w))))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use revived_net::proto::net_kind::VEHICLE;

    fn w(net: NetId, epoch: u16, x: f64) -> EntityWrite {
        EntityWrite { net, epoch, pos: [x, 0.0, 0.0], rot: [0.0, 0.0, 0.0, 1.0], ..Default::default() }
    }

    #[test]
    fn owner_writes_and_others_cannot() {
        let mut r = Registry::default();
        let a = r.create(1, VEHICLE, 7, [0.0; 3], Orphan::Migrate, 0).unwrap();
        assert_eq!(a, NetId { index: 1, gen: 1 });
        assert_eq!(r.write(1, &w(a, 1, 5.0), 10), Ok(()));
        assert_eq!(r.write(2, &w(a, 1, 6.0), 11), Err(WriteReject::NotOwner));
        assert_eq!(r.write(0, &w(a, 1, 6.0), 11), Err(WriteReject::NotOwner));
        assert_eq!(r.write(1, &w(a, 2, 6.0), 11), Err(WriteReject::StaleEpoch));
        assert_eq!(r.write(1, &w(a, 1, f64::NAN), 11), Err(WriteReject::BadValue));
        assert_eq!(r.get(a).unwrap().pos, [5.0, 0.0, 0.0]);
        assert_eq!(r.take_dirty(), vec![(1, w(a, 1, 5.0))]);
        assert!(r.take_dirty().is_empty());
    }

    #[test]
    fn a_reused_id_refuses_writes_meant_for_its_previous_entity() {
        let mut r = Registry::default();
        let a = r.create(1, VEHICLE, 7, [0.0; 3], Orphan::Migrate, 0).unwrap();
        assert_eq!(r.delete(1, a, 1_000), Some(Change::Deleted { net: a }));
        assert_eq!(r.write(1, &w(a, 1, 1.0), 1_001), Err(WriteReject::Unknown));
        // The slot cools down first: the next entity gets a new slot.
        let b = r.create(1, VEHICLE, 7, [0.0; 3], Orphan::Migrate, 2_000).unwrap();
        assert_eq!(b, NetId { index: 2, gen: 1 });
        // After the delay the slot comes back under a new generation.
        let c = r.create(2, VEHICLE, 7, [0.0; 3], Orphan::Migrate, 1_000 + REUSE_DELAY_US).unwrap();
        assert_eq!(c, NetId { index: 1, gen: 2 });
        // The delayed write for the first entity, even from the new entity's owner, is refused.
        assert_eq!(r.write(1, &w(a, 1, 1.0), 1_000 + REUSE_DELAY_US), Err(WriteReject::StaleGeneration));
        assert_eq!(r.write(2, &w(a, 1, 1.0), 1_000 + REUSE_DELAY_US), Err(WriteReject::StaleGeneration));
        assert_eq!(r.write(2, &w(c, 1, 1.0), 1_000 + REUSE_DELAY_US), Ok(()));
        assert_eq!(r.delete(1, a, 0), None, "a stale id deletes nothing");
        assert!(r.get(c).is_some());
        assert_eq!((r.stats.writes_unknown, r.stats.writes_stale_generation), (1, 2));
    }

    #[test]
    fn generations_wrap_without_zero() {
        assert_eq!(next_nonzero(u16::MAX), 1);
        let mut r = Registry::default();
        let mut t = 0;
        let mut last = NetId::NONE;
        for _ in 0..3 {
            last = r.create(1, VEHICLE, 7, [0.0; 3], Orphan::Migrate, t).unwrap();
            r.delete(1, last, t);
            t += REUSE_DELAY_US;
        }
        assert_eq!(last, NetId { index: 1, gen: 3 });
    }

    #[test]
    fn delayed_write_from_a_previous_owner_is_refused_after_migration() {
        let mut r = Registry::default();
        let a = r.create(1, VEHICLE, 7, [0.0; 3], Orphan::Migrate, 0).unwrap();
        assert_eq!(r.set_owner(a, 2), Some(Change::Owner { net: a, owner: 2, epoch: 2 }));
        assert_eq!(r.write(1, &w(a, 1, 1.0), 1), Err(WriteReject::NotOwner));
        // Back to player 1: a write it sent during its first ownership still arrives late.
        assert_eq!(r.set_owner(a, 1), Some(Change::Owner { net: a, owner: 1, epoch: 3 }));
        assert_eq!(r.write(1, &w(a, 1, 1.0), 2), Err(WriteReject::StaleEpoch));
        assert_eq!(r.write(1, &w(a, 3, 1.0), 2), Ok(()));
        assert_eq!(r.set_owner(a, 1), None, "no change, no new epoch");
    }

    #[test]
    fn owner_leaving_migrates_to_the_nearest_or_cleans_up() {
        let mut r = Registry::default();
        let near = r.create(1, VEHICLE, 7, [100.0, 0.0, 0.0], Orphan::Migrate, 0).unwrap();
        let gone = r.create(1, VEHICLE, 7, [0.0; 3], Orphan::DeleteWithOwner, 0).unwrap();
        let kept = r.create(1, VEHICLE, 7, [0.0; 3], Orphan::Keep, 0).unwrap();
        let other = r.create(3, VEHICLE, 7, [0.0; 3], Orphan::Migrate, 0).unwrap();
        let players = [(1, Some([0.0; 3])), (2, Some([0.0; 3])), (3, Some([90.0, 0.0, 0.0]))];
        let ch = r.player_left(1, &players, 10);
        assert!(ch.contains(&Change::Owner { net: near, owner: 3, epoch: 2 }));
        assert!(ch.contains(&Change::Deleted { net: gone }));
        assert!(ch.contains(&Change::Owner { net: kept, owner: 2, epoch: 2 }));
        assert_eq!(r.get(other).unwrap().owner, 3, "others' entities stay put");
        // The last players leave: Migrate entities are cleaned up, Keep ones held by the server.
        r.player_left(3, &[(2, None)], 20);
        let ch = r.player_left(2, &[], 30);
        assert!(ch.contains(&Change::Owner { net: kept, owner: 0, epoch: 3 }));
        assert!(r.get(near).is_none() && r.get(other).is_none());
        assert_eq!(r.len(), 1);
        // The next player to join takes it over.
        assert_eq!(r.adopt_orphans(9), vec![Change::Owner { net: kept, owner: 9, epoch: 4 }]);
    }

    /// SixM v0.2: writes the owner sent before it heard of a move don't undo it, and it hears again until it shows.
    #[test]
    fn a_move_stands_until_the_owner_shows_it_or_goes_on_without() {
        let mut r = Registry::default();
        let a = r.create(1, VEHICLE, 7, [0.0; 3], Orphan::Keep, 0).unwrap();
        assert!(r.server_move(a, None, Some(1.0), 0), "CreateVehicle's heading");
        assert_eq!(r.get(a).unwrap().state.unwrap().1.health, HEALTH_UNKNOWN);
        assert_eq!(r.write(1, &w(a, 1, 0.0), 100_000), Err(WriteReject::BeforeMove), "the right place, facing north");
        assert!(r.repeat_moves(200_000, 8).is_empty());
        let again = r.repeat_moves(300_000, 8);
        assert_eq!((again.len(), again[&1].len(), again[&1][0].rot), (1, 1, yaw_quat(1.0)));
        assert!(r.repeat_moves(400_000, 8).is_empty());
        let turned = EntityWrite { rot: yaw_quat(1.1), ..w(a, 1, 1.0) };
        assert_eq!(r.write(1, &turned, 500_000), Ok(()));
        assert!(r.repeat_moves(900_000, 8).is_empty());
        // An owner that can't put it there (or won't) has the last word after a while.
        assert!(r.server_move(a, Some([900.0, 0.0, 0.0]), None, 1_000_000));
        assert_eq!(r.write(1, &turned, 2_900_000), Err(WriteReject::BeforeMove));
        assert_eq!(r.write(1, &turned, 3_000_000), Ok(()));
        assert_eq!(r.stats.writes_before_move, 2);
        // A move nobody has shown yet passes to the new owner, under its epoch.
        assert!(r.server_move(a, Some([900.0, 0.0, 0.0]), None, 4_000_000));
        r.set_owner(a, 2);
        assert_eq!(r.write(2, &w(a, 2, 1.0), 4_100_000), Err(WriteReject::BeforeMove));
        let again = r.repeat_moves(4_500_000, 8);
        assert_eq!((again[&2][0].epoch, again[&2][0].pos), (2, [900.0, 0.0, 0.0]));
        assert_eq!(r.write(2, &EntityWrite { rot: again[&2][0].rot, ..w(a, 2, 900.0) }, 4_600_000), Ok(()));
        assert!(r.repeat_moves(5_000_000, 8).is_empty());
    }

    #[test]
    fn entities_at_rest_are_told_again_a_few_at_a_time() {
        let mut r = Registry::default();
        let all: Vec<NetId> = (0..5).map(|_| r.create(1, VEHICLE, 7, [0.0; 3], Orphan::Keep, 0).unwrap()).collect();
        for (i, n) in all.iter().enumerate().take(4) {
            r.write(1, &EntityWrite { vel: [3.0; 3], ..w(*n, 1, i as f64) }, 0).unwrap();
        }
        r.write(1, &w(all[1], 1, 50.0), 1_900_000).unwrap();
        let everywhere = |_: NetId| true;
        let (first, next) = r.refresh(2, 0, 2, 2_000_000, everywhere);
        assert_eq!(first.iter().map(|w| (w.pos[0], w.vel)).collect::<Vec<_>>(), [(0.0, [0.0; 3]), (2.0, [0.0; 3])], "not the one on the move");
        let (rest, next) = r.refresh(2, next, 2, 2_000_000, everywhere);
        assert_eq!((rest.len(), rest[0].pos[0], next), (1, 3.0, 0), "nor the one nobody has placed; then from the start");
        assert!(r.refresh(1, 0, 9, 2_000_000, everywhere).0.is_empty(), "its owner knows");
        assert_eq!(r.refresh(2, 0, 9, 2_000_000, |n| n == all[3]).0.len(), 1);
        // What another player, or a script, last wrote is news to a new owner.
        r.set_owner(all[0], 2);
        assert_eq!(r.refresh(2, 0, 1, 2_000_000, everywhere).0[0].epoch, 2);
        r.server_move(all[4], Some([4.0, 0.0, 0.0]), None, 2_000_000);
        assert_eq!(r.refresh(1, 4, 9, 4_000_000, everywhere).0[0].pos[0], 4.0);
    }

    #[test]
    fn server_moves_reach_the_owner_too_and_keep_the_epoch() {
        let mut r = Registry::default();
        let a = r.create(1, VEHICLE, 7, [0.0; 3], Orphan::Keep, 0).unwrap();
        assert!(r.server_move(a, Some([5.0, 6.0, 7.0]), Some(90f32.to_radians()), 10));
        assert!((r.get(a).unwrap().heading_degrees() - 90.0).abs() < 1e-3);
        let sent = r.take_dirty();
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, 0, "nobody is left out of a server move");
        assert_eq!((sent[0].1.epoch, sent[0].1.pos), (1, [5.0, 6.0, 7.0]));
        // The owner's next write is relayed as usual, without the owner.
        let there = EntityWrite { pos: [5.0, 6.0, 7.0], rot: yaw_quat(1.5), ..w(a, 1, 5.0) };
        assert_eq!(r.write(1, &there, 20), Ok(()));
        assert_eq!(r.take_dirty()[0].0, 1);
        assert!(!r.server_move(a, Some([f64::NAN, 0.0, 0.0]), None, 30));
        assert!(r.delete(0, a, 40).is_some());
        assert!(!r.server_move(a, None, Some(0.0), 50), "a stale id moves nothing");
        for deg in [0.0f32, 45.0, 180.0, 270.0, 359.0] {
            let back = quat_yaw(yaw_quat(deg.to_radians())).to_degrees().rem_euclid(360.0);
            assert!((back - deg).abs() < 1e-2, "{deg} -> {back}");
        }
    }

    #[test]
    fn limits_are_refused_with_a_reason() {
        let mut r = Registry::default();
        for _ in 0..MAX_PER_OWNER {
            r.create(1, VEHICLE, 7, [0.0; 3], Orphan::Migrate, 0).unwrap();
        }
        assert_eq!(r.create(1, VEHICLE, 7, [0.0; 3], Orphan::Migrate, 0), Err(net_refuse::OWNER_LIMIT));
        assert_eq!(r.create(2, 0, 7, [0.0; 3], Orphan::Migrate, 0), Err(net_refuse::BAD_VALUE));
        assert_eq!(r.create(2, VEHICLE, 7, [f64::INFINITY, 0.0, 0.0], Orphan::Migrate, 0), Err(net_refuse::BAD_VALUE));
        let mut owner = 2;
        while r.len() < MAX_NET_ENTITIES {
            if r.create(owner, VEHICLE, 7, [0.0; 3], Orphan::Migrate, 0).is_err() {
                owner += 1;
            }
        }
        assert_eq!(r.create(200, VEHICLE, 7, [0.0; 3], Orphan::Migrate, 0), Err(net_refuse::WORLD_FULL));
        // A freed slot comes back only after its cool-down.
        let first = r.entities().next().unwrap().id;
        r.delete(0, first, 100);
        assert_eq!(r.create(200, VEHICLE, 7, [0.0; 3], Orphan::Migrate, 101), Err(net_refuse::WORLD_FULL));
        assert_eq!(r.create(200, VEHICLE, 7, [0.0; 3], Orphan::Migrate, 100 + REUSE_DELAY_US), Ok(NetId { index: first.index, gen: 2 }));
    }

    fn heli() -> VehicleInfo {
        let mut ext = VehicleExt { gear: revived_net::proto::gear::DEPLOYED, ..Default::default() };
        ext.set_rotor_speed(1.0);
        VehicleInfo { class: veh_class::HELI, ext, engine: NetId::NONE }
    }

    #[test]
    fn vehicle_state_follows_the_owner_rules_and_is_relayed_once() {
        let mut r = Registry::default();
        let a = r.create(1, VEHICLE, 7, [0.0; 3], Orphan::Migrate, 0).unwrap();
        let ped = r.create(1, net_kind::PED, 7, [0.0; 3], Orphan::Migrate, 0).unwrap();
        assert_eq!(r.set_vehicle(2, a, 1, heli()), Err(WriteReject::NotOwner));
        assert_eq!(r.set_vehicle(1, a, 2, heli()), Err(WriteReject::StaleEpoch));
        assert_eq!(r.set_vehicle(1, ped, 1, heli()), Err(WriteReject::BadValue), "only vehicles");
        let bad = VehicleInfo { ext: VehicleExt { gear: 9, ..heli().ext }, ..heli() };
        assert_eq!(r.set_vehicle(1, a, 1, bad), Err(WriteReject::BadValue));
        assert_eq!(r.set_vehicle(1, a, 1, heli()), Ok(()));
        // The same state again is not news.
        assert_eq!(r.set_vehicle(1, a, 1, heli()), Ok(()));
        assert_eq!(r.take_vehicle_dirty(), vec![(1, a, 1, heli())]);
        assert!(r.take_vehicle_dirty().is_empty());
        assert_eq!((r.stats.vehicle_accepted, r.stats.vehicle_refused), (1, 4));
        // After a migration the new owner writes under the new epoch; the state stays with the entity.
        r.set_owner(a, 2);
        assert_eq!(r.get(a).unwrap().vehicle, Some(heli()));
        assert_eq!(r.set_vehicle(1, a, 1, heli()), Err(WriteReject::NotOwner));
        let mut up = heli();
        up.ext.gear = revived_net::proto::gear::CLOSING;
        assert_eq!(r.set_vehicle(2, a, 2, up), Ok(()));
        // A script's change (from 0) is relayed to the owner too, even if the owner wrote after it.
        let mut scripted = up;
        scripted.ext.set(revived_net::proto::ext_bits::ENGINE_ON, true);
        assert_eq!(r.set_vehicle(0, a, 0, scripted), Ok(()));
        assert_eq!(r.take_vehicle_dirty(), vec![(0, a, 2, scripted)]);
    }

    #[test]
    fn train_links_must_name_a_live_vehicle_and_go_with_the_engine() {
        let mut r = Registry::default();
        let engine = r.create(1, VEHICLE, 7, [0.0; 3], Orphan::Migrate, 0).unwrap();
        let car = r.create(1, VEHICLE, 8, [0.0; 3], Orphan::Migrate, 0).unwrap();
        let ped = r.create(1, net_kind::PED, 9, [0.0; 3], Orphan::Migrate, 0).unwrap();
        let train = |carriage: u8, engine: NetId| VehicleInfo { class: veh_class::TRAIN, ext: VehicleExt { carriage, track: 1, ..Default::default() }, engine };
        r.set_vehicle(1, engine, 1, train(0, NetId::NONE)).unwrap();
        r.set_vehicle(1, car, 1, train(1, engine)).unwrap();
        assert_eq!(r.get(car).unwrap().vehicle.unwrap().engine, engine);
        // Linking to itself, to a ped or to a helicopter drops the link but keeps the rest.
        for bad in [car, ped] {
            r.set_vehicle(1, car, 1, train(2, bad)).unwrap();
            assert_eq!(r.get(car).unwrap().vehicle.unwrap().engine, NetId::NONE);
            assert_eq!(r.get(car).unwrap().vehicle.unwrap().ext.carriage, 2);
        }
        assert_eq!(r.set_vehicle(1, car, 1, train(MAX_TRAIN_CARRIAGES, engine)), Err(WriteReject::BadValue));
        r.set_vehicle(1, car, 1, train(1, engine)).unwrap();
        assert_eq!(r.stats.train_links_dropped, 2);
        // The engine goes: its carriages stand alone.
        r.delete(1, engine, 10);
        assert_eq!(r.get(car).unwrap().vehicle.unwrap().engine, NetId::NONE);
        assert!(r.take_vehicle_dirty().iter().all(|(_, n, _, _)| *n != engine));
    }
}
