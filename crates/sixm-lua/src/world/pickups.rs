//! SixM v0.2 (protocol 26): pickups the server holds (docs/sixm/pickups.md): FiveM's `CreatePickup` family as server
//! functions, with names, arguments and behaviour from the public native reference.
//!
//! In FiveM each client's game makes pickups and decides who collected one. Here a server script makes them, the
//! server decides who collects one from where the players are, and gives the reward itself. A pickup's handle is
//! also its number on the wire: handles are never reused.

use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::OnceLock;

use revived_proto::pickup::{valid_place, MAX_PICKUPS};
use sixm_lua_core::mlua::{self, IntoLuaMulti, Lua, Table, Value};
use sixm_lua_core::ResHandle;

use super::{bucket, degrees, hash_key, int, lua_err, model, num, point, signed, Shared, World, WorldOp};

/// How near a player's ped must come, in metres, unless a script says otherwise.
const DEFAULT_PICKUP_RADIUS: f32 = 2.0;
const MAX_PICKUP_RADIUS: f32 = 50.0;
/// The longest `SetPickupRegenerationTime`: a day, in milliseconds.
const MAX_PICKUP_REGEN_MS: u32 = 86_400_000;
/// What a pickup gives when its script names no amount.
const DEFAULT_AMMO: u16 = 30;
const DEFAULT_POINTS: u8 = 100;

/// What collecting a pickup gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickupReward {
    /// The weapon with `ammo`, or only the ammo when the player holds it already.
    Weapon { weapon: u32, ammo: u16 },
    /// Ammo for a weapon the player holds; `weapon` 0: the one in its hand.
    Ammo { weapon: u32, ammo: u16 },
    /// Health points of 200.
    Health { amount: u8 },
    /// Armour points of 100.
    Armour { amount: u8 },
    /// Nothing: scripts hear of it and do the rest.
    Custom,
}

impl PickupReward {
    /// The name scripts use (`SetPickupReward`, the events' `reward`).
    pub fn name(&self) -> &'static str {
        match self {
            PickupReward::Weapon { .. } => "weapon",
            PickupReward::Ammo { .. } => "ammo",
            PickupReward::Health { .. } => "health",
            PickupReward::Armour { .. } => "armour",
            PickupReward::Custom => "custom",
        }
    }

    /// (weapon, amount), 0 where it has none.
    pub fn parts(&self) -> (u32, u16) {
        match *self {
            PickupReward::Weapon { weapon, ammo } | PickupReward::Ammo { weapon, ammo } => (weapon, ammo),
            PickupReward::Health { amount } | PickupReward::Armour { amount } => (0, u16::from(amount)),
            PickupReward::Custom => (0, 0),
        }
    }

    /// `amount` of nothing or less: the default.
    fn of(name: &str, amount: i64, weapon: u32) -> Option<Self> {
        let ammo = if amount <= 0 { DEFAULT_AMMO } else { amount.min(i64::from(u16::MAX)) as u16 };
        let points = |max: i64| if amount <= 0 { DEFAULT_POINTS } else { amount.min(max) as u8 };
        Some(match name {
            "weapon" if weapon != 0 => PickupReward::Weapon { weapon, ammo },
            "ammo" => PickupReward::Ammo { weapon, ammo },
            "health" => PickupReward::Health { amount: points(200) },
            "armour" | "armor" => PickupReward::Armour { amount: points(100) },
            "custom" => PickupReward::Custom,
            _ => return None,
        })
    }
}

/// A pickup as a script described it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PickupSpec {
    /// The pickup type's hash as the script gave it (`PICKUP_WEAPON_PISTOL`, or any of its own).
    pub hash: u32,
    /// The prop's model hash; 0 shows nothing.
    pub model: u32,
    pub pos: [f32; 3],
    /// Degrees, 0..360.
    pub heading: f32,
    pub reward: PickupReward,
    /// How near a player must come, in metres.
    pub radius: f32,
    /// It comes back this long after it was collected; 0: it doesn't.
    pub regen_ms: u32,
    /// It is gone for good once collected (`CreateAmbientPickup`).
    pub once: bool,
}

