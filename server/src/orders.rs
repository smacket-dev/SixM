//! SixM v0.4 (protocol 31): what server scripts have a player's own game do (`SetEntityCoords` on its ped,
//! `SetPlayerModel`, `TaskWarpPedIntoVehicle`...; docs/sixm/player-control.md).
//!
//! A player's game owns its ped, so the server can only ask. It sends one player's orders to that player alone, in
//! the order scripts gave them, each under a revision; the game's states name the newest one behind it. Until a
//! teleport is behind the game, its reports are from before it: the server keeps the player at the target instead, for
//! scripts and for the other players. The cheat checks see the raw reports, and let exactly one jump through per
//! teleport, to its target.

use std::collections::{BTreeMap, VecDeque};

use revived_net::proto::order::{next_rev, reached, refuse, PlayerOrder};
use revived_net::proto::{flags, net_kind, Event, NetId, PlayerState};

use crate::{LogLine, Player, Server, Settling};

/// Orders on their way to one game at once. More wait here, where a newer one of the same kind takes their place.
const IN_FLIGHT: usize = 8;
/// A living player's game that carries nothing out for this long isn't waited for any more: its reports count again.
pub const STUCK_US: u64 = 20_000_000;
/// Teleports asked for again and again, none of which gets the player there, hold it at their target for this long.
const HOLD_US: u64 = 30_000_000;
/// The most time one report counts for: a paused or lagging game sends none and isn't at fault.
const REPORT_US: u64 = 5_000_000;
/// The player got to a teleport's place if its game is through with it and it is this near.
const THERE_M: f64 = 50.0;
/// The same function's refusals by one player's game are logged this often.
const LOG_EVERY_US: u64 = 5_000_000;
/// A velocity from a script allows its speed for this long after the game took it.
const THROWN_US: u64 = 10_000_000;
/// Settled orders remembered for a refusal that arrives after the state that settled it.
const REMEMBERED: usize = 16;
/// A teleport the game was through with may still show this much later: a newer one took over just as it landed.
const LATE_US: u64 = 3_000_000;
/// How far the network vehicle a player sits in may be from where it says its vehicle is.
const SEAT_REACH_M: f64 = 15.0;
/// How often players' vehicles are looked up.
const SEATS_EVERY_US: u64 = 250_000;

#[derive(Clone, Debug)]
struct Entry {
    /// 0 until sent.
    rev: u16,
    order: PlayerOrder,
    resource: String,
    /// Where it puts the player.
    place: Option<[f64; 3]>,
    /// The cheat check let its jump through already.
    arrived: bool,
    refused: bool,
    /// When the game had it behind it; 0 before.
    settled_us: u64,
    /// How long the living player's game has reported without doing it, while it was the next in line.
    waited_us: u64,
    /// That took [`STUCK_US`]: it neither holds the player nor lets a jump through any more.
    expired: bool,
    /// What it took the place of, for when it is refused.
    before: Lasting,
}

/// What scripts want of a player until it leaves.
#[derive(Clone, Debug, Default)]
struct Lasting {
    frozen: bool,
    no_control: Option<u32>,
    model: Option<(u32, String)>,
}

/// One player's orders. Lives in its `Player` and moves with it between worlds.
#[derive(Debug, Default)]
pub struct Orders {
    last_rev: u16,
    queue: VecDeque<Entry>,
    sent: VecDeque<Entry>,
    settled: VecDeque<Entry>,
    /// When the game last reported.
    reported_us: u64,
    /// How long teleports have held the player since it last got to one's place, or died.
    held_us: u64,
    /// Functions this session's game can't do, and why.
    off: BTreeMap<&'static str, String>,
    logged: BTreeMap<&'static str, u64>,
    lasting: Lasting,
    /// The network vehicle it sits in, and the last one it sat in.
    seat: Option<NetId>,
    last_seat: Option<NetId>,
}

impl Orders {
    fn waiting(&self) -> impl DoubleEndedIterator<Item = &Entry> {
        self.sent.iter().chain(&self.queue).filter(|e| !e.refused)
    }

