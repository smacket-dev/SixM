//! SixM v0.2 (protocol 7): weapons and damage. The server holds every player's health, armor, life and
//! weapons; clients report what their game sees and the server decides (docs/sixm/weapons.md).
//!
//! Behaviour follows FiveM's public documentation (`weaponDamageEvent`, `explosionEvent`,
//! `startProjectileEvent`, `GiveWeaponToPed`, `RemoveWeaponFromPed`...), not its source. Weapon and
//! explosion numbers are GTA VI's own, passed through: SixM keeps no weapon list.
//!
//! - **Health and armor.** A player's [`Combatant`] holds them. Hits from other players change them on
//!   the server only ([`Combatant::damage`]: armor takes the damage first); every change the server makes
//!   raises the player's health revision and goes out as `Event::Health`. A player's own `State`
//!   reports are believed only when they name the current revision ([`Combatant::report`]): a lower value
//!   is damage the server didn't see (a fall, a car, the game's own peds) and is taken; a higher one is
//!   healing, taken as reported unless `health_strict` is on, which allows only natural regeneration up to
//!   [`REGEN_CAP`] and corrects the rest.
//! - **Death and kill attribution.** Health 0 is death. A hit's shooter is the killer; a death the game
//!   reports itself is credited to the last player who hurt the victim within [`KILL_CREDIT_US`], else
//!   nobody. `Event::Death` names both.
//! - **Respawn.** A dead player asks (`Event::Respawn`); the server agrees once `respawn_delay_ms` has
//!   passed, at full health and no armor, and tells everyone.
//! - **Weapons.** Each player's loadout is what its game last reported, changed by scripts. A script change
//!   raises the loadout revision and goes to the player; reports about an older revision are ignored, so a
//!   removed weapon doesn't come back from a report already on its way. Shots with a weapon the loadout
//!   doesn't hold are dropped; ammo is counted down per shot. Until a game has reported its loadout nobody knows what
//!   else the player holds, so only shots with weapons scripts took away are dropped.

use std::collections::BTreeMap;

/// A full health bar, as `PlayerState::health` counts it.
pub const MAX_HEALTH: u8 = 200;
/// Most armor.
pub const MAX_ARMOR: u8 = 100;
/// With `health_strict`, a player's own healing may reach this (the game's natural regeneration).
pub const REGEN_CAP: u8 = MAX_HEALTH / 2;
/// A death the game reports itself is credited to whoever hurt the victim this recently.
pub const KILL_CREDIT_US: u64 = 10_000_000;
/// A player whose reports disagree with the server is corrected at most this often.
pub const CORRECTION_EVERY_US: u64 = 1_000_000;
/// Default `respawn_delay_ms`.
pub const RESPAWN_DELAY_MS: u32 = 5_000;
/// Loadout reports a player may send (on every change: pickups, ammo after reloads).
pub const LOADOUT_RATE: f64 = 4.0;
pub const LOADOUT_BURST: f64 = 12.0;
/// Projectiles and explosions a player may cause (a minigun of grenades is still far below).
pub const PROJECTILE_RATE: f64 = 10.0;
pub const PROJECTILE_BURST: f64 = 30.0;
pub const EXPLOSION_RATE: f64 = 10.0;
pub const EXPLOSION_BURST: f64 = 30.0;
/// An explosion may be this far from the player who caused it (a rocket's range).
pub const EXPLOSION_RANGE_M: f64 = 1000.0;
/// SixM v0.4: the game doesn't say who caused an explosion, so two games that both had the same one (a car of the traffic
/// they share) both report it. One reported by another player this near and this soon after is the same: only the first
/// goes on, to scripts too. As VI:MP's server has it (https://github.com/VI-MP/VI-MP, commit 20f8e41,
/// `server/src/world.rs`, GPL-3.0-or-later, Copyright (c) the VI:MP contributors); there it holds for one player's too.
pub const EXPLOSION_SAME_M: f64 = 4.0;
pub const EXPLOSION_SAME_US: u64 = 1_500_000;
/// Players farther than this from a projectile's start or an explosion don't get it.
pub const BLAST_RELAY_M: f64 = 400.0;
/// A projectile faster than this (m/s) is refused (rockets fly ~100 m/s).
pub const MAX_PROJECTILE_SPEED: f32 = 1000.0;
/// Queued game events waiting for the script runtime (per world); more are refused.
pub const MAX_PENDING: usize = 1024;
/// SixM v0.2 (protocol 18): game events one player may have waiting, so one flood can't fill the queue for all.
pub const MAX_PENDING_PER_SENDER: usize = 64;

/// A player's weapons: hash to ammo, and the one in hand (0: none).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Loadout {
    pub current: u32,
    pub weapons: BTreeMap<u32, u16>,
}

impl Loadout {
    pub fn from_wire(current: u32, weapons: &[(u32, u16)]) -> Self {
        Self { current, weapons: weapons.iter().copied().collect() }
    }

    pub fn to_wire(&self) -> Vec<(u32, u16)> {
        self.weapons.iter().map(|(h, a)| (*h, *a)).take(revived_net::proto::MAX_LOADOUT).collect()
    }
}

/// What a player's `State` report did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reported {
    /// Health or armor changed (snapshots carry it; nothing else to send).
    pub changed: bool,
    /// The player died in its own game: (killer, weapon) by [`KILL_CREDIT_US`].
    pub died: Option<(u8, u32)>,
    /// The report claimed more than the server allows: send the server's values again (new revision).
    pub correct: bool,
    /// SixM v0.8: what was wrong with it, for the anticheat (anticheat.rs): alive while the server holds it dead,
    /// healed past regeneration or raised its armor with `health_strict` on.
    pub suspect: Option<&'static str>,
}

/// One player's health, life and weapons as the server holds them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Combatant {
    pub health: u8,
    pub armor: u8,
    /// Raised by every change the server makes; the player echoes the newest it applied.
    pub rev: u8,
    /// Dead since this server time.
    pub dead_since: Option<u64>,
    /// The last player to hurt this one: (id, weapon, when).
    pub last_attacker: Option<(u8, u32, u64)>,
    /// The last death's (killer, weapon): `GetPedSourceOfDeath`, `GetPedCauseOfDeath`.
    pub death_cause: (u8, u32),
    /// `None` until the player's game reports its weapons or a script gives one.
    pub loadout: Option<Loadout>,
    /// Only scripts filled the loadout: the game never said what else the player holds, so other weapons may shoot,
    /// except those scripts took away (`denied`).
    scripts_only: bool,
    denied: std::collections::BTreeSet<u32>,
    /// Raised by every script change of the loadout.
    pub loadout_rev: u16,
    last_correction_us: Option<u64>,
    /// SixM v0.8: weapons scripts gave this player and haven't taken away (the anticheat's weapons check).
    pub given: std::collections::BTreeSet<u32>,
    /// SixM v0.8: the server's own damage killed it (under a new revision its game must apply), rather than its game
    /// reporting the death. Only then is an alive report under the current revision evidence: a game that reported
    /// its own death may come back before it hears the server's `Death` on a slow link.
    killed_by_server: bool,
}

