//! SixM v0.4: FiveM's server-side entity, player and routing bucket functions (`CreateVehicle`,
//! `GetEntityCoords`, `SetPlayerRoutingBucket`, ...), written from the public native reference at
//! docs.fivem.net (server/CFX namespace) only.
//!
//! The runtime doesn't hold the server, so this module keeps a mirror of what scripts may read and
//! a queue of what they asked for:
//!
//! - Scripts get entity *handles*: numbers the runtime hands out and never reuses. A handle names a
//!   network entity the server holds, or a player's ped. It stays the same when the entity moves
//!   to another routing bucket (its network ID does not: every bucket numbers its own entities).
//! - `CreateVehicle`, `DeleteEntity`, `SetEntityCoords` and the routing calls are queued as
//!   [`WorldOp`]s. The host applies them right after the script yields (in the same server pass)
//!   and reports back with [`crate::LuaRuntime::world_entity`] and [`crate::LuaRuntime::world_player`].
//!   As in FiveM, a new entity exists (`DoesEntityExist`) and has a network ID once the server made
//!   it: scripts that need it wait with `while not DoesEntityExist(e) do Wait(0) end`.
//! - Reads see the mirror: the server's newest values, or the script's own newer request.
//! - A resource's entities are deleted when it stops.
//!
//! Models are hashes passed through to the game: SixM has no model list. `GetHashKey` gives the
//! usual one-at-a-time hash of a lowercased name.

use std::collections::BTreeMap;
use std::rc::Weak;

mod clothes;
mod control;
mod pickups;
mod saved;
pub use clothes::ClothesInfo;
pub use control::ControlInfo;
pub use pickups::{PickupChange, PickupReward, PickupSpec};
pub use saved::{MAX_SAVED, MAX_SAVED_KEY, MAX_SAVED_PER_RESOURCE};

use sixm_lua_core::mlua::{self, IntoLuaMulti, Lua, MultiValue, Table, Value};

use sixm_lua_core::{cars, ResHandle};

use super::{lua_err, ServerSide as Shared};

use revived_proto::car::{Edit, Sheet};
use revived_proto::map::{door_state, map_name, map_state, DoorView, MapView, MAX_MAP_DOORS, MAX_MAP_ENTITY_SETS, MAX_MAP_IPLS};
use revived_proto::Event as WireEvent;

/// Entity kinds, as the protocol numbers them (`revived_proto::net_kind`).
pub use revived_proto::net_kind;

/// A routing bucket's `SetRoutingBucketEntityLockdownMode`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lockdown {
    /// Players may create entities (the default).
    #[default]
    Inactive,
    /// Players may not create networked entities; the game's own ambient population still syncs.
    Relaxed,
    /// Players may not create any entity: networked ones are refused and ambient population is not synced.
    Strict,
}

impl Lockdown {
    pub fn parse(s: &str) -> Option<Lockdown> {
        Some(match s {
            "inactive" => Lockdown::Inactive,
            "relaxed" => Lockdown::Relaxed,
            "strict" => Lockdown::Strict,
            _ => return None,
        })
    }
}

/// What scripts asked the server to do, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum WorldOp {
    /// Create a network entity for handle `handle` in `bucket`. `heading` in degrees.
    Create { handle: u32, resource: String, kind: u8, model: u32, pos: [f64; 3], heading: f32, bucket: u8 },
    Delete { handle: u32 },
    /// SixM: `SixM.SaveEntity`: the entity behind `handle` outlives the server as `resource`'s `key`.
    Save { handle: u32, resource: String, key: String },
    /// SixM: `SixM.ForgetEntity`: it doesn't any more. The entity itself stays.
    Forget { resource: String, key: String },
    /// SixM: `resource` starts: make its saved entity `key` again, for `handle`.
    Restore { handle: u32, resource: String, key: String },
    /// SixM: the resource of a saved entity stopped: note how it is now, then delete it.
    Release { handle: u32 },
    /// Move an entity (only the fields given).
    Move { handle: u32, pos: Option<[f64; 3]>, heading: Option<f32> },
    EntityBucket { handle: u32, bucket: u8 },
    PlayerBucket { player: u8, bucket: u8 },
    Lockdown { bucket: u8, mode: Lockdown },
    /// SixM v0.2: `SetRoutingBucketPopulationEnabled`.
    Population { bucket: u8, enabled: bool },
    /// SixM v0.2 (protocol 7): change a player's weapons or armor.
    Weapons { player: u8, op: WeaponOp },
    /// SixM v0.2 (protocol 11): `CreateVehicleServerSetter`'s type names the class of a vehicle this script made
    /// (one of `revived_proto::veh_class`).
    VehicleClass { handle: u32, class: u8 },
    /// SixM v0.2 (protocol 38): something done to a vehicle's damage, parts, plate or fuel.
    Car { handle: u32, edit: Edit },
    /// SixM v0.6: the server's cheat detection lets the player move freely (speed and teleport checks) for
    /// `ms` milliseconds from now, because `resource` moves it on purpose (an admin menu's noclip or teleport).
    /// 0 ends an exemption early.
    ExemptMovement { player: u8, ms: u32, resource: String },
    /// SixM v0.2 (protocol 18): an explosion in `bucket` (`AddExplosion`; `AddOwnedExplosion` blames player
    /// `owner`, 0 = nobody). `kind` is the game's explosion type.
    Explosion { bucket: u8, kind: u16, pos: [f64; 3], scale: f32, shake: f32, audible: bool, invisible: bool, owner: u8 },
    /// SixM v0.2 (protocol 18): start a fire for fire handle `handle` (`StartScriptFire`).
    Fire { handle: u32, resource: String, bucket: u8, pos: [f64; 3], children: u8, gas: bool },
    /// SixM v0.2 (protocol 18): put out the fire behind `handle` (`RemoveScriptFire`, or its resource stopped).
    FireOut { handle: u32 },
    /// SixM v0.2 (protocol 18): `StopFireInRange` in `bucket`.
    FireClear { bucket: u8, pos: [f64; 3], radius: f32 },
    /// SixM v0.2 (protocol 17): `SetPlayerWantedLevel` / `ClearPlayerWantedLevel` (0..=6; the server caps it at the
    /// player's bucket's maximum).
    Wanted { player: u8, level: u8 },
    /// SixM v0.2 (protocol 17): `SetMaxWantedLevel` for a routing bucket (0..=6).
    MaxWanted { bucket: u8, level: u8 },
    /// SixM v0.2 (protocol 17): `SetDispatchServiceActive` for a routing bucket (service 1..=15).
    Dispatch { bucket: u8, service: u8, active: bool },
    /// SixM v0.2 (protocol 13): `TaskPlayAnim`, `StopAnimTask`, `ClearPedTasks`, a scenario, `AttachEntityToEntity`
    /// or `DetachEntity` on a player's ped or a server entity. `event` names its entities as
    /// `EntityRef::Player(0)`: the server puts in `target`'s (and, for an attachment, `to`'s).
    Anim { target: AnimTarget, to: Option<AnimTarget>, event: revived_proto::Event },
    /// SixM v0.2 (protocol 12): a change to a routing bucket's map state (`SetRoutingBucketIpl` and the others).
    Map { bucket: u8, change: MapChange },
    /// SixM v0.2 (protocol 26): a pickup of routing bucket `bucket` (`CreatePickup` and the others). `id` is its
    /// script handle.
    Pickup { bucket: u8, id: u32, change: PickupChange },
    /// SixM v0.4 (protocol 31): something for `player`'s own game to do. A warp names its vehicle by script handle in
    /// `vehicle` (0 otherwise): the host puts the network ID in.
    PlayerOrder { player: u8, resource: String, order: revived_proto::PlayerOrder, vehicle: u32 },
    /// SixM v0.4 (protocol 35): what `player` wears from now on; `None`: its own clothes again.
    Dress { player: u8, resource: String, items: Option<Vec<revived_proto::outfit::Item>> },
}

/// SixM v0.2 (protocol 13): an entity a server script's animation call names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnimTarget {
    /// A player's ped (`GetPlayerPed`).
    Player(u8),
    /// An entity handle of the server's own (`CreatePed`, `CreateObject`...).
    Entity(u32),
}

/// SixM v0.2 (protocol 12): what a script changed in a routing bucket's map state. Names are lowercased and
/// checked (`revived_proto::map::map_name`), states are in range and doors exist before a change is queued.
#[derive(Clone, Debug, PartialEq)]
pub enum MapChange {
    /// `revived_proto::map::map_state`.
    Ipl { name: String, state: u8 },
    EntitySet { pos: [f32; 3], name: String, state: u8 },
    DoorAdd { hash: u32, model: u32, pos: [f32; 3] },
    DoorRemove { hash: u32 },
    /// `revived_proto::map::door_state` (not `REMOVED`).
    DoorState { hash: u32, state: u8 },
    DoorRatio { hash: u32, ratio: Option<f32> },
}

/// SixM v0.2 (protocol 18): the most child flames a script fire spreads (GTA's limit).
pub const MAX_FIRE_CHILDREN: u8 = 25;
/// SixM v0.2 (protocol 18): the largest `StopFireInRange` radius, in metres.
pub const MAX_FIRE_RADIUS: f64 = 500.0;

