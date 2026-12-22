//! SixM v0.2 (protocol 18): explosions from server scripts, synced script fires and networked particle effects
//! (docs/sixm/effects.md). Behaviour follows FiveM's public documentation (`explosionEvent`, `ptFxEvent`, the
//! client natives `AddExplosion`, `StartScriptFire`, `StartNetworkedParticleFx*`), never its source.
//!
//! - **Explosions** a server script makes ([`Server::add_explosion`]) go to the players near them with
//!   [`explosion_flags::SERVER`]: every game applies the damage itself. Players' own explosions stay in
//!   weapons.rs (checked, `explosionEvent`, relayed without damage).
//! - **Fires** are the server's: each world numbers its fires, sends each to everyone in the world, and replays
//!   those still burning to players who arrive. A player's fire is checked (place, rate, caps), waits for
//!   `fireEvent` handlers (cancelable: a refused fire is put out in its starter's game), and goes out when its
//!   starter removes it, leaves the world, or after [`FIRE_MAX_AGE_US`].
//! - **Particle effects** players network are checked, wait for `ptFxEvent` handlers (cancelable), and go to
//!   players near them; looped ones are kept until stopped and replayed to players who arrive.
//!
//! Drops for range, rate or caps are cheat findings of the `explosions` check (anticheat.rs).

use std::collections::BTreeMap;

use revived_net::proto::effects::{ptfx_flags, valid_clear_radius, valid_ptfx_scale, MAX_FIRE_CHILDREN};
use revived_net::proto::{explosion_flags, Event};

use crate::anticheat::Check;
use crate::combat::dist;
use crate::weapons::{GameEvent, BLAST_RELAY_M};
use crate::Server;

/// Fires one world holds; more are refused.
pub const MAX_FIRES_PER_WORLD: usize = 128;
/// Fires one player may have burning.
pub const MAX_FIRES_PER_PLAYER: usize = 16;
/// Looped effects one world keeps, and one player may have playing.
pub const MAX_LOOPS_PER_WORLD: usize = 256;
pub const MAX_LOOPS_PER_PLAYER: usize = 32;
/// Fires (and fire clears) a player may start: this many a second, bursts up to [`FIRE_BURST`].
pub const FIRE_RATE: f64 = 2.0;
pub const FIRE_BURST: f64 = 8.0;
/// Networked particle effects a player may start.
pub const PTFX_RATE: f64 = 10.0;
pub const PTFX_BURST: f64 = 30.0;
/// A player's fire may be this far from it (a molotov's throw, a petrol trail).
pub const FIRE_RANGE_M: f64 = 300.0;
/// A player's effect may be this far from it; one on an entity may be offset this far.
pub const PTFX_RANGE_M: f64 = 500.0;
pub const PTFX_OFFSET_M: f64 = 50.0;
/// The largest scale a player's networked effect may have (the wire allows more, for server use later).
pub const MAX_PLAYER_PTFX_SCALE: f32 = 10.0;
/// A fire nobody put out is put out after this long (the game's own fires burn out far sooner).
pub const FIRE_MAX_AGE_US: u64 = 10 * 60 * 1_000_000;

/// A fire the server holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Fire {
    /// The player who started it (0: a server script) and its own number for it.
    pub owner: u8,
    pub handle: u16,
    pub pos: [f64; 3],
    pub children: u8,
    pub gas: bool,
    pub since_us: u64,
}

impl Fire {
    fn event(&self, fire: u32) -> Event {
        Event::Fire { id: self.owner, fire, handle: self.handle, pos: self.pos, children: self.children, gas: self.gas }
    }
}

/// Counters for logs and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EffectStats {
    pub server_explosions: u64,
    pub fires_started: u64,
    pub fires_out: u64,
    /// Fires refused (place, rate, caps) or canceled by scripts.
    pub fires_dropped: u64,
    pub fires_expired: u64,
    pub fire_clears: u64,
    pub ptfx_relayed: u64,
    pub ptfx_dropped: u64,
    pub ptfx_stopped: u64,
}

