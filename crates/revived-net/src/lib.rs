//! revived-net: acks and reliable events, clock sync, interpolation, and a small UDP wrapper.
//! See docs/protocol.md.
//!
//! `Connection`, `ClockSync` and `InterpBuffer` do no I/O and read no clock: callers pass times in
//! µs. That keeps them testable (see the loss/reorder simulation in tests/) and usable from the
//! client's net thread, the server and the bot alike.

pub mod bulk; // SixM v0.4: the bulk lane (protocol 23)
mod baseline; // SixM v0.2: acknowledged states for snapshot deltas (protocol 20)
mod client;
mod clock;
mod conn;
pub mod identity; // SixM v0.3: the player's persistent key
mod interp;
pub mod known; // SixM: the key each server had (docs/sixm/server-identity.md)
pub mod latent; // SixM v0.4: latent script events (protocol 21)
pub mod netevent; // SixM v0.4: script network events (protocol 5)
pub mod netview; // SixM v0.2: network entities as a receiver sees them
pub mod focus; // SixM: shared distance policy for snapshot rate and body lifetime
pub mod stream; // SixM v0.2: explicit stream-in and stream-out (protocol 4)
pub mod path;
pub mod rejoin; // SixM: when to go back to a server that restarted (docs/sixm/monitoring.md)
pub mod route; // SixM: direct path, hole punching or relay (docs/sixm/hosting.md)
pub mod resources; // SixM v0.4: client scripts from the server (protocol 6)
pub mod statebag; // SixM v0.2: state bags as a client holds them (protocol 2)
pub mod secure; // SixM: encrypted channels and server keys (protocol 27)
mod seq;
mod udp;

pub use client::{raw, ClientConfig, ClientLink, CloseReason, LinkEvent, LinkState, HELLO_RESEND_US, PARTING_AHEAD, PING_EVERY_US, SERVER_TIMEOUT_US};
pub use clock::{ClockSync, Sample};
pub use conn::{Connection, Received, Stats};
pub use identity::{Identity, IDENTITY_FILE};
pub use interp::{InterpBuffer, SampleKind, DEFAULT_DELAY_US, DEFAULT_MAX_EXTRAPOLATION_US};
pub use seq::{seq_diff, seq_newer};
pub use udp::{MismatchedHello, NatMode, Socket, Traffic, RCON_HEAD};
pub use sixm_relay as relay;

pub use revived_proto as proto;
