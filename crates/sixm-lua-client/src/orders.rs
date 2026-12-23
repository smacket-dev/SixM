//! SixM v0.4 (protocol 31): what the server's scripts have this player's own game do (`SetEntityCoords` on its ped,
//! `SetPlayerModel`, `TaskWarpPedIntoVehicle`...; docs/sixm/player-control.md), through [`GameHost`].
//!
//! Orders are carried out one after the other, in the order the server gave them. One counts as done when the game
//! shows it, because the player's states then tell the server that they were read after it: a teleport named too early
//! would let a place from before it through. One the game can't do is refused with a reason and is over too.
//!
//! Only decisions here, no game calls, so the mock game tests them.

use std::collections::VecDeque;

use revived_net::proto::order::refuse;
use revived_net::proto::{flags, Event, PlayerOrder, PlayerState};

use crate::host::{Entity, Feature, GameHost, HostError, LOCAL_PED};

/// A call that fails (the game is loading, say) is made again for this long.
const RETRY_MS: u64 = 3_000;
/// The game has this long to show what it was asked, once nothing holds it up.
const SHOW_MS: u64 = 1_000;
/// A write the game thread never came to.
const UNSEEN_MS: u64 = 5_000;
/// How long a warp waits for its vehicle to be in this game, and then for the seat.
const VEHICLE_MS: u64 = 10_000;
/// The longest model change.
const MODEL_MS: u64 = 20_000;
/// The player stands at a teleport's place: the ground there may be a few metres off the height asked for.
const AT_PLACE_M: f64 = 10.0;

enum Step {
    Wait,
    Done,
    Refused(u8, String),
}

struct Waiting {
    rev: u16,
    order: PlayerOrder,
    /// A later one makes it pointless.
    skip: bool,
    since_ms: Option<u64>,
    /// The write that carries it out, and when nothing held it up any more.
    asked: Option<(u64, u64)>,
}

#[derive(Default)]
pub(crate) struct Orders {
    on: bool,
    queue: VecDeque<Waiting>,
    done: u16,
    /// What the server's orders left behind in this game: undone when the session ends.
    frozen: bool,
    no_control: bool,
    model: bool,
    undo: bool,
}

fn off(why: String) -> Step {
    Step::Refused(refuse::OFF, why)
}

fn failed(why: impl Into<String>) -> Step {
    Step::Refused(refuse::FAILED, why.into())
}

fn not_now(why: &str) -> Step {
    Step::Refused(refuse::NOT_NOW, why.into())
}

impl Orders {
    /// A session began (`on`) or ended.
    pub(crate) fn reset(&mut self, on: bool) {
        self.queue.clear();
        (self.on, self.done) = (on, 0);
        self.undo = self.frozen || self.no_control || self.model;
    }

    /// The newest order behind this game, for the states read from now on.
    pub(crate) fn done(&self) -> u16 {
        self.done
    }

    pub(crate) fn on_event(&mut self, ev: &Event) {
        let Event::PlayerOrder { rev, order } = ev else { return };
        if !self.on {
            return;
        }
        for w in &mut self.queue {
            // One under way ends early only where the next one takes over what it started.
            let takes_over = matches!(order, PlayerOrder::Coords { .. } | PlayerOrder::Model { .. });
            let forgotten = *order == PlayerOrder::ForgetWarps && matches!(w.order, PlayerOrder::Warp { .. });
            w.skip |= forgotten || (order.replaces(&w.order) && (w.asked.is_none() || takes_over));
        }
        self.queue.push_back(Waiting { rev: *rev, order: *order, skip: false, since_ms: None, asked: None });
    }

    /// Once a frame, before scripts run.
    pub(crate) fn tick(&mut self, host: &mut dyn GameHost, now_ms: u64, out: &mut Vec<Event>) {
        if self.undo {
            self.undo = !self.let_go(host);
            if self.undo {
                return; // what the last session left comes off before this one begins
            }
        }
        while let Some(w) = self.queue.front_mut() {
            let step = if w.skip { Step::Done } else { step(w, host, now_ms) };
            let rev = w.rev;
            // From when the game was asked: the session may end before it shows.
            if w.asked.is_some() {
                match w.order {
                    PlayerOrder::Freeze { on } => self.frozen = on,
                    PlayerOrder::Control { on, .. } => self.no_control = !on,
                    PlayerOrder::Model { .. } => self.model = true,
                    _ => {}
                }
            }
            match step {
                Step::Wait => return,
                Step::Done => {}
                Step::Refused(why, mut text) => {
                    while text.len() > revived_net::proto::order::MAX_ORDER_WHY {
                        text.pop();
                    }
                    out.push(Event::PlayerOrderRefused { rev, why, text });
                }
            }
            self.done = rev;
            self.queue.pop_front();
        }
    }

    /// The session is over: nothing the server did to the player outlives it.
    /// False if the game can't yet (it is loading, or the player is dead): asked again next frame.
    fn let_go(&mut self, host: &mut dyn GameHost) -> bool {
        let still = |r: Result<(), HostError>| matches!(r, Err(HostError::Failed(_)));
        self.frozen = self.frozen && still(host.freeze(LOCAL_PED, false));
        self.no_control = self.no_control && still(host.set_player_control(true, 0));
        self.model = self.model && still(host.set_player_model(None));
        !(self.frozen || self.no_control || self.model)
    }
}

