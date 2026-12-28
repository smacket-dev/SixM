//! SixM v0.4: what client scripts ask of the game, between the thread that runs them (the session's tick) and
//! the game thread (`game::dedicated`, which alone may call the game).
//!
//! The script side pushes [`Op`]s into [`OPS`], each with a sequence number. The game side applies them on its
//! next frame and publishes a [`Snapshot`] in [`SNAPSHOT`]: the entities scripts know, weapons, loaded models,
//! clock, weather, which native groups work on this game, and the last op it applied. Until a snapshot shows an
//! op applied, the script side keeps showing its expected effect (see `scripts.rs`), so a script reads back
//! what it just wrote.
//!
//! Plain data and statics only: no game calls here, so it builds and is tested on every platform.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use revived_net::netview::PlayerCar;
use revived_proto::car::{Edit, Sheet};
use sixm_lua_client::{PartSlot, AnimPlay, AttachTo, BlockedControls, ScenarioPlay, Blip, BlipInfo, ClearArea, Density, Device, Draw, Entity, EntityInfo, EntityKind, Explosion, Feature, KeyMapping, LocalBody, Motion, Ptfx, Rebind, VehicleControl, Weather};

/// One thing a script asked the game to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// The local ped goes through `SCRIPT_TELEPORT` (a long teleport that waits for the ground).
    SetCoords(Entity, [f64; 3]),
    SetHeading(Entity, f64),
    /// SixM v0.6: `FreezeEntityPosition`: hold the entity where it is every frame, or let it go. A `SetCoords`
    /// on a held entity moves the hold (directly, no long teleport for the local ped).
    Freeze(Entity, bool),
    SetHealth(Entity, i32),
    SetArmour(Entity, i32),
    GiveWeapon { ped: Entity, weapon: u32, ammo: i32, equip: bool },
    RemoveWeapon(Entity, u32),
    RemoveAllWeapons(Entity),
    SelectWeapon(Entity, u32),
    /// SixM v0.2: the rounds a ped has for a weapon it carries (the game keeps them by ammo type).
    SetAmmo(Entity, u32, i32),
    /// SixM v0.4 (protocol 31): a server script gives the local player's ped this velocity, in m/s, or has it leave its
    /// vehicle (FiveM's `TaskLeaveVehicle` flags).
    Velocity([f64; 3]),
    LeaveVehicle(u32),
    /// SixM v0.4 (protocol 35): these items go on the local player or a script-made ped; [`Snapshot::dress_ends`] says
    /// under this op's number what came of it. And read what a ped wears from now on.
    Dress(Entity, Vec<revived_proto::outfit::Item>),
    WatchOutfit(Entity),
    /// SixM v0.2: the dead local player gets up where it lies.
    Revive,
    RequestModel(u64),
    ReleaseModel(u64),
    /// Makes `kind` of `model` under the handle the script side chose.
    Create { handle: Entity, kind: EntityKind, model: u64, pos: [f64; 3], heading: f64 },
    Delete(Entity),
    EnterVehicle { ped: Entity, vehicle: Entity, seat: i32, warp: bool },
    SetClock([u8; 3]),
    ReleaseClock,
    SetWeather(u32, f32),
    ReleaseWeather,
    Notify(String),
    Help(String, i32),
    /// A subtitle through the game's own subtitle line, for `ms`.
    Subtitle(String, i32),
    /// Creates blip `id` or brings it in line.
    SetBlip(Blip, BlipInfo),
    RemoveBlip(Blip),
    /// SixM v0.2 (protocol 18): `ADD_EXPLOSION` (or `ADD_OWNED_EXPLOSION` with an owner): a script's, another
    /// player's (no damage here) or the server's.
    Explosion(Explosion),
    /// SixM v0.2 (protocol 18): `STOP_FIRE_IN_RANGE`.
    StopFireInRange([f64; 3], f32),
    /// SixM v0.2 (protocol 13): animation dictionaries, animations, scenarios and attachments. A ped may be the
    /// local ped, a script ped, or another player's body (`sixm_lua_client::remote_ped`).
    RequestAnimDict(String),
    RemoveAnimDict(String),
    PlayAnim(Entity, AnimPlay),
    StopAnim { ped: Entity, dict: String, name: String, blend_out: f32 },
    ClearTasks(Entity, u8),
    Scenario(Entity, ScenarioPlay),
    Attach(Entity, AttachTo),
    Detach(Entity, u8),
    /// SixM v0.2: a script fire under the number the script side chose, burning until [`Op::FireOut`] or a clear.
    Fire(u32, [f64; 3]),
    FireOut(u32),
    /// SixM v0.2: a particle asset scripts hold (true) or let go.
    PtfxAsset(u32, bool),
    /// SixM v0.2: a particle effect; a looped one under the number the script side chose (0: a one-shot).
    Ptfx(u32, Ptfx),
    PtfxStop(u32),
    /// SixM v0.2: load or unload an IPL, and tell scripts from now on whether it is loaded.
    Ipl(String, bool),
    WatchIpl(String),
    /// SixM v0.2: find the interior at a place, for the handle ([`FIRST_INTERIOR`] and up) scripts got for it.
    WatchInterior(i64, [f64; 3]),
    /// SixM v0.2: an entity set of an interior (the game's number, or a handle not resolved yet).
    EntitySet(i64, String, bool),
    WatchEntitySet(i64, String),
    /// SixM v0.2: doors a script put in the door system: (hash, model, place), its state, its ratio, taken out.
    AddDoor(u32, u32, [f64; 3]),
    DoorState(u32, u8),
    DoorRatio(u32, f32),
    RemoveDoor(u32),
    /// SixM v0.2 (protocol 11): landing gear, rotors, anchor, engine or train speed of a vehicle a script made.
    Vehicle(Entity, VehicleControl),
    /// SixM v0.2: this entity is the game's copy of a network entity (it is never another player's own car).
    Networked(Entity),
    /// SixM v0.2: put an entity at a place, rotation and speed at once.
    Place(Entity, Motion),
    /// SixM v0.2: a ped out of a vehicle at once, onto the ground beside it.
    GetOut(Entity, Entity),
    /// SixM v0.2: a network vehicle's class and engine, lights, siren and the rest, as its owner reported them.
    VehicleState(Entity, u8, revived_proto::VehicleExt),
    /// SixM v0.2 (protocol 38): something done to a vehicle's damage, parts, plate, dents or fuel.
    Car(Entity, Edit),
    /// SixM v0.2 (protocol 38): read what fits a vehicle, into [`Snapshot::part_slots`].
    PartSlots(Entity),
}

