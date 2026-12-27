//! SixM v0.2 (protocol 13): scripted animations, scenarios and attachments (docs/sixm/animations.md).
//!
//! A player's game reports what its scripts started on its own ped and props (`Event::Anim`, `AnimStop`,
//! `TaskClear`, `Scenario`, `Attach`, `Detach`); server scripts start the same on any player's ped or the
//! server's entities. Each world (routing bucket) checks the report, keeps what lasts in [`Anims`] and passes it
//! to everyone else there; players who arrive later get what still holds in their backlog.
//!
//! - **Checks.** A player may only animate its own ped or a network entity it owns, and only attach its own ped,
//!   its own props or entities it owns. Targets must be in the same world. Attachment loops are refused. At most
//!   [`ANIM_RATE`] events a second per player, [`MAX_PROPS_PER_PLAYER`] props, [`MAX_SUBJECTS`] entities with
//!   something kept per world.
//! - **What is kept.** Looping and held animations, timed ones until their time is up, scenarios and attachments.
//!   A one-shot clip of its own length isn't replayed (a late joiner would see it start over).
//! - **Clean-up.** A player who leaves takes its ped's tasks and its props with it, and whatever was attached to
//!   them is detached for everyone. On death the ped's tasks end and ped-to-ped attachments (carrying, escorting)
//!   come apart. A deleted network entity is forgotten and whatever hung on it falls off. A player moved to
//!   another bucket brings its ped's animation and the props on it along.

use std::collections::BTreeMap;

use revived_net::proto::anim::{anim_flags, clear_how, MAX_ANIMS_PER_PED, MAX_PROPS_PER_PLAYER};
use revived_net::proto::{net_kind, EntityRef, Event, NetId};

use crate::combat::Bucket;
use crate::Server;

/// Animation events one player may send a second, on average, and in a burst.
pub const ANIM_RATE: f64 = 20.0;
pub const ANIM_BURST: f64 = 40.0;
/// Most entities with a kept animation, scenario or attachment in one world.
pub const MAX_SUBJECTS: usize = 1024;
/// Longest attachment chain (a prop on a prop on a ped...).
const MAX_CHAIN: usize = 8;

/// What a world keeps of one entity.
#[derive(Clone, Debug, Default)]
struct Subject {
    /// Animations playing (one full-body, upper-body ones over it), with when they started.
    anims: Vec<(Event, u64)>,
    scenario: Option<Event>,
    attach: Option<Event>,
}

impl Subject {
    fn is_empty(&self) -> bool {
        self.anims.is_empty() && self.scenario.is_none() && self.attach.is_none()
    }
}

/// Counters for the perf report and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AnimStats {
    /// Events passed on to other players (counted once per event).
    pub relayed: u64,
    /// Reports refused: not the sender's entity, a target elsewhere, a loop, too many props.
    pub refused: u64,
    /// Reports over the rate.
    pub rate_limited: u64,
    /// Events sent to late joiners.
    pub replayed: u64,
    /// Detaches and clears the server sent itself (a player left or died, an entity was deleted).
    pub cleaned: u64,
}

/// One world's kept animations and attachments.
#[derive(Default)]
pub struct Anims {
    subjects: BTreeMap<EntityRef, Subject>,
    rate: BTreeMap<u8, Bucket>,
    pub stats: AnimStats,
}

/// The entity an animation event is about.
pub(crate) fn subject_of(ev: &Event) -> Option<EntityRef> {
    match ev {
        Event::Anim { ped, .. } | Event::AnimStop { ped, .. } | Event::TaskClear { ped, .. } | Event::Scenario { ped, .. } => Some(*ped),
        Event::Attach { entity, .. } | Event::Detach { entity, .. } => Some(*entity),
        _ => None,
    }
}

/// Whether an animation event is about an entity that is gone, or hangs something on it: a joiner still waiting for
/// it has no more use for it.
pub(crate) fn about(ev: &Event, gone: impl Fn(EntityRef) -> bool) -> bool {
    subject_of(ev).is_some_and(&gone) || matches!(ev, Event::Attach { to, .. } if gone(*to))
}

