//! SixM v0.8: server-side cheat detection (docs/sixm/anticheat.md). No wire change.
//!
//! The server already refuses much of what a cheating client sends (shots out of range, hits past the damage
//! cap, writes to entities it doesn't own, events over budget). This module notices the attempts and names the
//! player: impossible speed, teleports, invalid health and armor, weapons the server never gave, unauthorized or
//! flooding entity creation, and unregistered, malformed or flooding network events.
//!
//! - **Find** ([`Watch`], [`Server::flag`]): each world checks its own players as their packets arrive and keeps
//!   [`Finding`]s. A check reports a player at most once per [`REPORT_EVERY_US`]; what it held back is counted in
//!   the next report, so a flood is one line, not thousands.
//! - **Judge** ([`Enforcer`]): the main loop drains the findings ([`enforce`]) and applies the check's
//!   [`Action`]: `log`, or `kick` / `ban` once a player has [`Settings::strikes`] findings of that check within
//!   [`Settings::window_s`]. Players allowed the ACE object `anticheat.bypass.<check>` (or `anticheat.bypass`) are
//!   only logged. Every judgement is kept for the dashboard and goes to the audit log.
//!
//! Thresholds are set so the bots and soak runs (walkers, drivers at 18 m/s, shooters, deaths and respawns, lossy
//! and jittery links, crashes and rejoins) produce no finding; see docs/sixm/anticheat.md for the tuning runs.

use std::collections::{BTreeMap, VecDeque};

use crate::combat::Bucket;
use crate::Server;

/// A check reports the same player at most this often.
pub const REPORT_EVERY_US: u64 = 2_000_000;
/// Judgements kept for the dashboard.
pub const KEEP: usize = 500;
/// `WEAPON_UNARMED` (joaat "weapon_unarmed"): fists are never a weapon someone has to be given.
pub const UNARMED: u32 = 0xA271_9263;
/// A player counts as driving for this long after it last reported a vehicle (it may be thrown clear at speed).
pub const VEHICLE_GRACE_US: u64 = 3_000_000;
/// SixM v0.2 (protocol 11): a player counts as flying for this long after it last reported an aircraft (a pilot
/// who bails out keeps the plane's speed for a while).
pub const AIRCRAFT_GRACE_US: u64 = 8_000_000;
/// Metres of movement past the speed limit forgiven before speed is flagged (lossy, jittery links bunch
/// several states into one arrival).
pub const SPEED_SLACK_M: f64 = 60.0;

/// Script velocities whose speed is allowed at once.
const MAX_THROWN: usize = 16;

/// One kind of check.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Check {
    Speed,
    Teleport,
    Health,
    Weapons,
    Entities,
    Events,
    /// SixM v0.2 (protocol 18): explosions, fires and networked particle effects out of range, too fast, past
    /// the server's caps, or of a type `ac_blocked_explosions` names.
    Explosions,
}

impl Check {
    pub const ALL: [Check; 7] = [Check::Speed, Check::Teleport, Check::Health, Check::Weapons, Check::Entities, Check::Events, Check::Explosions];

    pub fn name(self) -> &'static str {
        match self {
            Check::Speed => "speed",
            Check::Teleport => "teleport",
            Check::Health => "health",
            Check::Weapons => "weapons",
            Check::Entities => "entities",
            Check::Events => "events",
            Check::Explosions => "explosions",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// What a check does about a player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// The check doesn't run.
    Off,
    /// Logged and kept as evidence.
    Log,
    /// Removed from the server once it has enough strikes.
    Kick,
    /// Banned (its `sixm:` identifier, else its address) and removed once it has enough strikes.
    Ban,
}

impl Action {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s.trim().trim_matches('"').to_ascii_lowercase().as_str() {
            "off" => Ok(Action::Off),
            "log" => Ok(Action::Log),
            "kick" => Ok(Action::Kick),
            "ban" => Ok(Action::Ban),
            other => Err(format!("expected off, log, kick or ban, got {other:?}")),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Action::Off => "off",
            Action::Log => "log",
            Action::Kick => "kick",
            Action::Ban => "ban",
        }
    }
}