/// `GetInteriorAtCoords` is answered before the game thread has looked: a place gets a handle from here up (past
/// every number the game gives), which stands for the interior there once it is found.
pub const FIRST_INTERIOR: i64 = 1 << 40;
/// Most IPLs, places and entity sets scripts may ask about; the oldest is dropped for a new one.
pub const MAX_WATCHED: usize = 256;

/// Every model the game defines, read once by the game side.
#[derive(Debug, Default)]
pub struct ModelIndex {
    /// Full 64-bit hash -> kind (peds, vehicles and objects only).
    pub kinds: HashMap<u64, EntityKind>,
    /// Low 32 bits -> full hash (the wire's and `GetHashKey`-sized values). First one wins on a clash.
    pub low: HashMap<u32, u64>,
    /// Vehicles by the name the game shows for them, lowercase (and "make name").
    pub names: HashMap<String, u64>,
}

impl ModelIndex {
    pub fn insert(&mut self, hash: u64, kind: EntityKind) {
        self.kinds.insert(hash, kind);
        self.low.entry(hash as u32).or_insert(hash);
    }

    /// The full hash for a 64-bit hash or the low 32 bits of one.
    pub fn full(&self, hash: u64) -> Option<u64> {
        if self.kinds.contains_key(&hash) {
            return Some(hash);
        }
        u32::try_from(hash).ok().and_then(|low| self.low.get(&low).copied())
    }
}

