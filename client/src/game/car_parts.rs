//! SixM v0.2 (protocol 38): vehicles' locks, doors, windows, tyres, health, dirt, fuel, parts, plates and dents in the
//! game, on the game thread (docs/sixm/vehicles.md "Damage, parts, plates and fuel"). Child of `dedicated.rs`.
//!
//! What should be done to which vehicle is decided in `crates/sixm-lua-client/src/cars.rs`; this file reads the vehicles
//! and carries it out, once the world has finished making them. Another player's own car, which is no network entity,
//! gets its plate and dents here too (`World::cars_step`); the rest of it comes with `VehicleStatus` and `VehicleLook`.
//!
//! Natives are called only when the game's native table has them. Every address was found by others for build 1.0.2.1
//! and is used only while the code there, or the code that names it, is that build's ([`checked`]); on anything else the
//! group is off. NOT verified in game.
//!
//! Adapted from VI:MP, commit 20f8e410, Copyright (C) 2026 the VI:MP contributors, GPL-3.0-or-later. Changed: in Rust,
//! on SixM's vehicles and packed dents, with its own pacing:
//! - dents: `client/dentsample.h` and `client/dentrestore.h`;
//! - plates: `client/localplate.h`, whose layout and calls come from VISE's research by letilav0 (MIT, commit 1aba18c);
//! - the parts that fit: `client/vehicle_shop.h`, which adapts ViceHook's `src/vehparts.cpp` (commit a91d045, Copyright
//!   (c) 2026 Ethan Aldrich, MIT) and uses the component layout of Kerosene's `src/vehmods.cpp` (commit 317a47d,
//!   Copyright (c) 2026 ACDevkit and Kerosene contributors, MIT).
//!
//! The licences are in LEGAL.md, section 10.

use std::collections::VecDeque;
use std::sync::Arc;

use revived_proto::car::{car_bits, Change, Condition, Dents, Doing, Edit, Plate, Sheet, DIRT_UNKNOWN, FULL, MAX_DENT_GROUPS, MAX_DENT_POINTS, MAX_DIRT, MAX_LOCK};
use sixm_lua_client::{Entity, Feature, PartSlot};

use super::super::mem;
use super::*;
use crate::sixm::{dents, game_bridge as bridge};

/// Doors, windows and wheels the game is asked about, as `VehNatives` does.
const ASKED: u8 = 6;
/// How often a vehicle is read: the one the player drives, and the others.
const LOOK_DRIVEN: Duration = Duration::from_millis(250);
const LOOK: Duration = Duration::from_secs(1);
const DENTS_DRIVEN: Duration = Duration::from_millis(500);
const DENTS_LOOK: Duration = Duration::from_millis(2500);
/// A door needs this long to open: until then what was asked for counts, not what is read.
const DOING: Duration = Duration::from_millis(1200);
/// Vehicles read in one tick, at most.
const LOOKS_PER_TICK: usize = 6;
/// Slots asked about in one tick, and the most of a vehicle's slots and of one slot's parts.
const SLOTS_PER_TICK: usize = 16;
const MAX_SLOTS: usize = 2048;
const MAX_OPTIONS: usize = 4096;
/// Points of a body, and rows about them, the game may name.
const MAX_LIVE_POINTS: u32 = 65_535;

const N_GET_LOCK: u64 = 0xB0DB_962C_3798_02EB;
const N_SET_LOCK: u64 = 0xF8A2_AA26_6908_7595;
const N_ROLL_DOWN: u64 = 0x295C_2A6C_00FD_3840;
const N_ROLL_UP: u64 = 0xDA11_EA31_D6B9_4BA3;
const N_TYRE_FIXED: u64 = 0xE96D_F8FD_94B9_3678;
const N_TYRES_CAN_BURST: u64 = 0x04A1_1805_2839_F2CC;
const N_SET_TYRES_CAN_BURST: u64 = 0xCAEF_901A_142F_5B16;
const N_GET_TANK_HEALTH: u64 = 0x92AF_6741_E1A5_64CA;
const N_SET_TANK_HEALTH: u64 = 0x1C41_36B3_954D_6E71;
const N_GET_DIRT: u64 = 0x08DE_C777_10F8_6AAA;
const N_SET_DIRT: u64 = 0x116E_A2F5_8A73_CB9F;
/// GET_VEHICLE_PETROL_CAPACITY_AND_LEVEL(vehicle, out litres it holds, out litres in it) and
/// SET_PETROL_LEVEL_FRACTION(vehicle, 0..1), as VI:MP's docs/ENGINE-ADDRESSES.md describes them.
const N_GET_FUEL: u64 = 0x9D38_25FF_88C2_ACF0;
const N_SET_FUEL: u64 = 0x27AF_2B2C_B362_AC7B;
const N_PLATE_TYPE: u64 = 0x326D_86CE_4371_B078;
const N_TAKE_CONDITION: u64 = 0x22F7_4E67_0A74_52D6;
const N_DROP_CONDITION: u64 = 0x18E5_C220_4FFA_7A1F;

/// Code of build 1.0.2.1 at an address from the start of the image.
type Site = (u32, [u8; 16]);
const VISUAL: Site = (0x04EC_8C40, [0x89, 0xC8, 0x25, 0x00, 0x00, 0x3E, 0x00, 0x3D, 0x00, 0x00, 0x04, 0x00, 0x75, 0x3A, 0x81, 0xE1]);
const PLATE_DATA: Site = (0x0037_D880, [0x48, 0x83, 0xE1, 0xF0, 0x48, 0x8B, 0x41, 0x28, 0x48, 0x85, 0xC0, 0x74, 0x12, 0x8B, 0x88, 0x54]);
const PLATE_ENCODE: Site = (0x038A_34C0, [0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xB9, 0x88, 0x00, 0x00]);
const PLATE_DECODE: Site = (0x0129_41F0, [0x48, 0x8B, 0x81, 0x88, 0x00, 0x00, 0x00, 0x48, 0x8D, 0x91, 0x80, 0x00, 0x00, 0x00, 0x48, 0x89]);
const PLATE_APPLY: Site = (0x03D3_B2B0, [0x48, 0x83, 0xE1, 0xF0, 0x48, 0x8B, 0x41, 0x28, 0x48, 0x85, 0xC0, 0x74, 0x15, 0x49, 0x89, 0xD0]);
const PLATE_SITES: [Site; 5] = [VISUAL, PLATE_DATA, PLATE_ENCODE, PLATE_DECODE, PLATE_APPLY];