fn set_id(ev: &mut Event, by: u8) {
    match ev {
        Event::Anim { id, .. } | Event::AnimStop { id, .. } | Event::TaskClear { id, .. } | Event::Scenario { id, .. } | Event::Attach { id, .. } | Event::Detach { id, .. } => *id = by,
        _ => {}
    }
}

fn is_upper(ev: &Event) -> bool {
    matches!(ev, Event::Anim { flags, .. } if flags & anim_flags::UPPERBODY != 0)
}

/// Whether an animation still plays at `now_us`, and the event to replay it with (a timed one with the time left).
fn still_playing(ev: &Event, started_us: u64, now_us: u64) -> Option<Event> {
    let Event::Anim { duration_ms, flags, .. } = ev else { return None };
    if flags & (anim_flags::LOOP | anim_flags::HOLD_LAST_FRAME) != 0 && *duration_ms <= 0 {
        return Some(ev.clone());
    }
    if *duration_ms > 0 {
        let left = i64::from(*duration_ms) - (now_us.saturating_sub(started_us) / 1000) as i64;
        if left > 250 {
            let mut ev = ev.clone();
            if let Event::Anim { duration_ms, .. } = &mut ev {
                *duration_ms = left as i32;
            }
            return Some(ev);
        }
    }
    None
}

impl Anims {
    /// Applies one checked event to what is kept. `false`: the world holds as many entities as it may.
    fn apply(&mut self, ev: &Event, now_us: u64) -> bool {
        let Some(who) = subject_of(ev) else { return false };
        let key = who.key();
        if !self.subjects.contains_key(&key) && self.subjects.len() >= MAX_SUBJECTS && matches!(ev, Event::Anim { .. } | Event::Scenario { .. } | Event::Attach { .. }) {
            return false;
        }
        let s = self.subjects.entry(key).or_default();
        match ev {
            Event::Anim { dict, name, .. } => {
                if !is_upper(ev) {
                    s.scenario = None;
                    s.anims.retain(|(a, _)| is_upper(a));
                }
                s.anims.retain(|(a, _)| !matches!(a, Event::Anim { dict: d, name: n, .. } if d == dict && n == name));
                if still_playing(ev, now_us, now_us).is_some() {
                    s.anims.push((ev.clone(), now_us));
                    if s.anims.len() > MAX_ANIMS_PER_PED {
                        s.anims.remove(0);
                    }
                }
            }
            Event::AnimStop { dict, name, .. } => s.anims.retain(|(a, _)| !matches!(a, Event::Anim { dict: d, name: n, .. } if d == dict && n == name)),
            Event::TaskClear { how, .. } => {
                if *how == clear_how::SECONDARY {
                    s.anims.retain(|(a, _)| !is_upper(a));
                } else {
                    s.anims.clear();
                    s.scenario = None;
                }
            }
            Event::Scenario { .. } => {
                s.anims.retain(|(a, _)| is_upper(a));
                s.scenario = Some(ev.clone());
            }
            Event::Attach { .. } => s.attach = Some(ev.clone()),
            Event::Detach { .. } => s.attach = None,
            _ => {}
        }
        if s.is_empty() || (matches!(who, EntityRef::Prop { .. }) && s.attach.is_none()) {
            self.subjects.remove(&key);
        }
        true
    }

    /// What `e` hangs on now, if anything.
    fn attached_to(&self, e: EntityRef) -> Option<EntityRef> {
        match self.subjects.get(&e.key())?.attach.as_ref()? {
            Event::Attach { to, .. } => Some(*to),
            _ => None,
        }
    }

    /// Whether attaching `e` to `to` would close a loop or make the chain too long.
    fn would_loop(&self, e: EntityRef, to: EntityRef) -> bool {
        let mut at = Some(to);
        for _ in 0..MAX_CHAIN {
            match at {
                None => return false,
                Some(x) if x.key() == e.key() => return true,
                Some(x) => at = self.attached_to(x),
            }
        }
        true
    }

