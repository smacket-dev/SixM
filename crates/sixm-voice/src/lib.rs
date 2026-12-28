//! SixM v0.3 (protocol 9): the client side of proximity voice (docs/sixm/voice.md).
//!
//! - [`codec`]: Opus at 48 kHz mono in 20 ms frames, through `opus-rs` (pure Rust, BSD-3-Clause).
//! - [`jitter`]: per-speaker jitter buffers that reorder frames, conceal losses and drop late ones.
//! - [`mixer`]: mixes every speaker with its gain, local mute and distance falloff.
//! - [`submix`]: voice effects scripts put between a voice and the speakers, such as a radio's.
//! - [`gate`]: push-to-talk and voice activity, with a short hang so words aren't clipped.
//! - [`control`]: what scripts and the settings page change (targets, channels, ranges, volumes, mutes), shared
//!   with the net thread and the audio threads.
//! - [`engine`]: ties them to a connection: frames in from the link, frames out to it, setup events to the server.
//! - `device` (feature `device`): microphone and speakers through cpal.
//!
//! No game memory is read here: positions come from the player's own state and the server's snapshots.

pub mod codec;
pub mod control;
pub mod engine;
pub mod gate;
pub mod jitter;
pub mod mixer;
pub mod resample;
pub mod submix;
#[cfg(feature = "device")]
pub mod device;

pub use control::{Control, ControlState, InputMode};
pub use engine::VoiceEngine;

/// Sample rate of everything inside: capture is resampled to it, playback from it.
pub const SAMPLE_RATE: u32 = 48_000;
/// Samples in one 20 ms frame.
pub const FRAME: usize = 960;
/// Milliseconds in one frame.
pub const FRAME_MS: u64 = 20;
