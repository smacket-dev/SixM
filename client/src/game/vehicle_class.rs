//! SixM v0.2 (protocol 11): boats, aircraft and trains, and (protocol 25) every vehicle's lights and siren, in the game, on the game thread. Child of `dedicated.rs`.
//!
//! Reads the local player's vehicle's landing gear and engine (`GET_LANDING_GEAR_STATE`,
//! `GET_IS_VEHICLE_ENGINE_RUNNING`) for its `VehicleState::ext`, applies other players' ext to the copies of
//! their vehicles, and serves client scripts' `ControlLandingGear`, `SetHeliBladesSpeed`, `SetBoatAnchor` and the
//! train setters.
//!
//! The native hashes are GTA VI's, from the ScriptHookVI SDK's names (tools/shvi/shvi_native_names.json). Their
//! argument shapes are assumed to be GTA V's (FiveM's native reference) and are NOT verified in game yet; each
//! native is called only when the running game's native table has it, and nothing is called for a vehicle
//! the class doesn't fit. Rotor speed and the anchor have no reader in that list: rotor speed is sent as full
//! while the engine of an aircraft runs, and the anchor as the last value a script here set. Headlights,
//! indicators and a muted siren have no reader either: they are sent as a script here set them, or as the player who
//! had the vehicle before sent them.

use std::collections::BTreeMap;

use revived_proto::{ext_bits, gear, light_bits, veh_class, VehicleExt};
use sixm_lua_client::VehicleControl;
use viper_rt::{
    command::{self as cmd, Args, Handle},
    engine,
};

use super::World;

pub(super) const N_CONTROL_LANDING_GEAR: u64 = 0xEA90_0015_AEBA_FFA7;
pub(super) const N_GET_LANDING_GEAR_STATE: u64 = 0xE0A3_29F2_4C24_000F;
pub(super) const N_SET_HELI_BLADES_SPEED: u64 = 0xA849_5F4E_8409_2CC4;
pub(super) const N_SET_VEHICLE_FLIGHT_NOZZLE_POSITION: u64 = 0x7BD6_52D2_7F35_005D;
pub(super) const N_SET_BOAT_ANCHOR: u64 = 0xFA46_D9A6_5154_FBB0;
pub(super) const N_GET_IS_VEHICLE_ENGINE_RUNNING: u64 = 0xD336_13CF_E552_CF8A;
pub(super) const N_SET_VEHICLE_ENGINE_ON: u64 = 0x3465_D187_49B3_05EB;
pub(super) const N_SET_TRAIN_SPEED: u64 = 0x0833_5044_2045_9440;
pub(super) const N_SET_TRAIN_CRUISE_SPEED: u64 = 0x1694_86C3_FEFD_E14D;
pub(super) const N_SET_TRAIN_STOPS_FOR_STATIONS: u64 = 0x55E0_FF6E_BE7D_3FC8;
// SixM v0.2 (protocol 25).
const N_SET_VEHICLE_SIREN: u64 = 0x1B91_07B9_A2DD_FF65;
const N_IS_VEHICLE_SIREN_ON: u64 = 0x2BD8_340A_7E06_12F6;
const N_IS_VEHICLE_SIREN_AUDIO_ON: u64 = 0xC320_47AE_EAF9_E21B;
const N_SET_VEHICLE_HAS_MUTED_SIRENS: u64 = 0xA8F2_1F3C_1960_BF50;
const N_SET_VEHICLE_LIGHTS: u64 = 0x6AD3_5182_9D60_F5F1;
const N_SET_VEHICLE_FULLBEAM: u64 = 0x9408_EC23_8C9C_66B2;
const N_SET_VEHICLE_INDICATOR_LIGHTS: u64 = 0x1561_A233_A564_614A;
const N_SET_VEHICLE_ON_GROUND_PROPERLY: u64 = 0xFE1F_80AD_8D9C_CCDA;

/// A vehicle that moves faster than this (m/s) has its engine on, whatever its player's game says: the copy is
/// driven by velocity, and the game brakes a car whose engine is off.
const MOVING: f32 = 3.0;

