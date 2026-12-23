//! SixM v0.2: the local player's health, armour, life and weapons as the server holds them, brought into this game
//! through [`GameHost`], and what the game did to them itself, told to the server (docs/sixm/weapons.md "In the game").
//!
//! Only decisions here, no game calls, so the mock game tests them.
//!
//! - **Health.** The server's newest `Health` is written once, and its revision counts as applied when the game reads
//!   back that value. Until then the server ignores what the player's states say about health. A hit is never applied
//!   here: its damage arrives as the next `Health`, an absolute value, so nothing is taken off twice.
//! - **Life.** A death the server decided is carried out in the game. A death of the game's own is reported until the
//!   server says it too. Once the game brings the player back, the server is asked for a respawn; until it agrees the
//!   player is still reported dead.
//! - **Weapons.** The game reports what it holds. A list from the server is compared with the last report, not with the
//!   game: only what a script changed is changed here, and what the player picked up since stays.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use revived_net::proto::{flags, Event, PlayerState, MAX_LOADOUT};

use crate::host::{Feature, GameHost, LocalBody, LOCAL_PED};

/// A full bar and full armour on the wire.
const FULL_HEALTH: f32 = 200.0;
const FULL_ARMOUR: f32 = 100.0;
/// A change the game doesn't show is asked for again this often.
const RETRY_MS: u64 = 1_000;
/// After this many tries the log says so. Armour and weapons are then left alone.
const TRIES: u8 = 3;
/// A list that names the hand of the report before the last one within this time hadn't heard of the switch yet.
const SWITCH_MS: u64 = 1_500;
/// Shots fired longer ago than this have reached the server, and its answer us, on most connections. Longer trips only
/// add a few rounds; a longer time here would take a small ammo pickup for shots.
const IN_FLIGHT_MS: u64 = 300;
/// How often a respawn is asked for (the server refuses quietly until its delay has passed).
const ASK_RESPAWN_MS: u64 = 1_000;
/// Fastest loadout reports, below the server's limit of 4 a second: another weapon or hand, and ammo alone.
const REPORT_MS: u64 = 300;
const REPORT_AMMO_MS: u64 = 1_000;

/// What the player's states say about its health while the server holds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Vitals {
    /// 0 to 200, 0 only when dead.
    pub health: u8,
    pub armor: u8,
    pub dead: bool,
    /// The newest health revision this game has applied.
    pub rev: u8,
}

impl Vitals {
    /// Puts them in the state about to be sent, once the link knows `rev` was applied.
    pub fn fill(&self, state: &mut PlayerState) {
        state.health = self.health;
        state.armor = self.armor;
        state.set(flags::DEAD, self.dead);
    }
}

/// A write on its way: its number, when it was asked for, and how often.
#[derive(Clone, Copy, Debug)]
struct Write {
    seq: u64,
    at_ms: u64,
    tries: u8,
    /// The game took the call (it doesn't while loading).
    asked: bool,
    /// What the game showed when it was asked.
    from: f32,
}

#[derive(Clone, Copy, Debug)]
struct Held {
    health: u8,
    armor: u8,
    rev: u8,
}

/// Weapons a list from the server added or took away, until the game shows it.
#[derive(Debug)]
struct Change {
    give: BTreeMap<u32, u16>,
    take: BTreeSet<u32>,
    /// Ammo changed: what the game showed before. It adds rounds a little later.
    ammo: BTreeMap<u32, u16>,
    /// To put in hand, 0 for none.
    hand: u32,
    write: Write,
}

/// Rounds fired from a weapon since the last report, which the server counts down by itself as it hears the shots.
#[derive(Default)]
struct Fired {
    heard: u32,
    /// (when, rounds): perhaps not heard yet.
    recent: VecDeque<(u64, u32)>,
}

impl Fired {
    /// Rounds the server has surely heard of, and all of them.
    fn count(&mut self, now_ms: u64) -> (i64, i64) {
        while self.recent.front().is_some_and(|(at, _)| now_ms.saturating_sub(*at) >= IN_FLIGHT_MS) {
            self.heard += self.recent.pop_front().map_or(0, |(_, n)| n);
        }
        (i64::from(self.heard), i64::from(self.heard) + self.recent.iter().map(|(_, n)| i64::from(*n)).sum::<i64>())
    }
}