impl Default for Combatant {
    fn default() -> Self {
        Self {
            health: MAX_HEALTH,
            armor: 0,
            rev: 0,
            dead_since: None,
            last_attacker: None,
            death_cause: (0, 0),
            loadout: None,
            scripts_only: false,
            denied: Default::default(),
            loadout_rev: 0,
            last_correction_us: None,
            given: Default::default(),
            killed_by_server: false,
        }
    }
}

impl Combatant {
    pub fn alive(&self) -> bool {
        self.dead_since.is_none()
    }

    fn bump(&mut self) {
        self.rev = self.rev.wrapping_add(1);
    }

    /// A hit by player `by` with `weapon` for `amount` (`will_kill`: the shooter's game saw a fatal hit). Armor
    /// takes it first. Returns true if it killed. Nothing happens to the dead.
    pub fn damage(&mut self, by: u8, weapon: u32, amount: u16, will_kill: bool, now_us: u64) -> bool {
        if !self.alive() {
            return false;
        }
        let mut left = amount;
        let from_armor = left.min(u16::from(self.armor));
        self.armor -= from_armor as u8;
        left -= from_armor;
        self.health = if will_kill { 0 } else { (u16::from(self.health).saturating_sub(left)) as u8 };
        if by != 0 {
            self.last_attacker = Some((by, weapon, now_us));
        }
        self.bump();
        if self.health == 0 {
            self.die(by, weapon, now_us);
            self.killed_by_server = true;
            return true;
        }
        false
    }

    fn die(&mut self, killer: u8, weapon: u32, now_us: u64) {
        self.killed_by_server = false;
        self.health = 0;
        self.armor = 0;
        self.dead_since = Some(now_us);
        self.death_cause = (killer, weapon);
    }

    /// Who gets the credit for a death the game reports itself.
    fn credit(&self, now_us: u64) -> (u8, u32) {
        match self.last_attacker {
            Some((id, weapon, at)) if now_us.saturating_sub(at) <= KILL_CREDIT_US => (id, weapon),
            _ => (0, 0),
        }
    }

    /// The player's own report of its health, armor and death (`dead`: the DEAD flag), made after it applied
    /// revision `rev`. `strict`: `health_strict`.
    pub fn report(&mut self, health: u8, armor: u8, dead: bool, rev: u8, strict: bool, now_us: u64) -> Reported {
        let mut out = Reported::default();
        if rev != self.rev {
            return out; // it hasn't applied our newest values yet: its numbers may predate them
        }
        if health == 0 && !dead {
            return out; // no health in it (a state that doesn't fill it): death is the DEAD flag
        }
        let mut correct = false;
        if !self.alive() {
            // Only the server brings the dead back.
            correct = health > 0 && !dead;
            if correct && self.killed_by_server {
                out.suspect = Some("came back to life without the server");
            }
        } else if dead {
            let (killer, weapon) = self.credit(now_us);
            self.die(killer, weapon, now_us);
            out.died = Some((killer, weapon));
            out.changed = true;
        } else {
            let health = health.min(MAX_HEALTH);
            let armor = armor.min(MAX_ARMOR);
            let new_health = if health <= self.health || !strict {
                health
            } else {
                if health > REGEN_CAP.max(self.health) {
                    correct = true;
                    out.suspect = Some("healed past natural regeneration");
                }
                health.min(REGEN_CAP.max(self.health))
            };
            let new_armor = if armor <= self.armor || !strict {
                armor
            } else {
                correct = true;
                out.suspect = Some("raised its own armor");
                self.armor
            };
            out.changed = (new_health, new_armor) != (self.health, self.armor);
            self.health = new_health;
            self.armor = new_armor;
        }
        if correct && self.last_correction_us.is_none_or(|t| now_us.saturating_sub(t) >= CORRECTION_EVERY_US) {
            self.last_correction_us = Some(now_us);
            self.bump();
            out.correct = true;
        }
        out
    }

    /// The player may come back now, after `delay_us` dead.
    pub fn may_respawn(&self, delay_us: u64, now_us: u64) -> bool {
        self.dead_since.is_some_and(|t| now_us.saturating_sub(t) >= delay_us)
    }

    /// Back to life at full health, no armor.
    pub fn respawn(&mut self) {
        self.dead_since = None;
        self.health = MAX_HEALTH;
        self.armor = 0;
        self.last_attacker = None;
        self.bump();
    }

    /// SixM v0.6: a script sets the health of the living (`SetEntityHealth`), 1 up to a full bar.
    pub fn set_health(&mut self, health: u8) {
        if self.alive() {
            self.health = health.clamp(1, MAX_HEALTH);
            self.bump();
        }
    }

    /// A script sets the armor (`SetPedArmour`).
    pub fn set_armor(&mut self, armor: u8) {
        if self.alive() {
            self.armor = armor.min(MAX_ARMOR);
            self.bump();
        }
    }

    /// The player's game reported its weapons after applying loadout revision `rev`. Ignored if older.
    pub fn report_loadout(&mut self, rev: u16, current: u32, weapons: &[(u32, u16)]) -> bool {
        if rev != self.loadout_rev {
            return false;
        }
        self.loadout = Some(Loadout::from_wire(current, weapons));
        self.scripts_only = false;
        self.denied.clear();
        true
    }

    /// The first report of a session, whatever revision it names (its game may have restarted, and hears no list
    /// before this: see [`Server::send_loadout`]). What scripts changed until now joins it: weapons given are added
    /// and those taken away go. A list the server already knew (a player back after a restart, or everything taken
    /// away) stands instead. True: the player's game must hear the result, under a new revision.
    pub fn first_loadout(&mut self, rev: u16, current: u32, weapons: &[(u32, u16)]) -> bool {
        let reported = Loadout::from_wire(current, weapons);
        let merged = match self.loadout.take() {
            None => reported.clone(),
            Some(given) if self.scripts_only => {
                let mut l = reported.clone();
                l.weapons.retain(|w, _| !self.denied.contains(w));
                for (w, ammo) in given.weapons {
                    let a = l.weapons.entry(w).or_insert(0);
                    *a = a.saturating_add(ammo);
                }
                if given.current != 0 {
                    l.current = given.current;
                } else if self.denied.contains(&l.current) {
                    l.current = 0;
                }
                l
            }
            Some(known) => known,
        };
        self.scripts_only = false;
        self.denied.clear();
        let tell = merged != reported || rev != self.loadout_rev;
        self.loadout = Some(merged);
        if tell {
            self.loadout_rev = self.loadout_rev.wrapping_add(1);
        }
        tell
    }

