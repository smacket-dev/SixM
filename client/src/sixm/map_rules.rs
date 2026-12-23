//! SixM v0.2: the parts of applying the server's map state, script fires and doors that don't touch the game
//! (`crate::game`'s `map_fx.rs` does), so they build and are tested on every platform.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use revived_proto::map::{door_state, MapView};
use revived_proto::Event;

/// Script fires the game shows at once. Its fire pool has 32 slots, shared with its own fires.
pub const MAX_LIT: usize = 24;
/// Fires farther from the player than this aren't lit (they are once the player comes near).
pub const LIT_RANGE_M: f64 = 150.0;
/// Doors held in one frame, and how near the player they are: nobody pushes one farther off.
pub const MAX_HELD: usize = 64;
pub const HOLD_RANGE_M: f64 = 100.0;
/// How far from its script's coordinates a door may stand.
pub const DOOR_NEAR_M: f64 = 1.5;

/// The server's map state on its way to the game thread, and how far that got.
#[derive(Debug, Default)]
pub struct MapLink {
    /// What the server holds for the player's routing bucket now.
    pub want: Arc<MapView>,
    /// Counts changes of `want`.
    pub seq: u64,
    /// The last change the game side took in.
    pub taken: u64,
    /// What the game side couldn't do, with the reason.
    pub problems: Vec<String>,
    /// Entity sets waiting for their interior, and doors not standing near the player.
    pub waiting: usize,
    /// Doors the server gave a "this frame" state, also when it is the one they had: it acts again.
    pub again: BTreeSet<u32>,
}

impl MapLink {
    /// Hands the game side a change from the server.
    pub fn apply(&mut self, ev: &Event) {
        if !Arc::make_mut(&mut self.want).apply(ev) {
            return;
        }
        self.seq += 1;
        if let Event::MapDoor { hash, state: door_state::FORCE_UNLOCKED_THIS_FRAME..=door_state::MAX, .. } = ev {
            if self.want.doors.contains_key(hash) {
                self.again.insert(*hash);
            }
        }
    }

    /// The session is over: the game goes back to its own state.
    pub fn clear(&mut self) {
        self.apply(&Event::MapReset);
        self.again.clear();
    }

    /// Whether the game was given everything the server holds. It says what SixM asked of the game, not what is seen.
    pub fn applied(&self) -> bool {
        self.seq == self.taken && self.problems.is_empty() && self.waiting == 0
    }
}

pub static MAP: Mutex<Option<MapLink>> = Mutex::new(None);

/// Reads or changes [`MAP`].
pub fn map<T>(f: impl FnOnce(&mut MapLink) -> T) -> T {
    f(MAP.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(MapLink::default))
}

pub fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
}

/// How a door is held.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hold {
    /// The open ratio, -1..1 (0 shut).
    pub ratio: f32,
    /// Set again every tick, so nobody can push the door. Else set once.
    pub keep: bool,
}

/// What a door state (`revived_proto::map::door_state`) and open ratio ask of the game. GTA VI's lock flag isn't
/// known, so a locked door is one held at its ratio. `None`: the door swings freely.
pub fn door_hold(state: u8, ratio: Option<f32>) -> Option<Hold> {
    let (ratio, keep) = match state {
        door_state::LOCKED | door_state::FORCE_LOCKED_UNTIL_OUT_OF_AREA | door_state::FORCE_LOCKED_THIS_FRAME => (ratio.unwrap_or(0.0), true),
        door_state::FORCE_OPEN_THIS_FRAME => (1.0, false),
        door_state::FORCE_CLOSED_THIS_FRAME => (0.0, false),
        _ => (ratio?, true),
    };
    Some(Hold { ratio, keep })
}

/// The fires to show, nearest first: at most [`MAX_LIT`] within [`LIT_RANGE_M`] of the player.
pub fn lit(fires: &BTreeMap<u32, [f64; 3]>, me: [f64; 3]) -> Vec<u32> {
    nearest(fires.iter().map(|(id, p)| (*id, *p)), me, LIT_RANGE_M, MAX_LIT)
}

/// The doors to hold this frame, nearest first: at most [`MAX_HELD`] within [`HOLD_RANGE_M`] of the player.
pub fn held(doors: impl Iterator<Item = (u32, [f64; 3])>, me: [f64; 3]) -> Vec<u32> {
    nearest(doors, me, HOLD_RANGE_M, MAX_HELD)
}

