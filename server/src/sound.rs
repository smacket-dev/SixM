//! SixM v0.2 (protocol 15): script sounds other players hear (docs/sixm/sounds.md).
//!
//! A client script plays a sound with the network flag (`PlaySoundFromCoord`, `PlaySoundFromEntity`); its client
//! sends [`Event::SoundPlay`] and later [`Event::SoundStop`]. Each world keeps the sounds playing in it and, ten
//! times a second, works out who hears each one: players of the same world (routing bucket) within the sound's
//! range. A player who comes into range gets the sound then (a long alarm is heard by someone who walks up to it);
//! one who leaves the range, the world or the server has it stopped. Sounds on a player's ped or a network entity
//! follow it, and end with it. The server never plays sounds itself: it only decides who is told.

use std::collections::{BTreeMap, BTreeSet};

use revived_net::proto::sound::{effective_range, valid_pos, MAX_SOUND_NAME, MAX_SOUND_RANGE};
use revived_net::proto::{Event, SoundAt};

use crate::combat::dist;
use crate::Server;

/// Sounds one player may have playing for others at once. Playing one more stops its oldest.
pub const MAX_SOUNDS_PER_PLAYER: usize = 32;
/// Networked sounds a player may start per second, and in a burst.
pub const SOUND_RATE: f64 = 10.0;
pub const SOUND_BURST: f64 = 30.0;
/// How often hearers are worked out again, in microseconds.
pub const SOUND_CULL_US: u64 = 100_000;
/// A hearer keeps a sound until it is this much past the range (m), plus [`LEAVE_FACTOR`] of it, so walking
/// along the edge doesn't restart it over and over.
pub const LEAVE_SLACK_M: f64 = 5.0;
pub const LEAVE_FACTOR: f64 = 1.1;
/// A sound placed farther than this from its sender (when the server knows where the sender is) is dropped.
pub const MAX_SOUND_OFFSET_M: f64 = 1000.0;

/// One sound playing in a world.
#[derive(Clone, Debug)]
struct Active {
    at: SoundAt,
    name: String,
    set: String,
    /// What the sender asked for (0 = default), sent on as is.
    range: f32,
    /// Start order, to find a player's oldest.
    seq: u64,
    /// Players told to play it, not told to stop yet.
    hearers: BTreeSet<u8>,
}

/// A world's sounds.
#[derive(Debug, Default)]
pub struct Sounds {
    /// (player, its sound number) -> the sound.
    active: BTreeMap<(u8, u16), Active>,
    next_seq: u64,
    last_cull_us: u64,
}

impl Sounds {
    /// Sounds playing now.
    pub fn len(&self) -> usize {
        self.active.len()
    }

    pub fn is_empty(&self) -> bool {
        self.active.is_empty()
    }
}

/// What the server did with sounds, for the log, the health endpoint and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SoundStats {
    /// Sounds accepted from players.
    pub played: u64,
    /// Sounds that ended (stopped by their player, its player left, their entity went, or evicted).
    pub ended: u64,
    /// SoundPlay sent to hearers (first hearing, or coming back into range).
    pub starts_sent: u64,
    /// SoundStop sent to hearers.
    pub stops_sent: u64,
    /// Plays over the player's rate budget.
    pub rate_dropped: u64,
    /// Plays that named nothing in this world, or placed the sound too far from its sender.
    pub refused: u64,
    /// Sounds stopped because their player started more than [`MAX_SOUNDS_PER_PLAYER`].
    pub evicted: u64,
}

impl std::ops::AddAssign for SoundStats {
    fn add_assign(&mut self, o: Self) {
        self.played += o.played;
        self.ended += o.ended;
        self.starts_sent += o.starts_sent;
        self.stops_sent += o.stops_sent;
        self.rate_dropped += o.rate_dropped;
        self.refused += o.refused;
        self.evicted += o.evicted;
    }
}

fn f64s(p: [f32; 3]) -> [f64; 3] {
    p.map(f64::from)
}

fn f32s(p: [f64; 3]) -> [f32; 3] {
    p.map(|c| c as f32)
}

