//! Packet header, messages and events (docs/protocol.md).

use crate::codec::{Error, Reader, Result, Writer};
use crate::netevent::{decode_chunk, decode_latent, encode_chunk, encode_latent, ChunkHead, LatentPart};
use crate::statebag::{decode_key, decode_piece, decode_value, encode_value};
use crate::effects::{valid_clear_radius, valid_ptfx_scale, MAX_FIRE_CHILDREN};
use crate::anim::{self, EntityRef};
use crate::mods::{ModEntry, MAX_MODS_PER_MSG};
use crate::car::{CarRef, Change, Condition, Plate};
use crate::voice::{valid_range, MAX_TARGET_PLAYERS, MAX_VOICE_CHANNELS, MAX_VOICE_FRAME, MAX_VOICE_TARGET};
use crate::host::HostInfo;
use crate::{AmbientEntity, BagId, EntityWrite, NetId, Value, PlayerState, StateDelta, VehicleExt, MAX_AMBIENT_PER_MSG, MAX_WRITES_PER_MSG};

/// 'RVV0' as the first four bytes on the wire.
pub const MAGIC: u32 = u32::from_le_bytes(*b"RVV0");
/// Protocol version. Any wire change bumps it; peers refuse a different one.
/// 1 (SixM v0.2): network entities (NetId with generations, owner epochs, `Entities` writes).
/// 2 (SixM v0.2): state bags (`StateSet`, `StateWrite`, `StateRefused`).
/// 3 (SixM v0.3): player identity proofs (`AuthChallenge`, `AuthProof`).
/// 4 (SixM v0.2): explicit player stream-in and stream-out (`StreamIn`, `StreamOut`).
/// 5 (SixM v0.4): script network events (`ScriptEvent`).
/// 6 (SixM v0.4): client scripts sent to players (`ResourceStart`, `ResourceStop`, `ResourceWant`, `ResourceData`).
/// 7 (SixM v0.2): weapons and damage (`Hit` grows, `Loadout`, `Projectile`, `Explosion`, `Health`, `Death`,
/// `Respawn`; `State` carries the health revision).
/// 8 (SixM v0.3): connection deferrals and the join queue (`Connecting`).
/// 9 (SixM v0.3): proximity voice (`Voice`, `VoiceSetup`, `VoiceTarget`, `VoiceEnd`, `VoiceMuted`).
/// 10, 14 and 16 are unused (the explosions work took 18).
/// 11 (SixM v0.2): boats, aircraft and trains (`VehicleState::ext` behind `flags::VEH_EXT`, `NetVehicle`).
/// 12 (SixM v0.2): map state per routing bucket (`MapIpl`, `MapEntitySet`, `MapDoor`, `MapReset`).
/// 13 (SixM v0.2): scripted animations, scenarios and attachments (`Anim`, `AnimStop`, `TaskClear`, `Scenario`,
/// `Attach`, `Detach`; events 72-77).
/// 15 (SixM v0.2): networked script sounds (`SoundPlay`, `SoundStop`; events 80-81).
/// 17 (SixM v0.2): wanted levels and police (`WantedSet`, `WantedRules`; events 88-89).
/// 18 (SixM v0.2): explosions from server scripts (`explosion_flags::SERVER`), script fires (`Fire`, `FireOut`,
/// `FireClear`) and networked particle effects (`Ptfx`, `PtfxStop`; events 48-52).
/// 19 (SixM v0.5): client mod policy (`ModsRequest`, `ModsReport`; messages 17-18).
/// 20 (SixM v0.2): snapshot entries as changes from an acknowledged one (`SnapshotUpdate`, [`crate::StateDelta`]).
/// 21 (SixM v0.4): latent script events (`Latent`, event 96).
/// 22 (SixM v0.3): up to 48 players. `Welcome` adds the server's player limit and how many players already in
/// were left out of its roster (they follow as reliable `Join` events, ahead of anything else on the session).
/// 23 (SixM v0.4): the bulk lane (`Bulk`, `BulkAck`; messages 19-20). `Latent` and `ResourceData` travel there, in
/// chunks of up to [`crate::bulk::BULK_CHUNK`] bytes.
/// 24 (SixM v0.2): cover and drive-bys (`flags::IN_COVER`, `flags::DRIVE_BY`), sitting (`Sit`) and what is fitted
/// to the weapon in hand (`WeaponLook`; events 104-105).
/// 25 (SixM v0.2): engine, lights and siren of every vehicle (`VehicleExt::lights`, 13 bytes, road vehicles too) and
/// long guns carried on the back (`BackWeapons`; event 57).
/// 26 (SixM v0.2): pickups the server holds (`Pickup`, `PickupOut`; events 112-113).
/// 27 (SixM v0.3): encrypted sessions. The server proves its key first (`KeyRequest`, `ServerKey`; messages 21-22), every other
/// packet travels sealed (`revived_net::secure`), and the password hash and the identity proof cover the channel.
/// 28 (SixM v0.4): replicated convars (`Convars`; event 114).
/// 29 (SixM v0.1): what the player's game runs on (`AuthProof::game_host`).
/// 30 (SixM v0.3): up to 128 players, up to 32 reliable events in flight and in one packet (8 before), and a smaller
/// [`AmbientEntity`] (38 bytes; 60 before).
/// 31 (SixM v0.4): server scripts act on a player's own game ([`crate::order`]: `PlayerOrder`, `PlayerOrderRefused`;
/// events 120-121). `State` carries the newest order behind it.
/// 32 (SixM v0.4): script vectors stay vectors in events ([`crate::netevent::Vector`]) and state bags, and state bags hold
/// tables and longer strings (`Value::Packed`, in several pieces past [`crate::STATE_CHUNK`] bytes: `StateChunk`; event 115).
/// 33 (SixM v0.4): functions in script events ([`crate::netevent::Arg::Func`]), called, answered and let go with the
/// internal events of [`crate::netevent`] (`FUNC_CALL_EVENT` and the two after it), and exports in [`crate::resource::FileList`].
/// 35 (SixM v0.4): outfits server scripts put on players ([`crate::outfit`]: `Dress`, `Dressed`; events 122-123).
/// 36 (SixM v0.4): lines of a player's own console ([`crate::netevent::COMMAND_EVENT`]) and the reason a player gives for
/// leaving ([`crate::netevent::QUIT_EVENT`]), both internal events of [`crate::netevent`].
/// 37 (SixM v0.6): moderators' warnings, which the player confirms ([`crate::netevent::WARNING_EVENT`] and the two after it),
/// internal events of [`crate::netevent`].
/// 38 (SixM v0.2): locks, damage, fuel, parts, plates and dents of cars ([`crate::car`]: `CarCondition`, `CarParts`, `CarPlate`,
/// `CarDents`, `CarSet`; events 124-128).
/// 39: where a server's files are when not at its game address (`ServerKey::files`), and cards a player answers before
/// Welcome ([`crate::card`]; message 23).
/// The header, Hello (kind 1) and Refuse (kind 4) keep their v0 layout in every version, so a
/// server can read a Hello of any version and answer it with a Refuse the sender can read
/// ([`Packet::decode_mismatched`], [`Packet::encode_as`]).
pub const PROTO: u16 = 39;
/// Largest UDP payload we send or accept.
pub const MAX_PACKET: usize = 1200;
/// Header bytes before the reliable part and the body.
pub const HEADER_LEN: usize = 20;
/// Most reliable events in flight (and so in one packet). 8 before protocol 30: at 128 players that is fewer than the
/// others produce in one round trip, so a player's queue only grew.
pub const MAX_RELIABLE_IN_FLIGHT: usize = 32;
pub const MAX_NAME: usize = 24;
/// SixM v0.3: the most players a server holds (48 before protocol 30).
pub const MAX_PLAYERS: u8 = 128;
/// SixM v0.3 (protocol 22): the most bytes of roster (id, name length, name) one `Welcome` lists. The rest of a
/// Welcome is about 15 bytes, so with the 20-byte header it stays near 935 bytes and leaves room for reliable events
/// (`welcome_roster_fits_at_the_player_limit` checks it).
pub const WELCOME_ROSTER_BUDGET: usize = 900;

/// SixM v0.3 (protocol 22): how many of `players`, in order, a [`Message::Welcome`] lists within
/// [`WELCOME_ROSTER_BUDGET`]. The others follow as reliable [`Event::Join`]s.
pub fn welcome_fit(players: &[(u8, String)]) -> usize {
    let mut used = 0;
    players
        .iter()
        .take_while(|(_, name)| {
            used += 2 + name.len().min(MAX_NAME); // the encoder never writes more than MAX_NAME bytes of a name
            used <= WELCOME_ROSTER_BUDGET
        })
        .count()
}
pub const MAX_CHAT: usize = 200;
pub const MAX_REFUSE_TEXT: usize = 200;
/// SixM v0.3 (protocol 8): longest progress text in a [`Message::Connecting`].
pub const MAX_CONNECTING_TEXT: usize = 250;

