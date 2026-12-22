//! SixM v0.2 (protocol 13): scripted animations, scenarios and attachments (docs/sixm/animations.md).
//!
//! Scripts start an animation (`TaskPlayAnim`), a scenario (`TaskStartScenarioInPlace`) or attach one entity to
//! another (`AttachEntityToEntity`) on their own game; the game client reports it, the server checks it, keeps
//! what lasts and passes it on to everyone else in the routing bucket, and replays what still holds to players
//! who arrive later. Server scripts can start the same things on any player's ped.
//!
//! An entity on the wire is an [`EntityRef`]: a player's ped, a network entity, or a *prop*: an object a
//! player's game made for itself (a phone, a box, a cigarette) that no network ID names. Receivers make their
//! own copy of a prop from its model while it is attached, and remove it when it is detached or its owner
//! leaves.

use crate::codec::{Error, Reader, Result, Writer};
use crate::NetId;

/// Longest animation dictionary, clip or scenario name, in bytes (ASCII).
pub const MAX_ANIM_NAME: usize = 64;
/// Most props one player may have attached at once.
pub const MAX_PROPS_PER_PLAYER: usize = 32;
/// Most animations a ped plays at once (one full-body task and upper-body ones over it).
pub const MAX_ANIMS_PER_PED: usize = 4;
/// Farthest an attachment offset may be from its bone, in metres.
pub const MAX_ATTACH_OFFSET: f32 = 50.0;
/// Highest playback rate.
pub const MAX_ANIM_RATE: f32 = 10.0;

/// `TaskPlayAnim` flags SixM looks at (FiveM's documented animation flags; the rest pass through untouched).
pub mod anim_flags {
    /// Loops until stopped.
    pub const LOOP: u32 = 1;
    /// Stays on the last frame until stopped.
    pub const HOLD_LAST_FRAME: u32 = 2;
    /// Upper body only: plays over the ped's task instead of replacing it.
    pub const UPPERBODY: u32 = 16;
    /// The player keeps control while it plays.
    pub const ENABLE_PLAYER_CONTROL: u32 = 32;
}

/// Bits of [`crate::Event::Scenario`]'s `flags`.
pub mod scenario_flags {
    /// The ped walks to `pos` and `heading` first (`TaskStartScenarioAtPosition`); else it starts where it is.
    pub const AT_POSITION: u8 = 1;
    /// Plays the scenario's enter animation (`playEnterAnim`).
    pub const PLAY_ENTER: u8 = 2;
}

/// Bits of [`crate::Event::Attach`]'s `flags`, named as `AttachEntityToEntity`'s arguments.
pub mod attach_flags {
    pub const SOFT_PINNING: u8 = 1;
    pub const COLLISION: u8 = 2;
    pub const IS_PED: u8 = 4;
    pub const FIXED_ROT: u8 = 8;
}

/// Bits of [`crate::Event::Detach`]'s `flags`, named as `DetachEntity`'s arguments.
pub mod detach_flags {
    pub const DYNAMIC: u8 = 1;
    pub const COLLISION: u8 = 2;
}

/// [`crate::Event::TaskClear`]'s `how`.
pub mod clear_how {
    /// `ClearPedTasks`: the ped blends out of what it does.
    pub const TASKS: u8 = 0;
    /// `ClearPedTasksImmediately`: at once.
    pub const IMMEDIATELY: u8 = 1;
    /// `ClearPedSecondaryTask`: only upper-body animations stop.
    pub const SECONDARY: u8 = 2;
}

/// An entity the animation events name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum EntityRef {
    /// Player `id`'s ped.
    Player(u8),
    /// A network entity.
    Net(NetId),
    /// Prop `key` of player `owner`'s game: an object only that game made, of `model` (64-bit GTA VI hash).
    /// `key` is the owner's choice, 1 or more; a receiver's copy is made from `model`.
    Prop { owner: u8, key: u16, model: u64 },
}

impl EntityRef {
    /// The player whose game this entity is (a player's ped, a prop); `None` for network entities.
    pub fn player(self) -> Option<u8> {
        match self {
            EntityRef::Player(id) => Some(id),
            EntityRef::Prop { owner, .. } => Some(owner),
            EntityRef::Net(_) => None,
        }
    }

    /// The same entity with any model left out, to compare props by owner and key alone.
    pub fn key(self) -> EntityRef {
        match self {
            EntityRef::Prop { owner, key, .. } => EntityRef::Prop { owner, key, model: 0 },
            other => other,
        }
    }

    pub(crate) fn encode(self, w: &mut Writer) {
        match self {
            EntityRef::Player(id) => {
                w.u8(1);
                w.u8(id);
            }
            EntityRef::Net(net) => {
                w.u8(2);
                net.encode(w);
            }
            EntityRef::Prop { owner, key, model } => {
                w.u8(3);
                w.u8(owner);
                w.u16(key);
                w.u64(model);
            }
        }
    }

    pub(crate) fn decode(r: &mut Reader) -> Result<Self> {
        Ok(match r.u8()? {
            1 => EntityRef::Player(r.u8()?),
            2 => EntityRef::Net(NetId::decode(r)?),
            3 => {
                let (owner, key, model) = (r.u8()?, r.u16()?, r.u64()?);
                if key == 0 || model == 0 {
                    return Err(Error::BadValue("prop"));
                }
                EntityRef::Prop { owner, key, model }
            }
            _ => return Err(Error::BadValue("entity ref")),
        })
    }
}

/// Whether `s` is a name the animation events carry: 1 to [`MAX_ANIM_NAME`] bytes of printable ASCII.
pub fn valid_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_ANIM_NAME && s.bytes().all(|b| (0x21..0x7f).contains(&b))
}

pub(crate) fn name(r: &mut Reader, empty_ok: bool) -> Result<String> {
    let s = r.str(MAX_ANIM_NAME)?;
    if (s.is_empty() && empty_ok) || valid_name(&s) {
        Ok(s)
    } else {
        Err(Error::BadValue("anim name"))
    }
}

pub(crate) fn finite<const N: usize>(v: [f32; N], what: &'static str) -> Result<[f32; N]> {
    if v.iter().all(|x| x.is_finite()) {
        Ok(v)
    } else {
        Err(Error::BadValue(what))
    }
}