impl Server {
    /// A player's script played a networked sound.
    pub(crate) fn sound_play(&mut self, id: u8, sound: u16, at: SoundAt, name: String, set: String, range: f32, now_us: u64) {
        let Some(p) = self.players.get_mut(&id) else { return };
        if !p.sounds.take(now_us, SOUND_RATE, SOUND_BURST) {
            self.sound_stats.rate_dropped += 1;
            return;
        }
        if self.limits.blocked.has(crate::limiters::GameEventKind::Sound) {
            self.sound_stats.refused += 1;
            return;
        }
        // The decoder checked lengths, the range and the place; a server-made event gets the same limits.
        if name.is_empty() || name.len() > MAX_SOUND_NAME || set.len() > MAX_SOUND_NAME || !(0.0..=MAX_SOUND_RANGE).contains(&range) || !valid_pos(at.pos()) {
            self.sound_stats.refused += 1;
            return;
        }
        // What it is on must be in this world now; an entity this world doesn't hold becomes its place.
        let at = match at {
            SoundAt::Player { id: on, .. } if !self.players.contains_key(&on) => {
                self.sound_stats.refused += 1;
                return;
            }
            SoundAt::Entity { net, pos } if self.net.get(net).is_none() => SoundAt::Coord(pos),
            other => other,
        };
        let Some(at) = self.sound_place(at) else {
            self.sound_stats.refused += 1;
            return;
        };
        if self.pos(id).is_some_and(|me| dist(me, f64s(at.pos())) > MAX_SOUND_OFFSET_M) {
            self.sound_stats.refused += 1;
            return;
        }
        // The same number again replaces the old sound (FiveM reuses a sound id once it finished).
        self.sound_end(id, sound);
        let mine: Vec<(u64, u16)> = self.sounds.active.iter().filter(|((o, _), _)| *o == id).map(|((_, s), a)| (a.seq, *s)).collect();
        if mine.len() >= MAX_SOUNDS_PER_PLAYER {
            if let Some((_, oldest)) = mine.iter().min() {
                self.sound_stats.evicted += 1;
                self.sound_end(id, *oldest);
            }
        }
        self.sound_stats.played += 1;
        let seq = self.sounds.next_seq;
        self.sounds.next_seq += 1;
        self.sounds.active.insert((id, sound), Active { at, name, set, range, seq, hearers: BTreeSet::new() });
        self.sound_hearers(Some((id, sound)));
    }

    /// A player's script stopped or released a networked sound, or it finished.
    pub(crate) fn sound_stop(&mut self, id: u8, sound: u16) {
        self.sound_end(id, sound);
    }

    /// Ends one sound: everyone who hears it is told to stop.
    fn sound_end(&mut self, id: u8, sound: u16) {
        let Some(a) = self.sounds.active.remove(&(id, sound)) else { return };
        self.sound_stats.ended += 1;
        for h in a.hearers {
            if let Some(p) = self.players.get_mut(&h) {
                p.conn.send_event(Event::SoundStop { id, sound });
                self.sound_stats.stops_sent += 1;
            }
        }
    }

    /// Player `id` is leaving this world (or the server): its sounds end, sounds on its ped end, and it hears
    /// nothing more from here. It is told to stop what it heard only when `still_here` (a routing bucket move:
    /// its game keeps running; a player who left the server has nothing to stop).
    pub(crate) fn sounds_player_leaves(&mut self, id: u8, still_here: bool) {
        let ending: Vec<(u8, u16)> = self
            .sounds
            .active
            .iter()
            .filter(|((o, _), a)| *o == id || matches!(a.at, SoundAt::Player { id: on, .. } if on == id))
            .map(|(k, _)| *k)
            .collect();
        for (o, s) in ending {
            self.sound_end(o, s);
        }
        let mut heard = Vec::new();
        for ((o, s), a) in self.sounds.active.iter_mut() {
            if a.hearers.remove(&id) {
                heard.push(Event::SoundStop { id: *o, sound: *s });
            }
        }
        if still_here {
            if let Some(p) = self.players.get_mut(&id) {
                self.sound_stats.stops_sent += heard.len() as u64;
                for ev in heard {
                    p.conn.send_event(ev);
                }
            }
        }
    }

