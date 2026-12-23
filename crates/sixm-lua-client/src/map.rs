//! SixM v0.2 (protocol 12): applies the server's map state for the player's routing bucket (IPLs, interior
//! entity sets, doors) to the game through [`GameHost`], and undoes it when the player leaves the bucket.
//!
//! The server sends what its bucket holds ([`Event::MapIpl`], [`Event::MapEntitySet`], [`Event::MapDoor`]) and
//! [`Event::MapReset`] when the player leaves. [`MapSync`] remembers what the game had before the server's first
//! state for an IPL or entity set, so a `CLEAR` or a reset puts it back, and takes out of the door system every
//! door the server put there. An entity set whose interior isn't loaded yet (`GetInteriorAtCoords` is 0) waits
//! and is tried again on every [`MapSync::tick`]. A group the host turns off is logged once and skipped; the
//! server's state is still held in [`MapSync::view`].

use std::collections::{BTreeMap, BTreeSet};

use revived_net::proto::map::{door_state, map_state, MapView};
use revived_net::proto::Event;

use crate::host::{Feature, GameHost, HostError};

/// Entity sets waiting for their interior, at most.
const MAX_WAITING: usize = 512;
/// Of those, how many one [`MapSync::tick`] tries.
const TRIES_PER_TICK: usize = 64;

/// The server's map state and what the game had before it.
#[derive(Debug, Default)]
pub struct MapSync {
    /// What the server holds for the player's bucket now.
    pub view: MapView,
    /// IPL -> whether it was loaded before the server's first state for it.
    ipl_before: BTreeMap<String, bool>,
    /// Entity sets given to the game: (point bits, set) -> (point, interior).
    set_at: BTreeMap<SetKey, ([f32; 3], i64)>,
    /// (interior, set) -> whether it was on before. Several points may lie in one interior.
    set_before: BTreeMap<(i64, String), bool>,
    /// Entity sets whose interior wasn't loaded: (point bits, set) -> (point, state).
    waiting: BTreeMap<SetKey, ([f32; 3], u8)>,
    /// Entity sets to put back once their interior is there again: -> (point, whether it was on before).
    undo: BTreeMap<SetKey, ([f32; 3], bool)>,
    /// The last one [`MapSync::tick`] tried.
    tried: Option<SetKey>,
    /// Doors the server put in the door system, and whether it holds them at an open ratio.
    doors: BTreeMap<u32, bool>,
    said: BTreeSet<String>,
    /// Lines for the log (drained by the caller).
    pub log: Vec<String>,
}

/// An entity set as the server names it: the point's bits and the set's name.
type SetKey = ([u32; 3], String);

fn point(p: [f32; 3]) -> [f64; 3] {
    p.map(f64::from)
}

impl MapSync {
    fn note(&mut self, what: &str, e: HostError) {
        let key = match &e {
            HostError::Unsupported(_) => format!("off:{what}"),
            HostError::Failed(why) => format!("{what}:{why}"),
        };
        if self.said.len() < 64 && self.said.insert(key) {
            self.log.push(match e {
                HostError::Unsupported(why) => format!("server map state not applied: the {what} natives are turned off in this game ({why})"),
                HostError::Failed(why) => format!("server map state: {what}: {why}"),
            });
        }
    }

    fn ok(&mut self, what: &str, r: Result<(), HostError>) {
        if let Err(e) = r {
            self.note(what, e);
        }
    }

    /// Takes in a server event. False if it isn't a map event.
    pub fn apply(&mut self, ev: &Event, host: &mut dyn GameHost) -> bool {
        if !self.view.apply(ev) {
            return false;
        }
        match ev {
            Event::MapIpl { name, state } => self.ipl(host, name, *state),
            Event::MapEntitySet { pos, name, state } => {
                let key = (pos.map(f32::to_bits), name.clone());
                self.waiting.remove(&key);
                if !self.entity_set(host, *pos, name, *state) && *state != map_state::CLEAR && self.waiting.len() < MAX_WAITING {
                    self.waiting.insert(key, (*pos, *state));
                }
            }
            Event::MapDoor { hash, model, pos, state, ratio } => self.door(host, *hash, *model, *pos, *state, *ratio),
            Event::MapReset => self.reset(host),
            _ => {}
        }
        if self.view.is_empty() {
            self.said.clear(); // the next bucket's or session's problems are logged anew
        }
        true
    }

