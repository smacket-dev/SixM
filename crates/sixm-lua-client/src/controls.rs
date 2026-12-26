//! FiveM's numbered controls (`IsControlJustPressed(0, 38)`), read from the keyboard and mouse.
//!
//! GTA V's scripts ask for actions by number; GTA VI has other actions. Scripts mean the key, "press E", so SixM reads
//! the key each number has on a PC keyboard by default. The game's own bindings and controllers don't change them. The
//! numbers are the ones resources commonly use; any other is never pressed, which the log says once.

use std::collections::BTreeMap;

use crate::host::{Key, Mapper};

const K: Mapper = Mapper::Keyboard;
const M: Mapper = Mapper::MouseButton;

/// Control number, and its key.
const CONTROLS: &[(u16, Mapper, &str)] = &[
    (0, K, "V"),
    (10, K, "PAGEUP"),
    (11, K, "PAGEDOWN"),
    (18, K, "RETURN"),
    (19, K, "LMENU"),
    (20, K, "Z"),
    (21, K, "LSHIFT"),
    (22, K, "SPACE"),
    (23, K, "F"),
    (24, M, "MOUSE_LEFT"),
    (25, M, "MOUSE_RIGHT"),
    (26, K, "C"),
    (27, K, "UP"),
    (29, K, "B"),
    (32, K, "W"),
    (33, K, "S"),
    (34, K, "A"),
    (35, K, "D"),
    (36, K, "LCONTROL"),
    (37, K, "TAB"),
    (38, K, "E"),
    (44, K, "Q"),
    (45, K, "R"),
    (46, K, "E"),
    (47, K, "G"),
    (48, K, "Z"),
    (49, K, "F"),
    (51, K, "E"),
    (52, K, "Q"),
    (58, K, "G"),
    (71, K, "W"),
    (72, K, "S"),
    (73, K, "X"),
    (74, K, "H"),
    (75, K, "F"),
    (76, K, "SPACE"),
    (86, K, "E"),
    (137, K, "CAPITAL"),
    (140, K, "R"),
    (157, K, "1"),
    (158, K, "2"),
    (159, K, "6"),
    (160, K, "3"),
    (161, K, "7"),
    (162, K, "8"),
    (163, K, "9"),
    (164, K, "4"),
    (165, K, "5"),
    (166, K, "F5"),
    (167, K, "F6"),
    (168, K, "F7"),
    (169, K, "F8"),
    (170, K, "F3"),
    (172, K, "UP"),
    (173, K, "DOWN"),
    (174, K, "LEFT"),
    (175, K, "RIGHT"),
    (176, K, "RETURN"),
    (177, K, "BACK"),
    (178, K, "DELETE"),
    (182, K, "L"),
    (187, K, "DOWN"),
    (188, K, "UP"),
    (189, K, "LEFT"),
    (190, K, "RIGHT"),
    (191, K, "RETURN"),
    (194, K, "BACK"),
    (199, K, "P"),
    (200, K, "ESCAPE"),
    (201, K, "RETURN"),
    (202, K, "BACK"),
    (243, K, "GRAVE"),
    (244, K, "M"),
    (245, K, "T"),
    (246, K, "Y"),
    (249, K, "N"),
    (288, K, "F1"),
    (289, K, "F2"),
    (303, K, "U"),
    (304, K, "H"),
    (305, K, "B"),
    (306, K, "N"),
    (311, K, "K"),
    (322, K, "ESCAPE"),
];

/// The key of a control, if it has one here.
pub fn key(control: i64) -> Option<Key> {
    let i = CONTROLS.binary_search_by_key(&control, |c| i64::from(c.0)).ok()?;
    let (_, mapper, name) = CONTROLS[i];
    Some(Key { mapper, name: name.into() })
}

/// The controls scripts asked about: whether each is down this frame, and was the frame before.
#[derive(Default)]
pub(crate) struct Controls(BTreeMap<i64, (Key, bool, bool)>);

impl Controls {
    /// Once a frame, before scripts run.
    pub fn poll(&mut self, down: impl Fn(&Key) -> bool) {
        for (k, now, before) in self.0.values_mut() {
            *before = *now;
            *now = down(k);
        }
    }

    /// (down now, down the frame before), or `None` for a control without a key. One nobody asked about until now
    /// counts as unchanged.
    pub fn read(&mut self, control: i64, down: impl Fn(&Key) -> bool) -> Option<(bool, bool)> {
        if let Some((_, now, before)) = self.0.get(&control) {
            return Some((*now, *before));
        }
        let k = key(control)?;
        let now = down(&k);
        self.0.insert(control, (k, now, now));
        Some((now, now))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_is_sorted_and_names_keys_that_exist() {
        assert!(CONTROLS.windows(2).all(|w| w[0].0 < w[1].0));
        for (id, m, name) in CONTROLS {
            assert_eq!(crate::keys::key(*m, name).map(|k| k.name), Some(name.to_string()), "{id}");
        }
    }
}