/// `flags` bit 0: the packet carries a reliable part.
pub const FLAG_RELIABLE: u8 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Header {
    pub session: u32,
    pub seq: u16,
    pub ack: u16,
    pub ack_bits: u32,
    /// SixM (protocol 27): the encrypted channel this packet came in on or must go out on. Never on the wire: the
    /// socket fills it in and reads it. All zeros without a socket (tests, simulations).
    pub channel: crate::ChannelId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RefuseReason {
    WrongBuild = 1,
    WrongVersion = 2,
    Password = 3,
    Full = 4,
    NameTaken = 5,
    /// SixM v0.3 (protocol 3): the player's identity proof failed, its challenge expired or was already used,
    /// or the same identity is already playing.
    Identity = 6,
    /// SixM v0.3 (protocol 8): a server script refused the join (a deferral's `done(reason)`, `CancelEvent` with
    /// `setKickReason`) or did not finish checking it in time.
    Rejected = 7,
}

impl RefuseReason {
    fn from_u8(v: u8) -> Result<Self> {
        Ok(match v {
            1 => Self::WrongBuild,
            2 => Self::WrongVersion,
            3 => Self::Password,
            4 => Self::Full,
            5 => Self::NameTaken,
            6 => Self::Identity,
            7 => Self::Rejected,
            _ => return Err(Error::BadValue("refuse reason")),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SnapshotEntry {
    pub id: u8,
    /// How old the player's newest state was when the server sent this, ms.
    pub age_ms: u16,
    pub state: PlayerState,
}

/// SixM v0.2 (protocol 20): one player in a [`Message::Snapshot`].
#[derive(Clone, Debug, PartialEq)]
pub struct SnapshotUpdate {
    pub id: u8,
    /// How old the player's newest state was when the server sent this, ms.
    pub age_ms: u16,
    pub body: UpdateBody,
}

#[derive(Clone, Debug, PartialEq)]
pub enum UpdateBody {
    /// The whole state; needs nothing from before.
    Full(PlayerState),
    /// Changes from this player's state in the packet `back` (1 to 255) before this one, which the receiver
    /// acknowledged.
    Delta { back: u8, delta: StateDelta },
}

impl From<SnapshotEntry> for SnapshotUpdate {
    fn from(e: SnapshotEntry) -> Self {
        Self { id: e.id, age_ms: e.age_ms, body: UpdateBody::Full(e.state) }
    }
}

impl SnapshotUpdate {
    /// Bytes on the wire: id, `back` (0 = whole state), age, then the state or delta.
    pub fn encoded_len(&self) -> usize {
        2 + crate::codec::varint_len(u32::from(self.age_ms))
            + match &self.body {
                UpdateBody::Full(s) => s.encoded_len(),
                UpdateBody::Delta { delta, .. } => delta.encoded_len(),
            }
    }

    fn encode(&self, w: &mut Writer) {
        w.u8(self.id);
        w.u8(match &self.body {
            UpdateBody::Full(_) => 0,
            UpdateBody::Delta { back, .. } => *back,
        });
        w.varint(u32::from(self.age_ms));
        match &self.body {
            UpdateBody::Full(s) => s.encode(w),
            UpdateBody::Delta { delta, .. } => delta.encode(w),
        }
    }

    fn decode(r: &mut Reader) -> Result<Self> {
        let (id, back) = (r.u8()?, r.u8()?);
        let age_ms = u16::try_from(r.varint()?).map_err(|_| Error::BadValue("snapshot age"))?;
        let body = match back {
            0 => UpdateBody::Full(PlayerState::decode(r)?),
            back => UpdateBody::Delta { back, delta: StateDelta::decode(r)? },
        };
        Ok(Self { id, age_ms, body })
    }
}

/// Bye reasons (docs/protocol.md kind 9). A client sends `LEAVING`; a stopping server sends `SHUTDOWN`.
pub mod bye {
    pub const LEAVING: u8 = 0;
    pub const SHUTDOWN: u8 = 1;
    /// SixM v0.5: the server removed this player (kick, ban, `DropPlayer`); the reason came as a server chat line in
    /// the same packet. Older receivers treat it as any other end of session, so this is no protocol change.
    pub const KICKED: u8 = 2;
}

/// The unreliable body of a packet; one per packet.
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    Hello { name: String, password_hash: [u8; 32], version: [u16; 3], exe_sha256: [u8; 32] },
    Challenge { salt: [u8; 16] },
    /// SixM v0.3 (protocol 22): `max_players` is the server's player limit; `more` players already in are not in
    /// `players` and arrive as the session's first reliable `Join` events instead (see [`welcome_fit`]).
    Welcome { player_id: u8, tick_rate: u8, server_time_us: u64, players: Vec<(u8, String)>, max_players: u8, more: u8 },
    Refuse { reason: RefuseReason, text: String },
    /// SixM v0.2 (protocol 7): `health_rev` is the newest [`Event::Health`] revision the sender's game has
    /// applied to itself (0 before any); the server ignores the health and armor of a state about an older one.
    /// SixM v0.4 (protocol 31): `order_rev` is the newest [`Event::PlayerOrder`] the game had carried out or refused
    /// when it read `state` (0 before any).
    State { client_time_us: u64, state: PlayerState, health_rev: Option<u8>, order_rev: u16 },
    Snapshot { server_time_us: u64, players: Vec<SnapshotUpdate> },
    /// Clock sync request: `t0` = client send time.
    Ping { t0: u64 },
    /// Clock sync reply: `t0` echoed, `t1` = server time when it answered.
    Pong { t0: u64, t1: u64 },
    /// No body: a packet that only carries reliable events and acks.
    Events,
    /// `reason`: one of [`bye`]. Receivers treat an unknown reason as an ordinary end of session.
    Bye { reason: u8 },
    /// B99/A80, both ways: the ambient host's vehicles and peds (c→s, only from the host), or the ones
    /// near the receiver (s→c). At most [`MAX_AMBIENT_PER_MSG`] per message; `time_us` is the sender's
    /// clock. An entity missing from the reports for a while is gone (docs/protocol.md).
    Ambient { time_us: u64, entities: Vec<AmbientEntity> },
    /// SixM v0.2, both ways: owner writes of network entities. c→s from their owners (the server drops any
    /// whose id, generation, owner or epoch isn't current); s→c the accepted ones, relayed to everyone else
    /// in the world. At most [`MAX_WRITES_PER_MSG`]; `time_us` is the sender's clock.
    Entities { time_us: u64, writes: Vec<EntityWrite> },
    /// SixM v0.3, s→c: prove your identity. `scope` names this server (the client derives its key for it), `nonce`
    /// is fresh for this join attempt and good once, for [`AUTH_CHALLENGE_TTL_US`].
    AuthChallenge { scope: [u8; 32], nonce: [u8; 32] },
    /// SixM v0.3, c→s: the answer: the nonce echoed, the player's public key for this server and its Ed25519
    /// signature of [`crate::JOIN_PROOF_CONTEXT`] ‖ scope ‖ nonce ‖ channel.
    AuthProof { nonce: [u8; 32], key: [u8; 32], signature: [u8; 64], game_host: HostInfo },
    /// SixM v0.3 (protocol 8), s→c: the identity proof was accepted and the join is still going on: server scripts
    /// are checking it (FiveM's connection deferrals) or the server is full and the player waits in its queue.
    /// `text` is the newest progress line ([`MAX_CONNECTING_TEXT`] bytes); `position` is the player's place in the
    /// queue (1 = next) and `queued` how many wait, both 0 while not queued. The server sends it again for every
    /// resent proof, so the client keeps resending its proof until Welcome or Refuse.
    Connecting { text: String, position: u16, queued: u16 },
    /// SixM v0.3 (protocol 9), both ways: one Opus frame of a player's voice (1 to [`MAX_VOICE_FRAME`] bytes).
    /// c→s: `target` is the voice target the sender talks to (0 normal talking, 1 to 30 a target it set with
    /// `VoiceTarget`); `speaker`, `gen` and `epoch` are 0. s→c: `speaker` talks, `gen` is its voice generation
    /// (frames of a generation older than the newest `VoiceEnd` for the speaker are stale), `epoch` the
    /// receiver's own epoch (frames older than the newest `VoiceEnd` naming the receiver are stale), and
    /// `target` is how to play it ([`crate::voice::voice_mode`]) and `range_dm` the distance, in decimetres, at
    /// which a proximity frame fades out (the speaker's range or its spatial channel's; 0 for direct frames).
    /// `seq` counts the speaker's frames (wraps).
    Voice { speaker: u8, gen: u8, epoch: u8, target: u8, range_dm: u16, seq: u16, frame: Vec<u8> },
    /// SixM v0.5 (protocol 19), s→c: this server has a client mod policy: report the mods loaded in your game. `nonce`
    /// is the join's [`Message::AuthChallenge`] nonce. Sent once the identity proof is in and again for every resent
    /// proof until the whole report arrived.
    ModsRequest { nonce: [u8; 32] },
    /// SixM v0.5 (protocol 19), c→s: part `part` of the mods loaded in the player's game: `total` in all (at most
    /// [`crate::mods::MAX_MODS`] of them listed), [`crate::mods::MAX_MODS_PER_MSG`] to a part, the last part the rest.
    ModsReport { nonce: [u8; 32], total: u16, part: u8, mods: Vec<ModEntry> },
    /// SixM v0.4 (protocol 23), both ways: segment `seq` of the bulk lane ([`crate::bulk`]): whole events, encoded by
    /// [`crate::bulk::pack`]. Its packet stands outside the connection's sequence: its header carries no `seq` or acks.
    Bulk { seq: u32, data: Vec<u8> },
    /// SixM v0.4 (protocol 23), both ways, outside the sequence too: every segment before `next` arrived, and bit `i` of
    /// `sack` (byte `i / 8`, lowest bit first) says whether segment `next + 1 + i` did.
    BulkAck { next: u32, sack: [u8; crate::bulk::SACK_BYTES] },
    /// SixM (protocol 27), c→s, in the clear and first of all: open an encrypted channel. `key` is the client's one-time
    /// X25519 key; nothing in it says who asks. Padded to the size of the answer ([`KEY_REQUEST_PAD`]).
    KeyRequest { key: [u8; 32] },
    /// SixM (protocol 27), s→c, in the clear: the server's key ([`crate::server_public_key`]), its one-time X25519 key, and
    /// its signature of the channel they make with the client's ([`crate::sign_channel`]). SixM (protocol 39): `files` is
    /// the address its files are at (at most [`MAX_FILES_ADDRESS`] bytes), empty: its own; the signature covers it.
    ServerKey { server: [u8; 32], key: [u8; 32], signature: [u8; 64], files: String },
    /// SixM (protocol 39), both ways before Welcome: a script's card and the player's answer.
    Card(crate::card::CardMsg),
}

/// Zero bytes after a [`Message::KeyRequest`]'s key, so a request with a forged address never draws a larger answer.
pub const KEY_REQUEST_PAD: usize = 96 + 1 + MAX_FILES_ADDRESS;

/// SixM (protocol 39): the longest address of a server's files ([`Message::ServerKey::files`]).
pub const MAX_FILES_ADDRESS: usize = 128;

/// SixM v0.3: how long an [`Message::AuthChallenge`] nonce stays good.
pub const AUTH_CHALLENGE_TTL_US: u64 = 10_000_000;

impl Message {
    pub fn kind(&self) -> u8 {
        match self {
            Message::Hello { .. } => 1,
            Message::Challenge { .. } => 2,
            Message::Welcome { .. } => 3,
            Message::Refuse { .. } => 4,
            Message::State { .. } => 5,
            Message::Snapshot { .. } => 6,
            Message::Ping { .. } => 7,
            Message::Events => 8,
            Message::Bye { .. } => 9,
            Message::Pong { .. } => 10,
            Message::Ambient { .. } => 11,
            Message::Entities { .. } => 12,
            Message::AuthChallenge { .. } => 13,
            Message::AuthProof { .. } => 14,
            Message::Connecting { .. } => 15,
            Message::Voice { .. } => 16,
            Message::ModsRequest { .. } => 17,
            Message::ModsReport { .. } => 18,
            Message::Bulk { .. } => 19,
            Message::BulkAck { .. } => 20,
            Message::KeyRequest { .. } => 21,
            Message::ServerKey { .. } => 22,
            Message::Card(_) => 23,
        }
    }

    fn encode(&self, w: &mut Writer) {
        match self {
            Message::Hello { name, password_hash, version, exe_sha256 } => {
                w.str(name, MAX_NAME);
                w.bytes(password_hash);
                version.iter().for_each(|v| w.u16(*v));
                w.bytes(exe_sha256);
            }
            Message::Challenge { salt } => w.bytes(salt),
            Message::KeyRequest { key } => {
                w.bytes(key);
                w.bytes(&[0; KEY_REQUEST_PAD]);
            }
            Message::Card(c) => c.encode(w),
            Message::ServerKey { server, key, signature, files } => {
                w.bytes(server);
                w.bytes(key);
                w.bytes(signature);
                w.str(files, MAX_FILES_ADDRESS);
            }
            Message::Welcome { player_id, tick_rate, server_time_us, players, max_players, more } => {
                w.u8(*player_id);
                w.u8(*tick_rate);
                w.u64(*server_time_us);
                w.u8(players.len() as u8);
                for (id, name) in players {
                    w.u8(*id);
                    w.str(name, MAX_NAME);
                }
                w.u8(*max_players);
                w.u8(*more);
            }
            Message::Refuse { reason, text } => {
                w.u8(*reason as u8);
                w.str(text, MAX_REFUSE_TEXT);
            }
            Message::State { client_time_us, state, health_rev, order_rev } => {
                w.u64(*client_time_us);
                state.encode(w);
                match health_rev {
                    None => w.u8(0),
                    Some(rev) => { w.u8(1); w.u8(*rev); }
                }
                w.u16(*order_rev);
            }
            Message::Snapshot { server_time_us, players } => {
                w.u64(*server_time_us);
                w.u8(players.len() as u8);
                players.iter().for_each(|e| e.encode(w));
            }
            Message::Ping { t0 } => w.u64(*t0),
            Message::Pong { t0, t1 } => {
                w.u64(*t0);
                w.u64(*t1);
            }
            Message::Events => {}
            Message::Bulk { seq, data } => {
                w.u32(*seq);
                w.bytes(data);
            }
            Message::BulkAck { next, sack } => {
                w.u32(*next);
                w.bytes(sack);
            }
            Message::Bye { reason } => w.u8(*reason),
            Message::Ambient { time_us, entities } => {
                w.u64(*time_us);
                let n = entities.len().min(MAX_AMBIENT_PER_MSG);
                w.u8(n as u8);
                entities[..n].iter().for_each(|e| e.encode(w));
            }
            Message::Entities { time_us, writes } => {
                w.u64(*time_us);
                let n = writes.len().min(MAX_WRITES_PER_MSG);
                w.u8(n as u8);
                writes[..n].iter().for_each(|e| e.encode(w));
            }
            Message::AuthChallenge { scope, nonce } => {
                w.bytes(scope);
                w.bytes(nonce);
            }
            Message::AuthProof { nonce, key, signature, game_host } => {
                w.bytes(nonce);
                w.bytes(key);
                w.bytes(signature);
                game_host.encode(w);
            }
            Message::Connecting { text, position, queued } => {
                w.str(text, MAX_CONNECTING_TEXT);
                w.u16(*position);
                w.u16(*queued);
            }
            Message::Voice { speaker, gen, epoch, target, range_dm, seq, frame } => {
                w.u8(*speaker);
                w.u8(*gen);
                w.u8(*epoch);
                w.u8(*target);
                w.u16(*range_dm);
                w.u16(*seq);
                let n = frame.len().min(MAX_VOICE_FRAME);
                w.u16(n as u16);
                w.bytes(&frame[..n]);
            }
            Message::ModsRequest { nonce } => w.bytes(nonce),
            Message::ModsReport { nonce, total, part, mods } => {
                w.bytes(nonce);
                w.u16(*total);
                w.u8(*part);
                let n = mods.len().min(MAX_MODS_PER_MSG);
                w.u8(n as u8);
                mods[..n].iter().for_each(|m| m.encode(w));
            }
        }
    }

    fn decode(kind: u8, r: &mut Reader) -> Result<Self> {
        Ok(match kind {
            1 => Message::Hello {
                name: r.str(MAX_NAME)?,
                password_hash: r.array()?,
                version: [r.u16()?, r.u16()?, r.u16()?],
                exe_sha256: r.array()?,
            },
            2 => Message::Challenge { salt: r.array()? },
            21 => {
                let key = r.array()?;
                if r.array::<KEY_REQUEST_PAD>()? != [0; KEY_REQUEST_PAD] {
                    return Err(Error::BadValue("key request padding"));
                }
                Message::KeyRequest { key }
            }
            22 => Message::ServerKey { server: r.array()?, key: r.array()?, signature: r.array()?, files: r.str(MAX_FILES_ADDRESS)? },
            23 => Message::Card(crate::card::CardMsg::decode(r)?),
            3 => {
                let (player_id, tick_rate, server_time_us) = (r.u8()?, r.u8()?, r.u64()?);
                let n = r.u8()?;
                let players = (0..n).map(|_| Ok((r.u8()?, r.str(MAX_NAME)?))).collect::<Result<_>>()?;
                let (max_players, more) = (r.u8()?, r.u8()?);
                Message::Welcome { player_id, tick_rate, server_time_us, players, max_players, more }
            }
            4 => Message::Refuse { reason: RefuseReason::from_u8(r.u8()?)?, text: r.str(MAX_REFUSE_TEXT)? },
            5 => {
                let client_time_us = r.u64()?;
                let state = PlayerState::decode(r)?;
                let health_rev = match r.u8()? {
                    0 => None,
                    1 => Some(r.u8()?),
                    _ => return Err(Error::BadValue("health acknowledgement tag")),
                };
                Message::State { client_time_us, state, health_rev, order_rev: r.u16()? }
            }
            6 => {
                let server_time_us = r.u64()?;
                let n = r.u8()?;
                let players = (0..n)
                    .map(|_| SnapshotUpdate::decode(r))
                    .collect::<Result<_>>()?;
                Message::Snapshot { server_time_us, players }
            }
            7 => Message::Ping { t0: r.u64()? },
            8 => Message::Events,
            19 => Message::Bulk { seq: r.u32()?, data: r.take(r.remaining())?.to_vec() },
            20 => Message::BulkAck { next: r.u32()?, sack: r.array()? },
            9 => Message::Bye { reason: r.u8()? },
            10 => Message::Pong { t0: r.u64()?, t1: r.u64()? },
            11 => {
                let time_us = r.u64()?;
                let n = r.u8()? as usize;
                if n > MAX_AMBIENT_PER_MSG {
                    return Err(Error::BadValue("ambient count"));
                }
                let entities = (0..n).map(|_| AmbientEntity::decode(r)).collect::<Result<_>>()?;
                Message::Ambient { time_us, entities }
            }
            12 => {
                let time_us = r.u64()?;
                let n = r.u8()? as usize;
                if n > MAX_WRITES_PER_MSG {
                    return Err(Error::BadValue("entity write count"));
                }
                let writes = (0..n).map(|_| EntityWrite::decode(r)).collect::<Result<_>>()?;
                Message::Entities { time_us, writes }
            }
            13 => Message::AuthChallenge { scope: r.array()?, nonce: r.array()? },
            14 => Message::AuthProof { nonce: r.array()?, key: r.array()?, signature: r.array()?, game_host: HostInfo::decode(r)? },
            15 => Message::Connecting { text: r.str(MAX_CONNECTING_TEXT)?, position: r.u16()?, queued: r.u16()? },
            16 => {
                let (speaker, gen, epoch, target, range_dm, seq) = (r.u8()?, r.u8()?, r.u8()?, r.u8()?, r.u16()?, r.u16()?);
                if target > MAX_VOICE_TARGET {
                    return Err(Error::BadValue("voice target"));
                }
                let n = r.u16()? as usize;
                if n == 0 || n > MAX_VOICE_FRAME {
                    return Err(Error::BadValue("voice frame size"));
                }
                Message::Voice { speaker, gen, epoch, target, range_dm, seq, frame: r.take(n)?.to_vec() }
            }
            17 => Message::ModsRequest { nonce: r.array()? },
            18 => {
                let (nonce, total, part, n) = (r.array()?, r.u16()?, r.u8()?, r.u8()?);
                crate::mods::check_part(total, part, usize::from(n))?;
                let mods = (0..n).map(|_| ModEntry::decode(r)).collect::<Result<_>>()?;
                Message::ModsReport { nonce, total, part, mods }
            }
            k => return Err(Error::UnknownKind(k)),
        })
    }
}

/// Reliable events (kind 8 on the wire, or riding in any packet's reliable part).

/// A116: bits of `Event::AmbientCombat::flags`.
pub mod combat_flags {
    /// In a fight (the title's combat task runs).
    pub const COMBAT: u8 = 1;
    /// The gun is up, pointed at its target.
    pub const AIMING: u8 = 2;
    /// In or going into cover.
    pub const COVER: u8 = 4;
    /// A police officer (the title's law relationship group).
    pub const LAW: u8 = 8;
}

#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Join { id: u8, name: String },
    Leave { id: u8 },
    Chat { id: u8, text: String },
    EnterVehicle { seat: u8 },
    ExitVehicle,
    /// A shot fired (B98/A78). `id` is the shooter: clients send 0, the server fills in the sender's id
    /// and relays it to players in range. `dir` is a unit vector, `weapon` the weapon hash.
    Shot { id: u8, origin: [f64; 3], dir: [f32; 3], weapon: u32 },
    /// The shooter's client saw its shot hurt `target` (B98/A79, shooter-authoritative for v1). `id` is
    /// the shooter, filled by the server; the server delivers it to `target` only.
    /// SixM v0.2 (protocol 7): `weapon` (hash), `component` (the part of the body that was hit, the game's
    /// own number, passed through), `flags` ([`hit_flags`]) and `time_ms` (the shooter's estimate of the
    /// server clock in milliseconds, low 32 bits). The server applies the damage itself and the target's game
    /// only plays the reaction: its health follows [`Event::Health`].
    Hit { id: u8, target: u8, damage: u16, weapon: u32, component: u16, flags: u8, time_ms: u32 },
    /// `blend` 0..1 towards the new weather.
    Weather { hash: u32, blend: f32 },
    /// Minutes since midnight, 0..1440.
    Clock { minutes: u16 },
    /// A player's outfit (A77): clothing items `[hash, variant]`, at most [`MAX_OUTFIT`]. The server
    /// fills `id` with the sender's id and relays it.
    Outfit { id: u8, items: Vec<[u32; 2]> },
    /// B99, c→s: this client can be the ambient host (`on`), or no longer (`off`, e.g. switched off).
    AmbientOffer { on: bool },
    /// B99, s→c: player `id` is now the ambient host; 0 = nobody (ambient sync off on the server, or no
    /// player offered). Sent to everyone on a change and to a new player on join.
    AmbientHost { id: u8 },
    /// B111, both ways: the outfit of the ambient host's ped `key` (items as in [`Event::Outfit`]). c→s only
    /// from the host, once per ped; s→c to everyone else, and to joiners for the peds the server still holds.
    AmbientOutfit { key: u16, items: Vec<[u32; 2]> },
    /// A110, both ways: a player's copy of the ambient host's ped `key` died on their screen. c→s from
    /// anyone but the host; s→c to the host only, whose game kills its ped (and then reports it dead to all).
    /// A114, both ways: the state of a vehicle's parts, sent when it changes. `key` 0: the car the sender
    /// sits in (the server fills `id` with the sender and relays it); `key` != 0: the ambient host's vehicle
    /// `key` (c→s from the host only, relayed with `id` 0). Bits: doors fully open, doors broken off, tyres
    /// burst, windows gone (door/wheel/window index = bit number).
    /// `body` and `engine`: health as 0..250 (the title's 0..1000 divided by 4); 250 = undamaged.
    VehicleStatus { id: u8, key: u16, doors_open: u8, doors_broken: u8, tyres: u8, windows: u8, body: u8, engine: u8 },
    /// A116, c→s from an ambient host, relayed to the players who follow it: what its ped `key` does with a
    /// gun. `weapon`: the weapon in its hand (0 = none); `target`: the player id it has as its target (0 = not
    /// a player); `flags`: see [`combat_flags`]; `shots`: a counter of shots fired (wraps), the receiver plays
    /// the difference. Sent when any of it changes and every few seconds while the ped is armed.
    AmbientCombat { key: u16, weapon: u32, target: u8, flags: u8, shots: u8 },
    /// A116, both ways: a player's wanted level (0..6) as their own game has it. c→s when it changes and every
    /// 10 s while above 0 (`id` ignored); the server fills `id` and relays it to everyone else, so the host of
    /// their area can turn its police on that player's body.
    Wanted { id: u8, level: u8 },
    /// A114, both ways: the parts fitted to a vehicle (the title's "installed items": paint, wheels, body
    /// parts, variant pieces), as item hashes, at most [`MAX_LOOK`]. `key` 0: the car the sender sits in (the
    /// server fills `id` and relays it); `key` != 0: an ambient host's vehicle `key` (from a host only,
    /// relayed with `id` 0 to the players following it, and kept for players who start following later).
    VehicleLook { id: u8, key: u16, items: Vec<u32> },
    /// SixM v0.2 (protocol 24): player `id` sits, leans or lies at one of the game's own spots: the scenario type's
    /// hash, 0 = up again. Clients send id 0; the server fills in the sender's, keeps it for late joiners and ends
    /// it on death or in a vehicle (docs/sixm/stance.md).
    Sit { id: u8, scenario: u32 },
    /// SixM v0.2 (protocol 24): what is fitted to `weapon`, the one player `id` holds (sights, grips, suppressors,
    /// finishes), by item hash, at most [`MAX_WEAPON_LOOK`]. Empty = as it comes. Relayed and kept as `Sit` is.
    WeaponLook { id: u8, weapon: u32, items: Vec<u32> },
    /// A113, both ways: the weather as the title holds it (the two weather types it blends and how far,
    /// 0..1). c→s from every client every few seconds; the server relays the weather authority's (the
    /// ambient host, else the lowest player id) to the others and gives the last one to joiners.
    WorldWeather { prev: u32, next: u32, blend: f32 },
    /// `how`: 1 = died, 2 = went down (knocked out / incapacitated), so the host knocks its ped out instead.
    AmbientKill { key: u16, how: u8 },
    /// A123 (0.0.69), both ways: an object of the world changed state on the sender's game: `state` bit 0 =
    /// broken (a smashed display case, glass), bit 1 = fully looted (its valuables taken). The object is named
    /// by its model hash and where it stands; every other player finds its own object of that model at that
    /// place and gives it the same state. c→s `id` ignored; the server fills it and relays to everyone else,
    /// and keeps the states for players who join later.
    WorldObject { id: u8, model: u32, pos: [f32; 3], state: u8 },
    /// A137/A140 (0.0.79), s→c only: player `id`'s PvP state as the server's rule and passive mode have it
    /// (bits in [`pvp_flags`]; `team` 0 = none). Sent on every change and to a joiner for everyone (itself
    /// included). The server sends it only to clients 0.0.79 or newer: older decoders refuse unknown events.
    PvpState { id: u8, flags: u8, team: u8 },
    /// SixM v0.2, c→s: make the sender's local entity networked. `req` is the sender's own number for the
    /// request (not 0), echoed in the answer so it can bind the id to its local handle. `kind`: one of
    /// [`crate::net_kind`]. The sender becomes the owner.
    NetCreate { req: u16, kind: u8, model: u32, pos: [f32; 3] },
    /// SixM v0.2, s→c: network entity `net` exists, owned by player `owner` (0 = the server, nobody yet)
    /// under ownership `epoch`. `req` is the creator's request number in the copy sent to the creator, 0
    /// in every other copy. Sent to everyone on creation and to joiners for every live entity.
    NetSpawn { net: NetId, owner: u8, epoch: u16, req: u16, kind: u8, model: u32, pos: [f32; 3] },
    /// SixM v0.2, s→c: `net` changed owner (migration); writes now need `epoch`.
    NetOwner { net: NetId, owner: u8, epoch: u16 },
    /// SixM v0.2, both ways: c→s the owner deletes `net`; s→c `net` is gone. A late write for it, or for
    /// the next entity in its slot under the old generation, is refused.
    NetDelete { net: NetId },
    /// SixM v0.2, s→c: `NetCreate` number `req` was refused (`why`: one of [`crate::net_refuse`]).
    NetRefused { req: u16, why: u8 },
    /// SixM v0.2 (protocol 2), s→c: `key` of `bag` is now `value` (`None`: removed) at revision `rev`. Revisions
    /// rise with every change the server makes in a world (the global bag's come from the server's root world);
    /// a receiver ignores a set whose revision is older than the one it holds for that key.
    StateSet { bag: BagId, key: String, rev: u64, value: Option<Value> },
    /// SixM v0.2 (protocol 2), c→s: the sender sets `key` of `bag` (its own player bag, or the bag of an
    /// entity it owns). The server answers with a `StateSet` to everyone in the world (the sender included) or
    /// a `StateRefused` to the sender.
    StateWrite { bag: BagId, key: String, value: Option<Value> },
    /// SixM v0.2 (protocol 2), s→c: the sender's `StateWrite` for `key` of `bag` was refused (`why`: one of
    /// [`crate::state_refuse`]). The receiver drops its own unconfirmed value for that key.
    StateRefused { bag: BagId, key: String, why: u8 },
    /// SixM v0.4 (protocol 32), both ways: the next bytes of a large [`Value::Packed`], whose last ones come in the
    /// `StateSet` or `StateWrite` after it. Only `revived_net::Connection` makes and takes these.
    StateChunk { data: Vec<u8> },
    /// SixM v0.2 (protocol 4), s→c: player `id` entered the receiver's interest radius. Full-rate snapshots
    /// of it follow. A player is streamed in from its `Join` (or the Welcome roster) until a `StreamOut`.
    StreamIn { id: u8 },
    /// SixM v0.2 (protocol 4), s→c: player `id` left the receiver's interest radius but is still in the
    /// session (`Leave` means it left the session). From now on the server sends a sample of it every
    /// `StreamPolicy::interval_ms` (0: none) until the next `StreamIn`.
    StreamOut { id: u8 },
    /// SixM v0.2 (protocol 4), s→c: the receiver's world streams players explicitly. Sent once after the
    /// Welcome when the server runs `scoped_sync`: players enter at `enter_m` metres or closer, leave beyond
    /// `exit_m`, and a streamed-out player is sampled every `interval_ms` (0: never). Without it a client
    /// gets no stream events and keeps every player streamed in.
    StreamPolicy { enter_m: u16, exit_m: u16, interval_ms: u16 },
    /// SixM v0.4 (protocol 5), both ways: one chunk of a script network event (`TriggerServerEvent` c→s,
    /// `TriggerClientEvent` s→c). See [`crate::netevent`]: the first chunk names the event and its total
    /// payload size, later chunks carry only bytes, and the receiver joins them in delivery order.
    ScriptEvent { head: ChunkHead, data: Vec<u8> },
    /// SixM v0.4 (protocol 21), both ways: one part of latent event `id` (`TriggerLatentServerEvent` c→s,
    /// `TriggerLatentClientEvent` s→c), numbered by its sender. See [`crate::netevent::LatentPart`].
    Latent { id: u32, part: LatentPart, data: Vec<u8> },
    /// SixM v0.4 (protocol 6), s→c: resource `name` has client scripts; `list` is the digest and `size` the
    /// size of its file list (`crate::resource::FileList`). Sent in start order. `more` (protocol 33): another one is
    /// announced right after, and none starts before the last is known. See [`crate::resource`].
    ResourceStart { name: String, list: crate::resource::Digest, size: u32, more: bool },
    /// SixM v0.4 (protocol 6), s→c: resource `name` stopped; the client stops its scripts.
    ResourceStop { name: String },
    /// SixM v0.4 (protocol 6), c→s: send these blobs (a file list, or files a list names), 1 to 16 digests.
    ResourceWant { digests: Vec<crate::resource::Digest> },
    /// SixM v0.4 (protocol 6), s→c: one chunk of a wanted blob.
    ResourceData { head: crate::resource::DataHead, data: Vec<u8> },
    /// SixM v0.2 (protocol 7), both ways: a player's weapons, `(hash, ammo)` each, at most [`MAX_LOADOUT`], and
    /// the one in hand (`current`, 0 = none). c→s: the sender's own as its game has them, with the newest `rev`
    /// it applied from the server (the server ignores a report about an older revision). s→c: the server's
    /// list after a script changed it (`GiveWeaponToPed`, `RemoveWeaponFromPed`...), under a new `rev`; the
    /// receiver's game gives, takes and sets ammo until it matches, and holds `current` if it isn't 0.
    Loadout { rev: u16, current: u32, weapons: Vec<(u32, u16)> },
    /// SixM v0.2 (protocol 7), both ways: player `id` (filled by the server) launched a projectile (a grenade,
    /// a rocket) of model `model` from weapon `weapon` at `origin` with velocity `vel` (m/s). Relayed like a shot.
    Projectile { id: u8, weapon: u32, model: u32, origin: [f64; 3], vel: [f32; 3] },
    /// SixM v0.2 (protocol 7), both ways: an explosion player `id` (filled by the server) caused. `kind` is the
    /// game's explosion type, `scale` its damage scale, `shake` the camera shake, `flags` ([`explosion_flags`]),
    /// `owner` the network id (script form) of the entity that caused it, 0 = none. Relayed to players near it
    /// unless a script cancels `explosionEvent`.
    Explosion { id: u8, kind: u16, pos: [f64; 3], scale: f32, shake: f32, flags: u8, owner: u32 },
    /// SixM v0.2 (protocol 7), s→c: player `id`'s health and armor as the server holds them (a full bar is
    /// 200). `rev` rises with every change the server makes; the player itself sets its game to these values and
    /// reports `rev` back in its `State` messages.
    Health { id: u8, health: u8, armor: u8, rev: u8 },
    /// SixM v0.2 (protocol 7), s→c to everyone in the world: player `id` died, killed by player `killer` (0: no
    /// player, or nobody known) with `weapon` (0: unknown).
    Death { id: u8, killer: u8, weapon: u32 },
    /// SixM v0.2 (protocol 7), both ways. c→s (`id` ignored): the dead sender asks to come back at `pos`, facing
    /// `heading` (radians). s→c to everyone in the world: player `id` is alive again there, at full health.
    Respawn { id: u8, pos: [f32; 3], heading: f32 },
    /// SixM v0.3 (protocol 9), c→s: how the sender talks. `range` is its proximity range in metres
    /// (`MumbleSetTalkerProximity`; 0 to [`crate::voice::MAX_VOICE_RANGE`]), `channel` its legacy voice channel
    /// (`MumbleSetVoiceChannel`; 0 = none) and `listen` the legacy channels it listens to (at most
    /// [`MAX_VOICE_CHANNELS`]). The server uses the channels only when its convar `sv_mumble` allows clients
    /// to choose them.
    VoiceSetup { range: f32, channel: u32, listen: Vec<u32> },
    /// SixM v0.3 (protocol 9), c→s: voice target `target` (1 to 30) now names these players (at most
    /// [`MAX_TARGET_PLAYERS`]) and channels (at most [`MAX_VOICE_CHANNELS`]); both empty clears it.
    VoiceTarget { target: u8, players: Vec<u8>, channels: Vec<u32> },
    /// SixM v0.3 (protocol 9), s→c: drop every frame of player `id` held or still arriving from generations
    /// before `gen` (the speaker left, changed channel or routing bucket, or was muted).
    VoiceEnd { id: u8, gen: u8 },
    /// SixM v0.3 (protocol 9), s→c to the player itself: the server muted (1) or unmuted (0) player `id`'s voice.
    VoiceMuted { id: u8, muted: u8 },
    /// SixM v0.2 (protocol 18), both ways: a script fire (`StartScriptFire`). c→s (`id` and `fire` ignored, 0):
    /// the sender's game started fire `handle` (the sender's own number for it) at `pos`, spreading up to
    /// `children` flames ([`crate::effects::MAX_FIRE_CHILDREN`]), `gas` for a petrol fire. s→c: fire `fire` (this
    /// world's number, from 1) burns at `pos`, started by player `id` as its `handle` (`id` 0 and `handle` 0: a
    /// server script's). The starter's game hears it too and binds `handle` to `fire`; everyone else starts it.
    /// Sent to everyone in the world, and to players who join it later while it burns.
    Fire { id: u8, fire: u32, handle: u16, pos: [f64; 3], children: u8, gas: bool },
    /// SixM v0.2 (protocol 18), both ways: a script fire is out (`RemoveScriptFire`). c→s: the sender's fire
    /// `handle` (`id`, `fire` ignored). s→c: world fire `fire`, started by player `id` as `handle` (a fire scripts
    /// refused is told to its starter with `fire` 0).
    FireOut { id: u8, fire: u32, handle: u16 },
    /// SixM v0.2 (protocol 18), both ways: every fire within `radius` metres of `pos` goes out
    /// (`StopFireInRange`), at most [`crate::effects::MAX_FIRE_CLEAR_RADIUS`]. `id`: who asked (filled by the
    /// server; 0 = a server script).
    FireClear { id: u8, pos: [f64; 3], radius: f32 },
    /// SixM v0.2 (protocol 18), both ways: a networked particle effect (`StartNetworkedParticleFx*`) player `id`
    /// (filled by the server) started as its `handle`. `asset` and `effect` are the joaat hashes of the effect
    /// asset and name, `rot` in degrees, `axis` ([`crate::effects::ptfx_axis`]) the mirrored axes, `flags`
    /// ([`crate::effects::ptfx_flags`]). With `ON_ENTITY`, `entity` is the network id (script form; a player's ped
    /// is its player id) it plays on and `pos` the offset; else `pos` is the world position. Relayed to players
    /// near it unless a script cancels `ptFxEvent`; looped ones also to players who come later.
    Ptfx { id: u8, handle: u16, asset: u32, effect: u32, pos: [f64; 3], rot: [f32; 3], scale: f32, entity: u32, axis: u8, flags: u8 },
    /// SixM v0.2 (protocol 18), both ways: player `id`'s looped effect `handle` stopped (`StopParticleFxLooped`,
    /// `RemoveParticleFx`). c→s: `id` ignored.
    PtfxStop { id: u8, handle: u16 },
    /// SixM v0.2 (protocol 13), both ways: ped `ped` plays clip `name` of dictionary `dict` (`TaskPlayAnim`).
    /// `blend_in`/`blend_out` are FiveM's blend speeds, `duration_ms` -1 for the clip's own length, `flags`
    /// [`crate::anim::anim_flags`], `rate` the playback rate (0..=[`crate::anim::MAX_ANIM_RATE`]). c→s: the
    /// sender's own ped or a network entity it owns (`id` ignored). s→c: `id` is the player whose game started
    /// it (0: a server script); everyone in the routing bucket but that player gets it.
    Anim { id: u8, ped: EntityRef, dict: String, name: String, blend_in: f32, blend_out: f32, duration_ms: i32, flags: u32, rate: f32 },
    /// SixM v0.2 (protocol 13), both ways: `StopAnimTask` of one clip on `ped`.
    AnimStop { id: u8, ped: EntityRef, dict: String, name: String, blend_out: f32 },
    /// SixM v0.2 (protocol 13), both ways: `ped`'s tasks end ([`crate::anim::clear_how`]): animations and scenarios.
    TaskClear { id: u8, ped: EntityRef, how: u8 },
    /// SixM v0.2 (protocol 13), both ways: `ped` starts scenario `name` (`TaskStartScenarioInPlace`, or
    /// `TaskStartScenarioAtPosition` at `pos` facing `heading` degrees; [`crate::anim::scenario_flags`]).
    Scenario { id: u8, ped: EntityRef, name: String, pos: [f32; 3], heading: f32, flags: u8 },
    /// SixM v0.2 (protocol 13), both ways: `entity` is attached to bone index `bone` of `to` (-1 or 0: its root),
    /// at `offset` metres and `rot` degrees from it (`AttachEntityToEntity`; [`crate::anim::attach_flags`]).
    /// c→s: `entity` is the sender's own ped, a network entity it owns, or one of its props.
    Attach { id: u8, entity: EntityRef, to: EntityRef, bone: i32, offset: [f32; 3], rot: [f32; 3], flags: u8 },
    /// SixM v0.2 (protocol 13), both ways: `entity` is no longer attached (`DetachEntity`;
    /// [`crate::anim::detach_flags`]). Receivers remove their copy of a prop.
    Detach { id: u8, entity: EntityRef, flags: u8 },
    /// SixM v0.2 (protocol 11), both ways: a vehicle network entity's class and boat, aircraft or train state.
    /// c→s from its owner when it changes (stamped with the owner's `epoch`; the server drops it otherwise);
    /// s→c the newest accepted one, to everyone else in the world, to late joiners after the `NetSpawn`, and to
    /// the owner itself when a script set it. `class` is one of [`crate::veh_class`]; `engine` names the engine
    /// of the train a carriage belongs to (`NetId::NONE` for the engine itself and for anything else).
    NetVehicle { net: NetId, epoch: u16, class: u8, ext: VehicleExt, engine: NetId },
    /// SixM v0.2 (protocol 38), both ways: the locks, damage and fuel of network vehicle `net`. c→s from its owner under
    /// its `epoch`, with the car's revision `rev` as last heard; the server drops it otherwise. s→c the newest accepted
    /// one, to everyone but who said it, and to late joiners after the `NetSpawn`.
    CarCondition { net: NetId, epoch: u16, rev: u16, condition: Condition },
    /// SixM v0.2 (protocol 38), both ways, as `CarCondition`: the hashes of the parts fitted to `net`, sorted, at most
    /// [`MAX_LOOK`]. To its owner too when a script set them.
    CarParts { net: NetId, epoch: u16, rev: u16, items: Vec<u32> },
    /// SixM v0.2 (protocol 38), both ways, as `CarParts`: a car's number plate. `rev` is 0 for a player's own car.
    CarPlate { car: CarRef, rev: u16, plate: Plate },
    /// SixM v0.2 (protocol 38), both ways, as `CarPlate`: part `part` of the `parts` that make up a car's dents
    /// ([`crate::car::Dents`]), in order.
    CarDents { car: CarRef, rev: u16, part: u8, parts: u8, data: Vec<u8> },
    /// SixM v0.2 (protocol 38), s→c, only to the owner of `net`: a script on the server did this to it. Its revision is
    /// `rev` from now on.
    CarSet { net: NetId, epoch: u16, rev: u16, change: Change },
    /// SixM v0.2 (protocol 25), both ways: the long guns player `id` carries on its back, at most
    /// [`MAX_BACK_WEAPONS`], none twice and none 0 (empty: nothing). c→s (`id` ignored) on every change, the gun in
    /// hand included; s→c to everyone else in the routing bucket and to late joiners. A receiver doesn't show the
    /// one that is `PlayerState::weapon` now: it is in the hands.
    BackWeapons { id: u8, weapons: Vec<u32> },
    /// SixM v0.2 (protocol 12), s→c: IPL (map variant) `name` is now `state` in the receiver's routing bucket
    /// ([`crate::map::map_state`]: active, removed, or clear to put back what the receiver's game had before the
    /// server's first state for it). Sent to everyone in the bucket on a change and to joiners for every IPL held.
    MapIpl { name: String, state: u8 },
    /// SixM v0.2 (protocol 12), s→c: entity set `name` of the interior at `pos` (the receiver finds it with
    /// `GetInteriorAtCoords`) is now `state` ([`crate::map::map_state`]); the receiver refreshes the interior.
    MapEntitySet { pos: [f32; 3], name: String, state: u8 },
    /// SixM v0.2 (protocol 12), s→c: door `hash` of the door system (model `model` at `pos`) is in lock `state`
    /// ([`crate::map::door_state`]; `REMOVED`: it left the door system) and held at open `ratio` (-1..1) when
    /// it isn't `None`.
    MapDoor { hash: u32, model: u32, pos: [f32; 3], state: u8, ratio: Option<f32> },
    /// SixM v0.2 (protocol 12), s→c: the receiver left its routing bucket. It puts back every IPL and entity set
    /// the server set and takes every server door out of its door system, before the next bucket's state.
    MapReset,
    /// SixM v0.2 (protocol 15), both ways: a script sound other players hear ([`crate::sound`]). c→s (`id`
    /// ignored): the sender's script played sound `sound` (the sender's own number for it) named `name` in sound
    /// set `set` (may be empty) at `at`, heard within `range` metres (0 = [`crate::sound::DEFAULT_SOUND_RANGE`]).
    /// s→c: player `id` is playing it; the receiver starts it (again, if it already holds that `id`/`sound`).
    SoundPlay { id: u8, sound: u16, at: crate::sound::SoundAt, name: String, set: String, range: f32 },
    /// SixM v0.2 (protocol 15), both ways: sound `sound` of player `id` (filled by the server) ended. c→s: the
    /// sender's script stopped or released it, or it finished; s→c: stop it (also when the hearer left its range).
    SoundStop { id: u8, sound: u16 },
    /// SixM v0.2 (protocol 17), s→c to the player itself: the server set its wanted level (`SetPlayerWantedLevel`
    /// in a server script, or a report above its routing bucket's maximum). Its game takes the level (0 clears it)
    /// and reports it back with `Wanted` as usual. `level` is at most [`MAX_WANTED_LEVEL`].
    WantedSet { level: u8 },
    /// SixM v0.2 (protocol 17), s→c: the wanted rules of the receiver's routing bucket, sent on join, on a bucket
    /// move and whenever a script changes them. `max`: the highest wanted level its game may give (0..=6,
    /// `SetMaxWantedLevel`); `dispatch_off`: bit n set = dispatch service n is off (`SetDispatchServiceActive`,
    /// FiveM's service numbers, see [`dispatch`]). A client script may lower these further, never raise them.
    WantedRules { max: u8, dispatch_off: u32 },
    /// SixM v0.2 (protocol 26), s→c: pickup `id` of the receiver's routing bucket lies at `pos` and can be collected.
    /// The receiver shows a prop of `model` there (0: none), turned to `heading` (degrees, 0..360). The server
    /// decides who collects it ([`crate::pickup`]). Sent again with the same `id`, it replaces the earlier one.
    Pickup { id: u32, model: u32, pos: [f32; 3], heading: f32 },
    /// SixM v0.2 (protocol 26), s→c: pickup `id` was collected or removed. A `Pickup` with the same `id` follows if
    /// it comes back.
    PickupOut { id: u32 },
    /// SixM v0.4 (protocol 28), s→c: convars clients may read (`setr`), in parts ([`crate::convar`]). All of them on a
    /// new session, ahead of its `ResourceStart`s; then each one that changes or is no longer replicated.
    Convars { parts: Vec<crate::convar::ConvarPart> },
    /// SixM v0.4 (protocol 31), s→c to the player itself: carry `order` out, after every order before it. `rev` rises
    /// with each ([`crate::order::next_rev`]; some numbers may be left out) and starts over with a session.
    PlayerOrder { rev: u16, order: crate::order::PlayerOrder },
    /// SixM v0.4 (protocol 31), c→s: the game didn't carry order `rev` out: `why` ([`crate::order::refuse`]) and a
    /// reason for the server's log.
    PlayerOrderRefused { rev: u16, why: u8, text: String },
    /// SixM v0.4 (protocol 35), s→c to the player itself: wear these items until told otherwise, also on a new body
    /// (`None`: what it wore before). `rev` rises with each ([`crate::order::next_rev`]) and starts over with a session.
    Dress { rev: u16, items: Option<Vec<crate::outfit::Item>> },
    /// SixM v0.4 (protocol 35), c→s: what came of outfit `rev` ([`crate::outfit::dressed`]), the items this game doesn't
    /// have, and a reason for the server's log.
    Dressed { rev: u16, why: u8, refused: Vec<u32>, text: String },
}

/// SixM v0.2 (protocol 17): the highest wanted level (the game's own free-roam maximum is 6 in this build).
pub const MAX_WANTED_LEVEL: u8 = 6;

/// SixM v0.2 (protocol 17): dispatch services as FiveM numbers them (`SetDispatchServiceActive`, the game's
/// `eDispatchType`), as bits of [`Event::WantedRules`]'s `dispatch_off`.
pub mod dispatch {
    pub const POLICE_AUTOMOBILE: u8 = 1;
    pub const POLICE_HELICOPTER: u8 = 2;
    pub const FIRE_DEPARTMENT: u8 = 3;
    pub const SWAT_AUTOMOBILE: u8 = 4;
    pub const AMBULANCE_DEPARTMENT: u8 = 5;
    pub const POLICE_RIDERS: u8 = 6;
    pub const POLICE_VEHICLE_REQUEST: u8 = 7;
    pub const POLICE_ROAD_BLOCK: u8 = 8;
    pub const POLICE_AUTOMOBILE_WAIT_PULLED_OVER: u8 = 9;
    pub const POLICE_AUTOMOBILE_WAIT_CRUISING: u8 = 10;
    pub const GANGS: u8 = 11;
    pub const SWAT_HELICOPTER: u8 = 12;
    pub const POLICE_BOAT: u8 = 13;
    pub const ARMY_VEHICLE: u8 = 14;
    pub const BIKER_BACKUP: u8 = 15;
    /// The highest service number.
    pub const MAX: u8 = 15;
    /// Every bit a service can have (1..=15).
    pub const ALL: u32 = 0xfffe;
    /// The law services: police, SWAT and army units that come for a wanted player.
    pub const LAW: u32 = 1 << POLICE_AUTOMOBILE
        | 1 << POLICE_HELICOPTER
        | 1 << SWAT_AUTOMOBILE
        | 1 << POLICE_RIDERS
        | 1 << POLICE_VEHICLE_REQUEST
        | 1 << POLICE_ROAD_BLOCK
        | 1 << POLICE_AUTOMOBILE_WAIT_PULLED_OVER
        | 1 << POLICE_AUTOMOBILE_WAIT_CRUISING
        | 1 << SWAT_HELICOPTER
        | 1 << POLICE_BOAT
        | 1 << ARMY_VEHICLE;

    /// GTA VI has one switch for police dispatch (`SET_POLICE_DISPATCH_DISABLED`), not one per service. SixM turns
    /// it off while the police automobile service (the one every police response starts with) is off.
    pub fn police_off(off: u32) -> bool {
        off & (1 << POLICE_AUTOMOBILE) != 0
    }
}

/// SixM v0.2 (protocol 25): most long guns one player shows on its back ([`Event::BackWeapons`]).
pub const MAX_BACK_WEAPONS: usize = 2;

/// SixM v0.2 (protocol 7): most weapons in one [`Event::Loadout`].
pub const MAX_LOADOUT: usize = 64;

/// SixM v0.2 (protocol 7): bits of [`Event::Hit`]'s `flags` (FiveM's `weaponDamageEvent` fields of the same name).
pub mod hit_flags {
    /// The shooter's game thinks the hit kills outright (`willKill`, a headshot).
    pub const WILL_KILL: u8 = 1;
    /// A silenced weapon (`silenced`).
    pub const SILENCED: u8 = 2;
    /// Damage from an explosion rather than a bullet.
    pub const EXPLOSION: u8 = 4;
    /// Melee.
    pub const MELEE: u8 = 8;
}

/// SixM v0.2 (protocol 7): bits of [`Event::Explosion`]'s `flags`.
pub mod explosion_flags {
    pub const AUDIBLE: u8 = 1;
    pub const INVISIBLE: u8 = 2;
    /// SixM v0.2 (protocol 18), s→c only: a server script made it (`AddExplosion` on the server; `id` is 0).
    /// Every game applies its damage itself, as for a fall. Without it the explosion is the sender's: only the
    /// sender's game deals its damage (and reports the hits), the others show it without damage.
    pub const SERVER: u8 = 4;
}

/// Bits of [`Event::PvpState`]'s `flags`.
pub mod pvp_flags {
    /// The player may hurt and be hurt by other players now (rule not off, not passive).
    pub const ACTIVE: u8 = 1;
    /// In passive mode (also during the countdown out of it).
    pub const PASSIVE: u8 = 2;
    /// Hurt a player recently: may not go passive yet.
    pub const LOCKED: u8 = 4;
    /// Leaving passive mode: PvP turns on when the countdown ends.
    pub const COUNTDOWN: u8 = 8;
    /// The server's rule in bits 4-5: 0 off, 1 opt-in, 2 on, 3 teams.
    pub const RULE_SHIFT: u8 = 4;
    pub const RULE_MASK: u8 = 0x30;
    pub fn rule(flags: u8) -> u8 {
        (flags & RULE_MASK) >> RULE_SHIFT
    }
}

/// Most outfit items an [`Event::Outfit`] carries.
pub const MAX_OUTFIT: usize = 64;
/// A114: most item hashes in one `VehicleLook` (804 bytes).
pub const MAX_LOOK: usize = 200;
/// SixM v0.2 (protocol 24): most items in one [`Event::WeaponLook`].
pub const MAX_WEAPON_LOOK: usize = 16;

/// Outfit items: count u8 (at most [`MAX_OUTFIT`], more are cut), then `[hash u32, variant u32]` each.
fn encode_items(w: &mut Writer, items: &[[u32; 2]]) {
    let n = items.len().min(MAX_OUTFIT);
    w.u8(n as u8);
    for [hash, variant] in &items[..n] {
        w.u32(*hash);
        w.u32(*variant);
    }
}

fn decode_items(r: &mut Reader) -> Result<Vec<[u32; 2]>> {
    let n = (r.u8()? as usize).min(MAX_OUTFIT);
    let mut items = Vec::with_capacity(n);
    for _ in 0..n {
        items.push([r.u32()?, r.u32()?]);
    }
    Ok(items)
}

impl Event {
    pub fn type_id(&self) -> u8 {
        match self {
            Event::Join { .. } => 1,
            Event::Leave { .. } => 2,
            Event::Chat { .. } => 3,
            Event::EnterVehicle { .. } => 4,
            Event::ExitVehicle => 5,
            Event::Shot { .. } => 6,
            Event::Hit { .. } => 7,
            Event::Weather { .. } => 8,
            Event::Clock { .. } => 9,
            Event::Outfit { .. } => 10,
            Event::AmbientOffer { .. } => 11,
            Event::AmbientHost { .. } => 12,
            Event::AmbientOutfit { .. } => 13,
            Event::AmbientKill { .. } => 14,
            Event::WorldWeather { .. } => 15,
            Event::VehicleStatus { .. } => 16,
            Event::AmbientCombat { .. } => 17,
            Event::Wanted { .. } => 18,
            Event::WorldObject { .. } => 20,
            Event::VehicleLook { .. } => 19,
            Event::PvpState { .. } => 21,
            Event::NetCreate { .. } => 22,
            Event::NetSpawn { .. } => 23,
            Event::NetOwner { .. } => 24,
            Event::NetDelete { .. } => 25,
            Event::NetRefused { .. } => 26,
            Event::StateSet { .. } => 27,
            Event::StateWrite { .. } => 28,
            Event::StateRefused { .. } => 29,
            Event::StateChunk { .. } => 115,
            Event::StreamIn { .. } => 30,
            Event::StreamOut { .. } => 31,
            Event::StreamPolicy { .. } => 32,
            Event::ScriptEvent { .. } => 33,
            Event::Latent { .. } => 96,
            Event::ResourceStart { .. } => 34,
            Event::ResourceStop { .. } => 35,
            Event::ResourceWant { .. } => 36,
            Event::ResourceData { .. } => 37,
            Event::Loadout { .. } => 38,
            Event::Projectile { .. } => 39,
            Event::Explosion { .. } => 40,
            Event::Health { .. } => 41,
            Event::Death { .. } => 42,
            Event::Respawn { .. } => 43,
            Event::VoiceSetup { .. } => 44,
            Event::VoiceTarget { .. } => 45,
            Event::VoiceEnd { .. } => 46,
            Event::VoiceMuted { .. } => 47,
            Event::Fire { .. } => 48,
            Event::FireOut { .. } => 49,
            Event::FireClear { .. } => 50,
            Event::Ptfx { .. } => 51,
            Event::PtfxStop { .. } => 52,
            Event::Anim { .. } => 72,
            Event::AnimStop { .. } => 73,
            Event::TaskClear { .. } => 74,
            Event::Scenario { .. } => 75,
            Event::Attach { .. } => 76,
            Event::Detach { .. } => 77,
            Event::NetVehicle { .. } => 56,
            Event::BackWeapons { .. } => 57,
            Event::MapIpl { .. } => 64,
            Event::MapEntitySet { .. } => 65,
            Event::MapDoor { .. } => 66,
            Event::MapReset => 67,
            Event::SoundPlay { .. } => 80,
            Event::SoundStop { .. } => 81,
            Event::WantedSet { .. } => 88,
            Event::WantedRules { .. } => 89,
            Event::Sit { .. } => 104,
            Event::WeaponLook { .. } => 105,
            Event::Pickup { .. } => 112,
            Event::PickupOut { .. } => 113,
            Event::Convars { .. } => 114,
            Event::PlayerOrder { .. } => 120,
            Event::PlayerOrderRefused { .. } => 121,
            Event::Dress { .. } => 122,
            Event::Dressed { .. } => 123,
            Event::CarCondition { .. } => 124,
            Event::CarParts { .. } => 125,
            Event::CarPlate { .. } => 126,
            Event::CarDents { .. } => 127,
            Event::CarSet { .. } => 128,
        }
    }

    pub fn encode(&self, w: &mut Writer) {
        w.u8(self.type_id());
        match self {
            Event::Join { id, name } => {
                w.u8(*id);
                w.str(name, MAX_NAME);
            }
            Event::Leave { id } | Event::StreamIn { id } | Event::StreamOut { id } => w.u8(*id),
            Event::StreamPolicy { enter_m, exit_m, interval_ms } => {
                w.u16(*enter_m);
                w.u16(*exit_m);
                w.u16(*interval_ms);
            }
            Event::Chat { id, text } => {
                w.u8(*id);
                w.str(text, MAX_CHAT);
            }
            Event::EnterVehicle { seat } => w.u8(*seat),
            Event::ExitVehicle => {}
            Event::Shot { id, origin, dir, weapon } => {
                w.u8(*id);
                w.f64s(origin);
                w.f32s(dir);
                w.u32(*weapon);
            }
            Event::Hit { id, target, damage, weapon, component, flags, time_ms } => {
                w.u8(*id);
                w.u8(*target);
                w.u16(*damage);
                w.u32(*weapon);
                w.u16(*component);
                w.u8(*flags);
                w.u32(*time_ms);
            }
            Event::Loadout { rev, current, weapons } => {
                w.u16(*rev);
                w.u32(*current);
                let n = weapons.len().min(MAX_LOADOUT);
                w.u8(n as u8);
                for (hash, ammo) in &weapons[..n] {
                    w.u32(*hash);
                    w.u16(*ammo);
                }
            }
            Event::Projectile { id, weapon, model, origin, vel } => {
                w.u8(*id);
                w.u32(*weapon);
                w.u32(*model);
                w.f64s(origin);
                w.f32s(vel);
            }
            Event::Explosion { id, kind, pos, scale, shake, flags, owner } => {
                w.u8(*id);
                w.u16(*kind);
                w.f64s(pos);
                w.f32(*scale);
                w.f32(*shake);
                w.u8(*flags);
                w.u32(*owner);
            }
            Event::Health { id, health, armor, rev } => {
                w.u8(*id);
                w.u8(*health);
                w.u8(*armor);
                w.u8(*rev);
            }
            Event::Death { id, killer, weapon } => {
                w.u8(*id);
                w.u8(*killer);
                w.u32(*weapon);
            }
            Event::Respawn { id, pos, heading } => {
                w.u8(*id);
                w.f32s(pos);
                w.f32(*heading);
            }
            Event::VoiceSetup { range, channel, listen } => {
                w.f32(*range);
                w.u32(*channel);
                let n = listen.len().min(MAX_VOICE_CHANNELS);
                w.u8(n as u8);
                listen[..n].iter().for_each(|c| w.u32(*c));
            }
            Event::VoiceTarget { target, players, channels } => {
                w.u8(*target);
                let n = players.len().min(MAX_TARGET_PLAYERS);
                w.u8(n as u8);
                w.bytes(&players[..n]);
                let n = channels.len().min(MAX_VOICE_CHANNELS);
                w.u8(n as u8);
                channels[..n].iter().for_each(|c| w.u32(*c));
            }
            Event::VoiceEnd { id, gen } => {
                w.u8(*id);
                w.u8(*gen);
            }
            Event::MapIpl { name, state } => {
                w.str(name, crate::map::MAX_MAP_NAME);
                w.u8(*state);
            }
            Event::MapEntitySet { pos, name, state } => {
                w.f32s(pos);
                w.str(name, crate::map::MAX_MAP_NAME);
                w.u8(*state);
            }
            Event::MapDoor { hash, model, pos, state, ratio } => {
                w.u32(*hash);
                w.u32(*model);
                w.f32s(pos);
                w.u8(*state);
                match ratio {
                    None => w.u8(0),
                    Some(r) => {
                        w.u8(1);
                        w.f32(*r);
                    }
                }
            }
            Event::MapReset => {}
            Event::Pickup { id, model, pos, heading } => {
                w.u32(*id);
                w.u32(*model);
                w.f32s(pos);
                w.f32(*heading);
            }
            Event::PickupOut { id } => w.u32(*id),
            Event::Convars { parts } => crate::convar::encode(w, parts),
            Event::PlayerOrder { rev, order } => {
                w.u16(*rev);
                order.encode(w);
            }
            Event::PlayerOrderRefused { rev, why, text } => {
                w.u16(*rev);
                w.u8(*why);
                w.str(text, crate::order::MAX_ORDER_WHY);
            }
            Event::Dress { rev, items } => {
                w.u16(*rev);
                crate::outfit::encode(w, items.as_deref());
            }
            Event::Dressed { rev, why, refused, text } => {
                w.u16(*rev);
                w.u8(*why);
                crate::outfit::encode_refused(w, refused);
                w.str(text, crate::outfit::MAX_WHY);
            }
            Event::VoiceMuted { id, muted } => {
                w.u8(*id);
                w.u8(*muted);
            }
            Event::Fire { id, fire, handle, pos, children, gas } => {
                w.u8(*id);
                w.u32(*fire);
                w.u16(*handle);
                w.f64s(pos);
                w.u8(*children);
                w.u8(u8::from(*gas));
            }
            Event::FireOut { id, fire, handle } => {
                w.u8(*id);
                w.u32(*fire);
                w.u16(*handle);
            }
            Event::FireClear { id, pos, radius } => {
                w.u8(*id);
                w.f64s(pos);
                w.f32(*radius);
            }
            Event::Ptfx { id, handle, asset, effect, pos, rot, scale, entity, axis, flags } => {
                w.u8(*id);
                w.u16(*handle);
                w.u32(*asset);
                w.u32(*effect);
                w.f64s(pos);
                w.f32s(rot);
                w.f32(*scale);
                w.u32(*entity);
                w.u8(*axis);
                w.u8(*flags);
            }
            Event::PtfxStop { id, handle } => {
                w.u8(*id);
                w.u16(*handle);
            }
            Event::WantedSet { level } => w.u8(*level),
            Event::WantedRules { max, dispatch_off } => {
                w.u8(*max);
                w.u32(*dispatch_off);
            }
            Event::Anim { id, ped, dict, name, blend_in, blend_out, duration_ms, flags, rate } => {
                w.u8(*id);
                ped.encode(w);
                w.str(dict, anim::MAX_ANIM_NAME);
                w.str(name, anim::MAX_ANIM_NAME);
                w.f32(*blend_in);
                w.f32(*blend_out);
                w.u32(*duration_ms as u32);
                w.u32(*flags);
                w.f32(*rate);
            }
            Event::AnimStop { id, ped, dict, name, blend_out } => {
                w.u8(*id);
                ped.encode(w);
                w.str(dict, anim::MAX_ANIM_NAME);
                w.str(name, anim::MAX_ANIM_NAME);
                w.f32(*blend_out);
            }
            Event::TaskClear { id, ped, how } => {
                w.u8(*id);
                ped.encode(w);
                w.u8(*how);
            }
            Event::Scenario { id, ped, name, pos, heading, flags } => {
                w.u8(*id);
                ped.encode(w);
                w.str(name, anim::MAX_ANIM_NAME);
                w.f32s(pos);
                w.f32(*heading);
                w.u8(*flags);
            }
            Event::Attach { id, entity, to, bone, offset, rot, flags } => {
                w.u8(*id);
                entity.encode(w);
                to.encode(w);
                w.u32(*bone as u32);
                w.f32s(offset);
                w.f32s(rot);
                w.u8(*flags);
            }
            Event::Detach { id, entity, flags } => {
                w.u8(*id);
                entity.encode(w);
                w.u8(*flags);
            }
            Event::NetVehicle { net, epoch, class, ext, engine } => {
                net.encode(w);
                w.u16(*epoch);
                w.u8(*class);
                ext.encode(w);
                // NONE is allowed here (written raw, 0:0).
                w.u16(engine.index);
                w.u16(engine.gen);
            }
            Event::CarCondition { net, epoch, rev, condition } => {
                net.encode(w);
                w.u16(*epoch);
                w.u16(*rev);
                condition.encode(w);
            }
            Event::CarParts { net, epoch, rev, items } => {
                net.encode(w);
                w.u16(*epoch);
                w.u16(*rev);
                let n = items.len().min(MAX_LOOK);
                w.u8(n as u8);
                items[..n].iter().for_each(|i| w.u32(*i));
            }
            Event::CarPlate { car, rev, plate } => {
                car.encode(w);
                w.u16(*rev);
                w.bytes(&plate.0);
            }
            Event::CarDents { car, rev, part, parts, data } => {
                car.encode(w);
                w.u16(*rev);
                w.u8(*part);
                w.u8(*parts);
                w.u16(data.len() as u16);
                w.bytes(data);
            }
            Event::CarSet { net, epoch, rev, change } => {
                net.encode(w);
                w.u16(*epoch);
                w.u16(*rev);
                change.encode(w);
            }
            Event::BackWeapons { id, weapons } => {
                w.u8(*id);
                let n = weapons.len().min(MAX_BACK_WEAPONS);
                w.u8(n as u8);
                for hash in &weapons[..n] {
                    w.u32(*hash);
                }
            }
            Event::SoundPlay { id, sound, at, name, set, range } => {
                w.u8(*id);
                w.u16(*sound);
                at.encode(w);
                w.str(name, crate::sound::MAX_SOUND_NAME);
                w.str(set, crate::sound::MAX_SOUND_NAME);
                w.f32(*range);
            }
            Event::SoundStop { id, sound } => {
                w.u8(*id);
                w.u16(*sound);
            }
            Event::Weather { hash, blend } => {
                w.u32(*hash);
                w.f32(*blend);
            }
            Event::Clock { minutes } => w.u16(*minutes),
            Event::Outfit { id, items } => {
                w.u8(*id);
                encode_items(w, items);
            }
            Event::AmbientOutfit { key, items } => {
                w.u16(*key);
                encode_items(w, items);
            }
            Event::AmbientKill { key, how } => {
                w.u16(*key);
                w.u8(*how);
            }
            Event::WorldWeather { prev, next, blend } => {
                w.u32(*prev);
                w.u32(*next);
                w.f32(*blend);
            }
            Event::VehicleStatus { id, key, doors_open, doors_broken, tyres, windows, body, engine } => {
                w.u8(*id);
                w.u16(*key);
                w.u8(*doors_open);
                w.u8(*doors_broken);
                w.u8(*tyres);
                w.u8(*windows);
                w.u8(*body);
                w.u8(*engine);
            }
            Event::AmbientCombat { key, weapon, target, flags, shots } => {
                w.u16(*key);
                w.u32(*weapon);
                w.u8(*target);
                w.u8(*flags);
                w.u8(*shots);
            }
            Event::Wanted { id, level } => {
                w.u8(*id);
                w.u8(*level);
            }
            Event::WorldObject { id, model, pos, state } => {
                w.u8(*id);
                w.u32(*model);
                w.f32s(pos);
                w.u8(*state);
            }
            Event::VehicleLook { id, key, items } => {
                w.u8(*id);
                w.u16(*key);
                let n = items.len().min(MAX_LOOK);
                w.u8(n as u8);
                for i in &items[..n] {
                    w.u32(*i);
                }
            }
            Event::Sit { id, scenario } => {
                w.u8(*id);
                w.u32(*scenario);
            }
            Event::WeaponLook { id, weapon, items } => {
                w.u8(*id);
                w.u32(*weapon);
                let n = items.len().min(MAX_WEAPON_LOOK);
                w.u8(n as u8);
                for i in &items[..n] {
                    w.u32(*i);
                }
            }
            Event::PvpState { id, flags, team } => {
                w.u8(*id);
                w.u8(*flags);
                w.u8(*team);
            }
            Event::NetCreate { req, kind, model, pos } => {
                w.u16(*req);
                w.u8(*kind);
                w.u32(*model);
                w.f32s(pos);
            }
            Event::NetSpawn { net, owner, epoch, req, kind, model, pos } => {
                net.encode(w);
                w.u8(*owner);
                w.u16(*epoch);
                w.u16(*req);
                w.u8(*kind);
                w.u32(*model);
                w.f32s(pos);
            }
            Event::NetOwner { net, owner, epoch } => {
                net.encode(w);
                w.u8(*owner);
                w.u16(*epoch);
            }
            Event::NetDelete { net } => net.encode(w),
            Event::NetRefused { req, why } => {
                w.u16(*req);
                w.u8(*why);
            }
            Event::StateSet { bag, key, rev, value } => {
                bag.encode(w);
                w.str(key, crate::MAX_STATE_KEY);
                w.u64(*rev);
                encode_value(w, value);
            }
            Event::StateWrite { bag, key, value } => {
                bag.encode(w);
                w.str(key, crate::MAX_STATE_KEY);
                encode_value(w, value);
            }
            Event::StateChunk { data } => {
                let n = data.len().min(crate::STATE_CHUNK);
                w.u16(n as u16);
                w.bytes(&data[..n]);
            }
            Event::StateRefused { bag, key, why } => {
                bag.encode(w);
                w.str(key, crate::MAX_STATE_KEY);
                w.u8(*why);
            }
            Event::ScriptEvent { head, data } => encode_chunk(w, head, data),
            Event::Latent { id, part, data } => encode_latent(w, *id, part, data),
            Event::ResourceStart { .. } | Event::ResourceStop { .. } | Event::ResourceWant { .. } | Event::ResourceData { .. } => {
                crate::resource::encode(self, w)
            }
            Event::AmbientOffer { on } => w.u8(*on as u8),
            Event::AmbientHost { id } => w.u8(*id),
        }
    }

    pub fn decode(r: &mut Reader) -> Result<Self> {
        Ok(match r.u8()? {
            1 => Event::Join { id: r.u8()?, name: r.str(MAX_NAME)? },
            2 => Event::Leave { id: r.u8()? },
            3 => Event::Chat { id: r.u8()?, text: r.str(MAX_CHAT)? },
            4 => Event::EnterVehicle { seat: r.u8()? },
            5 => Event::ExitVehicle,
            6 => Event::Shot { id: r.u8()?, origin: r.f64s()?, dir: r.f32s()?, weapon: r.u32()? },
            7 => Event::Hit { id: r.u8()?, target: r.u8()?, damage: r.u16()?, weapon: r.u32()?, component: r.u16()?, flags: r.u8()?, time_ms: r.u32()? },
            8 => Event::Weather { hash: r.u32()?, blend: r.f32()? },
            9 => Event::Clock { minutes: r.u16()? },
            10 => Event::Outfit { id: r.u8()?, items: decode_items(r)? },
            11 => Event::AmbientOffer { on: r.u8()? != 0 },
            12 => Event::AmbientHost { id: r.u8()? },
            13 => Event::AmbientOutfit { key: r.u16()?, items: decode_items(r)? },
            14 => Event::AmbientKill { key: r.u16()?, how: r.u8()? },
            15 => Event::WorldWeather { prev: r.u32()?, next: r.u32()?, blend: r.f32()? },
            16 => Event::VehicleStatus { id: r.u8()?, key: r.u16()?, doors_open: r.u8()?, doors_broken: r.u8()?, tyres: r.u8()?, windows: r.u8()?, body: r.u8()?, engine: r.u8()? },
            17 => Event::AmbientCombat { key: r.u16()?, weapon: r.u32()?, target: r.u8()?, flags: r.u8()?, shots: r.u8()? },
            18 => Event::Wanted { id: r.u8()?, level: r.u8()? },
            19 => {
                let (id, key) = (r.u8()?, r.u16()?);
                let n = (r.u8()? as usize).min(MAX_LOOK);
                let mut items = Vec::with_capacity(n);
                for _ in 0..n {
                    items.push(r.u32()?);
                }
                Event::VehicleLook { id, key, items }
            }
            20 => Event::WorldObject { id: r.u8()?, model: r.u32()?, pos: r.f32s()?, state: r.u8()? },
            104 => Event::Sit { id: r.u8()?, scenario: r.u32()? },
            105 => {
                let (id, weapon, n) = (r.u8()?, r.u32()?, r.u8()? as usize);
                if n > MAX_WEAPON_LOOK {
                    return Err(Error::BadValue("weapon look"));
                }
                let mut items = Vec::with_capacity(n);
                for _ in 0..n {
                    items.push(r.u32()?);
                }
                Event::WeaponLook { id, weapon, items }
            }
            21 => Event::PvpState { id: r.u8()?, flags: r.u8()?, team: r.u8()? },
            22 => Event::NetCreate { req: r.u16()?, kind: net_kind(r)?, model: r.u32()?, pos: r.f32s()? },
            23 => Event::NetSpawn {
                net: NetId::decode(r)?,
                owner: r.u8()?,
                epoch: r.u16()?,
                req: r.u16()?,
                kind: net_kind(r)?,
                model: r.u32()?,
                pos: r.f32s()?,
            },
            24 => Event::NetOwner { net: NetId::decode(r)?, owner: r.u8()?, epoch: r.u16()? },
            25 => Event::NetDelete { net: NetId::decode(r)? },
            26 => Event::NetRefused { req: r.u16()?, why: r.u8()? },
            27 => Event::StateSet { bag: BagId::decode(r)?, key: decode_key(r)?, rev: r.u64()?, value: decode_value(r)? },
            28 => Event::StateWrite { bag: BagId::decode(r)?, key: decode_key(r)?, value: decode_value(r)? },
            115 => Event::StateChunk { data: decode_piece(r)? },
            29 => Event::StateRefused { bag: BagId::decode(r)?, key: decode_key(r)?, why: r.u8()? },
            30 => Event::StreamIn { id: r.u8()? },
            31 => Event::StreamOut { id: r.u8()? },
            32 => Event::StreamPolicy { enter_m: r.u16()?, exit_m: r.u16()?, interval_ms: r.u16()? },
            33 => decode_chunk(r)?,
            96 => decode_latent(r)?,
            k @ 34..=37 => crate::resource::decode(k, r)?,
            38 => {
                let (rev, current) = (r.u16()?, r.u32()?);
                let n = r.u8()? as usize;
                if n > MAX_LOADOUT {
                    return Err(Error::BadValue("loadout count"));
                }
                let weapons = (0..n).map(|_| Ok((r.u32()?, r.u16()?))).collect::<Result<_>>()?;
                Event::Loadout { rev, current, weapons }
            }
            39 => Event::Projectile { id: r.u8()?, weapon: r.u32()?, model: r.u32()?, origin: r.f64s()?, vel: r.f32s()? },
            40 => Event::Explosion { id: r.u8()?, kind: r.u16()?, pos: r.f64s()?, scale: r.f32()?, shake: r.f32()?, flags: r.u8()?, owner: r.u32()? },
            41 => Event::Health { id: r.u8()?, health: r.u8()?, armor: r.u8()?, rev: r.u8()? },
            42 => Event::Death { id: r.u8()?, killer: r.u8()?, weapon: r.u32()? },
            43 => Event::Respawn { id: r.u8()?, pos: r.f32s()?, heading: r.f32()? },
            44 => {
                let range = r.f32()?;
                if !valid_range(range) {
                    return Err(Error::BadValue("voice range"));
                }
                let channel = r.u32()?;
                let n = r.u8()? as usize;
                if n > MAX_VOICE_CHANNELS {
                    return Err(Error::BadValue("voice listen count"));
                }
                let listen = (0..n).map(|_| r.u32()).collect::<Result<_>>()?;
                Event::VoiceSetup { range, channel, listen }
            }
            45 => {
                let target = r.u8()?;
                if !(1..=MAX_VOICE_TARGET).contains(&target) {
                    return Err(Error::BadValue("voice target"));
                }
                let n = r.u8()? as usize;
                if n > MAX_TARGET_PLAYERS {
                    return Err(Error::BadValue("voice target players"));
                }
                let players = r.take(n)?.to_vec();
                let n = r.u8()? as usize;
                if n > MAX_VOICE_CHANNELS {
                    return Err(Error::BadValue("voice target channels"));
                }
                let channels = (0..n).map(|_| r.u32()).collect::<Result<_>>()?;
                Event::VoiceTarget { target, players, channels }
            }
            46 => Event::VoiceEnd { id: r.u8()?, gen: r.u8()? },
            47 => {
                let (id, muted) = (r.u8()?, r.u8()?);
                if muted > 1 {
                    return Err(Error::BadValue("voice muted"));
                }
                Event::VoiceMuted { id, muted }
            }
            48 => {
                let (id, fire, handle, pos) = (r.u8()?, r.u32()?, r.u16()?, r.f64s()?);
                let children = r.u8()?;
                if children > MAX_FIRE_CHILDREN {
                    return Err(Error::BadValue("fire children"));
                }
                let gas = match r.u8()? {
                    0 => false,
                    1 => true,
                    _ => return Err(Error::BadValue("fire gas")),
                };
                Event::Fire { id, fire, handle, pos, children, gas }
            }
            49 => Event::FireOut { id: r.u8()?, fire: r.u32()?, handle: r.u16()? },
            50 => {
                let (id, pos, radius) = (r.u8()?, r.f64s()?, r.f32()?);
                if !valid_clear_radius(radius) {
                    return Err(Error::BadValue("fire clear radius"));
                }
                Event::FireClear { id, pos, radius }
            }
            51 => {
                let (id, handle, asset, effect, pos, rot) = (r.u8()?, r.u16()?, r.u32()?, r.u32()?, r.f64s()?, r.f32s()?);
                let scale = r.f32()?;
                if !valid_ptfx_scale(scale) {
                    return Err(Error::BadValue("ptfx scale"));
                }
                let (entity, axis, flags) = (r.u32()?, r.u8()?, r.u8()?);
                if axis & !crate::effects::ptfx_axis::ALL != 0 || flags & !crate::effects::ptfx_flags::ALL != 0 {
                    return Err(Error::BadValue("ptfx flags"));
                }
                Event::Ptfx { id, handle, asset, effect, pos, rot, scale, entity, axis, flags }
            }
            52 => Event::PtfxStop { id: r.u8()?, handle: r.u16()? },
            // SixM v0.2 (protocol 13): scripted animations and attachments (anim.rs).
            72 => {
                let (id, ped) = (r.u8()?, EntityRef::decode(r)?);
                let (dict, name) = (anim::name(r, false)?, anim::name(r, false)?);
                let [blend_in, blend_out] = anim::finite([r.f32()?, r.f32()?], "anim blend")?;
                let (duration_ms, flags) = (r.u32()? as i32, r.u32()?);
                let [rate] = anim::finite([r.f32()?], "anim rate")?;
                if !(0.0..=anim::MAX_ANIM_RATE).contains(&rate) {
                    return Err(Error::BadValue("anim rate"));
                }
                Event::Anim { id, ped, dict, name, blend_in, blend_out, duration_ms, flags, rate }
            }
            73 => {
                let (id, ped) = (r.u8()?, EntityRef::decode(r)?);
                let (dict, name) = (anim::name(r, false)?, anim::name(r, false)?);
                let [blend_out] = anim::finite([r.f32()?], "anim blend")?;
                Event::AnimStop { id, ped, dict, name, blend_out }
            }
            74 => {
                let (id, ped, how) = (r.u8()?, EntityRef::decode(r)?, r.u8()?);
                if how > anim::clear_how::SECONDARY {
                    return Err(Error::BadValue("task clear"));
                }
                Event::TaskClear { id, ped, how }
            }
            75 => {
                let (id, ped, name) = (r.u8()?, EntityRef::decode(r)?, anim::name(r, false)?);
                let pos = anim::finite(r.f32s()?, "scenario place")?;
                let [heading] = anim::finite([r.f32()?], "scenario heading")?;
                Event::Scenario { id, ped, name, pos, heading, flags: r.u8()? & 3 }
            }
            76 => {
                let (id, entity, to, bone) = (r.u8()?, EntityRef::decode(r)?, EntityRef::decode(r)?, r.u32()? as i32);
                let offset = anim::finite(r.f32s()?, "attach offset")?;
                let rot = anim::finite(r.f32s()?, "attach rotation")?;
                if offset.iter().any(|v| v.abs() > anim::MAX_ATTACH_OFFSET) || entity.key() == to.key() {
                    return Err(Error::BadValue("attach"));
                }
                Event::Attach { id, entity, to, bone, offset, rot, flags: r.u8()? & 15 }
            }
            77 => Event::Detach { id: r.u8()?, entity: EntityRef::decode(r)?, flags: r.u8()? & 3 },
            56 => {
                let (net, epoch, class, ext) = (NetId::decode(r)?, r.u16()?, r.u8()?, VehicleExt::decode(r)?);
                let engine = NetId { index: r.u16()?, gen: r.u16()? };
                if !engine.is_none() && (engine.gen == 0 || engine.index as usize > crate::MAX_NET_ENTITIES) || engine.is_none() && engine.gen != 0 {
                    return Err(Error::BadValue("train engine"));
                }
                Event::NetVehicle { net, epoch, class, ext, engine }
            }
            57 => {
                let id = r.u8()?;
                let n = r.u8()? as usize;
                if n > MAX_BACK_WEAPONS {
                    return Err(Error::BadValue("back weapon count"));
                }
                let mut weapons = Vec::with_capacity(n);
                for _ in 0..n {
                    let hash = r.u32()?;
                    if hash == 0 || weapons.contains(&hash) {
                        return Err(Error::BadValue("back weapon"));
                    }
                    weapons.push(hash);
                }
                Event::BackWeapons { id, weapons }
            }
            64 => {
                let name = r.str(crate::map::MAX_MAP_NAME)?;
                Event::MapIpl { name, state: map_state(r)? }
            }
            65 => {
                let pos = r.f32s()?;
                let name = r.str(crate::map::MAX_MAP_NAME)?;
                Event::MapEntitySet { pos, name, state: map_state(r)? }
            }
            66 => {
                let (hash, model, pos) = (r.u32()?, r.u32()?, r.f32s()?);
                let state = r.u8()?;
                if state > crate::map::door_state::MAX && state != crate::map::door_state::REMOVED {
                    return Err(Error::BadValue("door state"));
                }
                let ratio = match r.u8()? {
                    0 => None,
                    1 => match r.f32()? {
                        v if (-1.0..=1.0).contains(&v) => Some(v),
                        _ => return Err(Error::BadValue("door open ratio")),
                    },
                    _ => return Err(Error::BadValue("door open ratio tag")),
                };
                Event::MapDoor { hash, model, pos, state, ratio }
            }
            67 => Event::MapReset,
            112 => {
                let (id, model, pos, heading) = (r.u32()?, r.u32()?, [r.f32()?, r.f32()?, r.f32()?], r.f32()?);
                if !crate::pickup::valid_place(&pos) {
                    return Err(Error::BadValue("pickup place"));
                }
                if !(0.0..360.0).contains(&heading) {
                    return Err(Error::BadValue("pickup heading"));
                }
                Event::Pickup { id, model, pos, heading }
            }
            113 => Event::PickupOut { id: r.u32()? },
            114 => Event::Convars { parts: crate::convar::decode(r)? },
            120 => Event::PlayerOrder { rev: r.u16()?, order: crate::order::PlayerOrder::decode(r)? },
            121 => Event::PlayerOrderRefused { rev: r.u16()?, why: r.u8()?, text: r.str(crate::order::MAX_ORDER_WHY)? },
            122 => Event::Dress { rev: r.u16()?, items: crate::outfit::decode(r)? },
            123 => Event::Dressed { rev: r.u16()?, why: r.u8()?, refused: crate::outfit::decode_refused(r)?, text: r.str(crate::outfit::MAX_WHY)? },
            124 => Event::CarCondition { net: NetId::decode(r)?, epoch: r.u16()?, rev: r.u16()?, condition: Condition::decode(r)? },
            125 => {
                let (net, epoch, rev, n) = (NetId::decode(r)?, r.u16()?, r.u16()?, r.u8()?);
                let items = (0..n).map(|_| r.u32()).collect::<Result<Vec<_>>>()?;
                if !crate::car::valid_parts(&items) {
                    return Err(Error::BadValue("car parts"));
                }
                Event::CarParts { net, epoch, rev, items }
            }
            126 => Event::CarPlate { car: CarRef::decode(r)?, rev: r.u16()?, plate: Plate::decode(r)? },
            127 => {
                let (car, rev, part, parts, n) = (CarRef::decode(r)?, r.u16()?, r.u8()?, r.u8()?, r.u16()? as usize);
                if part >= parts || parts > crate::car::MAX_DENT_PARTS || n > crate::car::DENT_CHUNK {
                    return Err(Error::BadValue("dents"));
                }
                Event::CarDents { car, rev, part, parts, data: r.take(n)?.to_vec() }
            }
            128 => Event::CarSet { net: NetId::decode(r)?, epoch: r.u16()?, rev: r.u16()?, change: Change::decode(r)? },
            80 => {
                let (id, sound, at) = (r.u8()?, r.u16()?, crate::sound::SoundAt::decode(r)?);
                let (name, set) = (r.str(crate::sound::MAX_SOUND_NAME)?, r.str(crate::sound::MAX_SOUND_NAME)?);
                if name.is_empty() {
                    return Err(Error::BadValue("sound name"));
                }
                let range = r.f32()?;
                if !crate::sound::valid_range(range) {
                    return Err(Error::BadValue("sound range"));
                }
                Event::SoundPlay { id, sound, at, name, set, range }
            }
            81 => Event::SoundStop { id: r.u8()?, sound: r.u16()? },
            88 => {
                let level = r.u8()?;
                if level > MAX_WANTED_LEVEL {
                    return Err(Error::BadValue("wanted level"));
                }
                Event::WantedSet { level }
            }
            89 => {
                let (max, dispatch_off) = (r.u8()?, r.u32()?);
                if max > MAX_WANTED_LEVEL || dispatch_off & !dispatch::ALL != 0 {
                    return Err(Error::BadValue("wanted rules"));
                }
                Event::WantedRules { max, dispatch_off }
            }
            t => return Err(Error::UnknownEvent(t)),
        })
    }

    /// Bytes this event takes in the reliable part, `rseq` and length prefix included.
    pub fn wire_len(&self) -> usize {
        let mut w = Writer::default();
        self.encode(&mut w);
        4 + w.buf.len()
    }
}

/// SixM v0.2 (protocol 12): an IPL or entity set state ([`crate::map::map_state`]).
fn map_state(r: &mut Reader) -> Result<u8> {
    match r.u8()? {
        s @ 0..=crate::map::map_state::MAX => Ok(s),
        _ => Err(Error::BadValue("map state")),
    }
}

fn net_kind(r: &mut Reader) -> Result<u8> {
    match r.u8()? {
        k @ 1..=crate::net_kind::MAX => Ok(k),
        _ => Err(Error::BadValue("net kind")),
    }
}

/// A Hello or Refuse from a peer on another [`PROTO`] (see [`Packet::decode_mismatched`]).
#[derive(Clone, Debug, PartialEq)]
pub struct Mismatched {
    /// The peer's protocol version.
    pub proto: u16,
    pub msg: Message,
}

/// A whole UDP payload.
#[derive(Clone, Debug, PartialEq)]
pub struct Packet {
    pub header: Header,
    /// Reliable events with their `rseq`, at most `MAX_RELIABLE_IN_FLIGHT`.
    pub events: Vec<(u16, Event)>,
    pub msg: Message,
}

impl Packet {
    /// Encodes the packet. Errors if it would exceed `MAX_PACKET` or carry too many events.
    pub fn encode(&self) -> Result<Vec<u8>> {
        if self.events.len() > MAX_RELIABLE_IN_FLIGHT {
            return Err(Error::BadValue("too many reliable events"));
        }
        let mut w = Writer { buf: Vec::with_capacity(256) };
        w.u32(MAGIC);
        w.u16(PROTO);
        w.u8(self.msg.kind());
        w.u8(if self.events.is_empty() { 0 } else { FLAG_RELIABLE });
        w.u32(self.header.session);
        w.u16(self.header.seq);
        w.u16(self.header.ack);
        w.u32(self.header.ack_bits);
        if !self.events.is_empty() {
            w.u8(self.events.len() as u8);
            for (rseq, ev) in &self.events {
                w.u16(*rseq);
                let at = w.buf.len();
                w.u16(0);
                ev.encode(&mut w);
                let len = (w.buf.len() - at - 2) as u16;
                w.buf[at..at + 2].copy_from_slice(&len.to_le_bytes());
            }
        }
        self.msg.encode(&mut w);
        if w.buf.len() > MAX_PACKET {
            return Err(Error::TooBig(w.buf.len()));
        }
        Ok(w.buf)
    }

    /// Reads just enough to tell whether bytes are a ReVIved packet of our `PROTO`.
    pub fn peek_proto(buf: &[u8]) -> Result<u16> {
        let mut r = Reader::new(buf);
        if r.u32()? != MAGIC {
            return Err(Error::BadMagic);
        }
        r.u16()
    }

    /// Encodes the packet stamped with protocol version `proto` instead of [`PROTO`]. Only for a Refuse
    /// without reliable events, whose layout every version shares: the answer to a mismatched Hello.
    pub fn encode_as(&self, proto: u16) -> Result<Vec<u8>> {
        if !matches!(self.msg, Message::Refuse { .. }) || !self.events.is_empty() {
            return Err(Error::BadValue("only a bare Refuse crosses versions"));
        }
        let mut bytes = self.encode()?;
        bytes[4..6].copy_from_slice(&proto.to_le_bytes());
        Ok(bytes)
    }

    /// SixM v0.2: reads a datagram from a peer on another protocol version, when it is one of the
    /// messages every version lays out the same way: a Hello (so a server can say why it refuses) or a
    /// Refuse (so a client can show it), without reliable events. Anything else, or a packet of our own
    /// version, is an error.
    pub fn decode_mismatched(buf: &[u8]) -> Result<Mismatched> {
        if buf.len() > MAX_PACKET {
            return Err(Error::TooBig(buf.len()));
        }
        let mut r = Reader::new(buf);
        if r.u32()? != MAGIC {
            return Err(Error::BadMagic);
        }
        let proto = r.u16()?;
        if proto == PROTO {
            return Err(Error::BadValue("not a mismatched version"));
        }
        let kind = r.u8()?;
        let flags = r.u8()?;
        if !matches!(kind, 1 | 4) || flags & FLAG_RELIABLE != 0 {
            return Err(Error::BadProto(proto));
        }
        let _header = (r.u32()?, r.u16()?, r.u16()?, r.u32()?);
        let msg = Message::decode(kind, &mut r)?;
        if r.remaining() != 0 {
            return Err(Error::Trailing(r.remaining()));
        }
        Ok(Mismatched { proto, msg })
    }

    pub fn decode(buf: &[u8]) -> Result<Self> {
        if buf.len() > MAX_PACKET {
            return Err(Error::TooBig(buf.len()));
        }
        let mut r = Reader::new(buf);
        if r.u32()? != MAGIC {
            return Err(Error::BadMagic);
        }
        let proto = r.u16()?;
        if proto != PROTO {
            return Err(Error::BadProto(proto));
        }
        let kind = r.u8()?;
        let flags = r.u8()?;
        let header = Header { session: r.u32()?, seq: r.u16()?, ack: r.u16()?, ack_bits: r.u32()?, ..Default::default() };
        let mut events = Vec::new();
        if flags & FLAG_RELIABLE != 0 {
            let n = r.u8()? as usize;
            if n == 0 || n > MAX_RELIABLE_IN_FLIGHT {
                return Err(Error::BadValue("reliable count"));
            }
            for _ in 0..n {
                let rseq = r.u16()?;
                let len = r.u16()? as usize;
                let mut er = Reader::new(r.take(len)?);
                let ev = Event::decode(&mut er)?;
                if er.remaining() != 0 {
                    return Err(Error::Trailing(er.remaining()));
                }
                events.push((rseq, ev));
            }
        }
        let msg = Message::decode(kind, &mut r)?;
        if r.remaining() != 0 {
            return Err(Error::Trailing(r.remaining()));
        }
        Ok(Packet { header, events, msg })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{flags, MoveMode, PlayerOrder, VehicleState};

    fn vehicle_state(i: u8) -> PlayerState {
        let mut s = PlayerState {
            pos: [i as f64 * 100.0, -5000.0, 12.5],
            move_mode: MoveMode::Sprint,
            health: 150,
            ..Default::default()
        };
        s.set(flags::FIRING, true);
        s.set_vehicle(Some(VehicleState { model: 9, rot: [0.0, 0.0, 0.7, 0.7], colours: Some([12, 0, 111, 156]), ..Default::default() }));
        s
    }

    #[test]
    fn invalid_health_acknowledgement_tag_is_rejected() {
        let packet = Packet { header: Header::default(), events: vec![], msg: Message::State {
            client_time_us: 0, state: PlayerState::default(), health_rev: None, order_rev: 0,
        }};
        let mut bytes = packet.encode().unwrap();
        let tag = bytes.len() - 3; // the order revision follows
        bytes[tag] = 2;
        assert_eq!(Packet::decode(&bytes), Err(Error::BadValue("health acknowledgement tag")));
    }

    /// SixM v0.3 (protocol 22): a full server of longest names still has a Welcome that fits one datagram with
    /// room for reliable events, and the split never drops anyone.
    #[test]
    fn welcome_roster_fits_at_the_player_limit() {
        let peers: Vec<(u8, String)> = (1..MAX_PLAYERS).map(|i| (i, format!("{i:0>24}"))).collect();
        let fit = welcome_fit(&peers);
        assert!(fit > 0 && fit < peers.len(), "{fit}");
        let msg = Message::Welcome {
            player_id: MAX_PLAYERS, tick_rate: 20, server_time_us: u64::MAX, players: peers[..fit].to_vec(),
            max_players: MAX_PLAYERS, more: (peers.len() - fit) as u8,
        };
        let header = Header { session: 1, ..Default::default() };
        let len = Packet { header, events: Vec::new(), msg: msg.clone() }.encode().unwrap().len();
        assert!(len + 200 <= MAX_PACKET, "{len}");
        let decoded = Packet::decode(&Packet { header, events: Vec::new(), msg: msg.clone() }.encode().unwrap()).unwrap();
        assert_eq!(decoded.msg, msg);
        let short: Vec<(u8, String)> = (1..MAX_PLAYERS).map(|i| (i, format!("p{i}"))).collect();
        assert_eq!(welcome_fit(&short), short.len());
        assert_eq!(welcome_fit(&[]), 0);
    }

    fn all_messages() -> Vec<Message> {
        vec![
            Message::Hello { name: "riley42".into(), password_hash: [7; 32], version: [0, 1, 3], exe_sha256: [9; 32] },
            Message::Challenge { salt: [3; 16] },
            Message::Welcome { player_id: 2, tick_rate: 20, server_time_us: 123_456_789, players: vec![(1, "bot".into())], max_players: 48, more: 3 },
            Message::Refuse { reason: RefuseReason::WrongBuild, text: "exe hash differs".into() },
            Message::State { client_time_us: 42, state: vehicle_state(1), health_rev: Some(200), order_rev: 0xFFFE },
            Message::State { client_time_us: 43, state: vehicle_state(1), health_rev: None, order_rev: 0 },
            Message::State { client_time_us: 44, state: vehicle_state(1), health_rev: Some(0), order_rev: 0 },
            Message::Snapshot {
                server_time_us: 99,
                players: (0..8).map(|i| SnapshotEntry { id: i, age_ms: 30, state: vehicle_state(i) }.into()).collect(),
            },
            // SixM v0.2 (protocol 20): whole states and deltas side by side.
            Message::Snapshot {
                server_time_us: 100,
                players: (0..20u8).map(|i| {
                    let base = vehicle_state(i).as_received();
                    let mut new = base;
                    new.pos[0] += f64::from(i) * 0.7;
                    new.vehicle.as_mut().unwrap().throttle = i;
                    let delta = StateDelta::between(&base, &new).unwrap();
                    let body = if i % 9 == 4 { UpdateBody::Full(new) } else { UpdateBody::Delta { back: i + 1, delta } };
                    SnapshotUpdate { id: i, age_ms: 1 << (i % 16), body }
                }).collect(),
            },
            Message::Ping { t0: 1 },
            Message::Pong { t0: 1, t1: 2 },
            Message::Events,
            Message::Bulk { seq: 70_000, data: vec![1, 2, 3] },
            Message::BulkAck { next: 9, sack: [0xa5; crate::bulk::SACK_BYTES] },
            Message::Bye { reason: 0 },
            Message::Ambient { time_us: 5, entities: (0..12).map(ambient).collect() },
            Message::Entities { time_us: 6, writes: (1..=16).map(write).collect() },
            Message::AuthChallenge { scope: [4; 32], nonce: [5; 32] },
            Message::KeyRequest { key: [9; 32] },
            Message::ServerKey { server: [1; 32], key: [2; 32], signature: [3; 64], files: String::new() },
            Message::ServerKey { server: [1; 32], key: [2; 32], signature: [3; 64], files: "https://files.example.com".into() },
            Message::Card(CardMsg::Offer { card: 7, size: 70_000, change: 3 }),
            Message::Card(CardMsg::Piece { card: 7, index: 260, data: vec![9; crate::card::PIECE_BYTES] }),
            Message::Card(CardMsg::Got { card: 7, n: 2, have: 5 }),
            Message::Card(CardMsg::Get { card: 7, from: 300, count: 16 }),
            Message::Card(CardMsg::Answer { card: 7, n: 2, piece: 1, pieces: 3, data: vec![1, 2, 3] }),
            Message::AuthProof { nonce: [5; 32], key: [6; 32], signature: [8; 64], game_host: HostInfo::new("vodka", "0.8.1", "1.0.2.1", 1) },
            Message::Connecting { text: "Checking your connection: 3 of 7".into(), position: 2, queued: 9 },
            Message::Voice { speaker: 2, gen: 1, epoch: 4, target: 0, range_dm: 150, seq: 7, frame: vec![1, 2, 3] },
            Message::ModsRequest { nonce: [5; 32] },
            Message::ModsReport { nonce: [5; 32], total: 0, part: 0, mods: vec![] },
            Message::ModsReport { nonce: [5; 32], total: 9, part: 1, mods: vec![mod_entry(9)] },
        ]
    }

    use crate::card::CardMsg;
    use crate::mods::MAX_MOD_NAME;

    fn mod_entry(i: u8) -> ModEntry {
        ModEntry { name: format!("mod-{i}.asi"), sha256: [i; 32] }
    }

    #[test]
    fn a_full_mods_report_fits_and_wrong_counts_are_refused() {
        let nonce = [1; 32];
        let long = |i: u8| ModEntry { name: format!("{i}{}", "x".repeat(MAX_MOD_NAME - 1)), sha256: [i; 32] };
        let pack = |msg| Packet { header: Header::default(), events: vec![], msg };
        let full = pack(Message::ModsReport { nonce, total: 300, part: 15, mods: (0..8).map(long).collect() });
        let bytes = full.encode().unwrap();
        assert!(bytes.len() <= MAX_PACKET);
        assert_eq!(Packet::decode(&bytes).unwrap(), full);
        for (total, part, n) in [(300, 16, 8), (9, 1, 2), (9, 0, 1), (9, 2, 0), (0, 0, 1), (0, 1, 0), (8, 1, 0)] {
            let bad = pack(Message::ModsReport { nonce, total, part, mods: (0..n).map(mod_entry).collect() });
            assert_eq!(Packet::decode(&bad.encode().unwrap()), Err(Error::BadValue("mod report part")), "{total} {part} {n}");
        }
    }

    #[test]
    fn snapshot_update_lengths_match_the_wire() {
        for msg in all_messages() {
            let Message::Snapshot { players, .. } = msg else { continue };
            for u in players {
                let mut w = Writer::default();
                u.encode(&mut w);
                assert_eq!(w.buf.len(), u.encoded_len());
            }
        }
        // An age past u16 is refused, not cut.
        let mut r = Reader::new(&[1, 0, 0x80, 0x80, 0x04]);
        assert_eq!(SnapshotUpdate::decode(&mut r), Err(Error::BadValue("snapshot age")));
    }

    #[test]
    fn connecting_text_is_cut_at_its_limit_on_a_char_boundary() {
        let long = "é".repeat(MAX_CONNECTING_TEXT);
        let p = Packet { header: Header::default(), events: vec![], msg: Message::Connecting { text: long, position: 0, queued: 0 } };
        let back = Packet::decode(&p.encode().unwrap()).unwrap();
        let Message::Connecting { text, .. } = back.msg else { panic!("not Connecting") };
        assert!(text.len() <= MAX_CONNECTING_TEXT && text.chars().all(|c| c == 'é'));
    }

    fn write(i: u16) -> EntityWrite {
        EntityWrite { net: NetId { index: i, gen: 9 }, epoch: 3, pos: [i as f64, -2.0, 30.0], rot: [0.0, 0.0, 0.6, 0.8], vel: [1.0, 2.0, 0.0], health: 1000 }
    }

    #[test]
    fn entities_message_holds_sixteen_and_refuses_more() {
        let p = Packet { header: Header::default(), events: vec![], msg: Message::Entities { time_us: 1, writes: (1..=16).map(write).collect() } };
        let bytes = p.encode().unwrap();
        assert_eq!(bytes.len(), HEADER_LEN + 9 + 16 * crate::ENTITY_WRITE_LEN);
        assert!(bytes.len() <= MAX_PACKET);
        let more = Packet { msg: Message::Entities { time_us: 1, writes: (1..=20).map(write).collect() }, ..p.clone() };
        assert_eq!(Packet::decode(&more.encode().unwrap()).unwrap(), p);
        let mut bad = bytes.clone();
        bad[HEADER_LEN + 8] = 17;
        assert_eq!(Packet::decode(&bad), Err(Error::BadValue("entity write count")));
        // An id with generation 0 (never issued) is refused.
        let mut gen0 = bytes;
        gen0[HEADER_LEN + 9 + 2..HEADER_LEN + 9 + 4].copy_from_slice(&0u16.to_le_bytes());
        assert_eq!(Packet::decode(&gen0), Err(Error::BadValue("net id")));
    }

    /// Bytes a protocol-0 build (SixM 0.0.91 and older) sends as its Hello: the v0 header and Hello layout.
    fn v0_hello() -> Vec<u8> {
        let mut w = Writer::default();
        w.u32(MAGIC);
        w.u16(0);
        w.u8(1);
        w.u8(0);
        w.u32(0);
        w.u16(0);
        w.u16(0);
        w.u32(0);
        w.str("oldclient", MAX_NAME);
        w.bytes(&[0; 32]);
        [0u16, 0, 91].iter().for_each(|v| w.u16(*v));
        w.bytes(&[7; 32]);
        w.buf
    }

    #[test]
    fn mismatched_hello_is_read_and_answered_in_the_senders_version() {
        let old = v0_hello();
        assert_eq!(Packet::decode(&old), Err(Error::BadProto(0)));
        let m = Packet::decode_mismatched(&old).unwrap();
        assert_eq!(m.proto, 0);
        assert!(matches!(m.msg, Message::Hello { ref name, version: [0, 0, 91], .. } if name == "oldclient"));
        let refuse = Packet { header: Header::default(), events: vec![], msg: Message::Refuse { reason: RefuseReason::WrongVersion, text: "update".into() } };
        let bytes = refuse.encode_as(0).unwrap();
        // What a protocol-0 decoder sees: its own version, then the unchanged Refuse layout.
        assert_eq!(Packet::peek_proto(&bytes), Ok(0));
        assert_eq!(&bytes[6..8], &[4, 0]);
        assert_eq!(bytes[HEADER_LEN], RefuseReason::WrongVersion as u8);
        assert_eq!(Packet::decode_mismatched(&bytes).unwrap().msg, refuse.msg);
        // Our own version and other kinds do not go through this path.
        assert!(Packet::decode_mismatched(&refuse.encode().unwrap()).is_err());
        let mut ping = Packet { header: Header::default(), events: vec![], msg: Message::Ping { t0: 1 } }.encode().unwrap();
        ping[4] = 0;
        assert_eq!(Packet::decode_mismatched(&ping), Err(Error::BadProto(0)));
        assert!(Packet { header: Header::default(), events: vec![], msg: Message::Ping { t0: 1 } }.encode_as(0).is_err());
    }

    fn ambient(i: u16) -> crate::AmbientEntity {
        crate::AmbientEntity { key: i, model: 7, pos: [i as f64, 2.0, 3.0], rot: [0.0, 0.0, 0.0, 1.0], ..Default::default() }
    }

    #[test]
    fn ambient_message_holds_twenty_four_and_refuses_more() {
        let p = Packet { header: Header::default(), events: vec![], msg: Message::Ambient { time_us: 1, entities: (0..24).map(ambient).collect() } };
        let bytes = p.encode().unwrap();
        assert_eq!(bytes.len(), HEADER_LEN + 9 + 24 * crate::AMBIENT_ENTITY_LEN);
        // More than 24 given: the encoder sends the first 24.
        let more = Packet { msg: Message::Ambient { time_us: 1, entities: (0..30).map(ambient).collect() }, ..p.clone() };
        assert_eq!(Packet::decode(&more.encode().unwrap()).unwrap(), p);
        // A count over 24 on the wire is refused.
        let mut bad = bytes.clone();
        bad[HEADER_LEN + 8] = 25;
        assert_eq!(Packet::decode(&bad), Err(Error::BadValue("ambient count")));
    }

    fn all_events() -> Vec<Event> {
        vec![
            Event::Join { id: 1, name: "bot".into() },
            Event::Leave { id: 1 },
            Event::Chat { id: 1, text: "hi 👋".into() },
            Event::PvpState { id: 3, flags: pvp_flags::ACTIVE | (3 << pvp_flags::RULE_SHIFT), team: 2 },
            Event::Outfit { id: 3, items: vec![[0xdead_beef, 2], [7, 0]] },
            Event::AmbientOutfit { key: 0xBEEF, items: vec![[1, 2], [3, 4], [5, 6]] },
            Event::AmbientKill { key: 0xBEEF, how: 2 },
            Event::WorldWeather { prev: 0xAAAA_0001, next: 0xBBBB_0002, blend: 0.25 },
            Event::VehicleStatus { id: 3, key: 0x1234, doors_open: 0b101, doors_broken: 1, tyres: 2, windows: 0x80, body: 200, engine: 250 },
            Event::AmbientCombat { key: 0x0102, weapon: 0x7F02_43FE, target: 3, flags: 0b101, shots: 250 },
            Event::Wanted { id: 2, level: 3 },
            Event::WorldObject { id: 2, model: 0x9614_E598, pos: [-920.5, -1043.0, 7.5], state: 3 },
            Event::VehicleLook { id: 0, key: 0x0018, items: vec![0xAABB_CCDD, 1, 2, 3] },
            Event::Sit { id: 2, scenario: 0xC0FF_EE01 },
            Event::WeaponLook { id: 2, weapon: 77, items: vec![0xAABB_CCDD, 5] },
            Event::WeaponLook { id: 0, weapon: 77, items: vec![] },
            Event::EnterVehicle { seat: 0 },
            Event::ExitVehicle,
            Event::Shot { id: 4, origin: [1.0, 2.0, 3.0], dir: [0.0, 1.0, 0.0], weapon: 77 },
            Event::Hit { id: 4, target: 2, damage: 25, weapon: 0x1B06_D571, component: 31086, flags: hit_flags::WILL_KILL | hit_flags::SILENCED, time_ms: 0xFFFF_FFF0 },
            Event::Loadout { rev: 3, current: 77, weapons: vec![(77, 250), (0xDEAD_BEEF, 0)] },
            Event::Loadout { rev: 0, current: 0, weapons: vec![] },
            Event::Projectile { id: 4, weapon: 0x93E2_20BD, model: 0x1152_354B, origin: [1.0, -2.0, 30.5], vel: [10.0, 0.5, 4.0] },
            Event::Explosion { id: 4, kind: 2, pos: [742.8, -1808.3, 33.1], scale: 1.0, shake: 0.5, flags: explosion_flags::AUDIBLE, owner: (3 << 16) | 9 },
            Event::Health { id: 2, health: 175, armor: 50, rev: 255 },
            Event::Death { id: 2, killer: 4, weapon: 77 },
            Event::Respawn { id: 2, pos: [1.0, 2.0, 3.0], heading: 1.5 },
            Event::Weather { hash: 0xABCD, blend: 0.5 },
            Event::Clock { minutes: 720 },
            Event::AmbientOffer { on: true },
            Event::AmbientHost { id: 3 },
            Event::NetCreate { req: 5, kind: crate::net_kind::VEHICLE, model: 0x1234, pos: [1.0, 2.0, 3.0] },
            Event::NetSpawn { net: NetId { index: 12, gen: 4 }, owner: 2, epoch: 7, req: 5, kind: crate::net_kind::PED, model: 9, pos: [4.0, 5.0, 6.0] },
            Event::NetOwner { net: NetId { index: 12, gen: 4 }, owner: 3, epoch: 8 },
            Event::NetDelete { net: NetId { index: 12, gen: 4 } },
            Event::NetRefused { req: 5, why: crate::net_refuse::OWNER_LIMIT },
            Event::StateSet { bag: BagId::Global, key: "weather".into(), rev: 1 << 40, value: Some(Value::Str("rain".into())) },
            Event::StateSet { bag: BagId::Player(3), key: "job".into(), rev: 9, value: None },
            Event::StateWrite { bag: BagId::Entity(NetId { index: 12, gen: 4 }), key: "fuel".into(), value: Some(Value::Float(0.5)) },
            Event::StateRefused { bag: BagId::Global, key: "x".into(), why: crate::state_refuse::READ_ONLY },
            Event::StateChunk { data: vec![7; crate::STATE_CHUNK] },
            Event::Latent { id: 7, part: LatentPart::First { name: "shop:stock".into(), total: 90_000 }, data: vec![3; 480] },
            Event::Latent { id: u32::MAX, part: LatentPart::More, data: vec![1] },
            Event::Latent { id: 7, part: LatentPart::Cancel, data: vec![] },
            Event::StreamIn { id: 7 },
            Event::StreamOut { id: 7 },
            Event::StreamPolicy { enter_m: 1000, exit_m: 1100, interval_ms: 200 },
            Event::VoiceSetup { range: 15.0, channel: 0, listen: vec![] },
            Event::VoiceSetup { range: 0.0, channel: 7, listen: vec![1, 2, u32::MAX] },
            Event::VoiceTarget { target: 1, players: vec![2, 3], channels: vec![9] },
            Event::VoiceTarget { target: 30, players: vec![], channels: vec![] },
            Event::VoiceEnd { id: 4, gen: 255 },
            Event::VoiceMuted { id: 4, muted: 1 },
            Event::Fire { id: 3, fire: 0x0102_0304, handle: 65535, pos: [1.5, -2.5, 30.0], children: 25, gas: true },
            Event::Fire { id: 0, fire: 1, handle: 0, pos: [0.0, 0.0, 0.0], children: 0, gas: false },
            Event::FireOut { id: 3, fire: 9, handle: 7 },
            Event::FireClear { id: 0, pos: [10.0, 20.0, 30.0], radius: 500.0 },
            Event::Ptfx { id: 2, handle: 9, asset: 0xAAAA_BBBB, effect: 0x1234_5678, pos: [1.0, 2.0, 3.0], rot: [0.0, 90.0, -45.0], scale: 2.5, entity: 0, axis: 0, flags: 0 },
            Event::Ptfx { id: 2, handle: 10, asset: 1, effect: 2, pos: [0.0, 0.0, 1.0], rot: [0.0; 3], scale: 1.0, entity: 2, axis: crate::effects::ptfx_axis::ALL, flags: crate::effects::ptfx_flags::ALL },
            Event::PtfxStop { id: 2, handle: 10 },
            Event::Anim { id: 2, ped: EntityRef::Player(2), dict: "amb@world_human_smoking@male@male_a@base".into(), name: "base".into(), blend_in: 8.0, blend_out: -8.0, duration_ms: -1, flags: 49, rate: 0.0 },
            Event::Anim { id: 0, ped: EntityRef::Net(NetId { index: 3, gen: 1 }), dict: "d".into(), name: "n".into(), blend_in: 1.0, blend_out: 1.0, duration_ms: 1500, flags: 0, rate: 1.0 },
            Event::AnimStop { id: 2, ped: EntityRef::Player(2), dict: "d".into(), name: "n".into(), blend_out: 3.0 },
            Event::TaskClear { id: 2, ped: EntityRef::Player(2), how: crate::anim::clear_how::SECONDARY },
            Event::Scenario { id: 2, ped: EntityRef::Player(2), name: "WORLD_HUMAN_SMOKING".into(), pos: [1.0, 2.0, 3.0], heading: 90.0, flags: 3 },
            Event::Attach { id: 2, entity: EntityRef::Prop { owner: 2, key: 7, model: 0xDEAD_BEEF_0000_0001 }, to: EntityRef::Player(2), bone: 57005, offset: [0.1, 0.0, -0.02], rot: [0.0, 90.0, 0.0], flags: 15 },
            Event::Attach { id: 2, entity: EntityRef::Player(2), to: EntityRef::Player(4), bone: -1, offset: [0.0, 0.3, 0.6], rot: [0.0; 3], flags: 0 },
            Event::Detach { id: 2, entity: EntityRef::Prop { owner: 2, key: 7, model: 1 }, flags: 3 },
            Event::NetVehicle {
                net: NetId { index: 12, gen: 4 },
                epoch: 3,
                class: crate::veh_class::TRAIN,
                ext: VehicleExt { track: 2, carriage: 1, cruise: 18.5, bits: crate::ext_bits::TRAIN_FORWARD, ..Default::default() },
                engine: NetId { index: 11, gen: 4 },
            },
            Event::NetVehicle { net: NetId { index: 1, gen: 1 }, epoch: 1, class: crate::veh_class::HELI, ext: VehicleExt { rotor: 255, gear: crate::gear::DEPLOYED, ..Default::default() }, engine: NetId::NONE },
            Event::BackWeapons { id: 4, weapons: vec![] },
            Event::BackWeapons { id: 4, weapons: vec![0xDEAD_BEEF, 7] },
            Event::WantedSet { level: 0 },
            Event::WantedSet { level: MAX_WANTED_LEVEL },
            Event::WantedRules { max: 2, dispatch_off: dispatch::LAW },
            Event::WantedRules { max: MAX_WANTED_LEVEL, dispatch_off: 0 },
            Event::MapIpl { name: "hei_carrier".into(), state: crate::map::map_state::ACTIVE },
            Event::MapIpl { name: "x".repeat(crate::map::MAX_MAP_NAME), state: crate::map::map_state::CLEAR },
            Event::MapEntitySet { pos: [-1266.8, -3014.8, -48.5], name: "set_int_mod_construction_01".into(), state: crate::map::map_state::REMOVED },
            Event::MapDoor { hash: 0xDEAD_BEEF, model: 0x1234_5678, pos: [1.0, 2.0, 3.0], state: crate::map::door_state::LOCKED, ratio: None },
            Event::MapDoor { hash: 7, model: 8, pos: [0.0; 3], state: crate::map::door_state::REMOVED, ratio: Some(-0.5) },
            Event::MapReset,
            Event::Pickup { id: 70_000, model: 0xDEAD_BEEF, pos: [-1266.8, -3014.8, -48.5], heading: 359.5 },
            Event::PickupOut { id: 70_000 },
            Event::PlayerOrder { rev: 1, order: PlayerOrder::Coords { pos: [-1266.8, 3014.8, 48.5] } },
            Event::PlayerOrder { rev: 2, order: PlayerOrder::Heading { degrees: 359.5 } },
            Event::PlayerOrder { rev: 3, order: PlayerOrder::Freeze { on: true } },
            Event::PlayerOrder { rev: 4, order: PlayerOrder::Velocity { vel: [0.0, -3.5, 40.0] } },
            Event::PlayerOrder { rev: 5, order: PlayerOrder::Model { model: 0xDEAD_BEEF } },
            Event::PlayerOrder { rev: 6, order: PlayerOrder::Warp { net: NetId { index: 12, gen: 4 }, seat: -1 } },
            Event::PlayerOrder { rev: 7, order: PlayerOrder::Leave { flags: 16 } },
            Event::PlayerOrder { rev: 8, order: PlayerOrder::Control { on: false, flags: 256 } },
            Event::PlayerOrder { rev: u16::MAX, order: PlayerOrder::ForgetWarps },
            Event::PlayerOrderRefused { rev: 8, why: crate::order::refuse::OFF, text: "it isn't in this game".into() },
            Event::Dress { rev: 1, items: Some(vec![[0xDEAD_BEEF, 2]; MAX_OUTFIT]) },
            Event::Dress { rev: 2, items: None },
            Event::Dressed { rev: 1, why: crate::outfit::dressed::WORN, refused: vec![0xDEAD_BEEF, 7], text: String::new() },
            Event::Dressed { rev: 2, why: crate::outfit::dressed::OFF, refused: vec![], text: "not in this game".into() },
            Event::CarCondition { net: NetId { index: 12, gen: 4 }, epoch: 3, rev: 9, condition: Condition { lock: 2, doors_broken: 5, fuel: 640, ..Default::default() } },
            Event::CarParts { net: NetId { index: 12, gen: 4 }, epoch: 3, rev: 9, items: vec![5, 0xDEAD_BEEF] },
            Event::CarPlate { car: CarRef::Net { net: NetId { index: 12, gen: 4 }, epoch: 3 }, rev: 9, plate: Plate::new("SIXM 38") },
            Event::CarPlate { car: CarRef::Player { id: 4, model: 0xDEAD_BEEF }, rev: 0, plate: Plate::new("") },
            Event::CarDents { car: CarRef::Player { id: 4, model: 1 }, rev: 0, part: 1, parts: 2, data: vec![7; 40] },
            Event::CarDents { car: CarRef::Net { net: NetId { index: 12, gen: 4 }, epoch: 3 }, rev: 9, part: 0, parts: 1, data: vec![] },
            Event::CarSet { net: NetId { index: 12, gen: 4 }, epoch: 3, rev: 10, change: Change::Fix },
            crate::convar::convar_events([("game_mode", Some("race")), ("old", None), ("empty", Some(""))]).remove(0),
            Event::SoundPlay { id: 0, sound: 7, at: crate::sound::SoundAt::Coord([1.0, -2.5, 30.0]), name: "Beep".into(), set: "HUD_SOUNDS".into(), range: 0.0 },
            Event::SoundPlay { id: 3, sound: 65535, at: crate::sound::SoundAt::Player { id: 3, pos: [4.0, 5.0, 6.0] }, name: "Horn".into(), set: String::new(), range: 500.0 },
            Event::SoundPlay { id: 2, sound: 1, at: crate::sound::SoundAt::Entity { net: NetId { index: 12, gen: 4 }, pos: [0.0; 3] }, name: "Alarm".into(), set: "S".into(), range: 25.5 },
            Event::SoundStop { id: 3, sound: 65535 },
        ]
    }

    /// SixM v0.2 (protocol 13): animation events refuse what no game can play or attach.
    #[test]
    fn anim_events_refuse_bad_names_rates_and_attachments() {
        let bad = |ev: Event, why: &'static str| {
            let p = Packet { header: Header::default(), events: vec![(1, ev)], msg: Message::Events };
            assert_eq!(Packet::decode(&p.encode().unwrap()), Err(Error::BadValue(why)));
        };
        let me = EntityRef::Player(2);
        let anim = |dict: &str, rate: f32| Event::Anim { id: 0, ped: me, dict: dict.into(), name: "n".into(), blend_in: 8.0, blend_out: 8.0, duration_ms: -1, flags: 1, rate };
        bad(anim("", 1.0), "anim name");
        bad(anim("has space", 1.0), "anim name");
        bad(anim("d", 11.0), "anim rate");
        bad(anim("d", f32::NAN), "anim rate");
        bad(Event::TaskClear { id: 0, ped: me, how: 3 }, "task clear");
        let attach = |entity, to, offset| Event::Attach { id: 0, entity, to, bone: 0, offset, rot: [0.0; 3], flags: 0 };
        bad(attach(me, me, [0.0; 3]), "attach");
        bad(attach(EntityRef::Prop { owner: 2, key: 1, model: 5 }, EntityRef::Prop { owner: 2, key: 1, model: 6 }, [0.0; 3]), "attach");
        bad(attach(me, EntityRef::Player(3), [0.0, 51.0, 0.0]), "attach");
        bad(attach(me, EntityRef::Player(3), [f32::INFINITY, 0.0, 0.0]), "attach offset");
        bad(Event::Detach { id: 0, entity: EntityRef::Prop { owner: 2, key: 0, model: 5 }, flags: 0 }, "prop");
        // A long name is cut to the limit on the way out, never sent too long.
        let long = "x".repeat(100);
        let p = Packet { header: Header::default(), events: vec![(1, anim(&long, 1.0))], msg: Message::Events };
        let Event::Anim { dict, .. } = Packet::decode(&p.encode().unwrap()).unwrap().events[0].1.clone() else { panic!() };
        assert_eq!(dict.len(), crate::anim::MAX_ANIM_NAME);
    }

    /// SixM v0.2 (protocol 12): map events refuse states, names and open ratios out of range.
    #[test]
    fn map_events_refuse_out_of_range_values() {
        let decode = |ev: Event, patch: &dyn Fn(&mut Vec<u8>)| {
            let mut w = Writer::default();
            ev.encode(&mut w);
            patch(&mut w.buf);
            Event::decode(&mut Reader::new(&w.buf))
        };
        let ipl = Event::MapIpl { name: "a".into(), state: 1 };
        assert_eq!(decode(ipl.clone(), &|_| {}), Ok(ipl.clone()));
        assert_eq!(decode(ipl, &|b| *b.last_mut().unwrap() = 3), Err(Error::BadValue("map state")));
        let long = Event::MapIpl { name: "y".repeat(crate::map::MAX_MAP_NAME), state: 1 };
        assert_eq!(decode(long, &|b| { b[1] = crate::map::MAX_MAP_NAME as u8 + 1; b.insert(2, b'y'); }), Err(Error::BadValue("string too long")));
        let door = Event::MapDoor { hash: 1, model: 2, pos: [0.0; 3], state: 0, ratio: Some(1.0) };
        assert_eq!(decode(door.clone(), &|_| {}), Ok(door.clone()));
        assert_eq!(decode(door.clone(), &|b| b[21] = 7), Err(Error::BadValue("door state")));
        assert_eq!(decode(door.clone(), &|b| { let n = b.len(); b[n - 4..].copy_from_slice(&1.5f32.to_le_bytes()); }), Err(Error::BadValue("door open ratio")));
        assert_eq!(decode(door, &|b| b[22] = 2), Err(Error::BadValue("door open ratio tag")));
    }

    /// SixM v0.2 (protocol 26): a pickup lies at a place on a map and faces a direction.
    #[test]
    fn pickup_events_refuse_places_and_headings_no_game_has() {
        let decode = |pos, heading| {
            let p = Packet { header: Header::default(), events: vec![(1, Event::Pickup { id: 1, model: 2, pos, heading })], msg: Message::Events };
            Packet::decode(&p.encode().unwrap()).map(|p| p.events.len())
        };
        assert_eq!(decode([1.0, 2.0, 3.0], 0.0), Ok(1));
        for bad in [f32::NAN, f32::INFINITY, 2.0e6] {
            assert_eq!(decode([1.0, bad, 3.0], 0.0), Err(Error::BadValue("pickup place")));
        }
        for bad in [f32::NAN, -1.0, 360.0] {
            assert_eq!(decode([0.0; 3], bad), Err(Error::BadValue("pickup heading")));
        }
    }

    /// SixM v0.2 (protocol 17): a wanted level past the maximum and unknown dispatch services are refused.
    #[test]
    fn wanted_events_refuse_out_of_range_values() {
        for (ev, why) in [
            (Event::WantedSet { level: MAX_WANTED_LEVEL + 1 }, "wanted level"),
            (Event::WantedRules { max: 7, dispatch_off: 0 }, "wanted rules"),
            (Event::WantedRules { max: 3, dispatch_off: 1 }, "wanted rules"),
            (Event::WantedRules { max: 3, dispatch_off: 1 << 16 }, "wanted rules"),
        ] {
            let p = Packet { header: Header::default(), events: vec![(1, ev)], msg: Message::Events };
            assert_eq!(Packet::decode(&p.encode().unwrap()), Err(Error::BadValue(why)));
        }
        assert!(dispatch::police_off(1 << dispatch::POLICE_AUTOMOBILE));
        assert!(!dispatch::police_off(1 << dispatch::POLICE_HELICOPTER));
        assert_eq!(dispatch::LAW & !dispatch::ALL, 0);
    }

    /// SixM v0.3 (protocol 9): voice frames and setup events keep their limits on the wire.
    #[test]
    fn voice_round_trips_and_refuses_out_of_range_values() {
        let frame = vec![0xAB; crate::voice::MAX_VOICE_FRAME];
        let p = Packet { header: Header::default(), events: vec![], msg: Message::Voice { speaker: 3, gen: 9, epoch: 2, target: 30, range_dm: 10000, seq: 65535, frame } };
        let bytes = p.encode().unwrap();
        assert_eq!(Packet::decode(&bytes).unwrap(), p);
        // A voice packet with the most reliable room it can leave still fits a MTU.
        assert!(bytes.len() + 300 < MAX_PACKET);
        // Target 31, an empty frame or a frame past the limit is refused.
        let mut bad = bytes.clone();
        bad[HEADER_LEN + 3] = 31;
        assert_eq!(Packet::decode(&bad), Err(Error::BadValue("voice target")));
        let empty = Packet { msg: Message::Voice { speaker: 0, gen: 0, epoch: 0, target: 0, range_dm: 0, seq: 0, frame: vec![1] }, ..p.clone() };
        let mut bad = empty.encode().unwrap();
        bad[HEADER_LEN + 8] = 0;
        bad.pop();
        assert_eq!(Packet::decode(&bad), Err(Error::BadValue("voice frame size")));
        let mut bad = bytes.clone();
        bad[HEADER_LEN + 8..HEADER_LEN + 10].copy_from_slice(&401u16.to_le_bytes());
        bad.push(0);
        assert_eq!(Packet::decode(&bad), Err(Error::BadValue("voice frame size")));
        // A range that isn't finite or is past 1000 m, and target 0 in VoiceTarget, are refused.
        for range in [f32::NAN, -1.0, 1000.5] {
            let p = Packet { header: Header::default(), events: vec![(1, Event::VoiceSetup { range, channel: 0, listen: vec![] })], msg: Message::Events };
            assert_eq!(Packet::decode(&p.encode().unwrap()), Err(Error::BadValue("voice range")));
        }
        let p = Packet { header: Header::default(), events: vec![(1, Event::VoiceTarget { target: 0, players: vec![], channels: vec![] })], msg: Message::Events };
        assert_eq!(Packet::decode(&p.encode().unwrap()), Err(Error::BadValue("voice target")));
        // Lists past their limits are cut by the encoder.
        let long = Event::VoiceTarget { target: 2, players: (0..200).collect(), channels: (0..40).collect() };
        let p = Packet { header: Header::default(), events: vec![(1, long)], msg: Message::Events };
        let Event::VoiceTarget { players, channels, .. } = Packet::decode(&p.encode().unwrap()).unwrap().events[0].1.clone() else { panic!() };
        assert_eq!((players.len(), channels.len()), (128, 16));
    }

    /// SixM v0.2 (protocol 18): fires and particle effects keep their limits on the wire.
    #[test]
    fn effects_refuse_out_of_range_values() {
        let one = |ev: Event| Packet::decode(&Packet { header: Header::default(), events: vec![(1, ev)], msg: Message::Events }.encode().unwrap());
        let fire = Event::Fire { id: 0, fire: 0, handle: 1, pos: [0.0; 3], children: 26, gas: false };
        assert_eq!(one(fire), Err(Error::BadValue("fire children")));
        for radius in [f32::NAN, -0.5, 500.5, f32::INFINITY] {
            assert_eq!(one(Event::FireClear { id: 0, pos: [0.0; 3], radius }), Err(Error::BadValue("fire clear radius")));
        }
        let ptfx = |scale, axis, flags| Event::Ptfx { id: 0, handle: 1, asset: 1, effect: 1, pos: [0.0; 3], rot: [0.0; 3], scale, entity: 0, axis, flags };
        assert_eq!(one(ptfx(f32::NAN, 0, 0)), Err(Error::BadValue("ptfx scale")));
        assert_eq!(one(ptfx(100.5, 0, 0)), Err(Error::BadValue("ptfx scale")));
        assert_eq!(one(ptfx(1.0, 8, 0)), Err(Error::BadValue("ptfx flags")));
        assert_eq!(one(ptfx(1.0, 0, 4)), Err(Error::BadValue("ptfx flags")));
        // A gas byte other than 0 or 1 is refused.
        let p = Packet { header: Header::default(), events: vec![(1, Event::Fire { id: 0, fire: 0, handle: 1, pos: [0.0; 3], children: 0, gas: true })], msg: Message::Events };
        let mut bad = p.encode().unwrap();
        *bad.last_mut().unwrap() = 2;
        assert_eq!(Packet::decode(&bad), Err(Error::BadValue("fire gas")));
    }

    #[test]
    fn every_message_round_trips() {
        for (i, msg) in all_messages().into_iter().enumerate() {
            let p = Packet {
                header: Header { session: 0xC0FFEE, seq: i as u16, ack: 65535, ack_bits: 0xF0F0_0001, ..Default::default() },
                events: vec![],
                msg,
            };
            let bytes = p.encode().unwrap();
            assert_eq!(Packet::decode(&bytes).unwrap(), p);
        }
    }

    #[test]
    fn events_ride_with_any_message() {
        let evs = all_events();
        let p = Packet {
            header: Header::default(),
            events: evs[..8].iter().cloned().enumerate().map(|(i, e)| (1000 + i as u16, e)).collect(),
            msg: Message::State { client_time_us: 5, state: PlayerState::default(), health_rev: Some(0), order_rev: 0 },
        };
        assert_eq!(Packet::decode(&p.encode().unwrap()).unwrap(), p);
        let p2 = Packet { events: vec![(7, evs[8].clone())], msg: Message::Events, ..p };
        assert_eq!(Packet::decode(&p2.encode().unwrap()).unwrap(), p2);
    }

    #[test]
    fn every_event_round_trips() {
        for ev in all_events() {
            let p = Packet { header: Header::default(), events: vec![(1, ev)], msg: Message::Events };
            assert_eq!(Packet::decode(&p.encode().unwrap()).unwrap(), p);
        }
    }

    /// SixM v0.2 (protocol 15): a sound event with bad values is refused, never half-read.
    #[test]
    fn sound_events_refuse_bad_values() {
        use crate::sound::{SoundAt, MAX_SOUND_NAME, MAX_SOUND_RANGE};
        let enc = |ev: Event| Packet { header: Header::default(), events: vec![(1, ev)], msg: Message::Events }.encode().unwrap();
        let play = |at: SoundAt, name: &str, range: f32| Event::SoundPlay { id: 0, sound: 1, at, name: name.into(), set: "s".into(), range };
        let here = SoundAt::Coord([1.0, 2.0, 3.0]);
        let long = "n".repeat(MAX_SOUND_NAME);
        let ok = enc(play(here, &long, MAX_SOUND_RANGE));
        assert!(Packet::decode(&ok).is_ok());
        for (bad, why) in [
            (play(here, "n", MAX_SOUND_RANGE + 1.0), "sound range"),
            (play(here, "n", f32::NAN), "sound range"),
            (play(here, "n", -1.0), "sound range"),
            (play(here, "", 0.0), "sound name"),
            (play(SoundAt::Coord([f32::INFINITY, 0.0, 0.0]), "n", 0.0), "sound place"),
            (play(SoundAt::Player { id: 1, pos: [0.0, 1e9, 0.0] }, "n", 0.0), "sound place"),
        ] {
            assert_eq!(Packet::decode(&enc(bad)), Err(Error::BadValue(why)));
        }
        // An unknown anchor tag. The event body ends with the anchor (13 bytes), names and range; the tag
        // follows id u8 and sound u16.
        let body = ok.len() - (1 + 2 + 13 + 1 + MAX_SOUND_NAME + 2 + 4);
        assert_eq!(ok[body + 3], 1);
        let mut bad = ok.clone();
        bad[body + 3] = 9;
        assert_eq!(Packet::decode(&bad), Err(Error::BadValue("sound anchor")));
    }

    /// The biggest state event (longest key, longest value) fits in a packet of its own with room to spare.
    #[test]
    fn largest_state_event_fits_in_one_packet() {
        let ev = Event::StateSet {
            bag: BagId::Entity(NetId { index: 1, gen: 1 }),
            key: "k".repeat(crate::MAX_STATE_KEY),
            rev: u64::MAX,
            value: Some(Value::Bytes(vec![7; crate::MAX_STATE_VALUE])),
        };
        let p = Packet { header: Header::default(), events: vec![(1, ev)], msg: Message::Events };
        let n = p.encode().unwrap().len();
        assert!(n < 700, "{n}");
        assert_eq!(Packet::decode(&p.encode().unwrap()).unwrap(), p);
    }

    #[test]
    fn full_snapshot_fits_in_one_packet() {
        let snap = all_messages().into_iter().find(|msg| matches!(msg, Message::Snapshot { .. })).unwrap();
        let p = Packet { header: Header::default(), events: vec![], msg: snap };
        let n = p.encode().unwrap().len();
        assert_eq!(n, 1117, "docs/protocol.md quotes this size (8 cars with colours)");
    }

    #[test]
    fn bad_back_weapons_are_refused() {
        let decode = |bytes: &[u8]| Event::decode(&mut Reader::new(bytes));
        assert_eq!(decode(&[57, 1, 3, 1, 0, 0, 0, 2, 0, 0, 0, 3, 0, 0, 0]), Err(Error::BadValue("back weapon count")));
        assert_eq!(decode(&[57, 1, 1, 0, 0, 0, 0]), Err(Error::BadValue("back weapon")));
        assert_eq!(decode(&[57, 1, 2, 9, 0, 0, 0, 9, 0, 0, 0]), Err(Error::BadValue("back weapon")));
        assert_eq!(decode(&[57, 1, 1, 9, 0, 0, 0]), Ok(Event::BackWeapons { id: 1, weapons: vec![9] }));
    }

    #[test]
    fn largest_loadout_fits_and_more_is_refused() {
        let weapons: Vec<(u32, u16)> = (0..MAX_LOADOUT as u32).map(|i| (i, 9999)).collect();
        let ev = Event::Loadout { rev: 1, current: 1, weapons: weapons.clone() };
        assert_eq!(ev.wire_len(), 4 + 1 + 2 + 4 + 1 + 6 * MAX_LOADOUT);
        let p = Packet { header: Header::default(), events: vec![(1, ev)], msg: Message::Events };
        let bytes = p.encode().unwrap();
        assert_eq!(Packet::decode(&bytes).unwrap(), p);
        // A count past the limit is refused, not read.
        let at = HEADER_LEN + 1 + 2 + 2 + 1 + 2 + 4; // count, rseq, len, type, rev, current
        let mut bad = bytes.clone();
        bad[at] = MAX_LOADOUT as u8 + 1;
        assert_eq!(Packet::decode(&bad), Err(Error::BadValue("loadout count")));
        // More than the limit is cut on encode.
        let more = Event::Loadout { rev: 1, current: 1, weapons: (0..70).map(|i| (i, 1)).collect() };
        let p = Packet { header: Header::default(), events: vec![(1, more)], msg: Message::Events };
        let Event::Loadout { weapons: got, .. } = &Packet::decode(&p.encode().unwrap()).unwrap().events[0].1 else { panic!() };
        assert_eq!(got.len(), MAX_LOADOUT);
    }

    #[test]
    fn rejects_garbage() {
        let p = Packet { header: Header::default(), events: vec![], msg: Message::Ping { t0: 1 } };
        let good = p.encode().unwrap();
        assert_eq!(Packet::decode(&good[..good.len() - 1]), Err(Error::Short));
        let mut extra = good.clone();
        extra.push(0);
        assert_eq!(Packet::decode(&extra), Err(Error::Trailing(1)));
        let mut magic = good.clone();
        magic[0] = b'X';
        assert_eq!(Packet::decode(&magic), Err(Error::BadMagic));
        let mut proto = good.clone();
        proto[4] = 8; // the protocol before voice
        assert_eq!(Packet::decode(&proto), Err(Error::BadProto(8)));
        assert_eq!(Packet::peek_proto(&proto), Ok(8));
        let mut kind = good.clone();
        kind[6] = 200;
        assert_eq!(Packet::decode(&kind), Err(Error::UnknownKind(200)));
        assert_eq!(Packet::decode(&[]), Err(Error::Short));
        assert_eq!(good.len(), HEADER_LEN + 8);
    }

    #[test]
    fn decode_never_panics_on_truncations_and_flips() {
        let p = Packet {
            header: Header::default(),
            events: all_events().into_iter().take(8).enumerate().map(|(i, e)| (i as u16, e)).collect(),
            msg: all_messages().remove(4),
        };
        let good = p.encode().unwrap();
        for n in 0..good.len() {
            let _ = Packet::decode(&good[..n]);
        }
        let mut x: u32 = 1;
        for _ in 0..5000 {
            let mut b = good.clone();
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let at = (x as usize >> 8) % b.len();
            b[at] ^= (x >> 24) as u8 | 1;
            let _ = Packet::decode(&b);
        }
    }

    #[test]
    fn long_names_are_cut_on_a_char_boundary() {
        let name = "é".repeat(20); // 40 bytes
        let p = Packet {
            header: Header::default(),
            events: vec![],
            msg: Message::Hello { name, password_hash: [0; 32], version: [0; 3], exe_sha256: [0; 32] },
        };
        match Packet::decode(&p.encode().unwrap()).unwrap().msg {
            Message::Hello { name, .. } => assert_eq!(name, "é".repeat(12)),
            _ => unreachable!(),
        }
    }
}
