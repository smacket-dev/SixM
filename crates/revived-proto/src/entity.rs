//! SixM v0.2: server-issued network IDs (docs/protocol.md "Network entities").
//!
//! A [`NetId`] names one networked entity for its whole life. `index` is a slot the server hands out;
//! `gen` is that slot's lifetime generation, raised every time the slot is freed, so an id that outlived
//! its entity never matches the slot's next occupant. Neither is a game handle: each game maps the id to
//! its own local entity. `epoch` counts the entity's owners: it rises on every owner change, and an owner
//! stamps each write with the epoch it was given, so a write delayed past a migration is recognisably old.

use crate::codec::{Error, Reader, Result, Writer};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct NetId {
    /// Slot, 1..=[`MAX_NET_ENTITIES`]. 0 is "no entity" and never valid on the wire.
    pub index: u16,
    /// The slot's lifetime generation, never 0.
    pub gen: u16,
}

impl NetId {
    pub const NONE: NetId = NetId { index: 0, gen: 0 };

    pub fn is_none(self) -> bool {
        self.index == 0
    }

    /// SixM v0.4: the id as scripts see it (`NetworkGetNetworkIdFromEntity`): `gen << 16 | index`, so a
    /// script's stale id never names the slot's next entity. 0 is no entity.
    pub fn to_script(self) -> i64 {
        if self.is_none() {
            return 0;
        }
        i64::from(self.gen) << 16 | i64::from(self.index)
    }

    /// The inverse of [`NetId::to_script`]; `None` for 0 and for values no server issues.
    pub fn from_script(v: i64) -> Option<NetId> {
        let v = u32::try_from(v).ok()?;
        let id = NetId { index: (v & 0xffff) as u16, gen: (v >> 16) as u16 };
        (id.index != 0 && id.gen != 0 && id.index as usize <= MAX_NET_ENTITIES).then_some(id)
    }

    pub(crate) fn encode(self, w: &mut Writer) {
        w.u16(self.index);
        w.u16(self.gen);
    }

    pub(crate) fn decode(r: &mut Reader) -> Result<Self> {
        let id = NetId { index: r.u16()?, gen: r.u16()? };
        if id.index == 0 || id.gen == 0 || id.index as usize > MAX_NET_ENTITIES {
            return Err(Error::BadValue("net id"));
        }
        Ok(id)
    }
}

impl std::fmt::Display for NetId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.index, self.gen)
    }
}

/// Most networked entities one world holds at once (the highest slot index).
pub const MAX_NET_ENTITIES: usize = 4096;
/// Most writes in one [`crate::Message::Entities`] (16 x 60 bytes + 9 fits beside the 20-byte header).
pub const MAX_WRITES_PER_MSG: usize = 16;
/// [`EntityWrite::health`] of a write that doesn't know it: the server placed an entity no owner has written yet.
/// Receivers leave the health as it is.
pub const HEALTH_UNKNOWN: u16 = u16::MAX;
/// Bytes one [`EntityWrite`] takes on the wire.
pub const ENTITY_WRITE_LEN: usize = 60;

/// What kind of entity a network id names. Unknown values are refused on decode.
pub mod net_kind {
    pub const VEHICLE: u8 = 1;
    pub const PED: u8 = 2;
    pub const OBJECT: u8 = 3;
    pub const MAX: u8 = OBJECT;
}

/// Why the server refused a `NetCreate` (`Event::NetRefused::why`).
pub mod net_refuse {
    /// The world holds [`super::MAX_NET_ENTITIES`] entities (or every free slot is still cooling down).
    pub const WORLD_FULL: u8 = 1;
    /// The sender owns its per-player limit already.
    pub const OWNER_LIMIT: u8 = 2;
    /// A bad kind or a position that isn't finite.
    pub const BAD_VALUE: u8 = 3;
    /// SixM v0.4: the routing bucket's entity lockdown mode (`SetRoutingBucketEntityLockdownMode`) forbids
    /// players creating entities there. Older clients read it as an unknown reason.
    pub const LOCKDOWN: u8 = 4;
}

