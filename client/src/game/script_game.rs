//! SixM v0.4: the game side of client scripts' game control natives (`crate::sixm::game_bridge`).
//!
//! Runs on the game thread, from the world tick, only while client scripts run (`bridge::ACTIVE`). Each tick it
//! applies the ops scripts queued, steps what takes several frames (a weapon to draw, a car to get into once
//! the world has finished it), and publishes a snapshot of what scripts may read.
//!
//! **Build checks.** [`validate`] runs once at install, beside the checks of every other game function SixM
//! uses: each group of natives is on only if every game command it calls still has the bytes SixM was written
//! against (build 1.0.2.1 as VODKA v0.7.0 maps it, see docs/sixm/vodka-facts.md). A group that fails is off
//! with the command's name as the reason, and scripts that call it get one log line and nothing done (see
//! `crates/sixm-lua-client/src/game.rs`). Armour uses three commands found by name hash in the running game
//! (as the F8 menu's armour row does): it is off when they aren't there, or what they read can't be armour.
//!
//! **Blips and subtitles** use the game's own map and subtitle line through viper-rt's `engine::gameui`, the
//! routines the player blips (`blips.rs`) already check: script blips are off when those differ, area blips
//! when the radius provider differs, and subtitles fall back to SixM's text box when the subtitle manager does.
//! GPS routes to blips aren't mapped for this build: `SetBlipRoute` is off with that reason.
use super::*;
use crate::sixm::game_bridge::{self as bridge, ModelIndex, Op, Snapshot};
use sixm_lua_client::{remote_player, AnimPlay, BlockedControls, Blip, BlipAt, BlipInfo, Entity, EntityInfo, EntityKind, Feature, LocalBody, Weather, BONE_TAG, LOCAL_PED};
use viper_rt::engine::gameui as ui;
use viper_rt::hash::joaat;
use crate::sixm::anim_clip;
use std::sync::Arc;

/// Armour, one of the ped's vitals: `(ped, i32 slot) -> f32`, the same for its maximum, and `(ped, f32, i32 slot)`,
/// as both native databases have them (docs/sixm/natives.md; SHVI calls the last two GET_PED_MAX_ARMOUR_IN_SLOT and
/// SET_PED_ARMOUR_IN_SLOT). NOT verified in game: see [`armour_reading`] for what is refused.
const N_VI_GET_PED_VITAL: u64 = 0x8A0D_0444_46E8_FB87;
pub(super) const N_VI_GET_PED_VITAL_MAX: u64 = 0x9B2B_5774_6024_69A3;
pub(super) const N_VI_SET_PED_VITAL: u64 = 0xC335_7AF4_A6E5_DEC9;
pub(super) const ARMOUR_SLOT: i32 = 0;
/// SixM v0.2 (protocol 18): SHVI names (tools/shvi), signatures as both native databases have them:
/// `ADD_EXPLOSION(vector3, type, scale, audible, invisible, shake)` (without GTA V's last argument, "no damage": see
/// `boom_game.rs`), `ADD_OWNED_EXPLOSION(ped, vector3, type, scale, audible, invisible, shake)`,
/// `STOP_FIRE_IN_RANGE(x, y, z, radius)`. Not verified in game: the groups are off when a name isn't
/// in the running game. Script fires, particle effects and the map (IPLs, interiors, doors) are in `map_fx.rs`.
const N_ADD_EXPLOSION: u64 = 0x6256_DACF_8290_A709;
const N_ADD_OWNED_EXPLOSION: u64 = 0x9B2B_2FE9_27B5_6E85;
pub(super) const N_STOP_FIRE_IN_RANGE: u64 = 0x42BD_E8F7_24C7_0DB8;

/// SixM v0.2 (protocol 13): animations, scenarios and attachments, found in the running game by name hash like the armour
/// pair. The arguments are GTA VI's own, not GTA V's: names go as their joaat hash, places and turns as vectors, angles in
/// radians. From the NativeDB (crates/sixm-natives/data) and ViceHook (https://github.com/0x000NULL/vicehook, commit
/// bcca2d1, MIT, Copyright (c) 2026 Ethan Aldrich), which plays clips and scenarios with them. NOT verified in game with SixM:
/// - `REQUEST_ANIM_DICT(u32)`, `HAS_ANIM_DICT_LOADED(u32) -> bool`, `REMOVE_ANIM_DICT(u32)`, `DOES_ANIM_DICT_EXIST(u32) -> bool`
/// - `PLAY_ENTITY_SCRIPTED_ANIM(ped, block)` (`sixm::anim_clip`), `STOP_ANIM_TASK(ped, u32 dict, u32 clip, float)`
/// - `CLEAR_PED_TASKS(ped, bool, bool)`, `CLEAR_PED_TASKS_IMMEDIATELY(ped, bool, bool)`
/// - `TASK_START_SCENARIO_IN_PLACE_HASH(ped, u32, int ms, bool enter, u32, float heading, bool)`
/// - `ATTACH_ENTITY_TO_ENTITY(entity, to, int bone, vector3, vector3, bool, bool pinned, bool collision, bool is_ped, int order)`
const N_REQUEST_ANIM_DICT: u64 = 0xCDE0_6B4B_579D_5D52;
const N_HAS_ANIM_DICT_LOADED: u64 = 0xFF64_BF35_D800_9017;
const N_REMOVE_ANIM_DICT: u64 = 0xAC5C_C2B9_B89C_EBAF;
const N_DOES_ANIM_DICT_EXIST: u64 = 0xF280_EAF2_AC80_BB34;
const N_PLAY_ENTITY_SCRIPTED_ANIM: u64 = 0xB818_030E_885E_113A;
const N_STOP_ANIM_TASK: u64 = 0x2BF1_5FF5_6800_C95E;
const N_CLEAR_PED_TASKS: u64 = 0xE950_0D32_1E10_C3ED;
const N_CLEAR_PED_TASKS_IMMEDIATELY: u64 = 0x834C_DF67_555C_B075;
const N_TASK_START_SCENARIO_IN_PLACE_HASH: u64 = 0xEDD6_EAB0_ADB4_ABC9;
const N_ATTACH_ENTITY_TO_ENTITY: u64 = 0x54F8_6920_9464_42C7;
const N_DETACH_ENTITY: u64 = 0x4071_352C_9B32_1629;
const N_GET_PED_BONE_INDEX: u64 = 0x41A5_51CE_C0BD_72F7;
/// The model type GTA V gives plain objects (props). Not among VIper's named archetype types: a guess for 1.0.2.1.
const TYPE_OBJECT: u8 = 1;
/// How long an animation waits for its dictionary before it is dropped.
const DICT_TIMEOUT: Duration = Duration::from_secs(5);
/// Unknown dictionaries remembered, so that each is said once.
const MAX_UNKNOWN_DICTS: usize = 256;

/// `(ped, float radians)`: headings are radians in this game (ViceHook, seen in the game).
const N_SET_PED_DESIRED_HEADING: u64 = 0xD557_018F_55A5_8131;

/// SixM v0.4 (protocol 31): `SET_ENTITY_VELOCITY(entity, vector3)`, as both native databases have it. NOT verified in
/// game.
const N_SET_ENTITY_VELOCITY: u64 = 0x9169_2E90_E366_4484;

/// SixM v0.5: `GET_CURRENT_LANGUAGE() -> int`, as both native databases have it. NOT verified in game: its numbers are
/// taken to be GTA V's (0 en-US ... 12 zh-CN), and anything else reads as unknown.
const N_GET_CURRENT_LANGUAGE: u64 = 0x397C_A033_246E_825A;

/// joaat("WEAPON_UNARMED").
pub(super) const WEAPON_UNARMED: u32 = 0xA271_9263;
/// What the game holds when nothing is: no weapon either.
pub(super) const NO_WEAPON: u32 = 0x5595_784F;
/// How often the local player's ammo is read again when nothing else changed.
const ARMS_EVERY: Duration = Duration::from_millis(250);

/// What an armour reading says, next to the ped's `(health, max)`.
#[derive(Debug, PartialEq)]
enum Armour {
    Is(f32, f32),
    /// The same numbers as the ped's health: chance, or the commands read health.
    Health,
    /// A ped that has none (yet).
    Absent,
    /// Not armour.
    No,
}
/// Bad readings of the local player in a row (frames), or different healths read as armour, that turn armour off.
const ARMOUR_BAD_FRAMES: u32 = 300;
const ARMOUR_BAD_HEALTHS: u32 = 3;

/// Judges an armour reading. The commands were matched by hash only, so a number that can't be armour, or that is the
/// ped's health, is never followed by a write, and turns armour off if the local player keeps giving it.
fn armour_reading(value: f32, max: f32, health: (f32, f32)) -> Armour {
    if (value, max) == (0.0, 0.0) {
        return Armour::Absent;
    }
    if !value.is_finite() || !max.is_finite() || !(1.0..=1000.0).contains(&max) || !(-0.5..=max + 0.5).contains(&value) {
        return Armour::No;
    }
    if (value, max) == health {
        return Armour::Health;
    }
    Armour::Is(value.max(0.0), max)
}
/// How long a car may take before a ped gets in, and a weapon before it is drawn.
const ENTER_TIMEOUT: Duration = Duration::from_secs(8);
const ARM_TIMEOUT: Duration = Duration::from_secs(5);

/// `DISABLE_CONTROL_ACTION(group, action, related)`, `ENABLE_CONTROL_ACTION(group, action, related)` (graded verified by
/// the NativeDB, crates/sixm-natives/data) and `DISABLE_ALL_CONTROL_ACTIONS(group)` (the SDK's name). SixM v0.4: called
/// for client scripts; not checked in the game yet.
const N_DISABLE_CONTROL_ACTION: u64 = 0xF863_0943_0166_4992;
const N_ENABLE_CONTROL_ACTION: u64 = 0xA29B_3EAA_CAED_DFDA;
const N_DISABLE_ALL_CONTROL_ACTIONS: u64 = 0xEF83_5089_D654_67A5;

/// `HAS_ENTITY_CLEAR_LOS_TO_ENTITY(entity, entity, bool, bool) -> bool`, as both native databases have it. What the two
/// flags mean isn't known: false. NOT verified in game: see [`crate::sixm::sight::Sight`] for what is not believed.
const N_HAS_ENTITY_CLEAR_LOS_TO_ENTITY: u64 = 0xD2DC_5E53_0320_0848;

/// Groups turned off at install, with the reason.
static OFF: OnceLock<BTreeMap<Feature, String>> = OnceLock::new();
/// The game's subtitle line matched at install (else subtitles show in SixM's text box).
static SUBTITLES_OK: AtomicBool = AtomicBool::new(false);

/// Takes every copy of `weapon` out of an inventory, as VIper's `remove_weapon` does; it is gone a moment later. The
/// game command VIper calls `REMOVE_WEAPON_FROM_PED` only sets whether a ped drops the weapon when it dies (seen in the
/// game on 2026-12-27). False when the inventory didn't take a removal; none to remove is fine.
///
/// # Safety
/// `inv` must be a live inventory or 0, on the game thread, with `Feature::Weapons` on ([`validate`] checks the routines).
pub(super) unsafe fn take_weapon(inv: usize, weapon: u32) -> bool {
    inv == 0 || engine::find_items(inv, weapon).into_iter().all(|item| engine::remove_item(inv, item, g::AMMO_SET_REASONS[0]))
}