/// SixM v0.2 (protocol 17): a routing bucket's wanted rules as scripts read them: the maximum wanted level and
/// the dispatch services that are off (bit n = service n).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WantedRules {
    pub max: u8,
    pub dispatch_off: u32,
}

impl Default for WantedRules {
    fn default() -> Self {
        Self { max: revived_proto::MAX_WANTED_LEVEL, dispatch_off: 0 }
    }
}

/// SixM v0.6: the longest movement exemption one call grants (`SixM.ExemptPlayerMovement`).
pub const MAX_EXEMPT_MS: u32 = 60_000;

/// SixM v0.2 (protocol 7): what a script asked for a player's weapons or armor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WeaponOp {
    /// `GiveWeaponToPed`: adds the weapon (or ammo to the one held); `in_hand`: `bForceInHand`.
    Give { weapon: u32, ammo: u16, in_hand: bool },
    /// `RemoveWeaponFromPed`.
    Remove { weapon: u32 },
    /// `RemoveAllPedWeapons`.
    RemoveAll,
    /// `SetPedAmmo`.
    SetAmmo { weapon: u32, ammo: u16 },
    /// `SetPedArmour`.
    SetArmor { armor: u8 },
    /// SixM v0.6: `SetEntityHealth` on a living player's ped (1..200; the server holds health).
    SetHealth { health: u8 },
    /// SixM v0.6: `SixM.RevivePlayer`: a dead player comes back where it is, at full health.
    Revive,
}

/// SixM v0.2 (protocol 7): a player's health, life and weapons as the host reports them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CombatInfo {
    pub health: u8,
    pub max_health: u8,
    pub armor: u8,
    pub dead: bool,
    /// The weapon in hand, 0 = none.
    pub weapon: u32,
    /// (hash, ammo) of every weapon held.
    pub weapons: Vec<(u32, u16)>,
    /// The last death: killer's player id (0 = none) and weapon.
    pub killer: u8,
    pub cause: u32,
    /// SixM v0.2 (protocol 25): the long guns it shows on its back.
    pub back: Vec<u32>,
}

/// What the server holds for an entity handle, as the host reports it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntityInfo {
    pub kind: u8,
    pub model: u32,
    pub pos: [f64; 3],
    /// Degrees, 0..360.
    pub heading: f32,
    pub bucket: u8,
    /// `NetworkGetNetworkIdFromEntity` (`revived_proto::NetId::to_script`).
    pub net_id: i64,
    /// Player id, or 0 when the server holds it.
    pub owner: u8,
    /// SixM v0.2 (protocol 11): a vehicle's class and boat, aircraft or train state, once known.
    pub vehicle: Option<VehicleView>,
}

/// SixM v0.2 (protocol 11): what the server holds of a vehicle's class (`GetVehicleType`, `GetLandingGearState`,
/// the helicopter and train readers).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VehicleView {
    /// `revived_proto::veh_class`.
    pub class: u8,
    pub ext: revived_proto::VehicleExt,
    /// The network ID (`NetId::to_script`) of the engine of its train, 0 when none.
    pub engine_net: i64,
}

/// Where a player is, as the host reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PlayerInfo {
    pub bucket: u8,
    /// `None` until the player's game has sent where it is.
    pub pos: Option<[f64; 3]>,
    /// Degrees, 0..360.
    pub heading: f32,
    /// Server-side receipt history for the current transport and bucket visit.
    pub observation: Option<(u64, Option<([f64; 3], u64, u64, u64)>)>,
}

struct Ent {
    resource: String,
    info: EntityInfo,
    /// Queued, not made by the server yet.
    pending: bool,
}

#[derive(Default)]
pub(crate) struct World {
    last_handle: u32,
    entities: BTreeMap<u32, Ent>,
    /// Player id to its ped's handle, and back.
    peds: BTreeMap<u8, u32>,
    ped_owner: BTreeMap<u32, u8>,
    players: BTreeMap<u8, PlayerInfo>,
    lockdown: BTreeMap<u8, Lockdown>,
    ops: Vec<WorldOp>,
    /// SixM v0.2 (protocol 7): players' health and weapons.
    combat: BTreeMap<u8, CombatInfo>,
    /// SixM v0.2 (protocol 18): fire handles scripts hold, and the resource that started each.
    fires: BTreeMap<u32, String>,
    /// SixM v0.2 (protocol 12): every bucket's map state as scripts set it (scripts are its only writers).
    maps: BTreeMap<u8, MapView>,
    /// SixM v0.2 (protocol 26): the pickups scripts made, by handle.
    pickups: BTreeMap<u32, pickups::Held>,
    /// SixM v0.4 (protocol 31): what the server holds of players' peds for `IsEntityPositionFrozen` and others.
    control: BTreeMap<u8, ControlInfo>,
    /// SixM v0.4 (protocol 35): what players wear, and what FiveM's clothing numbers stand for.
    clothes: BTreeMap<u8, ClothesInfo>,
    clothing: sixm_lua_core::clothing::Clothing,
    /// SixM v0.2 (protocol 17): players' wanted levels, and buckets' wanted rules (others have `wanted_default`).
    wanted: BTreeMap<u8, u8>,
    wanted_rules: BTreeMap<u8, WantedRules>,
    wanted_default: WantedRules,
    /// SixM v0.2: ambient NPCs and cars a host's game is making, by handle, while their `entityCreating` handlers
    /// run (and only then): what the host reported, and FiveM's population type for `GetEntityPopulationType`.
    creating: BTreeMap<u32, (EntityInfo, u8)>,
    /// SixM v0.2 (protocol 38): how the vehicles among them are, as the host said and scripts changed since.
    cars: BTreeMap<u32, Sheet>,
    /// SixM: what `SixM.SaveEntity` saved (saved.rs).
    saved: saved::Saved,
}

/// SixM v0.2: FiveM's population type for entities scripts made (`POPTYPE_MISSION`).
pub const POPTYPE_MISSION: u8 = 7;

/// What a handle names.
enum Target<'a> {
    Entity(&'a Ent),
    /// SixM v0.2: an ambient entity being created (`entityCreating`), and its population type.
    Creating(EntityInfo, u8),
    Ped(u8, PlayerInfo),
    None,
}

impl World {
    fn handle(&mut self) -> Option<u32> {
        // Never reuse a retired handle for a different entity or player ped.
        self.last_handle = self.last_handle.checked_add(1)?;
        Some(self.last_handle)
    }

