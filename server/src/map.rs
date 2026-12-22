//! SixM v0.2 (protocol 12): interiors and map state per routing bucket.
//!
//! FiveM leaves map state to each client: a resource's client script calls `RequestIpl`,
//! `ActivateInteriorEntitySet` or `DoorSystemSetDoorState` on every player's game, and late joiners only
//! match if the script remembers to repeat itself. SixM keeps that (client scripts' natives act on their own
//! game, `crates/sixm-lua-client`) and adds a server-held state per routing bucket that the server gives every
//! player of the bucket, joiners and players who move in included:
//!
//! - **IPLs** (map variants) by name: active or removed.
//! - **Interior entity sets** by the interior's coordinates and the set's name: active or removed.
//! - **Doors** of the door system by the script's door hash: model, place, lock state and open ratio.
//!
//! Server scripts set it (`SetRoutingBucketIpl`, `SetRoutingBucketInteriorEntitySet`, `AddRoutingBucketDoor`,
//! ... in `crates/sixm-lua`). Clients never write it: a client's map event is dropped like any other event
//! only the server sends. A player that leaves a bucket gets [`Event::MapReset`] and undoes the bucket's state
//! before the next bucket's arrives. Nothing is undone when the resource that set a state stops, as FiveM's
//! client natives aren't either.

use std::collections::{BTreeMap, VecDeque};

use revived_net::proto::map::{door_state, map_name, map_state, MAX_MAP_DOORS, MAX_MAP_ENTITY_SETS, MAX_MAP_IPLS};
use revived_net::proto::Event;

use crate::Server;

/// Why a map change was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapError {
    /// An empty name, one longer than `MAX_MAP_NAME` bytes, or one with a control character.
    BadName,
    /// A state or open ratio out of range, or a place that isn't a finite point.
    BadValue,
    /// The bucket already holds as many of these as it may.
    Full,
    /// No door with that hash in the bucket's door system.
    NoDoor,
}

impl std::fmt::Display for MapError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            MapError::BadName => "a name must be 1 to 64 bytes without control characters",
            MapError::BadValue => "a value is out of range",
            MapError::Full => "the routing bucket holds as many as it may",
            MapError::NoDoor => "no such door in the routing bucket's door system",
        })
    }
}

/// A door of a bucket's door system.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Door {
    pub model: u32,
    pub pos: [f32; 3],
    /// One of [`door_state`] (never `REMOVED`).
    pub state: u8,
    /// Held open ratio, -1..1, when a script set one.
    pub ratio: Option<f32>,
}

/// One routing bucket's map state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MapState {
    /// Lowercased IPL name -> `map_state::ACTIVE` or `REMOVED`.
    pub ipls: BTreeMap<String, u8>,
    /// (interior coordinates' bits, lowercased set name) -> (coordinates, `ACTIVE` or `REMOVED`).
    pub sets: BTreeMap<([u32; 3], String), ([f32; 3], u8)>,
    /// Door hash -> door.
    pub doors: BTreeMap<u32, Door>,
}

fn bits(pos: [f32; 3]) -> [u32; 3] {
    pos.map(f32::to_bits)
}

impl MapState {
    pub fn is_empty(&self) -> bool {
        self.ipls.is_empty() && self.sets.is_empty() && self.doors.is_empty()
    }

    /// Everything held, as the events a joiner gets: IPLs, then entity sets (their interiors may come from an
    /// IPL), then doors.
    pub fn events(&self) -> Vec<Event> {
        let mut out: Vec<Event> = self.ipls.iter().map(|(name, &state)| Event::MapIpl { name: name.clone(), state }).collect();
        out.extend(self.sets.iter().map(|((_, name), &(pos, state))| Event::MapEntitySet { pos, name: name.clone(), state }));
        out.extend(self.doors.iter().map(|(&hash, d)| door_event(hash, d)));
        out
    }