/// Whether a group was turned off at install (or its checks never ran).
pub(super) fn group_off(f: Feature) -> bool {
    OFF.get().is_none_or(|o| o.contains_key(&f))
}

/// Checks the game commands each group of natives calls (handler and command-table entry, as `install` does).
pub(super) fn validate(base: usize) {
    let groups: [(Feature, Vec<viper_rt::layout::Command>); 9] = [
        (Feature::Health, vec![g::SET_ENTITY_HEALTH]),
        (Feature::Weapons, vec![g::SET_CURRENT_PED_WEAPON]),
        (Feature::Ammo, vec![g::GET_PED_AMMO_TYPE_FROM_WEAPON, g::SET_PED_AMMO_BY_TYPE, g::GET_AMMO_IN_PED_WEAPON]),
        (Feature::Revive, vec![g::RESURRECT_PED]),
        (Feature::LeaveVehicle, vec![g::TASK_LEAVE_VEHICLE]),
        (Feature::PlayerModel, vec![g::CHANGE_PLAYER_PED]),
        (
            Feature::Clothes,
            vec![g::OUTFIT_CREATE, g::OUTFIT_CAPTURE_PED, g::OUTFIT_ADD_ITEM, g::OUTFIT_REQUEST_ID, g::OUTFIT_REQUEST_IS_LOADED, g::PED_APPLY_OUTFIT_REQUEST, g::OUTFIT_RELEASE],
        ),
        (Feature::Clock, vec![g::GET_CLOCK_HOURS, g::GET_CLOCK_MINUTES, g::GET_CLOCK_SECONDS, g::SET_CLOCK_TIME]),
        (Feature::Weather, vec![g::SET_WEATHER_TYPE, g::GET_CURR_WEATHER_STATE]),
    ];
    let mut off = BTreeMap::new();
    for (feature, commands) in groups {
        for site in commands.iter().flat_map(|c| [c.handler, c.id]) {
            let mut bytes = vec![0; site.bytes.len()];
            if !site.is_known() || !crate::game::mem::read_into(base + site.rva as usize, &mut bytes) || (bytes != site.bytes && !translated_lock(base, site)) {
                off.insert(feature, format!("the game's {} differs from the 1.0.2.1 build SixM checks", site.name));
                break;
            }
        }
    }
    let site_ok = |site: &viper_rt::layout::Site| {
        let mut bytes = vec![0; site.bytes.len()];
        site.is_known() && crate::game::mem::read_into(base + site.rva as usize, &mut bytes) && bytes == site.bytes
    };
    if !site_ok(&g::INV_ADD_ITEMS) {
        off.insert(Feature::Ammo, "the game's INV_ADD_ITEMS differs from the 1.0.2.1 build SixM checks".into());
    }
    if ![g::INV_BEGIN_TXN, g::INV_TXN_REMOVE, g::INV_SUBMIT_TXN].iter().all(site_ok) {
        off.insert(Feature::Weapons, "the game's inventory routines differ from the 1.0.2.1 build SixM checks".into());
    }
    if ![g::OUTFIT_REQUEST, g::OUTFIT_LOOKUP].iter().all(|s| site_ok(s) || translated_lock(base, *s)) {
        off.insert(Feature::Clothes, "the game's outfit routines differ from the 1.0.2.1 build SixM checks".into());
    }
    super::clothes::PRESETS_OK.store([g::OUTFIT_REF_STREAM, g::PED_DEFAULT_OUTFIT_REF].iter().all(site_ok), Relaxed);
    if !crate::game::blips::sites_ok() {
        off.insert(Feature::Blips, "the game's blip routines differ from the 1.0.2.1 build SixM checks".into());
    }
    if !crate::game::blips::sites_ok() || !site_ok(&g::BLIP_RADIUS_PROVIDER) {
        off.insert(Feature::RadiusBlips, "the game's area blip routine differs from the 1.0.2.1 build SixM checks".into());
    }
    off.insert(Feature::BlipRoutes, "GTA VI's GPS route to a blip isn't mapped for build 1.0.2.1 yet".into());
    off.insert(Feature::Spectate, "GTA VI's spectator camera isn't mapped for build 1.0.2.1 yet".into());
    off.insert(Feature::PlayerControl, "SET_PLAYER_CONTROL isn't named for GTA VI yet".into());
    SUBTITLES_OK.store([g::SUBTITLE_MGR_READ, g::SUBTITLE_REC_INIT, g::SUBTITLE_ADD, g::SUBTITLE_REMOVE].iter().all(site_ok), Relaxed);
    for site in [g::WEATHER_INDEX, g::WEATHER_CLEAR_PERSIST, g::WEATHER_RESET_FORCED, g::WEATHER_SET_NOW_PERSIST] {
        let mut bytes = vec![0; site.bytes.len()];
        if !site.is_known() || !crate::game::mem::read_into(base + site.rva as usize, &mut bytes) || bytes != site.bytes {
            off.insert(Feature::Weather, format!("the game's {} differs from the 1.0.2.1 build SixM checks", site.name));
        }
    }
    let _ = OFF.set(off);
}

/// A script entity in this game.
pub(super) struct Ent {
    pub(super) ptr: usize,
    pub(super) slot: Option<u32>,
    pub(super) kind: EntityKind,
}

/// A script blip on the game's map.
struct SBlip {
    /// The game's blip id (0: not on the map now; made again on the next tick).
    game: u32,
    info: BlipInfo,
    at: Vec3,
    ty: u32,
    styles: Vec<u32>,
}

/// SixM v0.2 (protocol 25): handles of vehicles the game made that this player was in: past every handle scripts'
/// own entities get, below other players' peds (`REMOTE_PED_BASE`).
const BORROWED_BASE: Entity = 0x7D00_0000_0000;
/// Most of those kept; the oldest is dropped for a new one.
const MAX_BORROWED: usize = 16;

#[derive(Default)]
pub(super) struct ScriptGame {
    /// Vehicles the game made that this player was in, for `GetVehiclePedIsIn` and the vehicle natives. Scripts
    /// can't delete them.
    borrowed: BTreeMap<Entity, Ent>,
    last_borrowed: Entity,
    blips: BTreeMap<Blip, SBlip>,
    /// The blip types the game defines (read once).
    blip_types: Option<BTreeSet<u32>>,
    /// SixM v0.4: the controls turned off on the last frame.
    blocked: BlockedControls,
    /// The game subtitle up now, to take down when another replaces it.
    subtitle: Option<u32>,
    pub(super) ents: BTreeMap<Entity, Ent>,
    /// SixM v0.2: network entities, on top of being in `ents` (`net_game.rs`).
    pub(super) net: super::net_game::NetGame,
    /// Model requests scripts hold: full hash -> request word.
    requests: BTreeMap<u64, u16>,
    models: Option<Arc<ModelIndex>>,
    /// When the lists here were last read.
    lists_read: Option<Instant>,
    weapon_types: Arc<BTreeSet<u32>>,
    weather_types: Arc<BTreeSet<u32>>,
    applied: u64,
    /// SixM v0.2: the local ped's weapons and their ammo, and when they were read (`None`: read them again).
    arms: Option<(Instant, BTreeMap<u32, u16>)>,
    /// SixM v0.2: the armour commands keep reading something that is no armour: off from then on.
    armour_wrong: bool,
    /// Bad readings of the local player in a row, healths read as armour, and the last of those.
    armour_bad: (u32, u32, f32),
    /// Weapons to draw once they are in the inventory: (ped, weapon, since).
    arming: Vec<(Entity, u32, Instant)>,
    /// Peds to put in cars once the world has finished them: (ped, vehicle, seat, warp, since).
    entering: Vec<(Entity, Entity, i32, bool, Instant)>,
    active: bool,
    /// Clock and weather read at most 4 times a second.
    sky: Option<(Instant, Option<[u8; 3]>, Option<Weather>)>,
    /// SixM v0.5: the game's language, read every few seconds.
    language: Option<(Instant, Option<i32>)>,
    /// SixM v0.6: entities `FreezeEntityPosition` holds, and where.
    pub(super) frozen: BTreeMap<Entity, Vec3>,
    /// SixM v0.2: animation dictionaries asked for and in memory; animations waiting for theirs; what each ped
    /// plays (for `ClearPedSecondaryTask`, which SHVI doesn't name).
    dicts_wanted: BTreeSet<String>,
    dicts_loaded: BTreeSet<String>,
    /// Given back while a clip waits for them.
    dicts_leaving: BTreeSet<String>,
    /// Asked for, and not in this game.
    dicts_unknown: BTreeSet<String>,
    anims_waiting: Vec<(Entity, AnimPlay, Instant)>,
    pub(super) playing: BTreeMap<Entity, Vec<AnimPlay>>,
    /// SixM v0.4 (protocol 35): outfits on their way, and what the player and script-made peds wear.
    pub(super) clothes: super::clothes::Clothes,
    /// SixM v0.4: whom a wall hides from the player.
    sight: crate::sixm::sight::Sight,
    pub(super) log: Vec<String>,
}

impl ScriptGame {
    /// SixM v0.2 (protocol 38): the live vehicles scripts and the server know, by handle.
    pub(super) fn vehicles(&self) -> Vec<(Entity, usize)> {
        let all = self.ents.iter().chain(&self.borrowed);
        all.filter(|(_, x)| x.kind == EntityKind::Vehicle && x.slot.is_some() && engine::Pool::Vehicles.slot_of(x.ptr) == x.slot).map(|(e, x)| (*e, x.ptr)).collect()
    }

    /// SixM v0.2: the game pointers of scripts' entities (population control leaves them alone).
    pub(super) fn ent_ptrs(&self) -> impl Iterator<Item = usize> + '_ {
        self.ents.values().map(|e| e.ptr).chain(self.net.emptying())
    }
}

impl World {
    /// The live game entity behind a script handle.
    pub(super) fn script_ent(&self, local: usize, e: Entity) -> Option<(usize, EntityKind)> {
        if e == LOCAL_PED {
            return (local != 0).then_some((local, EntityKind::Ped));
        }
        // SixM v0.2: another player's body.
        if let Some(id) = remote_player(e) {
            return self.actors.get(&id).filter(|a| a.live()).map(|a| (a.ptr, EntityKind::Ped));
        }
        let x = self.script.ents.get(&e).or_else(|| self.script.borrowed.get(&e))?;
        let pool = match x.kind {
            EntityKind::Ped => engine::Pool::Peds,
            EntityKind::Vehicle => engine::Pool::Vehicles,
            EntityKind::Object => engine::Pool::Objects,
        };
        (x.slot.is_some() && pool.slot_of(x.ptr) == x.slot).then_some((x.ptr, x.kind))
    }

