//! SixM v0.2 (protocol 15): script sounds other players hear (docs/protocol.md "Sounds", docs/sixm/sounds.md).
//!
//! A client script that plays a sound with the network flag set (`PlaySoundFromCoord`, `PlaySoundFromEntity`)
//! sends [`crate::Event::SoundPlay`]; the server keeps it while it plays and sends it to the players of the same
//! routing bucket who are within its range, starting it for players who come into range and stopping it for those
//! who leave. [`crate::Event::SoundStop`] ends it (the script stopped it, it finished, or the id was released).
//! Sounds are named the way the game names them: a sound name and its sound set (`audioRef`), which may be empty.

use crate::codec::{Error, Reader, Result, Writer};
use crate::entity::NetId;

/// Longest sound name or sound set name, in bytes.
pub const MAX_SOUND_NAME: usize = 64;
/// Longest range a sound may ask for, in metres. Farther hearers are culled anyway.
pub const MAX_SOUND_RANGE: f32 = 500.0;
/// The range of a sound that asks for 0 ("the game's default"), in metres.
pub const DEFAULT_SOUND_RANGE: f32 = 60.0;
/// Highest coordinate magnitude a sound may be placed at, in metres (well past any map edge).
pub const MAX_SOUND_COORD: f32 = 100_000.0;

/// Where a networked sound plays.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SoundAt {
    /// A fixed point (`PlaySoundFromCoord`, or an entity other players can't name).
    Coord([f32; 3]),
    /// On a player's ped. c→s the sender's own; s→c `pos` is where the server last saw that player.
    Player { id: u8, pos: [f32; 3] },
    /// On a network entity. `pos` is where the sender saw it; s→c where the server last knew it.
    Entity { net: NetId, pos: [f32; 3] },
}

impl SoundAt {
    /// The place to measure range from (and to play at when the receiver can't find the ped or entity).
    pub fn pos(&self) -> [f32; 3] {
        match *self {
            SoundAt::Coord(p) | SoundAt::Player { pos: p, .. } | SoundAt::Entity { pos: p, .. } => p,
        }
    }

    /// The same anchor at another place.
    pub fn at(self, pos: [f32; 3]) -> Self {
        match self {
            SoundAt::Coord(_) => SoundAt::Coord(pos),
            SoundAt::Player { id, .. } => SoundAt::Player { id, pos },
            SoundAt::Entity { net, .. } => SoundAt::Entity { net, pos },
        }
    }

    pub(crate) fn encode(&self, w: &mut Writer) {
        match self {
            SoundAt::Coord(p) => {
                w.u8(1);
                w.f32s(p);
            }
            SoundAt::Player { id, pos } => {
                w.u8(2);
                w.u8(*id);
                w.f32s(pos);
            }
            SoundAt::Entity { net, pos } => {
                w.u8(3);
                net.encode(w);
                w.f32s(pos);
            }
        }
    }

    pub(crate) fn decode(r: &mut Reader) -> Result<Self> {
        let at = match r.u8()? {
            1 => SoundAt::Coord(r.f32s()?),
            2 => SoundAt::Player { id: r.u8()?, pos: r.f32s()? },
            3 => SoundAt::Entity { net: NetId::decode(r)?, pos: r.f32s()? },
            _ => return Err(Error::BadValue("sound anchor")),
        };
        if !valid_pos(at.pos()) {
            return Err(Error::BadValue("sound place"));
        }
        Ok(at)
    }
}

/// A place a sound may be at: finite and inside [`MAX_SOUND_COORD`].
pub fn valid_pos(p: [f32; 3]) -> bool {
    p.iter().all(|c| c.is_finite() && c.abs() <= MAX_SOUND_COORD)
}

/// A range a sound may ask for: 0 (default) to [`MAX_SOUND_RANGE`].
pub fn valid_range(r: f32) -> bool {
    r.is_finite() && (0.0..=MAX_SOUND_RANGE).contains(&r)
}

/// The range a sound is heard in: its own, or [`DEFAULT_SOUND_RANGE`] for 0.
pub fn effective_range(r: f32) -> f32 {
    if r > 0.0 {
        r.min(MAX_SOUND_RANGE)
    } else {
        DEFAULT_SOUND_RANGE
    }
}
