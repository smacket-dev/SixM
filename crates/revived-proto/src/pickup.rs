//! SixM v0.2 (protocol 26): pickups the server holds per routing bucket. The server decides who collects one and
//! gives the reward itself (docs/sixm/pickups.md), so a client only learns what lies where, to show it:
//! [`crate::Event::Pickup`] and [`crate::Event::PickupOut`]. [`crate::Event::MapReset`] forgets them all.
//!
//! The server sends these, never the clients: a client that sends one is ignored.

use std::collections::BTreeMap;

use crate::Event;

/// Most pickups one routing bucket may hold, collected ones that may come back included.
pub const MAX_PICKUPS: usize = 512;
/// How far from the origin a pickup may lie on any axis, in metres.
pub const MAX_PICKUP_COORD: f32 = 1.0e6;

/// Whether a pickup can lie there (NaN can't).
pub fn valid_place(pos: &[f32; 3]) -> bool {
    pos.iter().all(|c| c.abs() <= MAX_PICKUP_COORD)
}

/// A pickup lying in the world, as a receiver sees it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickupView {
    /// The prop's model hash; 0 shows nothing.
    pub model: u32,
    pub pos: [f32; 3],
    /// Degrees, 0..360.
    pub heading: f32,
}

/// The pickups of the receiver's routing bucket that can be collected now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Pickups(pub BTreeMap<u32, PickupView>);

impl Pickups {
    /// Takes in `ev` if it is about pickups (true). Holds no more than a routing bucket may, whatever a server sends.
    pub fn apply(&mut self, ev: &Event) -> bool {
        match ev {
            Event::Pickup { id, model, pos, heading } => {
                if self.0.len() < MAX_PICKUPS || self.0.contains_key(id) {
                    self.0.insert(*id, PickupView { model: *model, pos: *pos, heading: *heading });
                }
            }
            Event::PickupOut { id } => {
                self.0.remove(id);
            }
            Event::MapReset => self.0.clear(),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_receiver_holds_what_lies_there_and_no_more_than_a_bucket_may() {
        let put = |id| Event::Pickup { id, model: 1, pos: [1.0, 2.0, 3.0], heading: 90.0 };
        let mut p = Pickups::default();
        for id in 0..MAX_PICKUPS as u32 + 5 {
            assert!(p.apply(&put(id)));
        }
        assert_eq!(p.0.len(), MAX_PICKUPS);
        assert!(p.apply(&Event::PickupOut { id: 0 }));
        assert!(p.apply(&Event::PickupOut { id: 99_999 }));
        assert!(!p.0.contains_key(&0));
        assert!(!p.apply(&Event::Leave { id: 1 }));
        assert!(p.apply(&Event::MapReset));
        assert!(p.0.is_empty());
    }
}