/// What a script asked for a pickup.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PickupChange {
    Create(PickupSpec),
    Remove,
    Reward(PickupReward),
    Radius(f32),
    Regen(u32),
    /// `ForcePickupRegenerate`: it can be collected again now.
    Regenerate,
    /// To another routing bucket.
    Move(u8),
}

/// The pickup types with a public name that scripts pass as a hash. A name passed as a string needs no entry.
const WEAPONS: &[&str] = &[
    "ADVANCEDRIFLE", "APPISTOL", "ASSAULTRIFLE", "ASSAULTRIFLE_MK2", "ASSAULTSHOTGUN", "ASSAULTSMG", "AUTOSHOTGUN",
    "BAT", "BATTLEAXE", "BOTTLE", "BULLPUPRIFLE", "BULLPUPRIFLE_MK2", "BULLPUPSHOTGUN", "CARBINERIFLE",
    "CARBINERIFLE_MK2", "CERAMICPISTOL", "COMBATMG", "COMBATMG_MK2", "COMBATPDW", "COMBATPISTOL", "COMBATSHOTGUN",
    "COMPACTLAUNCHER", "COMPACTRIFLE", "CROWBAR", "DAGGER", "DBSHOTGUN", "DOUBLEACTION", "FIREWORK", "FLAREGUN",
    "FLASHLIGHT", "GADGETPISTOL", "GOLFCLUB", "GRENADE", "GRENADELAUNCHER", "GUSENBERG", "HAMMER", "HATCHET",
    "HEAVYPISTOL", "HEAVYSHOTGUN", "HEAVYSNIPER", "HEAVYSNIPER_MK2", "HOMINGLAUNCHER", "KNIFE", "KNUCKLE", "MACHETE",
    "MACHINEPISTOL", "MARKSMANPISTOL", "MARKSMANRIFLE", "MARKSMANRIFLE_MK2", "MG", "MICROSMG", "MILITARYRIFLE",
    "MINIGUN", "MINISMG", "MOLOTOV", "MUSKET", "NAVYREVOLVER", "NIGHTSTICK", "PETROLCAN", "PIPEBOMB", "PISTOL",
    "PISTOL50", "PISTOL_MK2", "POOLCUE", "PROXMINE", "PUMPSHOTGUN", "PUMPSHOTGUN_MK2", "RAILGUN", "RAYCARBINE",
    "RAYMINIGUN", "RAYPISTOL", "REVOLVER", "REVOLVER_MK2", "RPG", "SAWNOFFSHOTGUN", "SMG", "SMG_MK2", "SMOKEGRENADE",
    "SNIPERRIFLE", "SNSPISTOL", "SNSPISTOL_MK2", "SPECIALCARBINE", "SPECIALCARBINE_MK2", "STICKYBOMB",
    "STONE_HATCHET", "STUNGUN", "SWITCHBLADE", "VINTAGEPISTOL", "WRENCH",
];
const OTHERS: &[&str] = &[
    "PICKUP_AMMO_BULLET_MP", "PICKUP_AMMO_FIREWORK", "PICKUP_AMMO_FLAREGUN", "PICKUP_AMMO_GRENADELAUNCHER",
    "PICKUP_AMMO_HOMINGLAUNCHER", "PICKUP_AMMO_MG", "PICKUP_AMMO_MINIGUN", "PICKUP_AMMO_MISSILE_MP",
    "PICKUP_AMMO_PISTOL", "PICKUP_AMMO_RIFLE", "PICKUP_AMMO_RPG", "PICKUP_AMMO_SHOTGUN", "PICKUP_AMMO_SMG",
    "PICKUP_AMMO_SNIPER", "PICKUP_ARMOUR_STANDARD", "PICKUP_HEALTH_SNACK", "PICKUP_HEALTH_STANDARD",
];

