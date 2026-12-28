//! What client scripts may ask of the game: the [`GameHost`] trait the game client implements, its types, and
//! [`MockHost`], a stand-in game for tests and the bot.
//!
//! Every method has a default body, so a host that predates a method still builds: readers answer `None` and
//! actions answer [`HostError::Unsupported`]. A script that calls a native its host can't serve gets FiveM's
//! "nothing happened" value and one log line per resource and native (see `game.rs`), never an error that
//! stops it.
//!
//! Semantics are GTA VI's, named the way FiveM's public documentation names them:
//!
//! - **Entities** are script handles (`i64`). [`LOCAL_PED`] is the local player's ped while it is in the world;
//!   entities scripts create get handles from the host, never reused while the game runs. 0 is "none".
//! - **Models** are GTA VI's 64-bit model hashes. A value that fits in 32 bits is the low half of one (what the
//!   wire's `PlayerState.model` carries); hosts look those up by their low 32 bits. Model names have no public
//!   64-bit hash, so a string is looked up by the name the game shows for it, where the host knows one.
//! - **Weapons** and **weather types** are 32-bit name hashes (joaat, what `GetHashKey` returns).
//! - **Heading** is in degrees, 0..360, counter-clockwise from +y (FiveM's convention).
//! - **Health and armour** are in the game's own units: whatever `GetEntityHealth` reads is what
//!   `SetEntityHealth` takes.

use std::collections::{BTreeMap, BTreeSet};

use revived_net::proto::car::{Change, Edit, Sheet};
use revived_net::proto::outfit::Item;
use revived_net::proto::PlayerState;

/// A script entity handle. 0 = none.
pub type Entity = i64;

/// The handle `PlayerPedId()` returns for the local player's ped.
pub const LOCAL_PED: Entity = 1;

/// SixM v0.2: handles for other players' peds (`GetPlayerPed(player)`): this plus the player's server ID. Scripts
/// may animate nothing on them, but they are what `AttachEntityToEntity` hangs a ped or prop on, and what
/// `IsEntityPlayingAnim` and `GetEntityAttachedTo` read other players' animations and attachments from.
pub const REMOTE_PED_BASE: Entity = 0x7E00_0000_0000;

/// The handle of player `id`'s ped in this game.
pub fn remote_ped(id: u8) -> Entity {
    REMOTE_PED_BASE + Entity::from(id)
}

/// The player behind a [`remote_ped`] handle.
pub fn remote_player(e: Entity) -> Option<u8> {
    e.checked_sub(REMOTE_PED_BASE).and_then(|i| u8::try_from(i).ok())
}

/// SixM v0.2: `GetPedBoneIndex` answers this plus the bone's id (its tag, `SKEL_R_Hand` = 57005...), and every
/// game turns it into its own skeleton's index when it attaches: bone indexes differ between skeletons, ids
/// don't. A bone argument below it is an index as the game numbers it.
pub const BONE_TAG: i32 = 0x4000_0000;

/// SixM v0.2: what `TaskPlayAnim` asks.
#[derive(Clone, Debug, PartialEq)]
pub struct AnimPlay {
    pub dict: String,
    pub name: String,
    pub blend_in: f32,
    pub blend_out: f32,
    /// Milliseconds; -1 the clip's own length.
    pub duration_ms: i32,
    /// FiveM's animation flags (`revived_proto::anim::anim_flags`).
    pub flags: u32,
    pub rate: f32,
}

/// SixM v0.2: what `TaskStartScenarioInPlace` or `TaskStartScenarioAtPosition` asks.
#[derive(Clone, Debug, PartialEq)]
pub struct ScenarioPlay {
    pub name: String,
    /// At a place and heading (degrees) rather than where the ped stands.
    pub at: Option<([f32; 3], f32)>,
    pub play_enter: bool,
}

/// SixM v0.2: what `AttachEntityToEntity` asks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AttachTo {
    pub to: Entity,
    /// A bone index of `to`'s, or [`BONE_TAG`] plus a bone id; 0 or -1 the entity's root.
    pub bone: i32,
    pub offset: [f32; 3],
    /// Degrees.
    pub rot: [f32; 3],
    /// `revived_proto::anim::attach_flags`.
    pub flags: u8,
}

/// SixM v0.2: where an entity is and how it moves, as the wire's entity writes carry it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Motion {
    pub pos: [f64; 3],
    /// Quaternion (x, y, z, w).
    pub rot: [f32; 4],
    /// m/s.
    pub vel: [f32; 3],
}

impl Motion {
    /// Upright and still, facing `heading` degrees (0 = +y, counter-clockwise).
    pub fn still(pos: [f64; 3], heading: f64) -> Self {
        let h = heading.to_radians() * 0.5;
        Motion { pos, rot: [0.0, 0.0, h.sin() as f32, h.cos() as f32], vel: [0.0; 3] }
    }

    /// Degrees, 0..360.
    pub fn heading(&self) -> f64 {
        let [x, y, z, w] = self.rot.map(f64::from);
        (2.0 * (w * z + x * y)).atan2(1.0 - 2.0 * (y * y + z * z)).to_degrees().rem_euclid(360.0)
    }
}

/// What an entity is, numbered as FiveM's `GetEntityType` (1 ped, 2 vehicle, 3 object).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EntityKind {
    Ped = 1,
    Vehicle = 2,
    Object = 3,
}

/// One entity as the game holds it now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntityInfo {
    pub kind: EntityKind,
    /// The 64-bit model hash (or its low 32 bits, where that is all the host knows).
    pub model: u64,
    pub pos: [f64; 3],
    /// Degrees, 0..360.
    pub heading: f64,
    pub health: i32,
    pub max_health: i32,
    /// Peds only (0 for others).
    pub armour: i32,
    /// Peds: the vehicle they sit in (0 = none, or one scripts have no handle for).
    pub vehicle: Entity,
    /// Peds: the weapon in hand (0 = none or unarmed).
    pub weapon: u32,
    /// SixM v0.2: the upward part of its up direction: 1 upright, 0 on its side, -1 upside down.
    pub upright: f32,
}

/// What the game knows about a model hash.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModelInfo {
    /// The full 64-bit hash the game files it under.
    pub hash: u64,
    pub kind: EntityKind,
    /// Streamed in: entities of it can be made now.
    pub loaded: bool,
}

/// Groups of natives a host serves. A host turns a group off as a whole when the game build doesn't match
/// what it needs (see [`GameHost::feature`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Feature {
    /// Reading entities, moving and turning them.
    Entities,
    /// `SetEntityHealth`.
    Health,
    /// `GetPedArmour`, `SetPedArmour`.
    Armour,
    /// Giving, removing and selecting weapons.
    Weapons,
    /// Looking models up and streaming them in.
    Models,
    /// `CreateVehicle`, `CreatePed`, `DeleteEntity`.
    Spawning,
    /// `SetPedIntoVehicle`, `TaskEnterVehicle`.
    EnterVehicle,
    /// Reading and setting the game clock.
    Clock,
    /// Reading and setting the weather.
    Weather,
    /// Feed notifications, help text and subtitles.
    Text,
    /// Map blips at a point or on an entity (`AddBlipForCoord`, `AddBlipForEntity`, their setters).
    Blips,
    /// `SetBlipRoute`: a GPS route to a blip.
    BlipRoutes,
    /// `AddBlipForRadius`: an area on the map.
    RadiusBlips,
    /// Per-frame drawing: markers, 2D and 3D text, rectangles, and projecting world points to the screen.
    Draw,
    /// Reading keys, mouse buttons and controller buttons for key mappings.
    Input,
    /// SixM v0.2: population density multipliers, clearing an area of NPCs and traffic, and the server's removal
    /// of a canceled ambient spawn (`entityCreating`).
    Population,
    /// SixM v0.2: `SetScenarioTypeEnabled`: NPCs using a scenario type scripts turned off are removed.
    Scenarios,
    /// SixM v0.6: `FreezeEntityPosition`: holding an entity (the player's ped too) where it is.
    Freeze,
    /// SixM v0.6: watching another player through the game's camera (`SixM.SpectatePlayer`).
    Spectate,
    /// SixM v0.2 (protocol 18): `AddExplosion`, `AddOwnedExplosion`, and other players' and the server's
    /// explosions.
    Explosions,
    /// SixM v0.2 (protocol 18): `StartScriptFire`, `RemoveScriptFire`, and fires others started.
    Fire,
    /// SixM v0.2 (protocol 18): `StopFireInRange`.
    FireClear,
    /// SixM v0.2 (protocol 18): particle effects (`UseParticleFxAsset`, `StartParticleFx*`, their networked
    /// forms, and others' networked effects).
    Particles,
    /// SixM v0.2: `RequestAnimDict`, `TaskPlayAnim`, `StopAnimTask`, `ClearPedTasks`.
    Animations,
    /// SixM v0.2: `TaskStartScenarioInPlace`, `TaskStartScenarioAtPosition`.
    ScenarioTasks,
    /// SixM v0.2: `AttachEntityToEntity`, `DetachEntity`.
    Attachments,
    /// SixM v0.2: `CreateObject` (props), and the copies of other players' props.
    Objects,
    /// SixM v0.2 (protocol 11): landing gear, rotor speed and VTOL nozzles (`ControlLandingGear`,
    /// `SetHeliBladesSpeed`, `SetVehicleFlightNozzlePosition`), and `IsThisModelAPlane`/`AHeli`.
    Aircraft,
    /// SixM v0.2 (protocol 11): `SetBoatAnchor`, `IsThisModelABoat`.
    Boats,
    /// SixM v0.2 (protocol 11): train speed, cruise speed and station stops, `IsThisModelATrain`.
    Trains,
    /// SixM v0.2 (protocol 15): playing and stopping game sounds (`PlaySoundFrontend`, `PlaySoundFromCoord`,
    /// `PlaySoundFromEntity`, `StopSound`, `HasSoundFinished`, `SetVariableOnSound`), and sounds other players'
    /// scripts play near this one.
    Sounds,
    /// SixM v0.2 (protocol 12): map variants (`RequestIpl`, `RemoveIpl`, `IsIplActive`).
    Ipls,
    /// SixM v0.2 (protocol 12): interiors and their entity sets (`GetInteriorAtCoords`,
    /// `ActivateInteriorEntitySet`, `RefreshInterior`).
    Interiors,
    /// SixM v0.2 (protocol 12): the door system (`AddDoorToSystem`, `DoorSystemSetDoorState`, ...).
    Doors,
    /// SixM v0.2 (protocol 17): the local player's wanted level, the maximum wanted level and police dispatch
    /// (`SetPlayerWantedLevel`, `SetMaxWantedLevel`, `EnableDispatchService`).
    Wanted,
    /// SixM v0.6: capturing the game's screen for a moderator's screenshot request.
    Screenshot,
    /// SixM v0.2 (protocol 25): a vehicle's siren (`SetVehicleSiren`, `SetVehicleHasMutedSirens`).
    Sirens,
    /// SixM v0.2 (protocol 25): headlights and indicators (`SetVehicleLights`, `SetVehicleFullbeam`,
    /// `SetVehicleIndicatorLights`).
    VehicleLights,
    /// SixM v0.2: setting how much ammo a carried weapon has.
    Ammo,
    /// SixM v0.2: bringing the dead local player back where it lies.
    Revive,
    /// SixM v0.5: the on-screen text box (`DisplayOnscreenKeyboard`).
    TextInput,
    /// SixM v0.4 (protocol 31): `SetEntityVelocity` of the local player's ped.
    Velocity,
    /// SixM v0.4 (protocol 31): `SetPlayerModel`: playing as another ped model.
    PlayerModel,
    /// SixM v0.4 (protocol 31): `TaskLeaveVehicle`.
    LeaveVehicle,
    /// SixM v0.4 (protocol 31): `SetPlayerControl`.
    PlayerControl,
    /// SixM v0.4 (protocol 31): getting into vehicles a server script made ([`GameHost::net_entity`]).
    NetVehicles,
    /// SixM v0.4: `DisableControlAction` and its kin.
    Controls,
    /// SixM v0.4 (protocol 35): reading outfits, and dressing the player and script-made peds (`SixM.SetPedOutfit`).
    Clothes,
    /// SixM v0.2 (protocol 38): vehicles' locks, doors, windows, tyres, health and dirt.
    VehicleCondition,
    /// SixM v0.2 (protocol 38): the parts fitted to vehicles (`SetVehicleMod`, `SixM.GetVehicleParts`).
    VehicleParts,
    /// SixM v0.2 (protocol 38): `SetVehicleNumberPlateText`.
    Plates,
    /// SixM v0.2 (protocol 38): dents, read and put back.
    Dents,
    /// SixM v0.2 (protocol 38): `SetVehicleFuelLevel` and the fuel readers.
    Fuel,
    /// SixM v0.4: whether a wall is between the player and a ped, for gamer tags.
    Sight,
}

/// SixM v0.4: the game's controls scripts turned off for a frame. Groups are the game's (0 the player, 1 the camera, 2
/// menus), actions the `GetHashKey` of their `INPUT_` names.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BlockedControls {
    /// Groups that are off as a whole.
    pub all: Vec<i32>,
    /// (group, action, whether related actions go too).
    pub off: Vec<(i32, u32, bool)>,
    /// (group, action) that stay on in a group that is off.
    pub on: Vec<(i32, u32)>,
}

impl Feature {
    pub const ALL: [Feature; 54] = [
        Feature::Entities,
        Feature::Health,
        Feature::Armour,
        Feature::Weapons,
        Feature::Models,
        Feature::Spawning,
        Feature::EnterVehicle,
        Feature::Clock,
        Feature::Weather,
        Feature::Text,
        Feature::Blips,
        Feature::BlipRoutes,
        Feature::RadiusBlips,
        Feature::Draw,
        Feature::Input,
        Feature::Population,
        Feature::Scenarios,
        Feature::Freeze,
        Feature::Spectate,
        Feature::Explosions,
        Feature::Fire,
        Feature::FireClear,
        Feature::Particles,
        Feature::Animations,
        Feature::ScenarioTasks,
        Feature::Attachments,
        Feature::Objects,
        Feature::Aircraft,
        Feature::Boats,
        Feature::Trains,
        Feature::Ipls,
        Feature::Interiors,
        Feature::Doors,
        Feature::Sounds,
        Feature::Wanted,
        Feature::Screenshot,
        Feature::Sirens,
        Feature::VehicleLights,
        Feature::Ammo,
        Feature::Revive,
        Feature::TextInput,
        Feature::Velocity,
        Feature::PlayerModel,
        Feature::LeaveVehicle,
        Feature::PlayerControl,
        Feature::NetVehicles,
        Feature::Controls,
        Feature::Clothes,
        Feature::VehicleCondition,
        Feature::VehicleParts,
        Feature::Plates,
        Feature::Dents,
        Feature::Fuel,
        Feature::Sight,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Feature::Entities => "entities",
            Feature::Health => "health",
            Feature::Armour => "armour",
            Feature::Weapons => "weapons",
            Feature::Models => "models",
            Feature::Spawning => "spawning",
            Feature::EnterVehicle => "enter-vehicle",
            Feature::Clock => "clock",
            Feature::Weather => "weather",
            Feature::Text => "text",
            Feature::Blips => "blips",
            Feature::BlipRoutes => "blip-routes",
            Feature::RadiusBlips => "radius-blips",
            Feature::Draw => "draw",
            Feature::Input => "input",
            Feature::Population => "population",
            Feature::Scenarios => "scenarios",
            Feature::Freeze => "freeze",
            Feature::Spectate => "spectate",
            Feature::Explosions => "explosions",
            Feature::Fire => "fire",
            Feature::FireClear => "fire-clear",
            Feature::Particles => "particles",
            Feature::Screenshot => "screenshot",
            Feature::Animations => "animations",
            Feature::ScenarioTasks => "scenario-tasks",
            Feature::Attachments => "attachments",
            Feature::Objects => "objects",
            Feature::Aircraft => "aircraft",
            Feature::Boats => "boats",
            Feature::Trains => "trains",
            Feature::Ipls => "ipls",
            Feature::Interiors => "interiors",
            Feature::Doors => "doors",
            Feature::Sounds => "sounds",
            Feature::Wanted => "wanted",
            Feature::Sirens => "sirens",
            Feature::VehicleLights => "vehicle-lights",
            Feature::Ammo => "ammo",
            Feature::Revive => "revive",
            Feature::TextInput => "text-input",
            Feature::Velocity => "velocity",
            Feature::PlayerModel => "player-model",
            Feature::LeaveVehicle => "leave-vehicle",
            Feature::PlayerControl => "player-control",
            Feature::NetVehicles => "net-vehicles",
            Feature::Controls => "controls",
            Feature::Clothes => "clothes",
            Feature::VehicleCondition => "vehicle-condition",
            Feature::VehicleParts => "vehicle-parts",
            Feature::Plates => "plates",
            Feature::Dents => "dents",
            Feature::Fuel => "fuel",
            Feature::Sight => "sight",
        }
    }
}