    /// The place the player is on its way to.
    fn target(&self) -> Option<[f64; 3]> {
        if self.held_us >= HOLD_US {
            return None;
        }
        self.waiting().rev().filter(|e| !e.expired).find_map(|e| e.place)
    }

    fn heading(&self) -> Option<f32> {
        self.waiting().rev().filter(|e| !e.expired).find_map(|e| match e.order {
            PlayerOrder::Heading { degrees } => Some(degrees),
            _ => None,
        })
    }

    /// Puts the target of a teleport still under way over a report from before it.
    pub(crate) fn hold(&self, s: &mut PlayerState) {
        if s.has(flags::DEAD) {
            return; // the dead stay where they lie until they live again
        }
        if let Some(to) = self.target() {
            if let Some(v) = &mut s.vehicle {
                for i in 0..3 {
                    v.pos[i] += to[i] - s.pos[i];
                }
                (v.vel, v.angvel) = ([0.0; 3], [0.0; 3]);
            }
            s.pos = to;
            s.vel = [0.0; 3];
        }
        if let Some(d) = self.heading() {
            s.heading = d.to_radians();
        }
    }

    pub(crate) fn holds_place(&self) -> bool {
        self.target().is_some()
    }

    fn enqueue(&mut self, order: PlayerOrder, resource: &str, place: Option<[f64; 3]>) {
        let mut before = self.lasting.clone();
        self.queue.retain(|e| {
            let replaced = order.replaces(&e.order);
            if replaced {
                before = e.before.clone(); // never sent: what was there before it still is
            }
            !replaced
        });
        self.queue.push_back(Entry { rev: 0, order, resource: resource.to_owned(), place, arrived: false, refused: false, settled_us: 0, waited_us: 0, expired: false, before });
        match order {
            PlayerOrder::Freeze { on } => self.lasting.frozen = on,
            PlayerOrder::Control { on, flags } => self.lasting.no_control = (!on).then_some(flags),
            PlayerOrder::Model { model } => self.lasting.model = Some((model, resource.to_owned())),
            _ => {}
        }
    }

    /// May a line about `function` be logged now?
    fn may_log(&mut self, function: &'static str, now_us: u64) -> bool {
        if self.logged.get(function).is_some_and(|t| now_us.saturating_sub(*t) < LOG_EVERY_US) {
            return false;
        }
        self.logged.insert(function, now_us);
        true
    }

    /// The vehicles it is still to be put into.
    pub(crate) fn warps(&self) -> Vec<NetId> {
        self.sent.iter().chain(&self.queue).filter_map(|e| if let PlayerOrder::Warp { net, .. } = e.order { Some(net) } else { None }).collect()
    }

    pub(crate) fn warps_to(&self, net: NetId) -> bool {
        self.sent.iter().chain(&self.queue).any(|e| !e.refused && matches!(e.order, PlayerOrder::Warp { net: n, .. } if n == net))
    }

    /// A new session of the same player (its game restarted or came back): scripts don't hear of it, so what lasts
    /// and what wasn't carried out goes to the new game, in its old order.
    pub(crate) fn restart(&mut self) {
        let old = std::mem::take(self);
        let waiting: Vec<Entry> = old.sent.into_iter().chain(old.queue).filter(|e| !e.refused && e.order != PlayerOrder::ForgetWarps).collect();
        if let Some((model, res)) = old.lasting.model {
            self.enqueue(PlayerOrder::Model { model }, &res, None);
        }
        if let Some(flags) = old.lasting.no_control {
            self.enqueue(PlayerOrder::Control { on: false, flags }, "server", None);
        }
        // Held already: also while a teleport puts it in the air.
        if old.lasting.frozen && !waiting.iter().any(|e| matches!(e.order, PlayerOrder::Freeze { .. })) {
            self.enqueue(PlayerOrder::Freeze { on: true }, "server", None);
        }
        for e in waiting {
            self.enqueue(e.order, &e.resource, e.place);
        }
    }