    fn script_off(&mut self) -> BTreeMap<Feature, String> {
        let mut off = self.script_off_checks();
        // SixM v0.2 (population.rs): scenario types are read with two commands found by name hash.
        if self.native(N_IS_PED_ACTIVE_IN_SCENARIO).is_none() || self.native(N_GET_SCENARIO_POINT_TYPE_PED_IS_USING).is_none() {
            off.insert(Feature::Scenarios, "IS_PED_ACTIVE_IN_SCENARIO or GET_SCENARIO_POINT_TYPE_PED_IS_USING isn't in this game".into());
        }
        // SixM v0.2 (protocol 17): wanted levels are read and set with commands found by name hash.
        // SET_POLICE_DISPATCH_DISABLED too: without it EnableDispatchService would report success and do nothing.
        if [N_GET_PLAYER_WANTED_LEVEL, N_VI_RAISE_PLAYER_WANTED_LEVEL, N_CLEAR_PLAYER_WANTED_LEVEL, N_SET_MAX_WANTED_LEVEL, N_GET_MAX_WANTED_LEVEL, N_SET_POLICE_DISPATCH_DISABLED]
            .iter()
            .any(|h| self.native(*h).is_none())
        {
            off.insert(Feature::Wanted, "a wanted level native isn't in this game".into());
        }
        off
    }

    fn script_off_checks(&mut self) -> BTreeMap<Feature, String> {
        let mut off = OFF.get().cloned().unwrap_or_else(|| Feature::ALL.iter().map(|f| (*f, "SixM's game checks didn't run".to_string())).collect());
        if [N_VI_GET_PED_VITAL, N_VI_GET_PED_VITAL_MAX, N_VI_SET_PED_VITAL].iter().any(|h| self.native(*h).is_none()) {
            off.insert(Feature::Armour, "VI_GET_PED_VITAL, VI_GET_PED_VITAL_MAX or VI_SET_PED_VITAL isn't in this game".into());
        } else if self.script.armour_wrong {
            off.insert(Feature::Armour, "what this game's armour commands read is no armour".into());
        }
        // SixM v0.4: all three, so what is turned off can always be given back.
        if [N_DISABLE_CONTROL_ACTION, N_ENABLE_CONTROL_ACTION, N_DISABLE_ALL_CONTROL_ACTIONS].iter().any(|h| self.native(*h).is_none()) {
            off.insert(Feature::Controls, "a control native isn't in this game".into());
        }
        if self.native(N_SET_ENTITY_VELOCITY).is_none() {
            off.insert(Feature::Velocity, "SET_ENTITY_VELOCITY isn't in this game".into());
        }
        if self.native(N_HAS_ENTITY_CLEAR_LOS_TO_ENTITY).is_none() {
            off.insert(Feature::Sight, "HAS_ENTITY_CLEAR_LOS_TO_ENTITY isn't in this game".into());
        }
        // SixM v0.2 (protocol 18).
        if self.native(N_ADD_EXPLOSION).is_none() {
            off.insert(Feature::Explosions, "ADD_EXPLOSION isn't in this game".into());
        }
        // Interiors, IPLs, doors, fires and particle effects.
        off.extend(self.map_fx_off());
        if self.script.models.as_ref().is_some_and(|m| m.kinds.is_empty()) {
            off.insert(Feature::Models, "the game's model list read empty".into());
            off.insert(Feature::Spawning, "the game's model list read empty".into());
        }
        // SixM v0.2 (protocol 13): each group needs its natives in this game.
        let missing = |w: &mut World, list: &[(u64, &str)]| list.iter().find(|(h, _)| w.native(*h).is_none()).map(|(_, n)| format!("{n} isn't in this game"));
        let anim = [(N_REQUEST_ANIM_DICT, "REQUEST_ANIM_DICT"), (N_HAS_ANIM_DICT_LOADED, "HAS_ANIM_DICT_LOADED"), (N_DOES_ANIM_DICT_EXIST, "DOES_ANIM_DICT_EXIST"), (N_PLAY_ENTITY_SCRIPTED_ANIM, "PLAY_ENTITY_SCRIPTED_ANIM"), (N_STOP_ANIM_TASK, "STOP_ANIM_TASK"), (N_CLEAR_PED_TASKS, "CLEAR_PED_TASKS"), (N_CLEAR_PED_TASKS_IMMEDIATELY, "CLEAR_PED_TASKS_IMMEDIATELY")];
        if let Some(why) = missing(self, &anim) {
            off.insert(Feature::Animations, why);
        }
        if let Some(why) = missing(self, &[(N_TASK_ENTER_VEHICLE, "TASK_ENTER_VEHICLE")]) {
            off.insert(Feature::EnterVehicle, why);
        }
        if let Some(why) = missing(self, &[(N_TASK_START_SCENARIO_IN_PLACE_HASH, "TASK_START_SCENARIO_IN_PLACE_HASH")]) {
            off.insert(Feature::ScenarioTasks, why);
        }
        if let Some(why) = missing(self, &[(N_ATTACH_ENTITY_TO_ENTITY, "ATTACH_ENTITY_TO_ENTITY"), (N_DETACH_ENTITY, "DETACH_ENTITY"), (N_GET_PED_BONE_INDEX, "GET_PED_BONE_INDEX")]) {
            off.insert(Feature::Attachments, why);
        }
        if let Some(why) = off.get(&Feature::Spawning).cloned() {
            off.insert(Feature::Objects, why);
        }
        // SixM v0.2 (protocol 11): boats, aircraft and trains need their natives in this game's table.
        off.extend(self.car_parts_off());
        for (f, why) in self.class_off() {
            if let Some(why) = why {
                off.insert(f, why);
            }
        }
        off
    }

    /// Once a world tick, with the local ped (0 if none).
    pub(super) fn script_tick(&mut self, local: usize) {
        // SAFETY: the game thread, inside the tick hook.
        unsafe {
            self.net_emptying_step();
            self.clothes_step(local);
        }
        let active = bridge::ACTIVE.load(Relaxed);
        if !active && !self.script.active {
            if let Ok(mut q) = bridge::OPS.lock() {
                q.clear();
            }
            return;
        }
        if !self.script.active {
            self.script.active = true;
            self.script_read_lists();
        } else if self.script.weapon_types.is_empty() && self.script.lists_read.is_some_and(|t| t.elapsed() >= Duration::from_secs(5)) {
            // Scripts start while the game loads: its weapons weren't there yet (seen in the game on 2026-12-27), and
            // without the list no weapon of the server's reaches the player.
            self.script.models = None;
            self.script_read_lists();
        }
        let ops = bridge::OPS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
        let off = self.script_off();
        for (seq, op) in ops {
            let group = op_group(&op);
            if let Some(why) = group.and_then(|f| off.get(&f)) {
                self.script.log.push(format!("scripts: {op:?} skipped: {why}"));
                if let Op::Dress(..) = op {
                    self.script.clothes.skipped(seq, why);
                }
            } else if let Op::Dress(e, items) = &op {
                // SAFETY: the game thread, inside the tick hook; its commands were checked, or the group would be off.
                unsafe { self.clothes_dress(local, seq, *e, items) };
            } else {
                // SAFETY: the game thread, inside the tick hook; every entity is checked live before use.
                if let Err(why) = unsafe { self.script_apply(local, op.clone()) } {
                    self.script.log.push(format!("scripts: {why}"));
                }
            }
            if group == Some(Feature::Weapons) || group == Some(Feature::Ammo) {
                self.script.arms = None;
            }
            // Its ammo starts over: a weapon taken and given again with less in it was not fired.
            if matches!(op, Op::GiveWeapon { ped: LOCAL_PED, .. } | Op::RemoveWeapon(LOCAL_PED, _) | Op::RemoveAllWeapons(LOCAL_PED)) {
                self.last_ammo = None;
            }
            self.script.applied = seq;
        }
        if !active {
            // What they asked for while stopping is done above, and not left for the next session's scripts.
            self.script_stop(local);
            return;
        }
        // SAFETY: as above.
        unsafe {
            self.script_arm_step(local);
            self.script_enter_step(local);
            self.net_step(local);
            self.script_hold_step(local);
            self.script_anim_step(local);
            if !off.contains_key(&Feature::Clothes) {
                self.clothes_look(local);
            }
        }
        self.script_controls_step(&off);
        self.script_blips_step(local);
        self.map_fx_look(local);
        self.script_sight_step(local);
        let snap = self.script_snapshot(local, off);
        if let Ok(mut s) = bridge::SNAPSHOT.lock() {
            *s = Some(Arc::new(snap));
        }
    }

    /// SixM v0.4: asks the game whether the player's ped sees the peds gamer tags are over.
    fn script_sight_step(&mut self, local: usize) {
        let wanted = bridge::SIGHT.lock().map(|s| s.clone()).unwrap_or_default();
        let now = Instant::now();
        let due = self.script.sight.due(&wanted, now);
        let Some(native) = self.native(N_HAS_ENTITY_CLEAR_LOS_TO_ENTITY).filter(|_| local != 0) else { return };
        for e in due {
            let Some((ptr, _)) = self.script_ent(local, e) else {
                self.script.sight.unknown(e, now);
                continue;
            };
            // SAFETY: the game thread, inside the tick hook; both are live entities of this frame. The command reads them
            // and keeps nothing.
            let seen = unsafe {
                let (me, it) = (Handle(engine::script_handle(local)), Handle(engine::script_handle(ptr)));
                cmd::invoke(native, Args::new().handle(me).handle(it).bool(false).bool(false), 1).bool()
            };
            self.script.sight.answer(e, seen, now);
        }
    }

    /// SixM v0.4: turns off, for this frame, the controls scripts turned off in their last tick. The game's own turn
    /// lasts one frame, so a control comes back by leaving it out; what was off a frame ago is also enabled once, in
    /// case this build keeps it.
    fn script_controls_step(&mut self, off: &BTreeMap<Feature, String>) {
        let want = if off.contains_key(&Feature::Controls) { None } else { bridge::blocked(Instant::now()) }.unwrap_or_default();
        self.script_block(want);
    }

    fn script_block(&mut self, want: BlockedControls) {
        let was = std::mem::take(&mut self.script.blocked);
        if want == BlockedControls::default() && was == want {
            return;
        }
        let natives = [N_DISABLE_ALL_CONTROL_ACTIONS, N_DISABLE_CONTROL_ACTION, N_ENABLE_CONTROL_ACTION].map(|h| self.native(h));
        let [Some(all), Some(disable), Some(enable)] = natives else { return };
        // SAFETY: the game thread, inside the tick hook. The commands take a group (0 to 2, `controls::group`), an action
        // hash, which the game looks up in its own table (one it doesn't have does nothing), and a flag. They return
        // nothing and keep no pointer.
        unsafe {
            for (g, a, _) in was.off.iter().filter(|(g, a, _)| !want.off.iter().any(|(wg, wa, _)| (wg, wa) == (g, a))) {
                cmd::invoke(enable, Args::new().i32(*g).u32(*a).bool(true), 0);
            }
            for g in &want.all {
                cmd::invoke(all, Args::new().i32(*g), 0);
            }
            for (g, a) in &want.on {
                cmd::invoke(enable, Args::new().i32(*g).u32(*a).bool(true), 0);
            }
            for (g, a, related) in &want.off {
                cmd::invoke(disable, Args::new().i32(*g).u32(*a).bool(*related), 0);
            }
        }
        self.script.blocked = want;
    }