/// SixM v0.2 (protocol 15): a sound the game plays, by handle. Scripts' handles (`GetSoundId`) are 1 to 65535;
/// sounds other players' scripts play here get handles from 65536 up. A handle is used again only after
/// [`GameHost::stop_sound`].
pub type SoundHandle = i32;

/// SixM v0.2 (protocol 15): where a sound plays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SoundSource {
    /// Not in the world: the player hears it as part of the interface (`PlaySoundFrontend`, `PlaySound`).
    Frontend,
    /// At a fixed place.
    Coord([f64; 3]),
    /// On an entity scripts hold a handle for (it moves with it).
    Entity(Entity),
    /// On another player's ped, by server ID; `pos` is where the server last saw them (play there if the host
    /// can't find their ped).
    Player { id: u8, pos: [f64; 3] },
}

/// SixM v0.2 (protocol 15): one sound to play: its name, its sound set (`audioRef`; may be empty), where, and the
/// range scripts gave (0 = the game's default for that sound).
#[derive(Clone, Debug, PartialEq)]
pub struct SoundSpec {
    pub name: String,
    pub set: String,
    pub source: SoundSource,
    pub range: f32,
}

/// SixM v0.2 (protocol 11): what a script asks of a vehicle: its engine, lights and siren, or what only a boat,
/// aircraft or train has.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum VehicleControl {
    /// `ControlLandingGear`: 0 deploy (at once), 1 retract (moving), 2 deploy (moving), 3 retract (at once).
    Gear(u8),
    /// `SetHeliBladesSpeed` (0..1), `SetHeliBladesFullSpeed` (1).
    Rotor(f32),
    /// `SetVehicleFlightNozzlePosition` (0 forward flight .. 1 hover).
    Nozzle(f32),
    /// `SetBoatAnchor`.
    Anchor(bool),
    /// `SetVehicleEngineOn`.
    Engine { on: bool, instantly: bool },
    /// `SetTrainSpeed`, m/s.
    TrainSpeed(f32),
    /// `SetTrainCruiseSpeed`, m/s.
    TrainCruise(f32),
    /// `SetTrainStopsForStations`.
    TrainStops(bool),
    /// SixM v0.2 (protocol 25): `SetVehicleSiren`.
    Siren(bool),
    /// `SetVehicleHasMutedSirens`: the siren's lights without its sound.
    SirenMuted(bool),
    /// `SetVehicleLights`: `revived_proto::light_bits::AUTO`, `OFF` or `ON`.
    Headlights(u8),
    /// `SetVehicleFullbeam`.
    Fullbeam(bool),
    /// `SetVehicleIndicatorLights`.
    Indicator { left: bool, on: bool },
    /// `SetVehicleOnGroundProperly`: back on its wheels where it is, facing the same way.
    OnGround,
}

/// SixM v0.2 (protocol 38): one slot of a vehicle for parts: the game's hash of the slot, and the hashes of what fits it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PartSlot {
    pub slot: u32,
    pub options: Vec<u32>,
}

/// SixM v0.2 (protocol 38): the group a host must serve for an edit of a vehicle.
pub fn edit_feature(e: &Edit) -> Feature {
    match e {
        Edit::Change(Change::Fuel(_)) => Feature::Fuel,
        Edit::Change(_) => Feature::VehicleCondition,
        Edit::Parts(_) => Feature::VehicleParts,
        Edit::Plate(_) => Feature::Plates,
        Edit::Dents(_) => Feature::Dents,
    }
}

impl VehicleControl {
    /// The group a host must serve for it ([`Feature::Entities`] for the engine and for putting it back on its
    /// wheels, which every class has).
    pub fn feature(&self) -> Feature {
        match self {
            VehicleControl::Gear(_) | VehicleControl::Rotor(_) | VehicleControl::Nozzle(_) => Feature::Aircraft,
            VehicleControl::Anchor(_) => Feature::Boats,
            VehicleControl::Engine { .. } | VehicleControl::OnGround => Feature::Entities,
            VehicleControl::TrainSpeed(_) | VehicleControl::TrainCruise(_) | VehicleControl::TrainStops(_) => Feature::Trains,
            VehicleControl::Siren(_) | VehicleControl::SirenMuted(_) => Feature::Sirens,
            VehicleControl::Headlights(_) | VehicleControl::Fullbeam(_) | VehicleControl::Indicator { .. } => Feature::VehicleLights,
        }
    }
}

/// SixM v0.2 (protocol 18): an explosion for the game to make.
#[derive(Clone, Debug, PartialEq)]
pub struct Explosion {
    /// The game's explosion type (`AddExplosion`'s `explosionType`).
    pub kind: u16,
    pub pos: [f64; 3],
    pub scale: f32,
    pub audible: bool,
    pub invisible: bool,
    pub shake: f32,
    /// Shown and heard only: another player's explosion, whose damage that player's game deals and reports.
    pub no_damage: bool,
    /// `AddOwnedExplosion`: the ped it is blamed on (a script entity or [`LOCAL_PED`]).
    pub owner: Option<Entity>,
}

/// SixM v0.2 (protocol 18): where a particle effect plays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FxAt {
    /// At a world position.
    World,
    /// On an entity scripts know ([`LOCAL_PED`] or one they made), offset by the effect's `pos`.
    Entity(Entity),
    /// On another player's ped (a networked effect from that player), offset by `pos`.
    Player(u8),
}

/// SixM v0.2 (protocol 18): a particle effect for the game to play.
#[derive(Clone, Debug, PartialEq)]
pub struct Ptfx {
    /// joaat hashes of the effect asset (`UseParticleFxAsset`) and the effect name.
    pub asset: u32,
    pub effect: u32,
    pub at: FxAt,
    /// The world position, or the offset from the entity.
    pub pos: [f64; 3],
    /// Degrees.
    pub rot: [f32; 3],
    pub scale: f32,
    /// Mirrored axes, as [`revived_net::proto::effects::ptfx_axis`].
    pub axis: u8,
    /// Plays until stopped (`StartParticleFxLooped*`); else once.
    pub looped: bool,
}

/// Why a host didn't do what a script asked.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostError {
    /// Turned off on this game (build mismatch, a game function not found) or not implemented by this host.
    Unsupported(String),
    /// Not possible now (no such entity, model not loaded, pool full...). FiveM fails these quietly.
    Failed(String),
}

impl HostError {
    pub fn unsupported(why: impl Into<String>) -> Self {
        HostError::Unsupported(why.into())
    }
    pub fn failed(why: impl Into<String>) -> Self {
        HostError::Failed(why.into())
    }
}

impl std::fmt::Display for HostError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HostError::Unsupported(w) => write!(f, "not supported on this game: {w}"),
            HostError::Failed(w) => f.write_str(w),
        }
    }
}

pub type HostResult<T> = Result<T, HostError>;

/// SixM v0.5: a text box to show ([`GameHost::open_text_box`]). `max` counts UTF-16 units; `text` fits it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextBoxSpec {
    pub title: String,
    pub text: String,
    pub max: usize,
    /// Show dots for what is typed.
    pub password: bool,
}

/// SixM v0.5: how a text box ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextBoxEnd {
    /// Enter: what the player typed.
    Accepted(String),
    /// Esc (no reason), or why it closed on its own.
    Cancelled(String),
}

/// The weather as the game blends it: from, to (32-bit name hashes) and how far (0..1).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Weather {
    pub from: u32,
    pub to: u32,
    pub blend: f32,
}

/// SixM v0.2: FiveM's per-frame population density multipliers as scripts set them this frame: 0 = none, 1 = the
/// game's own (the default). The game resets them every frame, so a script sets them in every frame it wants
/// them; the lowest value set in a frame counts.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Density {
    /// Pedestrians walking about (`SetPedDensityMultiplierThisFrame`).
    pub peds: f32,
    /// NPCs at scenario points (`SetScenarioPedDensityMultiplierThisFrame`).
    pub scenario_peds: f32,
    /// Moving traffic (`SetRandomVehicleDensityMultiplierThisFrame`, `SetVehicleDensityMultiplierThisFrame`).
    pub vehicles: f32,
    /// Parked cars (`SetParkedVehicleDensityMultiplierThisFrame`, `SetVehicleDensityMultiplierThisFrame`).
    pub parked: f32,
}

impl Default for Density {
    fn default() -> Self {
        Density { peds: 1.0, scenario_peds: 1.0, vehicles: 1.0, parked: 1.0 }
    }
}

/// SixM v0.2: what `ClearArea` and its variants remove: the game's own NPCs and cars (never players, their
/// bodies, script entities or copies of another player's NPCs) within `radius` metres of `pos`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClearArea {
    pub pos: [f64; 3],
    pub radius: f32,
    pub peds: bool,
    pub vehicles: bool,
}

/// A map blip handle, chosen by the script runtime (from [`FIRST_BLIP`] up, never reused while it runs). 0 = none.
pub type Blip = i64;

/// Blip handles start here.
pub const FIRST_BLIP: Blip = 0x1_0000;

/// Where a blip sits.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum BlipAt {
    /// A fixed point (`AddBlipForCoord`).
    Coord([f64; 3]),
    /// On an entity, following it (`AddBlipForEntity`). The host moves it.
    Entity(Entity),
    /// An area: centre and radius in metres (`AddBlipForRadius`).
    Radius([f64; 3], f32),
}

/// A blip as scripts set it. Sprites and colours are FiveM's numbers (GTA V's blip ids); a host maps
/// them to the game's own blip types and colour styles as well as it can (see `docs/sixm/scripting.md`).
#[derive(Clone, Debug, PartialEq)]
pub struct BlipInfo {
    pub at: BlipAt,
    pub sprite: i32,
    pub colour: i32,
    pub scale: f32,
    pub alpha: u8,
    pub short_range: bool,
    pub route: bool,
    pub route_colour: i32,
    pub flashes: bool,
    /// `SetBlipDisplay`'s value (FiveM: 2 = map and minimap, 3 = map only, 5 = minimap only...).
    pub display: i32,
    /// The name shown on the map (`BeginTextCommandSetBlipName`); empty = the game's default.
    pub name: String,
}

impl BlipInfo {
    pub fn new(at: BlipAt) -> Self {
        BlipInfo { at, sprite: 1, colour: 0, scale: 1.0, alpha: 255, short_range: false, route: false, route_colour: 0, flashes: false, display: 2, name: String::new() }
    }
}

/// A point on screen: a normalised screen position (0,0 top-left .. 1,1 bottom-right), or a world point
/// projected to the screen plus an offset (FiveM's `SetDrawOrigin`). A host skips a world point behind
/// the camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Anchor {
    Screen([f32; 2]),
    World([f64; 3], [f32; 2]),
}

/// How text lines up on its x.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Left,
    Centre,
    /// Right edge at the wrap's right end (FiveM's `SetTextRightJustify`).
    Right,
}

/// Text style, as FiveM's `SetText*` natives set it for the next text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextStyle {
    pub font: i32,
    /// `SetTextScale`'s size (FiveM's second argument), 1.0 = about 1/20 of the screen's height.
    pub scale: f32,
    pub rgba: [u8; 4],
    pub align: Align,
    /// Left and right ends a line may use (0..1).
    pub wrap: [f32; 2],
    pub outline: bool,
    pub shadow: bool,
}

impl Default for TextStyle {
    fn default() -> Self {
        TextStyle { font: 0, scale: 0.35, rgba: [255, 255, 255, 255], align: Align::Left, wrap: [0.0, 1.0], outline: false, shadow: false }
    }
}

/// A `DrawMarker` call: FiveM's argument meanings.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Marker {
    /// FiveM's marker type (0 = upside-down cone, 1 = cylinder, 2 = chevron, 20s = arrows, 25-27 = rings...).
    pub kind: i32,
    pub pos: [f64; 3],
    pub dir: [f32; 3],
    pub rot: [f32; 3],
    pub scale: [f32; 3],
    pub rgba: [u8; 4],
    pub bob: bool,
    pub face_camera: bool,
    pub rotate: bool,
}

/// How a line or area is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stroke {
    Open,
    /// The last point is joined to the first.
    Closed,
    /// The area inside; the corners must go round it once without the line crossing itself.
    Filled,
}

/// One thing to draw this frame.
#[derive(Clone, Debug, PartialEq)]
pub enum Draw {
    Marker(Marker),
    /// `EndTextCommandDisplayText` at `at` (x, y as FiveM: the text's left, or centre with [`Align::Centre`]).
    Text { text: String, at: Anchor, style: TextStyle },
    /// `DrawRect`: centre and size, normalised.
    Rect { at: Anchor, size: [f32; 2], rgba: [u8; 4] },
    /// SixM v0.5: `DrawSprite` with an in-world page's texture: centre and size, normalised, turned `heading`
    /// degrees clockwise. `surface` is its picture in [`sixm_nui::surface::Surfaces`].
    Sprite { surface: u32, at: Anchor, size: [f32; 2], heading: f32, rgba: [u8; 4] },
    /// SixM v0.5: `DrawSpritePoly` with an in-world page's texture: a triangle in the world, seen from the side
    /// its corners go round counter-clockwise, and where each corner is on the page (0..1, top left first).
    SpritePoly { surface: u32, corners: [[f64; 3]; 3], uv: [[f32; 2]; 3], rgba: [u8; 4] },
    /// SixM v0.4: a line or area in the world. What lies behind the camera is cut off.
    Path { points: Vec<[f64; 3]>, rgba: [u8; 4], how: Stroke },
    /// SixM v0.4: a line or area on the screen: normalised steps from `at`.
    Shape { at: Anchor, points: Vec<[f32; 2]>, rgba: [u8; 4], how: Stroke },
}

/// What a key mapping listens to (FiveM's input mappers, docs.fivem.net "input mapper parameter ids").
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Mapper {
    Keyboard,
    MouseButton,
    MouseWheel,
    PadDigitalButton,
}

impl Mapper {
    /// FiveM's mapper name, uppercase.
    pub fn name(self) -> &'static str {
        match self {
            Mapper::Keyboard => "KEYBOARD",
            Mapper::MouseButton => "MOUSE_BUTTON",
            Mapper::MouseWheel => "MOUSE_WHEEL",
            Mapper::PadDigitalButton => "PAD_DIGITALBUTTON",
        }
    }
}

/// A key, mouse button or controller button: its mapper and FiveM's parameter name (uppercase, such as
/// `E`, `F5`, `MOUSE_LEFT`, `RUP_INDEX`).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Key {
    pub mapper: Mapper,
    pub name: String,
}

