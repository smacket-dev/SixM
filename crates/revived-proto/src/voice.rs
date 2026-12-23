//! SixM v0.3 (protocol 9): proximity voice on the wire (docs/protocol.md "Voice").
//!
//! Audio goes as [`crate::Message::Voice`] (unreliable: a lost frame is concealed, never resent). How a player
//! talks (its proximity range, legacy channel, listened channels and voice targets) goes as reliable events;
//! the server decides who hears each frame (server/src/voice.rs) and never trusts a client's list of
//! recipients beyond the players of its own routing bucket.

/// Largest Opus frame in one [`crate::Message::Voice`]. A 20 ms frame at 64 kbit/s is 160 bytes; this leaves
/// room for 60 ms frames and loud bursts while keeping a voice packet well under one MTU.
pub const MAX_VOICE_FRAME: usize = 400;
/// Highest voice target id (FiveM's targets are 1 to 30; 0 is normal talking).
pub const MAX_VOICE_TARGET: u8 = 30;
/// Most players one voice target names.
pub const MAX_TARGET_PLAYERS: usize = crate::MAX_PLAYERS as usize;
/// Most channels one voice target names, and most channels a player listens to.
pub const MAX_VOICE_CHANNELS: usize = 16;
/// Longest proximity range a client may ask for, in metres.
pub const MAX_VOICE_RANGE: f32 = 1000.0;
/// The proximity range a player has until it says otherwise (FiveM's documentation uses 15 m in its example).
pub const DEFAULT_VOICE_RANGE: f32 = 15.0;

/// How a receiver should play a frame: `Message::Voice::target` from the server.
pub mod voice_mode {
    /// Heard because the speaker is near: play in the world, with distance falloff.
    pub const PROXIMITY: u8 = 0;
    /// Heard through a voice target, a channel or a listened channel: play at full volume, without falloff.
    pub const DIRECT: u8 = 1;
}

/// Whether `range` is a range a client may set.
pub fn valid_range(range: f32) -> bool {
    range.is_finite() && (0.0..=MAX_VOICE_RANGE).contains(&range)
}