    /// Reads the model, weapon and weather lists once (a few ms, the first time scripts run).
    fn script_read_lists(&mut self) {
        self.script.lists_read = Some(Instant::now());
        if self.script.models.is_none() {
            let mut index = ModelIndex::default();
            for (hash, kind) in engine::all_models() {
                match kind {
                    g::archetype::TYPE_PED => index.insert(hash, EntityKind::Ped),
                    g::archetype::TYPE_VEHICLE => index.insert(hash, EntityKind::Vehicle),
                    TYPE_OBJECT => index.insert(hash, EntityKind::Object), // SixM v0.2: props (CreateObject)
                    _ => {}
                }
            }
            for m in engine::vehicle_models() {
                let name = engine::text(m.name_label).unwrap_or_default();
                let make = engine::text(m.make_label).unwrap_or_default();
                if !name.is_empty() {
                    index.names.entry(name.to_lowercase()).or_insert(m.hash);
                    if !make.is_empty() {
                        index.names.entry(format!("{make} {name}").to_lowercase()).or_insert(m.hash);
                    }
                }
                index.insert(m.hash, EntityKind::Vehicle);
            }
            self.script.log.push(format!("scripts: game lists read: {} models, {} vehicle names", index.kinds.len(), index.names.len()));
            self.script.models = Some(Arc::new(index));
        }
        if self.script.weapon_types.is_empty() {
            let items = engine::weapon_items();
            // GTA VI's weapons keep few of GTA V's names, so a server's owner needs the list.
            let named: Vec<String> = items.iter().map(|w| format!("{:#010x} {}", w.hash, engine::text(w.name_label).unwrap_or_default())).collect();
            for some in named.chunks(20) {
                self.script.log.push(format!("scripts: the game's weapons: {}", some.join(", ")));
            }
            self.script.weapon_types = Arc::new(items.into_iter().map(|w| w.hash).collect());
        }
        if self.script.weather_types.is_empty() && OFF.get().is_some_and(|o| !o.contains_key(&Feature::Weather)) {
            self.script.weather_types = Arc::new(engine::weather_types().into_iter().collect());
        }
    }

    /// Scripts stopped (session over, or no resources): their entities go, model requests and holds are let go.
    fn script_stop(&mut self, local: usize) {
        // SAFETY: the game thread, inside the tick hook.
        unsafe { self.clothes_stop(local) };
        let ents: Vec<Entity> = self.script.ents.keys().copied().collect();
        for e in ents {
            // SAFETY: game thread; the delete checks the entity is live.
            let _ = unsafe { self.script_delete(e) };
        }
        for (_, word) in std::mem::take(&mut self.script.requests) {
            if word != 0 {
                engine::release_model_request(word);
            }
        }
        for (_, b) in std::mem::take(&mut self.script.blips) {
            if b.game != 0 {
                ui::remove_blip(b.game);
            }
        }
        if let Some(id) = self.script.subtitle.take() {
            ui::remove_subtitle(id);
        }
        if let Ok(mut d) = bridge::DRAWS.lock() {
            d.clear();
        }
        if let Ok(mut s) = bridge::SIGHT.lock() {
            s.clear();
        }
        if let Ok(mut b) = bridge::BLOCKED.lock() {
            *b = None;
        }
        self.script_block(BlockedControls::default());
        bridge::CLOCK_HELD.store(false, Relaxed);
        if let Ok(mut want) = bridge::WEATHER_WANT.lock() {
            *want = None;
        }
        if bridge::WEATHER_HELD.swap(false, Relaxed) {
            engine::clear_weather();
        }
        if let Ok(mut h) = bridge::HELP.lock() {
            *h = None;
        }
        self.script.arms = None;
        self.script.armour_wrong = false; // the next session judges afresh
        self.script.armour_bad = Default::default();
        self.script.arming.clear();
        self.script.entering.clear();
        self.script.frozen.clear();
        self.script.borrowed.clear();
        for d in std::mem::take(&mut self.script.dicts_wanted) {
            if let Some(n) = self.native(N_REMOVE_ANIM_DICT) {
                // SAFETY: the game thread; a dictionary this game asked for, by its hash.
                unsafe { cmd::invoke(n, Args::new().u32(joaat(&d)), 0) };
            }
        }
        self.script.dicts_loaded.clear();
        self.script.dicts_unknown.clear();
        self.script.dicts_leaving.clear();
        self.script.anims_waiting.clear();
        self.script.playing.clear();
        // SAFETY: the game thread, inside the tick hook.
        unsafe { self.map_fx_script_stop() };
        self.script.active = false;
        if let Ok(mut s) = bridge::SNAPSHOT.lock() {
            *s = None;
        }
    }

    unsafe fn script_delete(&mut self, e: Entity) -> Result<(), String> {
        let local = engine::local_ped();
        let live = self.script_ent(local, e);
        let Some(x) = self.script.ents.remove(&e) else { return Err(format!("delete {e}: not a script entity")) };
        self.script.net.forget(e);
        self.script.frozen.remove(&e);
        let Some((ptr, kind)) = live else { return Ok(()) };
        self.script.playing.remove(&e);
        match kind {
            EntityKind::Ped => engine::delete_ped(ptr),
            EntityKind::Object => engine::delete_object(ptr),
            EntityKind::Vehicle => self.net_delete_vehicle(x),
        }
        Ok(())
    }