/// The game as the game side last saw it, for scripts.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    /// Groups turned off on this game, with the reason (a build check failed, a command isn't there).
    pub off: BTreeMap<Feature, String>,
    /// The last op applied (ops are numbered from 1).
    pub applied: u64,
    /// SixM v0.2: the local player's body, alive or dead, for the server's health and weapons (`seen` is `applied`).
    pub body: Option<LocalBody>,
    /// The local ped (`LOCAL_PED`, while in the world) and every live entity scripts made.
    pub entities: BTreeMap<Entity, EntityInfo>,
    /// Weapon items each of those peds has.
    pub weapons: BTreeMap<Entity, BTreeSet<u32>>,
    /// Filled once the game side has read the model list.
    pub models: Option<Arc<ModelIndex>>,
    /// Models scripts asked for that are in memory.
    pub loaded: BTreeSet<u64>,
    /// Weapon item hashes the game defines (empty = not read: then any hash may be tried).
    pub weapon_types: Arc<BTreeSet<u32>>,
    /// Weather type hashes the game defines (empty = not read).
    pub weather_types: Arc<BTreeSet<u32>>,
    pub clock: Option<[u8; 3]>,
    pub weather: Option<Weather>,
    /// SixM v0.5: the game's language by GTA's number.
    pub language: Option<i32>,
    /// SixM v0.2: animation dictionaries scripts asked for that are in memory.
    pub anim_dicts: BTreeSet<String>,
    /// SixM v0.2: particle assets scripts hold that are in memory.
    pub ptfx_assets: BTreeSet<u32>,
    /// SixM v0.2: what scripts asked about: IPLs loaded or not, the interior at each place they hold a handle for (0:
    /// none), entity sets on or not. And the interior the player is in (0: outside; `None`: not read).
    pub ipls: BTreeMap<String, bool>,
    pub interiors: BTreeMap<i64, i64>,
    pub entity_sets: BTreeMap<(i64, String), bool>,
    pub player_interior: Option<i64>,
    /// SixM v0.2 (protocol 11): the class and boat, aircraft or train state of every vehicle scripts made.
    pub vehicles: BTreeMap<Entity, (u8, revived_proto::VehicleExt)>,
    /// SixM v0.2 (protocol 38): how each of them is, once read; and what fits a model.
    pub cars: BTreeMap<Entity, Sheet>,
    pub part_slots: Arc<BTreeMap<u64, Vec<PartSlot>>>,
    /// SixM v0.2: place, rotation and speed of every live entity scripts or the server made.
    pub motions: BTreeMap<Entity, Motion>,
    /// SixM v0.4 (protocol 35): what the local player and the watched peds wear, as read from the bodies they have now;
    /// what came of the newest [`Op::Dress`]es (the items refused, or why nothing was put on); the player's body.
    pub outfits: BTreeMap<Entity, Vec<revived_proto::outfit::Item>>,
    pub dress_ends: BTreeMap<u64, Result<Vec<u32>, String>>,
    pub body_id: u64,
    /// SixM v0.4: those of [`SIGHT`] behind a wall.
    pub hidden: BTreeSet<Entity>,
}

/// SixM v0.5: the game's pause menu is open (`game/real.rs`): the scripts' text box closes.
pub static PAUSE_MENU: AtomicBool = AtomicBool::new(false);
/// Script ops for the game side: (sequence number, op).
pub static OPS: Mutex<Vec<(u64, Op)>> = Mutex::new(Vec::new());
/// SixM v0.2: the network entities other players' games move, where each was when the list was made. Replaced whole;
/// an entity not in it is this game's own to move.
pub static FOLLOW: Mutex<Option<(Instant, Vec<(Entity, Motion)>)>> = Mutex::new(None);
/// SixM v0.2: the network vehicle each other player drives.
pub static NET_DRIVERS: Mutex<BTreeMap<u8, Entity>> = Mutex::new(BTreeMap::new());
/// SixM v0.2 (protocol 38): the car the player drives that no script and no server made (a number for it, its model, how it
/// is); and the plates and dents of other players' own.
pub static OWN_CAR: Mutex<Option<(u64, u32, Sheet)>> = Mutex::new(None);
pub static PLAYER_CARS: Mutex<BTreeMap<u8, PlayerCar>> = Mutex::new(BTreeMap::new());
/// The game side's latest snapshot.
pub static SNAPSHOT: Mutex<Option<Arc<Snapshot>>> = Mutex::new(None);
/// Set by the session while client scripts run: only then does the game side read and publish anything.
pub static ACTIVE: AtomicBool = AtomicBool::new(false);
/// A script holds the clock (`SetClockTime`): the server's clock sync leaves it alone until released.
pub static CLOCK_HELD: AtomicBool = AtomicBool::new(false);
/// A script holds the weather: the weather authority's weather isn't applied until released.
pub static WEATHER_HELD: AtomicBool = AtomicBool::new(false);
/// The weather a script holds, and when its blend is over. The game's own command doesn't keep it, so `weather_sync` does.
pub static WEATHER_WANT: Mutex<Option<(u32, std::time::Instant)>> = Mutex::new(None);
/// Help text to show (text, until), set by the game side from `Op::Help`, drawn by the overlay.
pub static HELP: Mutex<Option<(String, std::time::Instant)>> = Mutex::new(None);