    fn props_of(&self, owner: u8) -> usize {
        self.subjects.keys().filter(|k| matches!(k, EntityRef::Prop { owner: o, .. } if *o == owner)).count()
    }

    /// Detaches (and forgets) whatever hangs on an entity `gone` matches; the events to send everyone.
    fn drop_attached_to(&mut self, gone: impl Fn(EntityRef) -> bool) -> Vec<Event> {
        self.drop_where(|e, to| gone(to) && !gone(e))
    }

    /// Detaches every `entity` hanging on `to` where `which(entity, to)`.
    fn drop_where(&mut self, which: impl Fn(EntityRef, EntityRef) -> bool) -> Vec<Event> {
        let hanging: Vec<EntityRef> = self
            .subjects
            .iter()
            .filter_map(|(_, s)| match &s.attach {
                Some(Event::Attach { entity, to, .. }) if which(*entity, *to) => Some(*entity),
                _ => None,
            })
            .collect();
        hanging
            .into_iter()
            .map(|entity| {
                let ev = Event::Detach { id: 0, entity, flags: 0 };
                self.apply(&ev, 0);
                ev
            })
            .collect()
    }

    /// Forgets player `id`'s ped and props. Returns the detaches for what hung on them.
    fn forget_player(&mut self, id: u8) -> Vec<Event> {
        let owned = |e: EntityRef| e.player() == Some(id);
        let out = self.drop_attached_to(owned);
        self.subjects.retain(|k, _| !owned(*k));
        self.rate.remove(&id);
        out
    }

    /// What hangs on `e`.
    pub(crate) fn hanging_on(&self, on: impl Fn(EntityRef) -> bool) -> Vec<(EntityRef, EntityRef)> {
        let attach = |s: &Subject| match &s.attach {
            Some(Event::Attach { entity, to, .. }) if on(*to) => Some((*entity, *to)),
            _ => None,
        };
        self.subjects.values().filter_map(attach).collect()
    }

    /// SixM: what a player who comes to have `net` in scope is told: what it hangs on, what hangs on it, and what it
    /// plays.
    pub(crate) fn of_net(&self, net: NetId, now_us: u64) -> Vec<Event> {
        let me = EntityRef::Net(net);
        let mine = self.subjects.get(&me);
        let mut out: Vec<Event> = mine.and_then(|s| s.attach.clone()).into_iter().collect();
        out.extend(self.subjects.values().filter_map(|s| s.attach.as_ref()).filter(|a| matches!(a, Event::Attach { to, .. } if *to == me)).cloned());
        if let Some(s) = mine {
            out.extend(s.scenario.clone());
            out.extend(s.anims.iter().filter_map(|(a, t)| still_playing(a, *t, now_us)));
        }
        out
    }

    /// What a player arriving now is told: attachments, parents first, then animations and scenarios.
    fn backlog(&mut self, now_us: u64) -> Vec<Event> {
        let mut out = Vec::new();
        let mut attaches: Vec<(EntityRef, Event)> = self.subjects.iter().filter_map(|(k, s)| s.attach.clone().map(|a| (*k, a))).collect();
        let mut sent: Vec<EntityRef> = Vec::new();
        for _ in 0..=MAX_CHAIN {
            let (ready, rest): (Vec<_>, Vec<_>) = attaches.into_iter().partition(|(_, a)| match a {
                Event::Attach { to: to @ EntityRef::Prop { .. }, .. } => sent.contains(&to.key()),
                _ => true,
            });
            for (k, a) in ready {
                sent.push(k);
                out.push(a);
            }
            attaches = rest;
            if attaches.is_empty() {
                break;
            }
        }
        for s in self.subjects.values_mut() {
            s.anims.retain(|(a, t)| still_playing(a, *t, now_us).is_some());
            out.extend(s.scenario.clone());
            out.extend(s.anims.iter().filter_map(|(a, t)| still_playing(a, *t, now_us)));
        }
        self.subjects.retain(|_, s| !s.is_empty());
        self.stats.replayed += out.len() as u64;
        out
    }
}

