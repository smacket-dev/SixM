//! SixM v0.2 (protocol 11): boats, aircraft and trains in the game, on the game thread. Child of `dedicated.rs`.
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
//! while the engine of an aircraft runs, and the anchor as the last value a script here set.

use std::collections::BTreeMap;

use revived_proto::{ext_bits, gear, veh_class, VehicleExt};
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
}

/// What this module keeps between ticks: what was applied to each copy of another player's vehicle, and what
/// scripts here set that the game has no reader for.
#[derive(Default)]
pub(super) struct ClassState {
    applied: BTreeMap<usize, VehicleExt>,
    anchored: BTreeMap<usize, bool>,
    cruise: BTreeMap<usize, (f32, bool)>,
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
        }
    }

    /// Why a group of these natives is off on this game (`None`: on).
    pub(super) fn class_off(&mut self) -> [(sixm_lua_client::Feature, Option<String>); 3] {
        use sixm_lua_client::Feature;
        let n = self.class_natives();
        let need = |ok: bool, what: &str| (!ok).then(|| format!("{what} isn't in this game's native table"));
        [
            (Feature::Aircraft, need(n.gear_set.is_some() && n.gear_get.is_some() && n.blades.is_some() && n.nozzle.is_some(), "a landing gear, rotor or nozzle native")),
            (Feature::Boats, need(n.anchor.is_some(), "SET_BOAT_ANCHOR")),
            (Feature::Trains, need(n.train_speed.is_some() && n.train_cruise.is_some() && n.train_stops.is_some(), "a train native")),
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
        (class, ext)
    }

    /// Brings the copy `veh` of another player's vehicle in line with what they sent. Calls only what changed.
    ///
    /// # Safety
    /// `veh` is a live vehicle this game made or adopted for them, on the game thread.
    pub(super) unsafe fn class_apply(&mut self, veh: usize, class: u8, want: &VehicleExt) {
        let n = self.class_natives();
        let had = self.class.applied.get(&veh).copied();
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
        if self.class.applied.len() > 256 {
            self.class.applied.clear();
        }
        self.class.applied.insert(veh, *want);
    }

    /// A client script's change to vehicle `veh` (class checked against the game's own type).
    ///
    /// # Safety
    /// `veh` is a live vehicle, on the game thread.
    pub(super) unsafe fn class_control(&mut self, veh: usize, c: VehicleControl) -> Result<(), String> {
        let n = self.class_natives();
        let class = super::super::vehicle::veh_type(veh).unwrap_or(veh_class::UNKNOWN);
        let h = Handle(engine::script_handle(veh));
        let missing = |what: &str| format!("{what} isn't in this game's native table");
        let fits = match c {
            VehicleControl::Gear(_) | VehicleControl::Nozzle(_) => class == veh_class::PLANE,
            VehicleControl::Rotor(_) => veh_class::is_aircraft(class),
            VehicleControl::Anchor(_) => veh_class::is_boat(class),
            VehicleControl::TrainSpeed(_) | VehicleControl::TrainCruise(_) | VehicleControl::TrainStops(_) => veh_class::is_train(class),
            VehicleControl::Engine { .. } => true,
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
        }
        Ok(())
    }

    /// Forget a vehicle this module kept state for (it was deleted).
    pub(super) fn class_forget(&mut self, veh: usize) {
        self.class.applied.remove(&veh);
        self.class.anchored.remove(&veh);
        self.class.cruise.remove(&veh);
    }
}
