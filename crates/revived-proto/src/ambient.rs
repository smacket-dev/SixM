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
    /// Quaternion (x, y, z, w); peds use the yaw only.
    pub rot: [f32; 4],
    /// m/s.
    pub vel: [f32; 3],
    pub flags: u8,
}

/// Bytes per entity on the wire.
pub const AMBIENT_ENTITY_LEN: usize = 60;
/// Most entities in one `Ambient` message (12 × 60 + 9 = 729 bytes, leaving room for reliable events).
pub const MAX_AMBIENT_PER_MSG: usize = 12;
/// SixM v0.2: the `AmbientHost` id no player has (players are 1..=16). The server sends it to every player in a
/// routing bucket whose population a script turned off (`SetRoutingBucketPopulationEnabled`): the player's game
/// makes no NPCs or traffic of its own and clears what it has near it, as when it follows a host, and nothing
/// arrives from one. Older clients treat it as "another player hosts" and do the same, so this is no protocol
/// change.
pub const AMBIENT_POPULATION_OFF: u8 = 0xFF;
/// The server sends each player the ambient entities within this distance of them.
pub const AMBIENT_RADIUS_M: f64 = 150.0;

impl AmbientEntity {
    pub fn encode(&self, w: &mut Writer) {
        w.u16(self.key);
        w.u8(self.kind as u8);
        w.u32(self.model);
        w.f64s(&self.pos);
        w.f32s(&self.rot);
        w.f32s(&self.vel);
        w.u8(self.flags);
    }

    pub fn decode(r: &mut Reader) -> Result<Self> {
        Ok(Self {
            key: r.u16()?,
            kind: AmbientKind::from_u8(r.u8()?).ok_or(Error::BadValue("ambient kind"))?,
            model: r.u32()?,
            pos: r.f64s()?,
            rot: r.f32s()?,
            vel: r.f32s()?,
            flags: r.u8()?,
        })
    }

    pub fn is_finite(&self) -> bool {
        self.pos.iter().all(|v| v.is_finite())
            && self.rot.iter().chain(self.vel.iter()).all(|v| v.is_finite())
    }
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
            rot: [0.0, 0.0, 0.7, 0.7],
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
        w.buf[2] = 9;
        assert_eq!(AmbientEntity::decode(&mut Reader::new(&w.buf)), Err(Error::BadValue("ambient kind")));
    }
}
