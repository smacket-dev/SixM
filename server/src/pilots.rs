//! SixM v0.2 (protocol 25): a network vehicle belongs to whoever drives or flies it (docs/sixm/entity-sync.md "Who
//! owns an entity").
//!
//! A vehicle moves too fast to be simulated by anyone but its driver's game, so a player who takes the driver's seat
//! of a network vehicle becomes its owner, as FiveM's docs describe. Trains are left to scripts. A player's state names
//! its vehicle's model and place, not its network ID, so the server looks for the nearest network vehicle of that
//! model within [`REACH_M`] (an aircraft) or [`CAR_REACH_M`]. It looks only in the first [`BOARDING_US`] after the player sat down, so flying past a
//! parked aircraft takes nothing, and finds at most one per flight: a script that gives the aircraft to someone else
//! meanwhile wins (a warp straight into another aircraft of the same model counts as the same flight).
//!
//! The player's word isn't enough: an aircraft must be known as one from its owner or a script (one made by
//! `CreateVehicle` with no class isn't until then), and anything else must not be; the player itself has to be there, where the speed and teleport
//! checks watch it, and whoever sat at the controls first keeps it. It stays with its last driver afterwards.
//!
//! What server scripts made also changes hands when its owner is so far away that its game no longer has it and
//! someone else is near ([`Server::owners_tick`]).

use std::collections::BTreeMap;

use revived_net::proto::{flags, net_kind, veh_class, NetId};

use crate::netid::{NetEntity, Orphan};
use crate::Server;

/// How far a network aircraft may be from where its new pilot says it is (its last owner's copy may lag).
pub const REACH_M: f64 = 15.0;
/// The same for anything that doesn't fly. Shorter: cars of one model park side by side.
pub const CAR_REACH_M: f64 = 6.0;
/// Past the first distance an owner's game has no copy of an entity
/// (`sixm_lua_client::NET_ENTITY_KEEP_M`), and within the second another player's makes one.
const OWNER_FAR_M: f64 = 350.0;
const HEIR_NEAR_M: f64 = 300.0;
/// How far a pilot may be from its own aircraft's origin (a big plane's cockpit is well ahead of it), and a driver
/// from anything else's.
const COCKPIT_M: f64 = 25.0;
const CAB_M: f64 = 8.0;
/// How long after taking one over a player may take over another.
const AGAIN_US: u64 = 2_000_000;
/// How long after sitting down a player's vehicle is looked for.
const BOARDING_US: u64 = 5_000_000;
/// How often drivers and pilots without a network vehicle are looked at.
pub const EVERY_US: u64 = 250_000;

fn dist2(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum()
}

/// Whether `e` can be what a player at the controls of a `model` sits in.
fn fits(e: &NetEntity, s: &Sitting) -> bool {
    let class = e.vehicle.map_or(veh_class::UNKNOWN, |v| v.class);
    e.kind == net_kind::VEHICLE && e.model == s.model && veh_class::is_aircraft(class) == s.aircraft && !veh_class::is_train(class)
}

/// A player at the controls of something.
struct Sitting {
    id: u8,
    model: u32,
    aircraft: bool,
    pos: [f64; 3],
    since_us: u64,
}

impl Server {
    /// Gives what server scripts made to a player near it when its owner is far away: only a game that has a copy can
    /// move it. Called once a second.
    pub(crate) fn owners_tick(&mut self) {
        let at: Vec<(u8, Option<[f64; 3]>, Option<NetId>)> =
            self.players.values().map(|p| (p.id, p.state.map(|(_, s)| s.pos).filter(|_| p.position_receipts > 0), p.flying)).collect();
        if at.len() < 2 {
            return;
        }
        let within = |a: [f64; 3], b: [f64; 3], m: f64| dist2(a, b) <= m * m;
        let mut moves = Vec::new();
        for e in self.net.entities().filter(|e| e.owner != 0 && e.orphan == Orphan::Keep) {
            let stays = at.iter().any(|(id, pos, flying)| *id == e.owner && (*flying == Some(e.id) || pos.is_some_and(|p| within(p, e.pos, OWNER_FAR_M))));
            if stays {
                continue;
            }
            let near = at.iter().filter_map(|(id, pos, _)| pos.filter(|p| within(*p, e.pos, HEIR_NEAR_M)).map(|p| (dist2(p, e.pos), *id)));
            if let Some((_, heir)) = near.min_by(|a, b| a.0.total_cmp(&b.0)) {
                moves.push((e.id, heir));
            }
        }
        let changes: Vec<_> = moves.into_iter().filter_map(|(net, heir)| self.net.set_owner(net, heir)).collect();
        self.net_changes(&changes);
    }

    /// Gives network vehicles to the players driving or flying them. Called every tick of this world.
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
                s.vehicle.filter(|v| {
                    let reach = if veh_class::is_aircraft(v.veh_type) || veh_class::is_boat(v.veh_type) { COCKPIT_M } else { CAB_M };
                    v.seat == 0 && v.model != 0 && !s.has(flags::DEAD) && dist2(s.pos, v.pos) <= reach * reach
                })
            });
            p.controls = seat.map(|v| p.controls.filter(|(m, _)| *m == v.model).unwrap_or((v.model, now_us)));
            // Out of the seat, in another aircraft, or its aircraft is gone: the flight is over.
            if p.flying.is_some_and(|net| seat.is_none_or(|v| self.net.get(net).is_none_or(|e| e.model != v.model))) {
                p.flying = None;
            }
            let (Some(v), Some((model, since_us))) = (seat, p.controls) else { continue };
            let waits = p.took_off_us.is_some_and(|t| now_us < t.saturating_add(AGAIN_US));
            if !veh_class::is_train(v.veh_type) && p.flying.is_none() && !waits && now_us.saturating_sub(since_us) <= BOARDING_US {
                looking.push(sitting.len());
            }
            sitting.push(Sitting { id: p.id, model, aircraft: veh_class::is_aircraft(v.veh_type), pos: v.pos, since_us });
        }
        if looking.is_empty() {
            return;
        }
        // Who sits at the controls of each vehicle: the first who did, its owner before others.
        let nearest = |s: &Sitting| {
            let near = self.net.entities().filter(|e| fits(e, s)).map(|e| (dist2(e.pos, s.pos), e));
            let reach = if s.aircraft { REACH_M } else { CAR_REACH_M };
            near.filter(|(d, _)| *d <= reach * reach).min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, e)| (e.id, e.owner))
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
            if taken || first[&net].2 != id {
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