    /// The player leaves its routing bucket: its vehicles stay behind. What to tell the game before the new world's
    /// entities, whose network ids may be the same.
    fn leave_world(&mut self) -> Option<Event> {
        (self.seat, self.last_seat) = (None, None);
        let warp = |e: &Entry| matches!(e.order, PlayerOrder::Warp { .. });
        self.queue.retain(|e| !warp(e));
        if !self.sent.iter().any(warp) {
            return None;
        }
        self.sent.iter_mut().filter(|e| warp(e)).for_each(|e| e.place = None);
        self.enqueue(PlayerOrder::ForgetWarps, "server", None);
        let e = self.queue.pop_back()?;
        Some(self.send(e))
    }

    fn send(&mut self, mut e: Entry) -> Event {
        self.last_rev = next_rev(self.last_rev);
        e.rev = self.last_rev;
        let ev = Event::PlayerOrder { rev: e.rev, order: e.order };
        self.sent.push_back(e);
        ev
    }
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
}

fn dist_xy(a: [f64; 3], b: [f64; 3]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// A game's words in the server's log: one line, no control characters.
pub(crate) fn plain(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect::<String>().trim().to_owned()
}

/// What scripts read of a player beside its place (`IsEntityPositionFrozen`, `GetEntityModel`, `GetVehiclePedIsIn`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Controlled {
    pub frozen: bool,
    pub model: u32,
    pub seat: Option<NetId>,
    pub last_seat: Option<NetId>,
}

impl Server {
    /// A server script's order for player `id`, wherever it is. A warp's vehicle must be in the player's world.
    /// False if there is no such player, the order is out of range, or its vehicle isn't there.
    pub fn order_player(&mut self, id: u8, order: PlayerOrder, resource: &str, now_us: u64) -> bool {
        if !order.valid() || order == PlayerOrder::ForgetWarps {
            return false;
        }
        let Some(bucket) = self.world_of(id) else { return false };
        self.world_mut(bucket).order_local(id, order, resource, now_us)
    }

    fn order_local(&mut self, id: u8, order: PlayerOrder, resource: &str, now_us: u64) -> bool {
        let place = match order {
            PlayerOrder::Coords { pos } => Some(pos),
            PlayerOrder::Warp { net, .. } => match self.net.get(net) {
                Some(e) if e.kind == net_kind::VEHICLE => Some(e.pos),
                _ => return false,
            },
            _ => None,
        };
        let Some(p) = self.players.get_mut(&id) else { return false };
        let o = &mut p.orders;
        let function = order.function();
        if let Some(why) = o.off.get(function).cloned() {
            if o.may_log(function, now_us) {
                self.log.push(LogLine::Order { text: format!("[{resource}] {function} for player #{id} ({}) did nothing: {why}", p.name) });
            }
            return true;
        }
        // Scripts may say these every tick; one on its way is enough.
        let lasts = matches!(order, PlayerOrder::Freeze { .. } | PlayerOrder::Control { .. });
        if lasts && o.waiting().rev().find(|e| order.replaces(&e.order)).is_some_and(|e| e.order == order) {
            return true;
        }
        o.enqueue(order, resource, place);
        if let PlayerOrder::Warp { net, .. } = order {
            self.ask_for(id, net, now_us); // SixM: ahead of the order
        }
        self.orders_hold(id);
        true
    }

    /// Sends waiting orders, once the player has the world they may refer to. Called every tick of this world.
    pub(crate) fn orders_tick(&mut self, now_us: u64) {
        let look = now_us >= self.next_seats_us;
        if look {
            self.next_seats_us = now_us + SEATS_EVERY_US;
        }
        for p in self.players.values_mut() {
            while !matches!(p.settling, Settling::Sending(_)) && p.orders.sent.len() < IN_FLIGHT {
                let vehicle = p.orders.queue.front().and_then(|e| if let PlayerOrder::Warp { net, .. } = e.order { Some(net) } else { None });
                if vehicle.is_some_and(|net| p.awaits_spawn(net)) {
                    break;
                }
                let Some(e) = p.orders.queue.pop_front() else { break };
                let vel = if let PlayerOrder::Velocity { vel } = e.order { Some(vel) } else { None };
                let ev = p.orders.send(e);
                if let Some(vel) = vel {
                    p.watch.thrown(p.orders.last_rev, f64::from(vel[0].hypot(vel[1])), now_us + STUCK_US);
                }
                p.conn.send_event(ev);
            }
            if look {
                seat_of(p, &self.net);
            }
        }
    }