/// The natives this module calls, as the running game's native table has them.
#[derive(Clone, Copy, Default)]
pub(super) struct Natives {
    gear_set: Option<usize>,
    gear_get: Option<usize>,
    blades: Option<usize>,
    nozzle: Option<usize>,
    anchor: Option<usize>,
    engine_get: Option<usize>,
    engine_set: Option<usize>,
    train_speed: Option<usize>,
    train_cruise: Option<usize>,
    train_stops: Option<usize>,
    siren_set: Option<usize>,
    siren_get: Option<usize>,
    siren_audio: Option<usize>,
    siren_mute: Option<usize>,
    lights: Option<usize>,
    fullbeam: Option<usize>,
    indicators: Option<usize>,
    on_ground: Option<usize>,
}

/// What this module keeps between ticks: what was applied to each copy of another player's vehicle, and what
/// scripts here set that the game has no reader for.
#[derive(Default)]
pub(super) struct ClassState {
    applied: BTreeMap<usize, (Option<u32>, VehicleExt)>,
    anchored: BTreeMap<usize, bool>,
    cruise: BTreeMap<usize, (f32, bool)>,
    /// SixM v0.2 (protocol 25): `light_bits` scripts here set, without the siren itself.
    lights: BTreeMap<usize, (Option<u32>, u8)>,
    /// SixM v0.2 (protocol 25): vehicles whose last driver left the engine off, with its automatic start off.
    stalled: BTreeMap<usize, (Option<u32>, ())>,
}

/// The entry of `veh` in `m`, unless it was for an earlier vehicle at the same address (pool slot and generation).
fn current<T: Copy>(m: &BTreeMap<usize, (Option<u32>, T)>, veh: usize) -> Option<T> {
    m.get(&veh).filter(|(slot, _)| *slot == engine::Pool::Vehicles.slot_of(veh)).map(|(_, v)| *v)
}

impl World {
    pub(super) fn class_natives(&mut self) -> Natives {
        Natives {
            gear_set: self.native(N_CONTROL_LANDING_GEAR),
            gear_get: self.native(N_GET_LANDING_GEAR_STATE),
            blades: self.native(N_SET_HELI_BLADES_SPEED),
            nozzle: self.native(N_SET_VEHICLE_FLIGHT_NOZZLE_POSITION),
            anchor: self.native(N_SET_BOAT_ANCHOR),
            engine_get: self.native(N_GET_IS_VEHICLE_ENGINE_RUNNING),
            engine_set: self.native(N_SET_VEHICLE_ENGINE_ON),
            train_speed: self.native(N_SET_TRAIN_SPEED),
            train_cruise: self.native(N_SET_TRAIN_CRUISE_SPEED),
            train_stops: self.native(N_SET_TRAIN_STOPS_FOR_STATIONS),
            siren_set: self.native(N_SET_VEHICLE_SIREN),
            siren_get: self.native(N_IS_VEHICLE_SIREN_ON),
            siren_audio: self.native(N_IS_VEHICLE_SIREN_AUDIO_ON),
            siren_mute: self.native(N_SET_VEHICLE_HAS_MUTED_SIRENS),
            lights: self.native(N_SET_VEHICLE_LIGHTS),
            fullbeam: self.native(N_SET_VEHICLE_FULLBEAM),
            indicators: self.native(N_SET_VEHICLE_INDICATOR_LIGHTS),
            on_ground: self.native(N_SET_VEHICLE_ON_GROUND_PROPERLY),
        }
    }

