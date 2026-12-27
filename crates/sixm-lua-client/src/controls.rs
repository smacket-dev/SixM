//! FiveM's numbered controls (`IsControlJustPressed(0, 38)`), read from the keyboard and mouse.
//!
//! GTA V's scripts ask for actions by number; GTA VI has other actions. Scripts mean the key, "press E", so SixM reads
//! the key each number has on a PC keyboard by default. The game's own bindings and controllers don't change them. The
//! numbers are the ones resources commonly use; any other is never pressed, which the log says once.
//!
//! `DisableControlAction` does reach the game: GTA VI knows an action by the `GetHashKey` of its `INPUT_` name, and most
//! of FiveM's names still exist ([`ACTIONS`]). As in FiveM a control stays off for the frame it is asked in, so a
//! script asks every frame, and it comes back by itself once nobody does.

use std::collections::{BTreeMap, BTreeSet};

use crate::host::{BlockedControls, Key, Mapper};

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

/// FiveM's controls whose action GTA VI 1.0.2.1 has under the same name (without `INPUT_`): the number of the first of
/// a row, and the names from there on. Names and numbers are those of FiveM's public list of controls. Which exist in
/// GTA VI comes from public research (crates/sixm-natives/data/README.md, "Controls"); the others, such as 37 (`SELECT_WEAPON`) and
/// 257 (`ATTACK2`), have no known counterpart.
const ACTIONS: &[(u16, &str)] = &[
    (
        0,
        "NEXT_CAMERA LOOK_LR LOOK_UD LOOK_UP_ONLY LOOK_DOWN_ONLY LOOK_LEFT_ONLY LOOK_RIGHT_ONLY \
         CINEMATIC_SLOWMO SCRIPTED_FLY_UD SCRIPTED_FLY_LR SCRIPTED_FLY_ZUP SCRIPTED_FLY_ZDOWN",
    ),
    (
        16,
        "SELECT_NEXT_WEAPON SELECT_PREV_WEAPON SKIP_CUTSCENE CHARACTER_WHEEL MULTIPLAYER_INFO SPRINT JUMP \
         ENTER ATTACK AIM LOOK_BEHIND PHONE SPECIAL_ABILITY",
    ),
    (30, "MOVE_LR MOVE_UD MOVE_UP_ONLY MOVE_DOWN_ONLY MOVE_LEFT_ONLY MOVE_RIGHT_ONLY DUCK"),
    (
        38,
        "PICKUP SNIPER_ZOOM SNIPER_ZOOM_IN_ONLY SNIPER_ZOOM_OUT_ONLY SNIPER_ZOOM_IN_SECONDARY \
         SNIPER_ZOOM_OUT_SECONDARY COVER RELOAD TALK DETONATE HUD_SPECIAL ARREST ACCURATE_AIM CONTEXT \
         CONTEXT_SECONDARY WEAPON_SPECIAL WEAPON_SPECIAL_TWO DIVE DROP_WEAPON DROP_AMMO",
    ),
    (59, "VEH_MOVE_LR VEH_MOVE_UD VEH_MOVE_UP_ONLY VEH_MOVE_DOWN_ONLY VEH_MOVE_LEFT_ONLY VEH_MOVE_RIGHT_ONLY"),
    (66, "VEH_GUN_LR VEH_GUN_UD VEH_AIM VEH_ATTACK"),
    (71, "VEH_ACCELERATE VEH_BRAKE VEH_DUCK VEH_HEADLIGHT VEH_EXIT VEH_HANDBRAKE"),
    (81, "VEH_NEXT_RADIO VEH_PREV_RADIO VEH_NEXT_RADIO_TRACK VEH_PREV_RADIO_TRACK"),
    (
        86,
        "VEH_HORN VEH_FLY_THROTTLE_UP VEH_FLY_THROTTLE_DOWN VEH_FLY_YAW_LEFT VEH_FLY_YAW_RIGHT \
         VEH_PASSENGER_AIM VEH_PASSENGER_ATTACK",
    ),
    (94, "VEH_STUNT_UD"),
    (
        99,
        "VEH_SELECT_NEXT_WEAPON VEH_SELECT_PREV_WEAPON VEH_ROOF VEH_JUMP VEH_GRAPPLING_HOOK VEH_SHUFFLE \
         VEH_DROP_PROJECTILE VEH_MOUSE_CONTROL_OVERRIDE VEH_FLY_ROLL_LR VEH_FLY_ROLL_LEFT_ONLY \
         VEH_FLY_ROLL_RIGHT_ONLY VEH_FLY_PITCH_UD VEH_FLY_PITCH_UP_ONLY VEH_FLY_PITCH_DOWN_ONLY",
    ),
    (
        114,
        "VEH_FLY_ATTACK VEH_FLY_SELECT_NEXT_WEAPON VEH_FLY_SELECT_PREV_WEAPON VEH_FLY_SELECT_TARGET_LEFT \
         VEH_FLY_SELECT_TARGET_RIGHT VEH_FLY_VERTICAL_FLIGHT_MODE",
    ),
    (
        121,
        "VEH_FLY_ATTACK_CAMERA VEH_FLY_MOUSE_CONTROL_OVERRIDE VEH_SUB_TURN_LR VEH_SUB_TURN_LEFT_ONLY \
         VEH_SUB_TURN_RIGHT_ONLY VEH_SUB_PITCH_UD VEH_SUB_PITCH_UP_ONLY VEH_SUB_PITCH_DOWN_ONLY \
         VEH_SUB_THROTTLE_UP VEH_SUB_THROTTLE_DOWN VEH_SUB_ASCEND VEH_SUB_DESCEND VEH_SUB_TURN_HARD_LEFT \
         VEH_SUB_TURN_HARD_RIGHT VEH_SUB_MOUSE_CONTROL_OVERRIDE VEH_PUSHBIKE_PEDAL VEH_PUSHBIKE_SPRINT \
         VEH_PUSHBIKE_FRONT_BRAKE VEH_PUSHBIKE_REAR_BRAKE MELEE_ATTACK_LIGHT MELEE_ATTACK_HEAVY",
    ),
    (
        143,
        "MELEE_BLOCK PARACHUTE_DEPLOY PARACHUTE_DETACH PARACHUTE_TURN_LR PARACHUTE_TURN_LEFT_ONLY \
         PARACHUTE_TURN_RIGHT_ONLY PARACHUTE_PITCH_UD PARACHUTE_PITCH_UP_ONLY PARACHUTE_PITCH_DOWN_ONLY \
         PARACHUTE_BRAKE_LEFT PARACHUTE_BRAKE_RIGHT PARACHUTE_SMOKE PARACHUTE_PRECISION_LANDING MAP \
         SELECT_WEAPON_UNARMED SELECT_WEAPON_MELEE SELECT_WEAPON_HANDGUN SELECT_WEAPON_SHOTGUN \
         SELECT_WEAPON_SMG SELECT_WEAPON_AUTO_RIFLE SELECT_WEAPON_SNIPER SELECT_WEAPON_HEAVY \
         SELECT_WEAPON_SPECIAL",
    ),
    (170, "SAVE_REPLAY_CLIP SPECIAL_ABILITY_PC"),
    (177, "CELLPHONE_CANCEL"),
    (
        187,
        "FRONTEND_DOWN FRONTEND_UP FRONTEND_LEFT FRONTEND_RIGHT FRONTEND_RDOWN FRONTEND_RUP FRONTEND_RLEFT \
         FRONTEND_RRIGHT FRONTEND_AXIS_X FRONTEND_AXIS_Y FRONTEND_RIGHT_AXIS_X FRONTEND_RIGHT_AXIS_Y \
         FRONTEND_PAUSE FRONTEND_PAUSE_ALTERNATE FRONTEND_ACCEPT FRONTEND_CANCEL FRONTEND_X FRONTEND_Y \
         FRONTEND_LB FRONTEND_RB FRONTEND_LT FRONTEND_RT FRONTEND_LS FRONTEND_RS FRONTEND_LEADERBOARD \
         FRONTEND_SOCIAL_CLUB FRONTEND_SOCIAL_CLUB_SECONDARY FRONTEND_DELETE FRONTEND_ENDSCREEN_ACCEPT \
         FRONTEND_ENDSCREEN_EXPAND FRONTEND_SELECT SCRIPT_LEFT_AXIS_X SCRIPT_LEFT_AXIS_Y SCRIPT_RIGHT_AXIS_X \
         SCRIPT_RIGHT_AXIS_Y SCRIPT_RUP SCRIPT_RDOWN SCRIPT_RLEFT SCRIPT_RRIGHT SCRIPT_LB SCRIPT_RB SCRIPT_LT \
         SCRIPT_RT SCRIPT_LS SCRIPT_RS SCRIPT_PAD_UP SCRIPT_PAD_DOWN SCRIPT_PAD_LEFT SCRIPT_PAD_RIGHT \
         SCRIPT_SELECT CURSOR_ACCEPT CURSOR_CANCEL CURSOR_X CURSOR_Y CURSOR_SCROLL_UP CURSOR_SCROLL_DOWN \
         ENTER_CHEAT_CODE",
    ),
    (245, "MP_TEXT_CHAT_ALL MP_TEXT_CHAT_TEAM MP_TEXT_CHAT_FRIENDS MP_TEXT_CHAT_CREW PUSH_TO_TALK"),
    (261, "PREV_WEAPON NEXT_WEAPON"),
    (274, "SNIPER_ZOOM_IN SNIPER_ZOOM_OUT SNIPER_ZOOM_IN_ALTERNATE SNIPER_ZOOM_OUT_ALTERNATE"),
    (288, "REPLAY_START_STOP_RECORDING REPLAY_START_STOP_RECORDING_SECONDARY"),
    (
        296,
        "REPLAY_MARKER_DELETE REPLAY_CLIP_DELETE REPLAY_PAUSE REPLAY_REWIND REPLAY_FFWD REPLAY_NEWMARKER \
         REPLAY_RECORD REPLAY_SCREENSHOT REPLAY_HIDEHUD REPLAY_STARTPOINT REPLAY_ENDPOINT REPLAY_ADVANCE \
         REPLAY_BACK REPLAY_TOOLS REPLAY_RESTART REPLAY_SHOWHOTKEY REPLAY_CYCLEMARKERLEFT \
         REPLAY_CYCLEMARKERRIGHT REPLAY_FOVINCREASE REPLAY_FOVDECREASE REPLAY_CAMERAUP REPLAY_CAMERADOWN \
         REPLAY_SAVE REPLAY_TOGGLETIME REPLAY_TOGGLETIPS REPLAY_PREVIEW REPLAY_TOGGLE_TIMELINE \
         REPLAY_TIMELINE_PICKUP_CLIP REPLAY_TIMELINE_DUPLICATE_CLIP REPLAY_TIMELINE_PLACE_CLIP REPLAY_CTRL \
         REPLAY_TIMELINE_SAVE REPLAY_PREVIEW_AUDIO VEH_DRIVE_LOOK VEH_DRIVE_LOOK2",
    ),
    (334, "VEH_SLOWMO_UD VEH_SLOWMO_UP_ONLY VEH_SLOWMO_DOWN_ONLY"),
    (348, "MAP_POI"),
];