const SLOTS: Site = (0x0381_6DB0, [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x38]);
const OPTIONS: Site = (0x0381_7190, [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x48]);
const LIST_FREE: Site = (0x04D9_C130, [0xE9, 0x1B, 0x00, 0x00, 0x00, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC, 0xCC]);
const PART_SITES: [Site; 3] = [SLOTS, OPTIONS, LIST_FREE];

const FRAGMENT: Site = (0x04E2_5990, [0xB8, 0x11, 0x05, 0x00, 0x00, 0x48, 0x8D, 0x15, 0x14, 0x9A, 0xD9, 0x05, 0xC4, 0xE2, 0x78, 0xF7]);
const BODY: Site = (0x04DB_7A10, [0x89, 0xC8, 0x25, 0x00, 0x00, 0x3E, 0x00, 0x3D, 0x00, 0x00, 0x04, 0x00, 0x75, 0x33, 0x81, 0xE1]);
const RESTORE: Site = (0x0298_9E20, [0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x89]);
const REFRESH: Site = (0x015A_7A10, [0x48, 0x83, 0xE1, 0xF0, 0x48, 0x8B, 0x49, 0x38, 0x48, 0x85, 0xC9, 0x74, 0x16, 0x80, 0xB9, 0x56]);
const REFRESH_FRAGMENT: Site = (0x05DA_F8E0, [0x48, 0x83, 0xEC, 0x28, 0xE8, 0x07, 0x92, 0x0E, 0xFF, 0x80, 0x88, 0xBC, 0x01, 0x00, 0x00, 0x20]);
const DENT_SITES: [Site; 16] = [
    FRAGMENT,
    BODY,
    RESTORE,
    REFRESH,
    REFRESH_FRAGMENT,
    // The code that names the table of condition records and its length, and what a record holds where.
    (0x024E_F550, [0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x8B, 0x05, 0xCF, 0xA6, 0xFC, 0x07, 0x48, 0x85, 0xC0]),
    (0x024E_F562, [0x4C, 0x8B, 0x15, 0xC7, 0xA6, 0xFC, 0x07, 0x48, 0xC1, 0xE0, 0x03, 0x45, 0x31, 0xDB, 0x4B, 0x8B]),
    (0x01C7_2D73, [0x48, 0x8D, 0x57, 0x68, 0x48, 0x89, 0xC1, 0x66, 0xC7, 0x47, 0x68, 0x10, 0x00, 0xE8, 0xEB, 0x04]),
    (0x01C7_3472, [0x44, 0x89, 0x76, 0x0C, 0xF6, 0x06, 0x08, 0x75, 0x34, 0x48, 0x8B, 0x54, 0x24, 0x30, 0x41, 0x89]),
    (0x01C7_34B8, [0x45, 0x0F, 0xB7, 0x45, 0x06, 0x4D, 0x8B, 0x4F, 0x40, 0x8D, 0x14, 0x08, 0x48, 0xC1, 0xE2, 0x04]),
    // The game's own calls of the two methods used, and of the refresh with its argument.
    (0x057D_FFBF, [0xB2, 0x01, 0x49, 0x8B, 0x06, 0x4C, 0x89, 0xF1, 0xFF, 0x90, 0x80, 0x01, 0x00, 0x00, 0x49, 0x8B]),
    (0x057D_FFCD, [0x49, 0x8B, 0x06, 0x4C, 0x89, 0xF1, 0xFF, 0x90, 0xB0, 0x01, 0x00, 0x00, 0x48, 0x85, 0xC0, 0x74]),
    (0x057E_005D, [0x48, 0x8D, 0x15, 0x64, 0x40, 0x36, 0x05, 0x49, 0x89, 0xC6, 0xE8, 0xA4, 0x79, 0xDC, 0xFB, 0x49]),
    // What restoring calls.
    (0x0298_9CE0, [0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x66, 0x83, 0xFA, 0xFF, 0x0F, 0x84, 0x92, 0x00, 0x00]),
    (0x047F_7130, [0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x8B, 0x81, 0x3C, 0x01, 0x00, 0x00, 0x48, 0x89, 0xCF, 0x44]),
    (0x04E9_8AF0, [0x48, 0x83, 0xEC, 0x28, 0x48, 0x83, 0xE1, 0xF0, 0x8B, 0x89, 0x9C, 0x00, 0x00, 0x00, 0xE8, 0x8D]),
];
const RECORDS: u32 = 0x0A4B_9C2C;
const RECORD_TABLE: u32 = 0x0A4B_9C30;
const REFRESH_WITH: u32 = 0x0AB4_40C8;
/// The game's code, from the start of the image: a method outside it is none.
const CODE: std::ops::Range<usize> = 0x1000..0x5F4_0966;

/// Whether the game has the known code at all of these places: `None`, or the first that differs.
fn checked(once: &'static OnceLock<Option<String>>, sites: &[Site]) -> Option<String> {
    once.get_or_init(|| {
        sites.iter().find_map(|(rva, code)| {
            let mut got = [0u8; 16];
            let same = mem::read_into(viper_rt::link::game_addr(*rva), &mut got) && got == *code;
            (!same).then(|| format!("this game's code at {rva:#x} is not build 1.0.2.1's"))
        })
    })
    .clone()
}

static PLATES_OFF: OnceLock<Option<String>> = OnceLock::new();
static PARTS_OFF: OnceLock<Option<String>> = OnceLock::new();
static DENTS_OFF: OnceLock<Option<String>> = OnceLock::new();

/// Something the game may not take at once.
struct Job<T> {
    want: T,
    tries: u8,
    next: Instant,
}

impl<T> Job<T> {
    fn new(want: T) -> Self {
        Job { want, tries: 0, next: Instant::now() }
    }

    /// Whether to try (again) now.
    fn due(&mut self, every: Duration) -> bool {
        let now = Instant::now();
        let due = now >= self.next;
        if due {
            self.tries += 1;
            self.next = now + every;
        }
        due
    }
}

