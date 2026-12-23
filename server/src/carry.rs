//! SixM v0.2 (protocol 24): long guns carried on the back (docs/sixm/weapons.md "Guns on the back").
//!
//! The server has no weapon list, so the player's game says which of its weapons are long guns (at most
//! [`revived_net::proto::MAX_BACK_WEAPONS`]). The server keeps the newest report, takes out what the player's
//! known loadout doesn't hold, tells everyone else in the routing bucket when it changes, and hands it to players
//! who come later. A script that takes a weapon away takes it off the back too.

use revived_net::proto::Event;

use crate::{Player, Server};

/// Reports a player may send (one per weapon picked up or dropped).
pub const BACK_RATE: f64 = 4.0;
pub const BACK_BURST: f64 = 16.0;

impl Player {
    /// What it shows on its back, for others' games.
    pub(crate) fn back_event(&self) -> Option<Event> {
        (!self.back.is_empty()).then(|| Event::BackWeapons { id: self.id, weapons: self.back.clone() })
    }
}

impl Server {
    /// Player `id`'s game reported what it carries on its back.
    pub(crate) fn back_report(&mut self, id: u8, weapons: Vec<u32>, now_us: u64) {
        let Some(p) = self.players.get_mut(&id) else { return };
        if !p.backs.take(now_us, BACK_RATE, BACK_BURST) {
            self.dropped_events += 1;
            return;
        }
        self.set_back(id, weapons);
    }

    /// Player `id`'s loadout changed: weapons it no longer has leave its back.
    pub(crate) fn back_prune(&mut self, id: u8) {
        if let Some(p) = self.players.get(&id) {
            self.set_back(id, p.back.clone());
        }
    }

    /// Keeps `weapons` less those the known loadout doesn't hold, and tells the others if that is a change.
    pub(crate) fn set_back(&mut self, id: u8, mut weapons: Vec<u32>) {
        let Some(p) = self.players.get_mut(&id) else { return };
        if let Some(l) = &p.fighter.loadout {
            weapons.retain(|w| l.weapons.contains_key(w));
        }
        if p.back != weapons {
            p.back = weapons.clone();
            self.broadcast(Event::BackWeapons { id, weapons }, Some(id));
        }
    }

    /// The long guns player `id` shows on its back, wherever it is.
    pub fn back_weapons(&self, id: u8) -> &[u32] {
        self.all_players().find(|p| p.id == id).map_or(&[], |p| &p.back)
    }
}