/// What client scripts may ask of the game. The game client implements it; every call happens on the thread
/// that runs [`crate::ClientScripts::tick`] and [`crate::ClientScripts::on_link_event`], and must be cheap
/// (a host on another thread than the game answers from a snapshot and queues actions).
/// SixM v0.6: a captured screen: `width * height` pixels, 3 bytes each (red, green, blue), top row first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// SixM v0.2: the local player's body as the game itself last read it. Unlike [`GameHost::entity`] it never shows a
/// change that is still on its way to the game.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LocalBody {
    /// In the game's own units, up to `max_health`.
    pub health: f32,
    pub max_health: f32,
    /// Armour and its maximum in the game's units; `None` when this game's can't be read.
    pub armour: Option<(f32, f32)>,
    /// Dying or dead.
    pub dead: bool,
    /// The weapon in hand, 0 for none.
    pub held: u32,
    /// Weapons carried and their ammo; `None` while the inventory can't be read.
    pub weapons: Option<BTreeMap<u32, u16>>,
    /// The newest [`GameHost::last_write`] the game had carried out when it was read.
    pub seen: u64,
}

/// The game as the client scripts' natives reach it. Every call has a default that says "not here".
pub trait GameHost {
    /// SixM v0.2: the local player's body, alive or dead; `None` while there is none to read.
    fn local_body(&self) -> Option<LocalBody> {
        None
    }

    /// SixM v0.2: a number that rises with everything asked of the game, for [`LocalBody::seen`].
    fn last_write(&self) -> u64 {
        0
    }

    /// SixM v0.2: sets the rounds `ped` carries for a weapon it has.
    fn set_ammo(&mut self, _ped: Entity, _weapon: u32, _ammo: i32) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// SixM v0.2: brings the dead local player back to life where it lies.
    fn revive_local(&mut self) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// The local player as it is now, or `None` when not in the world (loading, menus).
    fn local_player(&self) -> Option<PlayerState>;

    /// Called once at the start of every [`crate::ClientScripts::tick`], before scripts run.
    fn begin_frame(&mut self) {}

    /// Whether a group of natives works on this game: `Err(why)` turns it off with that reason. The default
    /// serves reading and moving the local ped (through [`GameHost::local_player`] and
    /// [`GameHost::teleport`]) and nothing else.
    fn feature(&self, f: Feature) -> Result<(), String> {
        match f {
            Feature::Entities => Ok(()),
            _ => Err("this game host doesn't implement it".into()),
        }
    }

    /// An entity as it is now; `None` if there's no such entity (or it's gone).
    fn entity(&self, e: Entity) -> Option<EntityInfo> {
        if e != LOCAL_PED {
            return None;
        }
        self.local_player().map(|s| EntityInfo {
            kind: EntityKind::Ped,
            model: u64::from(s.model),
            pos: s.pos,
            heading: f64::from(s.heading).to_degrees().rem_euclid(360.0),
            health: i32::from(s.health),
            max_health: 100,
            armour: i32::from(s.armor),
            vehicle: 0,
            weapon: s.weapon,
            upright: 1.0,
        })
    }

    /// Moves the local player (`SetEntityCoords(PlayerPedId(), ...)`). Returns false if it can't now.
    fn teleport(&mut self, _pos: [f64; 3]) -> bool {
        false
    }

    /// Shows a line in this player's chat box.
    fn chat_line(&mut self, _text: &str) {}

    /// Empties this player's chat box.
    fn clear_chat(&mut self) {}

    /// Sends a `/command` line to the server as if this player had typed it (a client script's `ExecuteCommand` no
    /// client script answers).
    fn send_command(&mut self, _line: &str) {}

    /// `SetEntityCoords`. The default moves the local ped with [`GameHost::teleport`].
    fn set_coords(&mut self, e: Entity, pos: [f64; 3]) -> HostResult<()> {
        if e != LOCAL_PED {
            return Err(HostError::unsupported("only the local player's ped can be moved by this host"));
        }
        if self.teleport(pos) {
            Ok(())
        } else {
            Err(HostError::failed("the player isn't in the world"))
        }
    }

    /// `SetEntityHeading`, degrees.
    fn set_heading(&mut self, _e: Entity, _degrees: f64) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// SixM v0.6: `FreezeEntityPosition`: holds the entity where it is (`on`) or lets it go. While held,
    /// `SetEntityCoords` moves it at once to the new place (no long teleport for the local ped) and holds it there.
    fn freeze(&mut self, _e: Entity, _on: bool) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// SixM v0.4 (protocol 31): a teleport of the local player still waits for the world at its place. False again
    /// once the player is there or the game gave up.
    fn travelling(&self) -> bool {
        false
    }

    /// SixM v0.4 (protocol 31): `SetEntityVelocity`, in metres a second.
    fn set_velocity(&mut self, _e: Entity, _vel: [f64; 3]) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// SixM v0.4 (protocol 31): starts to make the local player a ped of `model` (the low 32 bits do), or its own
    /// character again (`None`). [`GameHost::local_player`] shows when it is done.
    fn set_player_model(&mut self, _model: Option<u64>) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// SixM v0.4 (protocol 31): a model change is still under way.
    fn changing_model(&self) -> bool {
        false
    }

    /// SixM v0.4 (protocol 35): a number that is another one whenever the local player has another body (it came back to
    /// life, or changed its model): a new body wears its own clothes.
    fn body_id(&self) -> u64 {
        0
    }

    /// SixM v0.4 (protocol 35): the items a ped wears, as the game read them from the body it has now; another player's
    /// ped ([`remote_ped`]) as that player's game reported them. `None`: not read yet. After [`GameHost::dress_end`]
    /// says an outfit is on, this is what the ped wears since.
    fn outfit(&self, _ped: Entity) -> HostResult<Option<Vec<Item>>> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// SixM v0.4 (protocol 35): puts `items` on the local player or a script-made ped, in place of everything it wears.
    /// The number is for [`GameHost::dress_end`].
    fn dress(&mut self, _ped: Entity, _items: &[Item]) -> HostResult<u64> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// SixM v0.4 (protocol 35): what came of a [`GameHost::dress`], once: the items this game doesn't have (with all of
    /// them, the ped wears what it wore), or why nothing was put on.
    fn dress_end(&mut self, _ticket: u64) -> Option<Result<Vec<u32>, String>> {
        None
    }

    /// SixM v0.4 (protocol 31): `TaskLeaveVehicle` out of whatever `ped` sits in, with FiveM's flags.
    fn leave_vehicle(&mut self, _ped: Entity, _flags: u32) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// SixM v0.4 (protocol 31): `SetPlayerControl` of the local player.
    fn set_player_control(&mut self, _on: bool, _flags: u32) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// SixM v0.4 (protocol 31): this game's entity behind a network ID of the player's routing bucket.
    fn net_entity(&self, _net: revived_net::proto::NetId) -> Option<Entity> {
        None
    }

    /// SixM v0.6: whether [`GameHost::freeze`] holds the entity.
    fn frozen(&self, _e: Entity) -> bool {
        false
    }

    /// SixM v0.6: watches player `target` (a server ID) through the camera, or the local player again (`None`).
    fn spectate(&mut self, _target: Option<u8>) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// SixM v0.6: the player [`GameHost::spectate`] watches.
    fn spectating(&self) -> Option<u8> {
        None
    }

    /// `GetNuiCursorPosition`: the mouse cursor in pixels from the game window's top left corner, if it can be read.
    fn cursor_position(&self) -> Option<(i32, i32)> {
        None
    }

    /// SixM v0.6: what the player sees now, for a screenshot a server operator asked for (the player is told).
    fn capture_screen(&mut self) -> HostResult<Frame> {
        Err(HostError::unsupported("this game host can't capture the screen"))
    }

    /// `SetEntityHealth`, in the units `entity().health` reads.
    fn set_health(&mut self, _e: Entity, _health: i32) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// `SetPedArmour`.
    fn set_armour(&mut self, _ped: Entity, _armour: i32) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// `GiveWeaponToPed`: adds the weapon (if missing) with `ammo`, and puts it in hand if `equip`.
    fn give_weapon(&mut self, _ped: Entity, _weapon: u32, _ammo: i32, _equip: bool) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// `RemoveWeaponFromPed`.
    fn remove_weapon(&mut self, _ped: Entity, _weapon: u32) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// `RemoveAllPedWeapons`.
    fn remove_all_weapons(&mut self, _ped: Entity) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// `HasPedGotWeapon`.
    fn has_weapon(&self, _ped: Entity, _weapon: u32) -> HostResult<bool> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// `SetCurrentPedWeapon`: puts a weapon the ped has in hand.
    fn select_weapon(&mut self, _ped: Entity, _weapon: u32) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// A model by hash (64-bit, or the low 32 bits of one). `Ok(None)`: the game has no such model.
    fn model(&self, _hash: u64) -> HostResult<Option<ModelInfo>> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// A model by the name the game shows for it (vehicles), where the host knows names.
    fn model_by_name(&self, _name: &str) -> HostResult<Option<u64>> {
        Err(HostError::unsupported("this game host doesn't know model names"))
    }

    /// `RequestModel`: starts streaming it in, and holds it until [`GameHost::release_model`].
    fn request_model(&mut self, _hash: u64) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// `SetModelAsNoLongerNeeded`.
    fn release_model(&mut self, _hash: u64) {}

    /// `CreateVehicle`: the model must be loaded. The handle is valid at once; `DoesEntityExist` may stay false
    /// for a frame or two while the game makes it.
    fn create_vehicle(&mut self, _model: u64, _pos: [f64; 3], _heading: f64) -> HostResult<Entity> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// `CreatePed`, as [`GameHost::create_vehicle`].
    fn create_ped(&mut self, _model: u64, _pos: [f64; 3], _heading: f64) -> HostResult<Entity> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// `DeleteEntity`: only entities scripts created (never the player's ped or the game's own).
    fn delete_entity(&mut self, _e: Entity) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// `SetPedIntoVehicle` (`warp`) or `TaskEnterVehicle`. `seat`: -1 driver, 0 front passenger, 1.. the rest.
    fn enter_vehicle(&mut self, _ped: Entity, _vehicle: Entity, _seat: i32, _warp: bool) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// SixM v0.2: which entities the runtime made are this game's copies of network entities, whenever that changed.
    /// What [`GameHost::net_entity`] answers from.
    fn networked(&mut self, _all: &BTreeMap<revived_net::proto::NetId, Entity>) {}

    /// SixM v0.2: where a vehicle, ped or prop the runtime made is and how it moves; `None` while the game has none.
    fn motion(&self, _e: Entity) -> Option<Motion> {
        None
    }

    /// SixM v0.2: puts such an entity at `m` at once. The game's physics goes on from there.
    fn place(&mut self, _e: Entity, _m: &Motion) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// SixM v0.2: once a frame, every entity another player's game moves and where it is now. An entity no longer
    /// in the list is the local game's again.
    fn follow(&mut self, _all: &[(Entity, Motion)]) {}

    /// SixM v0.2: once a frame, the network vehicles other players drive: (server ID, vehicle). The game shows
    /// that player in this vehicle and moves it by the player's own state, not by [`GameHost::follow`], instead of
    /// making a car for them.
    fn net_drivers(&mut self, _all: &[(u8, Entity)]) {}

    /// SixM v0.2: gets `ped` out of `vehicle` at once, onto the ground beside it.
    fn eject(&mut self, _ped: Entity, _vehicle: Entity) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// SixM v0.2: brings a vehicle in line with what its owner reported (engine, lights, siren, gear, rotors...).
    fn set_vehicle_state(&mut self, _veh: Entity, _class: u8, _ext: &revived_net::proto::VehicleExt) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// The game clock: [hours, minutes, seconds].
    fn clock(&self) -> HostResult<[u8; 3]> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// Sets the game clock and holds it against the server's clock sync until [`GameHost::release_clock`].
    fn set_clock(&mut self, _hms: [u8; 3]) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// Hands the clock back to the server's clock sync (`NetworkClearClockTimeOverride`).
    fn release_clock(&mut self) {}

    /// The weather now.
    fn weather(&self) -> HostResult<Weather> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// Changes the weather to `hash` over `seconds` (0 = at once) and holds it against the server's weather sync
    /// until [`GameHost::release_weather`]. `Failed` if the game has no such weather type.
    fn set_weather(&mut self, _hash: u32, _seconds: f32) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// Lets the weather cycle again and follow the server's weather sync.
    fn release_weather(&mut self) {}

    /// A feed notification (`EndTextCommandThefeedPostTicker`), plain text.
    fn notify(&mut self, _text: &str) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// Help text (`EndTextCommandDisplayHelp`), shown for `ms` (FiveM's -1 = about 5 s; 0 = this frame only).
    fn help_text(&mut self, _text: &str, _ms: i32) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// A subtitle at the bottom of the screen (`EndTextCommandPrint`) for `ms`; a new one replaces it.
    fn subtitle(&mut self, _text: &str, _ms: i32) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// Creates blip `id`, or brings it in line with `info` if it exists.
    fn set_blip(&mut self, _id: Blip, _info: &BlipInfo) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// Takes blip `id` off the map. Unknown ids are ignored.
    fn remove_blip(&mut self, _id: Blip) {}

    /// Called once at the end of every tick with what scripts drew in it (often nothing). FiveM's draw
    /// natives last one frame: the host shows these until the next call.
    fn draw(&mut self, _items: &[Draw]) {}

    /// SixM v0.4: called once at the end of every tick with the controls scripts turned off in it ([`Feature::Controls`];
    /// mostly none). The host keeps them off until the next call, and gives them back when that says so or never comes.
    fn block_controls(&mut self, _blocked: &BlockedControls) {}

    /// Where a world point is on screen (0..1 each way), `None` when it's behind the camera or off screen,
    /// or the host can't tell (`GetScreenCoordFromWorldCoord`).
    fn world_to_screen(&self, _pos: [f64; 3]) -> Option<[f32; 2]> {
        None
    }

    /// SixM v0.4: where the camera is, if the host can tell.
    fn camera_pos(&self) -> Option<[f64; 3]> {
        None
    }

    /// SixM v0.4 ([`Feature::Sight`]): the peds to keep asking the game about, until the next call. Called when they change.
    fn watch(&mut self, _peds: &BTreeSet<Entity>) {}

    /// SixM v0.4: whether a wall hides a watched ped. `false` while the host can't tell.
    fn behind_wall(&self, _ped: Entity) -> bool {
        false
    }

    /// SixM v0.2 (protocol 11): a vehicle's class (`revived_proto::veh_class`) and its boat, aircraft or train
    /// state as the game has it now.
    fn vehicle_class_state(&self, _veh: Entity) -> HostResult<(u8, revived_net::proto::VehicleExt)> {
        Err(HostError::unsupported("this game host doesn't read vehicle classes"))
    }