/// The `anticheat` and `ac_*` config keys.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// `anticheat = false` turns every check off.
    pub on: bool,
    /// Per check, in [`Check::ALL`] order. Weapons is off by default: it needs a server whose scripts hand out
    /// every weapon (`GiveWeaponToPed`).
    pub actions: [Action; 7],
    /// Findings of one check within `window_s` before `kick` or `ban` acts.
    pub strikes: u32,
    pub window_s: u32,
    /// `ac_ban`: how long an anticheat ban lasts (`None`: permanently).
    pub ban_secs: Option<u64>,
    /// Horizontal metres per second on foot, and in (or just out of) a vehicle.
    pub foot_speed: f64,
    pub vehicle_speed: f64,
    /// SixM v0.2 (protocol 11): in (or just out of) a plane, helicopter or blimp.
    pub aircraft_speed: f64,
    /// A jump of more than this many metres past what the speed limit allows in the time since the last state.
    pub teleport_m: f64,
    /// Weapon hashes anyone may hold without being given them (fists by default).
    pub allowed_weapons: Vec<u32>,
    /// Entity models players may never network.
    pub blocked_models: Vec<u32>,
    /// Entities a player may network: this many a second on average, bursts up to `entity_burst`.
    pub entity_rate: f64,
    pub entity_burst: f64,
    /// SixM v0.2 (protocol 18): explosion types players' games may never cause (`ac_blocked_explosions`, decimal
    /// numbers as `AddExplosion` takes them). Refused while `anticheat` is on, whatever `ac_explosions` says.
    pub blocked_explosions: Vec<u16>,
}

impl Default for Settings {
    fn default() -> Self {
        use Action::*;
        Self {
            on: true,
            actions: [Log, Log, Log, Off, Log, Log, Log],
            strikes: 3,
            window_s: 60,
            ban_secs: Some(7 * 86_400),
            foot_speed: 25.0,
            vehicle_speed: 150.0,
            aircraft_speed: 250.0,
            teleport_m: 150.0,
            allowed_weapons: vec![UNARMED],
            blocked_models: Vec::new(),
            entity_rate: 5.0,
            entity_burst: 30.0,
            blocked_explosions: Vec::new(),
        }
    }
}

fn hashes(v: &str) -> Result<Vec<u32>, String> {
    v.split(',')
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .map(|h| u32::from_str_radix(h.trim_start_matches("0x"), 16).map_err(|_| format!("{h:?} is not a hex hash")))
        .collect()
}

impl Settings {
    /// What `check` does now.
    pub fn action(&self, check: Check) -> Action {
        if self.on {
            self.actions[check.index()]
        } else {
            Action::Off
        }
    }

    pub fn is_key(k: &str) -> bool {
        k == "anticheat" || k.starts_with("ac_")
    }

    /// One config line. `v` is the raw value (quotes allowed).
    pub fn set(&mut self, k: &str, v: &str) -> Result<(), String> {
        let v = v.trim();
        let text = v.trim_matches('"');
        let positive = |what: &str| -> Result<f64, String> {
            text.parse::<f64>().ok().filter(|n| n.is_finite() && *n > 0.0).ok_or_else(|| format!("{k}: expected a positive number of {what}"))
        };
        match k {
            "anticheat" => self.on = text.parse().map_err(|_| "anticheat expects true or false".to_string())?,
            "ac_strikes" => self.strikes = text.parse().ok().filter(|n| (1..=100).contains(n)).ok_or("ac_strikes must be 1..100")?,
            "ac_window" => self.window_s = text.parse().ok().filter(|n| (1..=86_400).contains(n)).ok_or("ac_window must be 1..86400 seconds")?,
            "ac_ban" => self.ban_secs = crate::admin::parse_duration(text).map_err(|e| format!("ac_ban: {e}"))?,
            "ac_foot_speed" => self.foot_speed = positive("m/s")?,
            "ac_vehicle_speed" => self.vehicle_speed = positive("m/s")?,
            "ac_aircraft_speed" => self.aircraft_speed = positive("m/s")?,
            "ac_teleport_m" => self.teleport_m = positive("metres")?,
            "ac_entity_rate" => self.entity_rate = positive("entities a second")?,
            "ac_entity_burst" => self.entity_burst = positive("entities")?.max(1.0),
            "ac_allowed_weapons" => self.allowed_weapons = hashes(text).map_err(|e| format!("ac_allowed_weapons: {e}"))?,
            "ac_blocked_models" => self.blocked_models = hashes(text).map_err(|e| format!("ac_blocked_models: {e}"))?,
            "ac_blocked_explosions" => {
                self.blocked_explosions = text
                    .split(',')
                    .map(str::trim)
                    .filter(|t| !t.is_empty())
                    .map(|t| t.parse::<u16>().map_err(|_| format!("ac_blocked_explosions: {t:?} is not an explosion type (0..65535)")))
                    .collect::<Result<_, _>>()?
            }
            _ => {
                let name = k.strip_prefix("ac_").unwrap_or_default();
                let Some(c) = Check::ALL.iter().find(|c| c.name() == name) else { return Err(format!("unknown key {k:?}")) };
                self.actions[c.index()] = Action::parse(text).map_err(|e| format!("{k}: {e}"))?;
            }
        }
        Ok(())
    }

