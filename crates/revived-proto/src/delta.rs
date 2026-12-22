//! SixM v0.2 (protocol 20): a player's state as the change from one the receiver already holds
//! (docs/protocol.md "Snapshot deltas").
//!
//! A [`StateDelta`] is computed against a baseline: the state the receiver decoded from an earlier Snapshot it
//! acknowledged. Moving values are sent as whole steps from the baseline (steps are powers of two), so both ends
//! compute the same result to the bit. The error is at most half a step and never adds up: the sender keeps what
//! the receiver decoded, not what it meant to send, and measures the next change from that.
//!
//! Anything a delta can't express (getting in or out of a vehicle, another vehicle, a value that isn't finite or
//! jumped too far) has no delta, and the sender sends the whole state.

use crate::codec::{Error, Reader, Result, Writer};
use crate::state::{aim_from_wire, aim_to_wire};
use crate::{MoveMode, PlayerState, VehicleExt, VehicleState};

/// Steps per metre of a position: under 1 mm.
const POS: f64 = 1024.0;
/// Steps per m/s or rad/s.
const VEL: f64 = 256.0;
/// Steps per radian of heading.
const HEADING: f64 = 8192.0;
/// Steps per unit of a quaternion component.
const ROT: f64 = 16384.0;
/// Steps per unit of steering.
const STEER: f64 = 256.0;

/// Which parts follow, in this order.
mod part {
    pub const FLAGS: u16 = 1 << 0;
    pub const POS: u16 = 1 << 1;
    pub const HEADING: u16 = 1 << 2;
    pub const VEL: u16 = 1 << 3;
    pub const MOVE: u16 = 1 << 4;
    pub const MODEL: u16 = 1 << 5;
    pub const HEALTH: u16 = 1 << 6;
    pub const WEAPON: u16 = 1 << 7;
    pub const AIM: u16 = 1 << 8;
    pub const VEH_POS: u16 = 1 << 9;
    pub const VEH_ROT: u16 = 1 << 10;
    pub const VEH_VEL: u16 = 1 << 11;
    pub const VEH_ANGVEL: u16 = 1 << 12;
    pub const VEH_CONTROLS: u16 = 1 << 13;
    pub const VEH_EXT: u16 = 1 << 14;
    /// Bit 15 has no meaning yet: refused.
    pub const KNOWN: u16 = (1 << 15) - 1;
}

/// The parts of a [`PlayerState`] that changed. Steps are relative to the baseline, everything else is the new
/// value. `None` = as in the baseline.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StateDelta {
    flags: Option<u16>,
    pos: Option<[i32; 3]>,
    heading: Option<[i32; 1]>,
    vel: Option<[i32; 3]>,
    move_mode: Option<MoveMode>,
    model: Option<u32>,
    /// Health and armor.
    health: Option<[u8; 2]>,
    weapon: Option<u32>,
    /// Yaw and pitch as `PlayerState` puts them on the wire.
    aim: Option<[u16; 2]>,
    veh_pos: Option<[i32; 3]>,
    veh_rot: Option<[i32; 4]>,
    veh_vel: Option<[i32; 3]>,
    veh_angvel: Option<[i32; 3]>,
    /// Steering steps, throttle, brake.
    veh_controls: Option<(i32, u8, u8)>,
    veh_ext: Option<VehicleExt>,
}

/// Whole steps from `base` to `new`, if stepping there lands within a step of `new`.
fn steps(base: f64, new: f64, per_unit: f64) -> Option<i32> {
    let k = ((new - base) * per_unit).round();
    // NaN fails the first comparison; the second catches magnitudes where a step is below the type's precision.
    (k.abs() <= f64::from(i32::MAX) && (base + k / per_unit - new).abs() <= 1.0 / per_unit).then_some(k as i32)
}

