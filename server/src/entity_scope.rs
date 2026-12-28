//! SixM: with `scoped_sync`, a player hears of a network entity only while it is in scope (docs/sixm/scoped-sync.md
//! "Network entities").
//!
//! An entity comes into scope at the bucket's `stream_radius` and leaves it past `stream_radius + stream_hysteresis`,
//! as players do. Coming in is a `NetSpawn` followed by what is true then: its vehicle state, its state bag, and what
//! it plays and hangs on. Leaving is a `NetDelete`, which makes a game drop the entity and its bag. Both already mean
//! that to every client, so nothing new goes over the wire. All of it is reliable and in order, and changes that
//! happen while the first news still waits replace it, so a game never sees an old value after a newer one.
//!
//! An owner always has its entities in scope, or it couldn't move them. So what the server made has an owner only
//! while somebody is near: with nobody in scope the server holds it (owner 0), and the next to come gets it.
//! What a player's game made stays that player's.
//!
//! Without `scoped_sync` every player knows every entity of its world, and none of this runs.

use std::collections::BTreeSet;

use revived_net::proto::{BagId, EntityRef, Event, NetId};

use crate::netid::{Change, NetEntity, Orphan};
use crate::{anims, vehicle_event, Player, Server};

/// Each player's scope is worked out every this many ticks, a part of the players each tick.
const EVERY_TICKS: u8 = 5;
/// How long an entity that a script sends a player to stays in scope before the player is there.
const ASKED_US: u64 = 30_000_000;
/// How often an entity's place is repeated once its spawn left for the player: a spawn names no heading, and the write
/// that does can get lost.
const REPEAT_ROUNDS: u8 = 4;
/// Entities that come into one player's scope at a time, the nearest first. The rest follows at the next look.
const MOST_AT_ONCE: usize = 128;

/// What one player was told of.
#[derive(Default)]
pub(crate) struct EntityScope {
    known: BTreeSet<NetId>,
    asked: Vec<(NetId, u64)>,
    /// Whose spawn left, with the repeats of its place still to come ([`REPEAT_ROUNDS`]).
    placing: Vec<(NetId, u8)>,
    /// Worked out at least once since the player arrived in this world.
    looked: bool,
}

fn dist2(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum()
}

fn is_about(ev: &Event, gone: impl Fn(NetId) -> bool) -> bool {
    match ev {
        Event::NetSpawn { net, .. } | Event::NetVehicle { net, .. } => gone(*net),
        Event::CarCondition { net, .. } | Event::CarParts { net, .. } | Event::CarSet { net, .. } => gone(*net),
        Event::CarPlate { car, .. } | Event::CarDents { car, .. } => car.net().is_some_and(gone),
        Event::StateSet { bag, .. } => matches!(bag, BagId::Entity(net) if gone(*net)),
        _ => anims::about(ev, |e| matches!(e, EntityRef::Net(net) if gone(net))),
    }
}

impl Player {
    /// Whether its game was told of `net` and not that it is gone.
    pub(crate) fn knows(&self, net: NetId) -> bool {
        self.entities.as_ref().is_none_or(|s| s.known.contains(&net))
    }

    /// Whether its game has whatever `e` names: players and their props always.
    pub(crate) fn knows_ref(&self, e: EntityRef) -> bool {
        match e {
            EntityRef::Net(net) => self.knows(net),
            _ => true,
        }
    }

    /// Notes that it hears of `net` from now on.
    pub(crate) fn learns(&mut self, net: NetId) {
        if let Some(s) = &mut self.entities {
            s.known.insert(net);
        }
    }

    pub(crate) fn unlearns(&mut self, net: NetId) {
        if let Some(s) = &mut self.entities {
            s.known.remove(&net);
        }
    }

    /// Its game starts over, or it left the world: it knows nothing.
    pub(crate) fn forget_entities(&mut self) {
        if let Some(s) = &mut self.entities {
            *s = Default::default();
        }
    }

    /// Drops what waits in its backlog about entities that are `gone`. Those its game hasn't heard of yet.
    pub(crate) fn drop_pending(&mut self, gone: impl Fn(NetId) -> bool) -> BTreeSet<NetId> {
        let mut unsent = BTreeSet::new();
        self.backlog.retain(|ev| {
            let drop = is_about(ev, &gone);
            if let (true, Event::NetSpawn { net, .. }) = (drop, ev) {
                unsent.insert(*net);
            }
            !drop
        });
        unsent
    }

    /// The spawn of `net` left for its game: from now on it takes in where the entity is.
    pub(crate) fn spawn_left(&mut self, net: NetId) {
        if let Some(s) = &mut self.entities {
            s.placing.retain(|(n, _)| *n != net);
            s.placing.push((net, REPEAT_ROUNDS));
        }
    }

