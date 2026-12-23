//! SixM v0.2 (protocol 25): long guns carried on the back (docs/sixm/weapons.md "Guns on the back").
//!
//! The server has no weapon list, so the player's game says which of its weapons are long guns (at most
//! [`revived_net::proto::MAX_BACK_WEAPONS`]). The server keeps the newest report, shows of it
//! what the loadout holds (once the game has reported a loadout), tells everyone else in the routing bucket when it
//! changes, and hands it to players who come later. A script that takes a weapon away takes it off the back too. A
//! report can't be checked for long guns here, so other games put only those on the body.

use revived_net::proto::Event;

use crate::weapons::WeaponChange;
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
        // Its game took these away too; if they turn up again, the player found new ones.
        p.confiscated.retain(|w| weapons.contains(w));
        p.carried = weapons;
        self.back_show(id);
    }

    /// A script changed player `id`'s weapons: what it took away leaves the back until the game reports
    /// without it, or a script gives it back. (A game reports changes only: taken and given back at once is none.)
    pub(crate) fn back_changed(&mut self, id: u8, change: WeaponChange) {
        let Some(p) = self.players.get_mut(&id) else { return };
        match change {
            WeaponChange::Give { weapon, .. } => p.confiscated.retain(|w| *w != weapon),
            WeaponChange::Remove { weapon } if p.carried.contains(&weapon) && !p.confiscated.contains(&weapon) => p.confiscated.push(weapon),
            WeaponChange::RemoveAll => p.confiscated = p.carried.clone(),
            _ => {}
        }
        self.back_show(id);
    }

    /// Player `id`'s game restarted: it reports everything afresh.
    pub(crate) fn back_restarted(&mut self, id: u8) {
        if let Some(p) = self.players.get_mut(&id) {
            p.carried.clear();
            p.confiscated.clear();
            p.loadout_reported = false;
        }
        self.back_show(id);
    }

    /// Works out what player `id` shows on its back, and tells the others if that is a change.
    pub(crate) fn back_show(&mut self, id: u8) {
        let Some(p) = self.players.get_mut(&id) else { return };
        let mut weapons = p.carried.clone();
        weapons.retain(|w| !p.confiscated.contains(w));
        // A loadout only scripts filled doesn't list what the player picked up.
        if let Some(l) = p.fighter.loadout.as_ref().filter(|_| p.loadout_reported) {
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