/// What this module knows of one vehicle.
struct Seen {
    slot: Option<u32>,
    /// How it is: as last read, or as it is about to be.
    sheet: Sheet,
    /// What it doesn't show yet, by [`ms`].
    doing: Doing,
    /// Windows rolled down here: the game has no reader for them.
    down: u8,
    /// What it shows since dents wouldn't go on it: those count until it changes.
    refused: Option<Vec<u8>>,
    /// Not done yet, because the world is still making it.
    todo: VecDeque<Edit>,
    parts: Option<Job<Vec<u32>>>,
    plate: Option<Job<Plate>>,
    dents: Option<Job<Vec<u8>>>,
    condition_at: Instant,
    fitted_at: Instant,
    dents_at: Instant,
    /// Of another player's own car: what it was given.
    given: (Option<Plate>, Option<Arc<[u8]>>),
}

#[derive(Default)]
pub(super) struct CarParts {
    seen: BTreeMap<usize, Seen>,
    /// What fits a model, and the model being asked about: a vehicle of it, its slots, and those done.
    slots: Arc<BTreeMap<u64, Vec<PartSlot>>>,
    asking: Option<(u64, usize, Option<u32>, Vec<u32>, Vec<PartSlot>)>,
    /// Lines already in the log.
    said: BTreeSet<String>,
}

/// The two lists of a condition record, and the block the game's restore takes: the same, an empty third list and
/// padding.
#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
struct List {
    capacity: u32,
    count: u32,
    data: usize,
}
#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
struct Geometry {
    flags: u16,
    pad: [u8; 6],
    points: List,
    groups: List,
}
#[repr(C, align(16))]
struct RestoreBlock {
    geometry: Geometry,
    extra: List,
    pad: [u8; 8],
}
#[repr(C, align(16))]
#[derive(Clone, Copy)]
struct Point([f32; 4]);
#[repr(C)]
struct GameList {
    capacity: u32,
    count: u32,
    data: usize,
    reserved: [usize; 2],
}
const _: () = assert!(size_of::<Geometry>() == 40 && size_of::<RestoreBlock>() == 64 && size_of::<GameList>() == 32);

impl List {
    fn valid(&self) -> bool {
        self.count <= self.capacity && self.count <= MAX_LIVE_POINTS && (self.count == 0 || mem::ptr_ok(self.data & !7))
    }
}

/// The function of build 1.0.2.1 at `site`.
///
/// # Safety
/// The caller has [`checked`] the site, and `F` is that function's type.
unsafe fn game_fn<F: Copy>(site: &Site) -> F {
    let at = viper_rt::link::game_addr(site.0);
    core::mem::transmute_copy::<usize, F>(&at)
}

fn read_all<const N: usize>(at: usize, count: usize) -> Option<Vec<[u8; N]>> {
    let mut out = vec![0u8; count * N];
    (count == 0 || mem::read_into(at, &mut out)).then(|| out.chunks_exact(N).map(|c| c.try_into().unwrap()).collect())
}

/// Healths run 0..1 in GTA VI (`VehNatives::read`); a game that counts to 1000 is read as well.
fn health(v: f32) -> u16 {
    let v = if v > 1.5 { v } else { v * f32::from(FULL) };
    if v.is_finite() { v.clamp(0.0, f32::from(FULL)).round() as u16 } else { FULL }
}

impl World {
    /// Why these groups are off on this game.
    pub(super) fn car_parts_off(&mut self) -> Vec<(Feature, String)> {
        let table = "isn't in this game's native table";
        let mut off = Vec::new();
        if VehNatives::get(self).is_none() {
            off.push((Feature::VehicleCondition, format!("a door, window, tyre or health native {table}")));
        }
        let missing = |w: &mut World, all: &[u64]| all.iter().any(|h| w.native(*h).is_none());
        if missing(self, &[N_GET_FUEL, N_SET_FUEL]) {
            off.push((Feature::Fuel, format!("a petrol native {table}")));
        }
        if missing(self, &[N_VEHICLE_ADD_ITEM, N_VEHICLE_REMOVE_ITEM]) {
            off.push((Feature::VehicleParts, format!("a vehicle item native {table}")));
        }
        if let Some(why) = checked(&PLATES_OFF, &PLATE_SITES).or_else(|| missing(self, &[N_PLATE_TYPE]).then(|| format!("GET_VEHICLE_PLATE_TYPE {table}"))) {
            off.push((Feature::Plates, why));
        }
        if let Some(why) = checked(&DENTS_OFF, &DENT_SITES).or_else(|| missing(self, &[N_TAKE_CONDITION, N_DROP_CONDITION]).then(|| format!("a condition record native {table}"))) {
            off.push((Feature::Dents, why));
        }
        off
    }

    /// Something to be done to a vehicle, as soon as the world has finished making it.
    pub(super) fn car_edit(&mut self, veh: usize, edit: Edit) {
        let s = self.car_seen(veh);
        s.sheet.edit(edit.clone());
        s.todo.push_back(edit);
        while s.todo.len() > 256 {
            s.todo.pop_front(); // a vehicle that never gets ready
        }
    }

    fn car_seen(&mut self, veh: usize) -> &mut Seen {
        let slot = engine::Pool::Vehicles.slot_of(veh);
        let now = Instant::now();
        let new = || Seen {
            slot,
            sheet: Sheet::default(),
            doing: Doing::default(),
            down: 0,
            refused: None,
            todo: VecDeque::new(),
            parts: None,
            plate: None,
            dents: None,
            condition_at: now,
            fitted_at: now,
            dents_at: now,
            given: (None, None),
        };
        let s = self.car_parts.seen.entry(veh).or_insert_with(new);
        if s.slot != slot {
            *s = new(); // another vehicle at the same address
        }
        s
    }

    pub(super) fn car_forget(&mut self, veh: usize) {
        self.car_parts.seen.remove(&veh);
    }

    /// How a vehicle is, for scripts and the session; `None` while it hasn't been read.
    pub(super) fn car_sheet(&self, veh: usize) -> Option<Sheet> {
        let s = self.car_parts.seen.get(&veh).filter(|s| s.slot == engine::Pool::Vehicles.slot_of(veh))?;
        s.sheet.condition.is_some().then(|| s.sheet.clone())
    }

    pub(super) fn car_slots(&self) -> Arc<BTreeMap<u64, Vec<PartSlot>>> {
        self.car_parts.slots.clone()
    }

    fn car_say(&mut self, line: String) {
        if self.car_parts.said.len() < 64 && self.car_parts.said.insert(line.clone()) {
            self.script.log.push(line);
        }
    }