impl EffectStats {
    pub(crate) fn add(&mut self, o: &EffectStats) {
        self.server_explosions += o.server_explosions;
        self.fires_started += o.fires_started;
        self.fires_out += o.fires_out;
        self.fires_dropped += o.fires_dropped;
        self.fires_expired += o.fires_expired;
        self.fire_clears += o.fire_clears;
        self.ptfx_relayed += o.ptfx_relayed;
        self.ptfx_dropped += o.ptfx_dropped;
        self.ptfx_stopped += o.ptfx_stopped;
    }
}

/// One world's fires and looped effects.
#[derive(Debug, Default)]
pub struct Effects {
    pub fires: BTreeMap<u32, Fire>,
    next_fire: u32,
    /// Looped effects playing: (player, handle) -> the `Ptfx` event as relayed.
    pub loops: BTreeMap<(u8, u16), Event>,
    pub stats: EffectStats,
}

impl Effects {
    fn take_fire_id(&mut self) -> u32 {
        loop {
            self.next_fire = self.next_fire.wrapping_add(1).max(1);
            if !self.fires.contains_key(&self.next_fire) {
                return self.next_fire;
            }
        }
    }

    fn loops_of(&self, owner: u8) -> usize {
        self.loops.keys().filter(|(o, _)| *o == owner).count()
    }

    fn fires_of(&self, owner: u8) -> usize {
        self.fires.values().filter(|f| f.owner == owner).count()
    }
}

fn finite(p: &[f64; 3]) -> bool {
    p.iter().all(|c| c.is_finite())
}

fn within(a: [f64; 3], b: [f64; 3], r: f64) -> bool {
    dist(a, b) <= r
}

impl Server {
    /// Sends `ev` to everyone in this world within `range` of `at` (players with no state yet get it too), but
    /// `except`.
    fn send_near(&mut self, ev: &Event, at: [f64; 3], range: f64, except: Option<u8>) {
        for p in self.players.values_mut().filter(|p| Some(p.id) != except) {
            if p.state.is_none_or(|(_, s)| dist(s.pos, at) <= range) {
                p.conn.send_event(ev.clone());
            }
        }
    }

    fn send_all(&mut self, ev: &Event, except: Option<u8>) {
        for p in self.players.values_mut().filter(|p| Some(p.id) != except) {
            p.conn.send_event(ev.clone());
        }
    }

    // ---- Players' reports (handle_local). ----

    /// A fire player `id`'s game started: checked, then gated for `fireEvent`.
    pub(crate) fn fire_report(&mut self, id: u8, handle: u16, pos: [f64; 3], children: u8, gas: bool, now_us: u64) {
        let near = self.pos(id).is_none_or(|p| within(p, pos, FIRE_RANGE_M));
        let world_full = self.effects.fires.len() >= MAX_FIRES_PER_WORLD;
        let full = self.effects.fires_of(id) >= MAX_FIRES_PER_PLAYER;
        let taken = finite(&pos) && near && !full && !world_full && children <= MAX_FIRE_CHILDREN && handle != 0;
        let ok = taken && self.players.get_mut(&id).is_some_and(|p| p.fighter.alive() && p.fires.take(now_us, FIRE_RATE, FIRE_BURST));
        if !ok {
            self.effects.stats.fires_dropped += 1;
            let why = if !finite(&pos) || handle == 0 {
                "sent a malformed fire".to_string()
            } else if !near {
                format!("started a fire more than {FIRE_RANGE_M} m away")
            } else if full {
                format!("had more than {MAX_FIRES_PER_PLAYER} fires burning")
            } else if world_full {
                "started a fire while the world held as many as it can".to_string()
            } else {
                format!("started fires faster than {FIRE_RATE}/s (burst {FIRE_BURST})")
            };
            // The dead are refused quietly (a molotov landing after its thrower died), and so is a fire the world
            // has no room for: that's everyone's fires, not this player's doing.
            if self.players.get(&id).is_some_and(|p| p.fighter.alive()) && !(world_full && finite(&pos) && near && !full && children <= MAX_FIRE_CHILDREN && handle != 0) {
                self.flag(id, Check::Explosions, why, now_us);
            }
            if let Some(p) = self.players.get_mut(&id) {
                p.conn.send_event(Event::FireOut { id, fire: 0, handle });
            }
            return;
        }
        self.gate(GameEvent::Fire { bucket: self.bucket_id, sender: id, handle, pos, children, gas }, now_us);
    }