fn step(w: &mut Waiting, host: &mut dyn GameHost, now_ms: u64) -> Step {
    let needs = match w.order {
        PlayerOrder::Coords { .. } | PlayerOrder::Heading { .. } => Feature::Entities,
        PlayerOrder::Freeze { .. } => Feature::Freeze,
        PlayerOrder::Velocity { .. } => Feature::Velocity,
        PlayerOrder::Model { .. } => Feature::PlayerModel,
        PlayerOrder::Warp { .. } => Feature::NetVehicles,
        PlayerOrder::Leave { .. } => Feature::LeaveVehicle,
        PlayerOrder::Control { .. } => Feature::PlayerControl,
        PlayerOrder::ForgetWarps => return Step::Done,
    };
    if let Err(why) = host.feature(needs) {
        return off(why);
    }
    // Loading, or dead: what still makes sense in the next life waits for it.
    let me = host.local_player();
    let dead = me.is_some_and(|p| p.has(flags::DEAD)) || host.local_body().is_some_and(|b| b.dead);
    if dead && matches!(w.order, PlayerOrder::Velocity { .. } | PlayerOrder::Warp { .. } | PlayerOrder::Leave { .. }) {
        return not_now("the player is dead");
    }
    let Some(me) = me.filter(|_| !dead) else {
        (w.since_ms, w.asked) = (None, None);
        return Step::Wait;
    };
    let since = *w.since_ms.get_or_insert(now_ms);
    match w.asked {
        None => ask(w, host, &me, now_ms, since),
        Some((seq, at_ms)) => shown(w, host, &me, now_ms, seq, at_ms),
    }
}

fn ask(w: &mut Waiting, host: &mut dyn GameHost, me: &PlayerState, now_ms: u64, since: u64) -> Step {
    let r = match w.order {
        PlayerOrder::Coords { pos } => host.set_coords(LOCAL_PED, pos),
        PlayerOrder::Heading { degrees } => host.set_heading(LOCAL_PED, f64::from(degrees)),
        PlayerOrder::Freeze { on } => host.freeze(LOCAL_PED, on),
        PlayerOrder::Velocity { vel } => host.set_velocity(LOCAL_PED, vel.map(f64::from)),
        PlayerOrder::Model { model } if me.model == model => return Step::Done,
        PlayerOrder::Model { .. } if me.vehicle.is_some() => return not_now("the player is in a vehicle"),
        PlayerOrder::Model { model } => host.set_player_model(Some(u64::from(model))),
        PlayerOrder::Warp { net, seat } => match host.net_entity(net) {
            Some(vehicle) => host.enter_vehicle(LOCAL_PED, vehicle, i32::from(seat), true),
            None if now_ms.saturating_sub(since) < VEHICLE_MS => return Step::Wait,
            None => return not_now("the vehicle isn't near enough to be in this player's game"),
        },
        PlayerOrder::Leave { .. } if me.vehicle.is_none() => return Step::Done,
        PlayerOrder::Leave { flags } => host.leave_vehicle(LOCAL_PED, flags),
        PlayerOrder::Control { on, flags } => host.set_player_control(on, flags),
        PlayerOrder::ForgetWarps => Ok(()),
    };
    match r {
        Ok(()) => {
            w.asked = Some((host.last_write(), now_ms));
            Step::Wait
        }
        Err(HostError::Unsupported(why)) => off(why),
        Err(HostError::Failed(_)) if now_ms.saturating_sub(since) < RETRY_MS => Step::Wait,
        Err(HostError::Failed(why)) => failed(why),
    }
}

/// Whether the game shows what it was asked.
fn shown(w: &mut Waiting, host: &dyn GameHost, me: &PlayerState, now_ms: u64, seq: u64, at_ms: u64) -> Step {
    let waited = now_ms.saturating_sub(at_ms);
    let hold = |w: &mut Waiting| {
        w.asked = Some((seq, now_ms));
        Step::Wait
    };
    let seen = host.local_body().is_none_or(|b| b.seen >= seq);
    match w.order {
        PlayerOrder::Coords { pos } => {
            // It ends by itself when the place doesn't load.
            if host.travelling() {
                return hold(w);
            }
            let near = (me.pos[0] - pos[0]).hypot(me.pos[1] - pos[1]) <= AT_PLACE_M && (me.pos[2] - pos[2]).abs() <= AT_PLACE_M;
            match (near, waited < SHOW_MS) {
                (true, _) => Step::Done,
                (false, true) => Step::Wait,
                (false, false) => failed("the place didn't load, or has no ground near that height"),
            }
        }
        PlayerOrder::Model { model } => {
            if me.model == model {
                return Step::Done;
            }
            let started = w.since_ms.unwrap_or(at_ms);
            if host.changing_model() && now_ms.saturating_sub(started) < MODEL_MS {
                return hold(w);
            }
            if waited < SHOW_MS {
                return Step::Wait;
            }
            failed("the game didn't change the player's model")
        }
        PlayerOrder::Warp { net, .. } => {
            let sits_in = host.entity(LOCAL_PED).map_or(0, |e| e.vehicle);
            let there = |v: Entity| v != 0 && v == sits_in;
            if seen && me.vehicle.is_some() && host.net_entity(net).is_some_and(there) {
                Step::Done
            } else if waited < VEHICLE_MS {
                Step::Wait
            } else {
                failed("the player didn't get into the vehicle (the seat may be taken)")
            }
        }
        _ if seen => Step::Done,
        _ if waited < UNSEEN_MS => Step::Wait,
        _ => failed("the game didn't take it"),
    }
}