    fn target(&self, h: u32) -> Target<'_> {
        if let Some(e) = self.entities.get(&h) {
            return Target::Entity(e);
        }
        if let Some((info, pop)) = self.creating.get(&h) {
            return Target::Creating(*info, *pop);
        }
        match self.ped_owner.get(&h) {
            Some(id) => Target::Ped(*id, self.players.get(id).copied().unwrap_or_default()),
            None => Target::None,
        }
    }

    pub(crate) fn player_joined(&mut self, id: u8) {
        if let Some(old) = self.peds.remove(&id) {
            self.ped_owner.remove(&old);
        }
        // A player remains visible to scripts even when no new ped handle is available.
        if let Some(h) = self.handle() {
            self.peds.insert(id, h);
            self.ped_owner.insert(h, id);
        }
        self.players.insert(id, PlayerInfo::default());
    }

    pub(crate) fn player_dropped(&mut self, id: u8) {
        if let Some(h) = self.peds.remove(&id) {
            self.ped_owner.remove(&h);
        }
        self.players.remove(&id);
        self.combat.remove(&id);
        self.control.remove(&id);
        self.clothes.remove(&id);
        self.wanted.remove(&id);
    }

    /// SixM v0.2 (protocol 17): player `id`'s wanted level as the server holds it.
    pub(crate) fn set_wanted(&mut self, id: u8, level: u8) {
        if self.players.contains_key(&id) {
            self.wanted.insert(id, level);
        }
    }

    /// SixM v0.2 (protocol 17): the server's wanted rules: `default` for every bucket not in `buckets`.
    pub(crate) fn set_wanted_rules(&mut self, default: WantedRules, buckets: &[(u8, WantedRules)]) {
        self.wanted_default = default;
        self.wanted_rules = buckets.iter().copied().collect();
    }

    fn rules(&self, bucket: u8) -> WantedRules {
        self.wanted_rules.get(&bucket).copied().unwrap_or(self.wanted_default)
    }

    pub(crate) fn set_combat(&mut self, id: u8, info: CombatInfo) {
        if self.players.contains_key(&id) {
            self.combat.insert(id, info);
        }
    }

    /// The player behind a ped handle.
    fn ped_player(&self, h: u32) -> Option<u8> {
        self.ped_owner.get(&h).copied()
    }

    pub(crate) fn set_player(&mut self, id: u8, info: PlayerInfo) {
        if let Some(p) = self.players.get_mut(&id) {
            *p = info;
        }
    }

    /// The server made, changed or lost the entity behind `handle` (`None`: it is gone).
    pub(crate) fn set_entity(&mut self, handle: u32, info: Option<EntityInfo>) {
        match info {
            Some(info) => {
                if let Some(e) = self.entities.get_mut(&handle) {
                    e.info = info;
                    e.pending = false;
                }
            }
            None => {
                self.cars.remove(&handle);
                if let Some(e) = self.entities.remove(&handle) {
                    self.saved.gone(&e.resource, handle, e.pending);
                }
            }
        }
    }

    /// SixM v0.2 (protocol 38): how the vehicle behind `handle` is now.
    pub(crate) fn set_car(&mut self, handle: u32, sheet: &Sheet) {
        if self.entities.contains_key(&handle) && !self.cars.get(&handle).is_some_and(|c| c.same(sheet)) {
            self.cars.insert(handle, sheet.clone());
        }
    }

    /// The vehicle behind a script's value; `None` for anything else.
    fn car(&self, e: &Value) -> Option<(u32, Sheet)> {
        let h = int(e).and_then(|i| u32::try_from(i).ok())?;
        self.entities.get(&h).filter(|e| e.info.kind == net_kind::VEHICLE)?;
        Some((h, self.cars.get(&h).cloned().unwrap_or_default()))
    }

    /// SixM v0.2: a handle for an ambient entity being created, valid until [`World::end_creating`].
    pub(crate) fn begin_creating(&mut self, info: EntityInfo, population: u8) -> Option<u32> {
        let h = self.handle()?;
        self.creating.insert(h, (info, population));
        Some(h)
    }

    pub(crate) fn end_creating(&mut self, handle: u32) {
        self.creating.remove(&handle);
    }

    pub(crate) fn take_ops(&mut self) -> Vec<WorldOp> {
        std::mem::take(&mut self.ops)
    }

    /// A resource stopped: its entities are deleted, as FiveM does with entities a resource created.
    pub(crate) fn release(&mut self, resource: &str) {
        let mine: Vec<u32> = self.entities.iter().filter(|(_, e)| e.resource == resource).map(|(h, _)| *h).collect();
        for h in mine {
            self.entities.remove(&h);
            self.cars.remove(&h);
            // SixM: a saved one comes back when the resource starts again.
            self.ops.push(if self.saved.gone(resource, h, true) { WorldOp::Release { handle: h } } else { WorldOp::Delete { handle: h } });
        }
        // SixM v0.2 (protocol 18): and its fires go out.
        let fires: Vec<u32> = self.fires.iter().filter(|(_, r)| r.as_str() == resource).map(|(h, _)| *h).collect();
        for h in fires {
            self.fires.remove(&h);
            self.ops.push(WorldOp::FireOut { handle: h });
        }
        self.release_pickups(resource); // SixM v0.2 (protocol 26)
        self.clothing.forget(resource);
    }

    /// SixM v0.2 (protocol 18): the server put out the fire behind `handle` (cleared, burnt out, refused).
    pub(crate) fn fire_gone(&mut self, handle: u32) {
        self.fires.remove(&handle);
    }

    /// SixM v0.2 (protocol 18): fire handles scripts still hold.
    pub(crate) fn fire_handles(&self) -> Vec<u32> {
        self.fires.keys().copied().collect()
    }

    pub(crate) fn has_script_entity(&self, handle: u32) -> bool {
        self.entities.contains_key(&handle)
    }

    pub(crate) fn has_live_script_entity(&self, handle: u32) -> bool {
        self.entities.get(&handle).is_some_and(|entity| !entity.pending)
    }

    pub(crate) fn has_live_entity_created_by(&self, handle: u32, author: &str) -> bool {
        self.entities.get(&handle).is_some_and(|e| !e.pending && e.resource == author)
    }

    pub(crate) fn handles(&self) -> Vec<u32> {
        self.entities.iter().filter(|(_, e)| !e.pending).map(|(h, _)| *h).collect()
    }
}

/// A number from a script: an integer, a whole float or a numeric string.
fn int(v: &Value) -> Option<i64> {
    match v {
        Value::Integer(i) => Some(*i),
        Value::Number(n) if n.fract() == 0.0 && n.abs() < 9.0e15 => Some(*n as i64),
        Value::String(s) => s.to_str().ok().and_then(|s| s.trim().parse().ok()),
        _ => None,
    }
}

fn num(v: &Value, what: &str) -> mlua::Result<f64> {
    let n = match v {
        Value::Integer(i) => *i as f64,
        Value::Number(n) => *n,
        Value::String(s) => s.to_str().ok().and_then(|s| s.trim().parse().ok()).unwrap_or(f64::NAN),
        _ => f64::NAN,
    };
    if n.is_finite() {
        Ok(n)
    } else {
        Err(lua_err(format!("{what} must be a finite number")))
    }
}

fn player(v: &Value) -> Option<u8> {
    int(v).and_then(|i| u8::try_from(i).ok()).filter(|i| *i != 0)
}

fn bucket(v: &Value, f: &str) -> mlua::Result<u8> {
    int(v)
        .and_then(|i| u8::try_from(i).ok())
        .ok_or_else(|| lua_err(format!("{f}: SixM's routing buckets are 0 to 255")))
}

/// FiveM's `GetHashKey`: Jenkins one-at-a-time over the lowercased bytes, as a signed 32-bit number.
pub fn hash_key(s: &[u8]) -> i32 {
    sixm_lua_core::dialect::joaat(s)
}

/// A model as scripts pass it: a hash (signed or unsigned 32-bit) or a name to hash.
fn model(v: &Value) -> mlua::Result<u32> {
    match v {
        Value::String(s) if int(v).is_none() => Ok(hash_key(&s.as_bytes()) as u32),
        _ => int(v)
            .filter(|i| (i64::from(i32::MIN)..=i64::from(u32::MAX)).contains(i))
            .map(|i| i as u32)
            .ok_or_else(|| lua_err("the model must be a hash or a model name")),
    }
}

/// Signed, as FiveM returns hashes to Lua.
fn signed(model: u32) -> i64 {
    i64::from(model as i32)
}

/// Normalised to 0..360.
fn degrees(d: f64) -> f32 {
    d.rem_euclid(360.0) as f32
}