    /// Player `id`'s game says in `raw` that it has everything up to `rev` behind it. Called before the cheat checks.
    pub(crate) fn orders_state(&mut self, id: u8, rev: u16, raw: &PlayerState, now_us: u64) {
        let Some(p) = self.players.get_mut(&id) else { return };
        let o = &mut p.orders;
        let known = o.sent.back().is_some_and(|last| reached(last.rev, rev));
        // One jump per order to the order's place, whether or not the game says that it is through with it yet.
        if let Some((reach, from)) = p.watch.jump(&self.cfg.anticheat, raw.pos, now_us) {
            let late = o.settled.iter_mut().filter(|e| now_us.saturating_sub(e.settled_us) < LATE_US);
            let to = o.sent.iter_mut().chain(late).filter(|e| !e.arrived && !e.refused && !e.expired).find(|e| {
                // Before the game says that it is through, a stutter on the way elsewhere isn't the teleport.
                let through = known && reached(rev, e.rev);
                let there = |place: [f64; 3]| {
                    let d = dist_xy(raw.pos, place);
                    d <= reach && (through || d < (from[0] - place[0]).hypot(from[1] - place[1]))
                };
                let vehicle = match e.order {
                    PlayerOrder::Warp { net, .. } => self.net.get(net).map(|e| e.pos),
                    _ => None,
                };
                e.place.is_some_and(there) || e.place.and(vehicle).is_some_and(there)
            });
            if let Some(e) = to {
                e.arrived = true;
                o.held_us = 0;
                p.watch.reset_motion();
            }
        }
        while known && o.sent.front().is_some_and(|e| reached(rev, e.rev)) {
            let mut e = o.sent.pop_front().expect("checked above");
            e.settled_us = now_us;
            if e.place.is_some_and(|to| dist_xy(raw.pos, to) <= THERE_M) {
                o.held_us = 0;
            }
            match e.order {
                PlayerOrder::Velocity { vel } if !e.refused => p.watch.thrown(e.rev, f64::from(vel[0].hypot(vel[1])), now_us + THROWN_US),
                PlayerOrder::Warp { net, .. } if raw.vehicle.is_some_and(|v| self.net.get(net).is_some_and(|e| e.model == v.model)) => {
                    (o.seat, o.last_seat) = (Some(net), Some(net));
                }
                _ => {}
            }
            if o.settled.len() == REMEMBERED {
                o.settled.pop_front();
            }
            o.settled.push_back(e);
        }
        // Counted only from what the server holds, not from what the game says of its life: a changed game could stay
        // at a teleport's target for the others and roam unseen.
        let since = now_us.saturating_sub(std::mem::replace(&mut o.reported_us, now_us)).min(REPORT_US);
        if !p.fighter.alive() {
            o.held_us = 0;
            return;
        }
        if o.holds_place() {
            o.held_us += since;
            if o.held_us >= HOLD_US {
                let text = format!("player #{id} ({}) got to none of the places scripts sent it to in {} s: its own reports count again", p.name, HOLD_US / 1_000_000);
                self.log.push(LogLine::Order { text });
            }
        }
        if let Some(e) = o.sent.iter_mut().chain(&mut o.queue).find(|e| !e.refused && !e.expired) {
            e.waited_us += since;
            if e.waited_us >= STUCK_US {
                e.expired = true;
                let text = format!("[{}] {} for player #{id} ({}): its game hasn't done it in {} s", e.resource, e.order.function(), p.name, STUCK_US / 1_000_000);
                self.log.push(LogLine::Order { text });
            }
        }
    }

    /// Keeps player `id` where its orders put it, over the report just stored. True while a teleport is under way.
    pub(crate) fn orders_hold(&mut self, id: u8) -> bool {
        let Some(p) = self.players.get_mut(&id).filter(|p| p.fighter.alive()) else { return false };
        if let Some((_, s)) = &mut p.state {
            p.orders.hold(s);
        }
        p.orders.holds_place()
    }