    /// For the log at start and the dashboard: `speed=log teleport=log ...`.
    pub fn summary(&self) -> String {
        if !self.on {
            return "off".into();
        }
        Check::ALL.iter().map(|c| format!("{}={}", c.name(), self.action(*c).name())).collect::<Vec<_>>().join(" ")
    }
}

/// Where a player last was, for the speed and teleport checks.
/// SixM v0.4 (protocol 31): movement up to this far past the speed limit is jitter, not a teleport.
const JUMP_SLACK_M: f64 = 5.0;

#[derive(Clone, Copy, Debug)]
struct Fix {
    xy: [f64; 2],
    at_us: u64,
    epoch: u64,
}

/// One player's cheat checks. Lives in its `Player` and moves with it between worlds.
#[derive(Clone, Debug)]
pub struct Watch {
    fix: Option<Fix>,
    /// Metres moved past the speed limit, net of what slower movement since gave back (at least -slack).
    excess_m: f64,
    /// Counts as driving until then.
    vehicle_until_us: u64,
    /// SixM v0.2 (protocol 11): counts as flying until then.
    aircraft_until_us: u64,
    last_report: [Option<u64>; 7],
    held_back: [u32; 7],
    creates: Bucket,
    /// SixM v0.6: a server script moves the player on purpose until then (an admin menu's noclip or teleport,
    /// `SixM.ExemptPlayerMovement`): no speed or teleport findings, and movement starts afresh after it.
    free_until_us: u64,
    /// SixM v0.4 (protocol 31): a script gave the player this speed (`SetEntityVelocity`), allowed until then.
    thrown: Vec<(u16, f64, u64)>,
}

impl Default for Watch {
    fn default() -> Self {
        Self { fix: None, excess_m: 0.0, vehicle_until_us: 0, aircraft_until_us: 0, last_report: [None; 7], held_back: [0; 7], creates: Bucket::new(f64::MAX), free_until_us: 0, thrown: Vec::new() }
    }
}

impl Watch {
    /// SixM v0.2 (protocol 11): the player's state at `now_us` reports an aircraft; until [`AIRCRAFT_GRACE_US`]
    /// after the last one, the speed and teleport checks use `ac_aircraft_speed`.
    pub fn flying(&mut self, now_us: u64) {
        self.aircraft_until_us = now_us + AIRCRAFT_GRACE_US;
    }

    /// SixM v0.6: no speed or teleport findings until `until_us` (0 ends an exemption now).
    pub fn exempt_movement(&mut self, until_us: u64) {
        self.free_until_us = until_us;
        self.excess_m = 0.0;
    }

    /// SixM v0.4 (protocol 31): a server script gave the player `speed` m/s; it may go that fast until `until_us`.
    /// `rev` is the script's order; a newer, slower one doesn't end it.
    pub fn thrown(&mut self, rev: u16, speed: f64, until_us: u64) {
        self.not_thrown(rev);
        if self.thrown.len() >= MAX_THROWN {
            self.thrown.remove(0);
        }
        self.thrown.push((rev, speed, until_us));
    }

    /// The game didn't take the velocity of order `rev`.
    pub fn not_thrown(&mut self, rev: u16) {
        self.thrown.retain(|t| t.0 != rev);
    }

    fn speed_limit(&self, s: &Settings, now_us: u64) -> f64 {
        let limit = if now_us < self.aircraft_until_us {
            s.aircraft_speed.max(s.vehicle_speed)
        } else if now_us < self.vehicle_until_us {
            s.vehicle_speed
        } else {
            s.foot_speed
        };
        self.thrown.iter().filter(|t| now_us < t.2).fold(limit, |l, t| l.max(t.1))
    }

    /// SixM v0.4 (protocol 31): when a report at `pos` is farther from the last one than the player could have gone:
    /// how near a script's teleport target it must be to pass for that teleport (it may have moved on since).
    /// And where it was.
    pub fn jump(&self, s: &Settings, pos: [f64; 3], now_us: u64) -> Option<(f64, [f64; 2])> {
        let last = self.fix?;
        let allowed = self.speed_limit(s, now_us) * now_us.saturating_sub(last.at_us) as f64 / 1e6;
        let d = (pos[0] - last.xy[0]).hypot(pos[1] - last.xy[1]);
        (d > allowed + JUMP_SLACK_M).then_some((s.teleport_m + allowed, last.xy))
    }

    /// The next movement starts afresh (a respawn, a server move, a new session or world).
    pub fn reset_motion(&mut self) {
        self.fix = None;
        self.excess_m = 0.0;
    }