#[derive(Default)]
pub(crate) struct Fighter {
    me: Option<u8>,
    /// The server's newest word.
    held: Option<Held>,
    write: Option<Write>,
    /// The game's health when it showed the server's value: that reading stands for exactly the server's number.
    base: Option<f32>,
    /// The game shows the server's armour, so its own readings count.
    armour_on: bool,
    armour_write: Option<Write>,
    armour_bad: bool,
    /// The game's armour as last reported under this revision: it stands when the game can't be read any more.
    armour_said: Option<u8>,
    /// The server holds the player dead / has brought it back and the game hasn't yet.
    server_dead: bool,
    reviving: bool,
    /// The game's own death, which the server hasn't confirmed.
    died: bool,
    /// The write that carried out a death of the server's: older readings still show the player alive.
    killed_seq: u64,
    asked_ms: Option<u64>,
    vitals: Option<Vitals>,

    lists: VecDeque<(u16, u32, BTreeMap<u32, u16>)>,
    /// The newest loadout revision received, and the newest applied.
    list_rev: Option<u16>,
    applied_rev: u16,
    /// What the server knows of our weapons: the last report, or its own list after one was applied.
    known: Option<(u32, BTreeMap<u32, u16>)>,
    /// The hand of the report before, and when it was reported to have changed.
    hand_before: Option<(u32, u64)>,
    fired: BTreeMap<u32, Fired>,
    /// In hand a frame ago.
    last_held: u32,
    last: BTreeMap<u32, u16>,
    change: Option<Change>,
    reported_ms: Option<u64>,
    /// Report even if nothing differs: the server waits for one about its newest list.
    due: bool,

    said: BTreeSet<String>,
    pub(crate) log: Vec<String>,
}

fn to_game(server: u8, full: f32, max: f32) -> f32 {
    (f32::from(server) * max / full).round()
}

fn to_server(game: f32, full: f32, max: f32) -> u8 {
    (game / max * full).round().clamp(0.0, full) as u8
}

/// The weapons to speak of: what the body carries and what it holds, as many as fit on the wire.
fn carried(body: &LocalBody) -> Option<BTreeMap<u32, u16>> {
    let mut all = body.weapons.clone()?;
    if body.held != 0 {
        all.entry(body.held).or_insert(0);
    }
    while all.len() > MAX_LOADOUT {
        let last = *all.keys().rev().find(|w| **w != body.held)?;
        all.remove(&last);
    }
    Some(all)
}

impl Fighter {
    pub(crate) fn reset(&mut self, me: Option<u8>) {
        let log = std::mem::take(&mut self.log);
        *self = Self { me, log, ..Self::default() };
    }

    fn note(&mut self, why: String) {
        if self.said.len() < 64 && self.said.insert(why.clone()) {
            self.log.push(format!("server health and weapons: {why}"));
        }
    }

    /// `None` until the game has applied the server's first health: its own numbers mean nothing to the server.
    pub(crate) fn vitals(&self) -> Option<Vitals> {
        self.vitals
    }

    /// The server's health is written into this game, so hits must not be.
    pub(crate) fn holds_health(&self, host: &dyn GameHost) -> bool {
        self.held.is_some() && host.local_body().is_some() && host.feature(Feature::Health).is_ok()
    }

