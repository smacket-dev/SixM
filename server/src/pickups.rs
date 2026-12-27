//! SixM v0.2 (protocol 26): pickups the server holds per routing bucket (docs/sixm/pickups.md).
//!
//! FiveM's `CreatePickup` makes a pickup in one client's game, which also decides who collects it. Here server
//! scripts make them (`crates/sixm-lua`) and the server decides: a living player on foot whose own report puts it
//! within the pickup's radius claims it, the first report to arrive wins, and the reward goes through the server's
//! own health and weapons ([`crate::weapons`]). Clients only learn what lies where, to show a prop; they have no way
//! to claim one. While scripts are attached the claim waits for `sixm:pickupCollecting` handlers like a hit waits
//! for `weaponDamageEvent`'s, and nobody else can claim the pickup meanwhile.

use std::collections::{BTreeMap, VecDeque};

use revived_net::proto::pickup::{valid_place, MAX_PICKUPS};
use revived_net::proto::{flags, Event, PlayerState};
use sixm_lua::{PickupChange, PickupReward, PickupSpec};

use crate::weapons::{GameEvent, WeaponChange, MAX_ARMOR, MAX_HEALTH};
use crate::Server;

/// After a script refuses a player a pickup, that player isn't offered it again for this long.
pub const RETRY_US: u64 = 1_000_000;

/// Most pickups one position report claims: a pile of them leaves room for the player's hits among the events that
/// wait for scripts.
const CLAIMS_PER_STATE: usize = 8;

/// Why a pickup change was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickupError {
    /// The bucket already holds [`MAX_PICKUPS`].
    Full,
    /// A place, heading or radius out of range.
    BadValue,
    /// The bucket has a pickup with that number.
    Exists,
    /// The bucket has none with that number.
    Unknown,
}

impl std::fmt::Display for PickupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            PickupError::Full => "the routing bucket holds as many pickups as it may",
            PickupError::BadValue => "a value is out of range",
            PickupError::Exists => "the routing bucket already has a pickup with that number",
            PickupError::Unknown => "no such pickup in the routing bucket",
        })
    }
}

/// A pickup of a routing bucket.
#[derive(Clone, Debug, PartialEq)]
pub struct Pickup {
    pub spec: PickupSpec,
    /// When it was collected, server clock. `None`: it lies there.
    pub taken_us: Option<u64>,
    /// The player whose claim waits for scripts.
    claim: Option<u8>,
    /// Players scripts refused it to, and until when they aren't asked about again.
    refused: BTreeMap<u8, u64>,
}

impl Pickup {
    fn event(&self, id: u32) -> Event {
        Event::Pickup { id, model: self.spec.model, pos: self.spec.pos, heading: self.spec.heading }
    }
}

/// What pickups did in a world.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PickupStats {
    pub collected: u64,
    /// Claims scripts refused.
    pub canceled: u64,
    pub regenerated: u64,
}

/// Backlog events about the same pickup (a later one replaces an earlier one still waiting).
pub(crate) fn same_pickup(a: &Event, b: &Event) -> bool {
    let id = |e: &Event| match e {
        Event::Pickup { id, .. } | Event::PickupOut { id } => Some(*id),
        _ => None,
    };
    id(a).is_some() && id(a) == id(b)
}

impl Server {
    /// The pickups lying in this world, for a joiner's backlog.
    pub(crate) fn pickup_backlog(&self) -> VecDeque<Event> {
        self.pickups.iter().filter(|(_, p)| p.taken_us.is_none()).map(|(id, p)| p.event(*id)).collect()
    }

    fn pickup_changed(&mut self, ev: Event) {
        for p in self.players.values_mut() {
            p.send_state(ev.clone());
        }
    }

    /// Applies a script's change to pickup `id` of `bucket`.
    pub fn change_pickup(&mut self, bucket: u8, id: u32, change: PickupChange) -> Result<(), PickupError> {
        if let PickupChange::Move(to) = change {
            return self.move_pickup(bucket, id, to);
        }
        let w = self.world_mut(bucket);
        if let PickupChange::Create(spec) = change {
            return w.put_pickup(id, Pickup { spec, taken_us: None, claim: None, refused: BTreeMap::new() });
        }
        let p = w.pickups.get_mut(&id).ok_or(PickupError::Unknown)?;
        match change {
            PickupChange::Remove => {
                let lay = w.pickups.remove(&id).is_some_and(|p| p.taken_us.is_none());
                if lay {
                    w.pickup_changed(Event::PickupOut { id });
                }
            }
            PickupChange::Reward(r) => p.spec.reward = r,
            PickupChange::Radius(r) if r.is_finite() && r > 0.0 => p.spec.radius = r,
            PickupChange::Radius(_) => return Err(PickupError::BadValue),
            PickupChange::Regen(ms) => p.spec.regen_ms = ms,
            PickupChange::Regenerate => {
                if p.taken_us.take().is_some() {
                    let ev = p.event(id);
                    w.pickup_stats.regenerated += 1;
                    w.pickup_changed(ev);
                }
            }
            PickupChange::Create(_) | PickupChange::Move(_) => unreachable!("handled above"),
        }
        Ok(())
    }