    /// Once a world tick, scripts running or not.
    ///
    /// # Safety
    /// The game thread, inside the tick hook; `local` is the local ped.
    pub(super) unsafe fn cars_step(&mut self, local: usize) {
        self.car_parts.seen.retain(|v, s| s.slot.is_some() && engine::Pool::Vehicles.slot_of(*v) == s.slot);
        // The car the player drives.
        let driven = engine::ped_vehicle(local).filter(|c| super::super::vehicle::seat_of(mem::base(), *c, local) == Some(0));
        let own = driven.filter(|c| !self.script.net_vehicle(*c) && !self.cars.values().any(|x| x.ptr == *c));
        // Everything scripts and the session know, except what other players' games decide.
        let theirs: BTreeSet<Entity> = bridge::FOLLOW.lock().ok().and_then(|f| f.as_ref().map(|(_, l)| l.iter().map(|(e, _)| *e).collect())).unwrap_or_default();
        let known: Vec<(Entity, usize)> = self.script.vehicles();
        let mut looks: Vec<(usize, bool)> = known.iter().map(|(e, v)| (*v, theirs.contains(e))).collect();
        if let Some(own) = own.filter(|o| !looks.iter().any(|(v, _)| v == o)) {
            looks.push((own, false));
        }
        let ready: Vec<(usize, bool)> = looks.into_iter().filter(|(v, _)| self.net_ready(*v)).collect();
        self.cars_of_players();
        let working: Vec<usize> = self.car_parts.seen.iter().filter(|(_, s)| !s.todo.is_empty() || s.parts.is_some() || s.plate.is_some() || s.dents.is_some()).map(|(v, _)| *v).collect();
        let mut fitted = false;
        for v in working {
            if self.net_ready(v) {
                self.car_work(v, &mut fitted);
            }
        }
        let mut left = LOOKS_PER_TICK;
        // Who waits longest comes first.
        let mut order: Vec<(Instant, usize, bool)> = ready.iter().map(|(v, theirs)| (self.car_seen(*v).condition_at, *v, *theirs)).collect();
        order.sort_unstable_by_key(|(at, ..)| *at);
        for (_, v, theirs) in order {
            if left == 0 {
                break;
            }
            left -= usize::from(self.car_look(v, driven == Some(v), theirs));
        }
        self.car_ask();
        if let Ok(mut o) = bridge::OWN_CAR.lock() {
            *o = own.and_then(|c| {
                let id = u64::from(engine::entity_id(c)) | u64::from(engine::Pool::Vehicles.slot_of(c)?) << 32;
                Some((id, engine::model_of(c) as u32, self.car_sheet(c)?))
            });
        }
    }

    /// The plates and dents of other players' own cars.
    unsafe fn cars_of_players(&mut self) {
        let want = bridge::PLAYER_CARS.lock().map(|c| c.clone()).unwrap_or_default();
        for (id, car) in want {
            let copy = self.cars.get(&id).filter(|c| c.live() && c.settled_for(1500) && engine::model_of(c.ptr) as u32 == car.model).map(|c| c.ptr);
            let Some(v) = copy.filter(|v| !self.script.net_vehicle(*v)) else { continue };
            let s = self.car_seen(v);
            if car.plate.is_some() && s.given.0 != car.plate {
                s.given.0 = car.plate;
                s.plate = car.plate.map(Job::new);
            }
            if let Some(d) = car.dents.filter(|d| s.given.1.as_ref() != Some(d)) {
                // A copy of ours has none yet.
                if !(d.is_empty() && s.given.1.is_none()) {
                    s.dents = Some(Job::new(d.to_vec()));
                }
                s.given.1 = Some(d);
            }
        }
    }

    unsafe fn car_work(&mut self, v: usize, fitted: &mut bool) {
        while let Some(edit) = self.car_seen(v).todo.pop_front() {
            match edit {
                Edit::Change(c) => {
                    self.car_change(v, c);
                    let s = self.car_seen(v);
                    s.doing.add(c, ms() + DOING.as_millis() as u64);
                    if c == Change::Fix {
                        (s.dents, s.refused) = (None, None); // from before
                        s.dents_at = Instant::now() + DOING;
                    }
                }
                Edit::Parts(p) => self.car_seen(v).parts = Some(Job::new(p)),
                Edit::Plate(p) => self.car_seen(v).plate = Some(Job::new(p)),
                Edit::Dents(d) => self.car_seen(v).dents = Some(Job::new(d)),
            }
        }
        if let Some(mut job) = self.car_seen(v).parts.take() {
            // Parts can depend on one another: a second round fits what the first couldn't.
            let have = car_items(v).unwrap_or_default();
            let done = have == job.want || job.tries >= 4;
            if !done && !*fitted && job.due(Duration::from_secs(2)) {
                *fitted = true;
                self.car_fit(v, &have, &job.want);
            }
            let s = self.car_seen(v);
            if done {
                s.fitted_at = Instant::now(); // whatever it has now
            } else {
                s.parts = Some(job);
            }
        }
        if let Some(mut job) = self.car_seen(v).plate.take() {
            if !job.due(Duration::from_millis(500)) {
                self.car_seen(v).plate = Some(job);
            } else if self.car_plates_on() {
                match self.car_write_plate(v, job.want) {
                    Ok(true) => {}
                    Ok(false) if job.tries < 20 => self.car_seen(v).plate = Some(job),
                    Ok(false) => self.car_say("plates: a vehicle never got its plate ready".into()),
                    Err(why) => self.car_say(format!("plates: {why}")),
                }
            }
        }
        if let Some(mut job) = self.car_seen(v).dents.take() {
            // Other parts are another body.
            if self.car_seen(v).parts.is_some() || !job.due(Duration::from_millis(500)) {
                self.car_seen(v).dents = Some(job);
            } else if checked(&DENTS_OFF, &DENT_SITES).is_none() {
                match self.car_restore_dents(v, &job.want) {
                    Ok(()) => self.car_seen(v).dents_at = Instant::now() + DOING,
                    Err(_) if job.tries < 6 => self.car_seen(v).dents = Some(job),
                    Err(why) => {
                        let shows = self.car_capture(v).ok().and_then(|d| d.pack());
                        self.car_seen(v).refused = shows;
                        self.car_say(format!("dents: not put on a vehicle of model {:#x}: {why}", engine::model_of(v)));
                    }
                }
            }
        }
    }

