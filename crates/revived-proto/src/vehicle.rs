//! SixM v0.2 (protocol 11): what boats, aircraft and trains carry beyond a road vehicle's transform
//! (docs/protocol.md "Vehicle classes").
//!
//! A player's own vehicle carries a [`VehicleExt`] in its `PlayerState` (`flags::VEH_EXT`); a network entity
//! that is a vehicle carries one in [`crate::Event::NetVehicle`], sent by its owner when it changes and kept
//! by the server for late joiners and new owners. The server never derives a vehicle's class from its model
//! (it has no model data): the owner's game reports it, or a script names it (`CreateVehicleServerSetter`).

use crate::codec::{Error, Reader, Result, Writer};

/// The game's own vehicle type numbers (`eVehicleType`, docs/research/game-facts.md), as `VehicleState::veh_type` and
/// [`crate::Event::NetVehicle`] carry them.
pub mod veh_class {
    pub const CAR: u8 = 0;
    pub const PLANE: u8 = 1;
    pub const QUAD: u8 = 2;
    pub const HELI: u8 = 5;
    pub const BLIMP: u8 = 6;
    pub const BIKE: u8 = 7;
    pub const BICYCLE: u8 = 8;
    /// 9 to 11 are boats in build 1.0.2.1; which of them is a submarine is not known yet.
    pub const BOAT: u8 = 9;
    pub const SUBMARINE: u8 = 11;
    /// 12 and 13 are trains (engine and carriage types not told apart yet).
    pub const TRAIN: u8 = 12;
    /// A trailer has no confirmed number in GTA VI; SixM uses this one for scripts' `"trailer"`.
    pub const TRAILER: u8 = 0xfe;
    /// Not known (a network entity whose owner hasn't said yet).
    pub const UNKNOWN: u8 = 0xff;

    pub fn is_aircraft(c: u8) -> bool {
        matches!(c, PLANE | HELI | BLIMP)
    }

    pub fn is_rotorcraft(c: u8) -> bool {
        matches!(c, HELI | BLIMP)
    }

    pub fn is_boat(c: u8) -> bool {
        matches!(c, 9..=11)
    }

    pub fn is_train(c: u8) -> bool {
        matches!(c, 12 | 13)
    }

    /// FiveM's `GetVehicleType` names: `automobile`, `bike`, `boat`, `heli`, `plane`, `submarine`, `trailer`,
    /// `train`. `None` when the class isn't known.
    pub fn fivem_name(c: u8) -> Option<&'static str> {
        Some(match c {
            CAR | QUAD => "automobile",
            PLANE => "plane",
            HELI | BLIMP => "heli",
            BIKE | BICYCLE => "bike",
            SUBMARINE => "submarine",
            9 | 10 => "boat",
            12 | 13 => "train",
            TRAILER => "trailer",
            _ => return None,
        })
    }

    /// The inverse of [`fivem_name`], for `CreateVehicleServerSetter`'s type argument.
    pub fn from_fivem_name(s: &str) -> Option<u8> {
        Some(match s {
            "automobile" => CAR,
            "bike" => BIKE,
            "boat" => BOAT,
            "heli" => HELI,
            "plane" => PLANE,
            "submarine" => SUBMARINE,
            "trailer" => TRAILER,
            "train" => TRAIN,
            _ => return None,
        })
    }
}

/// Landing gear, as GTA's `GET_LANDING_GEAR_STATE` numbers it (FiveM's native reference).
pub mod gear {
    pub const DEPLOYED: u8 = 0;
    pub const CLOSING: u8 = 1;
    pub const OPENING: u8 = 2;
    pub const RETRACTED: u8 = 3;
    pub const BROKEN: u8 = 4;
    /// No landing gear, or not known.
    pub const NONE: u8 = 0xff;

    pub fn valid(g: u8) -> bool {
        g <= BROKEN || g == NONE
    }

    /// Where a gear that is moving ends up (what a receiver's `CONTROL_LANDING_GEAR` asks for).
    pub fn settled(g: u8) -> u8 {
        match g {
            CLOSING => RETRACTED,
            OPENING => DEPLOYED,
            g => g,
        }
    }
}