    fn set_ipl(&mut self, name: &str, state: u8) -> Result<Option<Event>, MapError> {
        let name = map_name(name).ok_or(MapError::BadName)?;
        if state > map_state::MAX {
            return Err(MapError::BadValue);
        }
        let changed = if state == map_state::CLEAR {
            self.ipls.remove(&name).is_some()
        } else if self.ipls.get(&name) == Some(&state) {
            false
        } else {
            if !self.ipls.contains_key(&name) && self.ipls.len() >= MAX_MAP_IPLS {
                return Err(MapError::Full);
            }
            self.ipls.insert(name.clone(), state);
            true
        };
        Ok(changed.then_some(Event::MapIpl { name, state }))
    }

    fn set_entity_set(&mut self, pos: [f32; 3], name: &str, state: u8) -> Result<Option<Event>, MapError> {
        let name = map_name(name).ok_or(MapError::BadName)?;
        if state > map_state::MAX || !pos.iter().all(|c| c.is_finite()) {
            return Err(MapError::BadValue);
        }
        let key = (bits(pos), name.clone());
        let changed = if state == map_state::CLEAR {
            self.sets.remove(&key).is_some()
        } else if self.sets.get(&key).map(|v| v.1) == Some(state) {
            false
        } else {
            if !self.sets.contains_key(&key) && self.sets.len() >= MAX_MAP_ENTITY_SETS {
                return Err(MapError::Full);
            }
            self.sets.insert(key, (pos, state));
            true
        };
        Ok(changed.then_some(Event::MapEntitySet { pos, name, state }))
    }

    fn add_door(&mut self, hash: u32, model: u32, pos: [f32; 3]) -> Result<Option<Event>, MapError> {
        if !pos.iter().all(|c| c.is_finite()) {
            return Err(MapError::BadValue);
        }
        let new = !self.doors.contains_key(&hash);
        if new && self.doors.len() >= MAX_MAP_DOORS {
            return Err(MapError::Full);
        }
        // Registering a hash again moves it to the new model and place and keeps its state, as the door system does.
        let d = self.doors.entry(hash).or_insert(Door { model, pos, state: door_state::UNLOCKED, ratio: None });
        let changed = new || d.model != model || bits(d.pos) != bits(pos);
        d.model = model;
        d.pos = pos;
        Ok(changed.then(|| door_event(hash, d)))
    }

    fn door_mut(&mut self, hash: u32) -> Result<&mut Door, MapError> {
        self.doors.get_mut(&hash).ok_or(MapError::NoDoor)
    }

    fn set_door_state(&mut self, hash: u32, state: u8) -> Result<Option<Event>, MapError> {
        if state > door_state::MAX {
            return Err(MapError::BadValue);
        }
        let d = self.door_mut(hash)?;
        // "This frame" states act once on the receiver and are what the door was last told: send them every time.
        let once = state >= door_state::FORCE_UNLOCKED_THIS_FRAME;
        let changed = once || d.state != state;
        d.state = state;
        Ok(changed.then(|| door_event(hash, d)))
    }

    fn set_door_ratio(&mut self, hash: u32, ratio: Option<f32>) -> Result<Option<Event>, MapError> {
        if ratio.is_some_and(|r| !(-1.0..=1.0).contains(&r)) {
            return Err(MapError::BadValue);
        }
        let d = self.door_mut(hash)?;
        let changed = d.ratio.map(f32::to_bits) != ratio.map(f32::to_bits);
        d.ratio = ratio;
        Ok(changed.then(|| door_event(hash, d)))
    }

    fn remove_door(&mut self, hash: u32) -> Option<Event> {
        let d = self.doors.remove(&hash)?;
        Some(Event::MapDoor { hash, model: d.model, pos: d.pos, state: door_state::REMOVED, ratio: None })
    }
}

fn door_event(hash: u32, d: &Door) -> Event {
    Event::MapDoor { hash, model: d.model, pos: d.pos, state: d.state, ratio: d.ratio }
}

/// Backlog events about the same map subject (a later one replaces an earlier one still waiting).
pub(crate) fn same_map_subject(a: &Event, b: &Event) -> bool {
    match (a, b) {
        (Event::MapIpl { name: x, .. }, Event::MapIpl { name: y, .. }) => x == y,
        (Event::MapEntitySet { pos: p, name: x, .. }, Event::MapEntitySet { pos: q, name: y, .. }) => bits(*p) == bits(*q) && x == y,
        (Event::MapDoor { hash: x, .. }, Event::MapDoor { hash: y, .. }) => x == y,
        _ => false,
    }
}