    /// Reads what is due of a vehicle. True if anything was.
    unsafe fn car_look(&mut self, v: usize, driven: bool, theirs: bool) -> bool {
        let now = Instant::now();
        let s = self.car_seen(v);
        let (condition, fitted, dented) = (now >= s.condition_at, now >= s.fitted_at, now >= s.dents_at && s.dents.is_none() && !theirs);
        if condition {
            let c = self.car_condition(v);
            let s = self.car_seen(v);
            s.sheet.condition = c.map(|c| s.doing.over(&c, ms())).or(s.sheet.condition);
            s.condition_at = now + if driven { LOOK_DRIVEN } else { LOOK };
        }
        if fitted {
            let parts = car_items(v);
            let plate = if self.car_plates_on() { car_read_plate(v) } else { None };
            let s = self.car_seen(v);
            if s.parts.is_none() {
                // Unknown is not none: others would take theirs off.
                s.sheet.parts = parts.or(s.sheet.parts.take());
            }
            if s.plate.is_none() {
                s.sheet.plate = plate;
            }
            s.fitted_at = now + LOOK;
        }
        if dented {
            let read = if checked(&DENTS_OFF, &DENT_SITES).is_none() { self.car_capture(v) } else { Err("off") };
            let s = self.car_seen(v);
            // What couldn't be read is unknown, not undamaged.
            let read = read.ok().and_then(|d| d.pack());
            if !matches!((&read, &s.refused), (Some(a), Some(b)) if !Dents::differ(a, b)) {
                s.refused = None;
                s.sheet.dents = read.map(Into::into);
            }
            s.dents_at = now + if driven { DENTS_DRIVEN } else { DENTS_LOOK };
        }
        condition || fitted || dented
    }

    unsafe fn car_condition(&mut self, v: usize) -> Option<Condition> {
        let n = VehNatives::get(self)?;
        let h = Handle(engine::script_handle(v));
        let down = self.car_seen(v).down;
        let mut get = |hash: u64| self.native(hash).map(|f| cmd::invoke(f, Args::new().handle(h), 1));
        let lock = get(N_GET_LOCK).map_or(0, |r| r.i32());
        let proof = get(N_TYRES_CAN_BURST).is_some_and(|r| !r.bool());
        let tank = get(N_GET_TANK_HEALTH).map_or(FULL, |r| health(r.f32()));
        let mut c = Condition {
            lock: u8::try_from(lock).unwrap_or(0).min(MAX_LOCK),
            bits: if proof { car_bits::TYRES_PROOF } else { 0 },
            // The game has no reader for these.
            windows_down: down,
            body: health(cmd::invoke(n.body, Args::new().handle(h), 1).f32()),
            engine: health(cmd::invoke(n.engine, Args::new().handle(h), 1).f32()),
            tank,
            dirt: DIRT_UNKNOWN,
            ..Default::default()
        };
        for i in 0..ASKED {
            let is = |f: usize| cmd::invoke(f, Args::new().handle(h).i32(i.into()), 1).bool();
            c.doors_open |= u8::from(is(n.door_open)) << i;
            c.doors_broken |= u8::from(is(n.door_broken)) << i;
            c.windows_gone |= u8::from(!is(n.window_ok)) << i;
            c.tyres |= u8::from(cmd::invoke(n.tyre_burst, Args::new().handle(h).i32(i.into()).bool(false), 1).bool()) << i;
        }
        c.doors_open &= !c.doors_broken;
        c.windows_down &= !c.windows_gone;
        // It reads the vehicle's visual part without a look whether it is there.
        if let Some(f) = self.native(N_GET_DIRT).filter(|_| self.car_plates_on() && car_visual(v).is_some()) {
            let d = cmd::invoke(f, Args::new().handle(h), 1).f32();
            if d.is_finite() {
                c.dirt = (d.clamp(0.0, 1.0) * f32::from(MAX_DIRT)).round() as u8;
            }
        }
        if let Some(f) = self.native(N_GET_FUEL) {
            let (mut holds, mut has) = (0f32, 0f32);
            // The native writes both, or leaves them alone; they outlive the call.
            cmd::invoke(f, Args::new().handle(h).u64(&mut holds as *mut f32 as u64).u64(&mut has as *mut f32 as u64), 0);
            if holds.is_finite() && has.is_finite() && holds > 0.0 {
                c.capacity = (holds * 10.0).round().clamp(1.0, 65_535.0) as u16;
                c.fuel = (has / holds * f32::from(FULL)).round().clamp(0.0, f32::from(FULL)) as u16;
            }
        }
        Some(c)
    }

