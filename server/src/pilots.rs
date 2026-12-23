//! SixM v0.2 (protocol 24): a networked aircraft belongs to whoever flies it (docs/sixm/vehicles.md "Who owns an
//! aircraft").
//!
//! An aircraft moves too fast to be simulated by anyone but its pilot's game, so a player who takes the pilot's seat
//! of a network aircraft becomes its owner, as FiveM's docs describe for a vehicle's driver. A player's state names
//! its vehicle's model and place, not its network ID, so the server looks for the nearest network aircraft of that
//! model within [`REACH_M`]. It looks only in the first [`BOARDING_US`] after the player sat down, so flying past a
//! parked aircraft takes nothing, and finds at most one per flight: a script that gives the aircraft to someone else
//! meanwhile wins (a warp straight into another aircraft of the same model counts as the same flight).
//!
//! The player's word isn't enough: the vehicle must be known as an aircraft from its owner or a script (one made by
//! `CreateVehicle` with no class isn't until then), the player itself has to be there, where the speed and teleport
//! checks watch it, and whoever sat at the controls first keeps it. It stays with its last pilot after landing.

use std::collections::BTreeMap;

use revived_net::proto::{flags, net_kind, veh_class, NetId};

use crate::netid::{NetEntity, MAX_PER_OWNER};
use crate::Server;

/// How far a network aircraft may be from where its new pilot says it is (its last owner's copy may lag).
pub const REACH_M: f64 = 15.0;
/// How far a pilot may be from its own aircraft's origin (a big plane's cockpit is well ahead of it).
const COCKPIT_M: f64 = 25.0;
/// How long after taking one over a player may take over another.
const AGAIN_US: u64 = 2_000_000;
/// How long after sitting down a player's aircraft is looked for.
const BOARDING_US: u64 = 5_000_000;
/// How often pilots without a network aircraft are looked at.
pub const EVERY_US: u64 = 250_000;

fn dist2(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum()
}

fn is_aircraft_of(e: &NetEntity, model: u32) -> bool {
    e.kind == net_kind::VEHICLE && e.model == model && e.vehicle.is_some_and(|v| veh_class::is_aircraft(v.class))
}

/// A player at the controls of something.
struct Sitting {
    id: u8,
    model: u32,
    pos: [f64; 3],
    since_us: u64,
}

impl Server {
    /// Gives network aircraft to the players flying them. Called every tick of this world.
    pub(crate) fn pilots_tick(&mut self, now_us: u64) {
        if now_us < self.next_pilots_us {
            return;
        }
        self.next_pilots_us = now_us + EVERY_US;
        let (mut sitting, mut looking) = (Vec::new(), Vec::new());
        for p in self.players.values_mut() {
            // Only what this session sent since it joined, restarted or changed worlds.
            let state = p.state.as_ref().filter(|_| p.position_receipts > 0);
            let seat = state.and_then(|(_, s)| {
                s.vehicle.filter(|v| v.seat == 0 && v.model != 0 && !s.has(flags::DEAD) && dist2(s.pos, v.pos) <= COCKPIT_M * COCKPIT_M)
            });
            p.controls = seat.map(|v| p.controls.filter(|(m, _)| *m == v.model).unwrap_or((v.model, now_us)));
            // Out of the seat, in another aircraft, or its aircraft is gone: the flight is over.
            if p.flying.is_some_and(|net| seat.is_none_or(|v| self.net.get(net).is_none_or(|e| e.model != v.model))) {
                p.flying = None;
            }
            let (Some(v), Some((model, since_us))) = (seat, p.controls) else { continue };
            let waits = p.took_off_us.is_some_and(|t| now_us < t.saturating_add(AGAIN_US));
            if veh_class::is_aircraft(v.veh_type) && p.flying.is_none() && !waits && now_us.saturating_sub(since_us) <= BOARDING_US {
                looking.push(sitting.len());
            }
            sitting.push(Sitting { id: p.id, model, pos: v.pos, since_us });
        }
        if looking.is_empty() {
            return;
        }
        // Who sits at the controls of each aircraft: the first who did, its owner before others.
        let nearest = |s: &Sitting| {
            let near = self.net.entities().filter(|e| is_aircraft_of(e, s.model)).map(|e| (dist2(e.pos, s.pos), e));
            near.filter(|(d, _)| *d <= REACH_M * REACH_M).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, e)| (e.id, e.owner))
        };
        let mut first: BTreeMap<NetId, (u64, bool, u8)> = BTreeMap::new();
        let mut at = Vec::new();
        for s in &sitting {
            let found = nearest(s);
            at.push(found.map(|(net, _)| net));
            if let Some((net, owner)) = found {
                let mine = (s.since_us, owner != s.id, s.id);
                first.entry(net).and_modify(|f| *f = mine.min(*f)).or_insert(mine);
            }
        }
        for i in looking {
            let (id, Some(net)) = (sitting[i].id, at[i]) else { continue };
            let taken = self.players.values().any(|p| p.flying == Some(net));
            if taken || first[&net].2 != id || self.net.owned_by(id) >= MAX_PER_OWNER {
                continue;
            }
            let p = self.players.get_mut(&id).expect("listed above");
            p.flying = Some(net);
            p.took_off_us = Some(now_us);
            if let Some(change) = self.net.set_pilot(net, id) {
                self.net_changes(&[change]);
            }
        }
    }
}
