//! SixM v0.4 (protocol 31): what server scripts have a player's own game do (`SetEntityCoords` on its ped,
//! `SetPlayerModel`, `TaskWarpPedIntoVehicle`...; docs/sixm/player-control.md).
//!
//! The server sends each order to that player only, reliably and in order, under a revision that rises. The game
//! carries them out one after the other. Every state it sends names the newest order that is behind it
//! ([`crate::Message::State`]'s `order_rev`), so the server can tell a place from before a teleport from one after it.
//! An order the game can't carry out is behind it too, and [`crate::Event::PlayerOrderRefused`] says why.

use crate::codec::{Error, Reader, Result, Writer};
use crate::NetId;

/// How far from the origin an order may move a player on any axis, in metres.
pub const MAX_ORDER_COORD: f64 = 1.0e6;
/// The fastest velocity an order may give, in m/s.
pub const MAX_ORDER_SPEED: f32 = 500.0;
/// Longest reason in a refusal, in bytes.
pub const MAX_ORDER_WHY: usize = 120;
/// The driver's seat, as FiveM numbers seats; 0 is the front passenger's.
pub const DRIVER_SEAT: i8 = -1;
pub const MAX_SEAT: i8 = 15;

/// Why a game didn't carry an order out.
pub mod refuse {
    /// This game can't: it won't be able to later in the session either.
    pub const OFF: u8 = 1;
    /// Not now: the player is dead, for example.
    pub const NOT_NOW: u8 = 2;
    /// The game tried and it didn't happen (no such model, the place didn't load).
    pub const FAILED: u8 = 3;
}

/// One thing a player's game does for a server script.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PlayerOrder {
    Coords { pos: [f64; 3] },
    /// Degrees, 0..360.
    Heading { degrees: f32 },
    Freeze { on: bool },
    /// Metres a second.
    Velocity { vel: [f32; 3] },
    Model { model: u32 },
    /// Into seat `seat` ([`DRIVER_SEAT`]..=[`MAX_SEAT`]) of a network vehicle of the receiver's routing bucket.
    Warp { net: NetId, seat: i8 },
    /// Out of whatever it sits in. `flags` as FiveM's `TaskLeaveVehicle` has them.
    Leave { flags: u32 },
    /// Whether the player controls its character. `flags` as FiveM's `SetPlayerControl` has them.
    Control { on: bool, flags: u32 },
    /// The player leaves its routing bucket: warps not carried out yet name vehicles of the old one.
    ForgetWarps,
}