/// Adds the world functions to `n`, the resource's native table.
pub(crate) fn install(n: &Table, lua: &Lua, sh: Weak<Shared>, handle: &ResHandle) -> mlua::Result<()> {
    // Like the other natives: the runtime and this resource may both be gone.
    let me = handle.clone();
    let ctx = move || -> mlua::Result<(std::rc::Rc<Shared>, String)> {
        me.check()?;
        let sh = sh.upgrade().ok_or_else(|| lua_err("the script runtime has shut down"))?;
        Ok((sh, me.name().to_string()))
    };

    let c = ctx.clone();
    n.set("entity_bag_handle", lua.create_function(move |_, e: Value| {
        let (sh, _) = c()?;
        int(&e).and_then(|id| u32::try_from(id).ok()).filter(|&id| sh.world.borrow().has_script_entity(id))
            .ok_or_else(|| lua_err("Entity expects a live server script entity handle"))
    })?)?;

    let c = ctx.clone();
    n.set("player_observation", lua.create_function(move |lua, id: Value| {
        let (sh, _) = c()?;
        let info = player(&id).and_then(|id| sh.world.borrow().players.get(&id).copied());
        let Some(info) = info else { return Ok(Value::Nil) };
        let Some((epoch, sample)) = info.observation else { return Ok(Value::Nil) };
        let out = lua.create_table()?;
        out.set("bucket", info.bucket)?;
        // String keeps the opaque value exact on both Lua and JavaScript.
        out.set("epoch", epoch.to_string())?;
        if let Some((p, age, receipt_seq, received_at)) = sample {
            out.set("position", lua.create_sequence_from(p)?)?;
            out.set("ageUs", age)?;
            out.set("receiptSeq", receipt_seq)?;
            out.set("receivedAtUs", received_at)?;
        }
        Ok(Value::Table(out))
    })?)?;

    saved::install(n, lua, ctx.clone(), handle)?;

    n.set("hash", lua.create_function(|_, s: mlua::LuaString| Ok(i64::from(hash_key(&s.as_bytes()))))?)?;

    let c = ctx.clone();
    n.set("create", lua.create_function(move |_, (kind, m, x, y, z, h): (u8, Value, Value, Value, Value, Value)| {
        let (sh, res) = c()?;
        let model = model(&m)?;
        let pos = [num(&x, "x")?, num(&y, "y")?, num(&z, "z")?];
        let heading = degrees(if h.is_nil() { 0.0 } else { num(&h, "heading")? });
        let mut w = sh.world.borrow_mut();
        let handle = w.handle().ok_or_else(|| lua_err("entity handle space exhausted"))?;
        let bucket = 0;
        let info = EntityInfo { kind, model, pos, heading, bucket, net_id: 0, owner: 0, vehicle: None };
        w.entities.insert(handle, Ent { resource: res.clone(), info, pending: true });
        w.ops.push(WorldOp::Create { handle, resource: res, kind, model, pos, heading, bucket });
        Ok(handle)
    })?)?;

    let c = ctx.clone();
    let log = handle.clone();
    n.set("delete", lua.create_function(move |_, e: Value| {
        let (sh, _) = c()?;
        let Some(h) = int(&e).and_then(|i| u32::try_from(i).ok()) else { return Ok(()) };
        let mut w = sh.world.borrow_mut();
        if let Some(gone) = w.entities.remove(&h) {
            w.saved.gone(&gone.resource, h, false);
            w.ops.push(WorldOp::Delete { handle: h });
        } else if w.creating.contains_key(&h) {
            drop(w);
            log.log(true, "DeleteEntity: an ambient entity being created can't be deleted; call CancelEvent() in its entityCreating handler");
        } else if w.ped_owner.contains_key(&h) {
            drop(w);
            log.log(true, "DeleteEntity: a player's ped can't be deleted (DropPlayer removes the player)");
        }
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("exists", lua.create_function(move |_, e: Value| {
        let (sh, _) = c()?;
        let Some(h) = int(&e).and_then(|i| u32::try_from(i).ok()) else { return Ok(false) };
        let w = sh.world.borrow();
        Ok(match w.target(h) {
            Target::Entity(e) => !e.pending,
            Target::Creating(..) | Target::Ped(..) => true,
            Target::None => false,
        })
    })?)?;

    // The handles of every entity of a kind the server's scripts know: what scripts made, and players' peds.
    let c = ctx.clone();
    n.set("all", lua.create_function(move |lua, kind: u8| {
        let (sh, _) = c()?;
        let w = sh.world.borrow();
        let made = w.entities.iter().filter(|(_, e)| e.info.kind == kind && !e.pending).map(|(h, _)| *h);
        let peds = w.ped_owner.keys().copied().filter(|_| kind == net_kind::PED);
        lua.create_sequence_from(made.chain(peds))
    })?)?;

    // (kind, model, x, y, z, heading, bucket, net id, owner) of a handle; nothing for an unknown one.
    let c = ctx.clone();
    n.set("info", lua.create_function(move |lua, e: Value| {
        let (sh, _) = c()?;
        let Some(h) = int(&e).and_then(|i| u32::try_from(i).ok()) else { return Ok(MultiValue::new()) };
        let w = sh.world.borrow();
        let info = match w.target(h) {
            Target::Entity(e) => {
                let i = e.info;
                Some((i.kind, signed(i.model), i.pos[0], i.pos[1], i.pos[2], f64::from(i.heading), i.bucket, i.net_id, i64::from(i.owner)))
            }
            Target::Creating(i, _) => {
                Some((i.kind, signed(i.model), i.pos[0], i.pos[1], i.pos[2], f64::from(i.heading), i.bucket, i.net_id, i64::from(i.owner)))
            }
            Target::Ped(id, p) => {
                let pos = p.pos.unwrap_or_default();
                // SixM v0.2 (protocol 7): a player's ped's network ID is the player's id (generation 0, which no
                // entity ID uses), so `weaponDamageEvent`'s hitGlobalId finds it.
                Some((net_kind::PED, signed(w.control_of(id).model), pos[0], pos[1], pos[2], f64::from(p.heading), p.bucket, i64::from(id), i64::from(id)))
            }
            Target::None => None,
        };
        info.map_or(Ok(MultiValue::new()), |i| i.into_lua_multi(lua))
    })?)?;

    let c = ctx.clone();
    n.set("move", lua.create_function(move |_, (e, x, y, z, h): (Value, Value, Value, Value, Value)| {
        let (sh, res) = c()?;
        let Some(handle) = int(&e).and_then(|i| u32::try_from(i).ok()) else { return Ok(()) };
        let pos = if x.is_nil() { None } else { Some([num(&x, "x")?, num(&y, "y")?, num(&z, "z")?]) };
        let heading = if h.is_nil() { None } else { Some(degrees(num(&h, "heading")?)) };
        let mut w = sh.world.borrow_mut();
        if let Some(ent) = w.entities.get_mut(&handle) {
            if let Some(p) = pos {
                ent.info.pos = p;
            }
            if let Some(h) = heading {
                ent.info.heading = h;
            }
            w.ops.push(WorldOp::Move { handle, pos, heading });
        } else if let Some(id) = w.ped_player(handle) {
            control::move_ped(&mut w, id, &res, pos, heading)?; // SixM v0.4 (protocol 31)
        }
        Ok(())
    })?)?;

    // SixM v0.2 (protocol 11): `CreateVehicleServerSetter`'s type, for a vehicle this resource just made.
    let c = ctx.clone();
    n.set("vehicle_class", lua.create_function(move |_, (e, t): (Value, mlua::LuaString)| {
        let (sh, res) = c()?;
        let t = t.to_str()?.to_ascii_lowercase();
        let class = revived_proto::veh_class::from_fivem_name(&t)
            .ok_or_else(|| lua_err(format!("CreateVehicleServerSetter: unknown vehicle type {t:?} (automobile, bike, boat, heli, plane, submarine, trailer or train)")))?;
        let Some(handle) = int(&e).and_then(|i| u32::try_from(i).ok()) else { return Ok(()) };
        let mut w = sh.world.borrow_mut();
        let Some(ent) = w.entities.get_mut(&handle).filter(|en| en.resource == res && en.info.kind == net_kind::VEHICLE) else { return Ok(()) };
        ent.info.vehicle = Some(VehicleView { class, ext: Default::default(), engine_net: 0 });
        w.ops.push(WorldOp::VehicleClass { handle, class });
        Ok(())
    })?)?;

    // SixM v0.2 (protocol 38): what cars.lua needs. A vehicle nobody said anything about yet is whole.
    let c = ctx.clone();
    n.set("car", lua.create_function(move |lua, (_native, e): (Value, Value)| {
        let Some((_, mut s)) = c()?.0.world.borrow().car(&e) else { return Ok(Value::Nil) };
        s.condition.get_or_insert_default();
        Ok(Value::Table(cars::table(lua, &s)?))
    })?)?;
    let c = ctx.clone();
    n.set("car_dents", lua.create_function(move |_, e: Value| {
        Ok(c()?.0.world.borrow().car(&e).and_then(|(_, s)| s.dents).map(|d| cars::to_text(&d)))
    })?)?;
    let c = ctx.clone();
    n.set("car_edit", lua.create_function(move |_, (native, e, what, a, b): (String, Value, String, Value, Value)| {
        let (sh, _) = c()?;
        let car = sh.world.borrow().car(&e);
        let (handle, now) = car.map_or((None, Sheet::default()), |(h, s)| (Some(h), s));
        let edits = cars::edits(&native, &what, &a, &b, &now)?;
        let Some(handle) = handle else { return Ok(()) };
        let mut w = sh.world.borrow_mut();
        for edit in edits {
            w.cars.entry(handle).or_default().edit(edit.clone());
            w.ops.push(WorldOp::Car { handle, edit });
        }
        Ok(())
    })?)?;

    // SixM v0.2 (protocol 11): a vehicle's class state as a table (nothing for an unknown one or a non-vehicle):
    // type (FiveM's name), class, gear, rotor (0..1), nozzle (0..1), engineOn, anchored, forward, stops,
    // tailBoomBroken, mainRotor and tailRotor (0..1000, absent when not known), track, carriage (-1: none),
    // cruise, engine (the engine's handle, 0 when none or not a script entity).
    let c = ctx.clone();
    n.set("vehicle", lua.create_function(move |lua, e: Value| {
        use revived_proto::{ext_bits, gear, light_bits, veh_class, VehicleExt};
        let (sh, _) = c()?;
        let Some(h) = int(&e).and_then(|i| u32::try_from(i).ok()) else { return Ok(Value::Nil) };
        let w = sh.world.borrow();
        let Target::Entity(ent) = w.target(h) else { return Ok(Value::Nil) };
        let Some(v) = ent.info.vehicle else { return Ok(Value::Nil) };
        let x = v.ext;
        let t = lua.create_table()?;
        if let Some(name) = veh_class::fivem_name(v.class) {
            t.set("type", name)?;
        }
        t.set("class", v.class)?;
        t.set("gear", if x.gear == gear::NONE { -1 } else { i64::from(x.gear) })?;
        t.set("rotor", f64::from(x.rotor_speed()))?;
        t.set("nozzle", f64::from(x.nozzle_position()))?;
        t.set("engineOn", x.has(ext_bits::ENGINE_ON))?;
        t.set("anchored", x.has(ext_bits::ANCHORED))?;
        t.set("headlights", x.headlights())?;
        t.set("fullbeam", x.lit(light_bits::FULLBEAM))?;
        t.set("left", x.lit(light_bits::LEFT))?;
        t.set("right", x.lit(light_bits::RIGHT))?;
        t.set("siren", x.lit(light_bits::SIREN))?;
        t.set("sirenMuted", x.lit(light_bits::SIREN_MUTED))?;
        t.set("forward", x.has(ext_bits::TRAIN_FORWARD))?;
        t.set("stops", x.has(ext_bits::TRAIN_STOPS))?;
        t.set("tailBoomBroken", x.has(ext_bits::TAIL_BOOM_BROKEN))?;
        if let Some(hp) = VehicleExt::rotor_health(x.main_rotor) {
            t.set("mainRotor", f64::from(hp))?;
        }
        if let Some(hp) = VehicleExt::rotor_health(x.tail_rotor) {
            t.set("tailRotor", f64::from(hp))?;
        }
        t.set("track", if x.track == 0xff { -1 } else { i64::from(x.track) })?;
        t.set("carriage", if x.carriage == 0xff { -1 } else { i64::from(x.carriage) })?;
        t.set("cruise", f64::from(x.cruise))?;
        let bucket = ent.info.bucket;
        let engine = if v.engine_net == 0 {
            0
        } else {
            w.entities.iter().find(|(_, o)| !o.pending && o.info.net_id == v.engine_net && o.info.bucket == bucket).map_or(0, |(h, _)| *h)
        };
        t.set("engine", engine)?;
        // Neighbours in the same train, for GetTrainForwardCarriage / GetTrainBackwardCarriage.
        if x.carriage != 0xff {
            let train_engine = if v.engine_net == 0 { ent.info.net_id } else { v.engine_net };
            let at = |i: i64| {
                w.entities
                    .iter()
                    .filter(|(_, o)| !o.pending && o.info.bucket == bucket)
                    .find(|(_, o)| {
                        o.info.vehicle.is_some_and(|ov| {
                            i64::from(ov.ext.carriage) == i && ov.ext.carriage != 0xff && (if i == 0 { o.info.net_id == train_engine } else { ov.engine_net == train_engine })
                        })
                    })
                    .map_or(0, |(h, _)| *h)
            };
            t.set("ahead", if x.carriage == 0 { 0 } else { at(i64::from(x.carriage) - 1) })?;
            t.set("behind", at(i64::from(x.carriage) + 1))?;
        }
        Ok(Value::Table(t))
    })?)?;

    // SixM v0.2: `NetworkGetEntityFromNetworkId`: the handle behind a network ID (0: none).
    let c = ctx.clone();
    n.set("from_net", lua.create_function(move |_, net: Value| {
        let (sh, _) = c()?;
        let Some(net) = int(&net) else { return Ok(0) };
        let w = sh.world.borrow();
        if let Some(id) = u8::try_from(net).ok().filter(|i| *i != 0) {
            return Ok(w.peds.get(&id).copied().unwrap_or(0));
        }
        Ok(w.entities.iter().find(|(_, e)| !e.pending && e.info.net_id == net).map_or(0, |(h, _)| *h))
    })?)?;

    let c = ctx.clone();
    n.set("player_ped", lua.create_function(move |_, p: Value| {
        let (sh, _) = c()?;
        Ok(player(&p).and_then(|id| sh.world.borrow().peds.get(&id).copied()).unwrap_or(0))
    })?)?;

    let c = ctx.clone();
    n.set("player_bucket", lua.create_function(move |_, p: Value| {
        let (sh, _) = c()?;
        Ok(player(&p).and_then(|id| sh.world.borrow().players.get(&id).map(|p| p.bucket)).unwrap_or(0))
    })?)?;

    let c = ctx.clone();
    n.set("set_player_bucket", lua.create_function(move |_, (p, b): (Value, Value)| {
        let (sh, _) = c()?;
        let bucket = bucket(&b, "SetPlayerRoutingBucket")?;
        let mut w = sh.world.borrow_mut();
        let Some(id) = player(&p).filter(|id| w.players.contains_key(id)) else { return Ok(()) };
        if let Some(info) = w.players.get_mut(&id) {
            info.bucket = bucket;
        }
        w.ops.push(WorldOp::PlayerBucket { player: id, bucket });
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("set_entity_bucket", lua.create_function(move |_, (e, b): (Value, Value)| {
        let (sh, _) = c()?;
        let bucket = bucket(&b, "SetEntityRoutingBucket")?;
        let Some(h) = int(&e).and_then(|i| u32::try_from(i).ok()) else { return Ok(()) };
        let mut w = sh.world.borrow_mut();
        if let Some(ent) = w.entities.get_mut(&h) {
            ent.info.bucket = bucket;
            w.ops.push(WorldOp::EntityBucket { handle: h, bucket });
        } else if let Some(&id) = w.ped_owner.get(&h) {
            // A player's ped goes where its player goes.
            if let Some(info) = w.players.get_mut(&id) {
                info.bucket = bucket;
            }
            w.ops.push(WorldOp::PlayerBucket { player: id, bucket });
        }
        Ok(())
    })?)?;

    // SixM v0.2 (protocol 7): (health, max health, armor, dead, weapon in hand, killer's ped, cause of death) of a
    // player's ped; nothing for another handle.
    let c = ctx.clone();
    n.set("ped_combat", lua.create_function(move |lua, e: Value| {
        let (sh, _) = c()?;
        let w = sh.world.borrow();
        let Some(id) = int(&e).and_then(|i| u32::try_from(i).ok()).and_then(|h| w.ped_player(h)) else { return Ok(MultiValue::new()) };
        let i = w.combat.get(&id).cloned().unwrap_or_default();
        let killer_ped = if i.killer == 0 { 0 } else { w.peds.get(&i.killer).copied().unwrap_or(0) };
        (i64::from(i.health), i64::from(i.max_health), i64::from(i.armor), i.dead, signed(i.weapon), killer_ped, signed(i.cause)).into_lua_multi(lua)
    })?)?;

    // SixM v0.2 (protocol 25): the weapon hashes a player shows on its back (empty for nobody).
    let c = ctx.clone();
    n.set("back_weapons", lua.create_function(move |_, p: Value| {
        let (sh, _) = c()?;
        let w = sh.world.borrow();
        let id = int(&p).or_else(|| p.as_string().and_then(|s| s.to_string_lossy().parse().ok())).and_then(|i| u8::try_from(i).ok());
        Ok(id.and_then(|id| w.combat.get(&id)).map_or_else(Vec::new, |i| i.back.iter().map(|h| signed(*h)).collect::<Vec<_>>()))
    })?)?;

    // SixM v0.2 (protocol 7): weapon and armor changes on a player's ped. `kind`: give, remove, remove_all, ammo,
    // armor. Another handle is ignored (SixM has no server-side weapons for its own peds).
    let c = ctx.clone();
    let log = handle.clone();
    n.set("weapon_op", lua.create_function(move |_, (e, kind, a, b, f): (Value, String, Value, Value, Value)| {
        let (sh, _) = c()?;
        let count = |v: &Value, what: &str| -> mlua::Result<u16> {
            if v.is_nil() {
                return Ok(0);
            }
            Ok(num(v, what)?.clamp(0.0, f64::from(u16::MAX)) as u16)
        };
        let op = match kind.as_str() {
            "give" => WeaponOp::Give { weapon: model(&a)?, ammo: count(&b, "ammoCount")?, in_hand: matches!(f, Value::Boolean(true)) || int(&f).is_some_and(|i| i != 0) },
            "remove" => WeaponOp::Remove { weapon: model(&a)? },
            "remove_all" => WeaponOp::RemoveAll,
            "ammo" => WeaponOp::SetAmmo { weapon: model(&a)?, ammo: count(&b, "ammo")? },
            "armor" => WeaponOp::SetArmor { armor: num(&a, "amount")?.clamp(0.0, 100.0) as u8 },
            "health" => WeaponOp::SetHealth { health: num(&a, "health")?.clamp(1.0, 200.0) as u8 },
            "revive" => WeaponOp::Revive,
            other => return Err(lua_err(format!("unknown weapon change {other}"))),
        };
        let mut w = sh.world.borrow_mut();
        let Some(id) = int(&e).and_then(|i| u32::try_from(i).ok()).and_then(|h| w.ped_player(h)) else {
            drop(w);
            log.log(true, "weapons and armor can only be changed on a player's ped (GetPlayerPed)");
            return Ok(());
        };
        // Reads see the request at once, as with entities; the host's next report confirms or corrects it.
        let info = w.combat.entry(id).or_default();
        match &op {
            WeaponOp::Give { weapon, ammo, in_hand } => {
                match info.weapons.iter_mut().find(|(h, _)| h == weapon) {
                    Some((_, a)) => *a = a.saturating_add(*ammo),
                    None => info.weapons.push((*weapon, *ammo)),
                }
                if *in_hand {
                    info.weapon = *weapon;
                }
            }
            WeaponOp::Remove { weapon } => {
                info.weapons.retain(|(h, _)| h != weapon);
                if info.weapon == *weapon {
                    info.weapon = 0;
                }
            }
            WeaponOp::RemoveAll => {
                info.weapons.clear();
                info.weapon = 0;
            }
            WeaponOp::SetAmmo { weapon, ammo } => {
                if let Some((_, a)) = info.weapons.iter_mut().find(|(h, _)| h == weapon) {
                    *a = *ammo;
                }
            }
            WeaponOp::SetArmor { armor } => {
                if !info.dead {
                    info.armor = *armor;
                }
            }
            WeaponOp::SetHealth { health } => {
                if !info.dead {
                    info.health = *health;
                }
            }
            WeaponOp::Revive => {
                if info.dead {
                    info.dead = false;
                    info.health = info.max_health.max(1);
                    info.armor = 0;
                }
            }
        }
        w.ops.push(WorldOp::Weapons { player: id, op });
        Ok(())
    })?)?;

    // SixM v0.2: `GetEntityPopulationType`: FiveM's ePopulationType numbers. Script entities are mission entities
    // (7); an ambient entity in its `entityCreating` handler is 2 (parked car), 4 (NPC in a scenario) or 5
    // (ambient); players' peds and unknown handles are 0.
    let c = ctx.clone();
    n.set("population", lua.create_function(move |_, e: Value| {
        let (sh, _) = c()?;
        let Some(h) = int(&e).and_then(|i| u32::try_from(i).ok()) else { return Ok(0) };
        let w = sh.world.borrow();
        Ok(match w.target(h) {
            Target::Entity(e) if !e.pending => POPTYPE_MISSION,
            Target::Creating(_, pop) => pop,
            _ => 0,
        })
    })?)?;

    let c = ctx.clone();
    n.set("set_population", lua.create_function(move |_, (b, enabled): (Value, Value)| {
        let (sh, _) = c()?;
        let bucket = bucket(&b, "SetRoutingBucketPopulationEnabled")?;
        let enabled = match enabled {
            Value::Boolean(v) => v,
            Value::Integer(i) => i != 0,
            Value::Number(n) => n != 0.0,
            _ => return Err(lua_err("SetRoutingBucketPopulationEnabled: mode must be true or false")),
        };
        sh.world.borrow_mut().ops.push(WorldOp::Population { bucket, enabled });
        Ok(())
    })?)?;

    // SixM v0.6: SixM.ExemptPlayerMovement(player, seconds): the cheat checks let this player move freely for a
    // while. For scripts that move players on purpose; every call is the calling resource's to answer for.
    let c = ctx.clone();
    n.set("exempt_movement", lua.create_function(move |_, (p, secs): (Value, Value)| {
        let (sh, res) = c()?;
        let secs = num(&secs, "seconds")?;
        let ms = (secs.clamp(0.0, f64::from(MAX_EXEMPT_MS) / 1000.0) * 1000.0) as u32;
        let mut w = sh.world.borrow_mut();
        let Some(id) = player(&p).filter(|id| w.players.contains_key(id)) else { return Ok(false) };
        w.ops.push(WorldOp::ExemptMovement { player: id, ms, resource: res });
        Ok(true)
    })?)?;

    // SixM v0.2 (protocol 18): server-side explosions and fires (docs/sixm/effects.md). FiveM has these as
    // client natives; SixM's server scripts get the same names, in routing bucket 0 or the one given.
    let c = ctx.clone();
    n.set("add_explosion", lua.create_function(move |_, args: MultiValue| {
        let (sh, _) = c()?;
        let a: Vec<Value> = args.into_iter().collect();
        let arg = |i: usize| a.get(i).cloned().unwrap_or(Value::Nil);
        let truthy = |v: Value| matches!(v, Value::Boolean(true)) || int(&v).is_some_and(|i| i != 0);
        let pos = [num(&arg(0), "x")?, num(&arg(1), "y")?, num(&arg(2), "z")?];
        let kind = int(&arg(3)).and_then(|k| u16::try_from(k).ok()).ok_or_else(|| lua_err("AddExplosion: explosionType must be 0 to 65535"))?;
        let scale = num(&arg(4), "damageScale")? as f32;
        let shake = num(&arg(7), "cameraShake").unwrap_or(1.0) as f32;
        let mut w = sh.world.borrow_mut();
        // arg 8: an owner ped (AddOwnedExplosion), arg 9: a routing bucket (SixM.AddExplosionInBucket).
        let owner = match arg(8) {
            Value::Nil => 0,
            v => int(&v).and_then(|h| u32::try_from(h).ok()).and_then(|h| w.ped_player(h)).unwrap_or(0),
        };
        let bucket = match arg(9) {
            Value::Nil => w.players.get(&owner).map_or(0, |p| p.bucket),
            v => bucket(&v, "SixM.AddExplosionInBucket")?,
        };
        w.ops.push(WorldOp::Explosion { bucket, kind, pos, scale, shake, audible: truthy(arg(5)), invisible: truthy(arg(6)), owner });
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("start_fire", lua.create_function(move |_, (x, y, z, children, gas, b): (Value, Value, Value, Value, Value, Value)| {
        let (sh, res) = c()?;
        let pos = [num(&x, "x")?, num(&y, "y")?, num(&z, "z")?];
        let children = int(&children).unwrap_or(0).clamp(0, i64::from(MAX_FIRE_CHILDREN)) as u8;
        let gas = matches!(gas, Value::Boolean(true)) || int(&gas).is_some_and(|i| i != 0);
        let bucket = match b {
            Value::Nil => 0,
            v => bucket(&v, "SixM.StartScriptFireInBucket")?,
        };
        let mut w = sh.world.borrow_mut();
        let Some(handle) = w.handle() else { return Ok(0) };
        w.fires.insert(handle, res.clone());
        w.ops.push(WorldOp::Fire { handle, resource: res, bucket, pos, children, gas });
        Ok(i64::from(handle))
    })?)?;

    let c = ctx.clone();
    n.set("remove_fire", lua.create_function(move |_, h: Value| {
        let (sh, _) = c()?;
        let mut w = sh.world.borrow_mut();
        if let Some(handle) = int(&h).and_then(|h| u32::try_from(h).ok()).filter(|h| w.fires.contains_key(h)) {
            w.fires.remove(&handle);
            w.ops.push(WorldOp::FireOut { handle });
        }
        Ok(())
    })?)?;

    let c = ctx.clone();
    n.set("stop_fire_in_range", lua.create_function(move |_, (x, y, z, r, b): (Value, Value, Value, Value, Value)| {
        let (sh, _) = c()?;
        let pos = [num(&x, "x")?, num(&y, "y")?, num(&z, "z")?];
        let radius = num(&r, "radius")?.clamp(0.0, MAX_FIRE_RADIUS) as f32;
        let bucket = match b {
            Value::Nil => 0,
            v => bucket(&v, "SixM.StopFireInRangeInBucket")?,
        };
        sh.world.borrow_mut().ops.push(WorldOp::FireClear { bucket, pos, radius });
        Ok(())
    })?)?;

    // SixM v0.2 (protocol 17): wanted levels and police. A level is capped at the player's bucket's maximum, as the
    // server will; reads see the script's own change at once.
    let c = ctx.clone();
    n.set("set_wanted", lua.create_function(move |_, (p, l): (Value, Value)| {
        let (sh, _) = c()?;
        let level = num(&l, "SetPlayerWantedLevel: wantedLevel")?.clamp(0.0, f64::from(revived_proto::MAX_WANTED_LEVEL)) as u8;
        let mut w = sh.world.borrow_mut();
        let Some(id) = player(&p).filter(|id| w.players.contains_key(id)) else { return Ok(false) };
        let bucket = w.players.get(&id).map_or(0, |p| p.bucket);
        let level = level.min(w.rules(bucket).max);
        w.wanted.insert(id, level);
        w.ops.push(WorldOp::Wanted { player: id, level });
        Ok(true)
    })?)?;
    let c = ctx.clone();
    n.set("wanted", lua.create_function(move |_, p: Value| {
        let (sh, _) = c()?;
        let w = sh.world.borrow();
        Ok(player(&p).and_then(|id| w.wanted.get(&id).copied()).unwrap_or(0))
    })?)?;
    let c = ctx.clone();
    n.set("set_max_wanted", lua.create_function(move |_, (l, b): (Value, Value)| {
        let (sh, _) = c()?;
        let level = num(&l, "SetMaxWantedLevel: maxWantedLevel")?.clamp(0.0, f64::from(revived_proto::MAX_WANTED_LEVEL)) as u8;
        let bucket = if matches!(b, Value::Nil) { 0 } else { bucket(&b, "SetMaxWantedLevel")? };
        let mut w = sh.world.borrow_mut();
        let rules = WantedRules { max: level, ..w.rules(bucket) };
        w.wanted_rules.insert(bucket, rules);
        let in_bucket: Vec<u8> = w.players.iter().filter(|(_, p)| p.bucket == bucket).map(|(id, _)| *id).collect();
        for id in in_bucket {
            if let Some(l) = w.wanted.get_mut(&id) {
                *l = (*l).min(level);
            }
        }
        w.ops.push(WorldOp::MaxWanted { bucket, level });
        Ok(())
    })?)?;
    let c = ctx.clone();
    n.set("max_wanted", lua.create_function(move |_, b: Value| {
        let (sh, _) = c()?;
        let bucket = if matches!(b, Value::Nil) { 0 } else { bucket(&b, "GetMaxWantedLevel")? };
        let max = sh.world.borrow().rules(bucket).max;
        Ok(max)
    })?)?;
    let c = ctx.clone();
    n.set("set_dispatch", lua.create_function(move |_, (s, on, b): (Value, Value, Value)| {
        let (sh, _) = c()?;
        let service = int(&s).filter(|s| (1..=i64::from(revived_proto::dispatch::MAX)).contains(s)).ok_or_else(|| {
            lua_err("EnableDispatchService: dispatchService must be 1 to 15 (FiveM's dispatch service numbers)")
        })? as u8;
        let active = matches!(on, Value::Boolean(true)) || int(&on).is_some_and(|i| i != 0);
        let bucket = if matches!(b, Value::Nil) { 0 } else { bucket(&b, "EnableDispatchService")? };
        let mut w = sh.world.borrow_mut();
        let mut rules = w.rules(bucket);
        if active {
            rules.dispatch_off &= !(1 << service);
        } else {
            rules.dispatch_off |= 1 << service;
        }
        w.wanted_rules.insert(bucket, rules);
        w.ops.push(WorldOp::Dispatch { bucket, service, active });
        Ok(())
    })?)?;
    let c = ctx.clone();
    n.set("dispatch_active", lua.create_function(move |_, (s, b): (Value, Value)| {
        let (sh, _) = c()?;
        let Some(service) = int(&s).filter(|s| (1..=i64::from(revived_proto::dispatch::MAX)).contains(s)) else { return Ok(false) };
        let bucket = if matches!(b, Value::Nil) { 0 } else { bucket(&b, "IsDispatchServiceActive")? };
        let off = sh.world.borrow().rules(bucket).dispatch_off;
        Ok(off & (1 << service) == 0)
    })?)?;

    // SixM v0.2 (protocol 13): animations, scenarios and attachments on a player's ped or a server entity.
    // `kind`: play, stop, clear, scenario, attach, detach; arguments as natives.lua passes them.
    let c = ctx.clone();
    let log = handle.clone();
    n.set("anim", lua.create_function(move |_, (kind, e, args): (String, Value, mlua::Variadic<Value>)| {
        use revived_proto::anim::{self as an, valid_name};
        use revived_proto::{EntityRef, Event};
        let (sh, _) = c()?;
        let arg = |i: usize| args.get(i).cloned().unwrap_or(Value::Nil);
        let f = |i: usize, default: f64, what: &str| -> mlua::Result<f32> { if arg(i).is_nil() { Ok(default as f32) } else { Ok(num(&arg(i), what)? as f32) } };
        let text = |i: usize, what: &str| -> mlua::Result<String> {
            match arg(i) {
                Value::String(s) => {
                    let s = s.to_str().map(|s| s.to_string()).unwrap_or_default();
                    if valid_name(&s) { Ok(s) } else { Err(lua_err(format!("{what} must be 1 to {} printable ASCII characters", an::MAX_ANIM_NAME))) }
                }
                _ => Err(lua_err(format!("{what} must be a string"))),
            }
        };
        let flag = |i: usize| matches!(arg(i), Value::Boolean(true)) || int(&arg(i)).is_some_and(|i| i != 0);
        let w = sh.world.borrow();
        let target = |v: &Value| -> Option<AnimTarget> {
            let h = int(v).and_then(|i| u32::try_from(i).ok())?;
            match w.target(h) {
                Target::Ped(id, _) => Some(AnimTarget::Player(id)),
                Target::Entity(_) => Some(AnimTarget::Entity(h)),
                Target::Creating(..) | Target::None => None,
            }
        };
        let Some(t) = target(&e) else {
            drop(w);
            log.log(true, format!("{kind}: no such ped or entity (a player's ped from GetPlayerPed, or an entity this server made)"));
            return Ok(false);
        };
        let me = EntityRef::Player(0);
        let mut to = None;
        let event = match kind.as_str() {
            "play" => Event::Anim {
                id: 0,
                ped: me,
                dict: text(0, "animDictionary")?,
                name: text(1, "animationName")?,
                blend_in: f(2, 8.0, "blendInSpeed")?,
                blend_out: f(3, 8.0, "blendOutSpeed")?,
                duration_ms: f(4, -1.0, "duration")?.clamp(-1.0, i32::MAX as f32) as i32,
                flags: int(&arg(5)).unwrap_or(0) as u32,
                rate: f(6, 0.0, "playbackRate")?.clamp(0.0, an::MAX_ANIM_RATE),
            },
            "stop" => Event::AnimStop { id: 0, ped: me, dict: text(0, "animDictionary")?, name: text(1, "animationName")?, blend_out: f(2, 8.0, "blendOutSpeed")? },
            "clear" => Event::TaskClear { id: 0, ped: me, how: (int(&arg(0)).unwrap_or(0) as u8).min(an::clear_how::SECONDARY) },
            "scenario" => {
                let at = !arg(1).is_nil();
                let pos = if at { [f(1, 0.0, "x")?, f(2, 0.0, "y")?, f(3, 0.0, "z")?] } else { [0.0; 3] };
                let mut flags = if at { an::scenario_flags::AT_POSITION } else { 0 };
                if flag(5) {
                    flags |= an::scenario_flags::PLAY_ENTER;
                }
                Event::Scenario { id: 0, ped: me, name: text(0, "scenarioName")?, pos, heading: f(4, 0.0, "heading")?.rem_euclid(360.0), flags }
            }
            "attach" => {
                let Some(other) = target(&arg(0)) else {
                    drop(w);
                    log.log(true, "AttachEntityToEntity: no such entity to attach to");
                    return Ok(false);
                };
                if other == t {
                    return Err(lua_err("AttachEntityToEntity: an entity can't be attached to itself"));
                }
                to = Some(other);
                let offset = [f(2, 0.0, "xPos")?, f(3, 0.0, "yPos")?, f(4, 0.0, "zPos")?];
                if offset.iter().any(|v| v.abs() > an::MAX_ATTACH_OFFSET) {
                    return Err(lua_err(format!("AttachEntityToEntity: offsets are at most {} m", an::MAX_ATTACH_OFFSET)));
                }
                let mut flags = 0;
                for (i, bit) in [(9, an::attach_flags::SOFT_PINNING), (10, an::attach_flags::COLLISION), (11, an::attach_flags::IS_PED), (13, an::attach_flags::FIXED_ROT)] {
                    if flag(i) {
                        flags |= bit;
                    }
                }
                Event::Attach {
                    id: 0,
                    entity: me,
                    to: me,
                    bone: int(&arg(1)).unwrap_or(0).clamp(-1, i64::from(i32::MAX)) as i32,
                    offset,
                    rot: [f(5, 0.0, "xRot")?, f(6, 0.0, "yRot")?, f(7, 0.0, "zRot")?],
                    flags,
                }
            }
            "detach" => {
                let mut flags = 0;
                if flag(0) {
                    flags |= an::detach_flags::DYNAMIC;
                }
                if flag(1) {
                    flags |= an::detach_flags::COLLISION;
                }
                Event::Detach { id: 0, entity: me, flags }
            }
            other => return Err(lua_err(format!("unknown animation call {other}"))),
        };
        drop(w);
        sh.world.borrow_mut().ops.push(WorldOp::Anim { target: t, to, event });
        Ok(true)
    })?)?;

    let c = ctx.clone();
    n.set("set_lockdown", lua.create_function(move |_, (b, mode): (Value, String)| {
        let (sh, _) = c()?;
        let bucket = bucket(&b, "SetRoutingBucketEntityLockdownMode")?;
        let mode = Lockdown::parse(&mode).ok_or_else(|| {
            lua_err(format!("SetRoutingBucketEntityLockdownMode: {mode:?} is not a mode (strict, relaxed or inactive)"))
        })?;
        let mut w = sh.world.borrow_mut();
        w.lockdown.insert(bucket, mode);
        w.ops.push(WorldOp::Lockdown { bucket, mode });
        Ok(())
    })?)?;

    clothes::install(n, lua, handle, ctx.clone())?; // SixM v0.4 (protocol 35)
    control::install(n, lua, handle, ctx.clone())?; // SixM v0.4 (protocol 31)
    pickups::install(n, lua, handle, ctx.clone())?; // SixM v0.2 (protocol 26)
    install_map(n, lua, ctx)
}

/// SixM v0.2 (protocol 12): a point from three script numbers.
fn point(x: &Value, y: &Value, z: &Value) -> mlua::Result<[f32; 3]> {
    Ok([num(x, "x")? as f32, num(y, "y")? as f32, num(z, "z")? as f32])
}

fn checked_name(v: &str, f: &str) -> mlua::Result<String> {
    map_name(v).ok_or_else(|| lua_err(format!("{f}: a name must be 1 to 64 bytes without control characters")))
}

impl World {
    /// Queues `change` for `bucket` if the server will take it: false when the bucket is full or the door unknown.
    fn map_change(&mut self, bucket: u8, change: MapChange) -> bool {
        let view = self.maps.entry(bucket).or_default();
        let ev = match &change {
            MapChange::Ipl { name, state } => {
                if *state != map_state::CLEAR && !view.ipls.contains_key(name) && view.ipls.len() >= MAX_MAP_IPLS {
                    return false;
                }
                WireEvent::MapIpl { name: name.clone(), state: *state }
            }
            MapChange::EntitySet { pos, name, state } => {
                let key = (pos.map(f32::to_bits), name.clone());
                if *state != map_state::CLEAR && !view.sets.contains_key(&key) && view.sets.len() >= MAX_MAP_ENTITY_SETS {
                    return false;
                }
                WireEvent::MapEntitySet { pos: *pos, name: name.clone(), state: *state }
            }
            MapChange::DoorAdd { hash, model, pos } => {
                let old = view.doors.get(hash).copied();
                if old.is_none() && view.doors.len() >= MAX_MAP_DOORS {
                    return false;
                }
                let (state, ratio) = old.map_or((door_state::UNLOCKED, None), |d| (d.state, d.ratio));
                WireEvent::MapDoor { hash: *hash, model: *model, pos: *pos, state, ratio }
            }
            MapChange::DoorRemove { hash } => {
                if !view.doors.contains_key(hash) {
                    return false;
                }
                WireEvent::MapDoor { hash: *hash, model: 0, pos: [0.0; 3], state: door_state::REMOVED, ratio: None }
            }
            MapChange::DoorState { hash, state } => {
                let Some(d) = view.doors.get(hash) else { return false };
                WireEvent::MapDoor { hash: *hash, model: d.model, pos: d.pos, state: *state, ratio: d.ratio }
            }
            MapChange::DoorRatio { hash, ratio } => {
                let Some(d) = view.doors.get(hash) else { return false };
                WireEvent::MapDoor { hash: *hash, model: d.model, pos: d.pos, state: d.state, ratio: *ratio }
            }
        };
        view.apply(&ev);
        self.ops.push(WorldOp::Map { bucket, change });
        true
    }

    fn map_view(&self, bucket: u8) -> Option<&MapView> {
        self.maps.get(&bucket)
    }
}

/// SixM v0.2 (protocol 12): the routing bucket map state natives (`N.map_*`, wrapped in natives.lua).
fn install_map(n: &Table, lua: &Lua, ctx: impl Fn() -> mlua::Result<(std::rc::Rc<Shared>, String)> + Clone + 'static) -> mlua::Result<()> {
    fn state_arg(v: &Value, max: u8, f: &str) -> mlua::Result<u8> {
        int(v).and_then(|i| u8::try_from(i).ok()).filter(|s| *s <= max).ok_or_else(|| lua_err(format!("{f}: the state must be 0 to {max}")))
    }

    let c = ctx.clone();
    n.set("map_ipl", lua.create_function(move |_, (b, name, state): (Value, String, Value)| {
        let (sh, _) = c()?;
        let f = "SetRoutingBucketIpl";
        let (bucket, name, state) = (bucket(&b, f)?, checked_name(&name, f)?, state_arg(&state, map_state::MAX, f)?);
        let done = sh.world.borrow_mut().map_change(bucket, MapChange::Ipl { name, state });
        Ok(done)
    })?)?;

    let c = ctx.clone();
    n.set("map_entity_set", lua.create_function(move |_, (b, x, y, z, name, state): (Value, Value, Value, Value, String, Value)| {
        let (sh, _) = c()?;
        let f = "SetRoutingBucketInteriorEntitySet";
        let (bucket, pos, name, state) = (bucket(&b, f)?, point(&x, &y, &z)?, checked_name(&name, f)?, state_arg(&state, map_state::MAX, f)?);
        let done = sh.world.borrow_mut().map_change(bucket, MapChange::EntitySet { pos, name, state });
        Ok(done)
    })?)?;

    let c = ctx.clone();
    n.set("map_door_add", lua.create_function(move |_, (b, hash, m, x, y, z): (Value, Value, Value, Value, Value, Value)| {
        let (sh, _) = c()?;
        let (bucket, hash, model, pos) = (bucket(&b, "AddRoutingBucketDoor")?, model(&hash)?, model(&m)?, point(&x, &y, &z)?);
        let done = sh.world.borrow_mut().map_change(bucket, MapChange::DoorAdd { hash, model, pos });
        Ok(done)
    })?)?;

    let c = ctx.clone();
    n.set("map_door_remove", lua.create_function(move |_, (b, hash): (Value, Value)| {
        let (sh, _) = c()?;
        let (bucket, hash) = (bucket(&b, "RemoveRoutingBucketDoor")?, model(&hash)?);
        let done = sh.world.borrow_mut().map_change(bucket, MapChange::DoorRemove { hash });
        Ok(done)
    })?)?;

    let c = ctx.clone();
    n.set("map_door_state", lua.create_function(move |_, (b, hash, state): (Value, Value, Value)| {
        let (sh, _) = c()?;
        let f = "SetRoutingBucketDoorState";
        let (bucket, hash, state) = (bucket(&b, f)?, model(&hash)?, state_arg(&state, door_state::MAX, f)?);
        let done = sh.world.borrow_mut().map_change(bucket, MapChange::DoorState { hash, state });
        Ok(done)
    })?)?;

    let c = ctx.clone();
    n.set("map_door_ratio", lua.create_function(move |_, (b, hash, ratio): (Value, Value, Value)| {
        let (sh, _) = c()?;
        let f = "SetRoutingBucketDoorOpenRatio";
        let (bucket, hash) = (bucket(&b, f)?, model(&hash)?);
        let ratio = match ratio {
            Value::Nil => None,
            v => Some(num(&v, "ratio")?.clamp(-1.0, 1.0) as f32),
        };
        let done = sh.world.borrow_mut().map_change(bucket, MapChange::DoorRatio { hash, ratio });
        Ok(done)
    })?)?;

    // Reads: N.map_get('ipl', bucket, name) -> state; ('set', bucket, x, y, z, name) -> state;
    // ('door', bucket, hash) -> state, ratio, model, x, y, z (nil if no such door); ('ipls', bucket) -> {name = state}.
    let c = ctx;
    n.set("map_get", lua.create_function(move |lua, (what, b, rest): (String, Value, mlua::Variadic<Value>)| {
        let (sh, _) = c()?;
        let bucket = bucket(&b, "GetRoutingBucketMapState")?;
        let w = sh.world.borrow();
        let empty = MapView::default();
        let view = w.map_view(bucket).unwrap_or(&empty);
        let arg = |i: usize| rest.get(i).cloned().unwrap_or(Value::Nil);
        let text = |v: Value| -> mlua::Result<String> {
            match v {
                Value::String(s) => Ok(s.to_str()?.to_string()),
                _ => Err(lua_err("a name must be a string")),
            }
        };
        match what.as_str() {
            "ipl" => {
                let name = map_name(&text(arg(0))?).unwrap_or_default();
                view.ipls.get(&name).copied().unwrap_or(map_state::CLEAR).into_lua_multi(lua)
            }
            "set" => {
                let pos = point(&arg(0), &arg(1), &arg(2))?;
                let name = map_name(&text(arg(3))?).unwrap_or_default();
                view.sets.get(&(pos.map(f32::to_bits), name)).map_or(map_state::CLEAR, |v| v.1).into_lua_multi(lua)
            }
            "door" => match view.doors.get(&model(&arg(0))?) {
                Some(DoorView { model, pos, state, ratio }) => {
                    (*state, ratio.map(f64::from), signed(*model), f64::from(pos[0]), f64::from(pos[1]), f64::from(pos[2])).into_lua_multi(lua)
                }
                None => Value::Nil.into_lua_multi(lua),
            },
            "ipls" => {
                let t = lua.create_table()?;
                for (name, state) in &view.ipls {
                    t.set(name.as_str(), *state == map_state::ACTIVE)?;
                }
                t.into_lua_multi(lua)
            }
            _ => Err(lua_err(format!("unknown map state {what:?}"))),
        }
    })?)?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exhausted_handles_do_not_alias_player_peds() {
        let mut w = World::default();
        w.player_joined(1);
        w.last_handle = u32::MAX - 1;
        w.player_joined(2);
        assert_eq!(w.peds.get(&2), Some(&u32::MAX));
        w.player_joined(3);
        assert!(w.players.contains_key(&3));
        assert!(!w.peds.contains_key(&3));
        assert_eq!(w.ped_player(1), Some(1));
        assert_eq!(w.ped_player(u32::MAX), Some(2));
        w.player_dropped(2);
        w.player_joined(4);
        assert!(!w.peds.contains_key(&4));
        assert_eq!(w.ped_player(u32::MAX), None);
    }

    #[test]
    fn exhausted_handles_refuse_lua_creation_without_queueing_an_op() {
        use std::sync::atomic::{AtomicU32, Ordering};

        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = loop {
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!("sixm-lua-handle-limit-{}-{n}", std::process::id()));
            match std::fs::create_dir(&path) {
                Ok(()) => break path,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("could not create the test resource directory: {e}"),
            }
        };
        let resource = root.join("test");
        std::fs::create_dir(&resource).unwrap();
        std::fs::write(resource.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n").unwrap();
        std::fs::write(resource.join("server.lua"), r#"
            assert(CreateVehicle(1, 0, 0, 0, 0) == 4294967295)
            for i = 1, 2 do
                local ok, why = pcall(CreateVehicle, 1, 0, 0, 0, 0)
                if ok or not tostring(why):find('entity handle space exhausted', 1, true) then
                    print('creation was not refused: ' .. tostring(why))
                end
            end
        "#).unwrap();
        let rt = crate::LuaRuntime::new(&root, crate::Limits::default());
        rt.side.world.borrow_mut().last_handle = u32::MAX - 1;
        let mut manager = sixm_resources::Manager::new(&root, rt);
        let started = manager.run_line("ensure test").unwrap().unwrap();
        let rt = manager.runtime_mut();
        let log = rt.take_log();
        let ops = rt.take_world_ops();
        let handles: Vec<_> = rt.side.world.borrow().entities.keys().copied().collect();
        std::fs::remove_dir_all(root).unwrap();
        assert!(started.ok(), "{:?}", started.events);
        assert!(log.is_empty(), "{log:?}");
        assert!(matches!(ops.as_slice(), [WorldOp::Create { handle: u32::MAX, .. }]));
        assert_eq!(handles, vec![u32::MAX]);
    }

    #[test]
    fn hash_key_is_one_at_a_time_over_lowercase() {
        // Reference values of the public Jenkins one-at-a-time hash.
        assert_eq!(hash_key(b"a") as u32, 0xca2e9442);
        // FiveM's documented GetHashKey('adder').
        assert_eq!(hash_key(b"adder"), -1216765807);
        assert_eq!(hash_key(b"ADDER"), hash_key(b"adder"));
        assert_eq!(hash_key(b""), 0);
    }
}