/// `Some(None)` if nothing changed, `None` if there is no delta.
fn steps64<const N: usize>(base: &[f64; N], new: &[f64; N], per_unit: f64) -> Option<Option<[i32; N]>> {
    let mut out = [0; N];
    for i in 0..N {
        out[i] = steps(base[i], new[i], per_unit)?;
    }
    Some((out != [0; N]).then_some(out))
}

fn steps32<const N: usize>(base: &[f32; N], new: &[f32; N], per_unit: f64) -> Option<Option<[i32; N]>> {
    steps64(&base.map(f64::from), &new.map(f64::from), per_unit)
}

/// A baseline value nothing changed in stays exactly as it is.
fn step64<const N: usize>(base: &mut [f64; N], by: &Option<[i32; N]>, per_unit: f64) {
    for (v, k) in base.iter_mut().zip(by.iter().flatten()) {
        *v += f64::from(*k) / per_unit;
    }
}

fn step32<const N: usize>(base: &mut [f32; N], by: &Option<[i32; N]>, per_unit: f64) {
    for (v, k) in base.iter_mut().zip(by.iter().flatten()) {
        *v = (f64::from(*v) + f64::from(*k) / per_unit) as f32;
    }
}

fn changed<T: PartialEq>(base: T, new: T) -> Option<T> {
    (base != new).then_some(new)
}

impl StateDelta {
    /// What changed from `base` to `new`, or `None` if only the whole state can say it. Both must be
    /// [`PlayerState::as_received`].
    pub fn between(base: &PlayerState, new: &PlayerState) -> Option<Self> {
        let mut d = StateDelta {
            flags: changed(base.flags, new.flags),
            pos: steps64(&base.pos, &new.pos, POS)?,
            heading: steps32(&[base.heading], &[new.heading], HEADING)?,
            vel: steps32(&base.vel, &new.vel, VEL)?,
            move_mode: changed(base.move_mode, new.move_mode),
            model: changed(base.model, new.model),
            health: changed([base.health, base.armor], [new.health, new.armor]),
            weapon: changed(base.weapon, new.weapon),
            aim: match (base.aim, new.aim) {
                (None, None) => None,
                (Some(a), Some(b)) => changed(aim_to_wire(a), aim_to_wire(b)),
                _ => return None,
            },
            ..Default::default()
        };
        match (&base.vehicle, &new.vehicle) {
            (None, None) => {}
            (Some(a), Some(b)) => {
                let same = |v: &VehicleState| (v.model, v.veh_type, v.seat, v.colours, v.ext.is_some());
                if same(a) != same(b) {
                    return None;
                }
                d.veh_pos = steps64(&a.pos, &b.pos, POS)?;
                d.veh_rot = steps32(&a.rot, &b.rot, ROT)?;
                d.veh_vel = steps32(&a.vel, &b.vel, VEL)?;
                d.veh_angvel = steps32(&a.angvel, &b.angvel, VEL)?;
                let steer = steps(f64::from(a.steer), f64::from(b.steer), STEER)?;
                d.veh_controls = changed((0, a.throttle, a.brake), (steer, b.throttle, b.brake));
                d.veh_ext = if a.ext == b.ext { None } else { b.ext };
            }
            _ => return None,
        }
        Some(d)
    }