    /// Tries the entity sets still waiting for their interior.
    pub fn tick(&mut self, host: &mut dyn GameHost) {
        if (self.waiting.is_empty() && self.undo.is_empty()) || host.feature(Feature::Interiors).is_err() {
            return;
        }
        // A part of them each time, going round.
        let all: BTreeSet<SetKey> = self.waiting.keys().chain(self.undo.keys()).cloned().collect();
        let after = self.tried.take();
        let next: Vec<SetKey> = all.iter().filter(|k| after.as_ref().is_none_or(|a| *k > a)).chain(all.iter().filter(|k| after.as_ref().is_some_and(|a| *k <= a))).take(TRIES_PER_TICK).cloned().collect();
        for key in next {
            if let Some((pos, state)) = self.waiting.get(&key).copied() {
                if self.entity_set(host, pos, &key.1, state) {
                    self.waiting.remove(&key);
                }
            } else if let Some((pos, before)) = self.undo.remove(&key) {
                self.put_back(host, key.clone(), pos, before);
            }
            self.tried = Some(key);
        }
    }

    /// Switches an entity set back to what it was, now or once its interior is there.
    fn put_back(&mut self, host: &mut dyn GameHost, key: SetKey, pos: [f32; 3], before: bool) {
        let done = match host.interior_at(point(pos)) {
            Ok(0) | Err(HostError::Failed(_)) => false,
            Ok(i) => match host.set_entity_set(i, &key.1, before).and_then(|()| host.refresh_interior(i)) {
                Err(HostError::Failed(_)) => false,
                r => {
                    self.ok("interior", r);
                    true
                }
            },
            Err(e) => {
                self.note("interior", e);
                true
            }
        };
        if !done && self.undo.len() < MAX_WAITING {
            self.undo.insert(key, (pos, before));
        }
    }

    /// The server lets go of an entity set at a point.
    fn clear_set(&mut self, host: &mut dyn GameHost, key: SetKey) {
        let Some((pos, interior)) = self.set_at.remove(&key) else { return };
        // Another point in the same interior still wants it: that one's state holds.
        let other = self.set_at.iter().find(|(k, (_, i))| *i == interior && k.1 == key.1).and_then(|(k, _)| self.view.sets.get(k)).map(|(_, state)| *state);
        if let Some(state) = other {
            let r = host.set_entity_set(interior, &key.1, state == map_state::ACTIVE).and_then(|()| host.refresh_interior(interior));
            return self.ok("interior", r);
        }
        if let Some(before) = self.set_before.remove(&(interior, key.1.clone())) {
            self.put_back(host, key, pos, before);
        }
    }

    /// Gives the game everything the server holds again (the game loaded its world anew and may have dropped it).
    /// What the game had before the server's state is still remembered.
    pub fn reapply(&mut self, host: &mut dyn GameHost) {
        let all = MapView::default().changes_to(&self.view);
        self.waiting.clear();
        for ev in all {
            self.apply(&ev, host);
        }
    }

    /// Entity sets still waiting for their interior to load.
    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    fn ipl(&mut self, host: &mut dyn GameHost, name: &str, state: u8) {
        if state == map_state::CLEAR {
            if let Some(before) = self.ipl_before.remove(name) {
                let r = host.set_ipl(name, before);
                self.ok("IPL", r);
            }
            return;
        }
        if !self.ipl_before.contains_key(name) {
            match host.ipl_active(name) {
                Ok(before) => {
                    self.ipl_before.insert(name.to_string(), before);
                }
                Err(e) => return self.note("IPL", e),
            }
        }
        let r = host.set_ipl(name, state == map_state::ACTIVE);
        self.ok("IPL", r);
    }

    /// True when done (or nothing to do); false when the interior isn't loaded yet.
    fn entity_set(&mut self, host: &mut dyn GameHost, pos: [f32; 3], name: &str, state: u8) -> bool {
        let key = (pos.map(f32::to_bits), name.to_string());
        if state == map_state::CLEAR {
            self.clear_set(host, key);
            return true;
        }
        // Looked up every time: the game may give the interior another number once it loads its world anew.
        let interior = match host.interior_at(point(pos)) {
            Ok(0) => return false,
            Ok(i) => i,
            Err(e) => {
                self.note("interior", e);
                return true;
            }
        };
        let held = (interior, name.to_string());
        let undone = self.undo.remove(&key).map(|(_, before)| before);
        let moved = self.set_at.get(&key).filter(|(_, i)| *i != interior).and_then(|(_, i)| self.set_before.remove(&(*i, name.to_string())));
        if !self.set_before.contains_key(&held) {
            let before = match undone.or(moved).map_or_else(|| host.entity_set_active(interior, name), Ok) {
                Ok(before) => before,
                Err(e) => {
                    self.note("interior", e);
                    return true;
                }
            };
            self.set_before.insert(held, before);
        }
        self.set_at.insert(key, (pos, interior));
        let r = host.set_entity_set(interior, name, state == map_state::ACTIVE).and_then(|()| host.refresh_interior(interior));
        self.ok("interior", r);
        true
    }