/// The game's action for a control, if it is known.
pub fn action(control: i64) -> Option<u32> {
    let at = ACTIONS.partition_point(|a| i64::from(a.0) <= control).checked_sub(1)?;
    let (first, names) = ACTIONS[at];
    let name = names.split(' ').nth(usize::try_from(control - i64::from(first)).ok()?)?;
    Some(crate::game::hash_key(format!("INPUT_{name}").as_bytes()) as u32)
}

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

/// What scripts turned off in this frame, and which of them did.
#[derive(Default)]
pub(crate) struct Blocked {
    all: BTreeMap<i32, BTreeSet<String>>,
    /// By group and control; whether to turn related actions off too.
    off: BTreeMap<(i32, i64), (bool, BTreeSet<String>)>,
    /// Exceptions to `all`, and whose: each only from what its own resource turned off.
    on: BTreeMap<(i32, i64), BTreeSet<String>>,
}

/// Most controls scripts may turn off or on in a frame: more than FiveM has, for every group.
const MAX_BLOCKED: usize = 2048;

/// The group of controls the game has: 0 the player, 1 the camera, 2 menus. FiveM takes any other number as 0.
fn group(pad: i64) -> i32 {
    if matches!(pad, 1 | 2) { pad as i32 } else { 0 }
}

impl Blocked {
    /// `DisableControlAction(pad, control, true)`.
    pub fn disable(&mut self, res: &str, pad: i64, control: i64, related: bool) {
        let at = (group(pad), control);
        self.except(res, |o| o != at);
        if self.off.len() < MAX_BLOCKED || self.off.contains_key(&at) {
            let (r, by) = self.off.entry(at).or_default();
            *r |= related;
            by.insert(res.to_string());
        }
    }

