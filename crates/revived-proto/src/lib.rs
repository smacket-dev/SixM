//! revived-proto: wire protocol v0 (docs/protocol.md).
//!
//! Hand-written little-endian encoding, no serde on the wire. Any wire change bumps [`PROTO`] in
//! the same commit as docs/protocol.md.

mod ambient;
pub mod anim; // SixM v0.2: scripted animations and attachments (protocol 13)
mod auth;
pub mod bulk; // SixM v0.4: the bulk lane (protocol 23)
pub mod car; // SixM v0.2: locks, damage, parts, plates and fuel of cars (protocol 38)
mod codec;
pub mod card; // SixM: cards before Welcome (protocol 39)
pub mod convar; // SixM v0.4: replicated convars (protocol 28)
mod delta; // SixM v0.2: snapshot deltas (protocol 20)
pub mod effects; // SixM v0.2: script fires and particle effects (protocol 18)
mod entity;
pub mod host; // SixM: what a player's game runs on (protocol 29)
pub mod map; // SixM v0.2: interiors and map state per routing bucket (protocol 12)
pub mod mods; // SixM v0.5: client mod reports (protocol 19)
pub mod netevent; // SixM v0.4: script network events (protocol 5)
pub mod order; // SixM v0.4: what server scripts have a player's game do (protocol 31)
pub mod outfit; // SixM v0.4: outfits scripts put on players (protocol 35)
mod packet;
pub mod pickup; // SixM v0.2: pickups the server holds (protocol 26)
pub mod resource; // SixM v0.4: client scripts sent to players (protocol 6)
mod state;
mod statebag; // SixM v0.2: state bags (protocol 2)
pub mod voice; // SixM v0.3: proximity voice (protocol 9)
mod vehicle; // SixM v0.2: boats, aircraft and trains (protocol 11)
pub mod sound; // SixM v0.2: script sounds other players hear (protocol 15)

pub mod info;
pub use anim::EntityRef;
pub use ambient::{ambient_flags, AmbientEntity, AmbientKind, AMBIENT_ENTITY_LEN, AMBIENT_POPULATION_OFF, AMBIENT_RADIUS_M, MAX_AMBIENT_PER_MSG};
pub use auth::{
    directory_public_key, fingerprint, hex32, parse_hex32, password_hash, scoped_public_key, server_public_key, sha256, sign_assets, sign_channel, sign_directory, sign_join, sixm_identifier, verify_assets, verify_channel, verify_directory,
    verify_join, ChannelId, DIRECTORY_CONTEXT, IDENTIFIER_HEX, JOIN_PROOF_CONTEXT,
};
pub use codec::{Error, Reader, Result, Writer};
pub use delta::StateDelta;
pub use entity::{in_world, net_kind, net_refuse, EntityWrite, NetId, ENTITY_WRITE_LEN, HEALTH_UNKNOWN, MAX_NET_ENTITIES, MAX_WRITES_PER_MSG};
pub use order::PlayerOrder;
pub use packet::*;
pub use statebag::{state_refuse, valid_key, BagId, Value, MAX_STATE_KEY, MAX_STATE_PACKED, MAX_STATE_VALUE, STATE_CHUNK};
pub use sound::SoundAt;
pub use state::{flags, MoveMode, PlayerState, VehicleState};
pub use vehicle::{ext_bits, gear, light_bits, veh_class, VehicleExt, MAX_TRAIN_CARRIAGES, MAX_TRAIN_SPEED, ROTOR_HEALTH_UNKNOWN, VEHICLE_EXT_LEN};