    /// SixM v0.2 (protocol 11): change a boat, aircraft or train ([`VehicleControl`]).
    fn control_vehicle(&mut self, _veh: Entity, _c: VehicleControl) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't control boats, aircraft or trains"))
    }

    /// SixM v0.2 (protocol 38): how a vehicle is, as the game last read it; what it can't read is `None` in it. `None`:
    /// nothing read yet.
    fn car(&self, _veh: Entity) -> HostResult<Option<Sheet>> {
        Err(HostError::unsupported("this game host doesn't read vehicles' damage"))
    }

    /// SixM v0.2 (protocol 38): does something to a vehicle. [`GameHost::car`] shows it once the game did.
    fn edit_car(&mut self, _veh: Entity, _edit: &Edit) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't change vehicles' damage"))
    }

    /// SixM v0.2 (protocol 38): the slots a vehicle takes parts in, and what fits each. `None`: asked for, not read yet.
    fn part_slots(&mut self, _veh: Entity) -> HostResult<Option<Vec<PartSlot>>> {
        Err(HostError::unsupported("this game host doesn't know what fits vehicles"))
    }

    /// SixM v0.2 (protocol 38): the car the player drives that scripts and the server have no entity for: a number that
    /// is another one for another car, its model, and how it is.
    fn own_car(&self) -> Option<(u64, u32, Sheet)> {
        None
    }

    /// SixM v0.2 (protocol 38): the plate and dents of such a car of player `id`, whenever they change; `None`: they are gone.
    fn player_car(&mut self, _id: u8, _car: Option<&revived_net::netview::PlayerCar>) {}

    /// SixM v0.2 (protocol 25): whether this player's long guns show on its back, here and to others
    /// (`SixM.ShowBackWeapons`).
    fn show_back_weapons(&mut self, _on: bool) {}

    /// SixM v0.4: SixM's own name tags over other players (`SixM.ShowNameTags`).
    fn show_name_tags(&mut self, _on: bool) {}

    /// SixM v0.2 (protocol 11): the class of a vehicle model (`IsThisModelAPlane` and the others).
    fn model_class(&self, _model: u64) -> HostResult<u8> {
        Err(HostError::unsupported("this game host doesn't know model classes"))
    }

    /// SixM v0.2 (protocol 17): the local player's wanted level as its game has it now (0..=6).
    fn wanted_level(&self) -> HostResult<u8> {
        Err(HostError::unsupported("this game host doesn't read wanted levels"))
    }

    /// SixM v0.2 (protocol 17): give the local player wanted level `level` (0 clears it). The caller has capped it
    /// at the scripts' and the server's maximum.
    fn set_wanted_level(&mut self, _level: u8) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't set wanted levels"))
    }

    /// SixM v0.2 (protocol 17): the limits client scripts set for this game: the maximum wanted level and the
    /// dispatch services that are off (bit n = service n). The host applies them on top of the server's rules for
    /// the player's routing bucket (the lower maximum, every service either turns off).
    fn set_wanted_limits(&mut self, _max: u8, _dispatch_off: u32) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't change wanted limits"))
    }

    /// Whether a key, mouse button or controller button is held now, for key mappings. A host answers
    /// false while the game isn't in front or the player is typing or in a SixM menu.
    fn key_down(&self, _key: &Key) -> HostResult<bool> {
        Err(HostError::unsupported("this game host doesn't read input"))
    }

    /// SixM v0.5: shows a text box over the game and gives it the keyboard ([`Feature::TextInput`]). One at a time:
    /// the caller closes the last one first.
    fn open_text_box(&mut self, _spec: &TextBoxSpec) -> HostResult<()> {
        Err(HostError::unsupported("this game host has no text box"))
    }

    /// SixM v0.5: how the open text box ended, once it has. The caller then closes it.
    fn poll_text_box(&mut self) -> Option<TextBoxEnd> {
        None
    }

    /// SixM v0.5: takes the text box down, if one is up. The keyboard goes back to the game, or to the browser page
    /// that asked for it (`to_page`).
    fn close_text_box(&mut self, _to_page: bool) {}

    /// SixM v0.5: the game's pause menu is open.
    fn pause_menu(&self) -> bool {
        false
    }

    /// SixM v0.5: the game's language by GTA's number (0 American English ... 12 Simplified Chinese), or the
    /// system's while the game's isn't known.
    fn language(&self) -> i32 {
        self.system_language()
    }

    /// SixM v0.5: the system's language by the same numbers.
    fn system_language(&self) -> i32 {
        0
    }

    /// SixM v0.2 (protocol 18): makes an explosion ([`Feature::Explosions`]).
    fn add_explosion(&mut self, _e: &Explosion) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// Starts a script fire ([`Feature::Fire`]) and returns the host's number for it.
    fn start_fire(&mut self, _pos: [f64; 3], _children: u8, _gas: bool) -> HostResult<u32> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// Puts out a fire [`GameHost::start_fire`] started. Unknown numbers are ignored.
    fn remove_fire(&mut self, _fire: u32) {}

    /// Puts out every fire within `radius` of `pos`, the game's own too ([`Feature::FireClear`]).
    fn stop_fire_in_range(&mut self, _pos: [f64; 3], _radius: f32) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// Starts loading a particle effect asset ([`Feature::Particles`]).
    fn request_ptfx_asset(&mut self, _asset: u32) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    fn ptfx_asset_loaded(&self, _asset: u32) -> HostResult<bool> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    fn release_ptfx_asset(&mut self, _asset: u32) {}

    /// Plays a particle effect. A host may load the asset itself and play once it is in: effects of other players
    /// arrive without a request. A looped one returns the host's number for
    /// [`GameHost::stop_ptfx`] (a one-shot returns 0).
    fn start_ptfx(&mut self, _fx: &Ptfx) -> HostResult<u32> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// Stops a looped effect. Unknown numbers are ignored.
    fn stop_ptfx(&mut self, _fx: u32) {}

    /// SixM v0.2 (protocol 15): plays a sound under `id` (a handle not playing now).
    fn play_sound(&mut self, _id: SoundHandle, _sound: &SoundSpec) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't play sounds"))
    }

    /// SixM v0.2 (protocol 15): stops sound `id` and frees its handle. Nothing happens for a handle not playing.
    fn stop_sound(&mut self, _id: SoundHandle) {}

    /// SixM v0.2 (protocol 15): whether sound `id` has ended on its own (or was never played). An error: the host
    /// can't tell.
    fn sound_finished(&self, _id: SoundHandle) -> HostResult<bool> {
        Err(HostError::unsupported("this game host doesn't play sounds"))
    }

    /// SixM v0.2 (protocol 15): sets a sound's variable (`SetVariableOnSound`), such as a siren's pitch.
    fn set_sound_variable(&mut self, _id: SoundHandle, _name: &str, _value: f32) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't play sounds"))
    }

    /// SixM v0.2: streams an animation dictionary in (`RequestAnimDict`).
    fn request_anim_dict(&mut self, _dict: &str) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't play animations"))
    }

    /// Whether an animation dictionary is in memory (`HasAnimDictLoaded`).
    fn anim_dict_loaded(&self, _dict: &str) -> HostResult<bool> {
        Err(HostError::unsupported("this game host doesn't play animations"))
    }

    /// Lets a dictionary go (`RemoveAnimDict`).
    fn remove_anim_dict(&mut self, _dict: &str) {}

    /// `TaskPlayAnim` on the local ped, a script ped or another player's ped ([`remote_ped`]). A host may wait
    /// for the dictionary to load before it plays (other players' animations arrive without a request).
    fn play_anim(&mut self, _ped: Entity, _anim: &AnimPlay) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't play animations"))
    }

    /// `StopAnimTask`.
    fn stop_anim(&mut self, _ped: Entity, _dict: &str, _name: &str, _blend_out: f32) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't play animations"))
    }

    /// `ClearPedTasks` (0), `ClearPedTasksImmediately` (1), `ClearPedSecondaryTask` (2).
    fn clear_tasks(&mut self, _ped: Entity, _how: u8) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't clear tasks"))
    }

    /// `TaskStartScenarioInPlace`, `TaskStartScenarioAtPosition`.
    fn start_scenario(&mut self, _ped: Entity, _s: &ScenarioPlay) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't start scenarios"))
    }

    /// `AttachEntityToEntity`.
    fn attach(&mut self, _e: Entity, _a: &AttachTo) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't attach entities"))
    }

    /// `DetachEntity` (`revived_proto::anim::detach_flags`).
    fn detach(&mut self, _e: Entity, _flags: u8) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't attach entities"))
    }

    /// `CreateObject`: a prop of a loaded object model. Deleted with [`GameHost::delete_entity`].
    fn create_object(&mut self, _model: u64, _pos: [f64; 3], _heading: f64) -> HostResult<Entity> {
        Err(HostError::unsupported("this game host doesn't make objects"))
    }

    /// SixM v0.2 (protocol 12): whether IPL (map variant) `name` is loaded (`IsIplActive`).
    fn ipl_active(&self, _name: &str) -> HostResult<bool> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// Loads (`RequestIpl`) or unloads (`RemoveIpl`) IPL `name`. `Failed` if the game has no such IPL.
    fn set_ipl(&mut self, _name: &str, _active: bool) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// The interior at a point (`GetInteriorAtCoords`), 0 if there is none there or it isn't loaded.
    fn interior_at(&self, _pos: [f64; 3]) -> HostResult<i64> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// Whether entity set `name` of `interior` is on (`IsInteriorEntitySetActive`).
    fn entity_set_active(&self, _interior: i64, _name: &str) -> HostResult<bool> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// Turns entity set `name` of `interior` on or off (`ActivateInteriorEntitySet`, `DeactivateInteriorEntitySet`).
    /// It shows after [`GameHost::refresh_interior`].
    fn set_entity_set(&mut self, _interior: i64, _name: &str, _active: bool) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// `RefreshInterior`.
    fn refresh_interior(&mut self, _interior: i64) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// `AddDoorToSystem`: door `hash` is the door of `model` nearest `pos`, unlocked. A hash added again moves.
    fn add_door(&mut self, _hash: u32, _model: u32, _pos: [f64; 3]) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// `RemoveDoorFromSystem`. Unknown hashes are `Failed`.
    fn remove_door(&mut self, _hash: u32) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// Door `hash`'s lock state (`DoorSystemGetDoorState`, numbered as `revived_proto::map::door_state`) and open
    /// ratio (`DoorSystemGetOpenRatio`), `None` if it isn't in the door system.
    fn door(&self, _hash: u32) -> HostResult<Option<(u8, f32)>> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// `DoorSystemSetDoorState`. `Failed` if the door isn't in the door system.
    fn set_door_state(&mut self, _hash: u32, _state: u8) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// `DoorSystemSetOpenRatio`, -1..1. `Failed` if the door isn't in the door system.
    fn set_door_ratio(&mut self, _hash: u32, _ratio: f32) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't implement it"))
    }

    /// SixM v0.2: this frame's density multipliers. Called at the end of a tick whenever they differ from the
    /// last call (so once with the default when scripts stop setting them).
    fn set_density(&mut self, _d: Density) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't control population"))
    }

    /// SixM v0.2: `ClearArea`, `ClearAreaOfPeds`, `ClearAreaOfVehicles`: once, now.
    fn clear_area(&mut self, _c: ClearArea) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't control population"))
    }

    /// SixM v0.2: the scenario types (name hashes) scripts turned off, all of them, whenever that changes.
    fn set_scenarios_off(&mut self, _types: &BTreeSet<u32>) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't control scenarios"))
    }

    /// SixM v0.2: `SetScenarioGroupEnabled`. No host maps scenario groups yet.
    fn set_scenario_group(&mut self, _group: u32, _enabled: bool) -> HostResult<()> {
        Err(HostError::unsupported("GTA VI's scenario groups aren't mapped for build 1.0.2.1 yet"))
    }

    /// SixM v0.2: the server's scripts canceled one of this game's ambient NPCs or cars (`entityCreating`): `kind`
    /// and `key` as this game reported it (kind 0 vehicle, 1 ped). Only an ambient host gets this.
    fn remove_ambient(&mut self, _kind: u8, _key: u16) -> HostResult<()> {
        Err(HostError::unsupported("this game host doesn't control population"))
    }
}

/// A mock-game entity's weapons: owned hashes and ammo, and the one in hand.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct MockArms {
    pub owned: BTreeMap<u32, i32>,
    pub selected: u32,
}