/// What a pickup type is by its name: the reward's name and the weapon it is about. Ammo types name GTA V's ammo
/// kinds, which SixM doesn't have: they are ammo for the weapon in hand.
fn by_name(name: &str) -> (&'static str, u32) {
    let name = name.to_ascii_uppercase();
    if let Some(weapon) = name.strip_prefix("PICKUP_WEAPON_").filter(|w| !w.is_empty()) {
        ("weapon", hash_key(format!("WEAPON_{weapon}").as_bytes()) as u32)
    } else if name.starts_with("PICKUP_AMMO_") {
        ("ammo", 0)
    } else if name.starts_with("PICKUP_HEALTH_") {
        ("health", 0)
    } else if name.starts_with("PICKUP_ARMOUR_") {
        ("armour", 0)
    } else {
        ("custom", 0)
    }
}

fn by_hash(hash: u32) -> (&'static str, u32) {
    static KNOWN: OnceLock<BTreeMap<u32, (&'static str, u32)>> = OnceLock::new();
    let known = KNOWN.get_or_init(|| {
        let weapons = WEAPONS.iter().map(|w| format!("PICKUP_WEAPON_{w}"));
        weapons.chain(OTHERS.iter().map(|n| n.to_string())).map(|n| (hash_key(n.as_bytes()) as u32, by_name(&n))).collect()
    });
    known.get(&hash).copied().unwrap_or(("custom", 0))
}

/// A pickup type as a script passes it: its hash, and what it is.
fn pickup_type(v: &Value) -> mlua::Result<(u32, (&'static str, u32))> {
    let hash = model(v)?;
    Ok(match v {
        Value::String(s) if int(v).is_none() => (hash, by_name(&s.to_str()?)),
        _ => (hash, by_hash(hash)),
    })
}

/// A pickup as scripts read it.
pub(super) struct Held {
    resource: String,
    bucket: u8,
    spec: PickupSpec,
    collected: bool,
    /// The server has reported it: once it no longer does, it is gone.
    made: bool,
}

impl World {
    /// Queues `change` for pickup `id`. False: no such pickup, or the bucket it would move to is full.
    fn pickup_change(&mut self, id: u32, change: PickupChange) -> bool {
        if let PickupChange::Move(to) = change {
            if self.pickups.get(&id).is_some_and(|p| p.bucket != to) && self.pickups_in(to) >= MAX_PICKUPS {
                return false;
            }
        }
        let Some(p) = self.pickups.get_mut(&id) else { return false };
        let bucket = p.bucket;
        match change {
            PickupChange::Create(_) => {}
            PickupChange::Remove => {
                self.pickups.remove(&id);
            }
            PickupChange::Reward(r) => p.spec.reward = r,
            PickupChange::Radius(r) => p.spec.radius = r,
            PickupChange::Regen(ms) => p.spec.regen_ms = ms,
            PickupChange::Regenerate => p.collected = false,
            PickupChange::Move(to) => p.bucket = to,
        }
        self.ops.push(WorldOp::Pickup { bucket, id, change });
        true
    }

    fn pickups_in(&self, bucket: u8) -> usize {
        self.pickups.values().filter(|p| p.bucket == bucket).count()
    }

    fn pickups_where(&self, f: impl Fn(&Held) -> bool) -> Vec<u32> {
        self.pickups.iter().filter(|(_, p)| f(p)).map(|(id, _)| *id).collect()
    }

    /// A resource stopped: its pickups go with it, as its entities do.
    pub(super) fn release_pickups(&mut self, resource: &str) {
        for id in self.pickups_where(|p| p.resource == resource) {
            self.pickup_change(id, PickupChange::Remove);
        }
    }

    /// The server refused pickup `id`.
    pub(crate) fn pickup_gone(&mut self, id: u32) {
        self.pickups.remove(&id);
    }

    /// A player collected pickup `id` a moment ago, before its handlers run.
    pub(crate) fn pickup_taken(&mut self, id: u32) {
        if self.pickups.get(&id).is_some_and(|p| p.spec.once) {
            self.pickups.remove(&id);
        } else if let Some(p) = self.pickups.get_mut(&id) {
            p.collected = true;
        }
    }

    pub(crate) fn pickup_lies(&self, bucket: u8, id: u32) -> bool {
        self.pickups.get(&id).is_some_and(|p| p.bucket == bucket)
    }

    /// Every pickup the server holds now, and whether it was collected and isn't back.
    pub(crate) fn sync_pickups(&mut self, held: &BTreeMap<u32, bool>) {
        self.pickups.retain(|id, p| match held.get(id) {
            Some(collected) => {
                (p.collected, p.made) = (*collected, true);
                true
            }
            None => !p.made,
        });
    }
}

fn handle_arg(v: &Value) -> u32 {
    int(v).and_then(|i| u32::try_from(i).ok()).unwrap_or(0)
}

/// The pickup natives (`N.pickup_*`, wrapped in natives.lua).
pub(super) fn install(n: &Table, lua: &Lua, handle: &ResHandle, ctx: impl Fn() -> mlua::Result<(Rc<Shared>, String)> + Clone + 'static) -> mlua::Result<()> {
    let c = ctx.clone();
    let log = handle.clone();
    // N.pickup_create(type, x, y, z, heading, amount, model, once) -> handle, 0 when the bucket is full.
    n.set("pickup_create", lua.create_function(move |_, (t, x, y, z, h, amount, m, once): (Value, Value, Value, Value, Value, Value, Value, bool)| {
        let (sh, resource) = c()?;
        let (hash, (reward, weapon)) = pickup_type(&t)?;
        let pos = point(&x, &y, &z)?;
        if !valid_place(&pos) {
            return Err(lua_err("a pickup must lie within 1000 km of the origin"));
        }
        let heading = if h.is_nil() { 0.0 } else { degrees(num(&h, "heading")?) % 360.0 };
        let model = if m.is_nil() { 0 } else { model(&m)? };
        let reward = PickupReward::of(reward, int(&amount).unwrap_or(0), weapon).expect("a reward of the table");
        let spec = PickupSpec { hash, model, pos, heading, reward, radius: DEFAULT_PICKUP_RADIUS, regen_ms: 0, once };
        let mut w = sh.world.borrow_mut();
        if w.pickups_in(0) >= MAX_PICKUPS {
            drop(w);
            log.log(true, format!("CreatePickup: the routing bucket holds {MAX_PICKUPS} pickups already, collected ones included (RemovePickup lets go of one)"));
            return Ok(0);
        }
        let id = w.handle().ok_or_else(|| lua_err("entity handle space exhausted"))?;
        w.pickups.insert(id, Held { resource, bucket: 0, spec, collected: false, made: false });
        w.ops.push(WorldOp::Pickup { bucket: 0, id, change: PickupChange::Create(spec) });
        Ok(id)
    })?)?;

    let c = ctx.clone();
    n.set("pickup_set", lua.create_function(move |_, (what, e, a, b, w): (String, Value, Value, Value, Value)| {
        let (sh, _) = c()?;
        let change = match what.as_str() {
            "remove" => PickupChange::Remove,
            "regenerate" => PickupChange::Regenerate,
            "regen" => PickupChange::Regen(num(&a, "duration")?.clamp(0.0, f64::from(MAX_PICKUP_REGEN_MS)) as u32),
            "radius" => {
                let r = num(&a, "radius")? as f32;
                if !(0.1..=MAX_PICKUP_RADIUS).contains(&r) {
                    return Err(lua_err(format!("SetPickupCollectionRadius: the radius must be 0.1 to {MAX_PICKUP_RADIUS} metres")));
                }
                PickupChange::Radius(r)
            }
            "bucket" => PickupChange::Move(bucket(&a, "SetPickupRoutingBucket")?),
            "reward" => {
                let Value::String(name) = &a else { return Err(lua_err("SetPickupReward: the reward must be a string")) };
                let weapon = if w.is_nil() { 0 } else { model(&w)? };
                PickupReward::of(&name.to_str()?, int(&b).unwrap_or(0), weapon)
                    .map(PickupChange::Reward)
                    .ok_or_else(|| lua_err("SetPickupReward: the reward must be weapon (with a weapon hash), ammo, health, armour or custom"))?
            }
            _ => return Err(lua_err(format!("unknown pickup change {what:?}"))),
        };
        let done = sh.world.borrow_mut().pickup_change(handle_arg(&e), change);
        Ok(done)
    })?)?;

    // N.pickup_get(pickup) -> type, x, y, z, collected, bucket; nothing for an unknown one.
    let c = ctx.clone();
    n.set("pickup_get", lua.create_function(move |lua, e: Value| {
        let (sh, _) = c()?;
        let w = sh.world.borrow();
        match w.pickups.get(&handle_arg(&e)) {
            Some(p) => {
                let [x, y, z] = p.spec.pos.map(f64::from);
                (signed(p.spec.hash), x, y, z, p.collected, p.bucket).into_lua_multi(lua)
            }
            None => Value::Nil.into_lua_multi(lua),
        }
    })?)?;

    let c = ctx;
    n.set("pickup_remove_type", lua.create_function(move |_, t: Value| {
        let (sh, _) = c()?;
        let hash = model(&t)?;
        let mut w = sh.world.borrow_mut();
        for id in w.pickups_where(|p| p.spec.hash == hash) {
            w.pickup_change(id, PickupChange::Remove);
        }
        Ok(())
    })?)?;

    n.set("pickup_weapon", lua.create_function(|_, t: Value| Ok(signed(pickup_type(&t)?.1 .1)))?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pickup_types_are_known_by_name_and_by_hash() {
        let weapon = |n: &str| hash_key(n.as_bytes()) as u32;
        let hashed = |n: &str| by_hash(weapon(n));
        assert_eq!(hashed("PICKUP_WEAPON_PISTOL"), ("weapon", weapon("WEAPON_PISTOL")));
        assert_eq!(hashed("PICKUP_AMMO_SMG"), ("ammo", 0));
        assert_eq!(hashed("PICKUP_HEALTH_STANDARD"), ("health", 0));
        assert_eq!(hashed("PICKUP_ARMOUR_STANDARD"), ("armour", 0));
        assert_eq!(hashed("PICKUP_MONEY_CASE"), ("custom", 0));
        // A name says it all, also for a weapon only GTA VI has.
        assert_eq!(by_name("pickup_weapon_new_one"), ("weapon", weapon("WEAPON_NEW_ONE")));
        assert_eq!(by_name("PICKUP_WEAPON_"), ("custom", 0));
    }

    #[test]
    fn amounts_default_and_stay_in_range() {
        assert_eq!(PickupReward::of("weapon", 0, 7), Some(PickupReward::Weapon { weapon: 7, ammo: 30 }));
        assert_eq!(PickupReward::of("weapon", 0, 0), None);
        assert_eq!(PickupReward::of("ammo", 1 << 40, 0), Some(PickupReward::Ammo { weapon: 0, ammo: u16::MAX }));
        assert_eq!(PickupReward::of("health", -1, 0), Some(PickupReward::Health { amount: 100 }));
        assert_eq!(PickupReward::of("health", 900, 0), Some(PickupReward::Health { amount: 200 }));
        assert_eq!(PickupReward::of("armour", 900, 0), Some(PickupReward::Armour { amount: 100 }));
        assert_eq!(PickupReward::of("money", 1, 0), None);
    }
}