    /// A shot with `weapon`: false if the known loadout doesn't hold it (0, no weapon, is never checked).
    /// Counts the ammo down.
    pub fn fire(&mut self, weapon: u32) -> bool {
        let Some(l) = &mut self.loadout else { return true };
        if weapon == 0 {
            return true;
        }
        match l.weapons.get_mut(&weapon) {
            Some(ammo) => {
                *ammo = ammo.saturating_sub(1);
                true
            }
            None => self.scripts_only && !self.denied.contains(&weapon),
        }
    }

    fn loadout_mut(&mut self) -> &mut Loadout {
        self.loadout_rev = self.loadout_rev.wrapping_add(1);
        self.loadout.get_or_insert_with(Loadout::default)
    }

    /// `GiveWeaponToPed`: adds the weapon (or its ammo to the one held); `in_hand` makes it the current one.
    pub fn give(&mut self, weapon: u32, ammo: u16, in_hand: bool) {
        self.scripts_only |= self.loadout.is_none();
        self.denied.remove(&weapon);
        let l = self.loadout_mut();
        let a = l.weapons.entry(weapon).or_insert(0);
        *a = a.saturating_add(ammo);
        if in_hand {
            l.current = weapon;
        }
        self.given.insert(weapon);
    }

    /// `RemoveWeaponFromPed`.
    pub fn remove(&mut self, weapon: u32) {
        self.scripts_only |= self.loadout.is_none();
        if self.scripts_only {
            self.denied.insert(weapon);
        }
        let l = self.loadout_mut();
        l.weapons.remove(&weapon);
        if l.current == weapon {
            l.current = 0;
        }
        self.given.remove(&weapon);
    }

    /// `RemoveAllPedWeapons`.
    pub fn remove_all(&mut self) {
        self.scripts_only = false;
        self.denied.clear();
        let l = self.loadout_mut();
        l.weapons.clear();
        l.current = 0;
        self.given.clear();
    }

    /// `SetPedAmmo`: only for a weapon the player holds.
    pub fn set_ammo(&mut self, weapon: u32, ammo: u16) -> bool {
        if !self.loadout.as_ref().is_some_and(|l| l.weapons.contains_key(&weapon)) {
            return false;
        }
        self.loadout_mut().weapons.insert(weapon, ammo);
        true
    }
}

/// A game event from a player that waits for server scripts (`weaponDamageEvent` and the others) before the
/// server applies or relays it. Without the script runtime the server applies them at once.
#[derive(Clone, Debug, PartialEq)]
pub enum GameEvent {
    /// A hit on another player (`weaponDamageEvent`).
    Damage { bucket: u8, sender: u8, target: u8, damage: u16, weapon: u32, component: u16, flags: u8, time_ms: u32 },
    /// `explosionEvent`.
    Explosion { bucket: u8, sender: u8, kind: u16, pos: [f64; 3], scale: f32, shake: f32, flags: u8, owner: u32 },
    /// `startProjectileEvent`.
    Projectile { bucket: u8, sender: u8, weapon: u32, model: u32, origin: [f64; 3], vel: [f32; 3] },
    /// SixM v0.2 (protocol 18): `fireEvent` (effects.rs).
    Fire { bucket: u8, sender: u8, handle: u16, pos: [f64; 3], children: u8, gas: bool },
    /// SixM v0.2 (protocol 18): `ptFxEvent` (effects.rs).
    Ptfx { bucket: u8, sender: u8, handle: u16, asset: u32, effect: u32, pos: [f64; 3], rot: [f32; 3], scale: f32, entity: u32, axis: u8, flags: u8 },
    /// SixM v0.2 (protocol 26): the player stands at a pickup it can collect (`sixm:pickupCollecting`, pickups.rs).
    Pickup { bucket: u8, sender: u8, pickup: u32, spec: sixm_lua::PickupSpec },
}

impl GameEvent {
    /// Which of the kinds `block_net_game_event` knows it is.
    fn kind(&self) -> Kind {
        match self {
            GameEvent::Damage { .. } => Kind::Damage,
            GameEvent::Explosion { .. } => Kind::Explosion,
            GameEvent::Projectile { .. } => Kind::Projectile,
            GameEvent::Fire { .. } => Kind::Fire,
            GameEvent::Ptfx { .. } => Kind::Ptfx,
            GameEvent::Pickup { .. } => Kind::Pickup,
        }
    }

    pub fn bucket(&self) -> u8 {
        match self {
            GameEvent::Damage { bucket, .. }
            | GameEvent::Explosion { bucket, .. }
            | GameEvent::Projectile { bucket, .. }
            | GameEvent::Fire { bucket, .. }
            | GameEvent::Ptfx { bucket, .. }
            | GameEvent::Pickup { bucket, .. } => *bucket,
        }
    }

    pub fn sender(&self) -> u8 {
        match self {
            GameEvent::Damage { sender, .. }
            | GameEvent::Explosion { sender, .. }
            | GameEvent::Projectile { sender, .. }
            | GameEvent::Fire { sender, .. }
            | GameEvent::Ptfx { sender, .. }
            | GameEvent::Pickup { sender, .. } => *sender,
        }
    }
}

/// SixM v0.4: the explosions players reported lately in one world, to tell each only once.
#[derive(Debug, Default)]
pub(crate) struct RecentExplosions(Vec<Told>);

#[derive(Debug)]
struct Told {
    at_us: u64,
    by: u8,
    pos: [f64; 3],
    kind: u16,
    scale: f32,
    flags: u8,
}

impl RecentExplosions {
    /// Whether this explosion is new, and not one another player reported: of the same type and flags, and no weaker, so
    /// that nobody hides another's explosion behind one that is hardly there.
    fn take(&mut self, new: Told) -> bool {
        self.0.retain(|r| new.at_us.saturating_sub(r.at_us) < EXPLOSION_SAME_US);
        let same = |r: &Told| r.by != new.by && r.kind == new.kind && r.flags == new.flags && r.scale >= new.scale && dist(r.pos, new.pos) < EXPLOSION_SAME_M;
        if self.0.iter().any(same) {
            return false;
        }
        self.0.push(new);
        true
    }

    /// An explosion that was refused after all hides no other.
    fn forget(&mut self, by: u8, at: [f64; 3]) {
        self.0.retain(|r| r.by != by || r.pos != at);
    }
}

/// Counters for logs and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WeaponStats {
    pub damage_applied: u64,
    /// Hits on a dead player or by a dead one.
    pub hits_on_dead: u64,
    /// Game events scripts canceled.
    pub canceled: u64,
    pub deaths: u64,
    pub kills: u64,
    pub respawns: u64,
    /// Respawn requests too early or from the living.
    pub respawns_refused: u64,
    /// Shots with a weapon the shooter's loadout doesn't hold.
    pub shots_unowned: u64,
    pub corrections: u64,
    pub loadouts_ignored: u64,
    pub projectiles_relayed: u64,
    pub projectiles_dropped: u64,
    pub explosions_relayed: u64,
    pub explosions_dropped: u64,
    /// SixM v0.4: explosions another player had reported already.
    pub explosions_same: u64,
    /// Game events refused because too many waited for the scripts.
    pub pending_full: u64,
}