impl PlayerOrder {
    /// The script function behind it, for logs.
    pub fn function(&self) -> &'static str {
        match self {
            Self::Coords { .. } => "SetEntityCoords",
            Self::Heading { .. } => "SetEntityHeading",
            Self::Freeze { .. } => "FreezeEntityPosition",
            Self::Velocity { .. } => "SetEntityVelocity",
            Self::Model { .. } => "SetPlayerModel",
            Self::Warp { .. } => "TaskWarpPedIntoVehicle",
            Self::Leave { .. } => "TaskLeaveVehicle",
            Self::Control { .. } => "SetPlayerControl",
            Self::ForgetWarps => "SetPlayerRoutingBucket",
        }
    }

    /// A later order of the same kind makes an earlier one pointless.
    pub fn replaces(&self, earlier: &Self) -> bool {
        let vehicle = |o: &Self| matches!(o, Self::Warp { .. } | Self::Leave { .. });
        std::mem::discriminant(self) == std::mem::discriminant(earlier) || (vehicle(self) && vehicle(earlier))
    }

    /// In range: what [`PlayerOrder::decode`] accepts.
    pub fn valid(&self) -> bool {
        match self {
            Self::Coords { pos } => pos.iter().all(|c| c.abs() <= MAX_ORDER_COORD),
            Self::Heading { degrees } => (0.0..360.0).contains(degrees),
            Self::Velocity { vel } => vel.iter().map(|v| v * v).sum::<f32>().sqrt() <= MAX_ORDER_SPEED,
            Self::Warp { net, seat } => *net != NetId::NONE && (DRIVER_SEAT..=MAX_SEAT).contains(seat),
            Self::Freeze { .. } | Self::Model { .. } | Self::Leave { .. } | Self::Control { .. } | Self::ForgetWarps => true,
        }
    }

    pub(crate) fn encode(&self, w: &mut Writer) {
        match self {
            Self::Coords { pos } => {
                w.u8(0);
                w.f64s(pos);
            }
            Self::Heading { degrees } => {
                w.u8(1);
                w.f32(*degrees);
            }
            Self::Freeze { on } => {
                w.u8(2);
                w.u8((*on).into());
            }
            Self::Velocity { vel } => {
                w.u8(3);
                w.f32s(vel);
            }
            Self::Model { model } => {
                w.u8(4);
                w.u32(*model);
            }
            Self::Warp { net, seat } => {
                w.u8(5);
                net.encode(w);
                w.u8(*seat as u8);
            }
            Self::Leave { flags } => {
                w.u8(6);
                w.u32(*flags);
            }
            Self::Control { on, flags } => {
                w.u8(7);
                w.u8((*on).into());
                w.u32(*flags);
            }
            Self::ForgetWarps => w.u8(8),
        }
    }

    pub(crate) fn decode(r: &mut Reader) -> Result<Self> {
        let flag = |b: u8| match b {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(Error::BadValue("player order flag")),
        };
        let order = match r.u8()? {
            0 => Self::Coords { pos: [r.f64()?, r.f64()?, r.f64()?] },
            1 => Self::Heading { degrees: r.f32()? },
            2 => Self::Freeze { on: flag(r.u8()?)? },
            3 => Self::Velocity { vel: [r.f32()?, r.f32()?, r.f32()?] },
            4 => Self::Model { model: r.u32()? },
            5 => Self::Warp { net: NetId::decode(r)?, seat: r.u8()? as i8 },
            6 => Self::Leave { flags: r.u32()? },
            7 => Self::Control { on: flag(r.u8()?)?, flags: r.u32()? },
            8 => Self::ForgetWarps,
            _ => return Err(Error::BadValue("player order")),
        };
        if order.valid() {
            Ok(order)
        } else {
            Err(Error::BadValue("player order range"))
        }
    }
}

/// The revision after `rev`: 0 stands for "no order yet" and is skipped.
pub fn next_rev(rev: u16) -> u16 {
    rev.wrapping_add(1).max(1)
}

/// Whether a game that says `at` has order `rev` behind it.
pub fn reached(at: u16, rev: u16) -> bool {
    at != 0 && at.wrapping_sub(rev) < 0x8000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn revisions_wrap_past_zero() {
        assert_eq!((next_rev(0), next_rev(7), next_rev(u16::MAX)), (1, 8, 1));
        assert!(!reached(0, 1) && !reached(0, u16::MAX), "no order yet");
        assert!(reached(5, 5) && reached(6, 5) && !reached(4, 5));
        assert!(reached(1, u16::MAX) && !reached(u16::MAX, 1));
    }

    #[test]
    fn orders_out_of_range_are_refused() {
        let net = NetId { index: 1, gen: 1 };
        for bad in [
            PlayerOrder::Coords { pos: [f64::NAN, 0.0, 0.0] },
            PlayerOrder::Coords { pos: [0.0, 2.0e6, 0.0] },
            PlayerOrder::Heading { degrees: 360.0 },
            PlayerOrder::Heading { degrees: f32::NAN },
            PlayerOrder::Velocity { vel: [400.0, 400.0, 0.0] },
            PlayerOrder::Velocity { vel: [f32::INFINITY, 0.0, 0.0] },
            PlayerOrder::Warp { net, seat: -2 },
            PlayerOrder::Warp { net, seat: 16 },
            PlayerOrder::Warp { net: NetId::NONE, seat: 0 },
        ] {
            let mut w = Writer::default();
            bad.encode(&mut w);
            assert!(PlayerOrder::decode(&mut Reader::new(&w.buf)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn only_the_same_kind_replaces() {
        let (a, b) = (PlayerOrder::Coords { pos: [0.0; 3] }, PlayerOrder::Freeze { on: true });
        assert!(a.replaces(&a) && !a.replaces(&b));
        let warp = PlayerOrder::Warp { net: NetId { index: 1, gen: 1 }, seat: 0 };
        assert!(PlayerOrder::Leave { flags: 0 }.replaces(&warp) && warp.replaces(&PlayerOrder::Leave { flags: 0 }));
    }
}