impl Server {
    /// An animation event from player `id`'s game: checked, kept and passed to everyone else in this world.
    pub(crate) fn anim_report(&mut self, id: u8, mut ev: Event, now_us: u64) {
        let ok = self.anims.rate.entry(id).or_insert_with(|| Bucket::new(ANIM_BURST)).take(now_us, ANIM_RATE, ANIM_BURST);
        if !ok {
            self.anims.stats.rate_limited += 1;
            return;
        }
        set_id(&mut ev, id);
        if !self.anim_allowed(id, &ev) || !self.anims.apply(&ev, now_us) {
            self.anims.stats.refused += 1;
            return;
        }
        self.anims.stats.relayed += 1;
        self.anim_send(ev, Some(id));
    }

    /// Whether player `id` may send `ev`.
    fn anim_allowed(&self, id: u8, ev: &Event) -> bool {
        let own = |e: EntityRef, ped_only: bool| match e {
            EntityRef::Player(p) => p == id,
            EntityRef::Prop { owner, .. } => owner == id && !ped_only,
            EntityRef::Net(net) => self.net.get(net).is_some_and(|n| n.owner == id && (!ped_only || n.kind == net_kind::PED)),
        };
        match ev {
            Event::Anim { ped, .. } | Event::AnimStop { ped, .. } | Event::TaskClear { ped, .. } | Event::Scenario { ped, .. } => own(*ped, true),
            Event::Detach { entity, .. } => own(*entity, false),
            Event::Attach { entity, to, .. } => {
                let new_prop = matches!(entity, EntityRef::Prop { .. }) && self.anims.attached_to(*entity).is_none();
                own(*entity, false) && self.anim_target_here(*to, Some(id)) && !self.anims.would_loop(*entity, *to) && !(new_prop && self.anims.props_of(id) >= MAX_PROPS_PER_PLAYER)
            }
            _ => false,
        }
    }

    /// Whether `e` is in this world: a player here, a live network entity, or a prop of `prop_owner` (a prop of
    /// another player's game can't be a target: only its owner knows where it is).
    fn anim_target_here(&self, e: EntityRef, prop_owner: Option<u8>) -> bool {
        match e {
            EntityRef::Player(p) => self.players.contains_key(&p),
            EntityRef::Net(net) => self.net.get(net).is_some(),
            EntityRef::Prop { owner, .. } => Some(owner) == prop_owner && self.anims.subjects.contains_key(&e.key()),
        }
    }

    /// SixM v0.2: a server script's `TaskPlayAnim`, `ClearPedTasks`, `AttachEntityToEntity`... on an entity of
    /// this world. Everyone here gets it, the ped's own player too (its game plays it). `false`: refused.
    pub(crate) fn anim_from_script(&mut self, mut ev: Event, now_us: u64) -> bool {
        set_id(&mut ev, 0);
        let Some(who) = subject_of(&ev) else { return false };
        let here = match who {
            EntityRef::Player(p) => self.players.contains_key(&p),
            EntityRef::Net(net) => self.net.get(net).is_some(),
            EntityRef::Prop { .. } => false,
        };
        let ok = here
            && match &ev {
                Event::Attach { entity, to, .. } => !matches!(to, EntityRef::Prop { .. }) && self.anim_target_here(*to, None) && !self.anims.would_loop(*entity, *to),
                _ => true,
            };
        if !ok || !self.anims.apply(&ev, now_us) {
            self.anims.stats.refused += 1;
            return false;
        }
        self.anims.stats.relayed += 1;
        self.anim_send(ev, None);
        true
    }

