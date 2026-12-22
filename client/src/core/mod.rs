//! Client core: DLL entry, net thread, game tick, mailboxes, config, log and the frame-time budget counter.
//!
//! Threads (no title hooks yet):
//! - `revived-main` (entry): waits for the title image, then runs the tick at `tick_hz` against
//!   `RealGame` (read-only unless the A68 `puppets` switch is on). It moves onto the game thread through callhook once a per-frame
//!   site is chosen (B92/A66).
//! - `revived-net` (net): socket + `ClientLink`, mailboxes to and from the tick.

pub mod budget;
pub mod config;
#[cfg(windows)]
mod entry;
#[cfg(windows)]
pub mod frame;
#[cfg(windows)]
pub mod hook;
pub mod mock;
pub mod net;
pub mod pads;
pub mod parting;
pub mod session;
pub mod tick;