pub(crate) fn is_map_event(ev: &Event) -> bool {
    matches!(ev, Event::MapIpl { .. } | Event::MapEntitySet { .. } | Event::MapDoor { .. } | Event::MapReset)
}

impl Server {
    /// This world's map state, for a joiner's backlog: ahead of everything else in it (interiors and doors
    /// before the entities that stand in them).
    pub(crate) fn prepend_map(&self, backlog: &mut VecDeque<Event>) {
        for ev in self.map.events().into_iter().rev() {
            backlog.push_front(ev);
        }
    }

    /// Sends a change to everyone in this world, behind (or in place of) what their backlogs still hold of it.
    fn map_changed(&mut self, ev: Option<Event>) {
        if let Some(ev) = ev {
            self.map_stats.changes += 1;
            for p in self.players.values_mut() {
                p.send_state(ev.clone());
            }
        }
    }

    fn map_edit(&mut self, bucket: u8, f: impl FnOnce(&mut MapState) -> Result<Option<Event>, MapError>) -> Result<bool, MapError> {
        let w = self.world_mut(bucket);
        let ev = f(&mut w.map)?;
        let changed = ev.is_some();
        w.map_changed(ev);
        Ok(changed)
    }

    /// `SetRoutingBucketIpl`: IPL `name` in `bucket` is `state` (`map_state::ACTIVE`, `REMOVED` or `CLEAR`).
    /// True if it changed.
    pub fn set_map_ipl(&mut self, bucket: u8, name: &str, state: u8) -> Result<bool, MapError> {
        self.map_edit(bucket, |m| m.set_ipl(name, state))
    }

    /// `SetRoutingBucketInteriorEntitySet`: entity set `name` of the interior at `pos` in `bucket`.
    pub fn set_map_entity_set(&mut self, bucket: u8, pos: [f32; 3], name: &str, state: u8) -> Result<bool, MapError> {
        self.map_edit(bucket, |m| m.set_entity_set(pos, name, state))
    }

    /// `AddRoutingBucketDoor`: door `hash` (model `model` at `pos`) joins `bucket`'s door system, unlocked.
    /// Adding a hash again moves it and keeps its state.
    pub fn add_map_door(&mut self, bucket: u8, hash: u32, model: u32, pos: [f32; 3]) -> Result<bool, MapError> {
        self.map_edit(bucket, |m| m.add_door(hash, model, pos))
    }

    /// `SetRoutingBucketDoorState`: one of `door_state` (not `REMOVED`).
    pub fn set_map_door_state(&mut self, bucket: u8, hash: u32, state: u8) -> Result<bool, MapError> {
        self.map_edit(bucket, |m| m.set_door_state(hash, state))
    }

    /// `SetRoutingBucketDoorOpenRatio`: -1..1, or `None` to stop holding it.
    pub fn set_map_door_ratio(&mut self, bucket: u8, hash: u32, ratio: Option<f32>) -> Result<bool, MapError> {
        self.map_edit(bucket, |m| m.set_door_ratio(hash, ratio))
    }

    /// `RemoveRoutingBucketDoor`. False if the bucket had no such door.
    pub fn remove_map_door(&mut self, bucket: u8, hash: u32) -> bool {
        self.map_edit(bucket, |m| Ok(m.remove_door(hash))).unwrap_or(false)
    }

    /// `bucket`'s map state (`None`: the bucket has no world yet, so nothing is set).
    pub fn map_of(&self, bucket: u8) -> Option<&MapState> {
        self.worlds().find(|(id, _)| *id == bucket).map(|(_, w)| &w.map)
    }
}

