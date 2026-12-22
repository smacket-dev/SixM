//! SixM v0.2 (protocol 18): script fires and particle effects on the wire (docs/protocol.md "Explosions, fire
//! and effects").
//!
//! Explosions keep protocol 7's [`crate::Event::Explosion`]; protocol 18 adds [`crate::explosion_flags::SERVER`]
//! for explosions a server script made (`AddExplosion` on the server). Fires and networked particle effects are
//! new reliable events: the server numbers fires per world, keeps them for players who come later, and runs
//! `fireEvent` and `ptFxEvent` handlers (cancelable) before relaying what players' games start.

/// Most child flames a script fire may spread (GTA's `START_SCRIPT_FIRE` takes 0 to 25).
pub const MAX_FIRE_CHILDREN: u8 = 25;
/// Largest radius of a `FireClear` (`StopFireInRange`), in metres.
pub const MAX_FIRE_CLEAR_RADIUS: f32 = 500.0;
/// Largest particle effect scale accepted on the wire.
pub const MAX_PTFX_SCALE: f32 = 100.0;

/// Bits of [`crate::Event::Ptfx`]'s `flags`.
pub mod ptfx_flags {
    /// A looped effect: it plays until a `PtfxStop` (or its owner leaves). Else a one-shot.
    pub const LOOPED: u8 = 1;
    /// Attached to entity `entity`; `pos` is the offset from it.
    pub const ON_ENTITY: u8 = 2;
    pub const ALL: u8 = LOOPED | ON_ENTITY;
}

/// Bits of [`crate::Event::Ptfx`]'s `axis`: the effect is mirrored on these axes (FiveM's `xAxis`, `yAxis`,
/// `zAxis` arguments).
pub mod ptfx_axis {
    pub const X: u8 = 1;
    pub const Y: u8 = 2;
    pub const Z: u8 = 4;
    pub const ALL: u8 = X | Y | Z;
}

/// Whether `r` is a radius a `FireClear` may carry.
pub fn valid_clear_radius(r: f32) -> bool {
    r.is_finite() && (0.0..=MAX_FIRE_CLEAR_RADIUS).contains(&r)
}

/// Whether `s` is a scale a `Ptfx` may carry.
pub fn valid_ptfx_scale(s: f32) -> bool {
    s.is_finite() && (0.0..=MAX_PTFX_SCALE).contains(&s)
}