impl WeaponStats {
    pub(crate) fn add(&mut self, o: &WeaponStats) {
        self.damage_applied += o.damage_applied;
        self.hits_on_dead += o.hits_on_dead;
        self.canceled += o.canceled;
        self.deaths += o.deaths;
        self.kills += o.kills;
        self.respawns += o.respawns;
        self.respawns_refused += o.respawns_refused;
        self.shots_unowned += o.shots_unowned;
        self.corrections += o.corrections;
        self.loadouts_ignored += o.loadouts_ignored;
        self.projectiles_relayed += o.projectiles_relayed;
        self.projectiles_dropped += o.projectiles_dropped;
        self.explosions_relayed += o.explosions_relayed;
        self.explosions_dropped += o.explosions_dropped;
        self.explosions_same += o.explosions_same;
        self.pending_full += o.pending_full;
    }
}

// ---- The server's side: wiring the rules above into each world. ----

use revived_net::proto::{hit_flags, Event, PlayerState};

use crate::combat::dist;
use crate::limiters::GameEventKind as Kind;
use crate::{LogLine, Server};

/// What a script asked for a player's weapons or armor (the natives in sixm-lua).
#[derive(Clone, Debug, PartialEq)]
pub enum WeaponChange {
    Give { weapon: u32, ammo: u16, in_hand: bool },
    Remove { weapon: u32 },
    RemoveAll,
    SetAmmo { weapon: u32, ammo: u16 },
    SetArmor { armor: u8 },
    /// SixM v0.6: `SetEntityHealth` on a living player (1..=200).
    SetHealth { health: u8 },
    /// SixM v0.6: `SixM.RevivePlayer`: a dead player comes back where it is, at full health.
    Revive,
}

/// The handler event and `data` table for a game event, with FiveM's field names (docs.fivem.net server events and
/// the OneSync explosion cookbook page). Hashes are signed, as `GetHashKey` returns them. A player's ped's network
/// ID is the player's id (see docs/sixm/weapons.md).
pub fn script_data(ev: &GameEvent) -> (&'static str, sixm_lua::ScriptValue) {
    use sixm_lua::ScriptValue as V;
    fn table(fields: Vec<(&str, V)>) -> V {
        V::Table(fields.into_iter().map(|(k, v)| (V::str(k), v)).collect())
    }
    let hash = |h: u32| V::Int(i64::from(h as i32));
    match ev {
        GameEvent::Damage { target, damage, weapon, component, flags, time_ms, .. } => (
            "weaponDamageEvent",
            table(vec![
                ("damageTime", V::Int(i64::from(*time_ms))),
                ("damageType", V::Int(0)),
                ("damageFlags", V::Int(0)),
                ("hitComponent", V::Int(i64::from(*component))),
                ("hitEntityWeapon", V::Bool(false)),
                ("hitGlobalId", V::Int(i64::from(*target))),
                ("hitGlobalIds", V::Table(vec![(V::Int(1), V::Int(i64::from(*target)))])),
                ("hitWeaponAmmoAttachment", V::Bool(false)),
                ("overrideDefaultDamage", V::Bool(true)),
                ("silenced", V::Bool(flags & hit_flags::SILENCED != 0)),
                ("weaponDamage", V::Int(i64::from((*damage).min(crate::combat::DAMAGE_CAP)))),
                ("weaponType", hash(*weapon)),
                ("willKill", V::Bool(flags & hit_flags::WILL_KILL != 0)),
            ]),
        ),
        GameEvent::Explosion { kind, pos, scale, shake, flags, owner, .. } => (
            "explosionEvent",
            table(vec![
                ("explosionType", V::Int(i64::from(*kind))),
                ("posX", V::Num(pos[0])),
                ("posY", V::Num(pos[1])),
                ("posZ", V::Num(pos[2])),
                ("damageScale", V::Num(f64::from(*scale))),
                ("cameraShake", V::Num(f64::from(*shake))),
                ("isAudible", V::Bool(flags & revived_net::proto::explosion_flags::AUDIBLE != 0)),
                ("isInvisible", V::Bool(flags & revived_net::proto::explosion_flags::INVISIBLE != 0)),
                ("ownerNetId", V::Int(i64::from(*owner))),
            ]),
        ),
        GameEvent::Projectile { sender, weapon, model, origin, .. } => (
            "startProjectileEvent",
            table(vec![
                ("ownerId", V::Int(i64::from(*sender))),
                ("weaponHash", hash(*weapon)),
                ("projectileHash", hash(*model)),
                ("initialPositionX", V::Num(origin[0])),
                ("initialPositionY", V::Num(origin[1])),
                ("initialPositionZ", V::Num(origin[2])),
                ("firePositionX", V::Num(origin[0])),
                ("firePositionY", V::Num(origin[1])),
                ("firePositionZ", V::Num(origin[2])),
                ("commandFireSingleBullet", V::Bool(false)),
            ]),
        ),
        // SixM's own: FiveM has no server event for pickups.
        GameEvent::Pickup { pickup, spec, .. } => {
            let (weapon, amount) = spec.reward.parts();
            (
                "sixm:pickupCollecting",
                table(vec![
                    ("pickup", V::Int(i64::from(*pickup))),
                    ("pickupHash", hash(spec.hash)),
                    ("reward", V::str(spec.reward.name())),
                    ("weaponHash", hash(weapon)),
                    ("amount", V::Int(i64::from(amount))),
                    ("posX", V::Num(f64::from(spec.pos[0]))),
                    ("posY", V::Num(f64::from(spec.pos[1]))),
                    ("posZ", V::Num(f64::from(spec.pos[2]))),
                ]),
            )
        }
        // SixM v0.2 (protocol 18). FiveM documents `fireEvent` by name only: `data` is a list of fires (SixM sends
        // one per event) with SixM's field names.
        GameEvent::Fire { pos, children, gas, .. } => (
            "fireEvent",
            V::Table(vec![(
                V::Int(1),
                table(vec![
                    ("posX", V::Num(pos[0])),
                    ("posY", V::Num(pos[1])),
                    ("posZ", V::Num(pos[2])),
                    ("maxChildren", V::Int(i64::from(*children))),
                    ("isGasFire", V::Bool(*gas)),
                    ("isEntity", V::Bool(false)),
                    ("entityGlobalId", V::Int(0)),
                ]),
            )]),
        ),
        // FiveM's documented `ptFxEvent` fields; the undocumented `f92`..`f111` are 0 and false.
        GameEvent::Ptfx { pos, rot, scale, asset, effect, entity, axis, flags, .. } => {
            let on = flags & revived_net::proto::effects::ptfx_flags::ON_ENTITY != 0;
            let (p, o) = if on { ([0.0; 3], *pos) } else { (*pos, [0.0; 3]) };
            (
                "ptFxEvent",
                table(vec![
                    ("assetHash", hash(*asset)),
                    ("effectHash", hash(*effect)),
                    ("posX", V::Num(p[0])),
                    ("posY", V::Num(p[1])),
                    ("posZ", V::Num(p[2])),
                    ("offsetX", V::Num(o[0])),
                    ("offsetY", V::Num(o[1])),
                    ("offsetZ", V::Num(o[2])),
                    ("rotX", V::Num(f64::from(rot[0]))),
                    ("rotY", V::Num(f64::from(rot[1]))),
                    ("rotZ", V::Num(f64::from(rot[2]))),
                    ("scale", V::Num(f64::from(*scale))),
                    ("axisBitset", V::Int(i64::from(*axis))),
                    ("isOnEntity", V::Bool(on)),
                    ("entityNetId", V::Int(if on { i64::from(*entity) } else { 0 })),
                    ("f92", V::Int(0)),
                    ("f100", V::Int(0)),
                    ("f105", V::Int(0)),
                    ("f106", V::Int(0)),
                    ("f107", V::Int(0)),
                    ("f109", V::Bool(false)),
                    ("f110", V::Bool(false)),
                    ("f111", V::Bool(false)),
                ]),
            )
        }
    }
}