    /// A state from the player's game at `pos`, arriving at `now_us`. `epoch` changes when the server knows the
    /// player's place restarted (a new session or world). `alive`: neither its game nor the server says dead.
    pub fn moved(&mut self, s: &Settings, pos: [f64; 3], in_vehicle: bool, alive: bool, epoch: u64, now_us: u64) -> Option<(Check, String)> {
        if !pos.iter().all(|c| c.is_finite()) {
            return None;
        }
        if in_vehicle {
            self.vehicle_until_us = now_us + VEHICLE_GRACE_US;
        }
        let here = Fix { xy: [pos[0], pos[1]], at_us: now_us, epoch };
        let last = self.fix.replace(here);
        if now_us < self.free_until_us {
            // Moved on purpose by a server script: the next state after the exemption measures from here.
            self.excess_m = 0.0;
            return None;
        }
        if !alive {
            self.reset_motion();
            return None;
        }
        let Some(last) = last.filter(|l| l.epoch == epoch && now_us >= l.at_us) else {
            self.excess_m = 0.0;
            return None;
        };
        let dt = (now_us - last.at_us) as f64 / 1e6;
        let d = ((here.xy[0] - last.xy[0]).powi(2) + (here.xy[1] - last.xy[1]).powi(2)).sqrt();
        let driving = now_us < self.vehicle_until_us;
        let flying = now_us < self.aircraft_until_us;
        let limit = self.speed_limit(s, now_us);
        let allowed = limit * dt;
        let how = if flying { "in an aircraft" } else if driving { "in a vehicle" } else { "on foot" };
        if s.action(Check::Teleport) != Action::Off && d > allowed + s.teleport_m {
            self.excess_m = 0.0;
            return Some((Check::Teleport, format!("moved {d:.0} m in {:.2} s {how} (limit {limit:.0} m/s + {:.0} m)", dt, s.teleport_m)));
        }
        self.excess_m = (self.excess_m + d - allowed).max(-SPEED_SLACK_M);
        if s.action(Check::Speed) != Action::Off && self.excess_m > SPEED_SLACK_M {
            self.excess_m = 0.0;
            let speed = if dt > 0.0 { d / dt } else { f64::INFINITY };
            return Some((Check::Speed, format!("{speed:.0} m/s {how}, {:.0} m past the {limit:.0} m/s limit", SPEED_SLACK_M)));
        }
        None
    }

    /// One more networked entity: false when over the creation budget.
    pub fn create(&mut self, s: &Settings, now_us: u64) -> bool {
        self.creates.take(now_us, s.entity_rate, s.entity_burst)
    }

    /// May `check` report now? `Some(n)`: yes, and `n` reports were held back since the last one.
    fn report(&mut self, check: Check, now_us: u64) -> Option<u32> {
        let i = check.index();
        if self.last_report[i].is_some_and(|t| now_us.saturating_sub(t) < REPORT_EVERY_US) {
            self.held_back[i] = self.held_back[i].saturating_add(1);
            return None;
        }
        self.last_report[i] = Some(now_us);
        Some(std::mem::take(&mut self.held_back[i]))
    }
}

/// Something a check saw, for [`Enforcer::judge`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub id: u8,
    pub name: String,
    /// Its `sixm:` identifier, else its `ip:` one, else empty.
    pub identifier: String,
    pub check: Check,
    pub detail: String,
    /// Server clock.
    pub at_us: u64,
}

/// What the anticheat did about a finding.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Detection {
    /// Unix seconds.
    pub at: u64,
    pub id: u8,
    pub name: String,
    pub identifier: String,
    pub check: Check,
    pub detail: String,
    /// Findings of this check for this player within the window, this one included.
    pub strikes: u32,
    /// What was done: [`Action::Log`] until the strikes are reached (and always for exempt players).
    pub action: Action,
    /// The player holds `anticheat.bypass.<check>`.
    pub exempt: bool,
}

impl Detection {
    /// One line for the server log and the audit log.
    pub fn line(&self) -> String {
        let who = if self.identifier.is_empty() { String::new() } else { format!(" {}", self.identifier) };
        let what = match (self.exempt, self.action) {
            (true, _) => "logged (exempt)".to_string(),
            (_, Action::Kick) => "kicked".into(),
            (_, Action::Ban) => "banned".into(),
            _ => "logged".into(),
        };
        format!("anticheat: {} #{} {:?}{who}: {} [{}, strike {}]", self.check.name(), self.id, self.name, self.detail, what, self.strikes)
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Strikes and the judgements kept for the dashboard.
pub struct Enforcer {
    /// (identifier or `#id`, check) -> when its findings were made, server clock.
    strikes: BTreeMap<(String, Check), VecDeque<u64>>,
    recent: VecDeque<Detection>,
    clock: Box<dyn Fn() -> u64 + Send>,
    /// Detections made, by check.
    pub counts: [u64; 7],
}

impl Default for Enforcer {
    fn default() -> Self {
        Self { strikes: BTreeMap::new(), recent: VecDeque::new(), clock: Box::new(unix_now), counts: [0; 7] }
    }
}

impl std::fmt::Debug for Enforcer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Enforcer").field("recent", &self.recent.len()).field("counts", &self.counts).finish()
    }
}