    /// `DisableAllControlActions(pad)`.
    pub fn disable_all(&mut self, res: &str, pad: i64) {
        let g = group(pad);
        self.except(res, |o| o.0 != g);
        self.all.entry(g).or_default().insert(res.to_string());
    }

    /// `EnableControlAction(pad, control, true)`: takes back what `res` turned off this frame.
    pub fn enable(&mut self, res: &str, pad: i64, control: i64) {
        let at = (group(pad), control);
        if let Some((_, by)) = self.off.get_mut(&at) {
            by.remove(res);
            if by.is_empty() {
                self.off.remove(&at);
            }
        }
        if self.all.get(&at.0).is_some_and(|by| by.contains(res)) && (self.on.len() < MAX_BLOCKED || self.on.contains_key(&at)) {
            self.on.entry(at).or_default().insert(res.to_string());
        }
    }

    /// Keeps only those exceptions of `res` that `keep` says.
    fn except(&mut self, res: &str, keep: impl Fn((i32, i64)) -> bool) {
        self.on.retain(|at, by| {
            if !keep(*at) {
                by.remove(res);
            }
            !by.is_empty()
        });
    }

    /// Whether everybody who turned `at`'s whole group off made an exception for it.
    fn excepted(&self, at: (i32, i64)) -> bool {
        match (self.all.get(&at.0), self.on.get(&at)) {
            (Some(all), Some(on)) => all.is_subset(on),
            _ => false,
        }
    }