    /// The new state, given the baseline the delta was made against. `None` if this can't be its baseline.
    pub fn apply(&self, base: &PlayerState) -> Option<PlayerState> {
        let mut s = *base;
        s.flags = self.flags.unwrap_or(s.flags);
        step64(&mut s.pos, &self.pos, POS);
        let mut heading = [s.heading];
        step32(&mut heading, &self.heading, HEADING);
        s.heading = heading[0];
        step32(&mut s.vel, &self.vel, VEL);
        s.move_mode = self.move_mode.unwrap_or(s.move_mode);
        s.model = self.model.unwrap_or(s.model);
        [s.health, s.armor] = self.health.unwrap_or([s.health, s.armor]);
        s.weapon = self.weapon.unwrap_or(s.weapon);
        if let Some(aim) = self.aim {
            s.aim = Some(aim_from_wire(aim)).filter(|_| s.aim.is_some());
            s.aim?;
        }
        if let Some(v) = &mut s.vehicle {
            step64(&mut v.pos, &self.veh_pos, POS);
            step32(&mut v.rot, &self.veh_rot, ROT);
            step32(&mut v.vel, &self.veh_vel, VEL);
            step32(&mut v.angvel, &self.veh_angvel, VEL);
            if let Some((steer, throttle, brake)) = self.veh_controls {
                let mut st = [v.steer];
                step32(&mut st, &Some([steer]), STEER);
                (v.steer, v.throttle, v.brake) = (st[0], throttle, brake);
            }
            if self.veh_ext.is_some() {
                v.ext?;
                v.ext = self.veh_ext;
            }
        } else if self.parts() & (part::VEH_POS | part::VEH_ROT | part::VEH_VEL | part::VEH_ANGVEL | part::VEH_CONTROLS | part::VEH_EXT) != 0 {
            return None;
        }
        // The flag and the vehicle part never disagree in a decoded state, and a delta can't change the vehicle.
        (s.has(crate::flags::IN_VEHICLE) == s.vehicle.is_some()).then_some(s)
    }

    fn parts(&self) -> u16 {
        let bit = |on: bool, bit: u16| if on { bit } else { 0 };
        bit(self.flags.is_some(), part::FLAGS)
            | bit(self.pos.is_some(), part::POS)
            | bit(self.heading.is_some(), part::HEADING)
            | bit(self.vel.is_some(), part::VEL)
            | bit(self.move_mode.is_some(), part::MOVE)
            | bit(self.model.is_some(), part::MODEL)
            | bit(self.health.is_some(), part::HEALTH)
            | bit(self.weapon.is_some(), part::WEAPON)
            | bit(self.aim.is_some(), part::AIM)
            | bit(self.veh_pos.is_some(), part::VEH_POS)
            | bit(self.veh_rot.is_some(), part::VEH_ROT)
            | bit(self.veh_vel.is_some(), part::VEH_VEL)
            | bit(self.veh_angvel.is_some(), part::VEH_ANGVEL)
            | bit(self.veh_controls.is_some(), part::VEH_CONTROLS)
            | bit(self.veh_ext.is_some(), part::VEH_EXT)
    }

    /// Bytes on the wire: 2 when nothing changed.
    pub fn encoded_len(&self) -> usize {
        let all = |v: &[i32]| v.iter().map(|k| w_len(*k)).sum::<usize>();
        let some = |on: bool, n: usize| if on { n } else { 0 };
        2 + some(self.flags.is_some(), 2)
            + self.pos.map_or(0, |v| all(&v))
            + self.heading.map_or(0, |v| all(&v))
            + self.vel.map_or(0, |v| all(&v))
            + some(self.move_mode.is_some(), 1)
            + some(self.model.is_some(), 4)
            + some(self.health.is_some(), 2)
            + some(self.weapon.is_some(), 4)
            + some(self.aim.is_some(), 4)
            + self.veh_pos.map_or(0, |v| all(&v))
            + self.veh_rot.map_or(0, |v| all(&v))
            + self.veh_vel.map_or(0, |v| all(&v))
            + self.veh_angvel.map_or(0, |v| all(&v))
            + self.veh_controls.map_or(0, |(steer, ..)| w_len(steer) + 2)
            + some(self.veh_ext.is_some(), crate::VEHICLE_EXT_LEN)
    }