    /// Why a group of these natives is off on this game (`None`: on).
    pub(super) fn class_off(&mut self) -> [(sixm_lua_client::Feature, Option<String>); 5] {
        use sixm_lua_client::Feature;
        let n = self.class_natives();
        let need = |ok: bool, what: &str| (!ok).then(|| format!("{what} isn't in this game's native table"));
        [
            (Feature::Aircraft, need(n.gear_set.is_some() && n.gear_get.is_some() && n.blades.is_some() && n.nozzle.is_some(), "a landing gear, rotor or nozzle native")),
            (Feature::Boats, need(n.anchor.is_some(), "SET_BOAT_ANCHOR")),
            (Feature::Trains, need(n.train_speed.is_some() && n.train_cruise.is_some() && n.train_stops.is_some(), "a train native")),
            (Feature::Sirens, need(n.siren_set.is_some() && n.siren_get.is_some() && n.siren_mute.is_some(), "a siren native")),
            (Feature::VehicleLights, need(n.lights.is_some() && n.fullbeam.is_some() && n.indicators.is_some(), "a headlight or indicator native")),
        ]
    }

    /// The class and ext of a vehicle in this game.
    ///
    /// # Safety
    /// `veh` is a live vehicle, on the game thread.
    pub(super) unsafe fn class_read(&mut self, veh: usize) -> (u8, VehicleExt) {
        let n = self.class_natives();
        let class = super::super::vehicle::veh_type(veh).unwrap_or(veh_class::UNKNOWN);
        let h = Handle(engine::script_handle(veh));
        let mut ext = VehicleExt::default();
        let engine_on = n.engine_get.is_some_and(|f| cmd::invoke(f, Args::new().handle(h), 1).bool());
        ext.set(ext_bits::ENGINE_ON, engine_on);
        if class == veh_class::PLANE {
            if let Some(f) = n.gear_get {
                let g = cmd::invoke(f, Args::new().handle(h), 1).i32();
                ext.gear = u8::try_from(g).ok().filter(|g| gear::valid(*g)).unwrap_or(gear::NONE);
            }
        }
        if veh_class::is_aircraft(class) {
            ext.set_rotor_speed(if engine_on { 1.0 } else { 0.0 });
        }
        if veh_class::is_boat(class) {
            ext.set(ext_bits::ANCHORED, self.class.anchored.get(&veh).copied().unwrap_or(false));
        }
        if veh_class::is_train(class) {
            if let Some(&(c, stops)) = self.class.cruise.get(&veh) {
                ext.cruise = c;
                ext.set(ext_bits::TRAIN_STOPS, stops);
            }
        }
        let mut lights = self.lights_set(veh);
        if let Some(f) = n.siren_get {
            let on = cmd::invoke(f, Args::new().handle(h), 1).bool();
            // Flashing without sound is silent, whether a script muted it or the driver did.
            let silent = on && n.siren_audio.is_some_and(|f| !cmd::invoke(f, Args::new().handle(h), 1).bool());
            lights = lights & !light_bits::SIREN | if on { light_bits::SIREN } else { 0 } | if silent { light_bits::SIREN_MUTED } else { 0 };
        }
        ext.lights = lights;
        (class, ext)
    }

    /// The lights scripts here set on `veh`, else what the player who had it before sent.
    fn lights_set(&self, veh: usize) -> u8 {
        current(&self.class.lights, veh).or_else(|| current(&self.class.applied, veh).map(|x| x.lights)).unwrap_or(0) & !light_bits::SIREN
    }

    /// Whether this game can tell a road vehicle's engine state (else nothing is sent for road vehicles, and other
    /// games keep their copies' engines on).
    pub(super) fn reads_engine(&mut self) -> bool {
        self.native(N_GET_IS_VEHICLE_ENGINE_RUNNING).is_some()
    }

