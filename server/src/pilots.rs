//! SixM v0.2 (protocol 24): a networked aircraft belongs to whoever flies it (docs/sixm/vehicles.md "Who owns an
//! aircraft").
//!
//! An aircraft moves too fast to be simulated by anyone but its pilot's game, so a player who takes the pilot's seat
//! of a network aircraft becomes its owner, as FiveM's docs describe for a vehicle's driver. A player's state names
//! its vehicle's model and place, not its network ID, so the server looks for the nearest network aircraft of that
//! model within [`REACH_M`]. It asks once per flight: a script that gives the aircraft to someone else meanwhile
//! wins, and an aircraft another player here is flying stays theirs. It stays with its last pilot after landing.

use revived_net::proto::{flags, net_kind, veh_class, NetId};

use crate::netid::NetEntity;
use crate::Server;

/// How far a network aircraft may be from where its new pilot says it is (its last owner's copy may lag).
pub const REACH_M: f64 = 15.0;
/// How often pilots without a network aircraft are looked at.
pub const EVERY_US: u64 = 250_000;

fn is_aircraft_of(e: &NetEntity, model: u32) -> bool {
    e.kind == net_kind::VEHICLE && e.model == model && e.vehicle.is_none_or(|v| v.class == veh_class::UNKNOWN || veh_class::is_aircraft(v.class))
}

impl Server {
    /// Gives network aircraft to the players flying them. Called every tick of this world.
    pub(crate) fn pilots_tick(&mut self, now_us: u64) {
        if now_us < self.next_pilots_us {
            return;
        }
        self.next_pilots_us = now_us + EVERY_US;
        let mut looking = Vec::new();
        for p in self.players.values_mut() {
            let flying = p.state.as_ref().and_then(|(_, s)| s.vehicle.filter(|v| v.seat == 0 && v.model != 0 && veh_class::is_aircraft(v.veh_type) && !s.has(flags::DEAD)));
            // Out of the seat, in another aircraft, or its aircraft is gone: the flight is over.
            if p.flying.is_some_and(|net| flying.is_none_or(|v| self.net.get(net).is_none_or(|e| e.model != v.model))) {
                p.flying = None;
            }
            if let (Some(v), None) = (flying, p.flying) {
                looking.push((p.id, v.model, v.pos));
            }
        }
        for (id, model, pos) in looking {
            let taken: Vec<NetId> = self.players.values().filter_map(|p| p.flying).collect();
            let dist2 = |e: &NetEntity| (0..3).map(|i| (e.pos[i] - pos[i]).powi(2)).sum::<f64>();
            let nearest = self
                .net
                .entities()
                .filter(|e| is_aircraft_of(e, model) && !taken.contains(&e.id))
                .map(|e| (dist2(e), e.id))
                .filter(|(d, _)| *d <= REACH_M * REACH_M)
                .min_by(|a, b| a.0.total_cmp(&b.0));
            let Some((_, net)) = nearest else { continue };
            self.players.get_mut(&id).expect("listed above").flying = Some(net);
            if let Some(change) = self.net.set_owner(net, id) {
                self.net_changes(&[change]);
            }
        }
    }
}