    /// Player `id` removed its fire `handle`.
    pub(crate) fn fire_out_report(&mut self, id: u8, handle: u16) {
        // Still waiting for the scripts: it never starts.
        let before = self.game_events.len();
        self.game_events.retain(|ev| !matches!(ev, GameEvent::Fire { sender, handle: h, .. } if *sender == id && *h == handle));
        if self.game_events.len() != before {
            return;
        }
        let found = self.effects.fires.iter().find(|(_, f)| f.owner == id && f.handle == handle).map(|(k, _)| *k);
        if let Some(fire) = found {
            self.fire_out(fire, None);
        }
    }

    /// Player `id` put out every fire within `radius` of `pos` (`StopFireInRange`).
    pub(crate) fn fire_clear_report(&mut self, id: u8, pos: [f64; 3], radius: f32, now_us: u64) {
        let near = self.pos(id).is_none_or(|p| within(p, pos, FIRE_RANGE_M + f64::from(radius)));
        let ok = finite(&pos) && valid_clear_radius(radius) && near && self.players.get_mut(&id).is_some_and(|p| p.fires.take(now_us, FIRE_RATE, FIRE_BURST));
        if !ok {
            self.effects.stats.fires_dropped += 1;
            self.flag(id, Check::Explosions, "cleared fires out of range or too often".into(), now_us);
            return;
        }
        // A player's clear puts out only its own fires for everyone else (FireOut each); its own game has cleared
        // everything near it already. Others' and server scripts' fires keep burning for the rest.
        let mine: Vec<u32> = self.effects.fires.iter().filter(|(_, f)| f.owner == id && within(f.pos, pos, f64::from(radius))).map(|(k, _)| *k).collect();
        self.effects.stats.fire_clears += 1;
        for fire in mine {
            self.fire_out(fire, Some(id));
        }
    }

    /// A networked particle effect from player `id`: checked, then gated for `ptFxEvent`.
    pub(crate) fn ptfx_report(&mut self, id: u8, ev: Event, now_us: u64) {
        let Event::Ptfx { handle, asset, effect, pos, rot, scale, entity, axis, flags, .. } = ev else { return };
        let on_entity = flags & ptfx_flags::ON_ENTITY != 0;
        let looped = flags & ptfx_flags::LOOPED != 0;
        // On an entity: only the sender's own ped (its player id) for now, so nobody pins effects on others.
        let placed = if on_entity {
            pos.iter().map(|c| c * c).sum::<f64>().sqrt() <= PTFX_OFFSET_M && entity == u32::from(id)
        } else {
            self.pos(id).is_none_or(|p| within(p, pos, PTFX_RANGE_M))
        };
        let new_loop = looped && !self.effects.loops.contains_key(&(id, handle));
        let world_full = new_loop && self.effects.loops.len() >= MAX_LOOPS_PER_WORLD;
        let full = new_loop && self.effects.loops_of(id) >= MAX_LOOPS_PER_PLAYER;
        let sane = finite(&pos) && rot.iter().all(|r| r.is_finite()) && valid_ptfx_scale(scale) && scale <= MAX_PLAYER_PTFX_SCALE && handle != 0;
        let ok = sane && placed && !full && !world_full && self.players.get_mut(&id).is_some_and(|p| p.ptfx.take(now_us, PTFX_RATE, PTFX_BURST));
        if !ok {
            self.effects.stats.ptfx_dropped += 1;
            let why = if !sane {
                format!("sent a malformed particle effect (or one scaled over {MAX_PLAYER_PTFX_SCALE})")
            } else if !placed && on_entity {
                "started a particle effect on an entity that isn't its own ped".to_string()
            } else if !placed {
                format!("started a particle effect more than {PTFX_RANGE_M} m away")
            } else if full {
                format!("had more than {MAX_LOOPS_PER_PLAYER} looped particle effects playing")
            } else if world_full {
                // Everyone's loops fill the world: not this player's doing.
                return;
            } else {
                format!("started particle effects faster than {PTFX_RATE}/s (burst {PTFX_BURST})")
            };
            self.flag(id, Check::Explosions, why, now_us);
            return;
        }
        self.gate(GameEvent::Ptfx { bucket: self.bucket_id, sender: id, handle, asset, effect, pos, rot, scale, entity, axis, flags }, now_us);
    }