fn nearest(of: impl Iterator<Item = (u32, [f64; 3])>, me: [f64; 3], range: f64, max: usize) -> Vec<u32> {
    let mut near: Vec<(f64, u32)> = of.map(|(id, p)| (distance(p, me), id)).filter(|(d, _)| *d <= range).collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));
    near.into_iter().take(max).map(|(_, id)| id).collect()
}

/// Whether a fire of the game at `at` is the script fire asked for at `asked`: the game drops a fire to the
/// ground, however far below that is.
pub fn same_fire(asked: [f64; 3], at: [f64; 3]) -> bool {
    (asked[0] - at[0]).hypot(asked[1] - at[1]) <= 1.0 && at[2] - asked[2] <= 5.0
}

/// Whether a script command handler's code reads its first argument as 32 bits (a name hash) rather than 64 (a
/// string's address). The databases don't agree on what the IPL commands take, and a hash used as an address
/// closes the game. False when the code doesn't look as expected, so the caller leaves the command alone.
///
/// A handler checks its argument count (`cmp dword [rcx+0x10], 0`), takes the script lock, loads the argument
/// cells' address from its context (`mov R, [ctx]`) and reads the first cell (`mov r32, [R]` or `mov r64, [R]`).
pub fn first_arg_is_32_bit(code: &[u8]) -> bool {
    let Some(check) = code.windows(4).position(|w| w == [0x83, 0x79, 0x10, 0x00]) else { return false };
    let code = &code[check + 4..];
    // `mov R, [rcx|rbx|rsi|rdi or r8-r15]` without a displacement: the argument cells (the result cells are at +8).
    let plain = |modrm: u8| modrm >> 6 == 0 && !matches!(modrm & 7, 4 | 5);
    let Some(at) = code.windows(3).position(|w| matches!(w[0], 0x48 | 0x49) && w[1] == 0x8b && plain(w[2]) && (w[0] == 0x49 || w[2] & 7 != 0)) else { return false };
    let cells = code[at + 2] >> 3 & 7;
    let from_cells = |modrm: u8| plain(modrm) && modrm & 7 == cells;
    let rest = &code[at + 3..];
    for i in 0..rest.len().min(24) {
        match rest[i..] {
            // `mov r64, [R]`, or a vector load: not a hash.
            [0x48 | 0x4c, 0x8b, m, ..] if from_cells(m) => return false,
            [0xc5, _, 0x10 | 0x28, m, ..] if from_cells(m) => return false,
            [0x8b, m, ..] | [0x44, 0x8b, m, ..] if from_cells(m) => return true,
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_map_link_is_applied_only_once_the_game_side_did_all_of_it() {
        let mut l = MapLink::default();
        l.apply(&Event::ExitVehicle);
        assert_eq!(l.seq, 0, "not about the map");
        l.apply(&Event::MapIpl { name: "a".into(), state: 1 });
        assert_eq!(l.seq, 1);
        assert!(!l.applied());
        l.taken = 1;
        assert!(l.applied());
        l.waiting = 1;
        assert!(!l.applied());
        l.waiting = 0;
        l.problems.push("ipls: off".into());
        assert!(!l.applied());
    }

    #[test]
    fn a_door_forced_open_again_acts_again() {
        let mut l = MapLink::default();
        let door = |hash, state| Event::MapDoor { hash, model: 1, pos: [0.0; 3], state, ratio: None };
        l.apply(&door(1, door_state::LOCKED));
        assert!(l.again.is_empty());
        for _ in 0..2 {
            l.apply(&door(2, door_state::FORCE_OPEN_THIS_FRAME));
            assert_eq!(std::mem::take(&mut l.again), [2].into());
        }
        l.apply(&door(2, door_state::REMOVED));
        assert!(l.again.is_empty());
    }

    #[test]
    fn only_the_nearest_doors_in_reach_are_held() {
        let doors = |n: u32| (0..n).map(move |i| (i, [f64::from(n - i), 0.0, 0.0]));
        assert_eq!(held(doors(3), [0.0; 3]), [2, 1, 0]);
        assert_eq!(held(doors(90), [0.0; 3]).len(), MAX_HELD);
        assert!(held([(1, [HOLD_RANGE_M + 1.0, 0.0, 0.0])].into_iter(), [0.0; 3]).is_empty());
    }

    #[test]
    fn locked_doors_are_held_and_forced_ones_set_once() {
        let hold = |ratio, keep| Some(Hold { ratio, keep });
        assert_eq!(door_hold(door_state::UNLOCKED, None), None);
        assert_eq!(door_hold(door_state::UNLOCKED, Some(0.5)), hold(0.5, true));
        for s in [door_state::LOCKED, door_state::FORCE_LOCKED_UNTIL_OUT_OF_AREA, door_state::FORCE_LOCKED_THIS_FRAME] {
            assert_eq!(door_hold(s, None), hold(0.0, true));
            assert_eq!(door_hold(s, Some(-1.0)), hold(-1.0, true));
        }
        assert_eq!(door_hold(door_state::FORCE_UNLOCKED_THIS_FRAME, None), None);
        assert_eq!(door_hold(door_state::FORCE_OPEN_THIS_FRAME, None), hold(1.0, false));
        assert_eq!(door_hold(door_state::FORCE_CLOSED_THIS_FRAME, Some(0.5)), hold(0.0, false));
    }

    #[test]
    fn the_nearest_fires_are_lit_up_to_the_cap() {
        let mut fires: BTreeMap<u32, [f64; 3]> = (0..40).map(|i| (i, [100.0 - f64::from(i), 0.0, 0.0])).collect();
        fires.insert(99, [LIT_RANGE_M + 1.0, 0.0, 0.0]);
        let on = lit(&fires, [0.0; 3]);
        assert_eq!(on.len(), MAX_LIT);
        assert_eq!(on[0], 39);
        assert!(!on.contains(&0) && !on.contains(&99));
    }

    #[test]
    fn a_fire_that_dropped_to_the_ground_is_still_the_same() {
        assert!(same_fire([10.0, 10.0, 30.0], [10.2, 9.9, 28.5]));
        assert!(!same_fire([10.0, 10.0, 30.0], [12.0, 10.0, 30.0]));
        assert!(same_fire([10.0, 10.0, 30.0], [10.0, 10.0, 2.0]), "asked for in the air, dropped to the ground");
        assert!(!same_fire([10.0, 10.0, 30.0], [10.0, 10.0, 60.0]));
    }

    /// A handler as the game has them: prologue and count check, lock, then `load`.
    fn handler(load: &[u8]) -> Vec<u8> {
        let mut c = vec![0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x83, 0x79, 0x10, 0x00, 0x48, 0x89, 0xce, 0x78, 0x2a];
        c.extend([0x48, 0x8d, 0x3d, 0x2a, 0xe0, 0xdf, 0x06]); // lea rdi, [lock]
        c.extend([0x48, 0x89, 0xf9, 0xe8, 0x11, 0x22, 0x33, 0x44]); // mov rcx, rdi; call LOCK_ENTER
        c.extend(load);
        c.extend([0xe8, 1, 2, 3, 4, 0x48, 0x89, 0xf9]);
        c.resize(96, 0xcc);
        c
    }

    #[test]
    fn a_hash_argument_is_told_from_a_string() {
        // mov rax, [rsi]; mov ecx, [rax]
        assert!(first_arg_is_32_bit(&handler(&[0x48, 0x8b, 0x06, 0x8b, 0x08])));
        // mov rax, [rsi]; mov rcx, [rax]
        assert!(!first_arg_is_32_bit(&handler(&[0x48, 0x8b, 0x06, 0x48, 0x8b, 0x08])));
        // Through r14, with a result pointer load in between: mov rax, [r14]; mov rbx, [r14+8]; mov r8d, [rax]
        assert!(first_arg_is_32_bit(&handler(&[0x49, 0x8b, 0x06, 0x49, 0x8b, 0x5e, 0x08, 0x44, 0x8b, 0x00])));
        // A float, no load at all, not a handler.
        assert!(!first_arg_is_32_bit(&handler(&[0x48, 0x8b, 0x06, 0xc5, 0xfa, 0x10, 0x00])));
        assert!(!first_arg_is_32_bit(&handler(&[])));
        assert!(!first_arg_is_32_bit(&[0x48, 0x8b, 0x06, 0x8b, 0x08]));
        assert!(!first_arg_is_32_bit(&[]));
    }
}
