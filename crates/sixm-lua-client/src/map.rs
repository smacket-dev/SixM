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

/// The server's map state and what the game had before it.
#[derive(Debug, Default)]
pub struct MapSync {
    /// What the server holds for the player's bucket now.
    pub view: MapView,
    /// IPL -> whether it was loaded before the server's first state for it.
    ipl_before: BTreeMap<String, bool>,
    /// (point bits, set) -> (interior, whether it was on before).
    set_before: BTreeMap<([u32; 3], String), (i64, bool)>,
    /// Entity sets whose interior wasn't loaded: (point bits, set) -> (point, state).
    waiting: BTreeMap<([u32; 3], String), ([f32; 3], u8)>,
    /// Doors the server put in the door system, and whether it holds them at an open ratio.
    doors: BTreeMap<u32, bool>,
    said: BTreeSet<String>,
    /// Lines for the log (drained by the caller).
    pub log: Vec<String>,
}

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
        true
    }

    /// Tries the entity sets still waiting for their interior.
    pub fn tick(&mut self, host: &mut dyn GameHost) {
        if self.waiting.is_empty() || host.feature(Feature::Interiors).is_err() {
            return;
        }
        let waiting = std::mem::take(&mut self.waiting);
        for (key, (pos, state)) in waiting {
            if !self.entity_set(host, pos, &key.1, state) {
                self.waiting.insert(key, (pos, state));
            }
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
            if let Some((interior, before)) = self.set_before.remove(&key) {
                let r = host.set_entity_set(interior, name, before).and_then(|()| host.refresh_interior(interior));
                self.ok("interior", r);
            }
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
        match self.set_before.get_mut(&key) {
            Some((i, _)) => *i = interior,
            None => match host.entity_set_active(interior, name) {
                Ok(before) => {
                    self.set_before.insert(key, (interior, before));
                }
                Err(e) => {
                    self.note("interior", e);
                    return true;
                }
            },
        }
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
        let mut refresh = BTreeSet::new();
        for ((_, name), (interior, before)) in std::mem::take(&mut self.set_before) {
            let r = host.set_entity_set(interior, &name, before);
            self.ok("interior", r);
            refresh.insert(interior);
        }
        for interior in refresh {
            let r = host.refresh_interior(interior);
            self.ok("interior", r);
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