impl Enforcer {
    /// Replaces the clock (Unix seconds), for tests.
    pub fn with_clock(mut self, clock: impl Fn() -> u64 + Send + 'static) -> Self {
        self.clock = Box::new(clock);
        self
    }

    /// Decides what to do about `f`. Doesn't act: [`enforce`] does.
    pub fn judge(&mut self, s: &Settings, f: &Finding, exempt: bool) -> Detection {
        let window_us = u64::from(s.window_s) * 1_000_000;
        let who = if f.identifier.is_empty() { format!("#{}", f.id) } else { f.identifier.clone() };
        let times = self.strikes.entry((who.clone(), f.check)).or_default();
        times.retain(|t| f.at_us.saturating_sub(*t) < window_us);
        times.push_back(f.at_us);
        let strikes = times.len() as u32;
        let wanted = s.action(f.check);
        let action = match wanted {
            Action::Kick | Action::Ban if !exempt && strikes >= s.strikes => wanted,
            _ => Action::Log,
        };
        if action != Action::Log {
            self.strikes.retain(|(w, _), _| *w != who);
        }
        // Forget players whose window has passed.
        if self.strikes.len() > 4096 {
            self.strikes.retain(|_, t| t.back().is_some_and(|last| f.at_us.saturating_sub(*last) < window_us));
        }
        let d = Detection {
            at: (self.clock)(),
            id: f.id,
            name: f.name.clone(),
            identifier: f.identifier.clone(),
            check: f.check,
            detail: f.detail.clone(),
            strikes,
            action,
            exempt,
        };
        self.counts[f.check.index()] += 1;
        if self.recent.len() == KEEP {
            self.recent.pop_front();
        }
        self.recent.push_back(d.clone());
        d
    }

    /// The last [`KEEP`] judgements, newest last.
    pub fn recent(&self) -> impl DoubleEndedIterator<Item = &Detection> {
        self.recent.iter()
    }
}

/// Drains every world's findings and acts on them: logs, kicks ([`Server::drop_player`]) and bans
/// ([`crate::admin::Access::ban`]). `exempt(name, object)` answers ACE questions for a player. Returns the
/// judgements, for the server log, the audit log and the dashboard.
pub fn enforce(
    server: &mut Server,
    enforcer: &mut Enforcer,
    access: &crate::admin::Shared,
    exempt: impl Fn(&str, &str) -> bool,
    now_us: u64,
) -> Vec<Detection> {
    let findings = server.take_cheats();
    if findings.is_empty() {
        return Vec::new();
    }
    let settings = server.config().anticheat.clone();
    let mut removed: Vec<u8> = Vec::new();
    let mut out = Vec::with_capacity(findings.len());
    for f in findings {
        if removed.contains(&f.id) {
            continue; // already gone for an earlier finding in this batch
        }
        let bypass = exempt(&f.name, &format!("anticheat.bypass.{}", f.check.name()));
        let mut d = enforcer.judge(&settings, &f, bypass);
        let reason = format!("cheating detected ({})", f.check.name());
        match d.action {
            Action::Ban => {
                let banned = match access.lock() {
                    Ok(mut a) if !f.identifier.is_empty() => a.ban(&f.identifier, settings.ban_secs, "anticheat", &format!("{reason}: {}", f.detail)).map(|_| ()),
                    Ok(_) => Err("no identifier to ban".into()),
                    Err(_) => Err("the ban list is unavailable".into()),
                };
                if let Err(e) = banned {
                    d.detail = format!("{} (ban failed: {e}; kicked instead)", d.detail);
                    d.action = Action::Kick;
                }
                server.drop_player(f.id, &reason, &format!("anticheat: {}", f.check.name()), now_us);
                removed.push(f.id);
            }
            Action::Kick => {
                server.drop_player(f.id, &reason, &format!("anticheat: {}", f.check.name()), now_us);
                removed.push(f.id);
            }
            _ => {}
        }
        out.push(d);
    }
    out
}

