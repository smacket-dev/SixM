//! revived.dll, the ReVIved client mod, loaded by larp's `mods\` loader.
//!
//! - `core/`    DLL entry under larp, hooks, game-thread tick, mailboxes, config, log
//! - `game/`    the real `GameApi`: addresses, readers, puppets, vehicles
//! - `overlay/` Present hook, tags, list, chat, connect box

pub mod core;
pub mod game;
pub mod overlay;
pub mod sixm; // SixM: VODKA support (client/src/sixm/)
