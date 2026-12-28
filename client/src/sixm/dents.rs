//! SixM v0.2 (protocol 38): which dents fit a vehicle, decided from the game's own description of its body (the game side
//! is `game/car_parts.rs`; docs/sixm/vehicles.md "Damage, parts, plates and fuel").
//!
//! Adapted from VI:MP, commit 20f8e410 (`client/dentpacket.h`, `client/dentrestore.h`), Copyright (C) 2026 the VI:MP
//! contributors, GPL-3.0-or-later. Changed: in Rust, on SixM's own packed dents.

use revived_proto::car::{Dents, MAX_DENT_GROUP};

/// The game's row for one group of a body's points: bit 2 of byte 0 says that a capture takes it, then the number of
/// points at byte 4 and the first one at byte 6.
pub const ROW: usize = 22;

/// (group, first point, points) of every group a capture of this body takes. `None`: a row names points the body
/// doesn't have (`live` is how many it has).
pub fn taken(rows: &[u8], live: u32) -> Option<Vec<(u16, u16, u16)>> {
    let mut out = Vec::new();
    for (i, row) in rows.chunks_exact(ROW).enumerate() {
        if row[0] & 4 == 0 {
            continue;
        }
        let at = |o: usize| u16::from_le_bytes([row[o], row[o + 1]]);
        let (len, start) = (at(4), at(6));
        if u32::from(start) + u32::from(len) > live || i >= usize::from(MAX_DENT_GROUP) {
            return None;
        }
        out.push((i as u16, start, len));
    }
    Some(out)
}

/// Whether the game may be given `d` for this body: exactly the groups and as many points as a capture of it has. The
/// game's own copying trusts that.
pub fn fits(d: &Dents, rows: &[u8], live: u32) -> bool {
    let Some(t) = taken(rows, live) else { return false };
    !t.is_empty() && t.iter().map(|g| g.0).eq(d.groups.iter().copied()) && t.iter().map(|g| usize::from(g.2)).sum::<usize>() == d.points.len() && !d.points.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(all: &[(bool, u16, u16)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (on, start, len) in all {
            let mut r = [0u8; ROW];
            r[0] = if *on { 5 } else { 3 };
            r[4..6].copy_from_slice(&len.to_le_bytes());
            r[6..8].copy_from_slice(&start.to_le_bytes());
            out.extend(r);
        }
        out
    }

    #[test]
    fn only_dents_of_the_same_body_fit() {
        let body = rows(&[(true, 0, 3), (false, 3, 9), (true, 12, 2)]);
        let d = |groups: &[u16], n: usize| Dents { groups: groups.to_vec(), points: vec![[0.0; 3]; n] };
        assert_eq!(taken(&body, 14), Some(vec![(0, 0, 3), (2, 12, 2)]));
        assert!(fits(&d(&[0, 2], 5), &body, 14));
        for (groups, n) in [(&[0u16, 2][..], 4), (&[0, 2], 6), (&[0], 3), (&[0, 1, 2], 14), (&[0, 1], 5), (&[], 0)] {
            assert!(!fits(&d(groups, n), &body, 14), "{groups:?} {n}");
        }
        assert!(!fits(&d(&[0, 2], 5), &body, 13), "a row past the body's points");
        assert!(!fits(&d(&[0], 0), &rows(&[(true, 0, 0)]), 9), "nothing to copy");
        assert!(!fits(&d(&[], 0), &[], 9));
        assert_eq!(taken(&rows(&[(true, u16::MAX, u16::MAX)]), 9), None);
    }
}
