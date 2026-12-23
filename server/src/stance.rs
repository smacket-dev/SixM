//! SixM v0.2 (protocol 24): who sits where, and what is fitted to the weapon each player holds
//! (docs/sixm/stance.md).
//!
//! A player's game reports both when they change (`Event::Sit`, `Event::WeaponLook`). The server keeps the newest
//! per player, passes changes to the others in the same world, and tells late joiners and players of a world
//! someone is moved to. Crouching, cover and drive-bys need no keeping: they are flags in every `State`.
//!
//! The dead and players in vehicles don't sit, whatever their game last said.

use revived_net::proto::{flags, Event, PlayerState};

use crate::combat::Bucket;
use crate::Server;

/// Changes (of both kinds together) one player may make a second, on average, and in a burst.
pub const STANCE_RATE: f64 = 5.0;
pub const STANCE_BURST: f64 = 15.0;

/// What the server keeps of one player. Moves with it between worlds.
#[derive(Debug)]
pub(crate) struct Stance {
    /// The scenario type it sits in, 0 = none.
    sitting: u32,
    /// The weapon it last reported and the items on it.
    look: Option<(u32, Vec<u32>)>,
    rate: Bucket,
}

impl Default for Stance {
    fn default() -> Self {
        Self { sitting: 0, look: None, rate: Bucket::new(STANCE_BURST) }
    }
}

impl Stance {
    /// What someone who doesn't know player `id` yet has to be told.
    pub(crate) fn roster(&self, id: u8) -> Vec<Event> {
        let sit = (self.sitting != 0).then_some(Event::Sit { id, scenario: self.sitting });
        let look = self.look.clone().map(|(weapon, items)| Event::WeaponLook { id, weapon, items });
        sit.into_iter().chain(look).collect()
    }
}

/// Counters for tests and reports.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StanceStats {
    pub relayed: u64,
    /// Over the rate, or sitting while dead or in a vehicle.
    pub refused: u64,
}

impl Server {
    pub(crate) fn sit_report(&mut self, id: u8, scenario: u32, now_us: u64) {
        let Some(p) = self.players.get_mut(&id) else { return };
        if p.stance.sitting == scenario {
            return;
        }
        // Getting up is always believed: a player left sitting on every other screen is worse than one event.
        let seated_in_car = p.state.is_some_and(|(_, s)| s.has(flags::IN_VEHICLE));
        if scenario != 0 && (!p.fighter.alive() || seated_in_car || !p.stance.rate.take(now_us, STANCE_RATE, STANCE_BURST)) {
            self.stance_stats.refused += 1;
            return;
        }
        self.set_sitting(id, scenario);
    }

    fn set_sitting(&mut self, id: u8, scenario: u32) {
        let Some(p) = self.players.get_mut(&id).filter(|p| p.stance.sitting != scenario) else { return };
        p.stance.sitting = scenario;
        self.stance_stats.relayed += 1;
        self.broadcast(Event::Sit { id, scenario }, Some(id));
    }

    pub(crate) fn weapon_look_report(&mut self, id: u8, weapon: u32, mut items: Vec<u32>, now_us: u64) {
        items.sort_unstable();
        items.dedup();
        items.retain(|i| *i != 0);
        let Some(p) = self.players.get_mut(&id) else { return };
        let new = Some((weapon, items));
        if weapon == 0 || p.stance.look == new {
            return;
        }
        if !p.stance.rate.take(now_us, STANCE_RATE, STANCE_BURST) {
            self.stance_stats.refused += 1; // its game says it again within 10 s
            return;
        }
        p.stance.look = new.clone();
        self.stance_stats.relayed += 1;
        if let Some((weapon, items)) = new {
            self.broadcast(Event::WeaponLook { id, weapon, items }, Some(id));
        }
    }

    /// Player `id`'s newest `State`: nobody sits at a spot in the world and in a vehicle at once.
    pub(crate) fn stance_state(&mut self, id: u8, s: &PlayerState) {
        if s.has(flags::IN_VEHICLE) {
            self.set_sitting(id, 0);
        }
    }

    pub(crate) fn stance_died(&mut self, id: u8) {
        self.set_sitting(id, 0);
    }

    /// Player `id` was moved to this world: the others here learn how it sits and what it holds.
    pub(crate) fn stance_bring(&mut self, id: u8) {
        let Some(p) = self.players.get(&id) else { return };
        for ev in p.stance.roster(id) {
            self.broadcast(ev, Some(id));
        }
    }

    /// Player `id`'s game restarted: it stands, and says again what it holds.
    pub(crate) fn stance_restarted(&mut self, id: u8) {
        self.set_sitting(id, 0);
        if let Some(p) = self.players.get_mut(&id) {
            p.stance.look = None;
        }
    }

    /// The scenario type player `id` sits in, 0 = none, and the weapon it reported with what is on it.
    pub fn player_stance(&self, id: u8) -> Option<(u32, Option<(u32, Vec<u32>)>)> {
        let p = self.world(self.world_of(id)?)?.players.get(&id)?;
        Some((p.stance.sitting, p.stance.look.clone()))
    }
}