/// SixM v0.2: population control asked of the game side (`crate::game::population`). Unlike [`OPS`] it is read on
/// every world tick, with or without client scripts: the server's removals come from server scripts.
#[derive(Debug, Default)]
pub struct PopulationIn {
    /// Scripts' density multipliers now (1.0 = the game's own).
    pub density: Density,
    /// Scenario types (name hashes) scripts turned off.
    pub scenarios_off: BTreeSet<u32>,
    /// `ClearArea` calls not applied yet.
    pub clears: Vec<ClearArea>,
    /// The server's removals of canceled ambient spawns: (kind 0 vehicle / 1 ped, key).
    pub removals: Vec<(u8, u16)>,
}

/// Most clears and removals waiting for the game side (a stalled game thread drops the rest).
pub const MAX_POPULATION_QUEUE: usize = 256;

pub static POPULATION: Mutex<Option<PopulationIn>> = Mutex::new(None);

/// Changes [`POPULATION`].
pub fn population(f: impl FnOnce(&mut PopulationIn)) {
    if let Ok(mut p) = POPULATION.lock() {
        f(p.get_or_insert_with(PopulationIn::default));
    }
}

/// What client scripts drew in their last tick, for the overlay (FiveM's per-frame draws).
pub static DRAWS: Mutex<Vec<Draw>> = Mutex::new(Vec::new());
/// SixM v0.4: the peds gamer tags need to know about: does a wall hide them from the player?
pub static SIGHT: Mutex<BTreeSet<Entity>> = Mutex::new(BTreeSet::new());
/// SixM v0.4: the controls client scripts turned off in their last tick, and when that was. The game thread turns them
/// off on each of its frames until the next tick says otherwise, or none comes for [`BLOCK_LASTS`].
pub static BLOCKED: Mutex<Option<(BlockedControls, Instant)>> = Mutex::new(None);
/// A session that hangs must not keep the player's controls.
pub const BLOCK_LASTS: std::time::Duration = std::time::Duration::from_millis(500);

/// The controls to turn off on a frame at `now`.
pub fn blocked(now: Instant) -> Option<BlockedControls> {
    let mut b = BLOCKED.lock().ok()?;
    if b.as_ref().is_some_and(|(_, at)| now.saturating_duration_since(*at) > BLOCK_LASTS) {
        *b = None;
    }
    b.as_ref().map(|(b, _)| b.clone())
}

/// Key mappings of running resources, published by the session for the F8 menu's "Server key bindings".
pub static KEY_MAPPINGS: Mutex<Vec<KeyMapping>> = Mutex::new(Vec::new());
/// The player's changes from that list, taken by the session on its next tick.
pub static REBINDS: Mutex<Vec<(String, String, Device, Rebind)>> = Mutex::new(Vec::new());

/// How long help text with FiveM's duration -1 (or 0, "this frame", which a script repeats every frame) stays.
pub fn help_duration(ms: i32) -> std::time::Duration {
    match ms {
        ..=-1 => std::time::Duration::from_secs(5),
        0 => std::time::Duration::from_millis(250),
        ms => std::time::Duration::from_millis(ms as u64),
    }
}

/// GTA VI blip type names for FiveM sprites (GTA V's blip ids), tried in order: the first the game defines is
/// used. Only types seen working in game are named (docs/sixm/vodka-facts.md, A85); every other sprite is the
/// location pin. A sprite that is itself the 32-bit hash of a type the game defines (SixM:
/// `SetBlipSprite(blip, GetHashKey('BLIP_STYLE_CAR'))`) is used as it is.
pub fn blip_types_for(sprite: i32) -> &'static [&'static str] {
    match sprite {
        // FiveM's vehicle sprites: car, garage, personal vehicle, sports car, gang car, getaway car.
        56 | 225 | 227 | 326 | 357 | 523 | 524 | 595 | 641 => &["BLIP_STYLE_CAR", "BLIP_STYLE_LOCATION"],
        _ => &["BLIP_STYLE_LOCATION"],
    }
}