impl Server {
    fn health_event(&self, id: u8) -> Option<Event> {
        let f = &self.players.get(&id)?.fighter;
        Some(Event::Health { id, health: f.health, armor: f.armor, rev: f.rev })
    }

    /// Player `id`'s health and armor, to everyone in its world.
    pub(crate) fn send_health(&mut self, id: u8) {
        if let Some(ev) = self.health_event(id) {
            for p in self.players.values_mut() {
                p.conn.send_event(ev.clone());
            }
        }
    }

    /// A player joined this world (or restarted): it hears everyone's health and its own, and the others hear
    /// its own. The dead are named with a `Death` after their health.
    pub(crate) fn health_roster(&mut self, id: u8) {
        let others: Vec<(Event, Option<Event>)> = self
            .players
            .values()
            .filter(|p| p.id != id)
            .map(|p| {
                let f = &p.fighter;
                let ev = Event::Health { id: p.id, health: f.health, armor: f.armor, rev: f.rev };
                let dead = (!f.alive()).then_some(Event::Death { id: p.id, killer: f.death_cause.0, weapon: f.death_cause.1 });
                (ev, dead)
            })
            .collect();
        if let Some(p) = self.players.get_mut(&id) {
            for (h, d) in others {
                p.conn.send_event(h);
                if let Some(d) = d {
                    p.conn.send_event(d);
                }
            }
        }
        self.send_health(id);
        // A restarted client needs its own life state after its Health, just like its roster peers.
        // Replay to this client only: this isn't another death.
        if let Some(p) = self.players.get_mut(&id) {
            let fighter = &p.fighter;
            if !fighter.alive() {
                let (killer, weapon) = fighter.death_cause;
                p.conn.send_event(Event::Death { id, killer, weapon });
            }
        }
    }

    /// The player's loadout, to the player (after a script changed it). Nothing before the session's first report:
    /// until then the list may name only what scripts gave, and the game couldn't tell it from everything it has.
    pub(crate) fn send_loadout(&mut self, id: u8) {
        let Some(p) = self.players.get_mut(&id).filter(|p| p.loadout_reported) else { return };
        let Some(l) = &p.fighter.loadout else { return };
        let ev = Event::Loadout { rev: p.fighter.loadout_rev, current: l.current, weapons: l.to_wire() };
        p.conn.send_event(ev);
    }

    fn died(&mut self, id: u8, killer: u8, weapon: u32) {
        self.weapons.deaths += 1;
        if killer != 0 {
            self.weapons.kills += 1;
        }
        self.log.push(LogLine::Died { id, killer, weapon });
        self.broadcast(Event::Death { id, killer, weapon }, None);
        self.stance_died(id); // SixM v0.2 (protocol 24): nor does it sit
        self.anim_died(id); // SixM v0.2 (protocol 13): its tasks end, carried players come apart
    }

    /// A player's `State` named revision `rev` and these numbers (handle_local).
    pub(crate) fn health_report(&mut self, id: u8, state: &PlayerState, rev: u8, now_us: u64) {
        let strict = self.cfg.health_strict;
        let Some(p) = self.players.get_mut(&id) else { return };
        let dead = state.has(revived_net::proto::flags::DEAD);
        // SixM v0.8: numbers no game can show are evidence whatever revision they name.
        let out_of_range = (state.health > MAX_HEALTH || state.armor > MAX_ARMOR)
            .then(|| format!("reported health {} / armor {} (most is {MAX_HEALTH} / {MAX_ARMOR})", state.health, state.armor));
        let r = p.fighter.report(state.health, state.armor, dead, rev, strict, now_us);
        let (health, armor, held) = (state.health, state.armor, (p.fighter.health, p.fighter.armor));
        if let Some(why) = out_of_range {
            self.flag(id, crate::anticheat::Check::Health, why, now_us);
        } else if let Some(why) = r.suspect {
            let detail = format!("{why}: reported health {health} / armor {armor}, the server holds {} / {}", held.0, held.1);
            self.flag(id, crate::anticheat::Check::Health, detail, now_us);
        }
        if r.correct {
            self.weapons.corrections += 1;
            self.send_health(id);
        }
        if let Some((killer, weapon)) = r.died {
            self.died(id, killer, weapon);
        }
    }

    /// A player's game reported its weapons (handle_local).
    pub(crate) fn loadout_report(&mut self, id: u8, rev: u16, current: u32, weapons: &[(u32, u16)], now_us: u64) {
        let Some(p) = self.players.get_mut(&id) else { return };
        let tell = if p.loadout_reported {
            if !p.loadouts.take(now_us, LOADOUT_RATE, LOADOUT_BURST) || !p.fighter.report_loadout(rev, current, weapons) {
                self.weapons.loadouts_ignored += 1;
                return;
            }
            false
        } else {
            p.loadout_reported = true;
            p.fighter.first_loadout(rev, current, weapons)
        };
        // SixM v0.8: the first weapon it reports that nobody gave it, if any.
        if let Some(&(w, _)) = weapons.iter().find(|(w, _)| *w != 0 && !p.fighter.given.contains(w) && !self.cfg.anticheat.allowed_weapons.contains(w)) {
            self.watch_weapon(id, w, "reported", now_us);
        }
        if tell {
            self.send_loadout(id);
        }
        self.back_show(id); // SixM v0.2 (protocol 25)
    }