    unsafe fn script_apply(&mut self, local: usize, op: Op) -> Result<(), String> {
        let ent = |w: &World, e: Entity| w.script_ent(local, e).ok_or_else(|| format!("{op:?}: no entity {e}"));
        match &op {
            Op::Vehicle(e, c) => {
                let (ptr, kind) = ent(self, *e)?;
                if kind != EntityKind::Vehicle {
                    return Err(format!("{op:?}: {e} is not a vehicle"));
                }
                // A copy of another player's vehicle follows what they send.
                if self.cars.values().any(|c| c.ptr == ptr) {
                    return Err(format!("{op:?}: another player drives {e}"));
                }
                self.class_control(ptr, *c)?;
            }
            Op::Networked(e) => self.net_mark(*e),
            Op::WatchOutfit(e) => self.script.clothes.watch(*e),
            Op::Dress(..) => {} // script_tick
            Op::Place(e, m) => {
                let (ptr, kind) = ent(self, *e)?;
                if let Some(held) = self.script.frozen.get_mut(e) {
                    *held = Vec3::new(m.pos[0] as f32, m.pos[1] as f32, m.pos[2] as f32);
                }
                self.net_put(*e, ptr, kind, m);
            }
            Op::GetOut(p, v) => {
                let ((ped, _), (veh, _)) = (ent(self, *p)?, ent(self, *v)?);
                if engine::ped_vehicle(ped) == Some(veh) {
                    leave_vehicle(ped, veh, true);
                }
            }
            // SixM v0.2 (protocol 38). A network vehicle someone else drives too: that is how its damage shows here.
            Op::Car(e, edit) => match ent(self, *e)? {
                (ptr, EntityKind::Vehicle) => self.car_edit(ptr, edit.clone()),
                _ => return Err(format!("{op:?}: {e} is not a vehicle")),
            },
            Op::PartSlots(e) => {
                if let (ptr, EntityKind::Vehicle) = ent(self, *e)? {
                    self.car_want_slots(ptr);
                }
            }
            Op::VehicleState(e, class, ext) => self.net_vehicle_state(*e, *class, *ext),
            Op::Velocity(v) => {
                let (ptr, _) = ent(self, LOCAL_PED)?;
                let n = self.native(N_SET_ENTITY_VELOCITY).ok_or("SET_ENTITY_VELOCITY missing")?;
                // In a vehicle the vehicle carries the player.
                let ptr = engine::ped_vehicle(ptr).unwrap_or(ptr);
                let v = Vec3::new(v[0] as f32, v[1] as f32, v[2] as f32);
                cmd::invoke(n, Args::new().handle(Handle(engine::script_handle(ptr))).vec3(v), 0);
            }
            Op::LeaveVehicle(flags) => {
                let (ptr, _) = ent(self, LOCAL_PED)?;
                if let Some(car) = engine::ped_vehicle(ptr) {
                    leave_vehicle_with(ptr, car, *flags);
                }
            }
            Op::Freeze(e, on) => {
                let (ptr, _) = ent(self, *e)?;
                if *on {
                    let at = engine::position(ptr);
                    self.script.frozen.insert(*e, at);
                } else {
                    self.script.frozen.remove(e);
                }
            }
            Op::SetCoords(e, p) => {
                let (ptr, kind) = ent(self, *e)?;
                let at = Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32);
                if let Some(held) = self.script.frozen.get_mut(e) {
                    *held = at;
                }
                if kind == EntityKind::Ped {
                    engine::set_ped_position(ptr, at, true);
                } else {
                    engine::set_entity_position(ptr, at, true);
                    if kind == EntityKind::Vehicle {
                        wake_physics(ptr);
                    }
                }
            }
            Op::SetHeading(e, deg) => {
                let (ptr, kind) = ent(self, *e)?;
                let rad = (*deg as f32).to_radians();
                if kind == EntityKind::Ped {
                    engine::set_ped_heading(ptr, rad);
                    // A standing ped turns back to the way it wanted to face (seen in the game on 2026-12-27).
                    if let Some(n) = self.native(N_SET_PED_DESIRED_HEADING) {
                        cmd::invoke(n, Args::new().handle(Handle(engine::script_handle(ptr))).f32(rad), 0);
                    }
                } else {
                    engine::set_entity_heading(ptr, rad);
                }
            }
            Op::SetHealth(e, h) => {
                let (ptr, kind) = ent(self, *e)?;
                if *h <= 0 && kind == EntityKind::Ped {
                    // The command below only writes the number, which kills nobody: this is the game's own death.
                    set_health(ptr, 0.0);
                    return Ok(());
                }
                // (entity, health, source, flag, as_damage): written directly, no damage event.
                cmd::call(&g::SET_ENTITY_HEALTH, Args::new().handle(Handle(engine::script_handle(ptr))).i32(*h).handle(Handle([0, 0])).bool(false).bool(false), 0);
            }
            Op::Explosion(e) => {
                let at = Vec3::new(e.pos[0] as f32, e.pos[1] as f32, e.pos[2] as f32);
                let owner = e.owner.and_then(|o| ent(self, o).ok()).map(|(ptr, _)| ptr);
                // Neither native takes GTA V's "no damage": whoever is near is kept from it instead (boom_game.rs).
                let Some(scale) = self.boom_making(at, e) else { return Ok(()) };
                match (owner, self.native(N_ADD_OWNED_EXPLOSION)) {
                    (Some(ptr), Some(n)) if !e.no_damage => {
                        cmd::invoke(n, Args::new().handle(Handle(engine::script_handle(ptr))).vec3(at).i32(i32::from(e.kind)).f32(scale).bool(e.audible).bool(e.invisible).f32(e.shake), 0);
                    }
                    _ => {
                        let n = self.native(N_ADD_EXPLOSION).ok_or("ADD_EXPLOSION missing")?;
                        cmd::invoke(n, Args::new().vec3(at).i32(i32::from(e.kind)).f32(scale).bool(e.audible).bool(e.invisible).f32(e.shake), 0);
                    }
                }
            }
            Op::Fire(..) | Op::FireOut(..) | Op::StopFireInRange(..) | Op::PtfxAsset(..) | Op::Ptfx(..) | Op::PtfxStop(..) => self.map_fx_op(&op)?,
            Op::Ipl(..) | Op::WatchIpl(..) | Op::WatchInterior(..) | Op::EntitySet(..) | Op::WatchEntitySet(..) => self.map_fx_op(&op)?,
            Op::AddDoor(..) | Op::DoorState(..) | Op::DoorRatio(..) | Op::RemoveDoor(..) => self.map_fx_op(&op)?,
            Op::SetArmour(e, a) => {
                let (ptr, _) = ent(self, *e)?;
                if self.armour_of(ptr, false).is_none() {
                    return Err(format!("armour of {e}: the game's reading is no armour now"));
                }
                let n = self.native(N_VI_SET_PED_VITAL).ok_or("VI_SET_PED_VITAL missing")?;
                cmd::invoke(n, Args::new().handle(Handle(engine::script_handle(ptr))).f32((*a).max(0) as f32).i32(ARMOUR_SLOT), 0);
            }
            Op::SetAmmo(e, w, rounds) => {
                let (ptr, _) = ent(self, *e)?;
                self.set_ammo(ptr, *w, (*rounds).max(0))?;
            }
            Op::Revive => {
                if local == 0 {
                    return Err("revive: no local player".into());
                }
                if engine::death_state(local) < g::death_state::DYING {
                    if engine::health_and_max(local).0 <= 0.0 {
                        engine::heal(local); // down with no health left, but not dying: the menu's heal gets it up
                    }
                    return Ok(());
                }
                cmd::call(&g::RESURRECT_PED, Args::new().handle(Handle(engine::script_handle(local))), 0);
            }
            Op::GiveWeapon { ped, weapon, ammo, equip } => {
                let (ptr, _) = ent(self, *ped)?;
                let inv = engine::inventory(ptr);
                if inv == 0 || !engine::weapon_exists(*weapon) {
                    return Err(format!("give {weapon:08x}: no inventory or no such weapon"));
                }
                if engine::find_item(inv, *weapon) == 0 && !engine::add_weapon_item(inv, *weapon, (*ammo).max(0) as u32) {
                    return Err(format!("give {weapon:08x}: the inventory refused it"));
                }
                if *equip {
                    self.script.arming.retain(|(p, _, _)| p != ped);
                    self.script.arming.push((*ped, *weapon, Instant::now()));
                }
            }
            Op::RemoveWeapon(e, w) => {
                let (ptr, _) = ent(self, *e)?;
                if !take_weapon(engine::inventory(ptr), *w) {
                    return Err(format!("remove {w:08x}: the inventory refused it"));
                }
            }
            Op::RemoveAllWeapons(e) => {
                let (ptr, _) = ent(self, *e)?;
                let inv = engine::inventory(ptr);
                if inv != 0 {
                    for h in engine::item_hashes(inv).into_iter().filter(|h| self.script.weapon_types.contains(h)) {
                        if h != WEAPON_UNARMED && !take_weapon(inv, h) {
                            return Err(format!("remove {h:08x}: the inventory refused it"));
                        }
                    }
                }
            }
            Op::SelectWeapon(e, w) => {
                let (ptr, _) = ent(self, *e)?;
                let w = if *w == 0 { WEAPON_UNARMED } else { *w };
                // (ped, weapon, flag, hand slot, instant, force, mode): a normal draw into the right hand.
                cmd::call(&g::SET_CURRENT_PED_WEAPON, Args::new().handle(Handle(engine::script_handle(ptr))).u32(w).bool(false).i32(0).bool(false).bool(true).i32(0), 0);
            }
            Op::RequestModel(h) => {
                let info = engine::lookup_model(*h).ok_or_else(|| format!("request {h:#x}: no such model"))?;
                if !self.script.requests.contains_key(h) {
                    self.script.requests.insert(*h, engine::request_model(info.id));
                }
            }
            Op::ReleaseModel(h) => {
                if let Some(word) = self.script.requests.remove(h).filter(|w| *w != 0) {
                    engine::release_model_request(word);
                }
            }
            Op::Create { handle, kind, model, pos, heading } => {
                let info = engine::lookup_model(*model).ok_or_else(|| format!("create {model:#x}: no such model"))?;
                if !engine::model_loaded(info.id) {
                    return Err(format!("create {model:#x}: not loaded"));
                }
                let at = Vec3::new(pos[0] as f32, pos[1] as f32, pos[2] as f32);
                let rad = (*heading as f32).to_radians();
                match kind {
                    EntityKind::Ped if info.kind == g::archetype::TYPE_PED => {
                        let ptr = engine::create_ped(info.id, at, rad);
                        let slot = engine::Pool::Peds.slot_of(ptr).filter(|_| ptr != 0 && ptr != local);
                        if slot.is_none() {
                            return Err(format!("create ped {model:#x}: the game refused it"));
                        }
                        self.script.ents.insert(*handle, Ent { ptr, slot, kind: EntityKind::Ped });
                        self.clothes_fresh(ptr); // SixM v0.4: made without clothes
                    }
                    EntityKind::Vehicle if info.kind == g::archetype::TYPE_VEHICLE => {
                        if !veh_room() {
                            return Err(format!("create vehicle {model:#x}: the game is busy making vehicles"));
                        }
                        let (ptr, params) = engine::create_vehicle(info.id, at, rad).ok_or_else(|| format!("create vehicle {model:#x}: the game refused it"))?;
                        let awake = engine::add_entity_to_world_and_wake(ptr);
                        let slot = engine::Pool::Vehicles.slot_of(ptr);
                        self.test_cars.push(Car { slot, settled: None, finished: false, ptr, model: *model as u32, params, born: Instant::now(), awake, seated: false, adopted: false, started: false, last_heading: None });
                        self.script.ents.insert(*handle, Ent { ptr, slot, kind: EntityKind::Vehicle });
                    }
                    // SixM v0.2: a prop.
                    EntityKind::Object if info.kind != g::archetype::TYPE_PED && info.kind != g::archetype::TYPE_VEHICLE => {
                        let ptr = engine::create_object(*model, at, rad);
                        let slot = engine::Pool::Objects.slot_of(ptr).filter(|_| ptr != 0);
                        if slot.is_none() {
                            return Err(format!("create object {model:#x}: the game refused it"));
                        }
                        self.script.ents.insert(*handle, Ent { ptr, slot, kind: EntityKind::Object });
                    }
                    _ => return Err(format!("create {model:#x}: not a {kind:?} model")),
                }
            }
            Op::Delete(e) => self.script_delete(*e)?,
            // SixM v0.2 (protocol 13): animations, scenarios and attachments.
            Op::RequestAnimDict(d) => {
                self.script.dicts_leaving.remove(d);
                if !self.script.dicts_wanted.contains(d) && !self.script.dicts_unknown.contains(d) {
                    let there = self.native(N_DOES_ANIM_DICT_EXIST).ok_or("DOES_ANIM_DICT_EXIST missing")?;
                    let n = self.native(N_REQUEST_ANIM_DICT).ok_or("REQUEST_ANIM_DICT missing")?;
                    let hash = joaat(d);
                    // GTA V's dictionaries aren't in this game. One it doesn't have is never asked for, and said once.
                    if !cmd::invoke(there, Args::new().u32(hash), 1).bool() {
                        if self.script.dicts_unknown.len() >= MAX_UNKNOWN_DICTS {
                            self.script.dicts_unknown.clear();
                        }
                        self.script.dicts_unknown.insert(d.clone());
                        return Err(format!("this game has no animation dictionary {d}"));
                    }
                    cmd::invoke(n, Args::new().u32(hash), 0);
                    self.script.dicts_wanted.insert(d.clone());
                }
            }
            // One a clip still waits for goes once the clip plays: scripts often give it back right after `TaskPlayAnim`.
            Op::RemoveAnimDict(d) if self.script.anims_waiting.iter().any(|(_, a, _)| &a.dict == d) => {
                self.script.dicts_leaving.insert(d.clone());
            }
            Op::RemoveAnimDict(d) => {
                if self.script.dicts_wanted.remove(d) {
                    self.script.dicts_loaded.remove(d);
                    let n = self.native(N_REMOVE_ANIM_DICT).ok_or("REMOVE_ANIM_DICT missing")?;
                    cmd::invoke(n, Args::new().u32(joaat(d)), 0);
                }
            }
            Op::PlayAnim(e, a) => {
                ent(self, *e)?;
                // Played once its dictionary is in (other players' animations arrive unrequested).
                if !self.script.dicts_wanted.contains(&a.dict) {
                    self.script_apply(local, Op::RequestAnimDict(a.dict.clone()))?;
                    if !self.script.dicts_wanted.contains(&a.dict) {
                        return Ok(()); // not in this game: said already
                    }
                }
                self.script.anims_waiting.retain(|(w, p, _)| !(w == e && p.dict == a.dict && p.name == a.name));
                self.script.anims_waiting.push((*e, a.clone(), Instant::now()));
            }
            Op::StopAnim { ped, dict, name, blend_out } => {
                self.script.anims_waiting.retain(|(w, p, _)| !(w == ped && &p.dict == dict && &p.name == name));
                if let Some(l) = self.script.playing.get_mut(ped) {
                    l.retain(|p| !(&p.dict == dict && &p.name == name));
                }
                let (ptr, _) = ent(self, *ped)?;
                let n = self.native(N_STOP_ANIM_TASK).ok_or("STOP_ANIM_TASK missing")?;
                cmd::invoke(n, Args::new().handle(Handle(engine::script_handle(ptr))).u32(joaat(dict)).u32(joaat(name)).f32(anim_clip::blend_seconds(*blend_out)), 0);
            }
            Op::ClearTasks(e, how) => {
                let (ptr, _) = ent(self, *e)?;
                if *how == 2 {
                    // ClearPedSecondaryTask: SHVI doesn't name it; stop the upper-body clips SixM played.
                    let upper: Vec<AnimPlay> = self.script.playing.get(e).map(|l| l.iter().filter(|p| p.flags & 16 != 0).cloned().collect()).unwrap_or_default();
                    for p in upper {
                        self.script_apply(local, Op::StopAnim { ped: *e, dict: p.dict, name: p.name, blend_out: p.blend_out })?;
                    }
                } else {
                    self.script.anims_waiting.retain(|(w, ..)| w != e);
                    self.script.playing.remove(e);
                    let n = self.native(if *how == 1 { N_CLEAR_PED_TASKS_IMMEDIATELY } else { N_CLEAR_PED_TASKS }).ok_or("CLEAR_PED_TASKS missing")?;
                    // The first flag as ViceHook ends a clip with it.
                    cmd::invoke(n, Args::new().handle(Handle(engine::script_handle(ptr))).bool(*how == 0).bool(false), 0);
                }
            }
            Op::Scenario(e, sc) => {
                let (ptr, _) = ent(self, *e)?;
                if let Some((at, heading)) = sc.at {
                    // TASK_START_SCENARIO_AT_POSITION isn't named for GTA VI: the ped is placed there first.
                    engine::set_ped_position(ptr, Vec3::new(at[0], at[1], at[2]), true);
                    engine::set_ped_heading(ptr, heading.to_radians());
                }
                self.script.playing.remove(e);
                // A clip is a task of its own and would go on over the scenario, or start in the middle of it.
                self.script.anims_waiting.retain(|(w, ..)| w != e);
                if let Some(n) = self.native(N_CLEAR_PED_TASKS) {
                    cmd::invoke(n, Args::new().handle(Handle(engine::script_handle(ptr))).bool(true).bool(false), 0);
                }
                if ptr == local {
                    self.stance.sit.script_started(); // relayed as the script's scenario already
                }
                let n = self.native(N_TASK_START_SCENARIO_IN_PLACE_HASH).ok_or("TASK_START_SCENARIO_IN_PLACE_HASH missing")?;
                // Until stopped, and facing as the ped does, as dedicated.rs starts the scenarios of NPCs.
                cmd::invoke(n, Args::new().handle(Handle(engine::script_handle(ptr))).u32(joaat(&sc.name)).i32(-1).bool(sc.play_enter).u32(0).f32(-1.0).bool(false), 0);
            }
            Op::Attach(e, a) => {
                let (ptr, _) = ent(self, *e)?;
                let (to, to_kind) = ent(self, a.to)?;
                let bone = if a.bone >= BONE_TAG {
                    match to_kind {
                        EntityKind::Ped => {
                            let n = self.native(N_GET_PED_BONE_INDEX).ok_or("GET_PED_BONE_INDEX missing")?;
                            cmd::invoke(n, Args::new().handle(Handle(engine::script_handle(to))).i32(a.bone - BONE_TAG), 1).i32()
                        }
                        _ => 0,
                    }
                } else {
                    a.bone.max(0)
                };
                let f = |bit: u8| a.flags & bit != 0;
                let n = self.native(N_ATTACH_ENTITY_TO_ENTITY).ok_or("ATTACH_ENTITY_TO_ENTITY missing")?;
                cmd::invoke(
                    n,
                    Args::new()
                        .handle(Handle(engine::script_handle(ptr)))
                        .handle(Handle(engine::script_handle(to)))
                        .i32(bone)
                        .vec3(Vec3::new(a.offset[0], a.offset[1], a.offset[2]))
                        .vec3(Vec3::new(a.rot[0].to_radians(), a.rot[1].to_radians(), a.rot[2].to_radians()))
                        .bool(false)
                        .bool(f(1))
                        .bool(f(2))
                        .bool(f(4))
                        .i32(2), // rotation order; GTA V's "fixed rotation" has no argument here
                    0,
                );
            }
            Op::Detach(e, flags) => {
                let (ptr, _) = ent(self, *e)?;
                let n = self.native(N_DETACH_ENTITY).ok_or("DETACH_ENTITY missing")?;
                cmd::invoke(n, Args::new().handle(Handle(engine::script_handle(ptr))).bool(flags & 1 != 0).bool(flags & 2 != 0), 0);
            }
            Op::EnterVehicle { ped, vehicle, seat, warp } => {
                self.script.entering.retain(|(p, ..)| p != ped);
                self.script.entering.push((*ped, *vehicle, *seat, *warp, Instant::now()));
            }
            Op::SetClock([h, m, s]) => {
                bridge::CLOCK_HELD.store(true, Relaxed);
                cmd::call(&g::SET_CLOCK_TIME, Args::new().i32(i32::from(*h)).i32(i32::from(*m)).i32(i32::from(*s)).bool(false), 0);
                self.script.sky = None;
            }
            Op::ReleaseClock => bridge::CLOCK_HELD.store(false, Relaxed),
            Op::SetWeather(w, secs) => {
                if engine::weather_index(*w).is_none() {
                    return Err(format!("weather {w:08x}: no such weather type"));
                }
                bridge::WEATHER_HELD.store(true, Relaxed);
                let secs = if secs.is_finite() { secs.clamp(0.0, 3600.0) } else { 0.0 };
                if let Ok(mut want) = bridge::WEATHER_WANT.lock() {
                    *want = Some((*w, Instant::now() + Duration::from_secs_f32(secs)));
                }
                if secs > 0.0 {
                    // (weather, now, hold, blend, seconds, false, false)
                    cmd::call(&g::SET_WEATHER_TYPE, Args::new().u32(*w).bool(false).bool(true).bool(true).f32(secs).bool(false).bool(false), 0);
                } else {
                    // Seen in the game on 2026-12-27: `SET_WEATHER_TYPE` with its hold flag didn't keep the weather.
                    engine::set_weather(*w);
                }
                self.script.sky = None;
            }
            Op::ReleaseWeather => {
                if let Ok(mut want) = bridge::WEATHER_WANT.lock() {
                    *want = None;
                }
                if bridge::WEATHER_HELD.swap(false, Relaxed) {
                    engine::clear_weather();
                }
            }
            Op::Notify(text) => announce(std::iter::once(text.replace('\n', " "))),
            Op::Help(text, ms) => {
                if let Ok(mut h) = bridge::HELP.lock() {
                    *h = Some((text.clone(), Instant::now() + bridge::help_duration(*ms)));
                }
            }
            Op::Subtitle(text, ms) => {
                if SUBTITLES_OK.load(Relaxed) {
                    if let Some(id) = self.script.subtitle.take() {
                        ui::remove_subtitle(id);
                    }
                    if !text.is_empty() && *ms > 0 {
                        self.script.subtitle = ui::show_subtitle(text, *ms as u32);
                        if self.script.subtitle.is_none() {
                            return Err("subtitle: the game's subtitle line isn't up".into());
                        }
                    }
                } else if let Ok(mut h) = bridge::HELP.lock() {
                    *h = (!text.is_empty()).then(|| (text.clone(), Instant::now() + bridge::help_duration((*ms).max(1))));
                }
            }
            Op::SetBlip(id, info) => {
                let at = self.blip_at(local, &info.at).ok_or_else(|| format!("blip {id}: its entity is gone"))?;
                let old = self.script.blips.remove(id);
                let b = self.blip_show(old, info.clone(), at).map_err(|why| format!("blip {id}: {why}"))?;
                self.script.blips.insert(*id, b);
            }
            Op::RemoveBlip(id) => {
                if let Some(b) = self.script.blips.remove(id) {
                    if b.game != 0 {
                        ui::remove_blip(b.game);
                    }
                }
            }
        }
        Ok(())
    }

    /// The armour of a ped and its maximum; `None` if this game's can't be read (now). `judge` counts bad readings, and
    /// turns armour off for the session after enough of them: once a tick, for the living local player.
    ///
    /// # Safety
    /// `ped` must be a live ped; the game thread, inside the tick hook.
    unsafe fn armour_of(&mut self, ped: usize, judge: bool) -> Option<(f32, f32)> {
        if self.script.armour_wrong {
            return None;
        }
        let (get, max) = (self.native(N_VI_GET_PED_VITAL)?, self.native(N_VI_GET_PED_VITAL_MAX)?);
        let read = |n: usize| cmd::invoke(n, Args::new().handle(Handle(engine::script_handle(ped))).i32(ARMOUR_SLOT), 1).f32();
        let value = read(get);
        let r = armour_reading(value, read(max), engine::health_and_max(ped));
        if judge {
            let bad = &mut self.script.armour_bad;
            match r {
                Armour::Is(..) => *bad = (0, 0, f32::NAN),
                Armour::No => bad.0 += 1,
                Armour::Health if bad.2 != value => *bad = (bad.0, bad.1 + 1, value),
                Armour::Health | Armour::Absent => {}
            }
            self.script.armour_wrong = bad.0 >= ARMOUR_BAD_FRAMES || bad.1 >= ARMOUR_BAD_HEALTHS;
        }
        match r {
            Armour::Is(a, m) => Some((a, m)),
            _ => None,
        }
    }

    /// The ammo type of a weapon `ped` has; `None` if it uses none.
    ///
    /// # Safety
    /// As [`World::set_ammo`].
    unsafe fn ammo_type(&self, ped: usize, weapon: u32) -> Option<u32> {
        let inv = engine::inventory(ped);
        let item = if inv == 0 { 0 } else { engine::find_item(inv, weapon) };
        if item == 0 {
            return None;
        }
        // The command takes the item's 16-byte key by pointer, as in `ammo_of`; it outlives the call.
        let k0 = engine::rd::<u64>(item + viper_rt::layout::game::inventory::ITEM_KEY);
        let k1 = engine::rd::<u64>(item + viper_rt::layout::game::inventory::ITEM_KEY + 8);
        let key = [(k0 >> 32) as u32, k0 as u32, (k1 >> 32) as u32, k1 as u32];
        let ty = cmd::call(&g::GET_PED_AMMO_TYPE_FROM_WEAPON, Args::new().handle(Handle(engine::script_handle(ped))).ptr(key.as_ptr()), 1).u32();
        (ty != 0).then_some(ty)
    }

    /// Sets the rounds a ped carries for `weapon`: the game keeps them by ammo type, so weapons of one type share them.
    ///
    /// # Safety
    /// `ped` must be a live ped; the game thread, inside the tick hook; the `Ammo` group checked in [`validate`].
    unsafe fn set_ammo(&mut self, ped: usize, weapon: u32, rounds: i32) -> Result<(), String> {
        let have = ammo_of(ped, weapon).ok_or_else(|| format!("ammo of {weapon:08x}: the ped doesn't have it"))?;
        let inv = engine::inventory(ped); // `ammo_of` found it just now
        let h = Handle(engine::script_handle(ped));
        let Some(ty) = self.ammo_type(ped, weapon) else { return Ok(()) }; // it uses none
        if rounds > have {
            let more = (rounds - have) as u32;
            if !engine::add_items(inv, ty, more, viper_rt::layout::game::inventory::REASON_PICKUP) {
                return Err(format!("ammo of {weapon:08x}: the inventory refused it"));
            }
        } else if rounds < have {
            // Not shots, if it is the ammo of the weapon in hand (weapons of one type share it).
            if let Some((_, seen)) = self.last_ammo.filter(|(w, _)| ped == engine::local_ped() && (*w == weapon || self.ammo_type(ped, *w) == Some(ty))) {
                // On top of a cut the game shows already but the shots' count hasn't seen.
                let before = if seen == have { 0 } else { self.ammo_cut.0 };
                self.ammo_cut = (before + have - rounds, Some(Instant::now()));
            }
            // (ped, ammo type, count, reason): only these reasons may lower it.
            cmd::call(&g::SET_PED_AMMO_BY_TYPE, Args::new().handle(h).u32(ty).i32(rounds).u32(g::AMMO_SET_REASONS[0]), 0);
        }
        Ok(())
    }

    /// The local player's body for the server's health and weapons (`crates/sixm-lua-client/src/fighter.rs`).
    fn script_body(&mut self, local: usize, armour_on: bool) -> Option<LocalBody> {
        if local == 0 {
            return None;
        }
        // SAFETY: the live local ped (checked by the world tick), on the game thread; the commands of `ammo_of` are
        // checked in `install`, the armour ones judged by `armour_of`.
        unsafe {
            let (health, max_health) = engine::health_and_max(local);
            let dead = engine::death_state(local) >= g::death_state::DYING || health <= 0.0;
            let held = held_item(local);
            let held = if held == WEAPON_UNARMED || held == NO_WEAPON { 0 } else { held };
            let inv = engine::inventory(local);
            if self.script.arms.as_ref().is_some_and(|(t, _)| t.elapsed() >= ARMS_EVERY) {
                self.script.arms = None;
            }
            // An unread weapon list would name everything the player carries a weapon.
            if inv != 0 && self.script.arms.is_none() && !self.script.weapon_types.is_empty() {
                let types = self.script.weapon_types.clone();
                let arms = engine::item_hashes(inv)
                    .into_iter()
                    .filter(|h| *h != WEAPON_UNARMED && types.contains(h))
                    .map(|h| (h, ammo_of(local, h).unwrap_or(0).clamp(0, i32::from(u16::MAX)) as u16))
                    .collect();
                self.script.arms = Some((Instant::now(), arms));
            }
            // The weapon that shoots is read every frame: its shots are told from the server's changes by when they were.
            if let (Some((_, arms)), true) = (&mut self.script.arms, inv != 0) {
                if let (Some(n), Some(now)) = (arms.get_mut(&held), ammo_of(local, held)) {
                    *n = now.clamp(0, i32::from(u16::MAX)) as u16;
                }
            }
            Some(LocalBody {
                health,
                max_health,
                armour: if armour_on { self.armour_of(local, !dead) } else { None },
                dead,
                held,
                weapons: self.script.arms.as_ref().filter(|_| inv != 0).map(|(_, a)| a.clone()),
                seen: self.script.applied,
            })
        }
    }

    /// Where a script blip goes now.
    fn blip_at(&mut self, local: usize, at: &BlipAt) -> Option<Vec3> {
        match *at {
            BlipAt::Coord(p) | BlipAt::Radius(p, _) => Some(Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32)),
            BlipAt::Entity(e) => {
                let (ptr, _) = self.script_ent(local, e)?;
                // SAFETY: a live entity (checked by script_ent), on the game thread.
                Some(unsafe { engine::position(ptr) })
            }
        }
    }

    /// Puts a script blip on the game's map as `info` asks, changing `old` in place where the game allows.
    fn blip_show(&mut self, old: Option<SBlip>, info: BlipInfo, at: Vec3) -> Result<SBlip, String> {
        if ui::blip_mgr() == 0 {
            if let Some(o) = &old {
                if o.game != 0 {
                    ui::remove_blip(o.game);
                }
            }
            // Loading: kept and put on the map once it's up.
            return Ok(SBlip { game: 0, info, at, ty: 0, styles: Vec::new() });
        }
        let types = self.script.blip_types.get_or_insert_with(|| ui::blip_types().into_iter().collect());
        let has = |name: &str| Some(viper_rt::hash::joaat(name)).filter(|h| types.contains(h));
        let ty = Some(info.sprite as u32)
            .filter(|h| types.contains(h))
            .or_else(|| bridge::blip_types_for(info.sprite).iter().find_map(|n| has(n)))
            .or_else(ui::waypoint_blip_type)
            .ok_or("the game defines none of the blip types SixM knows")?;
        let mut styles: Vec<u32> = bridge::blip_colour_style(info.colour).and_then(has).into_iter().collect();
        if info.flashes {
            styles.extend(has(bridge::BLIP_FLASH));
        }
        let live = old.as_ref().filter(|o| o.game != 0 && ui::blip_from_id(o.game) != 0);
        let same_shape = live.is_some_and(|o| match (o.info.at, info.at) {
            (BlipAt::Radius(a, r), BlipAt::Radius(b, s)) => a == b && r == s,
            (BlipAt::Radius(..), _) | (_, BlipAt::Radius(..)) => false,
            _ => true,
        });
        if let (true, Some(o)) = (same_shape, old.as_ref()) {
            let game = o.game;
            if o.at.distance(at) > 0.25 && !matches!(info.at, BlipAt::Radius(..)) {
                ui::move_point_blip(game, at);
            }
            if o.ty != ty {
                ui::set_blip_type(game, ty);
                for s in &o.styles {
                    ui::set_blip_style(game, *s, false);
                }
                for s in &styles {
                    ui::set_blip_style(game, *s, true);
                }
            } else {
                for s in o.styles.iter().filter(|s| !styles.contains(s)) {
                    ui::set_blip_style(game, *s, false);
                }
                for s in styles.iter().filter(|s| !o.styles.contains(s)) {
                    ui::set_blip_style(game, *s, true);
                }
            }
            if o.info.name != info.name && !info.name.is_empty() {
                ui::set_blip_name(game, &info.name);
            }
            return Ok(SBlip { game, info, at, ty, styles });
        }
        if let Some(o) = &old {
            if o.game != 0 {
                ui::remove_blip(o.game);
            }
        }
        let game = match info.at {
            BlipAt::Radius(_, r) => ui::create_radius_blip(ty, at, r),
            _ => ui::create_point_blip(ty, at),
        }
        .ok_or("the game made no blip (pool full?)")?;
        if !info.name.is_empty() {
            ui::set_blip_name(game, &info.name);
        }
        for s in &styles {
            ui::set_blip_style(game, *s, true);
        }
        Ok(SBlip { game, info, at, ty, styles })
    }

    /// Once a tick: entity blips follow their entity (and go with it); blips the game dropped (a map reset,
    /// loading) are made again.
    fn script_blips_step(&mut self, local: usize) {
        if self.script.blips.is_empty() {
            return;
        }
        let ids: Vec<Blip> = self.script.blips.keys().copied().collect();
        for id in ids {
            let Some(b) = self.script.blips.remove(&id) else { continue };
            let Some(at) = self.blip_at(local, &b.info.at) else {
                if b.game != 0 {
                    ui::remove_blip(b.game);
                }
                continue;
            };
            let lost = b.game == 0 || ui::blip_from_id(b.game) == 0;
            let moved = b.at.distance(at) > 0.25;
            let b = if lost || moved {
                let info = b.info.clone();
                let old = if lost { None } else { Some(b) };
                match self.blip_show(old, info.clone(), at) {
                    Ok(b) => b,
                    Err(_) => SBlip { game: 0, info, at, ty: 0, styles: Vec::new() },
                }
            } else {
                b
            };
            self.script.blips.insert(id, b);
        }
    }

    /// SixM v0.2: dictionaries the game has loaded since, and animations whose dictionary is in.
    unsafe fn script_anim_step(&mut self, local: usize) {
        if self.script.dicts_wanted.len() > self.script.dicts_loaded.len() {
            if let Some(n) = self.native(N_HAS_ANIM_DICT_LOADED) {
                let waiting: Vec<String> = self.script.dicts_wanted.difference(&self.script.dicts_loaded).take(8).cloned().collect();
                for d in waiting {
                    if cmd::invoke(n, Args::new().u32(joaat(&d)), 1).bool() {
                        self.script.dicts_loaded.insert(d);
                    }
                }
            }
        }
        for d in std::mem::take(&mut self.script.dicts_leaving) {
            // (Kept for later if a clip still waits for it.)
            if let Err(why) = self.script_apply(local, Op::RemoveAnimDict(d)) {
                self.script.log.push(format!("scripts: {why}"));
            }
        }
        if self.script.anims_waiting.is_empty() {
            return;
        }
        let Some(play) = self.native(N_PLAY_ENTITY_SCRIPTED_ANIM) else {
            self.script.anims_waiting.clear();
            return;
        };
        let waiting = std::mem::take(&mut self.script.anims_waiting);
        for (e, a, since) in waiting {
            if !self.script.dicts_loaded.contains(&a.dict) {
                if since.elapsed() < DICT_TIMEOUT {
                    self.script.anims_waiting.push((e, a, since));
                } else {
                    self.script.log.push(format!("scripts: animation {}/{} dropped: its dictionary didn't load", a.dict, a.name));
                }
                continue;
            }
            let Some((ptr, _)) = self.script_ent(local, e) else { continue };
            let ped = Handle(engine::script_handle(ptr));
            // A clip on the whole body takes the place of what the ped does, as in ViceHook; one on the upper body goes over it.
            if a.flags & 16 == 0 {
                if let Some(n) = self.native(N_CLEAR_PED_TASKS) {
                    cmd::invoke(n, Args::new().handle(ped).bool(true).bool(false), 0);
                }
            }
            let block = anim_clip::block(&a);
            // The game copies the block into a task of its own (VI:MP, read in this build).
            cmd::invoke(play, Args::new().handle(ped).ptr(block.0.as_ptr()), 0);
            let l = self.script.playing.entry(e).or_default();
            if a.flags & 16 == 0 {
                l.retain(|p| p.flags & 16 != 0);
            }
            l.retain(|p| !(p.dict == a.dict && p.name == a.name));
            l.push(a);
        }
    }

    /// Draws weapons given with "force in hand" once they are in the inventory (a queued request).
    unsafe fn script_arm_step(&mut self, local: usize) {
        for (e, w, since) in std::mem::take(&mut self.script.arming) {
            let Some((ptr, _)) = self.script_ent(local, e) else { continue };
            let inv = engine::inventory(ptr);
            let item = if inv == 0 { 0 } else { engine::find_item(inv, w) };
            if item != 0 {
                if engine::weapons_enabled(ptr) == Some(false) {
                    engine::enable_weapons(ptr);
                }
                cmd::call(&g::SET_CURRENT_PED_WEAPON, Args::new().handle(Handle(engine::script_handle(ptr))).u32(w).bool(false).i32(0).bool(false).bool(true).i32(0), 0);
                engine::draw_item(ptr, item);
            } else if since.elapsed() < ARM_TIMEOUT {
                self.script.arming.push((e, w, since));
            } else {
                self.script.log.push(format!("scripts: weapon {w:08x} never reached the inventory"));
            }
        }
    }

    /// Puts peds into script cars once the world has finished the car (as the F8 spawner does), with the game's
    /// enter-vehicle task; flag 16 warps them in.
    /// SixM v0.6: puts every held entity back where `FreezeEntityPosition` holds it (once a frame). Entities that
    /// are gone are let go.
    ///
    /// # Safety
    /// The game thread, inside the tick hook (`script_ent` checks each entity is live).
    unsafe fn script_hold_step(&mut self, local: usize) {
        let held: Vec<(Entity, Vec3)> = self.script.frozen.iter().map(|(e, p)| (*e, *p)).collect();
        for (e, at) in held {
            match self.script_ent(local, e) {
                Some((ptr, EntityKind::Ped)) => engine::set_ped_position(ptr, at, true),
                Some((ptr, _)) => {
                    engine::set_entity_position(ptr, at, true);
                }
                None => {
                    self.script.frozen.remove(&e);
                }
            }
        }
    }

    unsafe fn script_enter_step(&mut self, local: usize) {
        for (p, v, seat, warp, since) in std::mem::take(&mut self.script.entering) {
            let (Some((ped, _)), Some((veh, EntityKind::Vehicle))) = (self.script_ent(local, p), self.script_ent(local, v)) else { continue };
            let ready = self.test_cars.iter_mut().find(|c| c.ptr == veh && c.live()).is_some_and(|c| c.settle() && c.born.elapsed() >= Duration::from_millis(600));
            if ready {
                // The same as the F8 spawner's. viper-rt's `TASK_ENTER_VEHICLE` is another task (the native database calls
                // it `_TASK_BOARD_VEHICLE`): in the game on 2026-12-27 it left the player standing.
                if let Some(n) = self.native(N_TASK_ENTER_VEHICLE) {
                    // (ped, vehicle, timeout ms, seat, move blend ratio, flags)
                    cmd::invoke(n, Args::new().handle(Handle(engine::script_handle(ped))).handle(Handle(engine::script_handle(veh))).i32(10_000).i32(seat).f32(2.0).i32(if warp { 16 } else { 0 }), 0);
                }
            } else if since.elapsed() < ENTER_TIMEOUT {
                self.script.entering.push((p, v, seat, warp, since));
            } else {
                self.script.log.push(format!("scripts: vehicle {v} wasn't ready to enter in {} s", ENTER_TIMEOUT.as_secs()));
            }
        }
    }

    /// The handle scripts know vehicle `car` by, 0 for none. With `borrow`, a vehicle no script made gets one.
    fn script_vehicle_handle(&mut self, car: usize, borrow: bool) -> Entity {
        let slot = engine::Pool::Vehicles.slot_of(car);
        let known = self.script.ents.iter().chain(&self.script.borrowed).find(|(_, x)| x.ptr == car && x.slot == slot && x.kind == EntityKind::Vehicle);
        if let Some((h, _)) = known {
            return *h;
        }
        if !borrow || slot.is_none() {
            return 0;
        }
        if self.script.borrowed.len() >= MAX_BORROWED {
            self.script.borrowed.pop_first();
        }
        let h = self.script.last_borrowed.max(BORROWED_BASE) + 1;
        self.script.last_borrowed = h;
        self.script.borrowed.insert(h, Ent { ptr: car, slot, kind: EntityKind::Vehicle });
        h
    }

    fn script_info(&mut self, local: usize, e: Entity, armour_on: bool) -> Option<EntityInfo> {
        let (ptr, kind) = self.script_ent(local, e)?;
        // SAFETY: a live entity of the kind recorded (checked by script_ent), on the game thread.
        unsafe {
            let p = engine::position(ptr);
            let (h, max) = engine::health_and_max(ptr);
            let mut info = EntityInfo {
                kind,
                model: engine::model_of(ptr),
                pos: [f64::from(p.x), f64::from(p.y), f64::from(p.z)],
                heading: f64::from(engine::heading(ptr).to_degrees()).rem_euclid(360.0),
                health: h.round() as i32,
                max_health: max.round() as i32,
                armour: 0,
                vehicle: 0,
                weapon: 0,
                upright: super::super::vehicle::upright(ptr),
            };
            if kind == EntityKind::Ped {
                if let Some(car) = engine::ped_vehicle(ptr) {
                    info.vehicle = self.script_vehicle_handle(car, e == LOCAL_PED);
                }
                let held = engine::held_weapon(ptr);
                info.weapon = if held == WEAPON_UNARMED { 0 } else { held };
                if armour_on {
                    info.armour = self.armour_of(ptr, false).map_or(0, |(a, _)| a.round() as i32);
                }
            }
            Some(info)
        }
    }

    fn script_snapshot(&mut self, local: usize, off: BTreeMap<Feature, String>) -> Snapshot {
        let armour_on = !off.contains_key(&Feature::Armour);
        if let Some(car) = (local != 0).then(|| unsafe { engine::ped_vehicle(local) }).flatten() {
            self.script_vehicle_handle(car, true); // before the list, so its handle and its state come together
        }
        let handles: Vec<Entity> = std::iter::once(LOCAL_PED).chain(self.script.ents.keys().copied()).chain(self.script.borrowed.keys().copied()).collect();
        let mut entities = BTreeMap::new();
        let mut weapons = BTreeMap::new();
        let mut vehicles = BTreeMap::new();
        let mut motions = BTreeMap::new();
        let mut cars = BTreeMap::new();
        for e in handles {
            let Some(info) = self.script_info(local, e, armour_on) else {
                if e != LOCAL_PED {
                    self.script.ents.remove(&e); // gone (the game removed it)
                    self.script.net.forget(e);
                    self.script.borrowed.remove(&e);
                }
                continue;
            };
            if info.kind == EntityKind::Ped {
                if let Some((ptr, _)) = self.script_ent(local, e) {
                    // SAFETY: a live ped.
                    let inv = unsafe { engine::inventory(ptr) };
                    if inv != 0 {
                        let types = &self.script.weapon_types;
                        let owned = unsafe { engine::item_hashes(inv) }.into_iter().filter(|h| types.is_empty() || types.contains(h)).collect();
                        weapons.insert(e, owned);
                    }
                }
            }
            if info.kind == EntityKind::Vehicle {
                if let Some((ptr, _)) = self.script_ent(local, e) {
                    // SAFETY: a live vehicle, on the game thread.
                    vehicles.insert(e, unsafe { self.class_read(ptr) });
                    cars.extend(self.car_sheet(ptr).map(|s| (e, s)));
                }
            }
            if self.script.ents.contains_key(&e) {
                if let Some((ptr, _)) = self.script_ent(local, e) {
                    // SAFETY: a live entity, on the game thread.
                    motions.insert(e, unsafe { self.net_motion(e, ptr) });
                }
            }
            entities.insert(e, info);
        }
        let loaded = self.script.requests.keys().copied().filter(|h| engine::lookup_model(*h).is_some_and(|i| engine::model_loaded(i.id))).collect();
        if self.script.sky.as_ref().is_none_or(|(t, ..)| t.elapsed() >= Duration::from_millis(250)) {
            // SAFETY: game thread; commands validated in `validate` (skipped when their group is off).
            let clock = (!off.contains_key(&Feature::Clock)).then(|| unsafe {
                let part = |c: &viper_rt::layout::Command| cmd::call(c, &Args::new(), 1).i32().clamp(0, 59) as u8;
                [part(&g::GET_CLOCK_HOURS).min(23), part(&g::GET_CLOCK_MINUTES), part(&g::GET_CLOCK_SECONDS)]
            });
            let weather = (!off.contains_key(&Feature::Weather)).then(|| unsafe {
                let (mut from, mut to, mut blend) = (0u32, 0u32, 0f32);
                // The command writes a u32, a u32 and an f32 through its three pointer arguments; ours live across it.
                cmd::call(&g::GET_CURR_WEATHER_STATE, Args::new().u64(&mut from as *mut u32 as u64).u64(&mut to as *mut u32 as u64).u64(&mut blend as *mut f32 as u64), 0);
                Weather { from, to, blend: if blend.is_finite() { blend.clamp(0.0, 1.0) } else { 0.0 } }
            });
            self.script.sky = Some((Instant::now(), clock, weather));
        }
        let (clock, weather) = self.script.sky.as_ref().map_or((None, None), |(_, c, w)| (*c, *w));
        if self.script.language.as_ref().is_none_or(|(t, _)| t.elapsed() >= Duration::from_secs(5)) {
            // SAFETY: game thread; a command found by its name in this game, called without arguments for one int.
            let raw = self.native(N_GET_CURRENT_LANGUAGE).map(|n| unsafe { cmd::invoke(n, &Args::new(), 1) }.i32());
            let language = raw.filter(|l| (0..=12).contains(l));
            if self.script.language.as_ref().is_none_or(|(_, was)| *was != language) {
                self.script.log.push(format!("language: the game says {raw:?}, Windows is {}", crate::sixm::scripts::system_language()));
            }
            self.script.language = Some((Instant::now(), language));
        }
        let language = self.script.language.as_ref().and_then(|(_, l)| *l);
        let body = self.script_body(local, armour_on);
        let mut snap = Snapshot {
            body,
            anim_dicts: self.script.dicts_loaded.clone(),
            off,
            applied: self.script.applied,
            entities,
            weapons,
            models: self.script.models.clone(),
            loaded,
            weapon_types: self.script.weapon_types.clone(),
            weather_types: self.script.weather_types.clone(),
            clock,
            weather,
            language,
            vehicles,
            cars,
            part_slots: self.car_slots(),
            motions,
            hidden: self.script.sight.hidden(),
            ..Snapshot::default()
        };
        self.map_fx_snapshot(&mut snap);
        self.script.clothes.snapshot(&mut snap);
        snap
    }
}

