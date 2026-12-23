//! SixM v0.2: what may be done to the clothes of a copied NPC while an area changes hands.
//!
//! Dressing an already dressed copy again just after a hand-off crashed the title (docs/sixm/population.md), so
//! for `HANDOFF_REPLACE_MS` a copy whose clothes changed is replaced. Three cases need more care than that, and
//! are decided here, away from the game, so they can be tested:
//!
//! - a body that is one of **this game's own NPCs** (claimed when another player took the area over, or store
//!   staff standing in for the host's) is dressed by the title: never dressed again during a hand-off, and never
//!   deleted for its clothes (the title's own scripts may hold it);
//! - a **key that comes back for another ped** (keys are the low bits of an entity id): clothes of one model on
//!   another are never tried;
//! - the **clothes of a new host** can arrive while a game tick is still working through the old host's copies.

/// Where a copy's body came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Body {
    /// Made here for the host's ped.
    Made,
    /// One of our own NPCs, which the new host copied from us when it took the area over: it already wears what
    /// the host's copy wears.
    Claimed,
    /// One of our own NPCs that this game made in the same place as the host did (store staff).
    Staff,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Clothes {
    /// Leave them as they are.
    Keep,
    /// Dress this body.
    Dress,
    /// Remove the copy; the host's next update makes it anew.
    Replace,
}

/// What to do with a copy's clothes. `changed`: the host's list or outfit asset isn't the one this body was dressed
/// from (or it was dressed from none). `handoff`: the area's host changed within `HANDOFF_REPLACE_MS`.
pub fn clothes(body: Body, dressed: bool, changed: bool, handoff: bool) -> Clothes {
    match body {
        _ if dressed && !changed => Clothes::Keep,
        _ if !dressed => Clothes::Dress,
        Body::Claimed => Clothes::Keep,
        Body::Staff if handoff => Clothes::Keep,
        Body::Made if handoff => Clothes::Replace,
        Body::Staff | Body::Made => Clothes::Dress,
    }
}

/// The host's key now names a ped of another model: the copy we have is of a ped that is gone. 0 = unknown.
pub fn other_ped(ours: u32, incoming: u32) -> bool {
    ours != 0 && incoming != 0 && ours != incoming
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dressed_body_is_never_dressed_again_during_a_hand_off() {
        for body in [Body::Made, Body::Claimed, Body::Staff] {
            for changed in [false, true] {
                assert_ne!(clothes(body, true, changed, true), Clothes::Dress, "{body:?} {changed}");
            }
            assert_eq!(clothes(body, true, false, false), Clothes::Keep);
            assert_eq!(clothes(body, false, true, true), Clothes::Dress, "a bare body gets its clothes");
        }
    }

    #[test]
    fn only_bodies_made_as_copies_are_replaced() {
        assert_eq!(clothes(Body::Made, true, true, true), Clothes::Replace);
        for handoff in [false, true] {
            assert_eq!(clothes(Body::Claimed, true, true, handoff), Clothes::Keep);
        }
        assert_eq!(clothes(Body::Staff, true, true, true), Clothes::Keep);
        // Later the clerk takes the host's clerk's clothes, and a copy a new coat, on the same body.
        assert_eq!(clothes(Body::Staff, true, true, false), Clothes::Dress);
        assert_eq!(clothes(Body::Made, true, true, false), Clothes::Dress);
    }

    #[test]
    fn a_key_reused_for_another_model_is_another_ped() {
        assert!(other_ped(1, 2));
        assert!(!other_ped(1, 1) && !other_ped(0, 2) && !other_ped(1, 0));
    }
}