    /// A dead player asks to come back at `pos`.
    pub(crate) fn respawn_request(&mut self, id: u8, pos: [f32; 3], heading: f32, now_us: u64) {
        let delay = u64::from(self.cfg.respawn_delay_ms) * 1000;
        let Some(p) = self.players.get_mut(&id) else { return };
        if !pos.iter().all(|c| c.is_finite()) || !heading.is_finite() || !p.fighter.may_respawn(delay, now_us) {
            self.weapons.respawns_refused += 1;
            return;
        }
        p.fighter.respawn();
        p.watch.reset_motion(); // SixM v0.8: the respawn place is no teleport
        self.weapons.respawns += 1;
        self.log.push(LogLine::Respawned { id, pos });
        self.broadcast(Event::Respawn { id, pos, heading }, None);
        self.send_health(id);
    }

    /// A projectile from player `id` (handle_local): checked like a shot, then gated.
    pub(crate) fn projectile(&mut self, id: u8, ev: GameEvent, now_us: u64) {
        let GameEvent::Projectile { origin, vel, model, .. } = &ev else { return };
        let near = self.pos(id).is_none_or(|p| dist(p, *origin) <= crate::combat::SHOT_ORIGIN_SLACK_M);
        let speed = vel.iter().map(|v| v * v).sum::<f32>().sqrt();
        let ok = origin.iter().all(|c| c.is_finite())
            && speed.is_finite()
            && speed <= MAX_PROJECTILE_SPEED
            && near
            && !(self.cfg.anticheat.on && self.cfg.anticheat.blocked_models.contains(model))
            && self.players.get_mut(&id).is_some_and(|p| p.fighter.alive() && p.projectiles.take(now_us, PROJECTILE_RATE, PROJECTILE_BURST));
        if !ok {
            self.weapons.projectiles_dropped += 1;
            return;
        }
        self.gate(ev, now_us);
    }

    /// An explosion from player `id` (handle_local): checked, then gated.
    pub(crate) fn explosion(&mut self, id: u8, ev: GameEvent, now_us: u64) {
        let GameEvent::Explosion { kind, pos, scale, shake, flags, .. } = &ev else { return };
        let near = self.pos(id).is_none_or(|p| dist(p, *pos) <= EXPLOSION_RANGE_M);
        let sane = pos.iter().all(|c| c.is_finite()) && scale.is_finite() && shake.is_finite();
        // SixM v0.2 (protocol 18): explosion types the server refuses from players (`ac_blocked_explosions`).
        let blocked = self.cfg.anticheat.on && self.cfg.anticheat.blocked_explosions.contains(kind);
        let (kind, pos, scale, flags) = (*kind, *pos, *scale, *flags);
        let ok = sane && near && !blocked && self.players.get_mut(&id).is_some_and(|p| p.explosions.take(now_us, EXPLOSION_RATE, EXPLOSION_BURST));
        if !ok {
            self.weapons.explosions_dropped += 1;
            // The dead and their late explosions are refused quietly; the rest is a cheat finding.
            if self.players.get(&id).is_some_and(|p| p.fighter.alive()) || blocked {
                let why = if blocked {
                    format!("caused blocked explosion type {kind}")
                } else if !sane {
                    "sent a malformed explosion".to_string()
                } else if !near {
                    format!("caused an explosion more than {EXPLOSION_RANGE_M} m away")
                } else {
                    format!("caused explosions faster than {EXPLOSION_RATE}/s (burst {EXPLOSION_BURST})")
                };
                self.flag(id, crate::anticheat::Check::Explosions, why, now_us);
            }
            return;
        }
        if !self.recent_explosions.take(Told { at_us: now_us, by: id, pos, kind, scale, flags }) {
            self.weapons.explosions_same += 1;
            return;
        }
        if !self.gate(ev, now_us) {
            self.recent_explosions.forget(id, pos);
        }
    }

    /// A checked game event: to the scripts first while they run, else applied now.
    /// False: refused, because too many wait already.
    pub(crate) fn gate(&mut self, ev: GameEvent, now_us: u64) -> bool {
        // SixM: `block_net_game_event`, as if every script canceled it.
        if self.limits.blocked.has(ev.kind()) {
            self.refuse_game_event(ev, now_us);
            return true;
        }
        if !self.script_gate {
            self.apply_game_event(ev, now_us);
        } else if self.game_events.len() >= MAX_PENDING || self.game_events.iter().filter(|e| e.sender() == ev.sender()).count() >= MAX_PENDING_PER_SENDER {
            self.weapons.pending_full += 1;
            return false;
        } else {
            self.game_events.push(ev);
        }
        true
    }

    /// Applies a game event in this world. Checks again what may have changed while it waited.
    fn apply_game_event(&mut self, ev: GameEvent, now_us: u64) {
        match ev {
            GameEvent::Damage { sender, target, damage, weapon, component, flags, time_ms, .. } => {
                let alive = |s: &Self, id: u8| s.players.get(&id).is_some_and(|p| p.fighter.alive());
                if !alive(self, sender) || !alive(self, target) {
                    self.weapons.hits_on_dead += 1;
                    self.combat.hits_dropped += 1;
                    return;
                }
                let shooter = self.players[&sender].name.clone();
                self.pvp.hurt_someone(&shooter, now_us);
                if damage > crate::combat::DAMAGE_CAP {
                    self.combat.damage_capped += 1;
                }
                let damage = damage.min(crate::combat::DAMAGE_CAP);
                self.combat.hits_delivered += 1;
                self.weapons.damage_applied += 1;
                let t = self.players.get_mut(&target).expect("alive");
                let killed = t.fighter.damage(sender, weapon, damage, flags & hit_flags::WILL_KILL != 0, now_us);
                // Its game plays the reaction; its health follows the Health below.
                t.conn.send_event(Event::Hit { id: sender, target, damage, weapon, component, flags, time_ms });
                self.send_health(target);
                if killed {
                    self.died(target, sender, weapon);
                }
            }
            GameEvent::Explosion { sender, kind, pos, scale, shake, flags, owner, .. } => {
                self.weapons.explosions_relayed += 1;
                let ev = Event::Explosion { id: sender, kind, pos, scale, shake, flags, owner };
                for p in self.players.values_mut().filter(|p| p.id != sender) {
                    if p.state.is_none_or(|(_, s)| dist(s.pos, pos) <= BLAST_RELAY_M) {
                        p.conn.send_event(ev.clone());
                    }
                }
            }
            GameEvent::Fire { sender, handle, pos, children, gas, .. } => self.apply_fire(sender, handle, pos, children, gas, now_us),
            ev @ GameEvent::Ptfx { .. } => self.apply_ptfx(ev),
            GameEvent::Pickup { sender, pickup, spec, .. } => self.pickup_collected(sender, pickup, spec, now_us),
            GameEvent::Projectile { sender, weapon, model, origin, vel, .. } => {
                self.weapons.projectiles_relayed += 1;
                let ev = Event::Projectile { id: sender, weapon, model, origin, vel };
                for p in self.players.values_mut().filter(|p| p.id != sender) {
                    if p.state.is_none_or(|(_, s)| dist(s.pos, origin) <= BLAST_RELAY_M) {
                        p.conn.send_event(ev.clone());
                    }
                }
            }
        }
    }