    unsafe fn car_change(&mut self, v: usize, c: Change) {
        let Some(n) = VehNatives::get(self) else { return };
        let h = Handle(engine::script_handle(v));
        let share = |v: u16| f32::from(v) / f32::from(FULL);
        let bit = |i: u8, on: bool| u8::from(on) << i;
        match c {
            Change::WindowDown(i, on) => self.car_seen(v).down = self.car_seen(v).down & !bit(i, true) | bit(i, on),
            Change::WindowGone(i) => self.car_seen(v).down &= !bit(i, true),
            _ => {}
        }
        let mut set = |hash: u64, f: &dyn Fn(&mut Args)| {
            if let Some(n) = self.native(hash) {
                let mut a = Args::new();
                a.handle(h);
                f(&mut a);
                cmd::invoke(n, &a, 0);
            }
        };
        match c {
            Change::Lock(l) => set(N_SET_LOCK, &|a| {
                a.i32(l.into());
            }),
            Change::DoorOpen(i, true) => {
                cmd::invoke(n.set_open, Args::new().handle(h).i32(i.into()).bool(false).bool(false), 0);
            }
            Change::DoorOpen(i, false) => {
                cmd::invoke(n.set_shut, Args::new().handle(h).i32(i.into()).bool(false), 0);
            }
            Change::DoorBroken(i) => {
                cmd::invoke(n.set_broken, Args::new().handle(h).i32(i.into()).bool(true), 0);
            }
            Change::WindowGone(i) => {
                cmd::invoke(n.window_remove, Args::new().handle(h).i32(i.into()), 0);
            }
            Change::WindowDown(i, down) => set(if down { N_ROLL_DOWN } else { N_ROLL_UP }, &|a| {
                a.i32(i.into());
            }),
            Change::Tyre(i, true) => {
                cmd::invoke(n.set_tyre, Args::new().handle(h).i32(i.into()).bool(false).f32(1000.0), 0);
            }
            Change::Tyre(i, false) => set(N_TYRE_FIXED, &|a| {
                a.i32(i.into());
            }),
            Change::TyresProof(on) => set(N_SET_TYRES_CAN_BURST, &|a| {
                a.bool(!on);
            }),
            Change::Body(b) => {
                cmd::invoke(n.set_body, Args::new().handle(h).f32(share(b)), 0);
            }
            Change::Engine(e) => {
                cmd::invoke(n.set_engine, Args::new().handle(h).f32(share(e)), 0);
            }
            Change::Tank(t) => set(N_SET_TANK_HEALTH, &|a| {
                a.f32(share(t));
            }),
            Change::Dirt(d) => {
                if self.car_plates_on() && car_visual(v).is_some() {
                    if let Some(f) = self.native(N_SET_DIRT) {
                        cmd::invoke(f, Args::new().handle(h).f32(f32::from(d) / f32::from(MAX_DIRT)), 0);
                    }
                }
            }
            Change::Fuel(f) => set(N_SET_FUEL, &|a| {
                a.f32(share(f));
            }),
            Change::Fix => {
                cmd::invoke(n.fixed, Args::new().handle(h), 0);
            }
            Change::All(..) => {
                let had = self.car_condition(v).unwrap_or_default();
                let changes = c.apply(&had).changes_from(&had);
                // A repair takes the dents out, and nobody asked for that.
                if changes.contains(&Change::Fix) {
                    let s = self.car_seen(v);
                    if s.dents.is_none() && !s.sheet.bent().is_empty() {
                        s.dents = Some(Job::new(s.sheet.bent().to_vec()));
                    }
                }
                for c in changes {
                    self.car_change(v, c);
                }
            }
        }
    }

    // ----- Parts -----

    unsafe fn car_fit(&mut self, v: usize, have: &[u32], want: &[u32]) {
        let (Some(add), Some(remove)) = (self.native(N_VEHICLE_ADD_ITEM), self.native(N_VEHICLE_REMOVE_ITEM)) else { return };
        let h = Handle(engine::script_handle(v));
        // Both look the item up themselves; an unknown hash does nothing.
        for item in have.iter().filter(|i| want.binary_search(i).is_err()) {
            cmd::invoke(remove, Args::new().handle(h).u32(*item), 0);
        }
        for item in want.iter().filter(|i| have.binary_search(i).is_err()) {
            cmd::invoke(add, Args::new().handle(h).u32(*item), 0);
        }
    }

    /// A script wants to know what fits vehicle `v`.
    pub(super) unsafe fn car_want_slots(&mut self, v: usize) {
        let model = engine::model_of(v);
        if self.car_parts.slots.contains_key(&model) || self.car_parts.asking.is_some() || !self.net_ready(v) {
            return; // it asks again
        }
        let slots = match checked(&PARTS_OFF, &PART_SITES) {
            None => part_list(v, None),
            Some(why) => {
                self.car_say(format!("parts: what fits a vehicle is not known: {why}"));
                self.car_got_slots(model, Vec::new());
                return;
            }
        };
        match slots {
            Ok(slots) if slots.is_empty() => {} // not ready, or none: whoever asked asks again
            Ok(slots) => self.car_parts.asking = Some((model, v, engine::Pool::Vehicles.slot_of(v), slots, Vec::new())),
            Err(why) => self.car_say(format!("parts: what fits model {model:#x} is not known yet: {why}")),
        }
    }

    fn car_got_slots(&mut self, model: u64, slots: Vec<PartSlot>) {
        Arc::make_mut(&mut self.car_parts.slots).insert(model, slots);
    }

    unsafe fn car_ask(&mut self) {
        let Some((model, v, slot, mut left, mut done)) = self.car_parts.asking.take() else { return };
        if slot.is_none() || engine::Pool::Vehicles.slot_of(v) != slot || engine::model_of(v) != model {
            return; // gone meanwhile: whoever asked asks again
        }
        for s in left.drain(..left.len().min(SLOTS_PER_TICK)) {
            match part_list(v, Some(s)) {
                Ok(options) if options.is_empty() => {}
                Ok(options) => done.push(PartSlot { slot: s, options }),
                Err(why) => self.car_say(format!("parts: slot {s:#x} of model {model:#x}: {why}")),
            }
        }
        if left.is_empty() {
            self.car_got_slots(model, done);
        } else {
            self.car_parts.asking = Some((model, v, slot, left, done));
        }
    }

    // ----- Plates -----

    fn car_plates_on(&self) -> bool {
        checked(&PLATES_OFF, &PLATE_SITES).is_none()
    }

    /// Puts a text on a vehicle's plate. `Ok(false)`: its plate isn't ready yet.
    ///
    /// # Safety
    /// A live vehicle the world has finished, on the game thread; [`PLATE_SITES`] are checked. Every pointer comes from
    /// the game's own lookups and is checked before use; what is written (the 8 glyphs at +0x80 of the plate's data, and
    /// the 9 bytes at +0x508 of the parts component, where the game keeps the text it draws again from) was read first and
    /// is put back when the game didn't take the text.
    unsafe fn car_write_plate(&mut self, v: usize, want: Plate) -> Result<bool, String> {
        let kind = self.native(N_PLATE_TYPE).ok_or("GET_VEHICLE_PLATE_TYPE is missing")?;
        if cmd::invoke(kind, Args::new().handle(Handle(engine::script_handle(v))), 1).i32() == 3 {
            return Ok(true); // it has none
        }
        let Some((owner, data)) = plate_data(v) else { return Ok(false) };
        let Some(parts) = veh_look_comp(v) else { return Ok(false) };
        let (mut glyphs, mut cache) = ([0u8; 8], [0u8; 9]);
        if !mem::read_into(data + 0x80, &mut glyphs) || !mem::read_into(parts + 0x508, &mut cache) {
            return Ok(false);
        }
        // The game puts a short text in the middle, and fills the rest with spaces.
        let mut text = [0u8; 9];
        let short = match want.text().trim() {
            "" => want.text(),
            t => t,
        };
        text[..short.len()].copy_from_slice(short.as_bytes());
        let encode: extern "C" fn(usize, *const u8, i32, i32) -> i32 = game_fn(&PLATE_ENCODE);
        let apply: extern "C" fn(usize, usize) = game_fn(&PLATE_APPLY);
        encode(data, text.as_ptr(), 0, 8);
        let is = plate_text(data);
        if is.is_none_or(|t| !Plate::new(&String::from_utf8_lossy(&t)).reads_as(&want)) {
            core::ptr::copy_nonoverlapping(glyphs.as_ptr(), (data + 0x80) as *mut u8, 8);
            return Err(format!("the plate of model {:#x} doesn't take {:?}", engine::model_of(v), want.text()));
        }
        apply(owner, data);
        if plate_data(v) != Some((owner, data)) || veh_look_comp(v) != Some(parts) {
            return Ok(false); // drawn anew meanwhile
        }
        core::ptr::copy_nonoverlapping(is.unwrap().as_ptr(), (parts + 0x508) as *mut u8, 8);
        *((parts + 0x510) as *mut u8) = cache[8] | 1;
        Ok(true)
    }