    /// Player `id` stopped its looped effect `handle`.
    pub(crate) fn ptfx_stop_report(&mut self, id: u8, handle: u16) {
        let before = self.game_events.len();
        self.game_events.retain(|ev| !matches!(ev, GameEvent::Ptfx { sender, handle: h, .. } if *sender == id && *h == handle));
        if self.game_events.len() != before {
            return;
        }
        if self.effects.loops.remove(&(id, handle)).is_some() {
            self.effects.stats.ptfx_stopped += 1;
            self.send_all(&Event::PtfxStop { id, handle }, Some(id));
        }
    }

    // ---- Applying what scripts let through (weapons.rs `apply_game_event`). ----

    pub(crate) fn apply_fire(&mut self, sender: u8, handle: u16, pos: [f64; 3], children: u8, gas: bool, now_us: u64) {
        // Caps again: other fires may have started while this one waited.
        if !self.players.contains_key(&sender) {
            return;
        }
        if self.effects.fires.len() >= MAX_FIRES_PER_WORLD || self.effects.fires_of(sender) >= MAX_FIRES_PER_PLAYER {
            self.fire_refused(sender, handle);
            return;
        }
        // A handle reused before its old fire went out replaces it.
        let old = self.effects.fires.iter().find(|(_, f)| f.owner == sender && f.handle == handle).map(|(k, _)| *k);
        if let Some(old) = old {
            self.fire_out(old, Some(sender));
        }
        let fire = self.effects.take_fire_id();
        let f = Fire { owner: sender, handle, pos, children, gas, since_us: now_us };
        let ev = f.event(fire);
        self.effects.fires.insert(fire, f);
        self.effects.stats.fires_started += 1;
        self.send_all(&ev, None);
    }

    /// A fire scripts canceled or the server refused: its starter's game puts it out.
    pub(crate) fn fire_refused(&mut self, sender: u8, handle: u16) {
        self.effects.stats.fires_dropped += 1;
        if let Some(p) = self.players.get_mut(&sender) {
            p.conn.send_event(Event::FireOut { id: sender, fire: 0, handle });
        }
    }

    pub(crate) fn apply_ptfx(&mut self, ev: GameEvent) {
        let GameEvent::Ptfx { sender, handle, asset, effect, pos, rot, scale, entity, axis, flags, .. } = ev else { return };
        let Some(at) = (if flags & ptfx_flags::ON_ENTITY != 0 { self.pos(sender) } else { Some(pos) }) else { return };
        if !self.players.contains_key(&sender) {
            return;
        }
        let out = Event::Ptfx { id: sender, handle, asset, effect, pos, rot, scale, entity, axis, flags };
        if flags & ptfx_flags::LOOPED != 0 {
            let new_loop = !self.effects.loops.contains_key(&(sender, handle));
            if new_loop && (self.effects.loops.len() >= MAX_LOOPS_PER_WORLD || self.effects.loops_of(sender) >= MAX_LOOPS_PER_PLAYER) {
                self.effects.stats.ptfx_dropped += 1;
                return;
            }
            self.effects.loops.insert((sender, handle), out.clone());
            // Looped effects play for everyone in the world (the receiver's game culls what is far).
            self.effects.stats.ptfx_relayed += 1;
            self.send_all(&out, Some(sender));
            return;
        }
        self.effects.stats.ptfx_relayed += 1;
        self.send_near(&out, at, BLAST_RELAY_M, Some(sender));
    }

    // ---- Shared by players and server scripts. ----

    /// Fire `fire` goes out for everyone (`except` hears nothing: it already knows).
    fn fire_out(&mut self, fire: u32, except: Option<u8>) {
        if let Some(f) = self.effects.fires.remove(&fire) {
            self.effects.stats.fires_out += 1;
            self.send_all(&Event::FireOut { id: f.owner, fire, handle: f.handle }, except);
        }
    }