    /// Brings the copy `veh` of another player's vehicle in line with what they sent. Calls only what changed.
    ///
    /// # Safety
    /// `veh` is a live vehicle this game made or adopted for them, on the game thread.
    pub(super) unsafe fn class_apply(&mut self, veh: usize, class: u8, want: &VehicleExt, speed: f32) {
        let mut want = *want;
        if speed > MOVING && !veh_class::is_aircraft(class) && !veh_class::is_boat(class) && !veh_class::is_train(class) {
            want.set(ext_bits::ENGINE_ON, true);
        }
        let want = &want;
        self.class.lights.remove(&veh); // their driver decides now
        self.class.stalled.remove(&veh);
        let n = self.class_natives();
        let had = current(&self.class.applied, veh);
        if had.is_some_and(|h| !h.differs(want)) {
            return;
        }
        let h = Handle(engine::script_handle(veh));
        let changed = |f: fn(&VehicleExt) -> u32| had.is_none_or(|o| f(&o) != f(want));
        if class == veh_class::PLANE && want.gear != gear::NONE && changed(|x| u32::from(gear::settled(x.gear))) {
            if let Some(f) = n.gear_set {
                // (vehicle, state): 0 deploy, 3 retract at once; 1 and 2 animate.
                let state = match want.gear {
                    gear::CLOSING => 1,
                    gear::OPENING => 2,
                    gear::RETRACTED => 3,
                    _ => 0,
                };
                cmd::invoke(f, Args::new().handle(h).i32(state), 0);
            }
        }
        if veh_class::is_aircraft(class) {
            if let Some(f) = n.blades {
                cmd::invoke(f, Args::new().handle(h).f32(want.rotor_speed()), 0);
            }
            if want.nozzle != 0 || had.is_some_and(|o| o.nozzle != 0) {
                if let Some(f) = n.nozzle {
                    cmd::invoke(f, Args::new().handle(h).f32(want.nozzle_position()), 0);
                }
            }
        }
        if veh_class::is_boat(class) && changed(|x| u32::from(x.has(ext_bits::ANCHORED))) {
            if let Some(f) = n.anchor {
                cmd::invoke(f, Args::new().handle(h).bool(want.has(ext_bits::ANCHORED)), 0);
            }
        }
        if changed(|x| u32::from(x.has(ext_bits::ENGINE_ON))) {
            if let Some(f) = n.engine_set {
                // (vehicle, on, instantly, disable auto start)
                cmd::invoke(f, Args::new().handle(h).bool(want.has(ext_bits::ENGINE_ON)).bool(true).bool(true), 0);
            }
        }
        // Lights and siren: only what changed, or all of them on a vehicle not seen before (it may be one that already
        // stood here with its siren on).
        let turned = |bit: u8| had.is_none_or(|o| (o.lights ^ want.lights) & bit != 0);
        if turned(light_bits::SIREN_MUTED) {
            if let Some(f) = n.siren_mute {
                cmd::invoke(f, Args::new().handle(h).bool(want.lit(light_bits::SIREN_MUTED)), 0);
            }
        }
        if turned(light_bits::SIREN) {
            if let Some(f) = n.siren_set {
                cmd::invoke(f, Args::new().handle(h).bool(want.lit(light_bits::SIREN)), 0);
            }
        }
        if turned(light_bits::HEADLIGHTS) {
            if let Some(f) = n.lights {
                cmd::invoke(f, Args::new().handle(h).i32(i32::from(want.headlights())), 0);
            }
        }
        if turned(light_bits::FULLBEAM) {
            if let Some(f) = n.fullbeam {
                cmd::invoke(f, Args::new().handle(h).bool(want.lit(light_bits::FULLBEAM)), 0);
            }
        }
        for (bit, side) in [(light_bits::LEFT, 1), (light_bits::RIGHT, 0)] {
            if let Some(f) = n.indicators.filter(|_| turned(bit)) {
                cmd::invoke(f, Args::new().handle(h).i32(side).bool(want.lit(bit)), 0);
            }
        }
        if self.class.applied.len() > 256 {
            self.class.applied.clear();
        }
        self.class.applied.insert(veh, (engine::Pool::Vehicles.slot_of(veh), *want));
    }

    /// As [`World::class_apply`], for a vehicle this game may have changed on its own since (a network vehicle whose
    /// driver here switched the engine off, say).
    ///
    /// # Safety
    /// As `class_apply`.
    pub(super) unsafe fn class_renew(&mut self, veh: usize, class: u8, want: &VehicleExt, speed: f32) {
        let on = self.class_read(veh).1.has(ext_bits::ENGINE_ON);
        if self.reads_engine() && current(&self.class.applied, veh).is_some_and(|h| h.has(ext_bits::ENGINE_ON) != on) {
            self.class.applied.remove(&veh);
        }
        self.class_apply(veh, class, want, speed);
    }