/// What map state sync did, for the operator.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MapStats {
    /// Changes sent to a bucket's players.
    pub changes: u64,
    /// Resets sent to players leaving a bucket.
    pub resets: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipls_change_once_and_clear() {
        let mut m = MapState::default();
        assert_eq!(m.set_ipl("Hei_Carrier", map_state::ACTIVE), Ok(Some(Event::MapIpl { name: "hei_carrier".into(), state: 1 })));
        assert_eq!(m.set_ipl("hei_carrier", map_state::ACTIVE), Ok(None));
        assert_eq!(m.set_ipl("hei_carrier", 3), Err(MapError::BadValue));
        assert_eq!(m.set_ipl("", 1), Err(MapError::BadName));
        assert_eq!(m.set_ipl("hei_carrier", map_state::CLEAR), Ok(Some(Event::MapIpl { name: "hei_carrier".into(), state: 0 })));
        assert_eq!(m.set_ipl("hei_carrier", map_state::CLEAR), Ok(None));
        assert!(m.is_empty());
    }

    #[test]
    fn limits_hold_but_changes_to_held_entries_pass() {
        let mut m = MapState::default();
        for i in 0..MAX_MAP_IPLS {
            m.set_ipl(&format!("ipl{i}"), map_state::ACTIVE).unwrap();
        }
        assert_eq!(m.set_ipl("one_more", map_state::ACTIVE), Err(MapError::Full));
        assert!(m.set_ipl("ipl0", map_state::REMOVED).unwrap().is_some());
        for i in 0..MAX_MAP_DOORS as u32 {
            m.add_door(i, 1, [0.0; 3]).unwrap();
        }
        assert_eq!(m.add_door(u32::MAX, 1, [0.0; 3]), Err(MapError::Full));
        assert!(m.add_door(0, 2, [0.0; 3]).unwrap().is_some());
    }

    #[test]
    fn doors_keep_state_when_added_again_and_send_removal() {
        let mut m = MapState::default();
        assert!(m.add_door(7, 100, [1.0, 2.0, 3.0]).unwrap().is_some());
        assert_eq!(m.set_door_state(8, door_state::LOCKED), Err(MapError::NoDoor));
        assert!(m.set_door_state(7, door_state::LOCKED).unwrap().is_some());
        assert_eq!(m.set_door_state(7, door_state::LOCKED), Ok(None));
        // Once-a-frame states always go out.
        assert!(m.set_door_state(7, door_state::FORCE_OPEN_THIS_FRAME).unwrap().is_some());
        assert!(m.set_door_state(7, door_state::FORCE_OPEN_THIS_FRAME).unwrap().is_some());
        m.set_door_state(7, door_state::LOCKED).unwrap();
        assert_eq!(m.set_door_state(7, 9), Err(MapError::BadValue));
        assert_eq!(m.set_door_ratio(7, Some(1.5)), Err(MapError::BadValue));
        assert!(m.set_door_ratio(7, Some(0.5)).unwrap().is_some());
        assert_eq!(m.add_door(7, 100, [1.0, 2.0, 3.0]), Ok(None));
        assert_eq!(m.doors[&7], Door { model: 100, pos: [1.0, 2.0, 3.0], state: door_state::LOCKED, ratio: Some(0.5) });
        assert_eq!(m.remove_door(7), Some(Event::MapDoor { hash: 7, model: 100, pos: [1.0, 2.0, 3.0], state: door_state::REMOVED, ratio: None }));
        assert_eq!(m.remove_door(7), None);
    }

    #[test]
    fn joiner_events_come_ipls_first() {
        let mut m = MapState::default();
        m.add_door(1, 2, [0.0; 3]).unwrap();
        m.set_entity_set([1.0, 2.0, 3.0], "Set_A", map_state::ACTIVE).unwrap();
        m.set_ipl("b", map_state::REMOVED).unwrap();
        let evs = m.events();
        assert!(matches!(evs[0], Event::MapIpl { .. }));
        assert!(matches!(evs[1], Event::MapEntitySet { ref name, .. } if name == "set_a"));
        assert!(matches!(evs[2], Event::MapDoor { hash: 1, state: 0, .. }));
        assert_eq!(m.set_entity_set([f32::NAN, 0.0, 0.0], "a", 1), Err(MapError::BadValue));
    }
}