/// A game for tests and the bot: a local player that is wherever the test puts it, entities, models that load
/// a frame after they're asked for, weapons, a clock and the weather; and a record of what scripts did.
#[derive(Debug, Clone)]
pub struct MockHost {
    /// Where the mouse cursor is.
    pub cursor: Option<(i32, i32)>,
    pub player: Option<PlayerState>,
    pub teleports: Vec<[f64; 3]>,
    pub chat: Vec<String>,
    /// Every `send_command`.
    pub commands: Vec<String>,
    /// Groups the test turned off, with the reason.
    pub off: BTreeMap<Feature, String>,
    /// Entities scripts made (the local ped is `player`).
    pub entities: BTreeMap<Entity, EntityInfo>,
    /// Local ped extras the wire state doesn't carry.
    pub local_armour: i32,
    pub local_vehicle: Entity,
    pub arms: BTreeMap<Entity, MockArms>,
    /// SixM v0.2: a full bar of the local ped, as this game counts it.
    pub local_max_health: i32,
    /// SixM v0.2: groups whose calls succeed and change nothing (a call this game took for something else).
    pub deaf: BTreeSet<Feature>,
    /// SixM v0.2: health, armour, weapon and revive calls so far, and the local body as read at the last frame.
    pub writes: u64,
    pub body: Option<LocalBody>,
    /// SixM v0.2: how many frames more the body read is behind (a game thread slower than the scripts').
    pub lag: usize,
    /// SixM v0.2: frames until added ammo arrives (GTA VI's inventory queues it), and what is on its way:
    /// (frame, weapon, rounds).
    pub ammo_lag: u64,
    pub ammo_coming: Vec<(u64, u32, i32)>,
    pub bodies: std::collections::VecDeque<Option<LocalBody>>,
    /// Models the game defines (full hash -> kind) and optional display names.
    pub models: BTreeMap<u64, EntityKind>,
    pub model_names: BTreeMap<String, u64>,
    pub loaded: BTreeSet<u64>,
    /// Requested, loading at the next frame.
    pub requested: BTreeSet<u64>,
    pub released: Vec<u64>,
    /// Weapon hashes the game knows.
    pub weapon_types: BTreeSet<u32>,
    pub weather_types: BTreeSet<u32>,
    pub clock: [u8; 3],
    pub clock_held: bool,
    pub weather: Weather,
    pub weather_held: bool,
    pub notifications: Vec<String>,
    pub help: Vec<(String, i32)>,
    pub subtitles: Vec<(String, i32)>,
    /// Blips on the map.
    pub blips: BTreeMap<Blip, BlipInfo>,
    /// What scripts drew in the last tick.
    pub drawn: Vec<Draw>,
    /// SixM v0.4: the controls scripts turned off in the last tick.
    pub blocked: BlockedControls,
    /// Ticks that drew anything.
    pub draw_frames: u64,
    /// `world_to_screen`: on when set; then a point projects to `((x - cam.x) / 100 + 0.5, 0.5 - (z - cam.z) / 100)`
    /// if `y > cam.y` (the camera looks along +y).
    pub camera: Option<[f64; 3]>,
    /// SixM v0.4: the peds gamer tags have it watch, and those behind a wall.
    pub watched: BTreeSet<Entity>,
    pub hidden: BTreeSet<Entity>,
    /// Keys held now ("KEYBOARD:E", "PAD_DIGITALBUTTON:RDOWN_INDEX"...). The mouse wheel is unsupported.
    pub held: BTreeSet<String>,
    pub frames: u64,
    pub next_handle: Entity,
    /// SixM v0.2: the newest density multipliers, every clear-area call, the scenario types turned off and every
    /// ambient removal the server asked for (kind, key).
    pub density: Density,
    pub density_calls: u64,
    pub cleared: Vec<ClearArea>,
    pub scenarios_off: BTreeSet<u32>,
    pub ambient_removed: Vec<(u8, u16)>,
    /// SixM v0.6: entities `FreezeEntityPosition` holds.
    pub frozen: BTreeSet<Entity>,
    /// SixM v0.6: the player the camera watches.
    pub spectating: Option<u8>,
    /// SixM v0.2 (protocol 18): explosions made, fires burning (host number -> place, children, gas), fire
    /// clears, particle assets (requested load at the next frame), one-shot effects played, looped ones playing.
    pub explosions: Vec<Explosion>,
    pub fires: BTreeMap<u32, ([f64; 3], u8, bool)>,
    pub fire_clears: Vec<([f64; 3], f32)>,
    pub ptfx_requested: BTreeSet<u32>,
    pub ptfx_loaded: BTreeSet<u32>,
    pub ptfx_shots: Vec<Ptfx>,
    pub ptfx_loops: BTreeMap<u32, Ptfx>,
    pub next_fx: u32,
    /// SixM v0.6: screens captured.
    pub captures: u64,
    /// SixM v0.2: animation dictionaries asked for (loading at the next frame) and in memory.
    pub dicts_requested: BTreeSet<String>,
    pub dicts: BTreeSet<String>,
    /// What each ped plays now, its scenario, and what hangs on what.
    pub playing: BTreeMap<Entity, Vec<AnimPlay>>,
    pub scenarios: BTreeMap<Entity, ScenarioPlay>,
    pub attached: BTreeMap<Entity, AttachTo>,
    /// Every `clear_tasks`: (ped, how).
    pub tasks_cleared: Vec<(Entity, u8)>,
    /// Other players' peds this game shows.
    pub remote_peds: BTreeSet<u8>,
    /// SixM v0.2 (protocol 11): vehicle models' classes (default: car), and each vehicle's class state.
    pub model_classes: BTreeMap<u64, u8>,
    pub vehicle_states: BTreeMap<Entity, (u8, revived_net::proto::VehicleExt)>,
    /// SixM v0.2 (protocol 38): how vehicles are; what was done to them; the slots every vehicle has; the player's own
    /// car, and others'.
    pub cars: BTreeMap<Entity, Sheet>,
    pub car_edits: Vec<(Entity, Edit)>,
    pub slots: Vec<PartSlot>,
    pub own_car: Option<(u64, u32, Sheet)>,
    pub player_cars: BTreeMap<u8, revived_net::netview::PlayerCar>,
    /// SixM v0.2 (protocol 25): long guns are kept off the back.
    pub back_hidden: bool,
    /// SixM v0.4: SixM's name tags are off.
    pub tags_hidden: bool,
    /// SixM v0.2 (protocol 15): sounds playing now (handle -> sound, frame it started), every sound played and
    /// stopped in order, variables set, and how many frames a sound lasts (0: until stopped).
    pub sounds: BTreeMap<SoundHandle, (SoundSpec, u64)>,
    pub sounds_played: Vec<(SoundHandle, SoundSpec)>,
    pub sounds_stopped: Vec<SoundHandle>,
    pub sound_vars: Vec<(SoundHandle, String, f32)>,
    pub sound_frames: u64,
    /// SixM v0.2 (protocol 12): IPLs the game knows, and the loaded ones. An empty `ipl_names` knows every name.
    pub ipl_names: BTreeSet<String>,
    pub ipls: BTreeSet<String>,
    /// Interiors: (handle, centre); a point within 30 m of a centre is in it. With `interiors_everywhere`, every
    /// point is in an interior whose handle comes from the point rounded to 10 m (for the bot).
    pub interiors: Vec<(i64, [f64; 3])>,
    pub interiors_everywhere: bool,
    /// (interior, lowercased set name) of entity sets that are on, and refreshes asked for.
    pub entity_sets: BTreeSet<(i64, String)>,
    pub refreshed: Vec<i64>,
    /// The door system: hash -> (model, place, state, open ratio).
    pub doors: BTreeMap<u32, (u32, [f64; 3], u8, f32)>,
    /// SixM v0.2 (protocol 17): the local player's wanted level, and the limits scripts set (max, services off).
    pub wanted: u8,
    pub wanted_limits: (u8, u32),
    /// SixM v0.5: the open text box (its `text` is what is in it now), how it ended, boxes closed, whether the pause
    /// menu is open, and the game's (`None`: not read) and the system's language.
    pub text_box: Option<TextBoxSpec>,
    pub text_box_end: Option<TextBoxEnd>,
    /// SixM v0.2: rotation and speed of entities the runtime placed (others are still and upright), the ones another
    /// player's game moves, those other players drive, and every `eject` (ped, vehicle).
    pub motions: BTreeMap<Entity, ([f32; 4], [f32; 3])>,
    pub following: BTreeMap<Entity, Motion>,
    pub net_drivers: BTreeMap<u8, Entity>,
    pub left: Vec<(Entity, Entity)>,
    /// Entities made and deleted in the current frame, and the most of each in any frame.
    pub churn: (usize, usize),
    pub churn_max: (usize, usize),
    pub text_boxes_closed: u32,
    pub paused: bool,
    pub language: Option<i32>,
    pub system_language: i32,
    /// SixM v0.4 (protocol 31): frames a teleport of the player takes (0: at once), the one under way (its place and
    /// frames left), and whether no place ever loads.
    pub travel_frames: u32,
    pub travel: Option<([f64; 3], u32)>,
    pub nowhere: bool,
    /// The player's velocity as set, its own model while it has another, whether it has no control, and
    /// this game's entities by network ID.
    pub velocity: Option<[f64; 3]>,
    pub own_model: Option<u32>,
    pub no_control: bool,
    pub net_entities: BTreeMap<revived_net::proto::NetId, Entity>,
    /// SixM v0.4 (protocol 35): what each ped wears (no entry: not read yet), the items this game knows (empty: all),
    /// how many frames an outfit takes, the ones under way (ticket, ped, items, frame it is done), why every one fails,
    /// every one asked for, and the player's body.
    pub outfits: BTreeMap<Entity, Vec<Item>>,
    pub item_types: BTreeSet<u32>,
    pub dress_frames: u64,
    pub dressing: Vec<(u64, Entity, Vec<Item>, u64)>,
    pub dress_error: Option<String>,
    pub dresses: Vec<(Entity, Vec<Item>)>,
    pub body_id: u64,
}

impl Default for MockHost {
    fn default() -> Self {
        Self {
            cursor: None,
            player: None,
            teleports: Vec::new(),
            commands: Vec::new(),
            chat: Vec::new(),
            off: BTreeMap::new(),
            entities: BTreeMap::new(),
            local_armour: 0,
            local_vehicle: 0,
            arms: BTreeMap::new(),
            models: BTreeMap::new(),
            model_names: BTreeMap::new(),
            loaded: BTreeSet::new(),
            requested: BTreeSet::new(),
            released: Vec::new(),
            weapon_types: BTreeSet::new(),
            weather_types: BTreeSet::new(),
            clock: [12, 0, 0],
            clock_held: false,
            weather: Weather { from: 0, to: 0, blend: 0.0 },
            weather_held: false,
            notifications: Vec::new(),
            help: Vec::new(),
            subtitles: Vec::new(),
            blips: BTreeMap::new(),
            drawn: Vec::new(),
            blocked: BlockedControls::default(),
            draw_frames: 0,
            camera: None,
            watched: BTreeSet::new(),
            hidden: BTreeSet::new(),
            held: BTreeSet::new(),
            frames: 0,
            next_handle: 0x100,
            density: Density::default(),
            density_calls: 0,
            cleared: Vec::new(),
            scenarios_off: BTreeSet::new(),
            ambient_removed: Vec::new(),
            frozen: BTreeSet::new(),
            spectating: None,
            explosions: Vec::new(),
            fires: BTreeMap::new(),
            fire_clears: Vec::new(),
            ptfx_requested: BTreeSet::new(),
            ptfx_loaded: BTreeSet::new(),
            ptfx_shots: Vec::new(),
            ptfx_loops: BTreeMap::new(),
            next_fx: 1,
            captures: 0,
            dicts_requested: BTreeSet::new(),
            dicts: BTreeSet::new(),
            playing: BTreeMap::new(),
            scenarios: BTreeMap::new(),
            attached: BTreeMap::new(),
            tasks_cleared: Vec::new(),
            remote_peds: BTreeSet::new(),
            model_classes: BTreeMap::new(),
            vehicle_states: BTreeMap::new(),
            cars: BTreeMap::new(),
            car_edits: Vec::new(),
            slots: vec![PartSlot { slot: 0x51, options: vec![101, 102, 103] }, PartSlot { slot: 0x52, options: vec![201, 202] }],
            own_car: None,
            player_cars: BTreeMap::new(),
            back_hidden: false,
            tags_hidden: false,
            sounds: BTreeMap::new(),
            sounds_played: Vec::new(),
            sounds_stopped: Vec::new(),
            sound_vars: Vec::new(),
            sound_frames: 0,
            ipl_names: BTreeSet::new(),
            ipls: BTreeSet::new(),
            interiors: Vec::new(),
            interiors_everywhere: false,
            entity_sets: BTreeSet::new(),
            refreshed: Vec::new(),
            doors: BTreeMap::new(),
            wanted: 0,
            wanted_limits: (revived_net::proto::MAX_WANTED_LEVEL, 0),
            local_max_health: 200,
            deaf: BTreeSet::new(),
            writes: 0,
            body: None,
            lag: 0,
            ammo_lag: 0,
            ammo_coming: Vec::new(),
            bodies: Default::default(),
            text_box: None,
            text_box_end: None,
            motions: BTreeMap::new(),
            following: BTreeMap::new(),
            net_drivers: BTreeMap::new(),
            left: Vec::new(),
            churn: (0, 0),
            churn_max: (0, 0),
            text_boxes_closed: 0,
            paused: false,
            language: None,
            system_language: 0,
            travel_frames: 0,
            travel: None,
            nowhere: false,
            velocity: None,
            own_model: None,
            no_control: false,
            net_entities: BTreeMap::new(),
            outfits: BTreeMap::new(),
            item_types: BTreeSet::new(),
            dress_frames: 1,
            dressing: Vec::new(),
            dress_error: None,
            dresses: Vec::new(),
            body_id: 1,
        }
    }
}

impl MockHost {
    /// SixM v0.2 (protocol 38): a vehicle as this game makes it.
    pub fn factory() -> Sheet {
        use revived_net::proto::car::{Condition, Plate, FULL};
        Sheet {
            condition: Some(Condition { dirt: 0, fuel: FULL, capacity: 600, ..Default::default() }),
            parts: Some(vec![101, 201]),
            plate: Some(Plate::new("FACTORY")),
            dents: Some(Vec::new().into()),
        }
    }

    fn on(&self, f: Feature) -> HostResult<()> {
        self.feature(f).map_err(HostError::Unsupported)
    }

    /// Counts a write the game takes. False: the game is deaf to it.
    fn write(&mut self, f: Feature) -> bool {
        self.writes += 1;
        !self.deaf.contains(&f)
    }

    fn read_body(&self) -> Option<LocalBody> {
        let p = self.player?;
        let arms = self.arms.get(&LOCAL_PED).cloned().unwrap_or_default();
        Some(LocalBody {
            health: f32::from(p.health),
            max_health: self.local_max_health as f32,
            armour: (!self.off.contains_key(&Feature::Armour)).then_some((self.local_armour as f32, 100.0)),
            dead: p.has(revived_net::proto::flags::DEAD),
            held: arms.selected,
            weapons: Some(arms.owned.iter().map(|(h, a)| (*h, (*a).clamp(0, 65535) as u16)).collect()),
            seen: self.writes,
        })
    }

    /// The full hash for a 64-bit hash or the low 32 bits of one.
    fn full(&self, hash: u64) -> Option<u64> {
        if self.models.contains_key(&hash) {
            return Some(hash);
        }
        (hash <= u64::from(u32::MAX)).then(|| self.models.keys().find(|h| **h as u32 == hash as u32).copied()).flatten()
    }

    fn ped(&self, e: Entity) -> HostResult<()> {
        if remote_player(e).is_some_and(|id| self.remote_peds.contains(&id)) {
            return Ok(());
        }
        match self.entity(e) {
            Some(i) if i.kind == EntityKind::Ped => Ok(()),
            Some(_) => Err(HostError::failed(format!("entity {e} is not a ped"))),
            None => Err(HostError::failed(format!("no entity {e}"))),
        }
    }

    fn create(&mut self, kind: EntityKind, model: u64, pos: [f64; 3], heading: f64) -> HostResult<Entity> {
        self.on(Feature::Spawning)?;
        let full = self.full(model).filter(|h| self.models[h] == kind).ok_or_else(|| HostError::failed(format!("{model:#x} is not a {kind:?} model")))?;
        if !self.loaded.contains(&full) {
            return Err(HostError::failed(format!("model {full:#x} isn't loaded (RequestModel, then wait for HasModelLoaded)")));
        }
        let h = self.next_handle;
        self.next_handle += 1;
        self.churn.0 += 1;
        self.churn_max.0 = self.churn_max.0.max(self.churn.0);
        let health = if kind == EntityKind::Ped { 200 } else { 1000 };
        self.entities.insert(h, EntityInfo { kind, model: full, pos, heading: heading.rem_euclid(360.0), health, max_health: health, armour: 0, vehicle: 0, weapon: 0, upright: 1.0 });
        if kind == EntityKind::Vehicle {
            use revived_net::proto::{gear, veh_class, VehicleExt};
            let class = self.model_classes.get(&full).copied().unwrap_or(veh_class::CAR);
            let ext = VehicleExt { gear: if class == veh_class::PLANE { gear::DEPLOYED } else { gear::NONE }, ..Default::default() };
            self.vehicle_states.insert(h, (class, ext));
            self.cars.insert(h, MockHost::factory());
        }
        Ok(h)
    }
}