/// [`VehicleExt::bits`].
pub mod ext_bits {
    /// The engine runs (rotors and propellers turn, a boat's motor is on).
    pub const ENGINE_ON: u8 = 1 << 0;
    /// A boat is anchored (`SET_BOAT_ANCHOR`).
    pub const ANCHORED: u8 = 1 << 1;
    /// A train runs forward along its track (`GetTrainDirection`).
    pub const TRAIN_FORWARD: u8 = 1 << 2;
    /// A train stops at stations (`SET_TRAIN_STOPS_FOR_STATIONS`, `DoesTrainStopAtStations`).
    pub const TRAIN_STOPS: u8 = 1 << 3;
    /// A helicopter's tail boom is broken off.
    pub const TAIL_BOOM_BROKEN: u8 = 1 << 4;
    pub const ALL: u8 = 0x1f;
}

/// SixM v0.2 (protocol 25): [`VehicleExt::lights`]: a vehicle's headlights, indicators and siren.
pub mod light_bits {
    /// Bits 0-1, `SET_VEHICLE_LIGHTS`: [`AUTO`], [`OFF`] or [`ON`] (3 is refused on decode).
    pub const HEADLIGHTS: u8 = 0b11;
    /// The game decides (dark outside, or the driver's own switch).
    pub const AUTO: u8 = 0;
    /// Held off.
    pub const OFF: u8 = 1;
    /// Held on.
    pub const ON: u8 = 2;
    /// `SET_VEHICLE_FULLBEAM`.
    pub const FULLBEAM: u8 = 1 << 2;
    /// `SET_VEHICLE_INDICATOR_LIGHTS`; both are the hazard lights.
    pub const LEFT: u8 = 1 << 3;
    pub const RIGHT: u8 = 1 << 4;
    /// The siren's lights flash (`SET_VEHICLE_SIREN`).
    pub const SIREN: u8 = 1 << 5;
    /// The siren makes no sound (`SET_VEHICLE_HAS_MUTED_SIRENS`), on or not.
    pub const SIREN_MUTED: u8 = 1 << 6;

    pub fn valid(l: u8) -> bool {
        l & 0x80 == 0 && l & HEADLIGHTS != 3
    }
}

/// Rotor health on the wire: 0..=250 steps of 4 (0..1000, the game's scale); 255 = not known.
pub const ROTOR_HEALTH_UNKNOWN: u8 = 0xff;
/// Train cruise speeds past this (m/s, either way) are refused on decode.
pub const MAX_TRAIN_SPEED: f32 = 200.0;
/// Bytes one [`VehicleExt`] takes on the wire.
pub const VEHICLE_EXT_LEN: usize = 13;

/// What a vehicle has beyond its transform: its engine, lights and siren, and what makes it a boat, aircraft or
/// train. Fields that don't apply to a class keep their "none" values; receivers ignore them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VehicleExt {
    /// [`gear`] state.
    pub gear: u8,
    /// Rotor or propeller speed, 0 (still) to 255 (full speed): `SET_HELI_BLADES_SPEED` × 255.
    pub rotor: u8,
    /// VTOL nozzle position, 0 (forward flight) to 255 (hover): `SET_VEHICLE_FLIGHT_NOZZLE_POSITION` × 255.
    pub nozzle: u8,
    /// [`ext_bits`].
    pub bits: u8,
    /// Main and tail (rear) rotor health, [`ROTOR_HEALTH_UNKNOWN`] when not known.
    pub main_rotor: u8,
    pub tail_rotor: u8,
    /// Train track index, 0xff = not a train or not known.
    pub track: u8,
    /// Position in its train: 0 = the engine, 1 = the first carriage behind it; 0xff = not a train.
    pub carriage: u8,
    /// A train's cruise speed, m/s (`SET_TRAIN_CRUISE_SPEED`); 0 otherwise.
    pub cruise: f32,
    /// SixM v0.2 (protocol 25): [`light_bits`].
    pub lights: u8,
}

impl Default for VehicleExt {
    fn default() -> Self {
        VehicleExt {
            gear: gear::NONE,
            rotor: 0,
            nozzle: 0,
            bits: 0,
            main_rotor: ROTOR_HEALTH_UNKNOWN,
            tail_rotor: ROTOR_HEALTH_UNKNOWN,
            track: 0xff,
            carriage: 0xff,
            cruise: 0.0,
            lights: 0,
        }
    }
}