    pub fn encode(&self, w: &mut Writer) {
        w.u16(self.parts());
        if let Some(f) = self.flags {
            w.u16(f);
        }
        put_steps(w, &self.pos);
        put_steps(w, &self.heading);
        put_steps(w, &self.vel);
        if let Some(m) = self.move_mode {
            w.u8(m as u8);
        }
        if let Some(m) = self.model {
            w.u32(m);
        }
        if let Some(h) = &self.health {
            w.bytes(h);
        }
        if let Some(h) = self.weapon {
            w.u32(h);
        }
        if let Some([yaw, pitch]) = self.aim {
            w.u16(yaw);
            w.u16(pitch);
        }
        put_steps(w, &self.veh_pos);
        put_steps(w, &self.veh_rot);
        put_steps(w, &self.veh_vel);
        put_steps(w, &self.veh_angvel);
        if let Some((steer, throttle, brake)) = self.veh_controls {
            put_steps(w, &Some([steer]));
            w.u8(throttle);
            w.u8(brake);
        }
        if let Some(e) = &self.veh_ext {
            e.encode(w);
        }
    }

    pub fn decode(r: &mut Reader) -> Result<Self> {
        let parts = r.u16()?;
        if parts & !part::KNOWN != 0 {
            return Err(Error::BadValue("delta parts"));
        }
        let has = |bit: u16| parts & bit != 0;
        // Struct fields are read in the order written here, which is the wire order.
        Ok(StateDelta {
            flags: if has(part::FLAGS) { Some(state_flags(r.u16()?)?) } else { None },
            pos: get_steps(r, has(part::POS))?,
            heading: get_steps(r, has(part::HEADING))?,
            vel: get_steps(r, has(part::VEL))?,
            move_mode: if has(part::MOVE) { Some(MoveMode::from_u8(r.u8()?).ok_or(Error::BadValue("move"))?) } else { None },
            model: if has(part::MODEL) { Some(r.u32()?) } else { None },
            health: if has(part::HEALTH) { Some(r.array()?) } else { None },
            weapon: if has(part::WEAPON) { Some(r.u32()?) } else { None },
            aim: if has(part::AIM) { Some([r.u16()?, r.u16()?]) } else { None },
            veh_pos: get_steps(r, has(part::VEH_POS))?,
            veh_rot: get_steps(r, has(part::VEH_ROT))?,
            veh_vel: get_steps(r, has(part::VEH_VEL))?,
            veh_angvel: get_steps(r, has(part::VEH_ANGVEL))?,
            veh_controls: if has(part::VEH_CONTROLS) { Some((get_step(r)?, r.u8()?, r.u8()?)) } else { None },
            veh_ext: if has(part::VEH_EXT) { Some(VehicleExt::decode(r)?) } else { None },
        })
    }
}

/// The bits that only describe a full state's layout have no place in a delta.
fn state_flags(f: u16) -> Result<u16> {
    use crate::flags::{AIM_DIR, VEH_COLOURS, VEH_EXT};
    if f & (VEH_COLOURS | AIM_DIR | VEH_EXT) != 0 {
        return Err(Error::BadValue("delta flags"));
    }
    Ok(f)
}

/// Small steps either way take one byte (zigzag, then 7 bits per byte, low bits first).
fn zigzag(k: i32) -> u32 {
    ((k << 1) ^ (k >> 31)) as u32
}

fn w_len(k: i32) -> usize {
    crate::codec::varint_len(zigzag(k))
}

fn put_steps<const N: usize>(w: &mut Writer, v: &Option<[i32; N]>) {
    for k in v.iter().flatten() {
        w.varint(zigzag(*k));
    }
}

fn get_step(r: &mut Reader) -> Result<i32> {
    let z = r.varint()?;
    Ok((z >> 1) as i32 ^ -((z & 1) as i32))
}