    /// What a player arriving in this world (or starting a new session) is told.
    pub(crate) fn anim_backlog(&mut self, now_us: u64) -> Vec<Event> {
        let mut out = self.anims.backlog(now_us);
        if self.cfg.scoped_sync {
            out.retain(|ev| !about(ev, |e| matches!(e, EntityRef::Net(_)))); // they come with the entities
        }
        out
    }

    /// Player `id` left this world: what hung on its ped and props falls off for everyone still here.
    pub(crate) fn anim_player_left(&mut self, id: u8) {
        let out = self.anims.forget_player(id);
        self.anim_cleanup(out, None);
    }

    /// Player `id` moves to another world: forgets it here and returns what it brings along (its ped's
    /// animation and scenario, and its props that hang on its ped or each other).
    pub(crate) fn anim_take_player(&mut self, id: u8, now_us: u64) -> Vec<Event> {
        let mine = |e: EntityRef| e.player() == Some(id);
        let mut carry = Vec::new();
        let keys: Vec<EntityRef> = self.anims.subjects.keys().copied().filter(|k| mine(*k)).collect();
        let mut attaches = Vec::new();
        for k in keys {
            let s = self.anims.subjects[&k].clone();
            if let Some(a @ Event::Attach { to, .. }) = &s.attach {
                if mine(*to) {
                    attaches.push(a.clone());
                }
            }
            if !matches!(k, EntityRef::Prop { .. }) {
                carry.extend(s.scenario.clone());
                carry.extend(s.anims.iter().filter_map(|(a, t)| still_playing(a, *t, now_us)));
            }
        }
        // Parents first, as in a backlog: props on the ped before props on props.
        attaches.sort_by_key(|a| matches!(a, Event::Attach { to: EntityRef::Prop { .. }, .. }));
        self.anim_player_left(id);
        attaches.into_iter().chain(carry).collect()
    }

    /// A player moved here from another world with these (from [`Server::anim_take_player`]): kept and told to
    /// everyone else here.
    pub(crate) fn anim_bring_player(&mut self, id: u8, events: Vec<Event>, now_us: u64) {
        for ev in events {
            if self.anims.apply(&ev, now_us) {
                self.anim_send(ev, Some(id));
            }
        }
    }

    /// Player `id` died: its ped's tasks end, and it comes off (and lets go of) other players' peds.
    pub(crate) fn anim_died(&mut self, id: u8) {
        let me = EntityRef::Player(id);
        let mut out = Vec::new();
        if self.anims.subjects.get(&me).is_some_and(|s| !s.anims.is_empty() || s.scenario.is_some()) {
            let ev = Event::TaskClear { id: 0, ped: me, how: clear_how::IMMEDIATELY };
            self.anims.apply(&ev, 0);
            out.push(ev);
        }
        if matches!(self.anims.attached_to(me), Some(EntityRef::Player(_))) {
            let ev = Event::Detach { id: 0, entity: me, flags: 0 };
            self.anims.apply(&ev, 0);
            out.push(ev);
        }
        out.extend(self.anims.drop_where(|e, to| to == me && matches!(e, EntityRef::Player(_))));
        self.anim_cleanup(out, None);
    }

    /// Network entity `net` is gone: forgotten, and whatever hung on it falls off.
    pub(crate) fn anim_net_deleted(&mut self, net: NetId) {
        let gone = EntityRef::Net(net);
        let out = self.anims.drop_attached_to(|e| e == gone);
        self.anims.subjects.remove(&gone);
        self.anim_cleanup(out, None);
    }

    fn anim_cleanup(&mut self, out: Vec<Event>, except: Option<u8>) {
        self.anims.stats.cleaned += out.len() as u64;
        for ev in out {
            self.anim_send(ev, except);
        }
    }