    /// The entities whose place is to be repeated this round.
    pub(crate) fn take_placing(&mut self) -> Vec<NetId> {
        let Some(s) = &mut self.entities else { return Vec::new() };
        s.placing.retain(|(net, _)| s.known.contains(net));
        let now = s.placing.iter().map(|(net, _)| *net).collect();
        s.placing.retain_mut(|(_, left)| {
            *left -= 1;
            *left > 0
        });
        now
    }

    /// Where it is, once this session said so in this world.
    fn place(&self) -> Option<[f64; 3]> {
        self.state.filter(|_| self.position_receipts > 0).map(|(_, s)| s.pos)
    }
}

impl Server {
    /// Whether an entity at `pos` comes into player `p`'s scope.
    pub(crate) fn enters(&self, p: &Player, pos: [f64; 3]) -> bool {
        p.entities.is_none() || p.place().is_some_and(|at| self.cfg.streaming.interest().in_focus(false, at, pos))
    }

    /// The player nearest to `pos` with it in scope.
    pub(crate) fn nearest_in_scope(&self, pos: [f64; 3], except: u8) -> Option<u8> {
        let near = self.players.values().filter(|p| p.id != except && self.enters(p, pos));
        near.filter_map(|p| p.place().map(|at| (dist2(at, pos), p.id))).min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))).map(|(_, id)| id)
    }

    /// Before player `id`'s entities go to others because it leaves: what the server made and nobody else has in scope
    /// is the server's again.
    pub(crate) fn release_unwatched(&mut self, id: u8) {
        if !self.cfg.scoped_sync {
            return;
        }
        let mine: Vec<(NetId, [f64; 3])> = self.net.entities().filter(|e| e.owner == id && e.orphan == Orphan::Keep).map(|e| (e.id, e.pos)).collect();
        let unwatched: Vec<NetId> = mine.into_iter().filter(|(_, pos)| self.nearest_in_scope(*pos, id).is_none()).map(|(net, _)| net).collect();
        let changes: Vec<Change> = unwatched.into_iter().filter_map(|net| self.net.set_owner(net, 0)).collect();
        self.net_changes(&changes);
    }

    /// Once a second: what the server made belongs to somebody who has it in scope, or to nobody.
    pub(crate) fn scoped_owners(&mut self) {
        let interest = self.cfg.streaming.interest();
        let mut moves = Vec::new();
        for e in self.net.entities().filter(|e| e.orphan == Orphan::Keep) {
            let stays = self.players.get(&e.owner).is_some_and(|p| p.flying == Some(e.id) || p.place().is_some_and(|at| interest.in_focus(true, at, e.pos)));
            if !stays {
                let heir = self.nearest_in_scope(e.pos, e.owner).unwrap_or(0);
                if heir != e.owner {
                    moves.push((e.id, heir));
                }
            }
        }
        let changes: Vec<Change> = moves.into_iter().filter_map(|(net, heir)| self.net.set_owner(net, heir)).collect();
        self.net_changes(&changes);
    }

    /// Tells players what came into their scope and what left it. Called every tick of this world.
    pub(crate) fn entity_scope_tick(&mut self, now_us: u64) {
        self.entity_clock_us = now_us;
        if !self.cfg.scoped_sync {
            return;
        }
        self.scope_round = self.scope_round.wrapping_add(1) % EVERY_TICKS;
        let round = self.scope_round;
        let due: Vec<u8> = self
            .players
            .values()
            .filter(|p| p.place().is_some() && (p.id % EVERY_TICKS == round || p.entities.as_ref().is_some_and(|s| !s.looked)))
            .map(|p| p.id)
            .collect();
        for id in due {
            self.look_around(id, now_us);
        }
    }

    fn look_around(&mut self, id: u8, now_us: u64) {
        let interest = self.cfg.streaming.interest();
        let Some(p) = self.players.get_mut(&id) else { return };
        let Some(at) = p.place() else { return };
        let Some(s) = &mut p.entities else { return };
        s.looked = true;
        s.asked.retain(|(net, until)| now_us < *until || p.orders.warps_to(*net));
        let stays = |e: &NetEntity| e.owner == id || interest.in_focus(true, at, e.pos) || s.asked.iter().any(|(n, _)| *n == e.id);
        let out: BTreeSet<NetId> = s.known.iter().copied().filter(|n| self.net.get(*n).is_none_or(|e| !stays(e))).collect();
        let near = |e: &&NetEntity| e.owner == id || interest.in_focus(false, at, e.pos);
        let mut come: Vec<(f64, NetId, u8)> = self.net.entities().filter(near).filter(|e| !s.known.contains(&e.id)).map(|e| (dist2(at, e.pos), e.id, e.owner)).collect();
        if !out.is_empty() {
            self.stream_out(id, &out);
        }
        come.sort_by(|a, b| a.0.total_cmp(&b.0));
        come.truncate(MOST_AT_ONCE);
        for (_, net, owner) in come {
            // Told of it as its owner, so its game has it from the first moment.
            match (owner == 0).then(|| self.net.set_owner(net, id)).flatten() {
                Some(c) => self.net_changes(&[c]),
                None => self.stream_in(id, net),
            }
        }
    }

    /// Player `id` hears of `net` and of everything that is true about it now.
    pub(crate) fn stream_in(&mut self, id: u8, net: NetId) {
        let Some(spawn) = self.spawn_event(net) else { return };
        let Some(p) = self.players.get_mut(&id).filter(|p| !p.knows(net)) else { return };
        p.learns(net);
        p.backlog.push_back(spawn);
        // Its own class state, and those of the carriages it pulls, whose link its game couldn't place before.
        for e in self.net.entities() {
            if let Some(v) = e.vehicle.filter(|v| (e.id == net || v.engine == net) && p.knows(e.id)) {
                let ev = vehicle_event(e.id, e.epoch, p.sees_vehicle(v));
                p.backlog.push_back(ev);
            }
        }
        p.backlog.extend(self.net.get(net).map(NetEntity::car_events).unwrap_or_default()); // SixM v0.2 (protocol 38)
        let bag = BagId::Entity(net);
        let mut state: Vec<_> = self.state.keys(bag).filter(|(_, e)| e.replicated).collect();
        state.sort_by_key(|(_, e)| e.rev);
        p.backlog.extend(state.into_iter().map(|(k, e)| Event::StateSet { bag, key: k.to_owned(), rev: e.rev, value: Some(e.value.clone()) }));
        for ev in self.anims.of_net(net, self.entity_clock_us) {
            if let Some(ev) = p.sees_anim(ev) {
                p.backlog.push_back(ev);
            }
        }
    }

    /// `out` left player `id`'s scope: its game drops them, their bags and what hangs on them.
    fn stream_out(&mut self, id: u8, out: &BTreeSet<NetId>) {
        let hanging = self.anims.hanging_on(|e| matches!(e, EntityRef::Net(net) if out.contains(&net)));
        let Some(p) = self.players.get_mut(&id) else { return };
        let unsent = p.drop_pending(|net| out.contains(&net));
        out.iter().for_each(|net| p.unlearns(*net));
        for (entity, on) in hanging {
            if p.knows_ref(entity) && !matches!(on, EntityRef::Net(net) if unsent.contains(&net)) {
                p.conn.send_event(Event::Detach { id: 0, entity, flags: 0 });
            }
        }
        for net in out.difference(&unsent) {
            p.conn.send_event(Event::NetDelete { net: *net });
        }
    }

    /// A script sends player `id` to `net`: its game needs the entity before the player gets there.
    pub(crate) fn ask_for(&mut self, id: u8, net: NetId, now_us: u64) {
        if let Some(s) = self.players.get_mut(&id).and_then(|p| p.entities.as_mut()) {
            s.asked.retain(|(n, _)| *n != net);
            s.asked.push((net, now_us + ASKED_US));
            self.stream_in(id, net);
        }
    }

    /// Player `id`'s game started over: the vehicles it is still to be put into come again, ahead of the orders.
    pub(crate) fn ask_for_warps(&mut self, id: u8, now_us: u64) {
        for net in self.players.get(&id).map(|p| p.orders.warps()).unwrap_or_default() {
            self.ask_for(id, net, now_us);
        }
    }

    /// The entities player `id` was told of, or `None` when it is told of all.
    pub(crate) fn known_entities(&self, id: u8) -> Option<Vec<NetId>> {
        Some(self.players.get(&id)?.entities.as_ref()?.known.iter().copied().collect())
    }
}

impl Player {
    /// A vehicle's class state as this player gets it: an engine out of its scope pulls nothing.
    pub(crate) fn sees_vehicle(&self, mut v: crate::netid::VehicleInfo) -> crate::netid::VehicleInfo {
        if !self.knows(v.engine) {
            v.engine = NetId::NONE;
        }
        v
    }

    /// An animation event as this player gets it. Hanging something on an entity out of its scope reads as letting go
    /// of whatever it hung on before.
    pub(crate) fn sees_anim(&self, ev: Event) -> Option<Event> {
        let who = anims::subject_of(&ev)?;
        if !self.knows_ref(who) {
            return None;
        }
        match ev {
            Event::Attach { to, .. } if !self.knows_ref(to) => Some(Event::Detach { id: 0, entity: who, flags: 0 }),
            ev => Some(ev),
        }
    }
}