    pub(crate) fn on_event(&mut self, ev: &Event) {
        match ev {
            Event::Health { id, health, armor, rev } if Some(*id) == self.me => {
                // The same again (a move to another routing bucket), or older: what happened since must stay.
                if self.held.is_some_and(|h| !(1..128).contains(&rev.wrapping_sub(h.rev))) {
                    return;
                }
                self.held = Some(Held { health: *health, armor: *armor, rev: *rev });
                self.write = None;
                self.armour_write = None;
                self.armour_on = false;
                self.armour_said = None;
                if *health == 0 {
                    self.server_dead = true;
                } else if std::mem::take(&mut self.server_dead) {
                    self.reviving = true;
                    self.died = false;
                    self.asked_ms = None;
                }
            }
            Event::Death { id, .. } if Some(*id) == self.me => self.server_dead = true,
            Event::Loadout { rev, current, weapons } => {
                if self.list_rev.is_some_and(|r| !(1..32768).contains(&rev.wrapping_sub(r))) {
                    return;
                }
                self.list_rev = Some(*rev);
                self.lists.push_back((*rev, *current, weapons.iter().copied().collect()));
            }
            _ => {}
        }
    }

    /// Once a frame, before scripts run.
    pub(crate) fn tick(&mut self, host: &mut dyn GameHost, now_ms: u64, out: &mut Vec<Event>) {
        if self.me.is_none() {
            return;
        }
        let Some(body) = host.local_body().filter(|b| b.max_health > 0.0 && b.health.is_finite()) else { return };
        self.life(host, &body, now_ms, out);
        self.weapons(host, &body, now_ms, out);
    }

    fn life(&mut self, host: &mut dyn GameHost, body: &LocalBody, now_ms: u64, out: &mut Vec<Event>) {
        let Some(held) = self.held else { return };
        let dead = body.dead || body.health <= 0.0;
        if let Err(why) = host.feature(Feature::Health) {
            self.note(format!("health is off in this game ({why}); hits are applied here instead"));
            self.reviving = false;
            if self.server_dead && !dead {
                self.ask_respawn(host, now_ms, out);
            }
            return;
        }
        if dead && !self.server_dead && !self.reviving {
            self.died = true;
        }
        let report_dead = Some(Vitals { health: 0, armor: 0, dead: true, rev: held.rev });
        if self.server_dead {
            let applied = self.vitals.is_some_and(|v| v.dead && v.rev == held.rev);
            if !applied && !dead && !self.died {
                self.write_health(host, 0, body, now_ms);
                self.killed_seq = self.write.filter(|w| w.asked).map_or(self.killed_seq, |w| w.seq);
                return;
            }
            self.vitals = report_dead;
            self.write = None;
            if !dead {
                self.ask_respawn(host, now_ms, out);
            }
            return;
        }
        if self.died {
            // Its own death counts under the server's newest revision, whatever health that one carried.
            self.vitals = report_dead;
            return;
        }
        if self.reviving {
            if dead {
                self.revive(host, body, now_ms);
                return;
            }
            if body.seen < self.killed_seq {
                return;
            }
            self.reviving = false;
            self.write = None;
        }
        if self.vitals.is_none_or(|v| v.dead || v.rev != held.rev) {
            let target = to_game(held.health, FULL_HEALTH, body.max_health);
            let seen = self.write.map_or(body.seen >= host.last_write(), |w| body.seen >= w.seq);
            let there = (body.health - target).abs() <= 1.0;
            // Written, and hurt again before we looked: what is missing is the game's own damage. Below the target and
            // away from where it was, so not a game that ignored the write.
            let hurt = self.write.is_some_and(|w| w.asked && body.health < target && (body.health - w.from).abs() > 1.0);
            if !(seen && (there || hurt)) {
                self.write_health(host, held.health, body, now_ms);
                return;
            }
            self.write = None;
            self.base = Some(if there { body.health } else { target });
        }
        let health = match self.base {
            Some(b) if (body.health - b).abs() < 0.5 => held.health,
            _ => to_server(body.health, FULL_HEALTH, body.max_health).max(1),
        };
        let armor = self.armour(host, body, held.armor, now_ms);
        self.vitals = Some(Vitals { health, armor, dead: false, rev: held.rev });
    }

    /// The game brought the player back: where it put it is where it comes back for everyone.
    fn ask_respawn(&mut self, host: &dyn GameHost, now_ms: u64, out: &mut Vec<Event>) {
        if self.asked_ms.is_some_and(|t| now_ms.saturating_sub(t) < ASK_RESPAWN_MS) {
            return;
        }
        if let Some(p) = host.local_player() {
            self.asked_ms = Some(now_ms);
            out.push(Event::Respawn { id: 0, pos: p.pos.map(|c| c as f32), heading: p.heading });
        }
    }