    fn put_pickup(&mut self, id: u32, p: Pickup) -> Result<(), PickupError> {
        let s = &p.spec;
        if !valid_place(&s.pos) || !(0.0..360.0).contains(&s.heading) || !(s.radius.is_finite() && s.radius > 0.0) {
            return Err(PickupError::BadValue);
        }
        if self.pickups.contains_key(&id) {
            return Err(PickupError::Exists);
        }
        if self.pickups.len() >= MAX_PICKUPS {
            return Err(PickupError::Full);
        }
        let ev = p.taken_us.is_none().then(|| p.event(id));
        self.pickups.insert(id, p);
        if let Some(ev) = ev {
            self.pickup_changed(ev);
        }
        Ok(())
    }

    fn move_pickup(&mut self, from: u8, id: u32, to: u8) -> Result<(), PickupError> {
        let old = self.world(from).and_then(|w| w.pickups.get(&id)).ok_or(PickupError::Unknown)?;
        if from == to {
            return Ok(());
        }
        // A claim waiting for scripts names the old bucket, and so finds nothing there.
        let moved = Pickup { claim: None, refused: BTreeMap::new(), ..old.clone() };
        self.world_mut(to).put_pickup(id, moved)?;
        self.change_pickup(from, id, PickupChange::Remove)
    }

    /// Every pickup of every bucket: (bucket, number, pickup).
    pub fn all_pickups(&self) -> impl Iterator<Item = (u8, u32, &Pickup)> {
        self.worlds().flat_map(|(b, w)| w.pickups.iter().map(move |(id, p)| (b, *id, p)))
    }

    /// Whether the living player `id` has a use for `reward`: nobody takes health at full health, as in the game.
    fn wants_pickup(&self, id: u8, reward: &PickupReward) -> bool {
        // A game that doesn't take the server's health only says that its player died with the flag.
        let dead = |p: &crate::Player| !p.fighter.alive() || p.state.is_some_and(|(_, s)| s.has(flags::DEAD));
        let Some(f) = self.players.get(&id).filter(|p| !dead(p)).map(|p| &p.fighter) else { return false };
        match *reward {
            PickupReward::Weapon { .. } | PickupReward::Custom => true,
            PickupReward::Ammo { weapon, .. } => f
                .loadout
                .as_ref()
                .and_then(|l| l.weapons.get(&weapon))
                .is_some_and(|ammo| *ammo < u16::MAX),
            PickupReward::Health { .. } => f.health < MAX_HEALTH,
            PickupReward::Armour { .. } => f.armor < MAX_ARMOR,
        }
    }

    /// What `reward` is for player `id` now: ammo for the weapon in hand names it. What the game shows in the
    /// player's hand counts if the server knows the player holds it, else what the loadout says.
    fn reward_for(&self, id: u8, reward: PickupReward) -> PickupReward {
        let PickupReward::Ammo { weapon: 0, ammo } = reward else { return reward };
        let Some(p) = self.players.get(&id) else { return reward };
        let Some(l) = &p.fighter.loadout else { return reward };
        let shown = p.state.map(|(_, s)| s.weapon).filter(|w| l.weapons.contains_key(w));
        PickupReward::Ammo { weapon: shown.unwrap_or(l.current), ammo }
    }