impl GameHost for MockHost {
    fn local_body(&self) -> Option<LocalBody> {
        self.body.clone()
    }
    fn last_write(&self) -> u64 {
        self.writes
    }
    fn set_ammo(&mut self, ped: Entity, weapon: u32, ammo: i32) -> HostResult<()> {
        self.on(Feature::Ammo)?;
        self.ped(ped)?;
        if !self.write(Feature::Ammo) {
            return Ok(());
        }
        let held = self.arms.entry(ped).or_default().owned.get_mut(&weapon);
        let held = held.ok_or_else(|| HostError::failed(format!("the ped has no weapon {weapon:#010x}")))?;
        if ammo > *held && self.ammo_lag > 0 {
            self.ammo_coming.push((self.frames + self.ammo_lag, weapon, ammo - *held));
        } else {
            *held = ammo.max(0);
        }
        Ok(())
    }
    fn revive_local(&mut self) -> HostResult<()> {
        self.on(Feature::Revive)?;
        let heard = self.write(Feature::Revive);
        if let Some(p) = self.player.as_mut().filter(|_| heard) {
            p.set(revived_net::proto::flags::DEAD, false);
            p.health = self.local_max_health.clamp(1, 255) as u8;
        }
        Ok(())
    }
    fn local_player(&self) -> Option<PlayerState> {
        self.player
    }
    fn begin_frame(&mut self) {
        self.frames += 1;
        self.churn = (0, 0);
        for (at, weapon, rounds) in std::mem::take(&mut self.ammo_coming) {
            if at > self.frames {
                self.ammo_coming.push((at, weapon, rounds));
            } else if let Some(a) = self.arms.get_mut(&LOCAL_PED).and_then(|a| a.owned.get_mut(&weapon)) {
                *a += rounds;
            }
        }
        if let Some((pos, left)) = self.travel.take() {
            if left > 1 {
                self.travel = Some((pos, left - 1));
            } else if let Some(p) = self.player.as_mut().filter(|_| !self.nowhere) {
                p.pos = pos;
            }
        }
        self.bodies.push_back(self.read_body());
        while self.bodies.len() > self.lag + 1 {
            self.bodies.pop_front();
        }
        self.body = self.bodies.front().cloned().flatten();
        let ready = std::mem::take(&mut self.requested);
        self.loaded.extend(ready);
        let ready = std::mem::take(&mut self.ptfx_requested);
        self.ptfx_loaded.extend(ready);
        let dicts = std::mem::take(&mut self.dicts_requested);
        self.dicts.extend(dicts);
    }
    fn feature(&self, f: Feature) -> Result<(), String> {
        self.off.get(&f).map_or(Ok(()), |why| Err(why.clone()))
    }
    fn entity(&self, e: Entity) -> Option<EntityInfo> {
        if self.feature(Feature::Entities).is_err() {
            return None;
        }
        if e == LOCAL_PED {
            let s = self.player?;
            return Some(EntityInfo {
                kind: EntityKind::Ped,
                model: self.full(u64::from(s.model)).unwrap_or(u64::from(s.model)),
                pos: s.pos,
                heading: f64::from(s.heading).to_degrees().rem_euclid(360.0),
                health: i32::from(s.health),
                max_health: self.local_max_health,
                armour: self.local_armour,
                vehicle: self.local_vehicle,
                weapon: self.arms.get(&e).map_or(0, |a| a.selected),
                upright: 1.0,
            });
        }
        let mut i = *self.entities.get(&e)?;
        if i.kind == EntityKind::Ped {
            i.weapon = self.arms.get(&e).map_or(0, |a| a.selected);
        }
        Some(i)
    }
    fn travelling(&self) -> bool {
        self.travel.is_some()
    }
    fn set_velocity(&mut self, e: Entity, vel: [f64; 3]) -> HostResult<()> {
        self.on(Feature::Velocity)?;
        if e != LOCAL_PED {
            return Err(HostError::unsupported("only the local player's ped"));
        }
        self.velocity = Some(vel);
        Ok(())
    }
    fn set_player_model(&mut self, model: Option<u64>) -> HostResult<()> {
        self.on(Feature::PlayerModel)?;
        let known = model.is_none_or(|m| self.full(m).is_some_and(|h| self.models[&h] == EntityKind::Ped));
        let p = self.player.as_mut().ok_or_else(|| HostError::failed("the player isn't in the world"))?;
        match model {
            Some(m) if known => {
                self.own_model.get_or_insert(p.model);
                p.model = m as u32;
            }
            Some(m) => return Err(HostError::failed(format!("{m:#x} is not a ped model"))),
            None => p.model = self.own_model.take().unwrap_or(p.model),
        }
        Ok(())
    }
    fn body_id(&self) -> u64 {
        self.body_id
    }
    fn outfit(&self, ped: Entity) -> HostResult<Option<Vec<Item>>> {
        self.on(Feature::Clothes)?;
        Ok(self.outfits.get(&ped).cloned())
    }
    fn dress(&mut self, ped: Entity, items: &[Item]) -> HostResult<u64> {
        self.on(Feature::Clothes)?;
        self.dresses.push((ped, items.to_vec()));
        let ticket = self.dresses.len() as u64;
        self.dressing.push((ticket, ped, items.to_vec(), self.frames + self.dress_frames));
        Ok(ticket)
    }
    fn dress_end(&mut self, ticket: u64) -> Option<Result<Vec<u32>, String>> {
        let i = self.dressing.iter().position(|(t, .., at)| *t == ticket && *at <= self.frames)?;
        let (_, ped, items, _) = self.dressing.remove(i);
        if let Some(why) = &self.dress_error {
            return Some(Err(why.clone()));
        }
        let (known, gone): (Vec<Item>, Vec<Item>) = items.into_iter().partition(|[h, _]| self.item_types.is_empty() || self.item_types.contains(h));
        if !known.is_empty() {
            self.outfits.insert(ped, known);
        }
        Some(Ok(gone.into_iter().map(|[h, _]| h).collect()))
    }
    fn leave_vehicle(&mut self, ped: Entity, _flags: u32) -> HostResult<()> {
        self.on(Feature::LeaveVehicle)?;
        if ped == LOCAL_PED {
            self.local_vehicle = 0;
            if let Some(p) = &mut self.player {
                p.set_vehicle(None);
            }
        }
        Ok(())
    }
    fn set_player_control(&mut self, on: bool, _flags: u32) -> HostResult<()> {
        self.on(Feature::PlayerControl)?;
        self.no_control = !on;
        Ok(())
    }
    fn net_entity(&self, net: revived_net::proto::NetId) -> Option<Entity> {
        self.net_entities.get(&net).copied()
    }
    fn teleport(&mut self, pos: [f64; 3]) -> bool {
        self.teleports.push(pos);
        if self.travel_frames > 0 && self.player.is_some() {
            self.travel = Some((pos, self.travel_frames));
            return true;
        }
        if let Some(p) = &mut self.player {
            p.pos = pos;
            true
        } else {
            false
        }
    }
    fn chat_line(&mut self, text: &str) {
        self.chat.push(text.to_string());
    }
    fn clear_chat(&mut self) {
        self.chat.clear();
    }
    fn send_command(&mut self, line: &str) {
        self.commands.push(line.to_string());
    }
    fn set_coords(&mut self, e: Entity, pos: [f64; 3]) -> HostResult<()> {
        self.on(Feature::Entities)?;
        if e == LOCAL_PED && self.frozen.contains(&e) {
            // Held: moved at once, no long teleport (an admin menu's noclip).
            let p = self.player.as_mut().ok_or_else(|| HostError::failed("the player isn't in the world"))?;
            p.pos = pos;
            return Ok(());
        }
        if e == LOCAL_PED {
            return if self.teleport(pos) { Ok(()) } else { Err(HostError::failed("the player isn't in the world")) };
        }
        let i = self.entities.get_mut(&e).ok_or_else(|| HostError::failed(format!("no entity {e}")))?;
        i.pos = pos;
        Ok(())
    }
    fn set_heading(&mut self, e: Entity, degrees: f64) -> HostResult<()> {
        self.on(Feature::Entities)?;
        if e == LOCAL_PED {
            let p = self.player.as_mut().ok_or_else(|| HostError::failed("the player isn't in the world"))?;
            p.heading = degrees.to_radians() as f32;
            return Ok(());
        }
        let i = self.entities.get_mut(&e).ok_or_else(|| HostError::failed(format!("no entity {e}")))?;
        i.heading = degrees.rem_euclid(360.0);
        if let Some(m) = self.motions.get_mut(&e) {
            m.0 = Motion::still(i.pos, i.heading).rot;
        }
        Ok(())
    }
    fn freeze(&mut self, e: Entity, on: bool) -> HostResult<()> {
        self.on(Feature::Freeze)?;
        if self.entity(e).is_none() {
            return Err(HostError::failed(format!("no entity {e}")));
        }
        if on {
            self.frozen.insert(e);
        } else {
            self.frozen.remove(&e);
        }
        Ok(())
    }
    fn frozen(&self, e: Entity) -> bool {
        self.frozen.contains(&e)
    }
    fn spectate(&mut self, target: Option<u8>) -> HostResult<()> {
        self.on(Feature::Spectate)?;
        self.spectating = target;
        Ok(())
    }
    fn spectating(&self) -> Option<u8> {
        self.spectating
    }
    fn cursor_position(&self) -> Option<(i32, i32)> {
        self.cursor
    }
    fn capture_screen(&mut self) -> HostResult<Frame> {
        self.on(Feature::Screenshot)?;
        if self.player.is_none() {
            return Err(HostError::failed("the player isn't in the world"));
        }
        self.captures += 1;
        // A small picture that changes with the frame count: rows of colour bands.
        let (width, height) = (320u32, 180u32);
        let mut rgb = Vec::with_capacity((width * height * 3) as usize);
        for y in 0..height {
            for x in 0..width {
                rgb.extend_from_slice(&[(x * 255 / width) as u8, (y * 255 / height) as u8, (self.frames as u8).wrapping_mul(37)]);
            }
        }
        Ok(Frame { width, height, rgb })
    }
    fn set_health(&mut self, e: Entity, health: i32) -> HostResult<()> {
        self.on(Feature::Health)?;
        let heard = self.write(Feature::Health);
        if e == LOCAL_PED {
            let p = self.player.as_mut().ok_or_else(|| HostError::failed("the player isn't in the world"))?;
            if heard {
                p.health = health.clamp(0, 255) as u8;
                if health <= 0 {
                    p.set(revived_net::proto::flags::DEAD, true);
                }
            }
            return Ok(());
        }
        let i = self.entities.get_mut(&e).ok_or_else(|| HostError::failed(format!("no entity {e}")))?;
        i.health = health.max(0);
        Ok(())
    }
    fn set_armour(&mut self, ped: Entity, armour: i32) -> HostResult<()> {
        self.on(Feature::Armour)?;
        self.ped(ped)?;
        if !self.write(Feature::Armour) {
            return Ok(());
        }
        if ped == LOCAL_PED {
            self.local_armour = armour.max(0);
        } else if let Some(i) = self.entities.get_mut(&ped) {
            i.armour = armour.max(0);
        }
        Ok(())
    }
    fn give_weapon(&mut self, ped: Entity, weapon: u32, ammo: i32, equip: bool) -> HostResult<()> {
        self.on(Feature::Weapons)?;
        self.ped(ped)?;
        if !self.write(Feature::Weapons) {
            return Ok(());
        }
        if !self.weapon_types.contains(&weapon) {
            return Err(HostError::failed(format!("the game has no weapon {weapon:#010x}")));
        }
        let a = self.arms.entry(ped).or_default();
        *a.owned.entry(weapon).or_insert(0) += ammo.max(0);
        if equip {
            a.selected = weapon;
        }
        Ok(())
    }
    fn remove_weapon(&mut self, ped: Entity, weapon: u32) -> HostResult<()> {
        self.on(Feature::Weapons)?;
        self.ped(ped)?;
        if !self.write(Feature::Weapons) {
            return Ok(());
        }
        let a = self.arms.entry(ped).or_default();
        a.owned.remove(&weapon);
        if a.selected == weapon {
            a.selected = 0;
        }
        Ok(())
    }
    fn remove_all_weapons(&mut self, ped: Entity) -> HostResult<()> {
        self.on(Feature::Weapons)?;
        self.ped(ped)?;
        if !self.write(Feature::Weapons) {
            return Ok(());
        }
        self.arms.remove(&ped);
        Ok(())
    }
    fn has_weapon(&self, ped: Entity, weapon: u32) -> HostResult<bool> {
        self.on(Feature::Weapons)?;
        self.ped(ped)?;
        Ok(self.arms.get(&ped).is_some_and(|a| a.owned.contains_key(&weapon)))
    }
    fn select_weapon(&mut self, ped: Entity, weapon: u32) -> HostResult<()> {
        self.on(Feature::Weapons)?;
        self.ped(ped)?;
        if !self.write(Feature::Weapons) {
            return Ok(());
        }
        let a = self.arms.entry(ped).or_default();
        if weapon != 0 && !a.owned.contains_key(&weapon) {
            return Err(HostError::failed(format!("the ped has no weapon {weapon:#010x}")));
        }
        a.selected = weapon;
        Ok(())
    }
    fn model(&self, hash: u64) -> HostResult<Option<ModelInfo>> {
        self.on(Feature::Models)?;
        Ok(self.full(hash).map(|h| ModelInfo { hash: h, kind: self.models[&h], loaded: self.loaded.contains(&h) }))
    }
    fn model_by_name(&self, name: &str) -> HostResult<Option<u64>> {
        self.on(Feature::Models)?;
        Ok(self.model_names.get(&name.to_ascii_lowercase()).copied())
    }
    fn request_model(&mut self, hash: u64) -> HostResult<()> {
        self.on(Feature::Models)?;
        let full = self.full(hash).ok_or_else(|| HostError::failed(format!("the game has no model {hash:#x}")))?;
        if !self.loaded.contains(&full) {
            self.requested.insert(full);
        }
        Ok(())
    }
    fn release_model(&mut self, hash: u64) {
        // As the real game: requests are known by the full hash only.
        if self.models.contains_key(&hash) {
            self.released.push(hash);
        }
    }
    fn create_vehicle(&mut self, model: u64, pos: [f64; 3], heading: f64) -> HostResult<Entity> {
        self.create(EntityKind::Vehicle, model, pos, heading)
    }
    fn create_ped(&mut self, model: u64, pos: [f64; 3], heading: f64) -> HostResult<Entity> {
        self.create(EntityKind::Ped, model, pos, heading)
    }
    fn delete_entity(&mut self, e: Entity) -> HostResult<()> {
        self.on(Feature::Spawning)?;
        self.entities.remove(&e).ok_or_else(|| HostError::failed(format!("entity {e} wasn't made by a script")))?;
        self.churn.1 += 1;
        self.churn_max.1 = self.churn_max.1.max(self.churn.1);
        self.motions.remove(&e);
        self.following.remove(&e);
        self.net_drivers.retain(|_, v| *v != e);
        self.vehicle_states.remove(&e);
        self.cars.remove(&e);
        self.arms.remove(&e);
        self.playing.remove(&e);
        self.scenarios.remove(&e);
        self.attached.remove(&e);
        self.attached.retain(|_, a| a.to != e);
        if self.local_vehicle == e {
            self.local_vehicle = 0;
        }
        for i in self.entities.values_mut() {
            if i.vehicle == e {
                i.vehicle = 0;
            }
        }
        Ok(())
    }
    fn enter_vehicle(&mut self, ped: Entity, vehicle: Entity, _seat: i32, _warp: bool) -> HostResult<()> {
        self.on(Feature::EnterVehicle)?;
        self.ped(ped)?;
        if self.entities.get(&vehicle).is_none_or(|i| i.kind != EntityKind::Vehicle) {
            return Err(HostError::failed(format!("{vehicle} is not a vehicle")));
        }
        if ped == LOCAL_PED {
            self.local_vehicle = vehicle;
            // SixM v0.4: the player's own state shows a vehicle the server made.
            let i = self.entities[&vehicle];
            if let Some(p) = self.player.as_mut().filter(|_| self.net_entities.values().any(|e| *e == vehicle)) {
                p.pos = i.pos;
                p.set_vehicle(Some(revived_net::proto::VehicleState { model: i.model as u32, pos: i.pos, ..Default::default() }));
            }
        } else if let Some(i) = self.entities.get_mut(&ped) {
            i.vehicle = vehicle;
        }
        Ok(())
    }
    fn motion(&self, e: Entity) -> Option<Motion> {
        let i = self.entities.get(&e)?;
        let still = Motion::still(i.pos, i.heading);
        Some(self.motions.get(&e).map_or(still, |(rot, vel)| Motion { rot: *rot, vel: *vel, ..still }))
    }
    fn place(&mut self, e: Entity, m: &Motion) -> HostResult<()> {
        self.on(Feature::Entities)?;
        let i = self.entities.get_mut(&e).ok_or_else(|| HostError::failed(format!("no entity {e}")))?;
        (i.pos, i.heading) = (m.pos, m.heading());
        self.motions.insert(e, (m.rot, m.vel));
        Ok(())
    }
    fn follow(&mut self, all: &[(Entity, Motion)]) {
        self.following = all.iter().copied().collect();
        for (e, m) in all {
            let _ = self.place(*e, m);
        }
    }
    fn networked(&mut self, all: &BTreeMap<revived_net::proto::NetId, Entity>) {
        self.net_entities = all.clone();
    }
    fn net_drivers(&mut self, all: &[(u8, Entity)]) {
        self.net_drivers = all.iter().copied().collect();
    }
    fn eject(&mut self, ped: Entity, vehicle: Entity) -> HostResult<()> {
        self.on(Feature::EnterVehicle)?;
        self.left.push((ped, vehicle));
        if ped == LOCAL_PED {
            if std::mem::take(&mut self.local_vehicle) != 0 {
                if let Some(p) = &mut self.player {
                    p.set_vehicle(None);
                }
            }
        } else if let Some(i) = self.entities.get_mut(&ped) {
            i.vehicle = 0;
        }
        Ok(())
    }
    fn set_vehicle_state(&mut self, veh: Entity, class: u8, ext: &revived_net::proto::VehicleExt) -> HostResult<()> {
        self.on(Feature::Entities)?;
        let s = self.vehicle_states.get_mut(&veh).ok_or_else(|| HostError::failed(format!("entity {veh} is not a vehicle")))?;
        // A game's vehicle keeps its class, whatever anyone calls it.
        let _ = class;
        s.1 = *ext;
        Ok(())
    }
    fn clock(&self) -> HostResult<[u8; 3]> {
        self.on(Feature::Clock)?;
        Ok(self.clock)
    }
    fn set_clock(&mut self, hms: [u8; 3]) -> HostResult<()> {
        self.on(Feature::Clock)?;
        self.clock = hms;
        self.clock_held = true;
        Ok(())
    }
    fn release_clock(&mut self) {
        self.clock_held = false;
    }
    fn weather(&self) -> HostResult<Weather> {
        self.on(Feature::Weather)?;
        Ok(self.weather)
    }
    fn set_weather(&mut self, hash: u32, _seconds: f32) -> HostResult<()> {
        self.on(Feature::Weather)?;
        if !self.weather_types.contains(&hash) {
            return Err(HostError::failed(format!("the game has no weather type {hash:#010x}")));
        }
        self.weather = Weather { from: hash, to: hash, blend: 0.0 };
        self.weather_held = true;
        Ok(())
    }
    fn release_weather(&mut self) {
        self.weather_held = false;
    }
    fn notify(&mut self, text: &str) -> HostResult<()> {
        self.on(Feature::Text)?;
        self.notifications.push(text.to_string());
        Ok(())
    }
    fn help_text(&mut self, text: &str, ms: i32) -> HostResult<()> {
        self.on(Feature::Text)?;
        self.help.push((text.to_string(), ms));
        Ok(())
    }
    fn subtitle(&mut self, text: &str, ms: i32) -> HostResult<()> {
        self.on(Feature::Text)?;
        self.subtitles.push((text.to_string(), ms));
        Ok(())
    }
    fn set_blip(&mut self, id: Blip, info: &BlipInfo) -> HostResult<()> {
        self.on(Feature::Blips)?;
        if matches!(info.at, BlipAt::Radius(..)) {
            self.on(Feature::RadiusBlips)?;
        }
        if info.route {
            self.on(Feature::BlipRoutes)?;
        }
        if let BlipAt::Entity(e) = info.at {
            if self.entity(e).is_none() {
                return Err(HostError::failed(format!("no entity {e}")));
            }
        }
        self.blips.insert(id, info.clone());
        Ok(())
    }
    fn remove_blip(&mut self, id: Blip) {
        self.blips.remove(&id);
    }
    fn draw(&mut self, items: &[Draw]) {
        if self.feature(Feature::Draw).is_ok() {
            self.drawn = items.to_vec();
            if !items.is_empty() {
                self.draw_frames += 1;
            }
        }
    }
    fn block_controls(&mut self, blocked: &BlockedControls) {
        if self.feature(Feature::Controls).is_ok() {
            self.blocked.clone_from(blocked);
        }
    }
    fn camera_pos(&self) -> Option<[f64; 3]> {
        self.camera
    }
    fn watch(&mut self, peds: &BTreeSet<Entity>) {
        self.watched.clone_from(peds);
    }
    fn behind_wall(&self, ped: Entity) -> bool {
        self.feature(Feature::Sight).is_ok() && self.watched.contains(&ped) && self.hidden.contains(&ped)
    }
    fn world_to_screen(&self, pos: [f64; 3]) -> Option<[f32; 2]> {
        let c = self.camera.filter(|_| self.feature(Feature::Draw).is_ok())?;
        if pos[1] <= c[1] {
            return None;
        }
        let p = [((pos[0] - c[0]) / 100.0 + 0.5) as f32, (0.5 - (pos[2] - c[2]) / 100.0) as f32];
        p.iter().all(|v| (0.0..=1.0).contains(v)).then_some(p)
    }
    fn key_down(&self, key: &Key) -> HostResult<bool> {
        self.on(Feature::Input)?;
        if key.mapper == Mapper::MouseWheel {
            return Err(HostError::unsupported("the mock can't scroll"));
        }
        Ok(self.held.contains(&format!("{}:{}", key.mapper.name(), key.name)))
    }
    fn open_text_box(&mut self, spec: &TextBoxSpec) -> HostResult<()> {
        self.on(Feature::TextInput)?;
        assert!(self.text_box.is_none(), "one box at a time");
        self.text_box_end = None;
        self.text_box = Some(spec.clone());
        Ok(())
    }
    fn poll_text_box(&mut self) -> Option<TextBoxEnd> {
        self.text_box_end.take()
    }
    fn close_text_box(&mut self, _to_page: bool) {
        if self.text_box.take().is_some() {
            self.text_boxes_closed += 1;
        }
        self.text_box_end = None;
    }
    fn pause_menu(&self) -> bool {
        self.paused
    }
    fn language(&self) -> i32 {
        self.language.unwrap_or(self.system_language)
    }
    fn system_language(&self) -> i32 {
        self.system_language
    }
    fn add_explosion(&mut self, e: &Explosion) -> HostResult<()> {
        self.on(Feature::Explosions)?;
        self.explosions.push(e.clone());
        Ok(())
    }
    fn start_fire(&mut self, pos: [f64; 3], children: u8, gas: bool) -> HostResult<u32> {
        self.on(Feature::Fire)?;
        let h = self.next_fx;
        self.next_fx += 1;
        self.fires.insert(h, (pos, children, gas));
        Ok(h)
    }
    fn remove_fire(&mut self, fire: u32) {
        self.fires.remove(&fire);
    }
    fn stop_fire_in_range(&mut self, pos: [f64; 3], radius: f32) -> HostResult<()> {
        self.on(Feature::FireClear)?;
        let r = f64::from(radius);
        self.fires.retain(|_, (p, _, _)| (0..3).map(|i| (p[i] - pos[i]).powi(2)).sum::<f64>().sqrt() > r);
        self.fire_clears.push((pos, radius));
        Ok(())
    }
    fn request_ptfx_asset(&mut self, asset: u32) -> HostResult<()> {
        self.on(Feature::Particles)?;
        if !self.ptfx_loaded.contains(&asset) {
            self.ptfx_requested.insert(asset);
        }
        Ok(())
    }
    fn ptfx_asset_loaded(&self, asset: u32) -> HostResult<bool> {
        self.on(Feature::Particles)?;
        Ok(self.ptfx_loaded.contains(&asset))
    }
    fn release_ptfx_asset(&mut self, asset: u32) {
        self.ptfx_loaded.remove(&asset);
    }
    fn start_ptfx(&mut self, fx: &Ptfx) -> HostResult<u32> {
        self.on(Feature::Particles)?;
        if !self.ptfx_loaded.contains(&fx.asset) {
            return Err(HostError::failed(format!("particle asset {:#010x} isn't loaded (RequestNamedPtfxAsset, then wait for HasNamedPtfxAssetLoaded)", fx.asset)));
        }
        if !fx.looped {
            self.ptfx_shots.push(fx.clone());
            return Ok(0);
        }
        let h = self.next_fx;
        self.next_fx += 1;
        self.ptfx_loops.insert(h, fx.clone());
        Ok(h)
    }
    fn stop_ptfx(&mut self, fx: u32) {
        self.ptfx_loops.remove(&fx);
    }
    fn request_anim_dict(&mut self, dict: &str) -> HostResult<()> {
        self.on(Feature::Animations)?;
        if !self.dicts.contains(dict) {
            self.dicts_requested.insert(dict.to_string());
        }
        Ok(())
    }
    fn anim_dict_loaded(&self, dict: &str) -> HostResult<bool> {
        self.on(Feature::Animations)?;
        Ok(self.dicts.contains(dict))
    }
    fn remove_anim_dict(&mut self, dict: &str) {
        self.dicts.remove(dict);
    }
    fn play_anim(&mut self, ped: Entity, anim: &AnimPlay) -> HostResult<()> {
        self.on(Feature::Animations)?;
        self.ped(ped)?;
        let list = self.playing.entry(ped).or_default();
        if anim.flags & 16 == 0 {
            list.retain(|a| a.flags & 16 != 0);
            self.scenarios.remove(&ped);
        }
        list.retain(|a| (a.dict.as_str(), a.name.as_str()) != (anim.dict.as_str(), anim.name.as_str()));
        list.push(anim.clone());
        Ok(())
    }
    fn stop_anim(&mut self, ped: Entity, dict: &str, name: &str, _blend_out: f32) -> HostResult<()> {
        self.on(Feature::Animations)?;
        self.ped(ped)?;
        if let Some(l) = self.playing.get_mut(&ped) {
            l.retain(|a| (a.dict.as_str(), a.name.as_str()) != (dict, name));
        }
        Ok(())
    }
    fn clear_tasks(&mut self, ped: Entity, how: u8) -> HostResult<()> {
        self.on(Feature::Animations)?;
        self.ped(ped)?;
        self.tasks_cleared.push((ped, how));
        if how == 2 {
            if let Some(l) = self.playing.get_mut(&ped) {
                l.retain(|a| a.flags & 16 == 0);
            }
        } else {
            self.playing.remove(&ped);
            self.scenarios.remove(&ped);
        }
        Ok(())
    }
    fn start_scenario(&mut self, ped: Entity, s: &ScenarioPlay) -> HostResult<()> {
        self.on(Feature::ScenarioTasks)?;
        self.ped(ped)?;
        self.playing.remove(&ped);
        self.scenarios.insert(ped, s.clone());
        Ok(())
    }
    fn attach(&mut self, e: Entity, a: &AttachTo) -> HostResult<()> {
        self.on(Feature::Attachments)?;
        let known = |h: Entity| self.entity(h).is_some() || remote_player(h).is_some_and(|id| self.remote_peds.contains(&id));
        if !known(e) || !known(a.to) {
            return Err(HostError::failed(format!("no entity {} or {}", e, a.to)));
        }
        self.attached.insert(e, *a);
        Ok(())
    }
    fn detach(&mut self, e: Entity, _flags: u8) -> HostResult<()> {
        self.on(Feature::Attachments)?;
        self.attached.remove(&e);
        Ok(())
    }
    fn create_object(&mut self, model: u64, pos: [f64; 3], heading: f64) -> HostResult<Entity> {
        self.on(Feature::Objects)?;
        self.create(EntityKind::Object, model, pos, heading)
    }
    fn set_density(&mut self, d: Density) -> HostResult<()> {
        self.on(Feature::Population)?;
        self.density = d;
        self.density_calls += 1;
        Ok(())
    }
    fn clear_area(&mut self, c: ClearArea) -> HostResult<()> {
        self.on(Feature::Population)?;
        self.cleared.push(c);
        Ok(())
    }
    fn set_scenarios_off(&mut self, types: &BTreeSet<u32>) -> HostResult<()> {
        self.on(Feature::Scenarios)?;
        self.scenarios_off = types.clone();
        Ok(())
    }
    fn remove_ambient(&mut self, kind: u8, key: u16) -> HostResult<()> {
        self.on(Feature::Population)?;
        self.ambient_removed.push((kind, key));
        Ok(())
    }
    fn vehicle_class_state(&self, veh: Entity) -> HostResult<(u8, revived_net::proto::VehicleExt)> {
        self.on(Feature::Entities)?;
        let veh = if veh == LOCAL_PED { self.local_vehicle } else { veh };
        self.vehicle_states.get(&veh).copied().ok_or_else(|| HostError::failed(format!("entity {veh} is not a vehicle")))
    }
    fn control_vehicle(&mut self, veh: Entity, c: VehicleControl) -> HostResult<()> {
        use revived_net::proto::{ext_bits, gear, light_bits, veh_class};
        self.on(c.feature())?;
        if c == VehicleControl::OnGround {
            let i = self.entities.get_mut(&veh).filter(|i| i.kind == EntityKind::Vehicle).ok_or_else(|| HostError::failed(format!("entity {veh} is not a vehicle")))?;
            i.upright = 1.0;
            return Ok(());
        }
        let Some((class, ext)) = self.vehicle_states.get_mut(&veh) else { return Err(HostError::failed(format!("entity {veh} is not a vehicle"))) };
        let fits = match c {
            VehicleControl::Gear(_) | VehicleControl::Nozzle(_) => *class == veh_class::PLANE,
            VehicleControl::Rotor(_) => veh_class::is_aircraft(*class),
            VehicleControl::Anchor(_) => veh_class::is_boat(*class),
            VehicleControl::TrainSpeed(_) | VehicleControl::TrainCruise(_) | VehicleControl::TrainStops(_) => veh_class::is_train(*class),
            _ => true,
        };
        if !fits {
            return Err(HostError::failed(format!("entity {veh} is not that kind of vehicle")));
        }
        match c {
            VehicleControl::Gear(g) => ext.gear = match g { 0 | 2 => gear::DEPLOYED, _ => gear::RETRACTED },
            VehicleControl::Rotor(v) => ext.set_rotor_speed(v),
            VehicleControl::Nozzle(v) => ext.set_nozzle_position(v),
            VehicleControl::Anchor(on) => ext.set(ext_bits::ANCHORED, on),
            VehicleControl::Engine { on, .. } => ext.set(ext_bits::ENGINE_ON, on),
            VehicleControl::TrainSpeed(_) => {}
            VehicleControl::TrainCruise(v) => ext.cruise = v.clamp(-revived_net::proto::MAX_TRAIN_SPEED, revived_net::proto::MAX_TRAIN_SPEED),
            VehicleControl::TrainStops(on) => ext.set(ext_bits::TRAIN_STOPS, on),
            VehicleControl::Siren(on) => ext.set_light(light_bits::SIREN, on),
            VehicleControl::SirenMuted(on) => ext.set_light(light_bits::SIREN_MUTED, on),
            VehicleControl::Headlights(h) => ext.set_headlights(h),
            VehicleControl::Fullbeam(on) => ext.set_light(light_bits::FULLBEAM, on),
            VehicleControl::Indicator { left, on } => ext.set_light(if left { light_bits::LEFT } else { light_bits::RIGHT }, on),
            VehicleControl::OnGround => {}
        }
        Ok(())
    }
    fn car(&self, veh: Entity) -> HostResult<Option<Sheet>> {
        self.on(Feature::VehicleCondition)?;
        let mut s = self.cars.get(&veh).cloned().ok_or_else(|| HostError::failed(format!("entity {veh} is not a vehicle")))?;
        if self.on(Feature::VehicleParts).is_err() {
            s.parts = None;
        }
        if self.on(Feature::Plates).is_err() {
            s.plate = None;
        }
        if self.on(Feature::Dents).is_err() {
            s.dents = None;
        }
        if let Some(c) = s.condition.as_mut().filter(|_| self.on(Feature::Fuel).is_err()) {
            (c.fuel, c.capacity) = (revived_net::proto::car::FUEL_UNKNOWN, 0);
        }
        Ok(Some(s))
    }
    fn edit_car(&mut self, veh: Entity, edit: &Edit) -> HostResult<()> {
        self.on(edit_feature(edit))?;
        let hears = self.write(edit_feature(edit));
        let s = self.cars.get_mut(&veh).ok_or_else(|| HostError::failed(format!("entity {veh} is not a vehicle")))?;
        if hears {
            s.edit(edit.clone());
        }
        self.car_edits.push((veh, edit.clone()));
        Ok(())
    }
    fn part_slots(&mut self, veh: Entity) -> HostResult<Option<Vec<PartSlot>>> {
        self.on(Feature::VehicleParts)?;
        Ok(self.cars.contains_key(&veh).then(|| self.slots.clone()))
    }
    fn own_car(&self) -> Option<(u64, u32, Sheet)> {
        self.own_car.clone()
    }
    fn player_car(&mut self, id: u8, car: Option<&revived_net::netview::PlayerCar>) {
        match car {
            Some(c) => self.player_cars.insert(id, c.clone()),
            None => self.player_cars.remove(&id),
        };
    }
    fn show_back_weapons(&mut self, on: bool) {
        self.back_hidden = !on;
    }
    fn show_name_tags(&mut self, on: bool) {
        self.tags_hidden = !on;
    }
    fn wanted_level(&self) -> HostResult<u8> {
        self.on(Feature::Wanted)?;
        Ok(self.wanted)
    }
    fn set_wanted_level(&mut self, level: u8) -> HostResult<()> {
        self.on(Feature::Wanted)?;
        self.wanted = level.min(self.wanted_limits.0);
        Ok(())
    }
    fn set_wanted_limits(&mut self, max: u8, dispatch_off: u32) -> HostResult<()> {
        self.on(Feature::Wanted)?;
        self.wanted_limits = (max, dispatch_off);
        self.wanted = self.wanted.min(max);
        Ok(())
    }
    fn model_class(&self, model: u64) -> HostResult<u8> {
        self.on(Feature::Models)?;
        let full = self.full(model).filter(|h| self.models[h] == EntityKind::Vehicle).ok_or_else(|| HostError::failed(format!("{model:#x} is not a vehicle model")))?;
        Ok(self.model_classes.get(&full).copied().unwrap_or(revived_net::proto::veh_class::CAR))
    }
    fn play_sound(&mut self, id: SoundHandle, sound: &SoundSpec) -> HostResult<()> {
        self.on(Feature::Sounds)?;
        if let SoundSource::Entity(e) = sound.source {
            self.entity(e).ok_or_else(|| HostError::failed(format!("no entity {e}")))?;
        }
        self.sounds.insert(id, (sound.clone(), self.frames));
        self.sounds_played.push((id, sound.clone()));
        Ok(())
    }
    fn stop_sound(&mut self, id: SoundHandle) {
        if self.sounds.remove(&id).is_some() {
            self.sounds_stopped.push(id);
        }
    }
    fn sound_finished(&self, id: SoundHandle) -> HostResult<bool> {
        self.on(Feature::Sounds)?;
        Ok(match self.sounds.get(&id) {
            None => true,
            Some((_, at)) => self.sound_frames > 0 && self.frames.saturating_sub(*at) >= self.sound_frames,
        })
    }
    fn set_sound_variable(&mut self, id: SoundHandle, name: &str, value: f32) -> HostResult<()> {
        self.on(Feature::Sounds)?;
        if !self.sounds.contains_key(&id) {
            return Err(HostError::failed(format!("sound {id} isn't playing")));
        }
        self.sound_vars.push((id, name.to_string(), value));
        Ok(())
    }