    /// Sends an animation event to everyone here. Who still waits for an older one about the same entity (or what this one
    /// hangs on), or for that entity itself, gets it after that, so a stop or detach never overtakes its start.
    fn anim_send(&mut self, ev: Event, except: Option<u8>) {
        let Some(who) = subject_of(&ev).map(|e| e.key()) else { return };
        let to = if let Event::Attach { to, .. } = &ev { Some(to.key()) } else { None };
        for p in self.players.values_mut().filter(|p| Some(p.id) != except) {
            let Some(ev) = p.sees_anim(ev.clone()) else { continue };
            let waits = |e: EntityRef| e.key() == who || Some(e.key()) == to;
            if p.backlog.iter().any(|b| if let Event::NetSpawn { net, .. } = b { waits(EntityRef::Net(*net)) } else { subject_of(b).is_some_and(waits) }) {
                p.backlog.push_back(ev);
            } else {
                p.conn.send_event(ev);
            }
        }
    }

    pub fn anim_stats(&self) -> AnimStats {
        self.anims.stats
    }

    /// What this world keeps, for tests and the perf report: entities with something kept.
    pub fn anim_subjects(&self) -> usize {
        self.anims.subjects.len()
    }

    /// What player `id`'s ped (or entity) hangs on, as kept here.
    pub fn anim_attached_to(&self, e: EntityRef) -> Option<EntityRef> {
        self.anims.attached_to(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use revived_net::proto::anim::anim_flags::{LOOP, UPPERBODY};

    fn anim(ped: EntityRef, name: &str, flags: u32, duration_ms: i32) -> Event {
        Event::Anim { id: 1, ped, dict: "d".into(), name: name.into(), blend_in: 8.0, blend_out: 8.0, duration_ms, flags, rate: 1.0 }
    }

    #[test]
    fn full_body_replaces_upper_body_stays_and_one_shots_are_not_replayed() {
        let me = EntityRef::Player(1);
        let mut a = Anims::default();
        a.apply(&anim(me, "walk", LOOP, -1), 0);
        a.apply(&anim(me, "phone", LOOP | UPPERBODY, -1), 0);
        a.apply(&anim(me, "dance", LOOP, -1), 0);
        a.apply(&anim(me, "wave", 0, -1), 0); // one-shot: replaces "dance", isn't kept
        let names: Vec<String> = a.backlog(1).iter().filter_map(|e| if let Event::Anim { name, .. } = e { Some(name.clone()) } else { None }).collect();
        assert_eq!(names, ["phone"]);
        // A timed one replays with the time left, then not at all.
        a.apply(&anim(me, "sit", 0, 5000), 1_000_000);
        let left: Vec<i32> = a.backlog(3_000_000).iter().filter_map(|e| if let Event::Anim { duration_ms, name, .. } = e { (name == "sit").then_some(*duration_ms) } else { None }).collect();
        assert_eq!(left, [3000]);
        assert!(a.backlog(6_100_000).iter().all(|e| !matches!(e, Event::Anim { name, .. } if name == "sit")));
    }

    #[test]
    fn attachment_loops_are_refused_and_backlogs_send_parents_first() {
        let mut a = Anims::default();
        let p = |key| EntityRef::Prop { owner: 1, key, model: 9 };
        let att = |entity, to| Event::Attach { id: 1, entity, to, bone: 0, offset: [0.0; 3], rot: [0.0; 3], flags: 0 };
        a.apply(&att(p(2), p(1)), 0);
        a.apply(&att(p(1), EntityRef::Player(1)), 0);
        assert!(a.would_loop(p(1), p(2)));
        assert!(!a.would_loop(p(3), p(2)));
        let order: Vec<EntityRef> = a.backlog(0).iter().filter_map(|e| if let Event::Attach { entity, .. } = e { Some(entity.key()) } else { None }).collect();
        assert_eq!(order, [p(1).key(), p(2).key()]);
        // Detaching a prop forgets it; whatever hung on the player falls off when it leaves.
        a.apply(&Event::Detach { id: 1, entity: p(2), flags: 0 }, 0);
        assert_eq!(a.subjects.len(), 1);
        let out = a.forget_player(1);
        assert!(out.is_empty() && a.subjects.is_empty());
    }
}