    /// A client script's change to vehicle `veh` (class checked against the game's own type).
    ///
    /// # Safety
    /// `veh` is a live vehicle, on the game thread.
    pub(super) unsafe fn class_control(&mut self, veh: usize, c: VehicleControl) -> Result<(), String> {
        self.class_take(veh, false);
        let n = self.class_natives();
        let class = super::super::vehicle::veh_type(veh).unwrap_or(veh_class::UNKNOWN);
        let h = Handle(engine::script_handle(veh));
        let missing = |what: &str| format!("{what} isn't in this game's native table");
        let fits = match c {
            VehicleControl::Gear(_) | VehicleControl::Nozzle(_) => class == veh_class::PLANE,
            VehicleControl::Rotor(_) => veh_class::is_aircraft(class),
            VehicleControl::Anchor(_) => veh_class::is_boat(class),
            VehicleControl::TrainSpeed(_) | VehicleControl::TrainCruise(_) | VehicleControl::TrainStops(_) => veh_class::is_train(class),
            _ => true,
        };
        if !fits {
            return Err(format!("{c:?}: vehicle type {class} doesn't have that"));
        }
        match c {
            VehicleControl::Gear(g) => {
                cmd::invoke(n.gear_set.ok_or_else(|| missing("CONTROL_LANDING_GEAR"))?, Args::new().handle(h).i32(i32::from(g)), 0);
            }
            VehicleControl::Rotor(v) => {
                cmd::invoke(n.blades.ok_or_else(|| missing("SET_HELI_BLADES_SPEED"))?, Args::new().handle(h).f32(v), 0);
            }
            VehicleControl::Nozzle(v) => {
                cmd::invoke(n.nozzle.ok_or_else(|| missing("SET_VEHICLE_FLIGHT_NOZZLE_POSITION"))?, Args::new().handle(h).f32(v), 0);
            }
            VehicleControl::Anchor(on) => {
                cmd::invoke(n.anchor.ok_or_else(|| missing("SET_BOAT_ANCHOR"))?, Args::new().handle(h).bool(on), 0);
                self.class.anchored.insert(veh, on);
            }
            VehicleControl::Engine { on, instantly } => {
                self.class.stalled.remove(&veh); // the script decides now
                cmd::invoke(n.engine_set.ok_or_else(|| missing("SET_VEHICLE_ENGINE_ON"))?, Args::new().handle(h).bool(on).bool(instantly).bool(true), 0);
            }
            VehicleControl::TrainSpeed(v) => {
                cmd::invoke(n.train_speed.ok_or_else(|| missing("SET_TRAIN_SPEED"))?, Args::new().handle(h).f32(v), 0);
            }
            VehicleControl::TrainCruise(v) => {
                cmd::invoke(n.train_cruise.ok_or_else(|| missing("SET_TRAIN_CRUISE_SPEED"))?, Args::new().handle(h).f32(v), 0);
                self.class.cruise.entry(veh).or_insert((0.0, false)).0 = v;
            }
            VehicleControl::TrainStops(on) => {
                cmd::invoke(n.train_stops.ok_or_else(|| missing("SET_TRAIN_STOPS_FOR_STATIONS"))?, Args::new().handle(h).bool(on), 0);
                self.class.cruise.entry(veh).or_insert((0.0, false)).1 = on;
            }
            VehicleControl::Siren(on) => {
                cmd::invoke(n.siren_set.ok_or_else(|| missing("SET_VEHICLE_SIREN"))?, Args::new().handle(h).bool(on), 0);
            }
            VehicleControl::SirenMuted(on) => {
                cmd::invoke(n.siren_mute.ok_or_else(|| missing("SET_VEHICLE_HAS_MUTED_SIRENS"))?, Args::new().handle(h).bool(on), 0);
                self.lights_note(veh, |x| x.set_light(light_bits::SIREN_MUTED, on));
            }
            VehicleControl::Headlights(l) => {
                cmd::invoke(n.lights.ok_or_else(|| missing("SET_VEHICLE_LIGHTS"))?, Args::new().handle(h).i32(i32::from(l)), 0);
                self.lights_note(veh, |x| x.set_headlights(l));
            }
            VehicleControl::Fullbeam(on) => {
                cmd::invoke(n.fullbeam.ok_or_else(|| missing("SET_VEHICLE_FULLBEAM"))?, Args::new().handle(h).bool(on), 0);
                self.lights_note(veh, |x| x.set_light(light_bits::FULLBEAM, on));
            }
            VehicleControl::Indicator { left, on } => {
                cmd::invoke(n.indicators.ok_or_else(|| missing("SET_VEHICLE_INDICATOR_LIGHTS"))?, Args::new().handle(h).i32(i32::from(left)).bool(on), 0);
                self.lights_note(veh, |x| x.set_light(if left { light_bits::LEFT } else { light_bits::RIGHT }, on));
            }
            VehicleControl::OnGround => {
                // Upright first: setting the heading makes the vehicle level (half a metre up, so it doesn't start
                // inside the ground), then the game's own command settles it on its wheels where it exists.
                let mut at = engine::position(veh);
                at.z += 0.5;
                engine::set_entity_position(veh, at, true);
                let turned = engine::set_entity_heading(veh, engine::heading(veh));
                match n.on_ground {
                    // (vehicle, bool, int, bool); GTA VI's last three aren't documented.
                    Some(f) => {
                        cmd::invoke(f, Args::new().handle(h).bool(false).i32(0).bool(false), 1);
                    }
                    None if !turned => return Err(missing("SET_VEHICLE_ON_GROUND_PROPERLY")),
                    None => {}
                }
            }
        }
        Ok(())
    }