    fn ipl_active(&self, name: &str) -> HostResult<bool> {
        self.on(Feature::Ipls)?;
        Ok(self.ipls.contains(&name.to_ascii_lowercase()))
    }
    fn set_ipl(&mut self, name: &str, active: bool) -> HostResult<()> {
        self.on(Feature::Ipls)?;
        let name = name.to_ascii_lowercase();
        if !self.ipl_names.is_empty() && !self.ipl_names.contains(&name) {
            return Err(HostError::failed(format!("no IPL {name:?} in this game")));
        }
        if active {
            self.ipls.insert(name);
        } else {
            self.ipls.remove(&name);
        }
        Ok(())
    }
    fn interior_at(&self, pos: [f64; 3]) -> HostResult<i64> {
        self.on(Feature::Interiors)?;
        if self.interiors_everywhere {
            let cell = pos.map(|c| (c / 10.0).round() as i64 & 0xFFFF);
            return Ok(1 << 48 | cell[0] << 32 | cell[1] << 16 | cell[2]);
        }
        let near = |c: &[f64; 3]| (0..3).map(|i| (c[i] - pos[i]).powi(2)).sum::<f64>() <= 30.0 * 30.0;
        Ok(self.interiors.iter().find(|(_, c)| near(c)).map_or(0, |(h, _)| *h))
    }
    fn entity_set_active(&self, interior: i64, name: &str) -> HostResult<bool> {
        self.on(Feature::Interiors)?;
        Ok(self.entity_sets.contains(&(interior, name.to_ascii_lowercase())))
    }
    fn set_entity_set(&mut self, interior: i64, name: &str, active: bool) -> HostResult<()> {
        self.on(Feature::Interiors)?;
        if interior == 0 {
            return Err(HostError::failed("no interior"));
        }
        let key = (interior, name.to_ascii_lowercase());
        if active {
            self.entity_sets.insert(key);
        } else {
            self.entity_sets.remove(&key);
        }
        Ok(())
    }
    fn refresh_interior(&mut self, interior: i64) -> HostResult<()> {
        self.on(Feature::Interiors)?;
        self.refreshed.push(interior);
        Ok(())
    }
    fn add_door(&mut self, hash: u32, model: u32, pos: [f64; 3]) -> HostResult<()> {
        self.on(Feature::Doors)?;
        let old = self.doors.get(&hash).map_or((0, 0.0), |d| (d.2, d.3));
        self.doors.insert(hash, (model, pos, old.0, old.1));
        Ok(())
    }
    fn remove_door(&mut self, hash: u32) -> HostResult<()> {
        self.on(Feature::Doors)?;
        self.doors.remove(&hash).map(|_| ()).ok_or_else(|| HostError::failed(format!("no door {hash:#x}")))
    }
    fn door(&self, hash: u32) -> HostResult<Option<(u8, f32)>> {
        self.on(Feature::Doors)?;
        Ok(self.doors.get(&hash).map(|d| (d.2, d.3)))
    }
    fn set_door_state(&mut self, hash: u32, state: u8) -> HostResult<()> {
        self.on(Feature::Doors)?;
        let d = self.doors.get_mut(&hash).ok_or_else(|| HostError::failed(format!("no door {hash:#x}")))?;
        d.2 = state;
        Ok(())
    }
    fn set_door_ratio(&mut self, hash: u32, ratio: f32) -> HostResult<()> {
        self.on(Feature::Doors)?;
        let d = self.doors.get_mut(&hash).ok_or_else(|| HostError::failed(format!("no door {hash:#x}")))?;
        d.3 = ratio.clamp(-1.0, 1.0);
        Ok(())
    }
}