    /// While on (the script runtime is attached), hits, explosions and projectiles wait in
    /// [`Server::take_game_events`] for `weaponDamageEvent`, `explosionEvent` and `startProjectileEvent`
    /// handlers, and [`Server::resolve_game_event`] applies or drops each. Off: applied at once.
    pub fn set_script_gate(&mut self, on: bool) {
        self.script_gate = on;
        for w in self.buckets.values_mut() {
            w.script_gate = on;
        }
    }

    /// Game events waiting for scripts in every world, in arrival order per world.
    pub fn take_game_events(&mut self) -> Vec<GameEvent> {
        let mut out = std::mem::take(&mut self.game_events);
        for w in self.buckets.values_mut() {
            out.append(&mut w.game_events);
        }
        out
    }

    /// A game event that scripts canceled or the owner blocks, in this world.
    fn refuse_game_event(&mut self, ev: GameEvent, now_us: u64) {
        self.weapons.canceled += 1;
        match ev {
            GameEvent::Damage { .. } => self.combat.hits_dropped += 1,
            // SixM v0.2 (protocol 18): a refused fire goes out in its starter's game too.
            GameEvent::Fire { sender, handle, .. } => self.fire_refused(sender, handle),
            GameEvent::Ptfx { .. } => self.effects.stats.ptfx_dropped += 1,
            GameEvent::Pickup { sender, pickup, .. } => self.pickup_refused(sender, pickup, now_us),
            GameEvent::Explosion { sender, pos, .. } => self.recent_explosions.forget(sender, pos),
            _ => {}
        }
    }

    /// Applies a game event scripts let through, or counts one they canceled. `now_us` is the server clock; an
    /// older one (0) means the newest `handle` or `tick` was given. The event's world must still hold
    /// its players (a player who left or moved since makes it a no-op).
    pub fn resolve_game_event(&mut self, ev: GameEvent, canceled: bool, now_us: u64) {
        // A caller without a clock of its own (a pump given none) gets the server's newest.
        let now_us = now_us.max(self.clock_us);
        let b = ev.bucket();
        let root = self.bucket_id;
        let world = if b == root { Some(&mut *self) } else { self.buckets.get_mut(&b) };
        let Some(w) = world else { return };
        if canceled {
            w.refuse_game_event(ev, now_us);
        } else {
            w.apply_game_event(ev, now_us);
        }
        if b != root {
            let lines: Vec<LogLine> = self.buckets.get_mut(&b).map(|w| w.log.drain(..).collect()).unwrap_or_default();
            self.log.extend(lines);
        }
    }

    /// Player `id`'s health, life and weapons, wherever it is.
    pub fn fighter(&self, id: u8) -> Option<&Combatant> {
        self.all_players().find(|p| p.id == id).map(|p| &p.fighter)
    }

    /// A script changes player `id`'s weapons or armor. The player hears its new loadout (or health). False: no
    /// such player, or nothing to change (`SetPedAmmo` for a weapon it doesn't hold, armor for the dead).
    pub fn change_weapons(&mut self, id: u8, change: WeaponChange) -> bool {
        let Some(b) = self.world_of(id) else { return false };
        let root = self.bucket_id;
        let w = if b == root { &mut *self } else { self.buckets.get_mut(&b).expect("world of a player") };
        let f = &mut w.players.get_mut(&id).expect("in its world").fighter;
        match change {
            WeaponChange::Give { weapon, ammo, in_hand } => f.give(weapon, ammo, in_hand),
            WeaponChange::Remove { weapon } => f.remove(weapon),
            WeaponChange::RemoveAll => f.remove_all(),
            WeaponChange::SetAmmo { weapon, ammo } => {
                if !f.set_ammo(weapon, ammo) {
                    return false;
                }
            }
            WeaponChange::SetArmor { armor } => {
                if !f.alive() {
                    return false;
                }
                f.set_armor(armor);
                w.send_health(id);
                return true;
            }
            WeaponChange::SetHealth { health } => {
                if !f.alive() {
                    return false;
                }
                f.set_health(health);
                w.send_health(id);
                return true;
            }
            WeaponChange::Revive => {
                if f.alive() {
                    return false;
                }
                // Like an agreed respawn, where the player is now: no delay, and no teleport for the cheat checks.
                f.respawn();
                let p = w.players.get_mut(&id).expect("in its world");
                p.watch.reset_motion();
                let (pos, heading) = p.state.map_or(([0.0; 3], 0.0), |(_, s)| ([s.pos[0] as f32, s.pos[1] as f32, s.pos[2] as f32], s.heading));
                w.weapons.respawns += 1;
                w.log.push(LogLine::Respawned { id, pos });
                w.broadcast(Event::Respawn { id, pos, heading }, None);
                w.send_health(id);
                return true;
            }
        }
        w.send_loadout(id);
        w.back_changed(id, change); // SixM v0.2 (protocol 25)
        true
    }

