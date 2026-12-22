//! SixM v0.2 (protocol 17): wanted levels and police, from FiveM's public native reference
//! (`SetPlayerWantedLevel`, `GetPlayerWantedLevel`, `ClearPlayerWantedLevel`, `SetMaxWantedLevel`,
//! `EnableDispatchService`, alias `SetDispatchServiceActive`). The server-side forms and the bucket argument are
//! SixM extras: FiveM has these natives on the client.
//!
//! - **The server holds every player's wanted level, as its game reports it.** As on FiveM, a game is trusted up to
//!   the bucket's maximum. A player's game reports its own (`Wanted`, on change
//!   and every 10 s while above 0); the server caps it at the routing bucket's maximum (a report above it is
//!   answered with a `WantedSet` back down), keeps it, and relays it to the rest of the world. A server script
//!   sets one with `SetPlayerWantedLevel`: the server holds it at once and its game is told (`WantedSet`).
//! - **Rules are per routing bucket.** Each world has a maximum wanted level and a set of dispatch services
//!   that are off. Its players get them on join, on a bucket move and on every change (`WantedRules`). Client
//!   scripts may lower them for their own game, never raise them.
//! - **The wanted player hosts the police.** The game's police respond only to its own player, so the
//!   wanted player hosts its area's ambient population (ambient.rs, A116): the officers it gets are synced from
//!   its game to everyone near it. When it leaves, the area goes to the next host (the most wanted first) and
//!   the copies of its officers on that player's game become its own. While a bucket's police dispatch is off,
//!   a wanted level doesn't move hosting (no police come).

use revived_net::proto::{dispatch, Event, MAX_WANTED_LEVEL};

use crate::{Config, Server};

/// A routing bucket's wanted rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rules {
    /// The highest wanted level (0..=[`MAX_WANTED_LEVEL`]).
    pub max: u8,
    /// Bit n set: dispatch service n is off ([`dispatch`]).
    pub dispatch_off: u32,
}

impl Default for Rules {
    fn default() -> Self {
        Self { max: MAX_WANTED_LEVEL, dispatch_off: 0 }
    }
}

impl Rules {
    /// `max_wanted_level` and `police` from the server config: every bucket starts with these.
    pub fn from_config(cfg: &Config) -> Self {
        Self { max: cfg.max_wanted_level.min(MAX_WANTED_LEVEL), dispatch_off: if cfg.police { 0 } else { dispatch::LAW } }
    }

    /// Whether the police come for wanted players here.
    pub fn police(&self) -> bool {
        !dispatch::police_off(self.dispatch_off)
    }

    fn event(&self) -> Event {
        Event::WantedRules { max: self.max, dispatch_off: self.dispatch_off }
    }
}

/// What the wanted rules did (per world).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WantedStats {
    /// Wanted reports from players' games accepted (after the rate limit).
    pub reports: u64,
    /// Reports above the bucket's maximum, answered with a `WantedSet` down to it.
    pub capped: u64,
    /// Levels scripts set (`SetPlayerWantedLevel`, `ClearPlayerWantedLevel`, a lowered maximum).
    pub set: u64,
    /// Reports ignored because they differed from a level the server had just set (sent before the game
    /// applied it, or the game can't apply it).
    pub stale: u64,
}

/// How long after a `WantedSet` a differing report is taken for stale (2 s: a round trip plus a game frame,
/// with room for loss and resends). A game that can't apply the set reports its own level again after this.
pub const SET_GRACE_US: u64 = 2_000_000;

impl Server {
    /// A player's game reported its wanted level (rate-limited by the caller).
    pub(crate) fn wanted_report(&mut self, id: u8, level: u8, now_us: u64) {
        let mut level = level.min(MAX_WANTED_LEVEL);
        // A report the game sent before it applied our `WantedSet` would undo a script's level: within the grace
        // period only a matching report counts (it ends the grace early).
        if let Some(p) = self.players.get_mut(&id) {
            if let Some((forced, at)) = p.wanted_forced {
                if level == forced || now_us.saturating_sub(at) >= SET_GRACE_US {
                    p.wanted_forced = None;
                } else {
                    self.wanted_stats.stale += 1;
                    return;
                }
            }
        }
        self.wanted_stats.reports += 1;
        if level > self.wanted_rules.max {
            self.wanted_stats.capped += 1;
            level = self.wanted_rules.max;
            if let Some(p) = self.players.get_mut(&id) {
                p.conn.send_event(Event::WantedSet { level });
                p.wanted_forced = Some((level, now_us));
            }
        }
        self.hold_wanted(id, level);
    }

    /// Holds `level` for player `id` of this world and tells the others (every report is relayed: receivers
    /// forget a level they haven't heard for 25 s), and ambient hosting.
    fn hold_wanted(&mut self, id: u8, level: u8) {
        let Some(p) = self.players.get_mut(&id) else { return };
        p.wanted_level = level;
        self.broadcast(Event::Wanted { id, level }, Some(id));
        self.wanted_hosting(id);
    }

    /// A116: a wanted player hosts its area, while police come here at all.
    fn wanted_hosting(&mut self, id: u8) {
        if !self.cfg.ambient {
            return;
        }
        let Some(level) = self.players.get(&id).map(|p| p.wanted_level) else { return };
        let level = if self.wanted_rules.police() { level } else { 0 };
        let changed = self.ambient.set_wanted(id, level);
        self.tell_sources(&changed);
    }

