//! SixM v0.2 (protocol 12): map state the server holds per routing bucket and gives every player of it: map
//! variants (IPLs), interior entity sets and doors of the door system. See [`crate::Event::MapIpl`],
//! [`crate::Event::MapEntitySet`], [`crate::Event::MapDoor`] and [`crate::Event::MapReset`].
//!
//! The server sends these, never the clients: a client that sends one is ignored. Names are the game's own
//! (an IPL name, an entity set name), ASCII-case-insensitive as the game files them, at most [`MAX_MAP_NAME`]
//! bytes.

use std::collections::BTreeMap;

use crate::Event;

/// Longest IPL or entity set name on the wire, in bytes.
pub const MAX_MAP_NAME: usize = 64;

/// Most IPLs one routing bucket may hold a state for.
pub const MAX_MAP_IPLS: usize = 512;
/// Most interior entity sets one routing bucket may hold a state for.
pub const MAX_MAP_ENTITY_SETS: usize = 512;
/// Most doors one routing bucket may hold.
pub const MAX_MAP_DOORS: usize = 1024;

/// What the server holds for an IPL or an entity set.
pub mod map_state {
    /// The server no longer holds a state: the client puts back what its game had before.
    pub const CLEAR: u8 = 0;
    /// Loaded (`RequestIpl`, `ActivateInteriorEntitySet`).
    pub const ACTIVE: u8 = 1;
    /// Unloaded (`RemoveIpl`, `DeactivateInteriorEntitySet`).
    pub const REMOVED: u8 = 2;
    pub const MAX: u8 = REMOVED;
}

/// Door lock states, numbered as FiveM's `DoorSystemSetDoorState` documents them.
pub mod door_state {
    pub const UNLOCKED: u8 = 0;
    pub const LOCKED: u8 = 1;
    pub const FORCE_LOCKED_UNTIL_OUT_OF_AREA: u8 = 2;
    pub const FORCE_UNLOCKED_THIS_FRAME: u8 = 3;
    pub const FORCE_LOCKED_THIS_FRAME: u8 = 4;
    pub const FORCE_OPEN_THIS_FRAME: u8 = 5;
    pub const FORCE_CLOSED_THIS_FRAME: u8 = 6;
    pub const MAX: u8 = FORCE_CLOSED_THIS_FRAME;
    /// On the wire only: the door left the bucket's door system (`RemoveDoorFromSystem`).
    pub const REMOVED: u8 = 255;
}

/// An IPL or entity set name as the server files it: ASCII-lowercased (the game's own
/// lookups ignore ASCII case). `None` if it is empty, too long or holds a control character.
pub fn map_name(s: &str) -> Option<String> {
    (!s.is_empty() && s.len() <= MAX_MAP_NAME && !s.chars().any(char::is_control)).then(|| s.to_ascii_lowercase())
}

/// A door as a [`MapView`] holds it: model, place, lock state ([`door_state`], never `REMOVED`), open ratio.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DoorView {
    pub model: u32,
    pub pos: [f32; 3],
    pub state: u8,
    pub ratio: Option<f32>,
}

/// The map state a receiver holds from the server's map events: what its routing bucket has set now. Clients
/// keep one to know what to put back on [`crate::Event::MapReset`]; tests and the bot compare them.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MapView {
    /// IPL name -> `map_state::ACTIVE` or `REMOVED`.
    pub ipls: BTreeMap<String, u8>,
    /// (interior coordinates' bits, set name) -> (coordinates, `ACTIVE` or `REMOVED`).
    pub sets: BTreeMap<([u32; 3], String), ([f32; 3], u8)>,
    pub doors: BTreeMap<u32, DoorView>,
}

impl MapView {
    /// Takes in `ev` if it is a map event (true), else leaves the view as it is (false).
    pub fn apply(&mut self, ev: &Event) -> bool {
        match ev {
            Event::MapIpl { name, state } => {
                if *state == map_state::CLEAR {
                    self.ipls.remove(name);
                } else {
                    self.ipls.insert(name.clone(), *state);
                }
            }
            Event::MapEntitySet { pos, name, state } => {
                let key = (pos.map(f32::to_bits), name.clone());
                if *state == map_state::CLEAR {
                    self.sets.remove(&key);
                } else {
                    self.sets.insert(key, (*pos, *state));
                }
            }
            Event::MapDoor { hash, model, pos, state, ratio } => {
                if *state == door_state::REMOVED {
                    self.doors.remove(hash);
                } else {
                    self.doors.insert(*hash, DoorView { model: *model, pos: *pos, state: *state, ratio: *ratio });
                }
            }
            Event::MapReset => *self = MapView::default(),
            _ => return false,
        }
        true
    }

    pub fn is_empty(&self) -> bool {
        self.ipls.is_empty() && self.sets.is_empty() && self.doors.is_empty()
    }

    /// One line for logs: counts and an order-independent digest of everything held.
    pub fn summary(&self) -> String {
        let mut h: u32 = 0x811C_9DC5;
        let mut eat = |b: &[u8]| b.iter().for_each(|x| h = (h ^ u32::from(*x)).wrapping_mul(0x0100_0193));
        for (n, s) in &self.ipls {
            eat(n.as_bytes());
            eat(&[*s]);
        }
        for ((p, n), (_, s)) in &self.sets {
            p.iter().for_each(|c| eat(&c.to_le_bytes()));
            eat(n.as_bytes());
            eat(&[*s]);
        }
        for (k, d) in &self.doors {
            eat(&k.to_le_bytes());
            eat(&d.model.to_le_bytes());
            d.pos.iter().for_each(|c| eat(&c.to_bits().to_le_bytes()));
            eat(&[d.state]);
            eat(&d.ratio.map_or(u32::MAX, f32::to_bits).to_le_bytes());
        }
        format!("ipls={} sets={} doors={} digest={h:08x}", self.ipls.len(), self.sets.len(), self.doors.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_fold_case_and_refuse_bad_ones() {
        assert_eq!(map_name("Hei_CARRIER").as_deref(), Some("hei_carrier"));
        assert_eq!(map_name(""), None);
        assert_eq!(map_name("a\nb"), None);
        assert_eq!(map_name(&"x".repeat(MAX_MAP_NAME)).map(|s| s.len()), Some(MAX_MAP_NAME));
        assert_eq!(map_name(&"x".repeat(MAX_MAP_NAME + 1)), None);
    }

    #[test]
    fn a_view_follows_sets_clears_removals_and_resets() {
        let mut v = MapView::default();
        assert!(!v.apply(&Event::ExitVehicle));
        v.apply(&Event::MapIpl { name: "a".into(), state: map_state::ACTIVE });
        v.apply(&Event::MapEntitySet { pos: [1.0; 3], name: "s".into(), state: map_state::REMOVED });
        v.apply(&Event::MapDoor { hash: 9, model: 1, pos: [0.0; 3], state: door_state::LOCKED, ratio: Some(0.0) });
        let full = v.summary();
        assert!(full.starts_with("ipls=1 sets=1 doors=1 "), "{full}");
        v.apply(&Event::MapDoor { hash: 9, model: 1, pos: [0.0; 3], state: door_state::REMOVED, ratio: None });
        v.apply(&Event::MapIpl { name: "a".into(), state: map_state::CLEAR });
        assert_ne!(v.summary(), full);
        assert_eq!(v.sets.len(), 1);
        v.apply(&Event::MapReset);
        assert!(v.is_empty());
    }
}