impl VehicleExt {
    pub fn has(&self, bit: u8) -> bool {
        self.bits & bit != 0
    }

    pub fn set(&mut self, bit: u8, on: bool) {
        if on {
            self.bits |= bit;
        } else {
            self.bits &= !bit;
        }
    }

    /// SixM v0.2 (protocol 25): whether every bit of `bits` ([`light_bits`], not the headlights) is on.
    pub fn lit(&self, bits: u8) -> bool {
        self.lights & bits == bits
    }

    pub fn set_light(&mut self, bits: u8, on: bool) {
        if on {
            self.lights |= bits;
        } else {
            self.lights &= !bits;
        }
    }

    /// [`light_bits::AUTO`], [`light_bits::OFF`] or [`light_bits::ON`].
    pub fn headlights(&self) -> u8 {
        self.lights & light_bits::HEADLIGHTS
    }

    /// Anything that isn't one of the three is [`light_bits::AUTO`].
    pub fn set_headlights(&mut self, mode: u8) {
        self.lights = self.lights & !light_bits::HEADLIGHTS | if mode <= light_bits::ON { mode } else { light_bits::AUTO };
    }

    /// Rotor speed as the game takes it, 0.0..=1.0.
    pub fn rotor_speed(&self) -> f32 {
        f32::from(self.rotor) / 255.0
    }

    pub fn set_rotor_speed(&mut self, v: f32) {
        self.rotor = unit_to_u8(v);
    }

    pub fn nozzle_position(&self) -> f32 {
        f32::from(self.nozzle) / 255.0
    }

    pub fn set_nozzle_position(&mut self, v: f32) {
        self.nozzle = unit_to_u8(v);
    }

    /// Rotor health on the game's 0..1000 scale; `None` when not known.
    pub fn rotor_health(v: u8) -> Option<f32> {
        (v <= 250).then(|| f32::from(v) * 4.0)
    }

    pub fn rotor_health_to_wire(h: f32) -> u8 {
        if h.is_finite() { (h.clamp(0.0, 1000.0) / 4.0).round() as u8 } else { ROTOR_HEALTH_UNKNOWN }
    }

    /// Fit for the wire: a known gear state, no unknown bits, health on its scale, a finite cruise speed in range.
    pub fn is_valid(&self) -> bool {
        gear::valid(self.gear)
            && self.bits & !ext_bits::ALL == 0
            && (self.main_rotor <= 250 || self.main_rotor == ROTOR_HEALTH_UNKNOWN)
            && (self.tail_rotor <= 250 || self.tail_rotor == ROTOR_HEALTH_UNKNOWN)
            && light_bits::valid(self.lights)
            && self.cruise.is_finite()
            && self.cruise.abs() <= MAX_TRAIN_SPEED
    }

    /// Changed enough to be worth sending: anything but the rotor, or the rotor by more than 1/16.
    pub fn differs(&self, other: &VehicleExt) -> bool {
        let mut a = *self;
        let mut b = *other;
        let rotor = self.rotor.abs_diff(other.rotor) > 16 || (self.rotor == 0) != (other.rotor == 0) || (self.rotor == 255) != (other.rotor == 255);
        a.rotor = 0;
        b.rotor = 0;
        rotor || a != b
    }

    pub(crate) fn encode(&self, w: &mut Writer) {
        w.u8(self.gear);
        w.u8(self.rotor);
        w.u8(self.nozzle);
        w.u8(self.bits);
        w.u8(self.main_rotor);
        w.u8(self.tail_rotor);
        w.u8(self.track);
        w.u8(self.carriage);
        w.f32(self.cruise);
        w.u8(self.lights);
    }

    pub(crate) fn decode(r: &mut Reader) -> Result<Self> {
        let e = VehicleExt {
            gear: r.u8()?,
            rotor: r.u8()?,
            nozzle: r.u8()?,
            bits: r.u8()?,
            main_rotor: r.u8()?,
            tail_rotor: r.u8()?,
            track: r.u8()?,
            carriage: r.u8()?,
            cruise: r.f32()?,
            lights: r.u8()?,
        };
        if !e.is_valid() {
            return Err(Error::BadValue("vehicle ext"));
        }
        Ok(e)
    }
}

fn unit_to_u8(v: f32) -> u8 {
    if v.is_finite() { (v.clamp(0.0, 1.0) * 255.0).round() as u8 } else { 0 }
}