    // ----- Dents -----

    /// A vehicle's dents as they are now.
    ///
    /// # Safety
    /// A live vehicle the world has finished, on the game thread; [`DENT_SITES`] are checked. The game's native makes a
    /// record of the vehicle's condition, which is only read, and given back whatever comes of it.
    unsafe fn car_capture(&mut self, v: usize) -> Result<Dents, &'static str> {
        let (Some(take), Some(drop)) = (self.native(N_TAKE_CONDITION), self.native(N_DROP_CONDITION)) else { return Err("natives missing") };
        let id = cmd::invoke(take, Args::new().handle(Handle(engine::script_handle(v))), 1).u32();
        if id == 0 {
            return Err("no condition record");
        }
        let out = read_record(id);
        cmd::invoke(drop, Args::new().u32(id), 0);
        out
    }

    /// Gives a vehicle these dents instead of its own; none: the shape it was made with.
    ///
    /// # Safety
    /// As [`World::car_capture`]. The game copies the points to the places its own table names, so they are given to it
    /// only when they are exactly those of this body (`sixm::dents::fits`), in memory that outlives the call.
    unsafe fn car_restore_dents(&mut self, v: usize, packed: &[u8]) -> Result<(), &'static str> {
        let mut want = Dents::unpack(packed).map_err(|_| "no dents")?;
        let clean = want.groups.is_empty();
        if clean {
            want = self.car_capture(v)?;
            if want.groups.is_empty() {
                return Ok(());
            }
        }
        let id = engine::entity_id(v);
        let fragment_of: extern "C" fn(u32) -> usize = game_fn(&FRAGMENT);
        let body_of: extern "C" fn(u32) -> usize = game_fn(&BODY);
        let part = fragment_of(id);
        if !mem::ptr_ok(part) {
            return Err("no fragment component");
        }
        let fragment = mem::read::<usize>(part + 0x18);
        if !mem::ptr_ok(fragment) {
            return Err("no fragment");
        }
        let init = method(fragment, 0x180).ok_or("no initializer")?;
        core::mem::transmute::<usize, extern "C" fn(usize, bool)>(init)(fragment, true);
        let getter = method(fragment, 0x1B0).ok_or("no controller getter")?;
        let controller = core::mem::transmute::<usize, extern "C" fn(usize) -> usize>(getter)(fragment);
        if !mem::ptr_ok(controller) || controller & 15 != 0 || mem::read::<u16>(controller + 0x98) == u16::MAX {
            return Err("no controller");
        }
        let topology = mem::read::<usize>(controller + 0x78);
        let live = mem::read::<u32>(controller + 0x13C);
        let points_at = mem::read::<usize>(controller + 0x140);
        if !mem::ptr_ok(topology) || live == 0 || live > MAX_LIVE_POINTS || !mem::ptr_ok(points_at) || points_at & 15 != 0 {
            return Err("the controller isn't ready");
        }
        let rows_at = mem::read::<usize>(topology + 0x30);
        let count = usize::from(mem::read::<u16>(topology + 0x38));
        if !mem::ptr_ok(rows_at & !7) || count == 0 || count > usize::from(revived_proto::car::MAX_DENT_GROUP) {
            return Err("no groups");
        }
        let mut rows = vec![0u8; count * dents::ROW];
        if !mem::read_into(rows_at, &mut rows) || !dents::fits(&want, &rows, live) {
            return Err("they are another body's");
        }
        if clean {
            let rest = mem::read::<usize>(topology + 0x40);
            if !mem::ptr_ok(rest & !7) {
                return Err("no rest points");
            }
            want.points.clear();
            for (_, start, len) in dents::taken(&rows, live).unwrap_or_default() {
                let p = read_all::<12>(rest + usize::from(start) * 12, len.into()).ok_or("unreadable rest points")?;
                want.points.extend(p.iter().map(|p| [0, 4, 8].map(|o| f32::from_le_bytes(p[o..o + 4].try_into().unwrap()))));
            }
            if !dents::fits(&want, &rows, live) || !want.points.iter().flatten().all(|c| c.is_finite()) {
                return Err("bad rest points");
            }
        }
        let body = body_of(id);
        let tag = if body == 0 { 0 } else { mem::read::<usize>(body + 8) };
        if body != 0 && (!mem::ptr_ok(body) || tag & !15 != v) {
            return Err("the vehicle changed");
        }
        // As the game's own rest points are widened: the fourth number repeats the first.
        let points: Vec<Point> = want.points.iter().map(|p| Point([p[0], p[1], p[2], p[0]])).collect();
        let list = |count: usize, data: usize| List { capacity: count as u32, count: count as u32, data };
        let block = RestoreBlock {
            geometry: Geometry { flags: 0x10, pad: [0; 6], points: list(points.len(), points.as_ptr() as usize), groups: list(want.groups.len(), want.groups.as_ptr() as usize) },
            extra: list(0, 0),
            pad: [0; 8],
        };
        let restore: extern "C" fn(usize, *const RestoreBlock) = game_fn(&RESTORE);
        restore(controller, &block);
        if body != 0 {
            let refresh: extern "C" fn(usize, usize) = game_fn(&REFRESH);
            refresh(tag, viper_rt::link::game_addr(REFRESH_WITH));
            if mem::read::<usize>(body + 8) != tag || fragment_of(id) != part || mem::read::<usize>(part + 0x18) != fragment {
                return Err("the vehicle changed");
            }
            let refresh_fragment: extern "C" fn(usize) = game_fn(&REFRESH_FRAGMENT);
            refresh_fragment(tag);
        }
        Ok(())
    }
}

