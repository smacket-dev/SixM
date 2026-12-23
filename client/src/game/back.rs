//! SixM v0.2 (protocol 24): long guns carried on the back (docs/sixm/weapons.md "Guns on the back"): which weapons
//! count, and what to change on another player's body. No game calls, so it is tested on every platform;
//! `back_weapons.rs` reads and changes the inventories.

use revived_proto::MAX_BACK_WEAPONS;

/// Whether a weapon with this display name is carried on the back. The game's group hashes didn't match this
/// build's items, so the English names are what tells a rifle from a pistol. A game in another language falls
/// back on [`long_group`].
pub fn long_name(name: &str) -> bool {
    let n = name.to_lowercase();
    ["rifle", "shotgun", "carbine", "sniper", "musket", "launcher", "machine gun", "minigun", "crossbow"].iter().any(|w| n.contains(w))
        && !["submachine", "pistol", "sawed", "sawn"].iter().any(|w| n.contains(w))
}

/// Whether a weapon group (the game's group hash) is one of long guns.
pub fn long_group(group: u32, hash: impl Fn(&str) -> u32) -> bool {
    group != 0 && ["GROUP_RIFLE", "GROUP_SHOTGUN", "GROUP_SNIPER", "GROUP_MG", "GROUP_HEAVY"].iter().any(|g| hash(g) == group)
}

/// What the local player reports: its long guns, the one in hand included (others don't show that one twice).
/// Sorted, so the inventory's own order can't make a change out of nothing.
pub fn pick(owned: &[u32], long: impl Fn(u32) -> bool) -> Vec<u32> {
    let mut v: Vec<u32> = owned.iter().copied().filter(|w| *w != 0 && long(*w)).collect();
    v.sort_unstable();
    v.dedup();
    v.truncate(MAX_BACK_WEAPONS);
    v
}

/// What to add to and take from a body whose inventory holds `has`: `carried` is what its player reported, `hand`
/// the weapons in its hand or on their way there, which are left alone. Only long guns are added, whatever was reported.
pub fn plan(has: &[u32], carried: &[u32], hand: &[u32], long: impl Fn(u32) -> bool) -> (Vec<u32>, Vec<u32>) {
    let add = carried.iter().copied().filter(|w| long(*w) && !has.contains(w) && !hand.contains(w)).collect();
    let remove = has.iter().copied().filter(|w| long(*w) && !carried.contains(w) && !hand.contains(w)).collect();
    (add, remove)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_guns_by_name_and_group() {
        for n in ["Assault Rifle", "Pump Shotgun", "Heavy Sniper", "Rocket Launcher", "Machine Gun"] {
            assert!(long_name(n), "{n}");
        }
        for n in ["Pistol", "Submachine Gun", "Sawed-Off Shotgun", "Knife", ""] {
            assert!(!long_name(n), "{n}");
        }
        let hash = |s: &str| s.len() as u32;
        assert!(long_group("GROUP_SNIPER".len() as u32, hash));
        assert!(!long_group(0, hash) && !long_group(99, hash));
    }

    #[test]
    fn reports_and_plans() {
        let long = |w: u32| w >= 10;
        assert_eq!(pick(&[12, 1, 11, 12, 0], long), [11, 12]);
        assert_eq!(pick(&[14, 13, 12, 11], long).len(), MAX_BACK_WEAPONS);
        // Carries 11 and 12, 12 in hand: 11 goes on the back; 13 (dropped by its player) goes; the pistol stays.
        assert_eq!(plan(&[1, 12, 13], &[11, 12], &[12], long), (vec![11], vec![13]));
        // Just picked up and drawn, not reported yet: left alone.
        assert_eq!(plan(&[15], &[], &[15], long), (vec![], vec![]));
        assert_eq!(plan(&[11], &[11], &[], long), (vec![], vec![]));
        // A pistol reported as a long gun.
        assert_eq!(plan(&[], &[2, 11], &[], long), (vec![11], vec![]));
    }
}