impl Server {
    /// Player `id` of this world did something check `check` objects to. Kept as a [`Finding`] unless the check
    /// is off or reported this player less than [`REPORT_EVERY_US`] ago.
    pub(crate) fn flag(&mut self, id: u8, check: Check, detail: String, now_us: u64) {
        if self.cfg.anticheat.action(check) == Action::Off {
            return;
        }
        let Some(p) = self.players.get_mut(&id) else { return };
        let Some(held) = p.watch.report(check, now_us) else { return };
        let detail = if held > 0 { format!("{detail} (+{held} more since the last report)") } else { detail };
        let identifier = p.identifiers.iter().find(|i| i.starts_with("sixm:")).or_else(|| p.identifiers.first()).cloned().unwrap_or_default();
        self.cheats.push(Finding { id, name: p.name.clone(), identifier, check, detail, at_us: now_us });
    }

    /// Reports player `id`, wherever it is, from outside the server (the script runtime: events nobody
    /// registered). Throttled like the server's own checks.
    pub fn report_cheat(&mut self, id: u8, check: Check, detail: String, now_us: u64) {
        if self.players.contains_key(&id) {
            self.flag(id, check, detail, now_us);
        } else if let Some(w) = self.buckets.values_mut().find(|w| w.players.contains_key(&id)) {
            w.flag(id, check, detail, now_us);
        }
    }

    /// The server itself moved player `id` (a script's teleport): its next state starts the speed and
    /// teleport checks afresh. False if there is no such player.
    pub fn allow_teleport(&mut self, id: u8) -> bool {
        let world = if self.players.contains_key(&id) { Some(&mut *self) } else { self.buckets.values_mut().find(|w| w.players.contains_key(&id)) };
        match world.and_then(|w| w.players.get_mut(&id)) {
            Some(p) => {
                p.watch.reset_motion();
                true
            }
            None => false,
        }
    }

    /// SixM v0.6: a server script moves player `id` on purpose for the next `for_us` (an admin menu's noclip or
    /// teleport): its speed and teleport checks find nothing until then. 0 ends it. False if there is no such player.
    pub fn exempt_movement(&mut self, id: u8, for_us: u64, now_us: u64) -> bool {
        let world = if self.players.contains_key(&id) { Some(&mut *self) } else { self.buckets.values_mut().find(|w| w.players.contains_key(&id)) };
        match world.and_then(|w| w.players.get_mut(&id)) {
            Some(p) => {
                p.watch.exempt_movement(if for_us == 0 { 0 } else { now_us.saturating_add(for_us) });
                true
            }
            None => false,
        }
    }

    /// Every world's findings since the last call, in arrival order per world.
    pub fn take_cheats(&mut self) -> Vec<Finding> {
        let mut out = std::mem::take(&mut self.cheats);
        for w in self.buckets.values_mut() {
            out.append(&mut w.cheats);
        }
        out
    }

    /// A player's state arrived (handle_local): speed and teleports.
    pub(crate) fn watch_motion(&mut self, id: u8, now_us: u64) {
        let s = &self.cfg.anticheat;
        if s.action(Check::Speed) == Action::Off && s.action(Check::Teleport) == Action::Off {
            return;
        }
        let Some(p) = self.players.get_mut(&id) else { return };
        let Some((_, st)) = p.state else { return };
        let alive = p.fighter.alive() && !st.has(revived_net::proto::flags::DEAD);
        // SixM v0.2 (protocol 11): planes and helicopters go faster than road vehicles. The class is the player's
        // own word; a lie buys `ac_aircraft_speed`, and the teleport check still holds.
        if st.vehicle.is_some_and(|v| revived_net::proto::veh_class::is_aircraft(v.veh_type)) {
            p.watch.flying(now_us);
        }
        let found = p.watch.moved(s, st.pos, st.vehicle.is_some(), alive, p.position_epoch, now_us);
        if let Some((check, detail)) = found {
            self.flag(id, check, detail, now_us);
        }
    }

    /// Weapons check: player `id` holds or used `weapon` (`what` says how). Only with `ac_weapons` on.
    pub(crate) fn watch_weapon(&mut self, id: u8, weapon: u32, what: &str, now_us: u64) {
        let s = &self.cfg.anticheat;
        if weapon == 0 || s.action(Check::Weapons) == Action::Off || s.allowed_weapons.contains(&weapon) {
            return;
        }
        let Some(p) = self.players.get(&id) else { return };
        if p.fighter.given.contains(&weapon) {
            return;
        }
        self.flag(id, Check::Weapons, format!("{what} weapon {weapon:08x}, which the server never gave"), now_us);
    }