    /// This world's player `id` gets a new wanted level from the server (a script, or a lowered maximum).
    fn force_wanted(&mut self, id: u8, level: u8) -> bool {
        let level = level.min(self.wanted_rules.max);
        let now = self.wanted_clock_us;
        let Some(p) = self.players.get_mut(&id) else { return false };
        p.conn.send_event(Event::WantedSet { level });
        p.wanted_forced = Some((level, now));
        self.wanted_stats.set += 1;
        self.hold_wanted(id, level);
        true
    }

    /// A player new to this world (joined, or moved here): the bucket's rules, and who is wanted here. Its own
    /// level (kept through a bucket move) is capped at this bucket's maximum.
    pub(crate) fn wanted_joiner(&mut self, id: u8) {
        let rules = self.wanted_rules;
        let others: Vec<(u8, u8)> = self.players.values().filter(|p| p.id != id && p.wanted_level > 0).map(|p| (p.id, p.wanted_level)).collect();
        let Some(p) = self.players.get_mut(&id) else { return };
        p.conn.send_event(rules.event());
        for (other, level) in others {
            p.conn.send_event(Event::Wanted { id: other, level });
        }
        let own = p.wanted_level;
        if own > rules.max {
            self.force_wanted(id, rules.max);
        } else if own > 0 {
            self.hold_wanted(id, own);
        }
    }

    /// New rules for this world: everyone hears them, levels above a lowered maximum come down, and hosting
    /// follows whether police come.
    fn set_wanted_rules(&mut self, rules: Rules) {
        if rules == self.wanted_rules {
            return;
        }
        self.wanted_rules = rules;
        let ids: Vec<u8> = self.players.keys().copied().collect();
        for id in &ids {
            if let Some(p) = self.players.get_mut(id) {
                p.conn.send_event(rules.event());
            }
        }
        for id in ids {
            if self.players.get(&id).is_some_and(|p| p.wanted_level > rules.max) {
                self.force_wanted(id, rules.max);
            } else {
                self.wanted_hosting(id);
            }
        }
    }

    // --- The server's API (any world, by player id or routing bucket) ---

    /// `GetPlayerWantedLevel`: the level the server holds for player `id`, in whatever bucket it is.
    pub fn player_wanted(&self, id: u8) -> Option<u8> {
        let b = self.world_of(id)?;
        self.world(b)?.players.get(&id).map(|p| p.wanted_level)
    }

    /// `SetPlayerWantedLevel` / `ClearPlayerWantedLevel`: capped at the player's bucket's maximum. False if the
    /// player is unknown.
    pub fn set_player_wanted(&mut self, id: u8, level: u8) -> bool {
        let Some(b) = self.world_of(id) else { return false };
        self.world_mut(b).force_wanted(id, level)
    }

    /// `SetMaxWantedLevel` for routing bucket `bucket` (0..=6).
    pub fn set_max_wanted(&mut self, bucket: u8, max: u8) {
        let w = self.world_mut(bucket);
        let rules = Rules { max: max.min(MAX_WANTED_LEVEL), ..w.wanted_rules };
        w.set_wanted_rules(rules);
    }

    /// `SetDispatchServiceActive` for routing bucket `bucket`. Services outside 1..=15 are ignored (false).
    pub fn set_dispatch(&mut self, bucket: u8, service: u8, active: bool) -> bool {
        if service == 0 || service > dispatch::MAX {
            return false;
        }
        let w = self.world_mut(bucket);
        let bit = 1u32 << service;
        let off = if active { w.wanted_rules.dispatch_off & !bit } else { w.wanted_rules.dispatch_off | bit };
        let rules = Rules { dispatch_off: off, ..w.wanted_rules };
        w.set_wanted_rules(rules);
        true
    }

    /// A routing bucket's wanted rules (a bucket nobody used yet has the config's).
    pub fn wanted_rules(&self, bucket: u8) -> Rules {
        self.world(bucket).map_or_else(|| Rules::from_config(&self.cfg), |w| w.wanted_rules)
    }

    /// Every routing bucket's rules that differ from the config's, for scripts' mirror.
    pub fn wanted_rules_changed(&self) -> Vec<(u8, Rules)> {
        let base = Rules::from_config(&self.cfg);
        self.worlds().filter(|(_, w)| w.wanted_rules != base).map(|(b, w)| (b, w.wanted_rules)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rules_follow_the_config() {
        let cfg = Config { max_wanted_level: 3, police: false, ..Config::default() };
        let r = Rules::from_config(&cfg);
        assert_eq!((r.max, r.dispatch_off), (3, dispatch::LAW));
        assert!(!r.police());
        assert!(Rules::default().police());
        // The ambulance and fire services don't decide whether police come.
        let r = Rules { dispatch_off: 1 << dispatch::AMBULANCE_DEPARTMENT | 1 << dispatch::POLICE_HELICOPTER, ..Rules::default() };
        assert!(r.police());
    }

    #[test]
    fn config_keys_parse_and_refuse_bad_values() {
        let c = Config::parse("max_wanted_level = 2\npolice = false").unwrap();
        assert_eq!((c.max_wanted_level, c.police), (2, false));
        assert!(Config::parse("max_wanted_level = 7").is_err());
        assert!(Config::parse("police = maybe").is_err());
        let d = Config::default();
        assert_eq!((d.max_wanted_level, d.police), (MAX_WANTED_LEVEL, true));
    }
}