    /// Vehicle `veh` was another player's and is now this player's to change: it keeps their lights, and what is
    /// applied for its next driver is worked out afresh. With `drive`, this player got into its driver's seat: an
    /// engine they left off starts, as the game does it (`class_apply` turned its automatic start off).
    ///
    /// # Safety
    /// `veh` is a live vehicle, on the game thread.
    pub(super) unsafe fn class_take(&mut self, veh: usize, drive: bool) {
        if self.cars.values().any(|c| c.ptr == veh) {
            return; // still theirs
        }
        if let Some(had) = current(&self.class.applied, veh) {
            let (slot, lights) = (engine::Pool::Vehicles.slot_of(veh), self.lights_set(veh));
            self.class.lights.insert(veh, (slot, lights));
            self.class.applied.remove(&veh);
            if !had.has(ext_bits::ENGINE_ON) {
                self.class.stalled.insert(veh, (slot, ()));
            }
        }
        // A script's change (no `drive`) leaves that for whoever drives next.
        if drive && current(&self.class.stalled, veh).is_some() {
            self.class.stalled.remove(&veh);
            if let Some(f) = self.native(N_SET_VEHICLE_ENGINE_ON) {
                cmd::invoke(f, Args::new().handle(Handle(engine::script_handle(veh))).bool(true).bool(false).bool(false), 0);
            }
        }
    }

    /// Remembers lights a script here set, on top of what `veh` had.
    fn lights_note(&mut self, veh: usize, change: impl FnOnce(&mut VehicleExt)) {
        let mut x = VehicleExt { lights: self.lights_set(veh), ..Default::default() };
        change(&mut x);
        if self.class.lights.len() > 256 {
            self.class.lights.clear();
        }
        self.class.lights.insert(veh, (engine::Pool::Vehicles.slot_of(veh), x.lights));
    }

    /// Forget a vehicle this module kept state for (it was deleted).
    pub(super) fn class_forget(&mut self, veh: usize) {
        self.class.applied.remove(&veh);
        self.class.anchored.remove(&veh);
        self.class.cruise.remove(&veh);
        self.class.lights.remove(&veh);
        self.class.stalled.remove(&veh);
    }
}