    /// Entities check for a `NetCreate` from player `id` (before the registry sees it).
    pub(crate) fn watch_create(&mut self, id: u8, model: u32, now_us: u64) {
        let s = &self.cfg.anticheat;
        if s.action(Check::Entities) == Action::Off {
            return;
        }
        let blocked = s.blocked_models.contains(&model);
        let Some(p) = self.players.get_mut(&id) else { return };
        let over = !p.watch.create(s, now_us);
        if blocked {
            self.flag(id, Check::Entities, format!("networked blocked model {model:08x}"), now_us);
        } else if over {
            let (rate, burst) = (s.entity_rate, s.entity_burst);
            self.flag(id, Check::Entities, format!("networked entities faster than {rate}/s (burst {burst})"), now_us);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: u64 = 1_000_000;

    fn walk(w: &mut Watch, s: &Settings, from: [f64; 2], speed: f64, secs: f64, every_ms: u64, t0: u64) -> (Vec<Check>, u64) {
        let mut found = Vec::new();
        let steps = (secs * 1000.0 / every_ms as f64) as u64;
        let mut t = t0;
        for i in 0..=steps {
            t = t0 + i * every_ms * 1000;
            let x = from[0] + speed * (i * every_ms) as f64 / 1000.0;
            if let Some((c, _)) = w.moved(s, [x, from[1], 0.0], false, true, 1, t) {
                found.push(c);
            }
        }
        (found, t)
    }

    #[test]
    fn parses_settings() {
        let mut s = Settings::default();
        assert_eq!(s.summary(), "speed=log teleport=log health=log weapons=off entities=log events=log explosions=log");
        s.set("ac_blocked_explosions", "\"0, 38\"").unwrap();
        assert_eq!(s.blocked_explosions, [0, 38]);
        assert!(s.set("ac_blocked_explosions", "grenade").is_err());
        s.set("ac_explosions", "kick").unwrap();
        assert_eq!(s.action(Check::Explosions), Action::Kick);
        s.set("ac_speed", "\"kick\"").unwrap();
        s.set("ac_weapons", "ban").unwrap();
        s.set("ac_ban", "\"perm\"").unwrap();
        s.set("ac_strikes", "5").unwrap();
        s.set("ac_allowed_weapons", "\"a2719263, 0x1b06d571\"").unwrap();
        assert_eq!((s.action(Check::Speed), s.action(Check::Weapons), s.ban_secs, s.strikes), (Action::Kick, Action::Ban, None, 5));
        assert_eq!(s.allowed_weapons, vec![UNARMED, 0x1b06d571]);
        assert!(s.set("ac_speed", "explode").is_err());
        assert!(s.set("ac_strikes", "0").is_err());
        assert!(s.set("ac_foot_speed", "-1").is_err());
        assert!(s.set("ac_nothing", "log").is_err());
        s.set("anticheat", "false").unwrap();
        assert_eq!((s.action(Check::Speed), s.summary()), (Action::Off, "off".to_string()));
    }

    #[test]
    fn walking_driving_and_jitter_are_fine() {
        let s = Settings::default();
        let mut w = Watch::default();
        // Sprinting at 9 m/s for a minute, 20 states a second.
        assert!(walk(&mut w, &s, [0.0, 0.0], 9.0, 60.0, 50, 0).0.is_empty());
        // Driving at 60 m/s.
        let mut w = Watch::default();
        let mut t = 0;
        for i in 0..1200u64 {
            t = i * 50_000;
            assert!(w.moved(&s, [i as f64 * 3.0, 0.0, 0.0], true, true, 1, t).is_none());
        }
        // A 2 s stall, then ten states at once (a lossy link): fine.
        let mut w = Watch::default();
        let (_, t1) = walk(&mut w, &s, [0.0, 0.0], 8.0, 5.0, 50, t);
        for i in 1..=40u64 {
            let x = 40.0 + 8.0 * i as f64 * 0.05;
            assert!(w.moved(&s, [x, 0.0, 0.0], false, true, 1, t1 + 2 * S + i).is_none(), "state {i}");
        }
    }

    #[test]
    fn flags_teleports_and_speed() {
        let s = Settings::default();
        let mut w = Watch::default();
        let (f, t) = walk(&mut w, &s, [0.0, 0.0], 5.0, 2.0, 50, 0);
        assert!(f.is_empty());
        let jump = w.moved(&s, [2000.0, 0.0, 0.0], false, true, 1, t + 50_000);
        assert_eq!(jump.map(|j| j.0), Some(Check::Teleport));
        // A speed hack at 60 m/s on foot.
        let mut w = Watch::default();
        let (f, _) = walk(&mut w, &s, [0.0, 0.0], 60.0, 5.0, 50, 0);
        assert!(f.contains(&Check::Speed), "{f:?}");
        assert!(!f.contains(&Check::Teleport));
    }

    /// SixM v0.2 (protocol 11): a jet at 220 m/s is fine while flying and for a few seconds after bailing out;
    /// the same speed in a car is not.
    #[test]
    fn a_slower_push_does_not_end_a_faster_one() {
        let s = Settings::default();
        let mut w = Watch::default();
        w.thrown(1, 300.0, 1_000_000);
        w.thrown(2, 5.0, 2_000_000);
        assert_eq!(w.speed_limit(&s, 500_000), 300.0);
        assert_eq!(w.speed_limit(&s, 1_500_000), s.foot_speed.max(5.0));
        w.thrown(3, 400.0, 2_000_000);
        w.not_thrown(3);
        assert_eq!(w.speed_limit(&s, 500_000), 300.0);
    }

    #[test]
    fn aircraft_have_their_own_speed_limit() {
        let s = Settings::default();
        let mut w = Watch::default();
        let mut t = 0;
        for i in 0..600u64 {
            t = i * 50_000;
            w.flying(t);
            assert!(w.moved(&s, [i as f64 * 11.0, 0.0, 0.0], true, true, 1, t).is_none(), "state {i}");
        }
        // Out of the plane, still fast: within the grace.
        for i in 1..=40u64 {
            assert!(w.moved(&s, [600.0 * 11.0 + i as f64 * 9.0, 0.0, 0.0], false, true, 1, t + i * 50_000).is_none());
        }
        let mut car = Watch::default();
        let found: Vec<_> = (0..200u64).filter_map(|i| car.moved(&s, [i as f64 * 11.0, 0.0, 0.0], true, true, 1, i * 50_000)).map(|(c, d)| (c, d)).collect();
        assert!(found.iter().any(|(c, d)| *c == Check::Speed && d.contains("in a vehicle")), "{found:?}");
        let mut set = Settings::default();
        set.set("ac_aircraft_speed", "300").unwrap();
        assert_eq!(set.aircraft_speed, 300.0);
        assert!(set.set("ac_aircraft_speed", "0").is_err());
    }

    #[test]
    fn deaths_respawns_and_new_sessions_start_afresh() {
        let s = Settings::default();
        let mut w = Watch::default();
        assert!(w.moved(&s, [0.0; 3], false, true, 1, 0).is_none());
        // Dead: the respawn place is far away.
        assert!(w.moved(&s, [0.0; 3], false, false, 1, S).is_none());
        assert!(w.moved(&s, [3000.0, 0.0, 0.0], false, true, 1, S + 50_000).is_none());
        // A new epoch (new session or world).
        assert!(w.moved(&s, [-3000.0, 0.0, 0.0], false, true, 2, S + 100_000).is_none());
        // A server teleport.
        w.reset_motion();
        assert!(w.moved(&s, [9000.0, 0.0, 0.0], false, true, 2, S + 150_000).is_none());
        assert!(w.moved(&s, [9001.0, 0.0, 0.0], false, true, 2, S + 200_000).is_none());
    }

    #[test]
    fn reports_are_throttled_and_counted() {
        let mut w = Watch::default();
        assert_eq!(w.report(Check::Events, 0), Some(0));
        assert_eq!(w.report(Check::Events, S), None);
        assert_eq!(w.report(Check::Events, S + 1), None);
        assert_eq!(w.report(Check::Speed, S), Some(0), "checks are throttled apart");
        assert_eq!(w.report(Check::Events, 2 * S), Some(2));
    }

    #[test]
    fn strikes_decide_kicks_and_exemptions_only_log() {
        let mut s = Settings::default();
        s.set("ac_teleport", "kick").unwrap();
        let mut e = Enforcer::default().with_clock(|| 100);
        let f = |at: u64| Finding { id: 3, name: "ari".into(), identifier: "sixm:ab".into(), check: Check::Teleport, detail: "x".into(), at_us: at };
        assert_eq!(e.judge(&s, &f(0), false).action, Action::Log);
        assert_eq!(e.judge(&s, &f(30 * S), false).action, Action::Log);
        // The first strike is outside the window by the third.
        assert_eq!(e.judge(&s, &f(61 * S), false).action, Action::Log);
        let d = e.judge(&s, &f(62 * S), false);
        assert_eq!((d.action, d.strikes), (Action::Kick, 3));
        // Strikes start over after a kick; exempt players are only logged.
        for i in 0..5 {
            let d = e.judge(&s, &f(70 * S + i), true);
            assert_eq!((d.action, d.exempt), (Action::Log, true));
        }
        assert_eq!(e.recent().count(), 9);
        assert!(e.recent().last().unwrap().line().contains("logged (exempt)"));
    }
}