    /// Writes the server's health, again every second until the game shows it.
    fn write_health(&mut self, host: &mut dyn GameHost, health: u8, body: &LocalBody, now_ms: u64) {
        let tries = self.write.map_or(0, |w| w.tries);
        if self.write.is_some_and(|w| now_ms.saturating_sub(w.at_ms) < RETRY_MS) {
            return;
        }
        if tries == TRIES {
            self.note("the game doesn't take the server's health; still trying".into());
        }
        // A game that isn't ready (loading) just means asking again, and is no failed try.
        let asked = host.set_health(LOCAL_PED, to_game(health, FULL_HEALTH, body.max_health) as i32).is_ok();
        self.write = Some(Write { seq: host.last_write(), at_ms: now_ms, tries: tries.saturating_add(asked.into()), asked, from: body.health });
    }

    /// The server brought the player back where it lies (`SixM.RevivePlayer`).
    fn revive(&mut self, host: &mut dyn GameHost, body: &LocalBody, now_ms: u64) {
        if self.write.is_some_and(|w| body.seen < w.seq || now_ms.saturating_sub(w.at_ms) < RETRY_MS) {
            return;
        }
        if let Err(why) = host.feature(Feature::Revive) {
            self.note(format!("can't bring the player back where it lies ({why}); the game does it its own way"));
            return;
        }
        let tries = self.write.map_or(0, |w| w.tries);
        if tries >= TRIES {
            self.note("the game didn't bring the player back where it lies; it does it its own way".into());
            return;
        }
        let _ = host.revive_local();
        self.write = Some(Write { seq: host.last_write(), at_ms: now_ms, tries: tries + 1, asked: true, from: 0.0 });
    }

    /// Brings the server's armour into the game and returns what to report. While the game doesn't show it, the
    /// server's own number goes back, so armour that is off here never changes the server's.
    fn armour(&mut self, host: &mut dyn GameHost, body: &LocalBody, server: u8, now_ms: u64) -> u8 {
        let held = self.armour_said.unwrap_or(server);
        if self.armour_bad {
            return held;
        }
        if let Err(why) = host.feature(Feature::Armour) {
            self.note(format!("armour is off in this game ({why}); it still counts on the server"));
            return held;
        }
        let Some((armour, max)) = body.armour.filter(|(a, m)| a.is_finite() && *m > 0.0) else { return held };
        if self.armour_on {
            let same = (armour - to_game(held, FULL_ARMOUR, max)).abs() < 0.5;
            let now = if same { held } else { to_server(armour, FULL_ARMOUR, max) };
            self.armour_said = Some(now);
            return now;
        }
        let target = to_game(held, FULL_ARMOUR, max);
        let seen = self.armour_write.map_or(body.seen >= host.last_write(), |w| body.seen >= w.seq);
        let there = (armour - target).abs() <= 1.0;
        // As with health: written, and hit again before we looked.
        let hurt = self.armour_write.is_some_and(|w| w.asked && armour < target && (armour - w.from).abs() > 1.0);
        if seen && (there || hurt) {
            self.armour_on = true;
            self.armour_write = None;
            return if there { held } else { to_server(armour, FULL_ARMOUR, max) };
        }
        if self.armour_write.is_some_and(|w| !seen || now_ms.saturating_sub(w.at_ms) < RETRY_MS) {
            return held;
        }
        let tries = self.armour_write.map_or(0, |w| w.tries);
        if tries >= TRIES {
            self.armour_bad = true;
            self.note("armour is off: the game doesn't show what was set; it still counts on the server".into());
            return held;
        }
        let asked = host.set_armour(LOCAL_PED, target as i32).is_ok();
        self.armour_write = Some(Write { seq: host.last_write(), at_ms: now_ms, tries: tries + u8::from(asked), asked, from: armour });
        held
    }