    /// The weapon counters over every world.
    pub fn weapon_stats(&self) -> WeaponStats {
        let mut s = self.weapons;
        for w in self.buckets.values() {
            s.add(&w.weapons);
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: u64 = 1_000_000;

    #[test]
    fn armor_takes_damage_first_and_zero_health_is_death() {
        let mut c = Combatant { armor: 30, ..Default::default() };
        assert!(!c.damage(2, 77, 50, false, S));
        assert_eq!((c.health, c.armor, c.rev), (180, 0, 1));
        assert!(c.damage(2, 77, 500, false, 2 * S));
        assert_eq!((c.health, c.dead_since, c.death_cause), (0, Some(2 * S), (2, 77)));
        assert!(!c.damage(3, 1, 10, false, 3 * S), "the dead take no more damage");
        assert_eq!(c.rev, 2);
    }

    #[test]
    fn will_kill_kills_through_armor() {
        let mut c = Combatant { armor: 100, ..Default::default() };
        assert!(c.damage(4, 9, 1, true, S));
        assert_eq!(c.death_cause, (4, 9));
    }

    #[test]
    fn reports_about_an_older_revision_are_ignored() {
        let mut c = Combatant::default();
        c.damage(2, 77, 50, false, S);
        // The player's state still shows full health: it hasn't applied revision 1.
        assert_eq!(c.report(200, 0, false, 0, false, S), Reported::default());
        assert_eq!(c.health, 150);
        // Once applied, a fall that cost 20 more is taken.
        let r = c.report(130, 0, false, 1, false, 2 * S);
        assert!(r.changed && r.died.is_none() && !r.correct);
        assert_eq!(c.health, 130);
    }

    #[test]
    fn own_death_is_credited_to_the_recent_attacker_only() {
        let mut c = Combatant::default();
        c.damage(5, 33, 20, false, S);
        let r = c.report(0, 0, true, 1, false, S + KILL_CREDIT_US);
        assert_eq!(r.died, Some((5, 33)));
        let mut c = Combatant::default();
        c.damage(5, 33, 20, false, S);
        let r = c.report(0, 0, true, 1, false, S + KILL_CREDIT_US + 1);
        assert_eq!(r.died, Some((0, 0)), "too long ago: a plain death");
    }

    #[test]
    fn healing_is_taken_unless_strict() {
        let mut c = Combatant { health: 50, ..Default::default() };
        assert!(c.report(200, 100, false, 0, false, S).changed);
        assert_eq!((c.health, c.armor), (200, 100));

        let mut c = Combatant { health: 50, ..Default::default() };
        let r = c.report(200, 100, false, 0, true, S);
        assert!(r.correct && r.changed);
        assert_eq!((c.health, c.armor, c.rev), (REGEN_CAP, 0, 1));
        // The correction is resent at most once a second.
        assert!(!c.report(200, 0, false, 1, true, S + 1).correct);
        assert!(c.report(200, 0, false, 1, true, S + CORRECTION_EVERY_US).correct);
        // Regeneration up to the cap is fine.
        let mut c = Combatant { health: 50, ..Default::default() };
        assert_eq!(c.report(90, 0, false, 0, true, S), Reported { changed: true, died: None, correct: false, suspect: None });
    }

    #[test]
    fn health_zero_without_the_dead_flag_says_nothing() {
        let mut c = Combatant::default();
        assert_eq!(c.report(0, 0, false, 0, false, S), Reported::default());
        assert!(c.alive());
        assert_eq!(c.health, MAX_HEALTH);
    }

    #[test]
    fn the_dead_stay_dead_until_the_server_respawns_them() {
        let mut c = Combatant::default();
        c.damage(2, 1, 999, false, S);
        let r = c.report(200, 0, false, 1, false, 2 * S);
        assert!(r.correct && !r.changed);
        assert!(!c.alive());
        assert!(!c.may_respawn(5 * S, 5 * S));
        assert!(c.may_respawn(5 * S, 6 * S));
        c.respawn();
        assert!(c.alive());
        assert_eq!((c.health, c.armor), (MAX_HEALTH, 0));
        assert!(!c.may_respawn(0, 7 * S), "the living don't respawn");
    }

    #[test]
    fn the_first_report_joins_what_scripts_changed_before_it() {
        // Nothing changed: nothing to tell.
        let mut c = Combatant::default();
        assert!(!c.first_loadout(0, 5, &[(5, 10)]));
        // Given and taken before the game said what it holds.
        let mut c = Combatant::default();
        c.give(7, 20, true);
        c.give(5, 4, false);
        c.remove(6);
        assert!(c.first_loadout(0, 6, &[(5, 10), (6, 1), (8, 3)]));
        let l = c.loadout.clone().unwrap();
        assert_eq!((l.current, l.to_wire()), (7, vec![(5, 14), (7, 20), (8, 3)]));
        assert!(!c.fire(9), "the list is whole now");
        assert!(!c.report_loadout(0, 6, &[(6, 1)]), "the game hasn't heard the result yet");
        // Everything taken away: whatever the game holds goes.
        let mut c = Combatant::default();
        c.remove_all();
        assert!(c.first_loadout(0, 5, &[(5, 10)]));
        assert_eq!(c.loadout, Some(Loadout::default()));
        // The game restarted: the server's list stands, and a matching game still learns the revision.
        let mut c = Combatant::default();
        c.first_loadout(0, 5, &[(5, 10)]);
        c.give(7, 1, false);
        assert!(c.first_loadout(0, 0, &[]));
        assert_eq!(c.loadout.clone().unwrap().to_wire(), [(5, 10), (7, 1)]);
        assert!(c.first_loadout(0, 5, &[(5, 10), (7, 1)]));
    }

    #[test]
    fn loadout_reports_and_script_changes() {
        let mut c = Combatant::default();
        assert!(c.fire(77), "unknown loadout: anything goes");
        let mut gifted = Combatant::default();
        gifted.give(5, 10, false);
        assert!(gifted.fire(77), "a gift says nothing about the player's other weapons");
        gifted.remove(5);
        assert!(gifted.fire(77) && !gifted.fire(5), "taking one back leaves the others");
        gifted.give(5, 1, false);
        assert!(gifted.fire(5));
        gifted.remove_all();
        assert!(!gifted.fire(77));
        assert!(c.report_loadout(0, 77, &[(77, 2)]));
        assert!(c.fire(77) && c.fire(77) && c.fire(77));
        assert_eq!(c.loadout.as_ref().unwrap().weapons[&77], 0, "ammo counts down to 0");
        assert!(!c.fire(88));
        assert!(c.fire(0), "unarmed");
        c.remove(77);
        assert_eq!(c.loadout_rev, 1);
        // A report from before the removal doesn't bring the weapon back.
        assert!(!c.report_loadout(0, 77, &[(77, 30)]));
        assert!(!c.fire(77));
        c.give(88, 100, true);
        c.give(88, 50, false);
        let l = c.loadout.clone().unwrap();
        assert_eq!((l.current, l.weapons[&88]), (88, 150));
        assert!(c.set_ammo(88, 7));
        assert!(!c.set_ammo(99, 7));
        c.remove_all();
        assert_eq!(c.loadout, Some(Loadout::default()));
        assert_eq!(c.loadout_rev, 5);
    }

    #[test]
    fn one_explosion_two_games_had_is_told_once() {
        let boom = |by, x, at_us| Told { at_us, by, pos: [x, 0.0, 5.0], kind: 7, scale: 1.0, flags: 1 };
        let mut r = RecentExplosions::default();
        assert!(r.take(boom(1, 10.0, S)));
        assert!(!r.take(boom(2, 12.0, S + 200_000)), "the other game had it too");
        assert!(r.take(boom(1, 12.0, S + 200_000)), "a player's own next one is another");
        assert!(r.take(boom(2, 20.0, S + 200_000)), "elsewhere");
        assert!(r.take(boom(2, 10.0, 3 * S)), "later");
    }

    #[test]
    fn nobody_hides_anothers_explosion_behind_a_lesser_one() {
        let boom = |by, kind, scale, flags| Told { at_us: S, by, pos: [1.0, 2.0, 3.0], kind, scale, flags };
        let mut r = RecentExplosions::default();
        assert!(r.take(boom(1, 7, 0.0, 1)) && r.take(boom(1, 7, 1.0, 2)) && r.take(boom(1, 8, 1.0, 1)));
        assert!(r.take(boom(2, 7, 1.0, 1)), "weaker, invisible or another type: not the same");
        assert!(!r.take(boom(3, 7, 1.0, 1)));
        r.forget(2, [1.0, 2.0, 3.0]);
        assert!(r.take(boom(3, 7, 1.0, 1)), "the one before was cancelled");
    }
}