    fn door(&mut self, host: &mut dyn GameHost, hash: u32, model: u32, pos: [f32; 3], state: u8, ratio: Option<f32>) {
        if state == door_state::REMOVED {
            if self.doors.remove(&hash).is_some() {
                let r = host.remove_door(hash);
                self.ok("door system", r);
            }
            return;
        }
        // The door system has no "stop holding it open": the door is taken out and added again.
        if ratio.is_none() && self.doors.get(&hash) == Some(&true) {
            let r = host.remove_door(hash);
            self.ok("door system", r);
        }
        // Added every time: adding a hash again moves it to this model and place and keeps its state.
        if let Err(e) = host.add_door(hash, model, point(pos)) {
            return self.note("door system", e);
        }
        self.doors.insert(hash, ratio.is_some());
        let mut r = host.set_door_state(hash, state);
        if let (Ok(()), Some(ratio)) = (&r, ratio) {
            r = host.set_door_ratio(hash, ratio);
        }
        self.ok("door system", r);
    }

    /// Puts the game back as it was before the server's state, and forgets the state.
    pub fn reset(&mut self, host: &mut dyn GameHost) {
        for (name, before) in std::mem::take(&mut self.ipl_before) {
            let r = host.set_ipl(&name, before);
            self.ok("IPL", r);
        }
        self.view.sets.clear(); // no other point holds a set on
        for key in self.set_at.keys().cloned().collect::<Vec<_>>() {
            self.clear_set(host, key);
        }
        for hash in std::mem::take(&mut self.doors).into_keys() {
            let r = host.remove_door(hash);
            self.ok("door system", r);
        }
        self.waiting.clear();
        self.view = MapView::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::MockHost;

    fn ipl(name: &str, state: u8) -> Event {
        Event::MapIpl { name: name.into(), state }
    }

    #[test]
    fn ipls_apply_and_clear_back_to_what_the_game_had() {
        let mut g = MockHost::default();
        g.ipls.insert("default_on".into());
        let mut m = MapSync::default();
        m.apply(&ipl("default_on", map_state::REMOVED), &mut g);
        m.apply(&ipl("extra", map_state::ACTIVE), &mut g);
        assert_eq!(g.ipls, BTreeSet::from(["extra".to_string()]));
        m.apply(&ipl("default_on", map_state::ACTIVE), &mut g);
        m.apply(&ipl("default_on", map_state::CLEAR), &mut g);
        assert!(g.ipls.contains("default_on"));
        m.apply(&Event::MapReset, &mut g);
        assert_eq!(g.ipls, BTreeSet::from(["default_on".to_string()]));
        assert!(m.view.is_empty());
    }

    #[test]
    fn entity_sets_wait_for_their_interior_and_refresh_it() {
        let mut g = MockHost::default();
        let mut m = MapSync::default();
        let pos = [100.0, 200.0, -50.0];
        m.apply(&Event::MapEntitySet { pos, name: "set_a".into(), state: map_state::ACTIVE }, &mut g);
        assert_eq!(m.waiting(), 1);
        g.interiors.push((77, [100.0, 205.0, -50.0]));
        m.tick(&mut g);
        assert_eq!(m.waiting(), 0);
        assert!(g.entity_sets.contains(&(77, "set_a".into())));
        assert_eq!(g.refreshed, vec![77]);
        m.apply(&Event::MapReset, &mut g);
        assert!(g.entity_sets.is_empty());
        assert_eq!(g.refreshed, vec![77, 77]);
    }

    #[test]
    fn doors_follow_state_and_leave_on_removal_or_reset() {
        let mut g = MockHost::default();
        let mut m = MapSync::default();
        let door = |hash, state, ratio| Event::MapDoor { hash, model: 5, pos: [1.0, 2.0, 3.0], state, ratio };
        m.apply(&door(1, door_state::LOCKED, Some(0.5)), &mut g);
        m.apply(&door(2, door_state::UNLOCKED, None), &mut g);
        assert_eq!(g.doors[&1], (5, [1.0, 2.0, 3.0], door_state::LOCKED, 0.5));
        m.apply(&door(1, door_state::REMOVED, None), &mut g);
        assert!(!g.doors.contains_key(&1));
        m.apply(&Event::MapReset, &mut g);
        assert!(g.doors.is_empty());
    }

    #[test]
    fn a_door_the_server_stops_holding_open_swings_freely_again() {
        let mut g = MockHost::default();
        let mut m = MapSync::default();
        let door = |ratio| Event::MapDoor { hash: 1, model: 5, pos: [1.0; 3], state: door_state::LOCKED, ratio };
        m.apply(&door(Some(0.5)), &mut g);
        m.apply(&door(None), &mut g);
        assert_eq!(g.doors[&1].3, 0.0);
        assert_eq!(g.doors[&1].2, door_state::LOCKED);
    }

    #[test]
    fn reapplying_sets_the_state_again_and_keeps_what_the_game_had() {
        let mut g = MockHost::default();
        g.interiors.push((77, [100.0, 205.0, -50.0]));
        let mut m = MapSync::default();
        m.apply(&ipl("extra", map_state::ACTIVE), &mut g);
        m.apply(&Event::MapEntitySet { pos: [100.0, 200.0, -50.0], name: "set_a".into(), state: map_state::ACTIVE }, &mut g);
        m.apply(&Event::MapDoor { hash: 1, model: 5, pos: [1.0; 3], state: door_state::LOCKED, ratio: None }, &mut g);
        // The game loads a save: all of it is gone there.
        g.ipls.clear();
        g.entity_sets.clear();
        g.doors.clear();
        m.reapply(&mut g);
        assert!(g.ipls.contains("extra") && g.entity_sets.contains(&(77, "set_a".into())) && g.doors.contains_key(&1));
        // Leaving still puts back what was there before the server, not what reapplying found.
        m.apply(&Event::MapReset, &mut g);
        assert!(g.ipls.is_empty() && g.entity_sets.is_empty() && g.doors.is_empty());
    }

    #[test]
    fn an_entity_set_cleared_while_its_interior_is_away_is_put_back_once_it_returns() {
        let mut g = MockHost::default();
        let mut m = MapSync::default();
        let pos = [100.0, 200.0, -50.0];
        let set = |state| Event::MapEntitySet { pos, name: "set_a".into(), state };
        g.interiors.push((77, [100.0, 205.0, -50.0]));
        m.apply(&set(map_state::ACTIVE), &mut g);
        g.interiors.clear();
        m.apply(&set(map_state::CLEAR), &mut g);
        // Back under another number, still with the set on.
        g.interiors.push((78, [100.0, 205.0, -50.0]));
        g.entity_sets = [(78, "set_a".to_string())].into();
        m.tick(&mut g);
        assert!(g.entity_sets.is_empty());
        assert_eq!(m.waiting(), 0);
    }

    #[test]
    fn two_places_in_one_interior_share_what_it_had_before() {
        let mut g = MockHost::default();
        g.interiors.push((77, [100.0, 205.0, -50.0]));
        let mut m = MapSync::default();
        let set = |x, state| Event::MapEntitySet { pos: [x, 205.0, -50.0], name: "set_a".into(), state };
        m.apply(&set(100.0, map_state::ACTIVE), &mut g);
        m.apply(&set(99.0, map_state::ACTIVE), &mut g);
        m.apply(&set(100.0, map_state::CLEAR), &mut g);
        assert!(!g.entity_sets.is_empty(), "the other place still wants it");
        m.apply(&Event::MapReset, &mut g);
        assert!(g.entity_sets.is_empty());
    }

    #[test]
    fn a_later_bucket_logs_its_own_problems() {
        let mut g = MockHost::default();
        g.off.insert(Feature::Ipls, "not mapped".into());
        let mut m = MapSync::default();
        for _ in 0..2 {
            m.apply(&ipl("a", map_state::ACTIVE), &mut g);
            m.apply(&Event::MapReset, &mut g);
        }
        assert_eq!(m.log.len(), 2);
    }

    #[test]
    fn a_game_without_the_natives_logs_once_and_still_holds_the_view() {
        let mut g = MockHost::default();
        g.off.insert(Feature::Ipls, "not mapped".into());
        let mut m = MapSync::default();
        m.apply(&ipl("a", map_state::ACTIVE), &mut g);
        m.apply(&ipl("b", map_state::ACTIVE), &mut g);
        assert_eq!(m.log, ["server map state not applied: the IPL natives are turned off in this game (not mapped)"]);
        assert_eq!(m.view.ipls.len(), 2);
        assert!(!m.apply(&Event::ExitVehicle, &mut g));
    }
}