/// Most carriages one train may have (engine included); a carriage index past it is refused by the server.
pub const MAX_TRAIN_CARRIAGES: u8 = 32;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_has_its_length() {
        let mut e = VehicleExt { gear: gear::RETRACTED, rotor: 200, nozzle: 128, main_rotor: 250, tail_rotor: 10, track: 3, carriage: 2, cruise: -12.5, lights: light_bits::ON | light_bits::SIREN, ..Default::default() };
        e.set(ext_bits::ENGINE_ON | ext_bits::TRAIN_FORWARD, true);
        let mut w = Writer::default();
        e.encode(&mut w);
        assert_eq!(w.buf.len(), VEHICLE_EXT_LEN);
        assert_eq!(VehicleExt::decode(&mut Reader::new(&w.buf)).unwrap(), e);
    }

    #[test]
    fn bad_values_are_refused() {
        let bad = [
            VehicleExt { gear: 5, ..Default::default() },
            VehicleExt { bits: 0x80, ..Default::default() },
            VehicleExt { main_rotor: 251, ..Default::default() },
            VehicleExt { cruise: f32::NAN, ..Default::default() },
            VehicleExt { cruise: 500.0, ..Default::default() },
            VehicleExt { lights: 3, ..Default::default() },
            VehicleExt { lights: 0x80, ..Default::default() },
        ];
        for e in bad {
            let mut w = Writer::default();
            e.encode(&mut w);
            assert_eq!(VehicleExt::decode(&mut Reader::new(&w.buf)), Err(Error::BadValue("vehicle ext")), "{e:?}");
        }
    }

    #[test]
    fn lights_and_siren_are_independent_and_worth_sending() {
        let mut x = VehicleExt::default();
        x.set_headlights(light_bits::ON);
        x.set_light(light_bits::LEFT | light_bits::RIGHT, true);
        x.set_light(light_bits::SIREN, true);
        assert!(x.is_valid() && x.differs(&VehicleExt::default()));
        assert!(x.lit(light_bits::LEFT) && x.lit(light_bits::LEFT | light_bits::RIGHT) && !x.lit(light_bits::SIREN | light_bits::SIREN_MUTED));
        x.set_light(light_bits::RIGHT, false);
        x.set_headlights(light_bits::OFF);
        assert_eq!(x.lights, light_bits::OFF | light_bits::LEFT | light_bits::SIREN);
        x.set_headlights(7);
        assert_eq!(x.headlights(), light_bits::AUTO);
        assert!(x.is_valid());
    }

    #[test]
    fn classes_map_to_fivem_names_and_back() {
        for name in ["automobile", "bike", "boat", "heli", "plane", "submarine", "trailer", "train"] {
            let c = veh_class::from_fivem_name(name).unwrap();
            assert_eq!(veh_class::fivem_name(c), Some(name));
        }
        assert_eq!(veh_class::from_fivem_name("spaceship"), None);
        assert_eq!(veh_class::fivem_name(veh_class::UNKNOWN), None);
        assert!(veh_class::is_aircraft(veh_class::BLIMP) && !veh_class::is_aircraft(veh_class::BOAT));
        assert!(veh_class::is_boat(10) && veh_class::is_train(13));
    }

    #[test]
    fn small_rotor_changes_are_not_worth_sending_but_starting_and_stopping_are() {
        let a = VehicleExt { rotor: 100, ..Default::default() };
        assert!(!a.differs(&VehicleExt { rotor: 110, ..a }));
        assert!(a.differs(&VehicleExt { rotor: 130, ..a }));
        assert!(VehicleExt { rotor: 5, ..a }.differs(&VehicleExt { rotor: 0, ..a }));
        assert!(VehicleExt { rotor: 250, ..a }.differs(&VehicleExt { rotor: 255, ..a }));
        assert!(a.differs(&VehicleExt { gear: gear::CLOSING, ..a }));
        assert_eq!(gear::settled(gear::CLOSING), gear::RETRACTED);
        assert_eq!(VehicleExt::rotor_health(VehicleExt::rotor_health_to_wire(733.0)), Some(732.0));
        assert_eq!(VehicleExt::rotor_health(ROTOR_HEALTH_UNKNOWN), None);
    }
}