    fn weapons(&mut self, host: &mut dyn GameHost, body: &LocalBody, now_ms: u64, out: &mut Vec<Event>) {
        let dead = body.dead || body.health <= 0.0 || self.server_dead || self.died || self.reviving;
        if dead || host.entity(LOCAL_PED).is_none() {
            // Not in the world (loading), or on its way out of it: what the server gave waits for the next body.
            if let Some(c) = &mut self.change {
                c.write.at_ms = now_ms;
            }
            return;
        }
        let Some(have) = &carried(body) else { return };
        if let Err(why) = host.feature(Feature::Weapons) {
            self.note(format!("weapons are off in this game ({why}); the server's weapons don't reach it"));
            return;
        }
        for (w, before) in &self.last {
            let now = have.get(w).copied().unwrap_or(0);
            // Another weapon's shots take ammo of the same type from this one too, but the server doesn't know that.
            if now < *before && (*w == body.held || *w == self.last_held) {
                self.fired.entry(*w).or_default().recent.push_back((now_ms, u32::from(before - now)));
            }
        }
        self.last.clone_from(have);
        self.last_held = body.held;

        if self.change.is_some() {
            if !self.settle(host, body, have, now_ms) {
                return;
            }
            // What fell between two frames may have been our own write: count from the server's list again.
            if let Some((_, known)) = &self.known {
                let was = std::mem::take(&mut self.fired);
                for (w, k) in known.iter().filter(|(w, _)| **w == body.held || was.contains_key(w)) {
                    let gone = k.saturating_sub(have.get(w).copied().unwrap_or(0));
                    self.fired.insert(*w, Fired { heard: 0, recent: [(now_ms, gone.into())].into() });
                }
            }
        }
        if self.known.is_none() {
            self.report(body, have, now_ms, out);
        }
        if let Some((rev, current, list)) = self.lists.pop_front() {
            self.apply(host, body, have, rev, current, list, now_ms);
            return;
        }
        let Some((held, known)) = &self.known else { return };
        let since = self.reported_ms.map_or(u64::MAX, |t| now_ms.saturating_sub(t));
        let kinds = *held != body.held || !known.keys().eq(have.keys());
        if (self.due && since >= REPORT_MS) || (kinds && since >= REPORT_MS) || (known != have && since >= REPORT_AMMO_MS) {
            self.report(body, have, now_ms, out);
        }
    }

    fn report(&mut self, body: &LocalBody, have: &BTreeMap<u32, u16>, now_ms: u64, out: &mut Vec<Event>) {
        let weapons = have.iter().map(|(w, a)| (*w, *a)).collect();
        out.push(Event::Loadout { rev: self.applied_rev, current: body.held, weapons });
        if let Some((hand, _)) = self.known.as_ref().filter(|(hand, _)| *hand != body.held) {
            self.hand_before = Some((*hand, now_ms));
        }
        self.known = Some((body.held, have.clone()));
        self.fired.clear();
        self.reported_ms = Some(now_ms);
        self.due = false;
    }