fn get_steps<const N: usize>(r: &mut Reader, present: bool) -> Result<Option<[i32; N]>> {
    if !present {
        return Ok(None);
    }
    let mut out = [0; N];
    for k in &mut out {
        *k = get_step(r)?;
    }
    Ok(Some(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flags;

    fn driver() -> PlayerState {
        let mut s = PlayerState {
            pos: [-1234.567, 6789.25, 31.0], heading: 1.5, vel: [11.0, -22.0, 0.5], move_mode: MoveMode::Run,
            model: 0xDEAD_BEEF, health: 200, armor: 50, weapon: 7, aim: Some([0.5, -0.25]), ..Default::default()
        };
        s.set_vehicle(Some(VehicleState {
            model: 42, veh_type: 1, seat: 0, pos: [-1234.5, 6789.0, 30.5], rot: [0.1, 0.2, 0.3, 0.927], vel: [11.0, -22.0, 0.5],
            angvel: [0.1, 0.2, 0.3], steer: -0.5, throttle: 255, brake: 3, colours: Some([1, 2, 3, 4]), ext: Some(VehicleExt::default()),
        }));
        s.as_received()
    }

    /// Over the wire and onto the baseline.
    fn through(base: &PlayerState, new: &PlayerState) -> (PlayerState, usize) {
        let d = StateDelta::between(base, new).expect("a delta");
        let mut w = Writer::default();
        d.encode(&mut w);
        assert_eq!(w.buf.len(), d.encoded_len());
        let mut r = Reader::new(&w.buf);
        let back = StateDelta::decode(&mut r).unwrap();
        assert_eq!((r.remaining(), &back), (0, &d));
        (back.apply(base).expect("its own baseline"), w.buf.len())
    }

    #[test]
    fn nothing_changed_is_two_bytes_and_exact() {
        for s in [PlayerState::default(), driver()] {
            assert_eq!(through(&s, &s), (s, 2));
        }
    }

    #[test]
    fn every_part_arrives_within_half_a_step() {
        let base = driver();
        let mut new = base;
        new.set(flags::AIMING, true);
        new.pos = [-1230.1, 6780.33, 31.2];
        new.heading = -1.1;
        new.vel = [12.3, -20.7, 0.0];
        new.move_mode = MoveMode::Sprint;
        (new.model, new.weapon, new.health, new.armor) = (1, 2, 3, 4);
        new.aim = Some([-3.0, 1.0]);
        let v = new.vehicle.as_mut().unwrap();
        (v.pos, v.rot) = ([-1230.0, 6780.0, 30.7], [0.0, -0.2, 0.31, -0.9]);
        (v.vel, v.angvel) = ([12.3, -20.7, 0.0], [-0.1, 0.0, 3.3]);
        (v.steer, v.throttle, v.brake) = (0.75, 1, 2);
        v.ext = Some(VehicleExt { rotor: 9, ..Default::default() });
        let new = new.as_received();
        let (got, n) = through(&base, &new);
        assert!(n < new.encoded_len(), "{n}");
        let near = |a: &[f64], b: &[f64], per: f64| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= 0.51 / per);
        let wide = |v: &[f32]| v.iter().map(|x| f64::from(*x)).collect::<Vec<_>>();
        let (gv, nv) = (got.vehicle.unwrap(), new.vehicle.unwrap());
        assert!(near(&got.pos, &new.pos, POS) && near(&gv.pos, &nv.pos, POS));
        assert!(near(&wide(&got.vel), &wide(&new.vel), VEL) && near(&wide(&gv.vel), &wide(&nv.vel), VEL));
        assert!(near(&wide(&gv.angvel), &wide(&nv.angvel), VEL) && near(&wide(&gv.rot), &wide(&nv.rot), ROT));
        assert!(near(&wide(&[got.heading, gv.steer]), &wide(&[new.heading, nv.steer]), STEER));
        assert!(near(&wide(&[got.heading]), &wide(&[new.heading]), HEADING));
        assert_eq!((got.flags, got.move_mode, got.model, got.weapon), (new.flags, new.move_mode, 1, 2));
        assert_eq!((got.health, got.armor, got.aim), (3, 4, new.aim));
        assert_eq!((gv.throttle, gv.brake, gv.ext, gv.colours), (1, 2, nv.ext, nv.colours));
    }

    #[test]
    fn rounding_never_adds_up() {
        let mut truth = driver();
        let mut held = truth;
        for i in 0..20_000 {
            truth.pos[0] += 0.0003;
            truth.vehicle.as_mut().unwrap().rot[1] += 0.000_01 * if i % 400 < 200 { 1.0 } else { -1.0 };
            held = through(&held, &truth).0;
            assert!((held.pos[0] - truth.pos[0]).abs() <= 0.51 / POS, "step {i}");
            assert!((held.vehicle.unwrap().rot[1] - truth.vehicle.unwrap().rot[1]).abs() <= 0.51 / ROT as f32, "step {i}");
        }
    }

    #[test]
    fn what_a_delta_cannot_say_has_none() {
        let base = driver();
        let with = |f: &dyn Fn(&mut PlayerState)| {
            let mut s = base;
            f(&mut s);
            StateDelta::between(&base, &s)
        };
        assert!(with(&|_| {}).is_some());
        assert_eq!(with(&|s| s.set_vehicle(None)), None);
        assert_eq!(with(&|s| s.vehicle.as_mut().unwrap().model = 1), None);
        assert_eq!(with(&|s| s.vehicle.as_mut().unwrap().seat = 1), None);
        assert_eq!(with(&|s| s.vehicle.as_mut().unwrap().colours = None), None);
        assert_eq!(with(&|s| s.vehicle.as_mut().unwrap().ext = None), None);
        assert_eq!(with(&|s| s.aim = None), None);
        assert_eq!(with(&|s| s.pos[1] = f64::NAN), None);
        assert_eq!(with(&|s| s.pos[1] = 1e15), None);
        assert_eq!(with(&|s| s.vel[1] = f32::INFINITY), None);
        assert_eq!(with(&|s| s.vehicle.as_mut().unwrap().rot[0] = f32::NAN), None);
        let mut odd = base;
        odd.heading = f32::NAN;
        assert_eq!(StateDelta::between(&odd, &base), None, "nor from a baseline that isn't finite");
        // Beyond where a step still changes the value.
        let mut far = base;
        far.vel[0] = 1e30;
        let mut farther = far;
        farther.vel[0] = 1.1e30;
        assert_eq!(StateDelta::between(&far, &farther), None);
    }

    #[test]
    fn a_delta_refuses_a_baseline_of_another_shape() {
        let base = driver();
        let mut moved = base;
        moved.vehicle.as_mut().unwrap().pos[0] += 1.0;
        let d = StateDelta::between(&base, &moved).unwrap();
        assert_eq!(d.apply(&PlayerState::default()), None);
        let mut aimed = base;
        aimed.aim = Some([1.0, 1.0]);
        let mut no_aim = base;
        no_aim.aim = None;
        assert_eq!(StateDelta::between(&base, &aimed.as_received()).unwrap().apply(&no_aim), None);
        // Flags that would claim a vehicle the baseline doesn't have.
        let d = StateDelta { flags: Some(flags::IN_VEHICLE), ..Default::default() };
        assert_eq!(d.apply(&PlayerState::default()), None);
    }

    #[test]
    fn decode_refuses_bad_parts_and_never_panics() {
        let read = |b: &[u8]| StateDelta::decode(&mut Reader::new(b));
        assert_eq!(read(&[0, 0x80]), Err(Error::BadValue("delta parts")));
        assert_eq!(read(&[1, 0, 0, 1]), Err(Error::BadValue("delta flags")), "VEH_COLOURS");
        assert_eq!(read(&[2, 0, 0xff, 0xff, 0xff, 0xff, 0x7f]), Err(Error::BadValue("varint")));
        assert_eq!(read(&[2, 0, 1, 1]), Err(Error::Short));
        assert_eq!(read(&[16, 0, 99]), Err(Error::BadValue("move")));
        // Any bytes decode to something `apply` can take, or an error.
        let mut x = 0x5EEDu64;
        let bases = [PlayerState::default(), driver()];
        for _ in 0..50_000 {
            let bytes: Vec<u8> = (0..60).map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            }).collect();
            if let Ok(d) = read(&bytes) {
                for b in &bases {
                    let _ = d.apply(b);
                }
            }
        }
    }
}