    /// Whether a control is off in this frame, in any group: scripts mix them, and a key has one state.
    pub fn is_off(&self, control: i64) -> bool {
        (0..3).any(|g| self.off.contains_key(&(g, control)) || (self.all.contains_key(&g) && !self.excepted((g, control))))
    }

    /// A resource stopped: what only it turned off comes back.
    pub fn forget(&mut self, res: &str) {
        self.all.retain(|_, by| {
            by.remove(res);
            !by.is_empty()
        });
        self.off.retain(|_, (_, by)| {
            by.remove(res);
            !by.is_empty()
        });
        self.except(res, |_| false);
    }

    /// The frame is over: what the game is to turn off, and a new frame.
    pub fn take(&mut self) -> BlockedControls {
        let b = std::mem::take(self);
        let on = b.on.keys().filter(|at| b.excepted(**at) && !b.off.contains_key(at)).filter_map(|(g, c)| Some((*g, action(*c)?))).collect();
        BlockedControls {
            all: b.all.into_keys().collect(),
            off: b.off.into_iter().filter_map(|((g, c), (related, _))| Some((g, action(c)?, related))).collect(),
            on,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_map_to_the_games_actions_by_name() {
        // Read from the game's own table by argonz-dev/gtavi-natives-db (docs/CONTROLS.md, MIT).
        for (control, hash) in [
            (16, 0xD084_2EDF), (17, 0xF78D_7337), (19, 0x972F_8D1E), (24, 0x07CE_1E61), (25, 0xF84F_A74F), (27, 0x4CF8_71D0),
            (28, 0xCEE1_2B50), (45, 0xE30C_D707), (48, 0x580C_4473), (51, 0xB73B_CA77), (52, 0xF19B_E385), (56, 0x7DBC_D016),
            (81, 0x22E0_F7E7), (100, 0x0C97_BAC7), (157, 0x1F6E_EB0F), (161, 0xCEF1_BB48), (165, 0xC41E_CEF8), (177, 0xDD83_3287),
            (199, 0xD82E_0BD2), (200, 0x4A90_3C11), (212, 0x064D_1698), (261, 0xCC10_75A7), (262, 0xFD0F_0C2C),
        ] {
            assert_eq!(action(control), Some(hash), "{control}");
        }
        for control in [-1, 12, 15, 37, 58, 142, 257, 263, 331, 349, 360, i64::MAX, i64::MIN] {
            assert_eq!(action(control), None, "{control}");
        }
        assert!(ACTIONS.windows(2).all(|w| w[0].0 as usize + w[0].1.split(' ').count() < w[1].0 as usize));
        assert!(ACTIONS.iter().all(|(_, n)| !n.contains("  ")));
    }

    #[test]
    fn a_frames_blocks_belong_to_who_asked() {
        let mut b = Blocked::default();
        b.disable("a", 0, 24, true);
        b.disable("b", 0, 24, false);
        b.disable("a", 2, 37, true);
        b.disable_all("a", 1);
        b.enable("b", 1, 25);
        assert!(b.is_off(25), "another resource's exception");
        b.enable("a", 1, 25);
        assert!(b.is_off(24) && b.is_off(37) && b.is_off(1) && b.is_off(9999) && !b.is_off(25));
        b.forget("a");
        assert!(b.is_off(24) && !b.is_off(37) && !b.is_off(1));
        b.disable_all("b", 7);
        b.disable_all("a", 0);
        b.enable("b", 0, 24);
        assert!(b.is_off(24), "a turned it off too");
        b.enable("a", 0, 24);
        b.enable("b", 0, 37);
        let (attack, off) = (action(24).unwrap(), b.is_off(24));
        assert!(!off);
        // 37 has no action in GTA VI.
        assert_eq!(b.take(), BlockedControls { all: vec![0], off: vec![], on: vec![(0, attack)] });
        assert_eq!(b.take(), BlockedControls::default());
        for c in 0..5000 {
            b.disable("a", 0, c, true);
        }
        assert_eq!(b.off.len(), MAX_BLOCKED);
    }

    #[test]
    fn the_table_is_sorted_and_names_keys_that_exist() {
        assert!(CONTROLS.windows(2).all(|w| w[0].0 < w[1].0));
        for (id, m, name) in CONTROLS {
            assert_eq!(crate::keys::key(*m, name).map(|k| k.name), Some(name.to_string()), "{id}");
        }
    }
}