/// A mock the test keeps a handle to (`Rc<RefCell<MockHost>>`), to look at what scripts did.
macro_rules! forward {
    ($($name:ident(&self $(, $a:ident: $t:ty)*) -> $r:ty;)* ; $($mname:ident(&mut self $(, $ma:ident: $mt:ty)*) -> $mr:ty;)*) => {
        impl GameHost for std::rc::Rc<std::cell::RefCell<MockHost>> {
            $(fn $name(&self $(, $a: $t)*) -> $r { self.borrow().$name($($a),*) })*
            $(fn $mname(&mut self $(, $ma: $mt)*) -> $mr { self.borrow_mut().$mname($($ma),*) })*
        }
    };
}

forward! {
    local_body(&self) -> Option<LocalBody>;
    travelling(&self) -> bool;
    changing_model(&self) -> bool;
    body_id(&self) -> u64;
    outfit(&self, ped: Entity) -> HostResult<Option<Vec<Item>>>;
    net_entity(&self, net: revived_net::proto::NetId) -> Option<Entity>;
    pause_menu(&self) -> bool;
    language(&self) -> i32;
    system_language(&self) -> i32;
    last_write(&self) -> u64;
    local_player(&self) -> Option<PlayerState>;
    feature(&self, f: Feature) -> Result<(), String>;
    entity(&self, e: Entity) -> Option<EntityInfo>;
    has_weapon(&self, ped: Entity, weapon: u32) -> HostResult<bool>;
    model(&self, hash: u64) -> HostResult<Option<ModelInfo>>;
    model_by_name(&self, name: &str) -> HostResult<Option<u64>>;
    clock(&self) -> HostResult<[u8; 3]>;
    weather(&self) -> HostResult<Weather>;
    world_to_screen(&self, pos: [f64; 3]) -> Option<[f32; 2]>;
    camera_pos(&self) -> Option<[f64; 3]>;
    behind_wall(&self, ped: Entity) -> bool;
    key_down(&self, key: &Key) -> HostResult<bool>;
    frozen(&self, e: Entity) -> bool;
    spectating(&self) -> Option<u8>;
    ptfx_asset_loaded(&self, asset: u32) -> HostResult<bool>;
    anim_dict_loaded(&self, dict: &str) -> HostResult<bool>;
    vehicle_class_state(&self, veh: Entity) -> HostResult<(u8, revived_net::proto::VehicleExt)>;
    model_class(&self, model: u64) -> HostResult<u8>;
    sound_finished(&self, id: SoundHandle) -> HostResult<bool>;
    ipl_active(&self, name: &str) -> HostResult<bool>;
    interior_at(&self, pos: [f64; 3]) -> HostResult<i64>;
    entity_set_active(&self, interior: i64, name: &str) -> HostResult<bool>;
    door(&self, hash: u32) -> HostResult<Option<(u8, f32)>>;
    wanted_level(&self) -> HostResult<u8>;
    motion(&self, e: Entity) -> Option<Motion>;
    car(&self, veh: Entity) -> HostResult<Option<Sheet>>;
    own_car(&self) -> Option<(u64, u32, Sheet)>;
    ;
    edit_car(&mut self, veh: Entity, edit: &Edit) -> HostResult<()>;
    part_slots(&mut self, veh: Entity) -> HostResult<Option<Vec<PartSlot>>>;
    player_car(&mut self, id: u8, car: Option<&revived_net::netview::PlayerCar>) -> ();
    place(&mut self, e: Entity, m: &Motion) -> HostResult<()>;
    networked(&mut self, all: &BTreeMap<revived_net::proto::NetId, Entity>) -> ();
    follow(&mut self, all: &[(Entity, Motion)]) -> ();
    net_drivers(&mut self, all: &[(u8, Entity)]) -> ();
    eject(&mut self, ped: Entity, vehicle: Entity) -> HostResult<()>;
    set_vehicle_state(&mut self, veh: Entity, class: u8, ext: &revived_net::proto::VehicleExt) -> HostResult<()>;
    open_text_box(&mut self, spec: &TextBoxSpec) -> HostResult<()>;
    poll_text_box(&mut self) -> Option<TextBoxEnd>;
    close_text_box(&mut self, to_page: bool) -> ();
    set_ammo(&mut self, ped: Entity, weapon: u32, ammo: i32) -> HostResult<()>;
    revive_local(&mut self) -> HostResult<()>;
    begin_frame(&mut self) -> ();
    teleport(&mut self, pos: [f64; 3]) -> bool;
    chat_line(&mut self, text: &str) -> ();
    clear_chat(&mut self) -> ();
    send_command(&mut self, line: &str) -> ();
    set_coords(&mut self, e: Entity, pos: [f64; 3]) -> HostResult<()>;
    set_heading(&mut self, e: Entity, degrees: f64) -> HostResult<()>;
    freeze(&mut self, e: Entity, on: bool) -> HostResult<()>;
    spectate(&mut self, target: Option<u8>) -> HostResult<()>;
    capture_screen(&mut self) -> HostResult<Frame>;
    set_health(&mut self, e: Entity, health: i32) -> HostResult<()>;
    set_armour(&mut self, ped: Entity, armour: i32) -> HostResult<()>;
    give_weapon(&mut self, ped: Entity, weapon: u32, ammo: i32, equip: bool) -> HostResult<()>;
    remove_weapon(&mut self, ped: Entity, weapon: u32) -> HostResult<()>;
    remove_all_weapons(&mut self, ped: Entity) -> HostResult<()>;
    select_weapon(&mut self, ped: Entity, weapon: u32) -> HostResult<()>;
    request_model(&mut self, hash: u64) -> HostResult<()>;
    release_model(&mut self, hash: u64) -> ();
    create_vehicle(&mut self, model: u64, pos: [f64; 3], heading: f64) -> HostResult<Entity>;
    create_ped(&mut self, model: u64, pos: [f64; 3], heading: f64) -> HostResult<Entity>;
    delete_entity(&mut self, e: Entity) -> HostResult<()>;
    set_velocity(&mut self, e: Entity, vel: [f64; 3]) -> HostResult<()>;
    set_player_model(&mut self, model: Option<u64>) -> HostResult<()>;
    dress(&mut self, ped: Entity, items: &[Item]) -> HostResult<u64>;
    dress_end(&mut self, ticket: u64) -> Option<Result<Vec<u32>, String>>;
    leave_vehicle(&mut self, ped: Entity, flags: u32) -> HostResult<()>;
    set_player_control(&mut self, on: bool, flags: u32) -> HostResult<()>;
    enter_vehicle(&mut self, ped: Entity, vehicle: Entity, seat: i32, warp: bool) -> HostResult<()>;
    set_clock(&mut self, hms: [u8; 3]) -> HostResult<()>;
    release_clock(&mut self) -> ();
    set_weather(&mut self, hash: u32, seconds: f32) -> HostResult<()>;
    release_weather(&mut self) -> ();
    notify(&mut self, text: &str) -> HostResult<()>;
    help_text(&mut self, text: &str, ms: i32) -> HostResult<()>;
    subtitle(&mut self, text: &str, ms: i32) -> HostResult<()>;
    set_blip(&mut self, id: Blip, info: &BlipInfo) -> HostResult<()>;
    remove_blip(&mut self, id: Blip) -> ();
    block_controls(&mut self, blocked: &BlockedControls) -> ();
    watch(&mut self, peds: &BTreeSet<Entity>) -> ();
    draw(&mut self, items: &[Draw]) -> ();
    add_explosion(&mut self, e: &Explosion) -> HostResult<()>;
    start_fire(&mut self, pos: [f64; 3], children: u8, gas: bool) -> HostResult<u32>;
    remove_fire(&mut self, fire: u32) -> ();
    stop_fire_in_range(&mut self, pos: [f64; 3], radius: f32) -> HostResult<()>;
    request_ptfx_asset(&mut self, asset: u32) -> HostResult<()>;
    release_ptfx_asset(&mut self, asset: u32) -> ();
    start_ptfx(&mut self, fx: &Ptfx) -> HostResult<u32>;
    stop_ptfx(&mut self, fx: u32) -> ();
    request_anim_dict(&mut self, dict: &str) -> HostResult<()>;
    remove_anim_dict(&mut self, dict: &str) -> ();
    play_anim(&mut self, ped: Entity, anim: &AnimPlay) -> HostResult<()>;
    stop_anim(&mut self, ped: Entity, dict: &str, name: &str, blend_out: f32) -> HostResult<()>;
    clear_tasks(&mut self, ped: Entity, how: u8) -> HostResult<()>;
    start_scenario(&mut self, ped: Entity, s: &ScenarioPlay) -> HostResult<()>;
    attach(&mut self, e: Entity, a: &AttachTo) -> HostResult<()>;
    detach(&mut self, e: Entity, flags: u8) -> HostResult<()>;
    create_object(&mut self, model: u64, pos: [f64; 3], heading: f64) -> HostResult<Entity>;
    set_density(&mut self, d: Density) -> HostResult<()>;
    clear_area(&mut self, c: ClearArea) -> HostResult<()>;
    set_scenarios_off(&mut self, types: &BTreeSet<u32>) -> HostResult<()>;
    set_scenario_group(&mut self, group: u32, enabled: bool) -> HostResult<()>;
    remove_ambient(&mut self, kind: u8, key: u16) -> HostResult<()>;
    control_vehicle(&mut self, veh: Entity, c: VehicleControl) -> HostResult<()>;
    show_back_weapons(&mut self, on: bool) -> ();
    show_name_tags(&mut self, on: bool) -> ();
    play_sound(&mut self, id: SoundHandle, sound: &SoundSpec) -> HostResult<()>;
    stop_sound(&mut self, id: SoundHandle) -> ();
    set_sound_variable(&mut self, id: SoundHandle, name: &str, value: f32) -> HostResult<()>;
    set_ipl(&mut self, name: &str, active: bool) -> HostResult<()>;
    set_entity_set(&mut self, interior: i64, name: &str, active: bool) -> HostResult<()>;
    refresh_interior(&mut self, interior: i64) -> HostResult<()>;
    add_door(&mut self, hash: u32, model: u32, pos: [f64; 3]) -> HostResult<()>;
    remove_door(&mut self, hash: u32) -> HostResult<()>;
    set_door_state(&mut self, hash: u32, state: u8) -> HostResult<()>;
    set_door_ratio(&mut self, hash: u32, ratio: f32) -> HostResult<()>;
    set_wanted_level(&mut self, level: u8) -> HostResult<()>;
    set_wanted_limits(&mut self, max: u8, dispatch_off: u32) -> HostResult<()>;
}