    /// Player `id` just reported `state`: it claims the pickups it stands at.
    pub(crate) fn pickup_claims(&mut self, id: u8, state: &PlayerState, now_us: u64) {
        if self.pickups.is_empty() || state.vehicle.is_some() {
            return;
        }
        let near: Vec<u32> = self
            .pickups
            .iter()
            .filter(|(_, p)| {
                p.taken_us.is_none()
                    && p.claim.is_none()
                    && p.refused.get(&id).is_none_or(|until| now_us >= *until)
                    && crate::combat::dist(state.pos, p.spec.pos.map(f64::from)) <= f64::from(p.spec.radius)
            })
            .map(|(id, _)| *id)
            .collect();
        if self.limits.blocked.has(crate::limiters::GameEventKind::Pickup) {
            return; // before anything is claimed
        }
        let mut claims = 0;
        for pickup in near {
            if claims == CLAIMS_PER_STATE {
                break;
            }
            // Asked for each: the one before may have filled the player up.
            let Some(mut spec) = self.pickups.get(&pickup).map(|p| p.spec) else { continue };
            spec.reward = self.reward_for(id, spec.reward);
            if !self.wants_pickup(id, &spec.reward) {
                continue;
            }
            if !self.gate(GameEvent::Pickup { bucket: self.bucket_id, sender: id, pickup, spec }, now_us) {
                break; // Too much waits for scripts: a later report claims it.
            }
            claims += 1;
            if let Some(p) = self.pickups.get_mut(&pickup).filter(|p| p.taken_us.is_none()) {
                p.claim = Some(id);
            }
        }
    }

    /// Scripts refused player `id` this pickup.
    pub(crate) fn pickup_refused(&mut self, id: u8, pickup: u32, now_us: u64) {
        if let Some(p) = self.pickups.get_mut(&pickup).filter(|p| p.claim == Some(id)) {
            p.claim = None;
            p.refused.retain(|_, until| *until > now_us);
            p.refused.insert(id, now_us + RETRY_US);
            self.pickup_stats.canceled += 1;
        }
    }

    /// Player `id`'s claim stands: it gets the reward scripts were asked about, `spec`'s, if the pickup is still there and still of use to it.
    pub(crate) fn pickup_collected(&mut self, id: u8, pickup: u32, spec: PickupSpec, now_us: u64) {
        let Some(p) = self.pickups.get_mut(&pickup).filter(|p| p.taken_us.is_none() && p.claim.is_none_or(|c| c == id)) else { return };
        p.claim = None;
        if !self.wants_pickup(id, &spec.reward) {
            return;
        }
        if spec.once {
            self.pickups.remove(&pickup);
        } else if let Some(p) = self.pickups.get_mut(&pickup) {
            p.taken_us = Some(now_us);
            p.refused.clear();
        }
        self.pickup_stats.collected += 1;
        self.pickup_changed(Event::PickupOut { id: pickup });
        let f = &mut self.players.get_mut(&id).expect("wants_pickup found it").fighter;
        match spec.reward {
            PickupReward::Weapon { weapon, ammo } => {
                f.give(weapon, ammo, false);
                self.send_loadout(id);
                self.back_changed(id, WeaponChange::Give { weapon, ammo, in_hand: false });
            }
            PickupReward::Ammo { weapon, ammo } => {
                let l = f.loadout.as_ref().expect("wants_pickup found the weapon");
                let ammo = l.weapons.get(&weapon).copied().unwrap_or(0).saturating_add(ammo);
                f.set_ammo(weapon, ammo);
                self.send_loadout(id);
            }
            PickupReward::Health { amount } => {
                f.set_health(f.health.saturating_add(amount).min(MAX_HEALTH));
                self.send_health(id);
            }
            PickupReward::Armour { amount } => {
                f.set_armor(f.armor.saturating_add(amount).min(MAX_ARMOR));
                self.send_health(id);
            }
            PickupReward::Custom => {}
        }
        if self.script_gate {
            self.pickups_taken.push(GameEvent::Pickup { bucket: self.bucket_id, sender: id, pickup, spec });
        }
    }

    /// Pickups collected since the last call in every world, for `sixm:pickupCollected` (only kept while scripts are
    /// attached).
    pub fn take_pickups_collected(&mut self) -> Vec<GameEvent> {
        let mut out = std::mem::take(&mut self.pickups_taken);
        for w in self.buckets.values_mut() {
            out.append(&mut w.pickups_taken);
        }
        out
    }

    /// Collected pickups whose time is up come back.
    pub(crate) fn pickups_tick(&mut self, now_us: u64) {
        let due: Vec<u32> = self
            .pickups
            .iter()
            .filter(|(_, p)| p.spec.regen_ms > 0 && p.taken_us.is_some_and(|t| now_us.saturating_sub(t) >= u64::from(p.spec.regen_ms) * 1000))
            .map(|(id, _)| *id)
            .collect();
        for id in due {
            let p = self.pickups.get_mut(&id).expect("just found");
            p.taken_us = None;
            let ev = p.event(id);
            self.pickup_stats.regenerated += 1;
            self.pickup_changed(ev);
        }
    }
}