    /// Player `id`'s game didn't carry order `rev` out.
    pub(crate) fn order_refused(&mut self, id: u8, rev: u16, why: u8, text: &str, now_us: u64) {
        let Some(p) = self.players.get_mut(&id) else { return };
        let o = &mut p.orders;
        let Some(e) = o.sent.iter_mut().chain(&mut o.settled).find(|e| e.rev == rev && !e.refused) else { return };
        e.refused = true;
        let (order, resource, before) = (e.order, e.resource.clone(), e.before.clone());
        let function = order.function();
        // The one before it still counts, unless a newer call of the same kind stands on its own.
        let newer = |e: &&mut Entry| (e.rev == 0 || !reached(rev, e.rev)) && order.replaces(&e.order);
        let lasting = match o.settled.iter_mut().chain(&mut o.sent).chain(&mut o.queue).find(newer) {
            Some(e) => &mut e.before,
            None => &mut o.lasting,
        };
        match order {
            PlayerOrder::Freeze { .. } => lasting.frozen = before.frozen,
            PlayerOrder::Control { .. } => lasting.no_control = before.no_control,
            PlayerOrder::Model { .. } => lasting.model = before.model,
            PlayerOrder::Velocity { .. } => p.watch.not_thrown(rev),
            _ => {}
        }
        let text = match plain(text) {
            t if t.is_empty() => "its game gave no reason".to_owned(),
            t => t,
        };
        let line = format!("[{resource}] {function} for player #{id} ({}) did nothing: {text}", p.name);
        if why == refuse::OFF {
            o.off.insert(function, text);
            o.queue.retain(|e| e.order.function() != function);
        }
        if o.may_log(function, now_us) {
            self.log.push(LogLine::Order { text: line });
        }
    }

    /// What scripts may read of player `id`'s ped, and its routing bucket.
    pub fn controlled(&self, id: u8) -> Option<(u8, Controlled)> {
        let bucket = self.world_of(id)?;
        let p = self.world(bucket)?.players.get(&id)?;
        let o = &p.orders;
        let model = o.waiting().rev().find_map(|e| if let PlayerOrder::Model { model } = e.order { Some(model) } else { None });
        let model = model.or(p.state.map(|(_, s)| s.model)).unwrap_or(0);
        Some((bucket, Controlled { frozen: o.lasting.frozen, model, seat: o.seat, last_seat: o.last_seat }))
    }

    /// Orders of player `id` its game hasn't got behind it.
    pub fn orders_waiting(&self, id: u8) -> usize {
        self.world_of(id).and_then(|b| self.world(b)?.players.get(&id)).map_or(0, |p| p.orders.waiting().count())
    }
}

impl Player {
    /// Leaves its world: tells the game to forget warps into this world's vehicles.
    pub(crate) fn orders_leave(&mut self) {
        if let Some(ev) = self.orders.leave_world() {
            self.conn.send_event(ev);
        }
    }
}

/// A state names a vehicle's model and place, not its network id: the vehicle a player sat in already, or the nearest of
/// that model.
fn seat_of(p: &mut Player, net: &crate::netid::Registry) {
    if p.position_receipts == 0 {
        return;
    }
    let Some(v) = p.state.and_then(|(_, s)| s.vehicle) else {
        p.orders.seat = None;
        return;
    };
    if p.orders.holds_place() {
        return; // it is on its way: the place isn't its own
    }
    let near = |e: &crate::netid::NetEntity| e.kind == net_kind::VEHICLE && e.model == v.model && dist(e.pos, v.pos) <= SEAT_REACH_M;
    if p.orders.seat.and_then(|n| net.get(n)).is_some_and(near) {
        return;
    }
    let found = net.entities().filter(|e| near(e)).min_by(|a, b| dist(a.pos, v.pos).total_cmp(&dist(b.pos, v.pos))).map(|e| e.id);
    p.orders.seat = found;
    p.orders.last_seat = found.or(p.orders.last_seat);
}