/// The game's colour style for a FiveM blip colour, where GTA VI has a near one (it defines four the client
/// can name). `None`: the blip type's own colour.
pub fn blip_colour_style(colour: i32) -> Option<&'static str> {
    Some(match colour {
        2 | 11 | 24 | 25 | 43 | 52 | 69 => "BLIP_STYLE_DEBUG_GREEN",
        3 | 18 | 26 | 29 | 38 | 42 | 54 | 57 | 63 | 67 | 74 | 77 | 84 => "BLIP_STYLE_DEBUG_BLUE",
        5 | 33 | 36 | 46 | 60 | 66 | 70 | 71 | 73 => "BLIP_STYLE_DEBUG_YELLOW",
        1 | 6 | 8 | 23 | 27 | 34 | 35 | 48 | 49 | 50 | 59 | 61 | 75 | 76 | 83 => "BLIP_STYLE_DEBUG_PINK",
        _ => return None,
    })
}

/// Rounds the local player fired when the ammo of the weapon in hand went from `before` to `now`. `cut` is what a
/// script or the server took away and the game hasn't shown yet: that is no shot, and is used up once it shows.
pub fn rounds_fired(before: i32, now: i32, cut: &mut i32) -> i32 {
    let mut gone = before - now;
    if *cut > 0 && gone >= *cut {
        gone -= std::mem::take(cut);
    }
    // More at once is no gun: ammo dropped or taken by the game.
    if (1..=8).contains(&gone) { gone } else { 0 }
}

/// The style a flashing blip gets (`SetBlipFlashes`).
pub const BLIP_FLASH: &str = "BLIP_STYLE_WARNING_FLASH";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blip_sprites_and_colours_map_to_named_game_styles() {
        assert_eq!(blip_types_for(225)[0], "BLIP_STYLE_CAR");
        assert_eq!(blip_types_for(1), ["BLIP_STYLE_LOCATION"]);
        assert_eq!(blip_colour_style(2), Some("BLIP_STYLE_DEBUG_GREEN"));
        assert_eq!(blip_colour_style(0), None);
        assert_eq!(blip_colour_style(4), None);
    }

    #[test]
    fn blocked_controls_come_back_when_the_session_goes_quiet() {
        let now = Instant::now();
        let b = BlockedControls { all: vec![0], ..Default::default() };
        *BLOCKED.lock().unwrap() = Some((b.clone(), now));
        assert_eq!(blocked(now + BLOCK_LASTS), Some(b));
        assert_eq!(blocked(now + BLOCK_LASTS * 2), None);
        assert!(BLOCKED.lock().unwrap().is_none());
    }

    #[test]
    fn ammo_taken_away_is_no_shot() {
        let mut cut = 0;
        assert_eq!(rounds_fired(30, 28, &mut cut), 2);
        assert_eq!((rounds_fired(28, 30, &mut cut), rounds_fired(30, 10, &mut cut)), (0, 0), "found, dropped");
        cut = 5;
        assert_eq!((rounds_fired(30, 25, &mut cut), cut), (0, 0));
        cut = 5;
        assert_eq!((rounds_fired(30, 29, &mut cut), cut), (1, 5), "a shot before the game shows it");
        assert_eq!((rounds_fired(29, 22, &mut cut), cut), (2, 0), "and with it");
        cut = 20;
        assert_eq!(rounds_fired(30, 9, &mut cut), 1);
    }

    #[test]
    fn models_by_full_hash_or_low_half() {
        let mut m = ModelIndex::default();
        m.insert(0xAAAA_BBBB_0000_0001, EntityKind::Vehicle);
        m.insert(0xCCCC_DDDD_0000_0001, EntityKind::Ped);
        assert_eq!(m.full(0xAAAA_BBBB_0000_0001), Some(0xAAAA_BBBB_0000_0001));
        assert_eq!(m.full(1), Some(0xAAAA_BBBB_0000_0001));
        assert_eq!(m.full(2), None);
        assert_eq!(help_duration(-1).as_secs(), 5);
        assert_eq!(help_duration(0).as_millis(), 250);
        assert_eq!(help_duration(1500).as_millis(), 1500);
    }
}