/// A virtual method of a game object, by its place in the table.
unsafe fn method(object: usize, at: usize) -> Option<usize> {
    let table = mem::read::<usize>(object);
    let f = mem::ptr_ok(table).then(|| mem::read::<usize>(table + at))?;
    CODE.contains(&f.checked_sub(viper_rt::link::game_addr(0))?).then_some(f)
}

/// The dents in condition record `id`.
unsafe fn read_record(id: u32) -> Result<Dents, &'static str> {
    let count = mem::read::<u32>(viper_rt::link::game_addr(RECORDS)) as usize;
    let table = mem::read::<usize>(viper_rt::link::game_addr(RECORD_TABLE));
    if count == 0 || count > 4096 || !mem::ptr_ok(table) {
        return Err("no records");
    }
    let all = read_all::<8>(table, count).ok_or("unreadable records")?;
    let record = all.into_iter().map(usize::from_le_bytes).find(|r| mem::ptr_ok(*r) && mem::read::<u32>(r + 0x10) == id).ok_or("record not found")?;
    let g = mem::read::<Geometry>(record + 0x68);
    let (points, groups) = (g.points.count as usize, g.groups.count as usize);
    if mem::read::<u64>(record) != 0x1_0000_00FC || !g.points.valid() || !g.groups.valid() || groups > MAX_DENT_GROUPS || points > MAX_DENT_POINTS || (points == 0) != (groups == 0) || points != 0 && g.flags != 0x10 {
        return Err("an unknown kind of record");
    }
    let groups = read_all::<2>(g.groups.data, groups).ok_or("unreadable groups")?.into_iter().map(u16::from_le_bytes).collect();
    let points = read_all::<16>(g.points.data, points).ok_or("unreadable points")?;
    let points = points.iter().map(|p| [0, 4, 8].map(|o| f32::from_le_bytes(p[o..o + 4].try_into().unwrap()))).collect();
    if mem::read::<u32>(record + 0x10) != id || mem::read::<Geometry>(record + 0x68) != g {
        return Err("the record changed");
    }
    Ok(Dents { groups, points })
}

/// The parts fitted to a vehicle, as they are sent; `None` when they can't all be read, or there are none yet.
fn car_items(v: usize) -> Option<Vec<u32>> {
    // SAFETY: a live vehicle (`veh_look_comp` checks), its component as the game's own lookup returned it.
    let count = unsafe { veh_look_comp(v).map(|c| mem::read::<u32>(c + 0x304) as usize) }?;
    let mut all = veh_items(v);
    let whole = all.len() == count && count <= revived_proto::MAX_LOOK;
    all.retain(|i| *i != 0);
    all.dedup();
    (whole && !all.is_empty()).then_some(all)
}

/// Milliseconds since the first call.
fn ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// The slots of a vehicle, or the parts that fit one of them.
///
/// # Safety
/// A live vehicle, on the game thread; [`PART_SITES`] are checked. The game fills a list of its own making, which is
/// copied and given back to the game's own release.
unsafe fn part_list(v: usize, slot: Option<u32>) -> Result<Vec<u32>, String> {
    if veh_look_comp(v).is_none() {
        return Err("the vehicle has no parts component".into());
    }
    let id = engine::entity_id(v);
    let mut list = GameList { capacity: 0, count: 0, data: 0, reserved: [0; 2] };
    match slot {
        None => game_fn::<extern "C" fn(u32, *mut GameList)>(&SLOTS)(id, &mut list),
        Some(s) => game_fn::<extern "C" fn(u32, u32, *mut GameList)>(&OPTIONS)(id, s, &mut list),
    }
    if list.data == 0 {
        return Ok(Vec::new());
    }
    if !mem::ptr_ok(list.data) {
        return Err("a bad list".into());
    }
    let max = if slot.is_none() { MAX_SLOTS } else { MAX_OPTIONS };
    let fine = list.count <= list.capacity && list.count as usize <= max;
    let all = fine.then(|| read_all::<4>(list.data, list.count as usize)).flatten();
    game_fn::<extern "C" fn(usize)>(&LIST_FREE)(list.data);
    Ok(all.ok_or("a bad list")?.into_iter().map(u32::from_le_bytes).filter(|h| *h != 0).collect())
}

/// The visual part of a vehicle, and what owns it.
///
/// # Safety
/// A live vehicle, on the game thread; [`PLATE_SITES`] are checked.
unsafe fn car_visual(v: usize) -> Option<usize> {
    let visual = game_fn::<extern "C" fn(u32) -> usize>(&VISUAL)(engine::entity_id(v));
    let owner = mem::ptr_ok(visual).then(|| mem::read::<usize>(visual + 8))?;
    mem::ptr_ok(owner & !15).then_some(owner)
}

/// The owner and data of a vehicle's plate, once the game has made them.
///
/// # Safety
/// As [`car_visual`].
unsafe fn plate_data(v: usize) -> Option<(usize, usize)> {
    let owner = car_visual(v)?;
    // The low bits of the owner are tags the game's functions expect.
    let data = game_fn::<extern "C" fn(usize) -> usize>(&PLATE_DATA)(owner);
    let font = mem::ptr_ok(data).then(|| mem::read::<usize>(data + 0x88))?;
    (mem::ptr_ok(font) && mem::read::<usize>(font + 0x10) != 0).then_some((owner, data))
}

/// The eight characters on a plate. The game writes them to a buffer of its own that its next call reuses.
///
/// # Safety
/// `data` came from [`plate_data`] just now.
unsafe fn plate_text(data: usize) -> Option<[u8; 8]> {
    let text = game_fn::<extern "C" fn(usize) -> usize>(&PLATE_DECODE)(data);
    let mut out = [0u8; 8];
    (text != 0 && mem::read_into(text, &mut out)).then_some(out)
}

unsafe fn car_read_plate(v: usize) -> Option<Plate> {
    let (_, data) = plate_data(v)?;
    let text = plate_text(data)?;
    Some(Plate::new(&String::from_utf8_lossy(&text)))
}
