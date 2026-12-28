//! SixM v0.4: which peds a wall hides from the player, for gamer tags. The game answers a question at a time ("does this
//! ped see that one?"), so a few are asked a frame and each again a few times a second. No game calls here.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use sixm_lua_client::Entity;

/// Questions a frame.
const A_FRAME: usize = 4;
const AGAIN: Duration = Duration::from_millis(200);

#[derive(Default)]
pub struct Sight {
    /// Ped -> when it was last asked about, and whether it was hidden.
    peds: BTreeMap<Entity, (Instant, bool)>,
    /// The game has said "in sight" once. Until then "hidden" may only mean that its command isn't what SixM takes it for,
    /// and hiding every tag is worse than showing one through a wall.
    works: bool,
}

impl Sight {
    /// The peds to ask about on a frame at `now`, those longest unasked first. Forgets who isn't wanted any more.
    pub fn due(&mut self, wanted: &BTreeSet<Entity>, now: Instant) -> Vec<Entity> {
        self.peds.retain(|e, _| wanted.contains(e));
        let asked = |e: &Entity| self.peds.get(e).map(|(at, _)| *at);
        let mut due: Vec<Entity> = wanted.iter().copied().filter(|e| asked(e).is_none_or(|at| now.saturating_duration_since(at) >= AGAIN)).collect();
        due.sort_by_key(asked);
        due.truncate(A_FRAME);
        due
    }

    pub fn answer(&mut self, ped: Entity, seen: bool, now: Instant) {
        self.works |= seen;
        self.peds.insert(ped, (now, !seen));
    }

    /// The game has no body for that ped now: it is in sight as far as anyone knows, and has had its turn.
    pub fn unknown(&mut self, ped: Entity, now: Instant) {
        self.peds.insert(ped, (now, false));
    }

    /// The peds behind a wall.
    pub fn hidden(&self) -> BTreeSet<Entity> {
        self.peds.iter().filter(|(_, (_, hidden))| self.works && *hidden).map(|(e, _)| *e).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everyone_is_asked_about_in_turn() {
        let mut s = Sight::default();
        let t = Instant::now();
        let all: BTreeSet<Entity> = (1..=6).collect();
        assert_eq!(s.due(&all, t), [1, 2, 3, 4]);
        for e in 1..=4 {
            s.answer(e, true, t);
        }
        let next = t + Duration::from_millis(16);
        assert_eq!(s.due(&all, next), [5, 6], "the rest, and nobody twice so soon");
        s.answer(5, false, next);
        s.answer(6, true, next);
        assert!(s.due(&all, next).is_empty());
        assert_eq!(s.hidden(), BTreeSet::from([5]));
        assert_eq!(s.due(&all, t + AGAIN), [1, 2, 3, 4]);
        assert_eq!(s.due(&all, next + AGAIN * 2), [1, 2, 3, 4], "longest unasked first");
        assert!(s.due(&BTreeSet::new(), next).is_empty());
        assert!(s.hidden().is_empty(), "not wanted any more");
    }

    #[test]
    fn peds_without_a_body_dont_hold_up_the_rest() {
        let mut s = Sight::default();
        let t = Instant::now();
        let all: BTreeSet<Entity> = (1..=6).collect();
        for e in s.due(&all, t) {
            s.unknown(e, t);
        }
        assert_eq!(s.due(&all, t), [5, 6]);
    }

    #[test]
    fn a_game_that_never_sees_anyone_hides_nobody() {
        let mut s = Sight::default();
        let t = Instant::now();
        s.due(&BTreeSet::from([1, 2]), t);
        s.answer(1, false, t);
        assert!(s.hidden().is_empty());
        s.answer(2, true, t);
        assert_eq!(s.hidden(), BTreeSet::from([1]));
    }
}
