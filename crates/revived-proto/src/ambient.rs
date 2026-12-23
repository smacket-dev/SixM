//! B99/A80: ambient world sync. The host's client reports the traffic and pedestrians near the players;
//! the server relays to each other player the ones within [`AMBIENT_RADIUS_M`] of them
//! (docs/protocol.md "Ambient sync").

use crate::codec::{Error, Reader, Result, Writer};

/// What an ambient entity is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum AmbientKind {
    #[default]
    Vehicle = 0,
    Ped = 1,
}

impl AmbientKind {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Vehicle),
            1 => Some(Self::Ped),
            _ => None,
        }
    }
}

/// `AmbientEntity.flags` bits.
pub mod ambient_flags {
    /// A vehicle has a driver (the receiver seats a driver ped, or lets it roll).
    pub const DRIVEN: u8 = 1 << 0;
    /// A ped is dead / a vehicle is wrecked.
    pub const DEAD: u8 = 1 << 1;
    /// Police, so the receiver can pick a police model if it has none (A80).
    pub const POLICE: u8 = 1 << 2;
    /// B116 (A101): a parked vehicle (no driver, not moving), so the receiver can match one of its own.
    /// Bits 3..5 are left free for moving-entity flags.
    pub const PARKED: u8 = 1 << 6;
}

/// One ambient vehicle or ped as the host's game sees it.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct AmbientEntity {
    /// The host's handle for it, stable while it exists (the receiver keys its copy on it).
    pub key: u16,
    pub kind: AmbientKind,
    /// Model hash (low 32 bits).
    pub model: u32,
    /// World metres.
    pub pos: [f64; 3],
    /// Quaternion (x, y, z, w) of a yaw: z and w. The client puts whole numbers below 2^24 in x and y instead (a ped's
    /// activity, a vehicle's look; docs/protocol.md "Ambient sync"), so those two travel exactly.
    pub rot: [f32; 4],
    /// m/s.
    pub vel: [f32; 3],
    pub flags: u8,
}

/// Bytes per entity on the wire (60 before protocol 30).
pub const AMBIENT_ENTITY_LEN: usize = 38;
/// Most entities in one `Ambient` message (24 × 38 + 9 = 921 bytes, leaving room for reliable events; 12 before
/// protocol 30).
pub const MAX_AMBIENT_PER_MSG: usize = 24;
/// Steps per unit of a rotation's z and w, and per m/s of speed (up to 512 m/s each way).
const ROT: f32 = 32767.0;
const VEL: f32 = 64.0;
/// SixM v0.2: the `AmbientHost` id no player has (players are 1..=[`crate::MAX_PLAYERS`]). The server sends it to every player in a
/// routing bucket whose population a script turned off (`SetRoutingBucketPopulationEnabled`): the player's game
/// makes no NPCs or traffic of its own and clears what it has near it, as when it follows a host, and nothing
/// arrives from one. Older clients treat it as "another player hosts" and do the same, so this is no protocol
/// change.
pub const AMBIENT_POPULATION_OFF: u8 = 0xFF;
/// The server sends each player the ambient entities within this distance of them.
pub const AMBIENT_RADIUS_M: f64 = 150.0;

impl AmbientEntity {
    /// Since protocol 30 the position travels as f32 (within 1 mm anywhere on the map), and the yaw and speed as
    /// 16-bit steps.
    pub fn encode(&self, w: &mut Writer) {
        // Steps can't say "not a number": the position says it for the rest, so the receiver still refuses the entity.
        let pos = if self.is_finite() { self.pos.map(|v| v as f32) } else { [f32::NAN; 3] };
        w.u16(self.key);
        w.u8(self.kind as u8);
        w.u32(self.model);
        w.f32s(&pos);
        w.f32s(&[self.rot[0], self.rot[1]]);
        for v in [self.rot[2], self.rot[3]] {
            w.u16((v * ROT).round() as i16 as u16);
        }
        for v in self.vel {
            w.u16((v * VEL).round() as i16 as u16);
        }
        w.u8(self.flags);
    }

    pub fn decode(r: &mut Reader) -> Result<Self> {
        Ok(Self {
            key: r.u16()?,
            kind: AmbientKind::from_u8(r.u8()?).ok_or(Error::BadValue("ambient kind"))?,
            model: r.u32()?,
            pos: r.f32s::<3>()?.map(f64::from),
            rot: [r.f32()?, r.f32()?, step(r)? / ROT, step(r)? / ROT],
            vel: [step(r)? / VEL, step(r)? / VEL, step(r)? / VEL],
            flags: r.u8()?,
        })
    }

    pub fn is_finite(&self) -> bool {
        self.pos.iter().all(|v| v.is_finite())
            && self.rot.iter().chain(self.vel.iter()).all(|v| v.is_finite())
    }
}

fn step(r: &mut Reader) -> Result<f32> {
    Ok(f32::from(r.u16()? as i16))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entity_round_trips_at_its_stated_size() {
        let e = AmbientEntity {
            key: 513,
            kind: AmbientKind::Ped,
            model: 0xDEAD_BEEF,
            pos: [-1000.5, 2000.25, 12.0],
            rot: [16_777_215.0, 65_535.0, -1.0, 16384.0 / 32767.0],
            vel: [1.0, 2.0, 0.0],
            flags: ambient_flags::POLICE,
        };
        let mut w = Writer::default();
        e.encode(&mut w);
        assert_eq!(w.buf.len(), AMBIENT_ENTITY_LEN);
        let mut r = Reader::new(&w.buf);
        assert_eq!(AmbientEntity::decode(&mut r).unwrap(), e);
        let parked = AmbientEntity { kind: AmbientKind::Vehicle, flags: ambient_flags::PARKED, ..e };
        let mut wp = Writer::default();
        parked.encode(&mut wp);
        assert_eq!(AmbientEntity::decode(&mut Reader::new(&wp.buf)).unwrap(), parked);
        // Between steps: near enough. Not a number, in any field: still not one when it arrives.
        let sent = |e: AmbientEntity| {
            let mut w = Writer::default();
            e.encode(&mut w);
            AmbientEntity::decode(&mut Reader::new(&w.buf)).unwrap()
        };
        let e2 = AmbientEntity { pos: [-9123.456_789, 8000.123_4, 71.3], rot: [0.1, -0.2, 0.3, 0.927], vel: [51.234, -0.01, 9e9], ..e };
        let got = sent(e2);
        assert!((0..3).all(|i| (got.pos[i] - e2.pos[i]).abs() < 0.001) && (0..4).all(|i| (got.rot[i] - e2.rot[i]).abs() < 0.0001));
        assert!((got.vel[0] - 51.234).abs() < 0.01 && got.vel[2] < 512.0, "{:?}", got.vel);
        assert!(!sent(AmbientEntity { rot: [f32::NAN; 4], ..e }).is_finite() && !sent(AmbientEntity { vel: [0.0, f32::INFINITY, 0.0], ..e }).is_finite());
        w.buf[2] = 9;
        assert_eq!(AmbientEntity::decode(&mut Reader::new(&w.buf)), Err(Error::BadValue("ambient kind")));
    }
}
