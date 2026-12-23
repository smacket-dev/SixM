//! SixM v0.2 (protocol 25): long guns on the back, on the game thread. Child of `dedicated.rs`; the rules are in
//! `back.rs`.
//!
//! GTA VI shows the long guns in a ped's inventory on its body by itself, so a gun another player carries is put in
//! their body's inventory without being drawn, and taken out when they no longer carry it. Uses only calls that
//! arming a body already uses, plus `REMOVE_WEAPON_FROM_PED`, whose bytes `script_game::validate` checks.
//! NOT verified in game.

use super::*;
use crate::game::back;
use sixm_lua_client::Feature;
use std::collections::BTreeSet;

/// How often an inventory is read again (the local player's and each body's).
const LOOK_EVERY: Duration = Duration::from_secs(1);

#[derive(Default)]
pub(super) struct BackState {
    /// The long guns the game defines, read once.
    long: Option<BTreeSet<u32>>,
    local_at: Option<Instant>,
    /// When each player's body was last looked at.
    bodies: BTreeMap<u8, Instant>,
}

impl World {
    fn long_guns(&mut self) -> &BTreeSet<u32> {
        self.back.long.get_or_insert_with(|| {
            engine::weapon_items()
                .iter()
                .filter(|e| back::long_group(e.group, viper_rt::hash::joaat) || engine::text(e.name_label).is_some_and(|n| back::long_name(&n)))
                .map(|e| e.hash)
                .collect()
        })
    }

    /// Reads the long guns the local player carries, for the session to send.
    ///
    /// # Safety
    /// `local` is the live local ped, on the game thread.
    pub(super) unsafe fn back_local(&mut self, local: usize) {
        if self.back.local_at.is_some_and(|t| t.elapsed() < LOOK_EVERY) {
            return;
        }
        self.back.local_at = Some(Instant::now());
        let inv = engine::inventory(local);
        let mine = if inv == 0 || super::super::BACK_HIDDEN.load(Relaxed) {
            Vec::new()
        } else {
            let owned = engine::item_hashes(inv);
            let long = self.long_guns();
            back::pick(&owned, |w| long.contains(&w))
        };
        if let Ok(mut b) = super::super::LOCAL_BACK.lock() {
            *b = mine;
        }
    }

    /// Brings the back of player `id`'s body in line with what they carry. `held` is what they have in hand.
    ///
    /// # Safety
    /// The game thread; the body is checked live here.
    pub(super) unsafe fn back_body(&mut self, id: u8, held: u32) {
        if self.back.bodies.get(&id).is_some_and(|t| t.elapsed() < LOOK_EVERY) || script_game::group_off(Feature::Weapons) {
            return;
        }
        let Some((ptr, hand)) = self.actors.get(&id).filter(|a| a.live() && a.dressed && a.killed.is_none()).map(|a| (a.ptr, [held, a.weapon_shown, a.arming.map_or(0, |(w, _)| w)])) else { return };
        self.back.bodies.insert(id, Instant::now());
        let inv = engine::inventory(ptr);
        if inv == 0 {
            return;
        }
        let carried: Vec<u32> = super::super::REMOTE_BACKS.lock().ok().and_then(|m| m.get(&id).cloned()).unwrap_or_default();
        let carried: Vec<u32> = carried.into_iter().filter(|w| engine::weapon_exists(*w)).collect();
        let has = engine::item_hashes(inv);
        let long = self.long_guns();
        let (add, remove) = back::plan(&has, &carried, &hand, |w| long.contains(&w));
        for w in add {
            engine::add_weapon_item(inv, w, 1);
        }
        for w in remove {
            cmd::call(&g::REMOVE_WEAPON_FROM_PED, Args::new().handle(Handle(engine::script_handle(ptr))).u32(w), 0);
        }
    }
}