    /// Every fire within `radius` of `pos` goes out; `id` (0: a server script) asked, and isn't told.
    fn clear_fires_local(&mut self, id: u8, pos: [f64; 3], radius: f32) {
        let before = self.effects.fires.len();
        self.effects.fires.retain(|_, f| dist(f.pos, pos) > f64::from(radius));
        self.effects.stats.fires_out += (before - self.effects.fires.len()) as u64;
        self.effects.stats.fire_clears += 1;
        self.send_all(&Event::FireClear { id, pos, radius }, (id != 0).then_some(id));
    }

    /// A player arrived in this world (joined, restarted its session, or moved here): it hears every fire
    /// burning and every looped effect playing.
    pub(crate) fn effects_roster(&mut self, id: u8) {
        let mut evs: Vec<Event> = self.effects.fires.iter().filter(|(_, f)| f.owner != id).map(|(k, f)| f.event(*k)).collect();
        evs.extend(self.effects.loops.iter().filter(|((o, _), _)| *o != id).map(|(_, e)| e.clone()));
        if let Some(p) = self.players.get_mut(&id) {
            for ev in evs {
                p.conn.send_event(ev);
            }
        }
    }

    /// A player's session restarted: what it had burning and playing is gone with its old game.
    pub(crate) fn effects_restarted(&mut self, id: u8) {
        self.effects_left(id, None);
        self.effects_roster(id);
    }

    /// Player `id` left this world (`leaver`: the player itself when it stays on the server and should forget
    /// this world's fires and effects). Its fires go out and its looped effects stop for everyone else.
    pub(crate) fn effects_left(&mut self, id: u8, leaver: Option<&mut revived_net::Connection>) {
        let fires: Vec<(u32, u16)> = self.effects.fires.iter().filter(|(_, f)| f.owner == id).map(|(k, f)| (*k, f.handle)).collect();
        for &(fire, _) in &fires {
            self.fire_out(fire, Some(id));
        }
        let loops: Vec<u16> = self.effects.loops.keys().filter(|(o, _)| *o == id).map(|(_, h)| *h).collect();
        for handle in loops {
            self.effects.loops.remove(&(id, handle));
            self.effects.stats.ptfx_stopped += 1;
            self.send_all(&Event::PtfxStop { id, handle }, Some(id));
        }
        if let Some(conn) = leaver {
            // Its own fires go out in its game too: the server no longer holds them.
            for &(fire, handle) in &fires {
                conn.send_event(Event::FireOut { id, fire, handle });
            }
            for (fire, f) in &self.effects.fires {
                conn.send_event(Event::FireOut { id: f.owner, fire: *fire, handle: f.handle });
            }
            for (o, h) in self.effects.loops.keys() {
                conn.send_event(Event::PtfxStop { id: *o, handle: *h });
            }
        }
    }

    /// Fires older than [`FIRE_MAX_AGE_US`] go out (tick_local).
    pub(crate) fn expire_fires(&mut self, now_us: u64) {
        let old: Vec<u32> = self.effects.fires.iter().filter(|(_, f)| now_us.saturating_sub(f.since_us) > FIRE_MAX_AGE_US).map(|(k, _)| *k).collect();
        for fire in old {
            self.effects.stats.fires_expired += 1;
            self.fire_out(fire, None);
        }
    }

    // ---- Server scripts (sixm-lua's effect natives through script_world.rs). ----

    /// A server script's explosion in routing bucket `bucket` (`AddExplosion`; `AddOwnedExplosion` blames player
    /// `owner`, 0 = nobody). Sent to everyone within [`BLAST_RELAY_M`] with [`explosion_flags::SERVER`]. False if
    /// a value is out of range.
    #[allow(clippy::too_many_arguments)]
    pub fn add_explosion(&mut self, bucket: u8, kind: u16, pos: [f64; 3], scale: f32, shake: f32, audible: bool, invisible: bool, owner: u8) -> bool {
        if !finite(&pos) || !scale.is_finite() || !shake.is_finite() {
            return false;
        }
        let w = self.world_mut(bucket);
        let mut flags = explosion_flags::SERVER;
        if audible {
            flags |= explosion_flags::AUDIBLE;
        }
        if invisible {
            flags |= explosion_flags::INVISIBLE;
        }
        // A player's ped's network id (script form) is its player id.
        let owner = if w.players.contains_key(&owner) { u32::from(owner) } else { 0 };
        w.effects.stats.server_explosions += 1;
        w.send_near(&Event::Explosion { id: 0, kind, pos, scale, shake, flags, owner }, pos, BLAST_RELAY_M, None);
        true
    }