/// The group an op belongs to (`None`: always allowed, such as letting go of a hold).
fn op_group(op: &Op) -> Option<Feature> {
    Some(match op {
        Op::SetCoords(..) | Op::SetHeading(..) | Op::Place(..) | Op::VehicleState(..) => Feature::Entities,
        Op::Freeze(..) => Feature::Freeze,
        Op::Dress(..) | Op::WatchOutfit(..) => Feature::Clothes,
        Op::SetHealth(..) => Feature::Health,
        Op::SetArmour(..) => Feature::Armour,
        Op::GiveWeapon { .. } | Op::RemoveWeapon(..) | Op::RemoveAllWeapons(..) | Op::SelectWeapon(..) => Feature::Weapons,
        Op::SetAmmo(..) => Feature::Ammo,
        Op::Revive => Feature::Revive,
        Op::Velocity(..) => Feature::Velocity,
        Op::LeaveVehicle(..) => Feature::LeaveVehicle,
        Op::RequestModel(..) => Feature::Models,
        Op::Create { kind: EntityKind::Object, .. } => Feature::Objects,
        Op::Create { .. } => Feature::Spawning,
        Op::EnterVehicle { .. } | Op::GetOut(..) => Feature::EnterVehicle,
        Op::SetClock(..) => Feature::Clock,
        Op::SetWeather(..) => Feature::Weather,
        Op::Notify(..) | Op::Help(..) | Op::Subtitle(..) => Feature::Text,
        Op::Explosion(..) => Feature::Explosions,
        Op::StopFireInRange(..) => Feature::FireClear,
        Op::Fire(..) => Feature::Fire,
        Op::PtfxAsset(_, true) | Op::Ptfx(..) => Feature::Particles,
        Op::Ipl(..) | Op::WatchIpl(..) => Feature::Ipls,
        Op::WatchInterior(..) | Op::EntitySet(..) | Op::WatchEntitySet(..) => Feature::Interiors,
        Op::AddDoor(..) | Op::DoorState(..) | Op::DoorRatio(..) => Feature::Doors,
        Op::SetBlip(_, b) if matches!(b.at, BlipAt::Radius(..)) => Feature::RadiusBlips,
        Op::SetBlip(..) => Feature::Blips,
        Op::RequestAnimDict(..) | Op::PlayAnim(..) | Op::StopAnim { .. } | Op::ClearTasks(..) => Feature::Animations,
        Op::Scenario(..) => Feature::ScenarioTasks,
        Op::Attach(..) | Op::Detach(..) => Feature::Attachments,
        Op::Vehicle(_, c) => c.feature(),
        Op::Car(_, e) => sixm_lua_client::edit_feature(e),
        Op::PartSlots(..) => Feature::VehicleParts,
        Op::ReleaseModel(..) | Op::Delete(..) | Op::Networked(..) | Op::ReleaseClock | Op::ReleaseWeather | Op::RemoveBlip(..) | Op::RemoveAnimDict(..) | Op::FireOut(..) | Op::PtfxAsset(_, false) | Op::PtfxStop(..) | Op::RemoveDoor(..) => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reading_that_is_no_armour_is_refused() {
        assert_eq!(armour_reading(40.0, 100.0, (150.0, 200.0)), Armour::Is(40.0, 100.0));
        assert_eq!(armour_reading(100.0, 100.0, (100.0, 100.0)), Armour::Health, "full armour, full health");
        assert_eq!(armour_reading(60.0, 100.0, (60.0, 100.0)), Armour::Health);
        for (a, m) in [(f32::NAN, 100.0), (1.0, f32::INFINITY), (1.0, 0.0), (1.0, 5000.0), (101.0, 100.0), (-3.0, 100.0)] {
            assert_eq!(armour_reading(a, m, (150.0, 200.0)), Armour::No, "{a} of {m}");
        }
        assert_eq!(armour_reading(0.0, 0.0, (150.0, 200.0)), Armour::Absent, "none yet");
    }
}