    /// Changes in the game what the server's list changed since our last report.
    #[allow(clippy::too_many_arguments)]
    fn apply(&mut self, host: &mut dyn GameHost, body: &LocalBody, have: &BTreeMap<u32, u16>, rev: u16, current: u32, list: BTreeMap<u32, u16>, now_ms: u64) {
        let (known_hand, known) = self.known.take().unwrap_or_default();
        let mut c = Change { give: BTreeMap::new(), take: BTreeSet::new(), ammo: BTreeMap::new(), hand: 0, write: Write { seq: 0, at_ms: now_ms, tries: 1, asked: true, from: 0.0 } };
        for (w, ammo) in &list {
            // The server counted our shots down from the last report by itself.
            // What the server's number would be without a script: `was.0` if it has heard every shot since the report,
            // `was.1` if only those it surely has.
            let was = known.get(w).map(|k| {
                let (heard, all) = self.fired.get_mut(w).map_or((0, 0), |f| f.count(now_ms));
                ((i64::from(*k) - all).max(0), (i64::from(*k) - heard).max(0))
            });
            match (have.get(w), was) {
                (None, None) => {
                    c.give.insert(*w, *ammo);
                }
                // Gone from the game since the report (dropped): only more of it is a gift.
                (None, Some(_)) => {
                    if *ammo > known[w] {
                        c.give.insert(*w, *ammo - known[w]);
                    }
                }
                (Some(now), was) => {
                    let to = match was {
                        // The server never heard of ours: it has at least what was given.
                        None => (*now).max(*ammo),
                        // No script changed it: at most some shots are still on their way.
                        Some((all, heard)) if (all..=heard).contains(&i64::from(*ammo)) => *now,
                        Some(_) if *ammo == 0 => 0,
                        Some((was, _)) => (i64::from(*now) + i64::from(*ammo) - was).clamp(0, i64::from(u16::MAX)) as u16,
                    };
                    if to != *now && self.set_ammo(host, *w, to) {
                        c.ammo.insert(*w, *now);
                    }
                }
            }
        }
        // An empty list takes everything (`RemoveAllPedWeapons`), also what was only just picked up.
        c.take = have.keys().filter(|w| !list.contains_key(w) && (list.is_empty() || known.contains_key(w))).copied().collect();
        let crossed = self.hand_before.is_some_and(|(hand, at)| hand == current && now_ms.saturating_sub(at) < SWITCH_MS);
        if current != 0 && current != known_hand && current != body.held && !crossed {
            c.hand = current;
        }
        for w in &c.take {
            let _ = host.remove_weapon(LOCAL_PED, *w);
        }
        let hand = c.hand;
        c.give.retain(|w, ammo| {
            let given = host.give_weapon(LOCAL_PED, *w, i32::from(*ammo), *w == hand).is_ok();
            if !given {
                self.note(format!("this game has no weapon {w:#010x}, or can't be given it"));
            }
            given
        });
        if c.hand != 0 && !c.give.contains_key(&c.hand) {
            let _ = host.select_weapon(LOCAL_PED, c.hand);
        }
        c.write.seq = host.last_write();
        self.applied_rev = rev;
        self.known = Some((current, list));
        self.fired.clear();
        self.due = true;
        self.change = Some(c);
    }

    /// True if the game was asked.
    fn set_ammo(&mut self, host: &mut dyn GameHost, w: u32, ammo: u16) -> bool {
        if let Err(why) = host.feature(Feature::Ammo) {
            self.note(format!("ammo is off in this game ({why}); weapons it already has keep theirs"));
            return false;
        }
        host.set_ammo(LOCAL_PED, w, i32::from(ammo)).is_ok()
    }

    /// True once the game shows the last change, or won't.
    fn settle(&mut self, host: &mut dyn GameHost, body: &LocalBody, have: &BTreeMap<u32, u16>, now_ms: u64) -> bool {
        let Some(c) = &mut self.change else { return true };
        if body.seen < c.write.seq {
            return false;
        }
        c.give.retain(|w, _| !have.contains_key(w));
        c.take.retain(|w| have.contains_key(w));
        // Ammo is asked for once: a game that is full never shows more, and a second time might add twice.
        let waited = now_ms.saturating_sub(c.write.at_ms) >= RETRY_MS;
        c.ammo.retain(|w, before| !waited && have.get(w) == Some(before));
        if c.give.is_empty() && c.take.is_empty() && c.ammo.is_empty() {
            self.change = None;
            return true;
        }
        if now_ms.saturating_sub(c.write.at_ms) < RETRY_MS {
            return false;
        }
        if c.write.tries >= TRIES {
            let left: Vec<String> = c.give.keys().chain(&c.take).map(|w| format!("{w:#010x}")).collect();
            self.change = None;
            self.note(format!("the game didn't take the server's change to {}", left.join(", ")));
            return true;
        }
        for w in &c.take {
            let _ = host.remove_weapon(LOCAL_PED, *w);
        }
        for (w, ammo) in &c.give {
            let _ = host.give_weapon(LOCAL_PED, *w, i32::from(*ammo), *w == c.hand);
        }
        c.write = Write { seq: host.last_write(), at_ms: now_ms, tries: c.write.tries + 1, asked: true, from: 0.0 };
        false
    }
}