/// One owner write: the entity's state as its owner's game has it. c→s from the owner, s→c relayed to
/// everyone else in the world with the epoch the server accepted it under.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct EntityWrite {
    pub net: NetId,
    /// The ownership epoch the writer was given in `NetSpawn` or `NetOwner`.
    pub epoch: u16,
    pub pos: [f64; 3],
    /// Orientation quaternion (x, y, z, w).
    pub rot: [f32; 4],
    /// m/s.
    pub vel: [f32; 3],
    /// The title's health value, clamped to 0..=65534, or [`HEALTH_UNKNOWN`].
    pub health: u16,
}

/// The furthest an entity may be from the origin on any axis (m), and the fastest it may go (m/s; twice the limit for
/// aircraft).
const MAX_COORDINATE: f64 = 50_000.0;
const MAX_SPEED: f64 = 500.0;

/// Whether a place is a number inside any map.
pub fn in_world(pos: [f64; 3]) -> bool {
    pos.iter().all(|c| c.abs() <= MAX_COORDINATE) // false for NaN
}

impl EntityWrite {
    pub fn is_finite(&self) -> bool {
        self.pos.iter().all(|c| c.is_finite()) && self.rot.iter().all(|c| c.is_finite()) && self.vel.iter().all(|c| c.is_finite())
    }

    /// Finite, inside any map and no faster than anything goes: what a game can be given. Players' writes are
    /// other games' input.
    pub fn is_sane(&self) -> bool {
        self.is_finite() && in_world(self.pos) && self.vel.iter().map(|c| f64::from(*c).powi(2)).sum::<f64>() <= MAX_SPEED * MAX_SPEED
    }

    pub(crate) fn encode(&self, w: &mut Writer) {
        self.net.encode(w);
        w.u16(self.epoch);
        w.f64s(&self.pos);
        w.f32s(&self.rot);
        w.f32s(&self.vel);
        w.u16(self.health);
    }

    pub(crate) fn decode(r: &mut Reader) -> Result<Self> {
        Ok(EntityWrite { net: NetId::decode(r)?, epoch: r.u16()?, pos: r.f64s()?, rot: r.f32s()?, vel: r.f32s()?, health: r.u16()? })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn write_length_matches_constant_and_round_trips() {
        let e = EntityWrite { net: NetId { index: 7, gen: 3 }, epoch: 2, pos: [1.0, -2.0, 3.5], rot: [0.0, 0.0, 0.0, 1.0], vel: [4.0, 0.0, 0.0], health: 900 };
        let mut w = Writer::default();
        e.encode(&mut w);
        assert_eq!(w.buf.len(), ENTITY_WRITE_LEN);
        assert_eq!(EntityWrite::decode(&mut Reader::new(&w.buf)).unwrap(), e);
    }

    #[test]
    fn invalid_ids_are_refused() {
        for (index, gen) in [(0u16, 1u16), (1, 0), (MAX_NET_ENTITIES as u16 + 1, 1)] {
            let mut w = Writer::default();
            NetId { index, gen }.encode(&mut w);
            assert_eq!(NetId::decode(&mut Reader::new(&w.buf)), Err(Error::BadValue("net id")), "{index}:{gen}");
        }
    }

    #[test]
    fn script_ids_round_trip_and_refuse_what_no_server_issues() {
        let id = NetId { index: 4096, gen: u16::MAX };
        assert_eq!(NetId { index: 12, gen: 1 }.to_script(), 65_548);
        assert_eq!(NetId::from_script(id.to_script()), Some(id));
        assert_eq!(NetId::NONE.to_script(), 0);
        for bad in [0, -1, 1, 65_536, 4097 | 1 << 16, 1 << 32] {
            assert_eq!(NetId::from_script(bad), None, "{bad}");
        }
    }
}