    /// Where an anchor is now; `None` if what it is on is gone.
    fn sound_place(&self, at: SoundAt) -> Option<SoundAt> {
        match at {
            SoundAt::Coord(_) => Some(at),
            SoundAt::Player { id, pos } => {
                self.players.get(&id)?;
                Some(at.at(self.pos(id).map_or(pos, f32s)))
            }
            SoundAt::Entity { net, .. } => self.net.get(net).map(|e| at.at(e.pos_f32())),
        }
    }

    /// Once a tick: sounds follow what they are on, and hearers come and go with the range.
    pub(crate) fn sounds_tick(&mut self, now_us: u64) {
        if self.sounds.active.is_empty() || now_us.saturating_sub(self.sounds.last_cull_us) < SOUND_CULL_US {
            return;
        }
        self.sounds.last_cull_us = now_us;
        self.sound_hearers(None);
    }

    /// Works out the hearers of one sound (`only`) or all, and tells those who start or stop hearing.
    fn sound_hearers(&mut self, only: Option<(u8, u16)>) {
        let keys: Vec<(u8, u16)> = match only {
            Some(k) => vec![k],
            None => self.sounds.active.keys().copied().collect(),
        };
        let places: Vec<(u8, [f64; 3])> = self.players.values().filter_map(|p| p.state.map(|(_, s)| (p.id, s.pos))).collect();
        for key in keys {
            let Some(a) = self.sounds.active.get(&key) else { continue };
            let Some(at) = self.sound_place(a.at) else {
                // Its entity was deleted or its player left: the sound goes with it.
                self.sound_end(key.0, key.1);
                continue;
            };
            let range = f64::from(effective_range(a.range));
            let here = f64s(at.pos());
            let mut start = Vec::new();
            let mut stop = Vec::new();
            for (pid, pos) in &places {
                if *pid == key.0 {
                    continue; // its own game plays it
                }
                let d = dist(*pos, here);
                let hears = a.hearers.contains(pid);
                if !hears && d <= range {
                    start.push(*pid);
                } else if hears && d > range * LEAVE_FACTOR + LEAVE_SLACK_M {
                    stop.push(*pid);
                }
            }
            let a = self.sounds.active.get_mut(&key).expect("still there");
            a.at = at;
            if start.is_empty() && stop.is_empty() {
                continue;
            }
            let play = Event::SoundPlay { id: key.0, sound: key.1, at, name: a.name.clone(), set: a.set.clone(), range: a.range };
            for pid in &start {
                a.hearers.insert(*pid);
            }
            for pid in &stop {
                a.hearers.remove(pid);
            }
            for pid in start {
                if let Some(p) = self.players.get_mut(&pid) {
                    let mut play = play.clone();
                    if let Event::SoundPlay { at: at @ SoundAt::Entity { .. }, .. } = &mut play {
                        // SixM: on an entity out of its scope, just its place.
                        if matches!(at, SoundAt::Entity { net, .. } if !p.knows(*net)) {
                            *at = SoundAt::Coord(at.pos());
                        }
                    }
                    p.conn.send_event(play);
                    self.sound_stats.starts_sent += 1;
                }
            }
            for pid in stop {
                if let Some(p) = self.players.get_mut(&pid) {
                    p.conn.send_event(Event::SoundStop { id: key.0, sound: key.1 });
                    self.sound_stats.stops_sent += 1;
                }
            }
        }
    }

    /// Sounds playing now in every world.
    pub fn sounds_playing(&self) -> usize {
        self.worlds().map(|(_, w)| w.sounds.len()).sum()
    }

    /// What every world did with sounds.
    pub fn sound_stats(&self) -> SoundStats {
        let mut s = SoundStats::default();
        for (_, w) in self.worlds() {
            s += w.sound_stats;
        }
        s
    }
}