    /// A server script's fire in routing bucket `bucket` (`StartScriptFire`). Returns its fire number in that
    /// world, or `None` (a bad value, or the world holds [`MAX_FIRES_PER_WORLD`]).
    pub fn start_fire(&mut self, bucket: u8, pos: [f64; 3], children: u8, gas: bool, now_us: u64) -> Option<u32> {
        let now_us = now_us.max(self.clock_us);
        if !finite(&pos) {
            return None;
        }
        let w = self.world_mut(bucket);
        if w.effects.fires.len() >= MAX_FIRES_PER_WORLD {
            w.effects.stats.fires_dropped += 1;
            return None;
        }
        let fire = w.effects.take_fire_id();
        let f = Fire { owner: 0, handle: 0, pos, children: children.min(MAX_FIRE_CHILDREN), gas, since_us: now_us };
        let ev = f.event(fire);
        w.effects.fires.insert(fire, f);
        w.effects.stats.fires_started += 1;
        w.send_all(&ev, None);
        Some(fire)
    }

    /// Puts out fire `fire` of routing bucket `bucket` (`RemoveScriptFire`), whoever started it. False: no such fire.
    pub fn remove_fire(&mut self, bucket: u8, fire: u32) -> bool {
        if bucket != 0 && !self.buckets.contains_key(&bucket) {
            return false;
        }
        let w = self.world_mut(bucket);
        let had = w.effects.fires.contains_key(&fire);
        w.fire_out(fire, None);
        had
    }

    /// Puts out every fire within `radius` of `pos` in routing bucket `bucket` (`StopFireInRange`): the server's
    /// fires, and the game's own fires in every player's game. False if a value is out of range.
    pub fn clear_fires(&mut self, bucket: u8, pos: [f64; 3], radius: f32) -> bool {
        if !finite(&pos) || !valid_clear_radius(radius) {
            return false;
        }
        self.world_mut(bucket).clear_fires_local(0, pos, radius);
        true
    }

    /// The fires burning in routing bucket `bucket`, by fire number.
    pub fn fires(&self, bucket: u8) -> Vec<(u32, Fire)> {
        self.worlds().find(|(b, _)| *b == bucket).map(|(_, w)| w.effects.fires.iter().map(|(k, f)| (*k, f.clone())).collect()).unwrap_or_default()
    }

    /// The looped effects playing in routing bucket `bucket`: (player, handle).
    pub fn effect_loops(&self, bucket: u8) -> Vec<(u8, u16)> {
        self.worlds().find(|(b, _)| *b == bucket).map(|(_, w)| w.effects.loops.keys().copied().collect()).unwrap_or_default()
    }

    /// Every world's counters, summed.
    pub fn effect_stats(&self) -> EffectStats {
        let mut s = EffectStats::default();
        for (_, w) in self.worlds() {
            s.add(&w.effects.stats);
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fire nobody puts out goes out after [`FIRE_MAX_AGE_US`], and only then.
    #[test]
    fn fires_burn_out_after_their_time() {
        let mut server = Server::new(crate::Config::default(), [0, 0, 0]);
        let fire = server.start_fire(0, [1.0, 2.0, 3.0], 2, false, 1_000).expect("room");
        server.world_mut(0).expire_fires(1_000 + FIRE_MAX_AGE_US);
        assert_eq!(server.fires(0).len(), 1, "not yet");
        server.world_mut(0).expire_fires(1_001 + FIRE_MAX_AGE_US);
        assert!(server.fires(0).is_empty());
        assert!(!server.remove_fire(0, fire), "already out");
        assert_eq!(server.effect_stats().fires_out, 1);
    }
}
