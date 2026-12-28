//! revived-server: UDP relay and session owner (docs/protocol.md "Server rules").
//!
//! [`Server`] does no I/O and reads no clock: `handle` takes one packet, `tick` runs the 20 Hz
//! relay, and both return the packets to send. `main.rs` wires it to a socket.

pub mod assets; // SixM v0.4: resource files and streamed assets over HTTP
pub mod admin; // SixM v0.5: bans and the allowlist
pub mod anticheat; // SixM v0.8: cheat detection (no wire change)
pub mod ambient;
pub mod backup; // SixM v0.6: backups of the whole server and restoring them (docs/sixm/backups.md)
pub mod cars; // SixM v0.2: locks, damage, parts, plates and fuel of cars (protocol 38)
pub mod carry; // SixM v0.2: long guns on the back (protocol 25)
pub mod dress; // SixM v0.4: what players wear (protocol 35)
pub mod orders; // SixM v0.4: what server scripts have a player's game do (protocol 31)
pub mod pilots; // SixM v0.2: network vehicles belong to their driver or pilot (protocol 25)
pub mod anims; // SixM v0.2: scripted animations and attachments (protocol 13)
pub mod combat;
pub mod config;
pub mod connecting; // SixM v0.3: deferrals and the join queue (protocol 8)
pub mod crash; // SixM v0.6: local crash reports, redacted
pub mod captures; // SixM v0.6: moderation screenshots and players' crash reports
pub mod settings; // SixM v0.6: checked edits of sixm-server.toml and server.cfg
pub mod setup; // SixM v0.6: the first-run wizard
pub mod dashboard; // SixM v0.6: local-only web admin dashboard
pub mod console; // SixM v0.4: console, server.cfg and chat command dispatcher
pub mod convar; // SixM v0.4: set, setr, sets
pub mod convar_sync; // SixM v0.4: replicated convars to players (protocol 28)
pub mod directory; // SixM v0.3: opt-in directory registration, join codes and invitations
pub mod health; // SixM v0.6: local-only health and metrics endpoint
pub mod delivery; // SixM v0.4: client scripts sent to players (protocol 6)
pub mod netevent; // SixM v0.4: script network events (protocol 5)
pub mod map; // SixM v0.2: interiors and map state per routing bucket (protocol 12)
pub mod hosts; // SixM: sixm_allowedHosts (protocol 29)
pub mod mods; // SixM v0.5: the client mod policy (protocol 19)
pub mod netid; // SixM v0.2: server-issued network ids
pub mod pickups; // SixM v0.2: pickups the server holds (protocol 26)
pub mod perf; // SixM: tick timing and traffic reports
pub mod info_pages; // SixM: /info.json, /players.json and /dynamic.json
pub mod limiters; // SixM: rateLimiter_* and the other limits convars set
pub mod pvp;
pub mod record;
pub mod proxies;
pub mod rcon; // SixM: the remote console, off by default
pub mod restart; // SixM v0.6: scheduled restarts with warnings
mod player_scope; // SixM: playerEnteredScope and playerLeftScope
mod entity_scope; // SixM: network entities only for players in scope
mod scope; // SixM: per-recipient replication
mod snapshot;
pub mod routing; // SixM: isolated worlds on one endpoint
pub mod scripting; // SixM v0.4: the Lua runtime's link to the server
mod kvp_writer; // SixM: the thread that writes saved entities and player records
pub mod records; // SixM: what the server remembers of its players
pub mod saved_entities; // SixM: entities scripts keep across restarts
pub mod script_world; // SixM v0.4: scripts' entities, players and routing buckets
pub mod statebag; // SixM v0.2: state bags (protocol 2)
pub mod weapons; // SixM v0.2: weapons and damage (protocol 7)
pub mod effects; // SixM v0.2: server explosions, script fires, particle effects (protocol 18)
pub mod voice; // SixM v0.3: proximity voice (protocol 9)
pub mod sound; // SixM v0.2: script sounds other players hear (protocol 15)
pub mod stance; // SixM v0.2: sitting and weapon attachments (protocol 24)
pub mod wanted; // SixM v0.2: wanted levels and police (protocol 17)
pub mod supervise; // SixM v0.6: crash-restart supervisor
pub mod update; // SixM v0.6: signed server updates with rollback
pub mod portmap; // SixM: UPnP and NAT-PMP port forwarding (docs/sixm/hosting.md)

/// Oldest 0.0.x client this server accepts (0.0.33: Outfit event; 0.0.35: shooter id in Shot/Hit, B98;
/// 0.0.47: vehicle colours in PlayerState, B102; 0.0.50: aim direction in PlayerState, B117; 0.0.62: VehicleStatus health on the title's 0..1 scale, a 0.0.61
/// client sets every car copy to health 0; 0.0.63: vehicle presets in the ambient rot slots, AmbientCombat, Wanted;
/// 0.0.64: outfit lists end with outfit asset references and NPC copies are dressed from those alone, a wanted
/// player hosts its area: a 0.0.63 client next to 0.0.64 ones would dress and host differently;
/// 0.0.68: AmbientKill carries hits (how >= 0x80), which a host before 0.0.68 would take for a death).
/// Applies once the
/// server itself is at least this version.
pub const MIN_PATCH_0_0: u16 = 69;
/// A123: most world object states kept for joiners (B124: the least recently reported goes first).
pub const MAX_OBJECTS: usize = 2000;
/// A123: object states a joiner (or a restarted client) gets: the newest this many, through its paced backlog (B124).
pub const JOIN_OBJECTS: usize = 300;

use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::hash::{BuildHasher, Hasher};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};

// Scope across routing worlds so a moved player keeps a unique occupation.
static NEXT_OCCUPATION: AtomicU64 = AtomicU64::new(1);

use revived_net::proto::host::HostInfo;
use revived_net::proto::{ChannelId, password_hash, verify_join, sixm_identifier, AUTH_CHALLENGE_TTL_US, state_refuse, BagId, EntityWrite, Value, Event, Message, NetId, MAX_AMBIENT_PER_MSG, MAX_WRITES_PER_MSG, Packet, PlayerState, RefuseReason, SnapshotEntry, MAX_NAME, PROTO, welcome_fit};
use revived_net::{raw, Connection};

pub use config::{Config, Streaming, StreamingOverride};

/// Relay rate (docs/protocol.md: Welcome tick rate 20).
pub const TICK_RATE: u8 = 20;
pub const TICK_US: u64 = 1_000_000 / TICK_RATE as u64;
/// A player silent this long is dropped with Leave.
pub const PLAYER_TIMEOUT_US: u64 = 10_000_000;
/// B106: a Hello under a joined player's name, from that player's IP, replaces that player once it has
/// been silent this long (a restarted client); a live player's name stays taken.
pub const TAKEOVER_SILENT_US: u64 = 1_000_000;
/// Clock is sent this often.
pub const CLOCK_EVERY_US: u64 = 30_000_000;
/// Most addresses holding a Challenge at once; the oldest is forgotten past this. Well above a full server (it was 64),
/// whose players all come back at the same moment after a restart: with fewer places than players they push each other
/// out, time after time, and few get in.
const MAX_PENDING: usize = 2 * revived_net::proto::MAX_PLAYERS as usize;
/// SixM v0.3: shots are only seen and heard; damage travels on its own. A player this many reliable events behind gets
/// no more shots from farther than [`SHOT_NEAR_M`], and one twice as far behind none at all, so a firefight of a
/// hundred players can't hold up everything else that player should hear.
const SHOT_BEHIND: usize = revived_net::proto::MAX_RELIABLE_IN_FLIGHT;
const SHOT_NEAR_M: f64 = 60.0;
/// SixM v0.2: entities at rest a player is told of again each time ([`netid::Registry::refresh`]): one packet's worth
/// a second, and more, more often, for the first [`REFRESH_QUICK_ROUNDS`] in a world, when it has heard of none.
const REFRESH_EVERY_US: u64 = 250_000;
const REFRESH_SLOW_ROUNDS: u8 = 4;
const REFRESH_ENTITIES: usize = MAX_WRITES_PER_MSG;
const REFRESH_ENTITIES_QUICK: usize = 2 * MAX_WRITES_PER_MSG;
const REFRESH_QUICK_ROUNDS: u8 = 40;
/// Most packets a tick that carry only reliable events, for one player.
const EVENT_PACKETS: usize = 2;

/// SixM: how long a removed player's goodbye is repeated to its game (longer than it waits before it takes the server
/// for gone), how often at most, and for how many players.
const REMOVED_US: u64 = 15_000_000;
const REMOVED_AGAIN_US: u64 = 200_000;
const MAX_REMOVED: usize = 256;

struct Removed {
    addr: SocketAddr,
    bye: Packet,
    at_us: u64,
    said_us: u64,
}

/// SixM v0.3: a join waiting for the player's identity proof (docs/protocol.md "Player identity"). Holds what the
/// Hello said, so the join goes on from there once the proof is in.
struct PendingAuth {
    addr: SocketAddr,
    nonce: [u8; 32],
    name: String,
    version: [u16; 3],
    salt: [u8; 16],
    issued_us: u64,
    /// SixM (protocol 27): the encrypted channel the challenge went out on; only an answer on it counts.
    channel: ChannelId,
}

/// Bye reasons sent by the server (defined with the protocol and shared with clients).
pub use revived_net::proto::bye;

struct Player {
    occupation: u64,
    /// Suppress only ordinary text relay for this live admission.
    chat_muted: bool,
    position_epoch: u64,
    position_receipts: u64,
    scope: scope::Scope, // SixM: lifetime of this connection
    movement: snapshot::Budget, // SixM v0.3
    ambient_budget: snapshot::Budget,
    /// SixM: the network entities in its scope, with `scoped_sync`; `None`: it is told of all (entity_scope.rs).
    entities: Option<entity_scope::EntityScope>,
    /// SixM: console and script commands it may still send.
    command_budget: combat::Bucket,
    /// SixM v0.4 (protocol 36): why it leaves, said just before its Bye.
    quit_reason: Option<String>,
    /// SixM: the players in its scope, as scripts were told (player_scope.rs).
    around: player_scope::IdSet,
    /// SixM v0.2: the slot its entity refresh goes on after, and rounds so far.
    refresh: (u16, u8),
    id: u8,
    name: String,
    addr: SocketAddr,
    conn: Connection,
    /// The salt this player answered, so a resent Hello (lost Welcome) is accepted without a
    /// new Challenge.
    salt: [u8; 16],
    last_heard_us: u64,
    /// Newest state and the server time it arrived.
    state: Option<(u64, PlayerState)>,
    shots: combat::Bucket,
    hits: combat::Bucket,
    /// B102: their last outfit (A77), handed to players who join later.
    outfit: Option<Vec<[u32; 2]>>,
    /// B106: who else was in when this session started. A resent Welcome (the first was lost) lists
    /// these, not today's roster: Join/Leave since then are already queued on the same session, so the
    /// current roster plus those events would announce some players twice.
    roster: Vec<(u8, String)>,
    /// B121: the ambient host's ped outfits and vehicle looks for a player who starts following it (up to
    /// 64 + 120 events of up to ~800 bytes). Fed into `conn` a few at a time by `tick` (see
    /// [`BACKLOG_IN_FLIGHT`]), so a chat, shot or hit queued after them waits ~0.2 s, not the ~8 s the whole
    /// backlog takes to drain. A live outfit or look for the same key drops the pending one.
    backlog: VecDeque<Event>,
    /// B121: AmbientCombat and Wanted from this player, rate-limited (see `combat`).
    ambient_combat: combat::Bucket,
    wanted: combat::Bucket,
    /// SixM v0.2 (protocol 17): its wanted level as the server holds it (its game's reports, capped by the
    /// bucket's maximum, or what a script set).
    wanted_level: u8,
    /// SixM v0.2: the level a script (or a lowered maximum) last set with `WantedSet`, and when (server µs).
    /// Reports that differ are taken for stale for [`wanted::SET_GRACE_US`] or until one matches (wanted.rs).
    wanted_forced: Option<(u8, u64)>,
    /// A123: world object states (broken, looted) this player may report.
    objects: combat::Bucket,
    /// A137: the ReVIved version this player's Hello gave (events newer than it are not sent to it).
    version: [u16; 3],
    /// SixM (protocol 29): what its game says it runs on.
    game_host: HostInfo,
    /// A137: the PvP state of each player as last sent to this one (id -> (flags, team)).
    pvp_known: BTreeMap<u8, (u8, u8)>,
    /// SixM v0.2: this player's state bag writes, rate-limited (statebag.rs).
    state_writes: combat::Bucket,
    state_write_bytes: combat::Bucket,
    /// SixM v0.3: the public key it proved (its key for this server) and the challenge it answered (a resent
    /// proof after a lost Welcome is recognised by it).
    key: [u8; 32],
    auth_nonce: [u8; 32],
    /// SixM v0.3: its identifiers, FiveM's `type:value` form: `sixm:<40 hex>` (from the key), then `ip:<address>`.
    /// Server-side only: never sent to clients.
    identifiers: Vec<String>,
    /// SixM v0.4: its script events on the way in (chunks, budgets).
    script_in: netevent::Inbound,
    /// SixM v0.4 (protocol 6): client script blobs it asked for, on the way out.
    delivery: delivery::Outgoing,
    /// SixM v0.4 (protocol 21): latent script events on their way to it. Moves with it between worlds.
    latent_out: revived_net::latent::LatentSender,
    /// SixM v0.4 (protocol 23): latent events travel beside the other events, so after a join or a bucket move
    /// they wait until its game has the world they may refer to.
    settling: Settling,
    /// Whether latent events or the download get the odd one of the bulk lane's packets next.
    latent_turn: bool,
    /// Broken bulk segments already reported (anticheat.rs).
    bulk_broken: u64,
    /// SixM v0.4: a script moved it to this world (`SetPlayerRoutingBucket`), so a resent Hello stays here
    /// instead of following the name assignments.
    placed: bool,
    /// SixM v0.2 (protocol 7): its health, life and weapons as the server holds them, and the budgets of its
    /// loadout reports, projectiles and explosions (weapons.rs).
    fighter: weapons::Combatant,
    loadouts: combat::Bucket,
    projectiles: combat::Bucket,
    explosions: combat::Bucket,
    /// SixM v0.2 (protocol 18): the budgets of its fires and networked particle effects (effects.rs).
    fires: combat::Bucket,
    ptfx: combat::Bucket,
    /// SixM v0.3 (protocol 9): how it talks and listens (voice.rs).
    voice: voice::VoiceState,
    /// SixM v0.8: its cheat checks (anticheat.rs). Moves with it between worlds.
    watch: anticheat::Watch,
    /// SixM v0.2 (protocol 25): the long guns its game last reported, those of them others see on its back, whether
    /// its game ever reported its loadout, and the budget of its reports (carry.rs).
    carried: Vec<u32>,
    /// Those of them a script took away, until its game reports without them or a script gives them back.
    confiscated: Vec<u32>,
    back: Vec<u32>,
    loadout_reported: bool,
    backs: combat::Bucket,
    /// SixM v0.2 (protocol 25): the network vehicle it took over by driving or flying it (pilots.rs).
    flying: Option<NetId>,
    /// The model it sits at the controls of, and since when (server clock).
    controls: Option<(u32, u64)>,
    /// When it last took one over, server clock.
    took_off_us: Option<u64>,
    /// SixM v0.2 (protocol 15): the budget of its networked sounds (sound.rs).
    sounds: combat::Bucket,
    /// SixM v0.2 (protocol 13): its ped's animation and props, carried to the next world on a bucket move.
    anims_carry: Vec<Event>,
    /// SixM v0.2 (protocol 24): how it sits and what is on its weapon (stance.rs).
    stance: stance::Stance,
    /// SixM v0.4 (protocol 31): what scripts have its game do (orders.rs).
    orders: orders::Orders,
    /// SixM v0.4 (protocol 35): the outfit scripts put on it (dress.rs).
    dress: dress::Dress,
    /// SixM v0.2 (protocol 38): what it said about cars, and may say (cars.rs).
    cars: cars::Reporting,
}

/// A137: the first version that decodes [`Event::PvpState`].
const PVP_STATE_SINCE: [u16; 3] = [0, 0, 79];
/// A137: how often PvP states are checked for changes (countdowns end on their own).
const PVP_STATE_EVERY_US: u64 = 500_000;

/// SixM v0.4 (protocol 23): how far a player is in taking in a world it just entered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Settling {
    /// This many events of the backlog it entered with still go out. Changes since then queue behind those, and on a
    /// busy server there may always be some, so they don't count.
    Sending(usize),
    /// All of it went out; its game has it once it has everything before this mark ([`Connection::events_mark`]).
    Until(u64),
    Done,
}

/// B121: a player's join backlog is fed into its connection while fewer reliable events than this wait there. Some of the
/// [`revived_net::proto::MAX_RELIABLE_IN_FLIGHT`] stay free, so a chat or a shot leaves at once.
pub const BACKLOG_IN_FLIGHT: usize = 24;
/// While the world's changes alone keep more than [`BACKLOG_IN_FLIGHT`] waiting (a busy server, a slow link), one backlog
/// event a tick still goes out below this many: otherwise a joiner never gets the rest of the world.
pub const BACKLOG_MOST_WAITING: usize = 128;

/// The backlog event is about an ambient ped or car, by the key its host gave it: it means nothing once the player has
/// another host. Everything else a joiner waits for (objects, network entities, state, map, pickups) stays true.
pub(crate) fn names_ambient(ev: &Event) -> bool {
    matches!(ev, Event::AmbientOutfit { .. } | Event::VehicleLook { id: 0, .. })
}

/// B121: the backlog event `ev` is about the same thing as `live` (an ambient ped outfit or vehicle look by key).
fn same_subject(ev: &Event, live: &Event) -> bool {
    match (ev, live) {
        (Event::AmbientOutfit { key: a, .. }, Event::AmbientOutfit { key: b, .. }) => a == b,
        (Event::VehicleLook { key: a, .. }, Event::VehicleLook { key: b, .. }) => a == b,
        (Event::StateSet { bag: a, key: k, .. }, Event::StateSet { bag: b, key: l, .. }) => a == b && k == l, // SixM v0.2
        _ => map::same_map_subject(ev, live) || pickups::same_pickup(ev, live), // SixM v0.2 (protocols 12 and 26)
    }
}

impl Player {
    /// B121: a live ambient outfit or look: drop a pending backlog copy for the same key (it is older), then send.
    fn send_live(&mut self, ev: Event) {
        self.backlog.retain(|b| !same_subject(b, &ev));
        self.conn.send_event(ev);
    }

    /// The world's changes wait in the backlog: it still drains, or the link is too slow for all of them. There a newer
    /// value replaces the older one and a deleted entity takes its events with it. In the connection they would pile up
    /// for as long as the player is in.
    fn behind(&self) -> bool {
        !self.backlog.is_empty() || self.conn.unacked_events() >= BACKLOG_MOST_WAITING
    }

    /// The spawn of `net` hasn't left for this player's game yet.
    fn awaits_spawn(&self, net: NetId) -> bool {
        self.backlog.iter().any(|e| matches!(e, Event::NetSpawn { net: n, .. } if *n == net))
    }

    /// SixM v0.2: a state change. While the player is [behind](Player::behind) it goes to the end of its backlog
    /// (replacing a pending copy of the same key in place), so it never overtakes the NetSpawn or the older value it
    /// updates; otherwise straight into the connection.
    fn send_state(&mut self, ev: Event) {
        if !self.behind() {
            self.conn.send_event(ev);
        } else if let Some(old) = self.backlog.iter_mut().find(|b| same_subject(b, &ev)) {
            *old = ev;
        } else {
            self.backlog.push_back(ev);
        }
    }
}

/// SixM v0.3 (protocol 22): queues, reliably and first on a new session, a `Join` for each player in `roster` that
/// its Welcome has no room for (see [`welcome_fit`]). The client counts them off the Welcome's `more`.
fn send_roster_rest(conn: &mut Connection, roster: &[(u8, String)]) {
    for (id, name) in &roster[welcome_fit(roster)..] {
        conn.send_event(Event::Join { id: *id, name: name.clone() });
    }
}

/// SixM v0.2: a server-side state bag change handler (FiveM's `AddStateBagChangeHandler`).

fn next_position_epoch() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

type StateHandler = Box<dyn FnMut(&statebag::StateChange) + Send>;

#[derive(Clone, Debug, PartialEq)]
pub enum LogLine {
    /// SixM v0.3: `identifiers` as [`Server::identifiers`] gives them (verified `sixm:` first). `temp`: the temporary
    /// id it had while connecting (FiveM's `playerJoining` oldID); `None` for a session restart of a joined player.
    Joined { id: u8, name: String, addr: SocketAddr, identifiers: Vec<String>, temp: Option<u32>, game_host: HostInfo },
    /// SixM v0.3 (protocol 8): a proven join starts waiting under temporary id `temp` (FiveM's `playerConnecting`):
    /// the host runs scripts' deferrals and sets its queue priority.
    Connecting { temp: u32, name: String, addr: SocketAddr, identifiers: Vec<String> },
    /// SixM v0.3: join `temp` ended before Welcome: the player left, timed out, was refused or joined again.
    ConnectEnded { temp: u32, why: String },
    /// SixM (protocol 39): join `temp`'s player answered the card a script showed. For scripts, not for the server's log:
    /// it may hold a password or a code.
    CardAnswer { temp: u32, card: u32, data: String },
    /// Something the server's owner may want to know about join `temp`, which goes on.
    ConnectNote { temp: u32, text: String },
    /// SixM v0.5 (protocol 19): the mods a joining player's game reported, each with the policy's verdict.
    Mods { name: String, addr: SocketAddr, mods: String },
    Left { id: u8, name: String, why: String },
    Refused { addr: SocketAddr, reason: RefuseReason, text: String },
    Chat { id: u8, text: String },
    /// A118: player `id` now gets the ambient world from `source` (its own id: it hosts its area; 0: nobody).
    AmbientSource { id: u8, source: u8 },
    /// SixM v0.2: a script turned a bucket's population on or off (`SetRoutingBucketPopulationEnabled`).
    Population { bucket: u8, enabled: bool },
    /// SixM v0.4: a script moved player `id` between routing buckets.
    Moved { id: u8, from: u8, to: u8 },
    /// SixM: player `id` came into player `of`'s scope or left it. For scripts, not for the server's log.
    Scope { entered: bool, id: u8, of: u8 },
    /// SixM v0.4 (protocol 31): a script's order a player's game didn't carry out, and why (orders.rs).
    Order { text: String },
    /// SixM v0.2 (protocol 7): player `id` died; `killer` 0 = no player. `weapon` 0 = unknown.
    Died { id: u8, killer: u8, weapon: u32 },
    /// SixM v0.2 (protocol 7): player `id` came back to life at `pos`.
    Respawned { id: u8, pos: [f32; 3] },
}

pub struct Server {
    buckets: BTreeMap<u8, Server>, // SixM: only the root owns additional worlds
    departures: (u64, u64), // clean Bye and inactivity removals in this world
    cfg: Config,
    version: [u16; 3],
    players: BTreeMap<u8, Player>,
    by_addr: HashMap<SocketAddr, u8>,
    pending: Vec<(SocketAddr, ChannelId, [u8; 16])>,
    /// SixM v0.3: this server's identity scope (Config::identity_scope) and the joins waiting for a proof.
    scope: [u8; 32],
    auth_pending: Vec<PendingAuth>,
    /// Host-local maintenance control; neither persisted nor sent in status replies.
    admissions_paused: bool,
    /// SixM v0.3: proofs refused lately (address, nonce, the refusal, when), so a proof resent because the Refuse
    /// was lost hears it again instead of nothing.
    auth_refused: VecDeque<(SocketAddr, [u8; 32], Packet, u64)>,
    last_clock_us: u64,
    /// A137: when PvP states were last checked.
    last_pvp_us: u64,
    /// SixM: which players' entity scopes are due, and the clock of the last tick (entity_scope.rs).
    scope_round: u8,
    entity_clock_us: u64,
    /// SixM: what the owner allows players' games (limiters.rs), the same in every world.
    limits: limiters::Limits,
    /// SixM v0.2: when entities at rest were last repeated, and far owners looked for.
    last_refresh_us: u64,
    refresh_round: u8,
    /// A139: the first time the server saw (its first tick or packet), for the uptime in status answers.
    started_us: u64,
    /// Things worth a log line, drained by the caller.
    pub log: Vec<LogLine>,
    /// Events the server doesn't relay (Enter/ExitVehicle, and anything only the server sends).
    pub dropped_events: u64,
    /// A113: the weather authority's last report (prev type, next type, blend), for relays and joiners.
    pub weather_now: Option<(u32, u32, f32)>,
    /// A123: world objects reported broken / looted: (model, the place's bits) -> (place, state bits, B124: the
    /// report's number, for dropping the oldest and sending joiners the newest).
    pub objects: std::collections::BTreeMap<(u32, [u32; 3]), ([f32; 3], u8, u64)>,
    objects_seq: u64,
    /// Shots and hits relayed or refused (B98).
    pub combat: combat::CombatStats,
    /// B99: ambient sync (host choice, the host's entities, relay).
    pub ambient: ambient::Ambient,
    /// B129: the PvP rule and each player's passive mode (pvp.rs).
    pub pvp: pvp::Pvp,
    /// SixM v0.2: this world's network entities (netid.rs). Every world has its own; ids never cross.
    pub net: netid::Registry,
    /// SixM v0.4: players' console commands (`/ensure race`), drained by the caller and run through
    /// [`console::Console`] as [`console::Source::Player`]. Answer with [`Server::tell`].
    pub commands: Vec<ChatCommand>,
    /// SixM v0.4: lowercase names of commands resources registered (`RegisterCommand`). Chat lines
    /// `/<name> ...` go to [`Server::commands`] too. Set with [`Server::set_script_commands`].
    script_commands: std::collections::BTreeSet<String>,
    /// SixM v0.2: this world's state bags (statebag.rs). The global bag is copied into every world by the root.
    pub state: statebag::StateBags,
    /// SixM v0.2: this world's routing bucket (0 for the root).
    bucket_id: u8,
    /// SixM v0.2: change handlers (on the root only; buckets' changes are drained into them).
    state_handlers: Vec<(u32, Option<String>, Option<revived_net::statebag::BagFilter>, StateHandler)>,
    state_cookie: u32,
    /// SixM v0.4: `SetRoutingBucketEntityLockdownMode` for this world.
    lockdown: routing::Lockdown,
    /// SixM v0.2 (protocol 12): this world's IPLs, interior entity sets and doors (map.rs).
    pub map: map::MapState,
    pub map_stats: map::MapStats,
    /// SixM v0.2 (protocol 26): this world's pickups by number, what they did, and those collected since
    /// [`Server::take_pickups_collected`] (pickups.rs).
    pub pickups: BTreeMap<u32, pickups::Pickup>,
    pub pickup_stats: pickups::PickupStats,
    pickups_taken: Vec<weapons::GameEvent>,
    /// SixM v0.2 (protocol 17): this world's wanted rules (`SetMaxWantedLevel`, `SetDispatchServiceActive`).
    wanted_rules: wanted::Rules,
    pub wanted_stats: wanted::WantedStats,
    pub stance_stats: stance::StanceStats,
    /// SixM v0.2: the latest packet time this world saw (server µs), for script calls that carry no clock.
    wanted_clock_us: u64,
    /// SixM v0.2: `SetRoutingBucketPopulationEnabled` for this world (on by default). Off: no player's game makes
    /// NPCs or traffic here (each is told [`revived_net::proto::AMBIENT_POPULATION_OFF`]) and nothing is synced.
    population: bool,
    /// SixM v0.5: bans and the allowlist, checked in `admit`. Every world shares the root's.
    access: admin::Shared,
    /// SixM v0.5: packets made outside `handle` and `tick` (a kick's Bye), sent with the next tick.
    outbox: Vec<(Packet, SocketAddr)>,
    /// SixM: the goodbyes of players removed lately ([`Server::goodbye_again`]). On the root only.
    removed: VecDeque<Removed>,
    /// SixM v0.4: whole script events from this world's players, drained by [`Server::take_script_events`].
    script_events: Vec<netevent::ScriptEventIn>,
    script_stats: netevent::ScriptEventStats,
    /// SixM v0.4 (protocol 21): most bytes of half-received latent events held for all players of every world. Only the
    /// root's counts.
    pub latent_memory: usize,
    /// SixM v0.2 (protocol 7): hits, explosions and projectiles waiting for server scripts while `script_gate` is
    /// on (weapons.rs), and what the weapon rules did.
    game_events: Vec<weapons::GameEvent>,
    script_gate: bool,
    /// SixM v0.4: while a resource registered `_chat:messageEntered` (the stock `chat` resource), players' plain
    /// chat lines wait in [`Server::take_script_chat`] for it instead of being relayed here.
    chat_to_scripts: bool,
    script_chat: Vec<(u8, String)>,
    /// The newest server clock `handle` or `tick` was given (for game events resolved between them).
    clock_us: u64,
    pub weapons: weapons::WeaponStats,
    /// SixM v0.4: explosions reported lately (weapons.rs).
    recent_explosions: weapons::RecentExplosions,
    /// SixM v0.2 (protocol 18): this world's fires and looped particle effects (effects.rs).
    pub effects: effects::Effects,
    /// SixM v0.4 (protocol 6): the client resources players are told about (the same in every world).
    client_files: std::sync::Arc<delivery::ClientFiles>,
    delivery_stats: delivery::DeliveryStats,
    /// SixM v0.4 (protocol 28): the convars clients may read (the same in every world), and changes to them on their
    /// way (convar_sync.rs).
    client_convars: convar_sync::ClientConvars,
    convar_changes: convar_sync::ConvarChanges,
    /// SixM v0.4: the `sets` convars, for the status answer.
    info_vars: Vec<(String, String)>,
    /// SixM v0.3 (protocol 8): joins between the identity proof and Welcome (connecting.rs).
    connecting: Vec<connecting::Pending>,
    /// SixM v0.3: scripts check joins first (`set_deferrals`).
    deferrals: bool,
    /// SixM v0.3 (protocol 9): server voice channels and who is on the server, shared by every world.
    voice_channels: voice::Shared,
    voice_stats: voice::VoiceStats,
    /// SixM v0.2 (protocol 15): sounds playing in this world and who hears them (sound.rs).
    sounds: sound::Sounds,
    sound_stats: sound::SoundStats,
    /// SixM v0.2 (protocol 13): kept animations, scenarios and attachments (anims.rs).
    anims: anims::Anims,
    /// SixM v0.2 (protocol 25): when pilots are next looked at (pilots.rs).
    next_pilots_us: u64,
    next_seats_us: u64, // SixM v0.4 (orders.rs)
    /// SixM v0.8: what this world's cheat checks found, drained by [`Server::take_cheats`].
    cheats: Vec<anticheat::Finding>,
}

/// SixM v0.4: a chat line that is a console command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatCommand {
    pub id: u8,
    pub name: String,
    /// The line without its `/`.
    pub line: String,
    binding: ChatCommandBinding,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ChatCommandBinding {
    occupation: u64,
    session: u32,
}

impl ChatCommandBinding {
    fn of(player: &Player) -> Self {
        Self { occupation: player.occupation, session: player.conn.session }
    }

    fn is_current(self, live: Option<Self>) -> bool {
        live == Some(self)
    }
}

#[cfg(test)]
mod chat_command_binding_tests {
    use super::ChatCommandBinding;

    #[test]
    fn deferred_work_requires_the_current_admission_and_connection() {
        let bound = ChatCommandBinding { occupation: 4, session: 12 };
        assert!(bound.is_current(Some(bound)));
        assert!(!bound.is_current(None));
        assert!(!bound.is_current(Some(ChatCommandBinding { occupation: 5, ..bound })));
        assert!(!bound.is_current(Some(ChatCommandBinding { session: 13, ..bound })));
    }
}

fn random_u64() -> u64 {
    // RandomState is seeded from the OS RNG; good enough for salts and session ids.
    let mut h = RandomState::new().build_hasher();
    h.write_u64(0);
    h.finish()
}

impl Server {
    /// SixM v0.4: the commands resources registered, so players' `/name` chat lines reach the console
    /// dispatcher in every world.
    pub fn set_script_commands(&mut self, names: impl IntoIterator<Item = String>) {
        let set: std::collections::BTreeSet<String> = names.into_iter().map(|n| n.to_ascii_lowercase()).collect();
        if set == self.script_commands {
            return;
        }
        for world in self.buckets.values_mut() {
            world.script_commands = set.clone();
        }
        self.script_commands = set;
    }

    /// `version` is this server's ReVIved version; clients must match its first two numbers.
    pub fn new(cfg: Config, version: [u16; 3]) -> Self {
        let rule = cfg.pvp;
        let scope = cfg.identity_scope.unwrap_or_default();
        let wanted_rules = wanted::Rules::from_config(&cfg);
        Self {
            buckets: cfg.buckets.worlds(&cfg, version), // SixM: empty for a single world
            departures: (0, 0),
            cfg,
            version,
            players: BTreeMap::new(),
            by_addr: HashMap::new(),
            pending: Vec::new(),
            scope,
            auth_pending: Vec::new(),
            admissions_paused: false,
            auth_refused: VecDeque::new(),
            last_clock_us: 0,
            last_pvp_us: 0,
            scope_round: 0,
            entity_clock_us: 0,
            limits: Default::default(),
            last_refresh_us: 0,
            refresh_round: 0,
            started_us: 0,
            log: Vec::new(),
            dropped_events: 0,
            weather_now: None,
            objects: std::collections::BTreeMap::new(),
            objects_seq: 0,
            combat: combat::CombatStats::default(),
            ambient: ambient::Ambient::default(),
            pvp: pvp::Pvp::new(rule),
            net: netid::Registry::default(),
            commands: Vec::new(),
            script_commands: Default::default(),
            state: statebag::StateBags::default(),
            bucket_id: 0,
            state_handlers: Vec::new(),
            state_cookie: 0,
            access: admin::Access::default().shared(),
            outbox: Vec::new(),
            removed: VecDeque::new(),
            script_events: Vec::new(),
            script_stats: Default::default(),
            latent_memory: netevent::LATENT_MEMORY,
            game_events: Vec::new(),
            script_gate: false,
            chat_to_scripts: false,
            script_chat: Vec::new(),
            clock_us: 0,
            weapons: Default::default(),
            client_files: Default::default(),
            client_convars: Default::default(),
            convar_changes: Default::default(),
            info_vars: Vec::new(),
            delivery_stats: Default::default(),
            lockdown: Default::default(),
            map: Default::default(),
            map_stats: Default::default(),
            pickups: Default::default(),
            pickup_stats: Default::default(),
            pickups_taken: Vec::new(),
            wanted_rules,
            wanted_stats: Default::default(),
            stance_stats: Default::default(),
            wanted_clock_us: 0,
            population: true,
            connecting: Vec::new(),
            deferrals: false,
            voice_channels: Default::default(),
            voice_stats: Default::default(),
            sounds: Default::default(),
            sound_stats: Default::default(),
            anims: Default::default(),
            next_pilots_us: 0,
            next_seats_us: 0,
            cheats: Vec::new(),
            recent_explosions: Default::default(),
            effects: Default::default(),
        }
        .share_voice()
    }

    /// SixM v0.3: every world uses the root's voice channels.
    fn share_voice(mut self) -> Self {
        for w in self.buckets.values_mut() {
            w.voice_channels = self.voice_channels.clone();
        }
        self
    }

    /// Pause or resume fresh authenticated admissions, leaving current players and
    /// already verified deferrals/queued admissions alone. The server binary
    /// exposes this to host stdin only.
    pub fn set_admissions_paused(&mut self, paused: bool) {
        self.admissions_paused = paused;
        for world in self.buckets.values_mut() {
            world.admissions_paused = paused;
        }
    }

    pub fn admissions_paused(&self) -> bool {
        self.admissions_paused
    }

    /// True only during a pause with no live sessions or authenticated pending admissions.
    /// The latter includes deferrals, queued joins and ready entries not yet admitted.
    pub fn admissions_drained(&self) -> bool {
        self.admissions_paused && self.admissions_empty()
    }

    /// Nobody is playing, joining or queued, in any routing bucket.
    pub fn admissions_empty(&self) -> bool {
        self.players.is_empty() && self.connecting.is_empty()
            && self.buckets.values().all(Self::admissions_empty)
    }

    /// SixM v0.5: the bans and allowlist every world checks joins against (the console holds the same).
    pub fn set_access(&mut self, access: admin::Shared) {
        for world in self.buckets.values_mut() {
            world.access = access.clone();
        }
        self.access = access;
    }

    /// SixM v0.5: removes player `id` from whichever world it is in, as FiveM's `DropPlayer` and `clientkick` do.
    /// The player hears `reason` as a server chat line and then a Bye (reason [`bye::KICKED`]); scripts' `playerDropped`
    /// and the log get `why`. The Bye goes out with the next tick. `false`: no such player.
    pub fn drop_player(&mut self, id: u8, reason: &str, why: &str, now_us: u64) -> bool {
        let mut out = Vec::new();
        let world = if self.players.contains_key(&id) { Some(&mut *self) } else { self.buckets.values_mut().find(|w| w.players.contains_key(&id)) };
        let Some(world) = world else { return false };
        let p = world.players.get_mut(&id).expect("found above");
        let text = if reason.is_empty() { "You were removed from the server.".to_string() } else { format!("You were removed from the server: {reason}") };
        let mut rest = text.as_str();
        while !rest.is_empty() {
            let mut end = rest.len().min(revived_net::proto::MAX_CHAT);
            while !rest.is_char_boundary(end) {
                end -= 1;
            }
            p.conn.send_event(Event::Chat { id: 0, text: rest[..end].to_string() });
            rest = &rest[end..];
        }
        // The chat line rides in the Bye packet (a client reads a packet's events before its message); twice, as
        // the Bye is not resent.
        for _ in 0..2 {
            out.push((p.conn.build(Message::Bye { reason: bye::KICKED }), p.addr));
        }
        world.remove(id, why, now_us);
        let lines: Vec<LogLine> = world.log.drain(..).collect();
        self.log.extend(lines);
        if let Some((bye, addr)) = out.first() {
            if self.removed.len() >= MAX_REMOVED {
                self.removed.pop_front();
            }
            self.removed.push_back(Removed { addr: *addr, bye: bye.clone(), at_us: now_us, said_us: now_us });
        }
        self.outbox.extend(out);
        true
    }

    /// SixM: a removed player whose game goes on sending missed the goodbye. It hears it again, or it would take the
    /// silence for a lost connection and come back by itself (`revived_net::rejoin`).
    pub(crate) fn goodbye_again(&mut self, p: &Packet, from: SocketAddr, now_us: u64) -> Option<(Packet, SocketAddr)> {
        let of = |r: &Removed| r.addr == from && r.bye.header.session == p.header.session && r.bye.header.channel == p.header.channel;
        let r = self.removed.iter_mut().find(|r| of(r) && now_us.saturating_sub(r.said_us) >= REMOVED_AGAIN_US)?;
        r.said_us = now_us;
        Some((r.bye.clone(), from))
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    /// SixM v0.4: `sv_hostname`: the name in status answers (the launcher's server list).
    pub fn set_name(&mut self, name: &str) {
        self.cfg.name = revived_net::proto::info::clean(name, revived_net::proto::info::MAX_SERVER_NAME);
    }

    /// Whether deferred work still belongs to the accepted connection, even after a bucket move.
    pub fn chat_command_is_current(&self, command: &ChatCommand) -> bool {
        let live = self.worlds().find_map(|(_, world)| world.players.get(&command.id)).map(ChatCommandBinding::of);
        command.binding.is_current(live)
    }

    /// Read or change the ordinary chat mute for the exact live occupant of this ID.
    /// The operator entry point is host stdin, not the shared console dispatcher.
    pub fn live_chat_mute(&mut self, id: u8, setting: Option<bool>) -> Option<bool> {
        let world = if self.players.contains_key(&id) {
            self
        } else {
            self.buckets.values_mut().find(|w| w.players.contains_key(&id))?
        };
        let player = world.players.get_mut(&id)?;
        if let Some(muted) = setting {
            player.chat_muted = muted;
        }
        Some(player.chat_muted)
    }

    /// SixM v0.4: a server chat line (sender 0) to one player, in whichever world it is. `false`: no such player.
    pub fn tell(&mut self, id: u8, text: String) -> bool {
        let world = if self.players.contains_key(&id) { Some(self) } else { self.buckets.values_mut().find(|w| w.players.contains_key(&id)) };
        let Some(p) = world.and_then(|w| w.players.get_mut(&id)) else { return false };
        // A chat event holds MAX_CHAT bytes: split longer answers on character boundaries.
        let mut rest = text.as_str();
        while !rest.is_empty() {
            let mut end = rest.len().min(revived_net::proto::MAX_CHAT);
            while !rest.is_char_boundary(end) {
                end -= 1;
            }
            p.conn.send_event(Event::Chat { id: 0, text: rest[..end].to_string() });
            rest = &rest[end..];
        }
        true
    }

    /// SixM v0.6: a server chat line (sender 0) to every player in every world. Returns how many heard it.
    pub fn announce(&mut self, text: &str) -> usize {
        let ids: Vec<u8> = self.all_players().map(|p| p.id).collect();
        ids.into_iter().filter(|&id| self.tell(id, text.to_string())).count()
    }

    /// SixM v0.6: a clean shutdown that says why. Every player hears `reason` as a server chat line, which
    /// rides in their Bye (reason [`bye::SHUTDOWN`]); the Bye goes twice, as it is not resent. An empty
    /// reason is [`Server::shutdown`].
    pub fn shutdown_with(&mut self, reason: &str) -> Vec<(Packet, SocketAddr)> {
        if reason.is_empty() {
            return self.shutdown();
        }
        self.announce(reason);
        let out = self.shutdown();
        out.iter().cloned().chain(out.iter().cloned()).collect()
    }

    pub fn player_count(&self) -> usize {
        self.all_players().count() // SixM: shared capacity
    }

    /// Local capacity diagnostics: visits every world once, without collecting player
    /// identifiers or allocating. Queued joins are separate from both player work queues.
    pub fn queue_depth(&self) -> perf::QueueDepth {
        let mut depth = perf::QueueDepth::default();
        for (_, world) in self.worlds() {
            depth.admissions_waiting += world.connecting.iter()
                .filter(|p| p.stage == connecting::Stage::Queued).count();
            for player in world.players.values() {
                let reliable = player.conn.unacked_events();
                depth.reliable_total += reliable;
                depth.reliable_max_one = depth.reliable_max_one.max(reliable);
                let replay = player.backlog.len();
                depth.replay_total += replay;
                depth.replay_max_one = depth.replay_max_one.max(replay);
            }
        }
        depth
    }

    /// SixM v0.4: hand players' plain chat lines to server scripts (`_chat:messageEntered`, the stock `chat`
    /// resource) instead of relaying them. Lines already waiting stay in [`Server::take_script_chat`].
    pub fn set_chat_to_scripts(&mut self, on: bool) {
        self.chat_to_scripts = on;
        for w in self.buckets.values_mut() {
            w.chat_to_scripts = on;
        }
    }

    /// SixM v0.4: plain chat lines waiting for scripts, `(player, text)`, every world's in arrival order per world.
    pub fn take_script_chat(&mut self) -> Vec<(u8, String)> {
        let mut out = std::mem::take(&mut self.script_chat);
        for w in self.buckets.values_mut() {
            out.append(&mut w.script_chat);
        }
        out
    }

    /// SixM v0.4: relays a waiting chat line the way the server does without scripts: to the other players in the
    /// sender's world. A player who left since makes it a no-op.
    pub fn relay_chat(&mut self, id: u8, text: String) {
        let Some(bucket) = self.world_of(id) else { return };
        if let Some(w) = if bucket == 0 { Some(self) } else { self.buckets.get_mut(&bucket) } {
            w.broadcast(Event::Chat { id, text }, Some(id));
        }
    }

    /// Who the public pages may name (info_pages.rs): everyone, in whatever bucket, since that isn't said. Nobody with
    /// `discovery_player_names` off, or where the owner's config keeps players apart by name.
    pub(crate) fn public_players(&self) -> Vec<(u8, String)> {
        if self.cfg.discovery_player_names && self.cfg.buckets == Default::default() {
            self.player_names()
        } else {
            Vec::new()
        }
    }

    pub fn player_names(&self) -> Vec<(u8, String)> {
        self.all_players().map(|p| (p.id, p.name.clone())).collect() // SixM: server console
    }

    /// SixM v0.3: player `id`'s identifiers (FiveM's `GetPlayerIdentifiers`): its verified `sixm:<40 hex>` first,
    /// then `ip:<address>`. `None`: no such player.
    pub fn identifiers(&self, id: u8) -> Option<&[String]> {
        self.all_players().find(|p| p.id == id).map(|p| p.identifiers.as_slice())
    }

    /// SixM v0.3: this server's identity scope (players' `sixm:` identifiers are derived under it).
    pub fn identity_scope(&self) -> [u8; 32] {
        self.scope
    }

    /// B107: everyone with a state: (id, name, server time it arrived, newest state), for recording.
    pub fn states(&self) -> Vec<(u8, &str, u64, PlayerState)> {
        self.all_players().filter_map(|p| p.state.map(|(t, s)| (p.id, p.name.as_str(), t, s))).collect() // SixM: global recording
    }

    /// Game-clock minutes since midnight at server time `now_us`.
    pub fn clock_minutes(&self, now_us: u64) -> u16 {
        let mins = self.cfg.clock_start as f64 + now_us as f64 / 1e6 / self.cfg.seconds_per_minute.max(0.001);
        (mins as u64 % 1440) as u16
    }

    fn refuse(&mut self, from: SocketAddr, reason: RefuseReason, text: String) -> (Packet, SocketAddr) {
        self.log.push(LogLine::Refused { addr: from, reason, text: text.clone() });
        (raw(Message::Refuse { reason, text }), from)
    }

    // SixM: routing selects the world before any session event is processed.
    fn handle_local(&mut self, p: Packet, from: SocketAddr, now_us: u64, reserved: &[u8]) -> Vec<(Packet, SocketAddr)> {
        let mut out = Vec::new();
        self.wanted_clock_us = self.wanted_clock_us.max(now_us);
        if let Message::Hello { name, password_hash: hash, version, exe_sha256 } = &p.msg {
            self.hello(from, name, hash, *version, exe_sha256, p.header.channel, now_us, &mut out, reserved); // SixM
            return out;
        }
        if let Message::AuthProof { nonce, key, signature, game_host } = &p.msg {
            self.auth_proof(from, nonce, key, signature, game_host, p.header.channel, now_us, &mut out, reserved); // SixM v0.3
            return out;
        }
        if let Message::Card(m) = p.msg {
            self.connecting_card(from, &p.header.channel, m, now_us, &mut out); // SixM (protocol 39)
            return out;
        }
        if let Message::ModsReport { nonce, total, part, mods } = p.msg {
            self.mods_report(from, &nonce, &p.header.channel, total, part, mods, now_us, &mut out); // SixM v0.5
            return out;
        }
        let Some(&id) = self.by_addr.get(&from) else {
            // SixM v0.3: a player waiting to join gave up (its Bye has no session yet).
            if matches!(p.msg, Message::Bye { .. }) && p.header.session == 0 {
                self.connecting_bye(from, &p.header.channel);
            }
            return out; // not joined: only Hello is answered
        };
        let Some(pl) = self.players.get_mut(&id) else { return out };
        // SixM (protocol 27): whoever carries a player's datagrams may open channels of their own from the same address;
        // the player's session answers only to the channel that proved its identity.
        if p.header.session != pl.conn.session || p.header.channel != pl.conn.channel {
            return out;
        }
        // SixM v0.4 (protocol 23): the bulk lane has its own numbers and acks.
        let r = match pl.conn.receive_bulk(p, now_us) {
            Ok((events, packets)) => {
                out.extend(packets.into_iter().map(|p| (p, from)));
                revived_net::Received { msg: Message::Events, events, newest: false }
            }
            Err(p) => {
                let Some(r) = pl.conn.receive(p) else { return out };
                r
            }
        };
        pl.last_heard_us = now_us;
        match r.msg {
            Message::State { state, health_rev, order_rev, .. } if r.newest => {
                pl.state = Some((now_us, state));
                pl.position_receipts = pl.position_receipts.saturating_add(1);
                if let Some(rev) = health_rev {
                    self.health_report(id, &state, rev, now_us); // SixM v0.2 (protocol 7)
                }
                self.orders_state(id, order_rev, &state, now_us); // SixM v0.4 (protocol 31)
                // SixM v0.8: speed, teleports and the weapon in hand (anticheat.rs).
                self.watch_motion(id, now_us);
                self.watch_weapon(id, state.weapon, "held", now_us);
                self.stance_state(id, &state); // SixM v0.2 (protocol 24)
                // SixM v0.4 (protocol 31): a report from before a teleport doesn't count for the player's place.
                if !self.orders_hold(id) {
                    self.pickup_claims(id, &state, now_us); // SixM v0.2 (protocol 26)
                }
            }
            Message::Ping { t0 } => {
                let pong = pl.conn.build(Message::Pong { t0, t1: now_us });
                out.push((pong, from));
            }
            Message::Bye { .. } => {
                // SixM v0.4 (protocol 36): in the player's own words, if they gave any.
                let why = self.players.get(&id).and_then(|p| p.quit_reason.clone()).map_or_else(|| "bye".to_string(), |r| format!("quit: {r}"));
                if self.remove(id, &why, now_us) {
                    self.departures.0 = self.departures.0.saturating_add(1);
                }
                return out;
            }
            // SixM v0.2: owner writes; the registry refuses (and counts) any that aren't current.
            Message::Entities { writes, .. } => {
                for w in &writes {
                    let _ = self.net.write(id, w, now_us);
                }
            }
            // SixM v0.3 (protocol 9): a voice frame goes on at once to whoever hears it (voice.rs).
            Message::Voice { target, seq, frame, .. } => self.voice_frame(id, target, seq, frame, now_us, &mut out),
            Message::Ambient { time_us, entities } => {
                // SixM v0.4: a strict lockdown syncs no population made by players' games.
                if !self.population {
                    self.ambient.stats.population_off += 1;
                } else if self.cfg.ambient && self.lockdown != routing::Lockdown::Strict {
                    self.ambient.report(id, &entities, time_us, now_us);
                } else {
                    self.ambient.stats.not_host += 1;
                }
            }
            _ => {}
        }
        for ev in r.events {
            match ev {
                Event::Chat { text, .. } => {
                    // B129: /passive, /pvp, /team are for the server, not the chat.
                    if text.starts_with('/') {
                        let name = self.players.get(&id).map(|p| p.name.clone()).unwrap_or_default();
                        // SixM v0.4: built-in console commands go to the dispatcher (console.rs), which checks
                        // command.<name> ACE objects and answers with tell().
                        let word = text.strip_prefix('/').unwrap_or_default().split(char::is_whitespace).next().unwrap_or_default().to_ascii_lowercase();
                        if console::routes_chat(&text) || self.script_commands.contains(&word) {
                            // SixM: more than rateLimiter_netCommand allows are dropped (limiters.rs).
                            let limit = self.limits.net_command;
                            if let Some(player) = self.players.get_mut(&id) {
                                if !player.command_budget.take(now_us, limit.rate, limit.burst) {
                                    continue;
                                }
                                let binding = ChatCommandBinding::of(player);
                                self.commands.push(ChatCommand { id, name, line: text[1..].to_string(), binding });
                            }
                            continue;
                        }
                        if let Some(r) = self.pvp.command(&name, &text, now_us) {
                            self.pvp_answer(id, r);
                            continue;
                        }
                    }
                    if self.players.get(&id).is_some_and(|p| p.chat_muted) {
                        continue;
                    }
                    self.log.push(LogLine::Chat { id, text: text.clone() });
                    if self.chat_to_scripts {
                        self.script_chat.push((id, text));
                    } else {
                        self.broadcast(Event::Chat { id, text }, Some(id));
                    }
                }
                // A77: relayed as is, with the sender's id.
                // B102: and kept for players who join later.
                Event::Outfit { items, .. } => {
                    self.outfit_report(id, items); // SixM (protocol 35): rate limited, behind a script's (dress.rs)
                }
                Event::Dressed { rev, why, refused, text } => self.outfit_answer(id, rev, why, &refused, &text, now_us),
                // SixM v0.2 (protocol 25): the long guns on its back (carry.rs).
                Event::BackWeapons { weapons, .. } => self.back_report(id, weapons, now_us),
                Event::Shot { origin, dir, weapon, .. } => self.shot(id, origin, dir, weapon, now_us),
                // SixM v0.3 (protocol 9): how the player talks (voice.rs).
                Event::VoiceSetup { range, channel, listen } => self.voice_setup(id, range, channel, &listen),
                Event::VoiceTarget { target, players, channels } => self.voice_target(id, target, &players, &channels),
                Event::Hit { target, damage, weapon, component, flags, time_ms, .. } => {
                    self.hit(id, weapons::GameEvent::Damage { bucket: self.bucket_id, sender: id, target, damage, weapon, component, flags, time_ms }, now_us)
                }
                // SixM v0.2 (protocol 7): weapons.rs.
                Event::Loadout { rev, current, weapons } => self.loadout_report(id, rev, current, &weapons, now_us),
                Event::Projectile { weapon, model, origin, vel, .. } => {
                    self.projectile(id, weapons::GameEvent::Projectile { bucket: self.bucket_id, sender: id, weapon, model, origin, vel }, now_us)
                }
                Event::Explosion { kind, pos, scale, shake, flags, owner, .. } => {
                    // Only the server may mark an explosion as its own (every game applies that one's damage).
                    let flags = flags & (revived_net::proto::explosion_flags::AUDIBLE | revived_net::proto::explosion_flags::INVISIBLE);
                    self.explosion(id, weapons::GameEvent::Explosion { bucket: self.bucket_id, sender: id, kind, pos, scale, shake, flags, owner }, now_us)
                }
                // SixM v0.4 (protocol 31): orders.rs.
                Event::PlayerOrderRefused { rev, why, text } => self.order_refused(id, rev, why, &text, now_us),
                // SixM v0.2 (protocol 24): stance.rs.
                Event::Sit { scenario, .. } => self.sit_report(id, scenario, now_us),
                Event::WeaponLook { weapon, items, .. } => self.weapon_look_report(id, weapon, items, now_us),
                Event::Respawn { pos, heading, .. } => self.respawn_request(id, pos, heading, now_us),
                // SixM v0.2 (protocol 18): effects.rs.
                Event::Fire { handle, pos, children, gas, .. } => self.fire_report(id, handle, pos, children, gas, now_us),
                Event::FireOut { handle, .. } => self.fire_out_report(id, handle),
                Event::FireClear { pos, radius, .. } => self.fire_clear_report(id, pos, radius, now_us),
                ev @ Event::Ptfx { .. } => self.ptfx_report(id, ev, now_us),
                Event::PtfxStop { handle, .. } => self.ptfx_stop_report(id, handle),
                // SixM v0.2 (protocol 15): networked script sounds (sound.rs).
                Event::SoundPlay { sound, at, name, set, range, .. } => self.sound_play(id, sound, at, name, set, range, now_us),
                Event::SoundStop { sound, .. } => self.sound_stop(id, sound),
                // SixM v0.2 (protocol 13): scripted animations, scenarios and attachments (anims.rs).
                ev @ (Event::Anim { .. } | Event::AnimStop { .. } | Event::TaskClear { .. } | Event::Scenario { .. } | Event::Attach { .. } | Event::Detach { .. }) => {
                    self.anim_report(id, ev, now_us)
                }
                // B99: ignored (host stays 0) while ambient sync is off on this server.
                Event::AmbientOffer { on } if self.cfg.ambient => {
                    let changed = self.ambient.offer(id, on);
                    self.tell_sources(&changed);
                }
                // B111: the host's ped outfits, kept per key and relayed to everyone else.
                Event::AmbientOutfit { key, items } if self.ambient_live() => {
                    if self.ambient.outfit(id, key, &items) && !self.cfg.scoped_sync { // SixM: scoped delivery at relay
                        for to in self.ambient.dependents(id) {
                            if let Some(p) = self.players.get_mut(&to) {
                                p.send_live(Event::AmbientOutfit { key, items: items.clone() });
                            }
                        }
                    }
                }
                // A114: a vehicle's parts. A player's own car (key 0) goes to everyone else under their id;
                // an ambient vehicle (key != 0) only from the ambient host, under id 0.
                Event::VehicleStatus { key, doors_open, doors_broken, tyres, windows, body, engine, .. } => {
                    if key == 0 {
                        let ev = Event::VehicleStatus { id, key, doors_open, doors_broken, tyres, windows, body, engine };
                        self.players.get_mut(&id).into_iter().for_each(|p| p.note_own_car(&ev)); // SixM: for joiners
                        self.broadcast(ev, Some(id));
                    } else if self.ambient_live() && self.ambient.is_host(id) {
                        // A118: an ambient vehicle's key means something only to the players following this host.
                        for to in self.ambient.dependents(id) {
                            if let Some(p) = self.players.get_mut(&to) {
                                p.conn.send_event(Event::VehicleStatus { id: 0, key, doors_open, doors_broken, tyres, windows, body, engine });
                            }
                        }
                    }
                }
                // A114: the parts fitted to a vehicle. A player's own car (key 0) goes to everyone else under
                // their id; a host's ambient vehicle goes to its followers under id 0 and is kept for later ones.
                Event::VehicleLook { key, items, .. } => {
                    if key == 0 {
                        let ev = Event::VehicleLook { id, key, items };
                        self.players.get_mut(&id).into_iter().for_each(|p| p.note_own_car(&ev)); // SixM: for joiners
                        self.broadcast(ev, Some(id));
                    } else if self.ambient_live() && self.ambient.look(id, key, &items) && !self.cfg.scoped_sync { // SixM: as above
                        for to in self.ambient.dependents(id) {
                            if let Some(p) = self.players.get_mut(&to) {
                                p.send_live(Event::VehicleLook { id: 0, key, items: items.clone() });
                            }
                        }
                    }
                }
                // A116: a host's armed ped, to the players following that host.
                Event::AmbientCombat { key, weapon, target, flags, shots } if self.ambient_live() => {
                    use combat::{AMBIENT_COMBAT_BURST, AMBIENT_COMBAT_RATE};
                    // B121: per host, AMBIENT_COMBAT_RATE on average (see combat.rs).
                    let ok = self.ambient.is_host(id)
                        && self.players.get_mut(&id).is_some_and(|p| p.ambient_combat.take(now_us, AMBIENT_COMBAT_RATE, AMBIENT_COMBAT_BURST));
                    if !ok {
                        self.combat.ambient_combat_dropped += 1;
                    } else {
                        for to in self.ambient.dependents(id) {
                            if let Some(p) = self.players.get_mut(&to) {
                                p.conn.send_event(Event::AmbientCombat { key, weapon, target, flags, shots });
                            }
                        }
                    }
                }
                // A116: a player's wanted level, to everyone else under their id.
                Event::Wanted { level, .. } => {
                    use combat::{WANTED_BURST, WANTED_RATE};
                    // B121: a player's wanted level changes a few times a minute; WANTED_RATE caps a looping client.
                    // SixM v0.2: a report that lowers the level is never dropped (the game won't repeat a 0); only
                    // raises spend the budget.
                    let lowers = self.players.get(&id).is_some_and(|p| level < p.wanted_level);
                    if lowers || self.players.get_mut(&id).is_some_and(|p| p.wanted.take(now_us, WANTED_RATE, WANTED_BURST)) {
                        // SixM v0.2 (protocol 17): held by the server, capped by the bucket's maximum (wanted.rs).
                        self.wanted_report(id, level, now_us);
                    } else {
                        self.combat.wanted_dropped += 1;
                    }
                }
                // A123: a world object broke or was looted on a player's game: to everyone else, and kept.
                Event::WorldObject { model, pos, state, .. } => {
                    if pos.iter().all(|c| c.is_finite()) && self.players.get_mut(&id).is_some_and(|p| p.objects.take(now_us, combat::OBJECT_RATE, combat::OBJECT_BURST)) {
                        let key = (model, [pos[0].to_bits(), pos[1].to_bits(), pos[2].to_bits()]);
                        self.objects_seq += 1;
                        let s = self.objects.entry(key).or_insert((pos, 0, 0));
                        s.1 |= state & 3;
                        s.2 = self.objects_seq;
                        // B124: drop the least recently reported (the map's own order is by model hash, so its
                        // first entry could be the one just added).
                        if self.objects.len() > MAX_OBJECTS {
                            if let Some(old) = self.objects.iter().min_by_key(|(_, v)| v.2).map(|(k, _)| *k) {
                                self.objects.remove(&old);
                            }
                        }
                        self.broadcast(Event::WorldObject { id, model, pos, state: state & 3 }, Some(id));
                    } else {
                        self.dropped_events += 1;
                    }
                }
                // A113: the weather. Every client reports its own; only the authority's counts (the ambient
                // host, else the lowest player id) and goes to everyone else.
                Event::WorldWeather { prev, next, blend } => {
                    let host = self.ambient.host();
                    let authority = if host != 0 { host } else { self.players.keys().copied().min().unwrap_or(0) };
                    if id == authority && blend.is_finite() {
                        let blend = blend.clamp(0.0, 1.0);
                        self.weather_now = Some((prev, next, blend));
                        self.broadcast(Event::WorldWeather { prev, next, blend }, Some(id));
                    }
                }
                // A110: a player's copy of the host's ped died there: tell the host (only), who kills the ped.
                // P4.7 (0.0.90): how 4, "I threaten store staff": the sender takes its area over (Ambient::rob);
                // nothing goes to the host.
                Event::AmbientKill { how: 4, .. } if self.ambient_live() => {
                    let changed = self.ambient.rob(id, now_us);
                    self.tell_sources(&changed);
                }
                Event::AmbientKill { key, how } if self.ambient_live() => {
                    // B119/B120: only for a ped the sender's host holds, rate-limited per player.
                    if let Some(host) = self.ambient.kill(id, key, how, now_us) {
                        if let Some(h) = self.players.get_mut(&host) {
                            // 0.0.87: "threatened" (3) only to a host that knows it; an older one would kill the ped.
                            if how != 3 || h.version >= [0, 0, 87] {
                                h.conn.send_event(Event::AmbientKill { key, how });
                            }
                        }
                    }
                }
                // SixM v0.2: a player networks one of its entities and owns it.
                Event::NetCreate { req, kind, model, pos } => {
                    let pos = pos.map(f64::from);
                    self.watch_create(id, model, now_us); // SixM v0.8: blocked models, creation floods
                    // SixM v0.4: a bucket in lockdown takes no entities from players.
                    let made = if self.lockdown == routing::Lockdown::Inactive {
                        self.net.create(id, kind, model, pos, netid::Orphan::Migrate, now_us)
                    } else {
                        self.net.stats.create_refused += 1;
                        Err(revived_net::proto::net_refuse::LOCKDOWN)
                    };
                    // SixM v0.8: what the server refused is evidence (a full world is nobody's fault).
                    let why = match made {
                        Err(revived_net::proto::net_refuse::LOCKDOWN) => Some(format!("networked model {model:08x} in locked-down bucket {}", self.bucket_id)),
                        Err(revived_net::proto::net_refuse::OWNER_LIMIT) => Some(format!("tried to own more than {} entities", netid::MAX_PER_OWNER)),
                        Err(revived_net::proto::net_refuse::BAD_VALUE) => Some(format!("networked an entity of kind {kind} at a bad position")),
                        _ => None,
                    };
                    if let Some(why) = why {
                        self.flag(id, anticheat::Check::Entities, why, now_us);
                    }
                    match made {
                        Ok(net) => self.announce_spawn(net, Some((id, req))),
                        Err(why) => {
                            if let Some(p) = self.players.get_mut(&id) {
                                p.conn.send_event(Event::NetRefused { req, why });
                            }
                        }
                    }
                }
                // SixM v0.2: a client writes a state bag (its own player bag, or an entity it owns).
                Event::StateWrite { bag, key, value } => self.client_state_write(id, bag, key, value, now_us),
                // SixM v0.4: a chunk of a player's TriggerServerEvent; whole events wait for the scripts.
                Event::ScriptEvent { head, data } => self.script_chunk(id, head, data, now_us),
                // SixM v0.4 (protocol 21): and a part of a TriggerLatentServerEvent.
                Event::Latent { id: event, part, data } => self.latent_part(id, event, part, data, now_us),
                Event::ResourceWant { digests } => self.resource_want(id, digests),
                // SixM v0.2 (protocol 11): a vehicle's owner reports its class, landing gear, rotors, anchor or train.
                Event::NetVehicle { net, epoch, class, ext, mut engine } => {
                    // SixM: it can't name an engine out of its scope, so "none" doesn't uncouple that one.
                    let coupled = self.net.get(net).and_then(|e| e.vehicle).map_or(NetId::NONE, |v| v.engine);
                    if engine.is_none() && self.players.get(&id).is_some_and(|p| !p.knows(coupled)) {
                        engine = coupled;
                    }
                    if self.net.set_vehicle(id, net, epoch, netid::VehicleInfo { class, ext, engine }).is_err() {
                        self.dropped_events += 1;
                    }
                }
                // SixM v0.2 (protocol 38): and its locks, damage, parts, plate, dents and fuel (cars.rs).
                ev @ (Event::CarCondition { .. } | Event::CarParts { .. } | Event::CarPlate { .. } | Event::CarDents { .. }) => self.car_event(id, ev, now_us),
                // SixM v0.2: only the owner deletes (a stale id or a non-owner's delete does nothing).
                Event::NetDelete { net } => match self.net.delete(id, net, now_us) {
                    Some(c) => self.net_changes(&[c]),
                    None => self.dropped_events += 1,
                },
                _ => self.dropped_events += 1,
            }
        }
        out
    }

    /// SixM v0.2: tells everyone about entity `net`; `creator` (player, request number) gets its own copy
    /// with the request number so it can bind its local entity.
    fn announce_spawn(&mut self, net: NetId, creator: Option<(u8, u16)>) {
        let Some(ev) = self.spawn_event(net) else { return };
        let Some((owner, pos)) = self.net.get(net).map(|e| (e.owner, e.pos)) else { return };
        let hear: Vec<u8> = self.players.values().filter(|p| p.id == owner || self.enters(p, pos)).map(|p| p.id).collect();
        for p in self.players.values_mut().filter(|p| hear.contains(&p.id)) {
            p.learns(net);
            let mut ev = ev.clone();
            if let (Event::NetSpawn { req, .. }, Some((c, r))) = (&mut ev, creator) {
                if p.id == c {
                    *req = r;
                    p.conn.send_event(ev); // it waits for the answer to its request
                    continue;
                }
            }
            if p.behind() {
                p.backlog.push_back(ev);
            } else {
                p.conn.send_event(ev);
            }
        }
    }

    fn spawn_event(&self, net: NetId) -> Option<Event> {
        let e = self.net.get(net)?;
        Some(Event::NetSpawn { net, owner: e.owner, epoch: e.epoch, req: 0, kind: e.kind, model: e.model, pos: e.pos_f32() })
    }

    /// SixM v0.2: every live entity, for a joiner's (or restarted session's) backlog. SixM v0.2 (protocol 11):
    /// each vehicle's class state follows its spawn; engines go before their carriages, so a joiner never
    /// hears of a carriage linked to an engine it hasn't seen yet.
    /// SixM: nothing with `scoped_sync`: it hears of what is near once it says where it is (entity_scope.rs).
    fn net_backlog(&self) -> Vec<Event> {
        if self.cfg.scoped_sync {
            return Vec::new();
        }
        let mut out: Vec<Event> = self.net.entities().filter_map(|e| self.spawn_event(e.id)).collect();
        let mut vehicles: Vec<_> = self.net.entities().filter_map(|e| e.vehicle.map(|v| (e.id, e.epoch, v))).collect();
        vehicles.sort_by_key(|(_, _, v)| !v.engine.is_none());
        out.extend(vehicles.into_iter().map(|(net, epoch, v)| vehicle_event(net, epoch, v)));
        out.extend(self.net.entities().flat_map(|e| e.car_events())); // SixM v0.2 (protocol 38)
        out
    }

    /// SixM v0.2: a player who arrived gets what nobody has. SixM: with `scoped_sync` only once it is near.
    fn adopt_orphans(&mut self, id: u8) {
        if !self.cfg.scoped_sync {
            let adopted = self.net.adopt_orphans(id);
            self.net_changes(&adopted);
        }
    }

    /// SixM v0.2 (protocol 11): a script names or changes vehicle `net`'s class state (`CreateVehicleServerSetter`'s
    /// type and the setters). Relayed to everyone, its owner included. False for an unknown or invalid one.
    pub fn set_vehicle_info(&mut self, net: NetId, info: netid::VehicleInfo) -> bool {
        self.net.set_vehicle(0, net, 0, info).is_ok()
    }

    /// SixM v0.2: owner changes and deletions, to everyone. A spawn still waiting in a player's backlog is
    /// brought up to date (or dropped) first, so nobody learns an entity under a stale owner or epoch.
    fn net_changes(&mut self, changes: &[netid::Change]) {
        for c in changes {
            let (netid::Change::Owner { net, .. } | netid::Change::Deleted { net }) = *c;
            for p in self.players.values_mut().filter(|p| p.knows(net)) {
                let mut pending = false;
                match *c {
                    netid::Change::Owner { net, owner, epoch } => {
                        for ev in p.backlog.iter_mut() {
                            if let Event::NetSpawn { net: n, owner: o, epoch: e, .. } = ev {
                                if *n == net {
                                    (*o, *e, pending) = (owner, epoch, true);
                                }
                            }
                        }
                        if !pending {
                            p.conn.send_event(Event::NetOwner { net, owner, epoch });
                        }
                    }
                    netid::Change::Deleted { net } => {
                        p.drop_pending(|n| n == net); // SixM v0.2: its bag goes with it
                        p.unlearns(net);
                        p.conn.send_event(Event::NetDelete { net });
                    }
                }
            }
            // SixM: a new owner needs it, wherever it is.
            if let netid::Change::Owner { net, owner, .. } = *c {
                self.stream_in(owner, net);
            }
            // SixM v0.2: an entity's state bag is removed with its id.
            if let netid::Change::Deleted { net } = *c {
                self.anim_net_deleted(net); // SixM v0.2 (protocol 13): whatever hung on it falls off
                self.state.remove_bag(BagId::Entity(net));
            }
        }
    }

    /// SixM v0.2: state bag events for a joiner's (or restarted session's) backlog, after its NetSpawns.
    fn state_backlog(&self) -> Vec<Event> {
        self.state.replay(!self.cfg.scoped_sync).into_iter().map(|(bag, key, rev, value)| Event::StateSet { bag, key, rev, value: Some(value) }).collect()
    }

    /// SixM v0.2: does `bag` exist in this world now?
    fn bag_exists(&self, bag: BagId) -> bool {
        match bag {
            BagId::Global => true,
            BagId::Player(id) => self.players.contains_key(&id),
            BagId::Entity(net) => self.net.get(net).is_some(),
        }
    }

    /// SixM v0.2: sends an accepted change to everyone in this world.
    fn publish_state(&mut self, bag: BagId, key: &str, rev: u64, value: Option<Value>) {
        let to = |p: &Player| if let BagId::Entity(net) = bag { p.knows(net) } else { true }; // SixM: in scope
        for p in self.players.values_mut().filter(|p| to(p)) {
            p.send_state(Event::StateSet { bag, key: key.to_owned(), rev, value: value.clone() });
        }
    }

    /// SixM v0.2: sets `key` of `bag` in this world at `rev` (a fresh revision when `None`) and tells the world.
    fn apply_state(&mut self, bag: BagId, key: &str, value: Option<Value>, replicated: bool, rev: Option<u64>, source: u8) -> Result<u64, u8> {
        if !self.bag_exists(bag) {
            self.state.stats.refused += 1;
            return Err(state_refuse::UNKNOWN_BAG);
        }
        let rev = rev.unwrap_or_else(|| self.state.next_rev());
        let occupation = match bag {
            BagId::Player(id) => self.players.get(&id).map(|p| p.occupation),
            BagId::Entity(net) => self.net.get(net).map(|entity| entity.identity),
            BagId::Global => None,
        };
        let a = self.state.set_at(bag, key, value, replicated, rev, source, self.bucket_id, occupation)?;
        if let Some(v) = a.send {
            self.publish_state(bag, key, a.rev, v);
        }
        Ok(a.rev)
    }

    /// Puts back a bag that came from another world. The values are the same, so handlers don't hear of them, and what
    /// clients wrote still counts as theirs.
    fn bring_bag(&mut self, bag: BagId, entries: Vec<(String, statebag::Entry)>) {
        let before = self.state.changes.len();
        for (key, e) in entries {
            if self.apply_state(bag, &key, Some(e.value), e.replicated, None, 0).is_ok() {
                self.state.keep_writer(bag, &key, e.by_client);
            }
        }
        self.state.changes.truncate(before);
    }

    /// SixM v0.2: a client's `StateWrite`. Refused unless the bag is the sender's own player bag or the bag of an
    /// entity it owns, and never in strict mode; the sender hears why. An accepted write goes to everyone in the
    /// world, the sender included (that confirms its own copy).
    fn client_state_write(&mut self, id: u8, bag: BagId, key: String, value: Option<Value>, now_us: u64) {
        let bytes = value.as_ref().map_or(key.len(), |v| statebag::cost(&key, v)) as f64;
        let limits = &self.limits;
        let rate_ok = self.players.get_mut(&id).is_some_and(|p| {
            p.state_writes.take(now_us, limits.state_bag.rate, limits.state_bag.burst)
                && p.state_write_bytes.take_n(now_us, limits.state_bag_size.rate, limits.state_bag_size.burst, bytes)
        });
        let allowed = if !rate_ok {
            Err(state_refuse::RATE)
        } else if self.cfg.state_bag_strict {
            Err(state_refuse::READ_ONLY)
        } else {
            match bag {
                BagId::Global => Err(state_refuse::READ_ONLY),
                BagId::Player(p) if p != id => Err(state_refuse::READ_ONLY),
                BagId::Player(_) => Ok(()),
                BagId::Entity(net) => match self.net.get(net) {
                    None => Err(state_refuse::UNKNOWN_BAG),
                    Some(e) if e.owner != id => Err(state_refuse::NOT_OWNER),
                    Some(_) => Ok(()),
                },
            }
        };
        let r = allowed.and_then(|()| {
            let before = self.state.get(bag, &key).map_or(0, |e| e.rev);
            let rev = self.apply_state(bag, &key, value, true, None, id)?;
            Ok((rev == before).then_some(rev))
        });
        let echo = match r {
            // No change: confirm the sender's own copy with what the server holds.
            Ok(Some(rev)) => Some(Event::StateSet { bag, value: self.state.get(bag, &key).filter(|e| e.replicated).map(|e| e.value.clone()), key, rev }),
            Ok(None) => None,
            Err(why) => Some(Event::StateRefused { bag, key, why }),
        };
        if let (Some(ev), Some(p)) = (echo, self.players.get_mut(&id)) {
            p.send_state(ev);
        }
    }

    /// SixM v0.2: the server creates a network entity (for server scripts and tests). It goes to the
    /// nearest player with a known place (else the lowest id, else nobody until someone joins) and stays
    /// in the world when its owner leaves ([`netid::Orphan::Keep`]).
    pub fn create_entity(&mut self, kind: u8, model: u32, pos: [f64; 3], now_us: u64) -> Result<NetId, u8> {
        let net = self.net.create(0, kind, model, pos, netid::Orphan::Keep, now_us)?;
        let owner = if self.cfg.scoped_sync {
            self.nearest_in_scope(pos, 0) // SixM: else nobody's until someone comes near
        } else {
            let d = |p: &Player| p.state.map_or(f64::INFINITY, |(_, s)| combat::dist(s.pos, pos));
            self.players.values().min_by(|a, b| d(a).total_cmp(&d(b)).then(a.id.cmp(&b.id))).map(|p| p.id)
        };
        if let Some(owner) = owner {
            self.net.set_owner(net, owner);
        }
        // Its owner waits for this before it says where the entity is: the spawn names no heading, and a script may
        // turn it (`CreateVehicle`'s heading) before anyone hears.
        self.net.server_move(net, None, None, now_us);
        self.announce_spawn(net, None);
        Ok(net)
    }

    /// SixM v0.2: the server deletes a network entity. False for a stale or unknown id.
    pub fn delete_entity(&mut self, net: NetId, now_us: u64) -> bool {
        let c = self.net.delete(0, net, now_us);
        c.iter().for_each(|c| self.net_changes(&[*c]));
        c.is_some()
    }

    /// SixM v0.2: the server moves a network entity to player `owner` (0 = hold it, nobody writes).
    /// False for a stale id, an unknown player or no change.
    pub fn set_entity_owner(&mut self, net: NetId, owner: u8) -> bool {
        if owner != 0 && !self.players.contains_key(&owner) {
            return false;
        }
        let c = self.net.set_owner(net, owner);
        c.iter().for_each(|c| self.net_changes(&[*c]));
        c.is_some()
    }

    /// SixM v0.2: the answer to a Hello from another protocol version, stamped with that version so the
    /// sender can read it (`revived_net::Socket::mismatched`). Logged like any refusal.
    pub fn refuse_mismatched(&mut self, from: SocketAddr, proto: u16, version: [u16; 3]) -> Option<Vec<u8>> {
        let text = format!(
            "this server speaks SixM protocol {PROTO} ({}.{}.{}), your build speaks protocol {proto} ({}.{}.{}): use the same release as the server",
            self.version[0], self.version[1], self.version[2], version[0], version[1], version[2]
        );
        let (p, _) = self.refuse(from, RefuseReason::WrongVersion, text);
        p.encode_as(proto).ok()
    }

    #[allow(clippy::too_many_arguments)]
    fn hello(
        &mut self,
        from: SocketAddr,
        name: &str,
        hash: &[u8; 32],
        version: [u16; 3],
        exe: &[u8; 32],
        channel: ChannelId,
        now_us: u64,
        out: &mut Vec<(Packet, SocketAddr)>,
        _reserved: &[u8], // SixM: occupied slots in other worlds (used once the proof is in)
    ) {
        // Checks that need no password first, so a wrong build hears why straight away.
        // 0.0.33 added the Outfit event: older clients can't read it, so they're told to update.
        if version[0] == 0 && version[1] == 0 && version[2] < MIN_PATCH_0_0 && self.version == [0, 0, self.version[2]] && self.version[2] >= MIN_PATCH_0_0 {
            let text = format!(
                "this server needs SixM (or ReVIvedMP) 0.0.{MIN_PATCH_0_0} or newer, you have {}.{}.{}: please update", // SixM: name
                version[0], version[1], version[2]
            );
            out.push(self.refuse(from, RefuseReason::WrongVersion, text));
            return;
        }
        if version[0] != self.version[0] || version[1] != self.version[1] {
            let text = format!(
                "server runs SixM/ReVIvedMP {}.{}.x, you have {}.{}.{}", // SixM: name
                self.version[0], self.version[1], version[0], version[1], version[2]
            );
            out.push(self.refuse(from, RefuseReason::WrongVersion, text));
            return;
        }
        if let Some(want) = self.cfg.exe_sha256 {
            if *exe != want {
                let text = "the program your game runs on (vodka.exe or larp.exe) differs from the one this server asks for (SHA-256)".to_string();
                out.push(self.refuse(from, RefuseReason::WrongBuild, text));
                return;
            }
        }
        let mut joined_salt = [0u8; 16];
        if !self.cfg.password.is_empty() {
            let pending = self.pending.iter().find(|(a, c, _)| *a == from && *c == channel).map(|(_, _, s)| *s);
            let salt = pending.or_else(|| self.by_addr.get(&from).map(|id| &self.players[id]).filter(|p| p.conn.channel == channel).map(|p| p.salt));
            let no_hash = *hash == [0; 32];
            match salt {
                // SixM v0.3: the salt stays pending until the identity proof is in, so a Hello resent because the
                // AuthChallenge was lost still matches it (`admit` forgets it).
                Some(salt) if password_hash(&self.cfg.password, &salt, &channel) == *hash => {
                    joined_salt = salt;
                }
                // No hash yet and a Challenge is out (it was lost): send the same one again.
                Some(salt) if no_hash && pending.is_some() => {
                    out.push((raw(Message::Challenge { salt }), from));
                    return;
                }
                Some(_) if !no_hash => {
                    self.pending.retain(|(a, c, _)| *a != from || *c != channel);
                    out.push(self.refuse(from, RefuseReason::Password, "wrong password".into()));
                    return;
                }
                // A new address, or a restarted client at a joined one: new Challenge.
                _ => {
                    let mut salt = [0u8; 16];
                    salt[..8].copy_from_slice(&random_u64().to_le_bytes());
                    salt[8..].copy_from_slice(&random_u64().to_le_bytes());
                    if self.pending.len() >= MAX_PENDING {
                        self.pending.remove(0);
                    }
                    self.pending.push((from, channel, salt));
                    out.push((raw(Message::Challenge { salt }), from));
                    return;
                }
            }
        }

        // SixM v0.3: the player proves its key before the join goes any further; room, name and identity are
        // checked once the proof is in (`auth_proof`).
        self.challenge(from, name, version, joined_salt, channel, now_us, out);
    }

    /// SixM v0.3: an AuthChallenge for a Hello that passed the version, build and password checks. A resent Hello
    /// (the challenge was lost) gets the same nonce again, so a proof already on its way still counts.
    #[allow(clippy::too_many_arguments)]
    fn challenge(&mut self, from: SocketAddr, name: &str, version: [u16; 3], salt: [u8; 16], channel: ChannelId, now_us: u64, out: &mut Vec<(Packet, SocketAddr)>) {
        self.auth_pending.retain(|a| now_us.saturating_sub(a.issued_us) < AUTH_CHALLENGE_TTL_US);
        let same = |a: &PendingAuth| a.addr == from && a.name == name && a.version == version && a.salt == salt && a.channel == channel;
        if let Some(a) = self.auth_pending.iter().find(|a| same(a)) {
            out.push((raw(Message::AuthChallenge { scope: self.scope, nonce: a.nonce }), from));
            return;
        }
        self.auth_pending.retain(|a| a.addr != from || a.channel != channel);
        let Ok(nonce) = revived_net::identity::random_bytes::<32>() else {
            out.push(self.refuse(from, RefuseReason::Identity, "the server can't make an identity challenge right now".into()));
            return;
        };
        if self.auth_pending.len() >= MAX_PENDING {
            self.auth_pending.remove(0);
        }
        self.auth_pending.push(PendingAuth { addr: from, nonce, name: name.to_string(), version, salt, issued_us: now_us, channel });
        out.push((raw(Message::AuthChallenge { scope: self.scope, nonce }), from));
    }

    /// SixM v0.3: a player's answer to its AuthChallenge. Only the newest challenge of that address counts, once,
    /// for [`AUTH_CHALLENGE_TTL_US`]; a proof nobody asked this address for (a replay, a stray) is ignored.
    #[allow(clippy::too_many_arguments)]
    fn auth_proof(
        &mut self,
        from: SocketAddr,
        nonce: &[u8; 32],
        key: &[u8; 32],
        signature: &[u8; 64],
        game_host: &HostInfo,
        channel: ChannelId,
        now_us: u64,
        out: &mut Vec<(Packet, SocketAddr)>,
        reserved: &[u8],
    ) {
        // Our Welcome was lost: the player at this address resends the proof that let it in.
        if let Some(&id) = self.by_addr.get(&from) {
            let pl = self.players.get_mut(&id).unwrap();
            if pl.auth_nonce == *nonce && pl.key == *key && pl.conn.channel == channel {
                if !pl.conn.heard_from_peer() {
                    pl.last_heard_us = now_us;
                    out.push(self.welcome(id, now_us));
                }
                return;
            }
        }
        // SixM v0.3 (protocol 8): a player waiting on deferrals or the queue resends its proof: it is still there.
        if self.connecting_proof(from, nonce, key, &channel, now_us, out) {
            return;
        }
        // The answer to this proof was a Refuse that got lost: say it again.
        self.auth_refused.retain(|r| now_us.saturating_sub(r.3) < AUTH_CHALLENGE_TTL_US);
        if let Some(r) = self.auth_refused.iter().find(|r| r.0 == from && r.1 == *nonce) {
            out.push((r.2.clone(), from));
            return;
        }
        let Some(i) = self.auth_pending.iter().position(|a| a.addr == from && a.channel == channel) else { return };
        if self.auth_pending[i].nonce != *nonce {
            // An older challenge's answer (reordered, or a replay): ask again with the current one.
            out.push((raw(Message::AuthChallenge { scope: self.scope, nonce: self.auth_pending[i].nonce }), from));
            return;
        }
        if self.old_self_leaving(self.auth_pending[i].issued_us, from, key, now_us) {
            return;
        }
        let a = self.auth_pending.remove(i);
        let first = out.len();
        self.check_proof(a, from, nonce, key, signature, game_host, now_us, out, reserved);
        if let Some((p, _)) = out[first..].iter().find(|(p, to)| *to == from && matches!(p.msg, Message::Refuse { .. })) {
            if self.auth_refused.len() >= MAX_PENDING {
                self.auth_refused.pop_front();
            }
            self.auth_refused.push_back((from, *nonce, p.clone(), now_us));
        }
    }

    /// SixM: whether this world heard the same player's old self so lately that it may still be on its way out: after the
    /// server hung, the old self's last packets are read just before the player's return. The join then waits, unanswered
    /// (its game says the proof again), until the old self is silent or clearly playing. The key isn't proven yet.
    pub(crate) fn old_self_leaving(&self, issued_us: u64, from: SocketAddr, key: &[u8; 32], now_us: u64) -> bool {
        !self.admissions_paused // refused either way
            && now_us.saturating_sub(issued_us) < 2 * TAKEOVER_SILENT_US
            && self.players.values().any(|p| p.key == *key && p.addr != from && now_us.saturating_sub(p.last_heard_us) < TAKEOVER_SILENT_US)
    }

    #[allow(clippy::too_many_arguments)]
    fn check_proof(
        &mut self,
        a: PendingAuth,
        from: SocketAddr,
        nonce: &[u8; 32],
        key: &[u8; 32],
        signature: &[u8; 64],
        game_host: &HostInfo,
        now_us: u64,
        out: &mut Vec<(Packet, SocketAddr)>,
        reserved: &[u8],
    ) {
        if now_us.saturating_sub(a.issued_us) >= AUTH_CHALLENGE_TTL_US {
            out.push(self.refuse(from, RefuseReason::Identity, "the identity challenge expired: join again".into()));
            return;
        }
        if !verify_join(key, signature, &self.scope, nonce, &a.channel) {
            out.push(self.refuse(from, RefuseReason::Identity, "identity check failed".into()));
            return;
        }
        self.admit(from, &a.name, a.version, a.salt, *key, *nonce, a.channel, game_host, now_us, out, reserved);
    }

    /// The rest of a join, once the player's key is proven: address, identity, room and name.
    #[allow(clippy::too_many_arguments)]
    fn admit(
        &mut self,
        from: SocketAddr,
        name: &str,
        version: [u16; 3],
        joined_salt: [u8; 16],
        key: [u8; 32],
        auth_nonce: [u8; 32],
        channel: ChannelId,
        game_host: &HostInfo,
        now_us: u64,
        out: &mut Vec<(Packet, SocketAddr)>,
        reserved: &[u8],
    ) {
        self.pending.retain(|(a, c, _)| *a != from || *c != channel);
        let name = clean_name(name);
        // SixM (protocol 27): whoever can use a player's address (a relay, someone on the way) can't push the player out
        // by joining from it. One who has gone quiet makes room, as a router gives the port to someone else.
        let live = |k: &[u8; 32], heard_us: u64| *k != key && now_us.saturating_sub(heard_us) < TAKEOVER_SILENT_US;
        let playing = self.by_addr.get(&from).map(|id| &self.players[id]).is_some_and(|p| live(&p.key, p.last_heard_us));
        if playing || self.connecting.iter().any(|p| p.addr == from && live(&p.key, p.last_heard_us)) {
            out.push(self.refuse(from, RefuseReason::Identity, "another player is using this address: try again in a moment".into()));
            return;
        }
        // SixM v0.5: bans and the allowlist, by the identifiers this join would have.
        // `license:` is the same key under the type FiveM scripts look players up by; it is not a Rockstar licence.
        let sixm = sixm_identifier(&self.scope, &key);
        let license = sixm.replacen("sixm:", "license:", 1);
        let identifiers = vec![sixm, format!("ip:{}", from.ip()), license];
        let verdict = self.access.lock().map(|mut a| a.check_join(&identifiers, &name).map_err(|t| (RefuseReason::Identity, t)).and_then(|()| a.hosts.check(game_host).map_err(|t| (RefuseReason::WrongBuild, t)))).unwrap_or_else(|_| Err((RefuseReason::Identity, "the server's ban list is unavailable".into())));
        if let Err((reason, text)) = verdict {
            if let Some(&id) = self.by_addr.get(&from) {
                self.remove(id, "refused at rejoin", now_us);
            }
            out.push(self.refuse(from, reason, text));
            return;
        }
        // Only the already supported same live address + proven key + matching
        // name refresh may bypass the pause. In particular, don't remove the live
        // slot for another address/name before making this decision.
        let live = self.by_addr.get(&from).copied();
        let live_refresh = live.is_some_and(|id| {
            let p = &self.players[&id];
            p.key == key && (p.name == name || name.is_empty())
        });
        if self.admissions_paused && !live_refresh {
            out.push(self.refuse(from, RefuseReason::Rejected, "Server maintenance: new joins are paused. Try again later.".into()));
            return;
        }
        // Hello from an address already in. If we've heard nothing from it since Welcome, the
        // Welcome was lost: send it again on the same connection. Otherwise the client restarted
        // (or a late copy of its Hello arrived): start a new session, so both ends begin fresh.
        if let Some(id) = live {
            // SixM v0.3: only the same identity picks its session up again.
            // SixM v0.5: a restarted game may have other mods, so with a mod policy it joins afresh.
            // Another game host (protocol 29) joins afresh too, so everyone sees what it runs on now.
            let recheck = self.players[&id].game_host != *game_host || self.cfg.mods.active() && self.players[&id].conn.heard_from_peer();
            if live_refresh && !recheck {
                if self.players[&id].conn.heard_from_peer() {
                    // SixM v0.2: a restarted game no longer has the entities it owned: they go to the others
                    // as if it had left (it gets them back through its backlog, owned by whoever has them).
                    let places: Vec<(u8, Option<[f64; 3]>)> =
                        self.players.values().filter(|p| p.id != id).map(|p| (p.id, p.state.map(|(_, s)| s.pos))).collect();
                    self.release_unwatched(id); // SixM
                    let changes = self.net.player_left(id, &places, now_us);
                    self.net_changes(&changes);
                    self.stance_restarted(id); // SixM v0.2 (protocol 24)
                    self.anim_player_left(id); // SixM v0.2 (protocol 13): a restarted game has no props or tasks
                    let session = self.new_session();
                    let mut conn = Connection::new(session);
                    conn.set_bulk_rate(u32::from(self.cfg.download_rate) * 1024); // SixM v0.4
                    let roster = self.roster_for(id);
                    send_roster_rest(&mut conn, &roster); // SixM v0.3 (protocol 22): first on the session
                    let mut backlog = self.queue_outfits(&mut conn, id);
                    convar_sync::announce(&self.client_convars, &mut conn); // SixM v0.4 (protocol 28): before the scripts that read them
                    self.client_files.announce(&mut conn); // SixM v0.4: the new session runs client scripts afresh
                    // B124: a restarted game is a fresh world: its broken and looted objects again.
                    self.prepend_objects(&mut backlog);
                    self.prepend_map(&mut backlog); // SixM v0.2 (protocol 12): and this bucket's map state first
                    backlog.extend(self.net_backlog()); // SixM v0.2
                    backlog.extend(self.state_backlog()); // SixM v0.2: bounded state replay
                    backlog.extend(self.anim_backlog(now_us)); // SixM v0.2 (protocol 13): what still plays and hangs
                    backlog.extend(self.pickup_backlog()); // SixM v0.2 (protocol 26)
                    let pl = self.players.get_mut(&id).unwrap();
                    pl.conn = conn;
                    pl.position_epoch = next_position_epoch();
                    pl.position_receipts = 0;
                    pl.roster = roster;
                    pl.backlog = backlog;
                    pl.pvp_known.clear();
                    pl.scope = Default::default(); // SixM: new receiver has no prior samples
                    pl.forget_entities();
                    pl.refresh = (0, 0);
                    // SixM v0.2 (protocol 7): the new session's game starts its health revisions over; give it ours.
                    pl.fighter.rev = 0;
                    pl.orders.restart(); // SixM v0.4 (protocol 31)
                    pl.dress.restart(); // SixM v0.4 (protocol 35)
                    pl.delivery.reset();
                    pl.latent_out.clear();
                    pl.settling = Settling::Sending(pl.backlog.len());
                    pl.bulk_broken = 0;
                    self.script_session_reset(id); // SixM v0.4: a half-sent script event died with the old session
                    self.adopt_orphans(id);
                    self.ask_for_warps(id, now_us); // SixM: scoped entities
                    self.health_roster(id);
                    self.effects_restarted(id); // SixM v0.2 (protocol 18)
                    self.back_restarted(id); // SixM v0.2 (protocol 25): its game says again what it carries
                    self.players.get_mut(&id).unwrap().flying = None;
                }
                let pl = self.players.get_mut(&id).unwrap();
                pl.salt = joined_salt;
                pl.conn.channel = channel; // SixM (protocol 27)
                pl.auth_nonce = auth_nonce;
                pl.last_heard_us = now_us;
                out.push(self.welcome(id, now_us));
                return;
            }
            let why = if live_refresh { "restarted (checked again)" } else if self.players[&id].key == key { "rejoined under a new name" } else { "rejoined as another identity" };
            self.remove(id, why, now_us);
        }
        // B106: a client that crashed (larp killed, no Bye) and restarted comes back from a new port while its old
        // self is still waiting out PLAYER_TIMEOUT_US. SixM v0.3: the same identity (proven key; before v0.3 the
        // same name from the same IP), its old self silent for TAKEOVER_SILENT_US: that's the same player, so it
        // replaces the old one instead of hearing NameTaken (or Full) for up to 10 s. A live one keeps playing and
        // the newcomer is refused: one identity plays once.
        if let Some(old) = self.players.values().find(|p| p.key == key) {
            if now_us.saturating_sub(old.last_heard_us) < TAKEOVER_SILENT_US {
                out.push(self.refuse(from, RefuseReason::Identity, "this identity is already playing on this server".into()));
                return;
            }
            let id = old.id;
            self.remove(id, "restarted (same identity)", now_us);
        }
        let _ = reserved; // SixM v0.3: room is checked when the join leaves the queue (`join_now`)
        // An empty name becomes `player<id>` in `join_now`.
        if !name.is_empty() && (self.players.values().any(|p| p.name.eq_ignore_ascii_case(&name)) || self.connecting.iter().any(|p| p.key != key && p.name.eq_ignore_ascii_case(&name))) {
            out.push(self.refuse(from, RefuseReason::NameTaken, format!("the name {name:?} is taken")));
            return;
        }
        // SixM v0.3 (protocol 8): scripts' deferrals, then the queue; `join_now` finishes it.
        self.start_connecting(from, name, version, joined_salt, key, auth_nonce, channel, identifiers, game_host.clone(), now_us, out);
    }

    /// SixM v0.3: the end of a join, once deferrals passed and the queue let it in: room, id, name, Welcome.
    fn join_now(&mut self, p: connecting::Pending, now_us: u64, out: &mut Vec<(Packet, SocketAddr)>, reserved: &[u8]) {
        let connecting::Pending { temp, addr: from, name, version, salt: joined_salt, key, nonce: auth_nonce, channel, identifiers, warning, game_host, .. } = p;
        if self.players.len() + reserved.len() >= self.cfg.max_players as usize { // SixM: global cap
            let text = format!("server is full ({} players)", self.cfg.max_players);
            out.push(self.refuse_pending((from, auth_nonce, channel), RefuseReason::Full, text, now_us));
            self.log.push(LogLine::ConnectEnded { temp, why: "server full".into() });
            return;
        }
        if self.by_addr.contains_key(&from) || self.players.values().any(|p| p.key == key) {
            out.push(self.refuse_pending((from, auth_nonce, channel), RefuseReason::Identity, "this identity is already playing on this server".into(), now_us));
            self.log.push(LogLine::ConnectEnded { temp, why: "already playing".into() });
            return;
        }
        // SixM: keep player ids unique across buckets, including for the recorder.
        let Some(id) = (1..=u8::MAX).find(|i| !self.players.contains_key(i) && !reserved.contains(i)) else { return };
        let name = if name.is_empty() { format!("player{id}") } else { name };
        if self.players.values().any(|p| p.name.eq_ignore_ascii_case(&name)) {
            out.push(self.refuse_pending((from, auth_nonce, channel), RefuseReason::NameTaken, format!("the name {name:?} is taken"), now_us));
            self.log.push(LogLine::ConnectEnded { temp, why: "name taken".into() });
            return;
        }
        // SixM v0.3: FiveM's identifier forms (made above); `ip:` stays on the server.
        let session = self.new_session();
        let mut conn = Connection::new(session);
        conn.channel = channel; // SixM (protocol 27)
        conn.set_bulk_rate(u32::from(self.cfg.download_rate) * 1024); // SixM v0.4
        let roster = self.roster_for(id);
        send_roster_rest(&mut conn, &roster); // SixM v0.3 (protocol 22): first on the session
        // What a new player should know, reliably: motd, clock, weather.
        if !self.cfg.motd.is_empty() {
            conn.send_event(Event::Chat { id: 0, text: self.cfg.motd.clone() });
        }
        if let Some(text) = warning {
            conn.send_event(Event::Chat { id: 0, text }); // SixM v0.5: mods the server advises against
        }
        conn.send_event(Event::Clock { minutes: self.clock_minutes(now_us) });
        if self.cfg.weather != 0 {
            conn.send_event(Event::Weather { hash: self.cfg.weather, blend: 1.0 });
        }
        if let Some((prev, next, blend)) = self.weather_now {
            conn.send_event(Event::WorldWeather { prev, next, blend });
        }
        // A118: known to ambient sync from now on (it follows the first host until its first State says where
        // it is); queue_outfits tells it.
        if self.cfg.ambient {
            for (p, source) in self.ambient.join(id) {
                self.log.push(LogLine::AmbientSource { id: p, source });
            }
        }
        let mut backlog = self.queue_outfits(&mut conn, id);
        convar_sync::announce(&self.client_convars, &mut conn); // SixM v0.4 (protocol 28): before the scripts that read them
        self.client_files.announce(&mut conn); // SixM v0.4 (protocol 6): resources with client scripts
        self.prepend_objects(&mut backlog);
        self.prepend_map(&mut backlog); // SixM v0.2 (protocol 12): the bucket's IPLs, entity sets and doors first
        // SixM v0.2: the world's network entities, then the server's unowned ones become this player's.
        backlog.extend(self.net_backlog());
        backlog.extend(self.state_backlog()); // SixM v0.2: bounded state replay after the entities
        backlog.extend(self.anim_backlog(now_us)); // SixM v0.2 (protocol 13): animations and attachments
        backlog.extend(self.pickup_backlog()); // SixM v0.2 (protocol 26)
        self.broadcast(Event::Join { id, name: name.clone() }, None);
        self.players.insert(id, Player { occupation: NEXT_OCCUPATION.fetch_add(1, Ordering::Relaxed), position_epoch: next_position_epoch(), position_receipts: 0, scope: Default::default(), movement: Default::default(), ambient_budget: Default::default(), entities: self.cfg.scoped_sync.then(Default::default), around: Default::default(), refresh: (0, 0), // SixM: fresh scope
            id, name: name.clone(), addr: from, conn, salt: joined_salt, last_heard_us: now_us, state: None, shots: combat::Bucket::new(combat::SHOT_BURST), hits: combat::Bucket::new(combat::HIT_BURST), outfit: None, roster, settling: Settling::Sending(backlog.len()), backlog, ambient_combat: combat::Bucket::new(combat::AMBIENT_COMBAT_BURST), wanted: combat::Bucket::new(combat::WANTED_BURST), wanted_level: 0, wanted_forced: None, objects: combat::Bucket::new(combat::OBJECT_BURST), version, game_host: game_host.clone(), pvp_known: BTreeMap::new(), state_writes: combat::Bucket::new(statebag::WRITE_BURST), state_write_bytes: combat::Bucket::new(statebag::WRITE_BYTE_BURST), command_budget: combat::Bucket::new(limiters::COMMAND_BURST), quit_reason: None, script_in: Default::default(), delivery: Default::default(), latent_out: revived_net::latent::LatentSender::new(), latent_turn: false, bulk_broken: 0,
            key, auth_nonce, identifiers: identifiers.clone(), placed: false, chat_muted: false,
            fighter: Default::default(), loadouts: combat::Bucket::new(weapons::LOADOUT_BURST), projectiles: combat::Bucket::new(weapons::PROJECTILE_BURST), explosions: combat::Bucket::new(weapons::EXPLOSION_BURST), fires: combat::Bucket::new(effects::FIRE_BURST), ptfx: combat::Bucket::new(effects::PTFX_BURST), voice: Default::default(), watch: Default::default(), anims_carry: Vec::new(), stance: Default::default(), sounds: combat::Bucket::new(sound::SOUND_BURST), carried: Vec::new(), confiscated: Vec::new(), back: Vec::new(), loadout_reported: false, backs: combat::Bucket::new(carry::BACK_BURST), flying: None, controls: None, took_off_us: None, orders: Default::default(), cars: Default::default(), dress: Default::default() });
        self.by_addr.insert(from, id);
        if let Some(p) = self.players.get(&id) {
            self.voice_channels.lock().unwrap_or_else(|e| e.into_inner()).joined(id, p.occupation); // SixM v0.3
        }
        self.health_roster(id); // SixM v0.2 (protocol 7)
        self.effects_roster(id); // SixM v0.2 (protocol 18): fires burning, looped effects playing
        self.wanted_joiner(id); // SixM v0.2 (protocol 17): the bucket's wanted rules, who is wanted here
        self.adopt_orphans(id);
        self.pvp.join(&name, now_us);
        self.log.push(LogLine::Joined { id, name, addr: from, identifiers, temp: Some(temp), game_host });
        out.push(self.welcome(id, now_us));
    }

    /// B102: the outfits everyone else has sent so far, queued (reliable) on a new or restarted
    /// session of player `id`, so they don't wait for the next 10 s resend. B111: then the ambient host
    /// (restarted sessions too) and, if `id` isn't it, the host's ped outfits for peds still held.
    /// B121: returns the host's outfits and looks as the player's backlog instead of queuing them.
    fn queue_outfits(&self, conn: &mut Connection, id: u8) -> VecDeque<Event> {
        let mut backlog = VecDeque::new();
        // SixM v0.2 (protocol 4): this world streams players explicitly; its radii and distant interval.
        if self.cfg.scoped_sync {
            conn.send_event(self.cfg.streaming.policy());
        }
        for p in self.players.values().filter(|p| p.id != id) {
            if let Some(items) = p.wears() {
                conn.send_event(Event::Outfit { id: p.id, items: items.clone() });
            }
            if let Some(ev) = p.back_event() {
                conn.send_event(ev); // SixM v0.2 (protocol 25)
            }
            for ev in p.stance.roster(p.id) {
                conn.send_event(ev); // SixM v0.2 (protocol 24)
            }
            backlog.extend(p.own_car_events()); // SixM v0.2 (protocol 38)
        }
        let host = self.ambient.source_of(id);
        if !self.population {
            // SixM v0.2: SetRoutingBucketPopulationEnabled(false): this player's game makes no NPCs or traffic.
            conn.send_event(Event::AmbientHost { id: revived_net::proto::AMBIENT_POPULATION_OFF });
        } else if host != 0 {
            conn.send_event(Event::AmbientHost { id: host });
            if host != id && !self.cfg.scoped_sync { // SixM: wait for visible entities
                for (key, items) in self.ambient.outfits_for_joiner(host) {
                    backlog.push_back(Event::AmbientOutfit { key, items });
                }
                for (key, items) in self.ambient.looks_for_joiner(host) {
                    backlog.push_back(Event::VehicleLook { id: 0, key, items });
                }
            }
        }
        backlog
    }

    /// A123/B124: what was broken or looted before a player came (the newest [`JOIN_OBJECTS`], oldest first),
    /// ahead of its backlog. Sent through the paced backlog, not straight into the connection: WorldObject is
    /// an urgent event (it jumps queued bulk), so 300 of them queued at once would hold up every other player's
    /// outfit, chat, shot and hit to this player until they drained.
    fn prepend_objects(&self, backlog: &mut VecDeque<Event>) {
        let mut newest: Vec<_> = self.objects.iter().collect();
        newest.sort_by_key(|(_, v)| std::cmp::Reverse(v.2));
        for ((model, _), (pos, state, _)) in newest.into_iter().take(JOIN_OBJECTS) {
            backlog.push_front(Event::WorldObject { id: 0, model: *model, pos: *pos, state: *state });
        }
    }

    /// A118: tell each player in `changed` (player, its new ambient source) who it gets the world from now
    /// (its own id: it hosts its area), with that host's ped outfits when it starts following one.
    /// SixM v0.2: ambient sync runs in this world: on in the configuration and the bucket's population on.
    fn ambient_live(&self) -> bool {
        self.cfg.ambient && self.population
    }

    fn tell_sources(&mut self, changed: &[(u8, u8)]) {
        // SixM v0.2: with the bucket's population off every player was told so; sources change in the books only.
        if !self.population {
            return;
        }
        for (id, source) in changed {
            let following = !self.cfg.scoped_sync && *source != 0 && source != id; // SixM: as on join
            let outfits = if following { self.ambient.outfits_for_joiner(*source) } else { Vec::new() };
            let looks = if following { self.ambient.looks_for_joiner(*source) } else { Vec::new() };
            if let Some(p) = self.players.get_mut(id) {
                p.conn.send_event(Event::AmbientHost { id: *source });
                p.scope.clear_appearances(); // SixM: keys belong to the previous source
                // B121: a new source makes the old one's keys meaningless, pending ones too.
                p.backlog.retain(|e| !names_ambient(e));
                p.backlog.extend(outfits.into_iter().map(|(key, items)| Event::AmbientOutfit { key, items }));
                p.backlog.extend(looks.into_iter().map(|(key, items)| Event::VehicleLook { id: 0, key, items }));
            }
            self.log.push(LogLine::AmbientSource { id: *id, source: *source });
        }
    }

    fn new_session(&self) -> u32 {
        loop {
            let s = random_u64() as u32;
            if s != 0 && self.players.values().all(|p| p.conn.session != s) {
                return s;
            }
        }
    }

    fn roster_for(&self, id: u8) -> Vec<(u8, String)> {
        self.players.values().filter(|p| p.id != id).map(|p| (p.id, p.name.clone())).collect()
    }

    fn welcome(&mut self, id: u8, now_us: u64) -> (Packet, SocketAddr) {
        let max_players = self.cfg.max_players;
        let pl = self.players.get_mut(&id).unwrap();
        // SixM v0.3 (protocol 22): the players that fit; `send_roster_rest` queued the others when the session began.
        let fit = welcome_fit(&pl.roster);
        let players = pl.roster[..fit].to_vec();
        let more = (pl.roster.len() - fit) as u8;
        let p = pl.conn.build(Message::Welcome { player_id: id, tick_rate: TICK_RATE, server_time_us: now_us, players, max_players, more });
        (p, pl.addr)
    }

    /// Queues a reliable event for every player but `except`.
    fn pos(&self, id: u8) -> Option<[f64; 3]> {
        self.players.get(&id)?.state.map(|(_, s)| s.pos)
    }

    /// B98: relay a shot to the players in range (see `combat`).
    fn shot(&mut self, id: u8, origin: [f64; 3], dir: [f32; 3], weapon: u32, now_us: u64) {
        use combat::*;
        let near_shooter = self.pos(id).is_none_or(|p| dist(p, origin) <= SHOT_ORIGIN_SLACK_M);
        let ok = shot_ok(origin, dir)
            && near_shooter
            && self.players.get_mut(&id).is_some_and(|p| p.shots.take(now_us, SHOT_RATE, SHOT_BURST));
        if !ok {
            self.combat.shots_dropped += 1;
            return;
        }
        self.watch_weapon(id, weapon, "fired", now_us); // SixM v0.8
        // SixM v0.2 (protocol 7): the dead don't shoot, and only with a weapon they hold.
        let Some(p) = self.players.get_mut(&id) else { return };
        if !p.fighter.alive() || !p.fighter.fire(weapon) {
            if p.fighter.alive() {
                self.weapons.shots_unowned += 1;
            }
            self.combat.shots_dropped += 1;
            return;
        }
        self.combat.shots_relayed += 1;
        let ev = Event::Shot { id, origin, dir, weapon };
        for p in self.players.values_mut().filter(|p| p.id != id) {
            let far = p.state.map_or(0.0, |(_, s)| dist(s.pos, origin));
            if far <= SHOT_RANGE_M {
                let behind = p.conn.unacked_events();
                if behind >= 2 * SHOT_BEHIND || behind >= SHOT_BEHIND && far > SHOT_NEAR_M {
                    self.combat.shots_shed += 1;
                } else {
                    p.conn.send_event(ev.clone());
                }
            }
        }
    }

    /// B98: deliver a shooter-reported hit to its target only (see `combat`).
    /// SixM v0.2 (protocol 7): a hit that passes these checks waits for `weaponDamageEvent` handlers when scripts
    /// run (`script_gate`), then the server applies it ([`Server::apply_damage`] in weapons.rs).
    fn hit(&mut self, id: u8, ev: weapons::GameEvent, now_us: u64) {
        use combat::*;
        let weapons::GameEvent::Damage { target, .. } = ev else { return };
        let in_range = match (self.pos(id), self.pos(target)) {
            (Some(a), Some(b)) => dist(a, b) <= HIT_RANGE_M,
            _ => true,
        };
        let ok = target != id
            && self.players.contains_key(&target)
            && in_range
            && self.players.get_mut(&id).is_some_and(|p| p.hits.take(now_us, HIT_RATE, HIT_BURST));
        if !ok {
            self.combat.hits_dropped += 1;
            return;
        }
        // SixM v0.2: nobody hurts the dead, and the dead hurt nobody.
        if !self.players[&id].fighter.alive() || !self.players[&target].fighter.alive() {
            self.weapons.hits_on_dead += 1;
            self.combat.hits_dropped += 1;
            return;
        }
        // B129: both players must be PvP-active (rule, passive mode, teams).
        let (shooter, victim) = (self.players[&id].name.clone(), self.players[&target].name.clone());
        if self.pvp.may_damage(&shooter, &victim, now_us).is_err() {
            self.combat.hits_dropped += 1;
            return;
        }
        self.gate(ev, now_us);
    }

    /// A137: every player's PvP state, to each player (0.0.79+) that doesn't have it yet or has an older one.
    fn send_pvp_states(&mut self, now_us: u64) {
        let names: Vec<(u8, String)> = self.players.values().map(|p| (p.id, p.name.clone())).collect();
        let states: Vec<(u8, (u8, u8))> = names.iter().map(|(id, name)| (*id, self.pvp.flags(name, now_us))).collect();
        let mut here = [false; 256];
        states.iter().for_each(|(id, _)| here[usize::from(*id)] = true);
        for p in self.players.values_mut().filter(|p| p.version >= PVP_STATE_SINCE) {
            p.pvp_known.retain(|id, _| here[usize::from(*id)]);
            for &(id, st) in &states {
                if p.pvp_known.get(&id) != Some(&st) {
                    p.pvp_known.insert(id, st);
                    p.conn.send_event(Event::PvpState { id, flags: st.0, team: st.1 });
                }
            }
        }
    }

    /// What a PvP command of player `id` says to them and to the others.
    fn pvp_answer(&mut self, id: u8, r: pvp::Reply) {
        if let Some(p) = self.players.get_mut(&id) {
            p.conn.send_event(Event::Chat { id: 0, text: r.to_sender });
        }
        if let Some(o) = r.to_others {
            self.broadcast(Event::Chat { id: 0, text: o }, Some(id));
        }
    }

    fn broadcast(&mut self, ev: Event, except: Option<u8>) {
        for p in self.players.values_mut().filter(|p| Some(p.id) != except) {
            p.conn.send_event(ev.clone());
        }
    }

    fn remove(&mut self, id: u8, why: &str, now_us: u64) -> bool {
        // SixM v0.2 (protocol 15): its sounds end for everyone; it heard its last.
        if self.players.contains_key(&id) {
            self.sounds_player_leaves(id, false);
        }
        self.leaves_scopes(id); // SixM: before the leave itself
        if let Some(p) = self.players.remove(&id) {
            self.by_addr.remove(&p.addr);
            // SixM: a reused slot must send immediately, even at a distance.
            for other in self.players.values_mut() {
                other.scope.forget(id);
            }
            self.pvp.leave(&p.name, now_us);
            self.log.push(LogLine::Left { id, name: p.name, why: why.to_string() });
            // SixM v0.3 (protocol 9): its voice ends everywhere, and it leaves every server channel.
            self.broadcast(Event::VoiceEnd { id, gen: p.voice.gen.wrapping_add(1) }, None);
            self.voice_stats.ends += self.players.len() as u64;
            self.voice_channels.lock().unwrap_or_else(|e| e.into_inner()).forget(id);
            self.effects_left(id, None); // SixM v0.2 (protocol 18): its fires go out, its looped effects stop
            self.broadcast(Event::Leave { id }, None);
            // SixM v0.2: the player's bag goes with them (receivers drop it on Leave).
            self.state.remove_bag(BagId::Player(id));
            for other in self.players.values_mut() {
                other.backlog.retain(|ev| !matches!(ev, Event::StateSet { bag: BagId::Player(p), .. } if *p == id) && !anims::about(ev, |e| e.player() == Some(id)));
            }
            let changed = self.ambient.remove(id);
            self.tell_sources(&changed);
            self.anim_player_left(id); // SixM v0.2 (protocol 13): its props and what hung on it
            // SixM v0.2: its entities migrate to the nearest player or are cleaned up.
            let places: Vec<(u8, Option<[f64; 3]>)> = self.players.values().map(|p| (p.id, p.state.map(|(_, s)| s.pos))).collect();
            self.release_unwatched(id); // SixM
            let changes = self.net.player_left(id, &places, now_us);
            self.net_changes(&changes);
            true
        } else {
            false
        }
    }

    /// Totals for accepted clean Bye and inactivity removals, including routed worlds.
    pub fn departure_counts(&self) -> (u64, u64) {
        self.buckets.values().fold(self.departures, |(bye, idle), world| {
            let (more_bye, more_idle) = world.departure_counts();
            (bye.saturating_add(more_bye), idle.saturating_add(more_idle))
        })
    }

    /// The 20 Hz relay: drops silent players, sends Clock every 30 s, and one or more Snapshots to every
    /// player with the newest state of everyone else.
    /// A139: what a status query is answered with (the launcher's server list).
    pub fn info(&mut self, now_us: u64) -> revived_net::proto::info::ServerInfo {
        if self.started_us == 0 {
            self.started_us = now_us;
        }
        let rule = match self.pvp.rule {
            pvp::Rule::Off => 0,
            pvp::Rule::OptIn => 1,
            pvp::Rule::On => 2,
            pvp::Rule::Teams => 3,
        };
        revived_net::proto::info::ServerInfo {
            name: if self.cfg.name.is_empty() { "SixM server".into() } else { self.cfg.name.clone() }, // SixM: name
            description: self.cfg.description.clone(),
            tags: self.cfg.tags.clone(),
            players: self.player_count().min(255) as u8, // SixM: total occupancy
            max_players: self.cfg.max_players,
            uptime_s: (now_us.saturating_sub(self.started_us) / 1_000_000).min(u32::MAX as u64) as u32,
            version: self.version,
            lobby: self.cfg.lobby,
            password: !self.cfg.password.is_empty(),
            pvp: rule,
            ambient: self.cfg.ambient,
            // Discovery is unauthenticated and has no bucket identity.
            player_names: if self.cfg.discovery_player_names && self.buckets.is_empty() {
                self.players.values().map(|p| p.name.clone()).collect()
            } else {
                Vec::new()
            },
            vars: self.info_vars.clone(),
        }
    }

    fn tick_local(&mut self, now_us: u64) -> Vec<(Packet, SocketAddr)> { // SixM: one world
        if self.started_us == 0 {
            self.started_us = now_us;
        }
        let timeout_us = self.limits.timeout_us;
        let silent: Vec<u8> = self
            .players
            .values()
            .filter(|p| now_us.saturating_sub(p.last_heard_us) > timeout_us)
            .map(|p| p.id)
            .collect();
        for id in silent {
            if self.remove(id, "timed out", now_us) {
                self.departures.1 = self.departures.1.saturating_add(1);
            }
        }
        self.expire_fires(now_us); // SixM v0.2 (protocol 18)
        self.pickups_tick(now_us); // SixM v0.2 (protocol 26)
        self.orders_tick(now_us); // SixM v0.4 (protocol 31)
        self.dress_tick(now_us); // SixM v0.4 (protocol 35)
        // SixM v0.4 (protocol 23): once a tick, however many packets were broken.
        let broken: Vec<u8> = self
            .players
            .values_mut()
            .filter_map(|p| {
                let n = p.conn.bulk_stats().broken;
                (std::mem::replace(&mut p.bulk_broken, n) < n).then_some(p.id)
            })
            .collect();
        for id in broken {
            self.flag(id, anticheat::Check::Events, "sent bulk data that makes no sense".into(), now_us);
        }
        if now_us.saturating_sub(self.last_pvp_us) >= PVP_STATE_EVERY_US {
            self.last_pvp_us = now_us;
            self.send_pvp_states(now_us);
        }
        if now_us.saturating_sub(self.last_clock_us) >= CLOCK_EVERY_US {
            self.last_clock_us = now_us;
            let minutes = self.clock_minutes(now_us);
            self.broadcast(Event::Clock { minutes }, None);
        }
        // SixM v0.2 (protocol 7): others see the server's health, armor and life, not the player's own claim.
        let states: Vec<(u8, u64, PlayerState)> = self
            .players
            .values()
            .filter_map(|p| {
                p.state.map(|(t, mut s)| {
                    s.health = p.fighter.health;
                    s.armor = p.fighter.armor;
                    s.set(revived_net::proto::flags::DEAD, !p.fighter.alive());
                    // SixM v0.2 (protocol 18): what receivers will hold, so later snapshots can build on it.
                    (p.id, t, s.as_received())
                })
            })
            .collect();
        let mut out = Vec::with_capacity(self.players.len());
        for p in self.players.values_mut() {
            p.conn.begin_tick(); // SixM v0.3
        }
        // B99: the host's ambient entities near each other player, at 5 Hz.
        // A118: who hosts where follows the players' places.
        if self.cfg.ambient {
            let places: Vec<(u8, [f64; 3])> = states.iter().map(|(id, _, s)| (*id, s.pos)).collect();
            let changed = self.ambient.place(&places, now_us);
            self.tell_sources(&changed);
        }
        if self.ambient_live() && self.ambient.relay_due(now_us) {
            // SixM v0.3: up to 16 players get the fullest streets at the full rate.
            let ambient_rate = self.cfg.movement_rate * if self.players.len() <= 16 { 2 } else { 1 };
            for p in self.players.values_mut() {
                let Some((_, s)) = p.state else { continue };
                p.ambient_budget.refill(ambient_rate * ambient::RELAY_EVERY_TICKS);
                let near = self.ambient.near(p.id, s.pos);
                // SixM: use exactly the entities selected by the host, range and capacity rules.
                if self.cfg.scoped_sync {
                    p.scope.appearances(&self.ambient, self.ambient.source_of(p.id), &near, &mut p.backlog);
                }
                // SixM v0.3: all of it or none: half of it would age unevenly.
                let bytes = || near.len() * revived_net::proto::AMBIENT_ENTITY_LEN;
                if near.is_empty() || !p.ambient_budget.take(bytes) {
                    continue;
                }
                for chunk in near.chunks(MAX_AMBIENT_PER_MSG) {
                    out.push((p.conn.build(Message::Ambient { time_us: now_us, entities: chunk.to_vec() }), p.addr));
                }
            }
        }
        // SixM v0.2 (protocol 15): networked sounds follow what they're on; hearers come and go with range.
        self.sounds_tick(now_us);
        self.entity_scope_tick(now_us); // SixM: before what is only for those in scope
        // SixM v0.2: accepted owner writes since the last tick, to everyone but their owner. SixM: in scope.
        let writes = self.net.take_dirty();
        if !writes.is_empty() {
            for p in self.players.values_mut() {
                // The owner must hear of a script's move at once, or it writes the old place back.
                let mine: Vec<EntityWrite> = writes.iter().filter(|(from, w)| *from != p.id && p.knows(w.net)).map(|(_, w)| *w).collect();
                for chunk in mine.chunks(MAX_WRITES_PER_MSG) {
                    out.push((p.conn.build(Message::Entities { time_us: now_us, writes: chunk.to_vec() }), p.addr));
                }
            }
        }
        // SixM v0.2: a script's move, until its owner's writes show it.
        for (owner, moves) in self.net.repeat_moves(now_us, 2 * MAX_WRITES_PER_MSG) {
            let Some(p) = self.players.get_mut(&owner) else { continue };
            for chunk in moves.chunks(MAX_WRITES_PER_MSG) {
                out.push((p.conn.build(Message::Entities { time_us: now_us, writes: chunk.to_vec() }), p.addr));
            }
        }
        // SixM v0.2: and what lies still, a few at a time: the write that put it there may have been lost.
        if now_us.saturating_sub(self.last_refresh_us) >= REFRESH_EVERY_US {
            self.last_refresh_us = now_us;
            self.refresh_round = self.refresh_round.wrapping_add(1);
            let slow = self.refresh_round % REFRESH_SLOW_ROUNDS == 0;
            // SixM: and what just came into a player's scope. That covers what the quick rounds are for.
            for p in self.players.values_mut() {
                let places: Vec<_> = p.take_placing().into_iter().filter_map(|net| self.net.place_for(p.id, net)).collect();
                for chunk in places.chunks(MAX_WRITES_PER_MSG) {
                    out.push((p.conn.build(Message::Entities { time_us: now_us, writes: chunk.to_vec() }), p.addr));
                }
            }
            for p in self.players.values_mut().filter(|p| !matches!(p.settling, Settling::Sending(_)) && (slow || p.refresh.1 < REFRESH_QUICK_ROUNDS)) {
                if p.entities.is_some() && !slow {
                    continue;
                }
                let most = if p.refresh.1 < REFRESH_QUICK_ROUNDS && p.entities.is_none() { REFRESH_ENTITIES_QUICK } else { REFRESH_ENTITIES };
                let (writes, next) = self.net.refresh(p.id, p.refresh.0, most, now_us, |net| p.knows(net));
                p.refresh = (next, p.refresh.1.saturating_add(1));
                for chunk in writes.chunks(MAX_WRITES_PER_MSG) {
                    out.push((p.conn.build(Message::Entities { time_us: now_us, writes: chunk.to_vec() }), p.addr));
                }
            }
            if slow {
                self.owners_tick();
                if self.cfg.scoped_sync {
                    self.scoped_owners();
                }
            }
        }
        self.pilots_tick(now_us); // SixM v0.2 (protocol 25)
        // SixM v0.2 (protocol 11): vehicles' class state changed since the last tick, to everyone but the owner
        // that reported it.
        let vehicles = self.net.take_vehicle_dirty();
        for (skip, net, epoch, v) in vehicles {
            for p in self.players.values_mut() {
                if p.id == skip || !p.knows(net) {
                    continue;
                }
                let v = p.sees_vehicle(v);
                // A joiner still waiting for this entity's spawn gets the newest state with its backlog.
                if let Some(ev) = p.backlog.iter_mut().find(|e| matches!(e, Event::NetVehicle { net: n, .. } if *n == net)) {
                    *ev = vehicle_event(net, epoch, v);
                } else if p.awaits_spawn(net) {
                    p.backlog.push_back(vehicle_event(net, epoch, v));
                } else {
                    p.conn.send_event(vehicle_event(net, epoch, v));
                }
            }
        }
        self.cars_tick(now_us); // SixM v0.2 (protocol 38)
        for p in self.players.values_mut() {
            // B121: the join backlog, a few events at a time.
            let mut most = BACKLOG_MOST_WAITING;
            while p.conn.unacked_events() < most {
                let Some(mut ev) = p.backlog.pop_front() else { break };
                // It may have moved while its spawn waited, and its game ignored the writes that said so.
                if let Event::NetSpawn { net, pos, .. } = &mut ev {
                    if let Some(e) = self.net.get(*net) {
                        *pos = e.pos_f32();
                    }
                    let net = *net;
                    p.spawn_left(net); // SixM: scoped entities
                }
                p.conn.send_event(ev);
                most = BACKLOG_IN_FLIGHT;
                if let Settling::Sending(left) = &mut p.settling {
                    *left = left.saturating_sub(1);
                }
            }
            // SixM v0.4 (protocol 23): the bulk lane's room goes to latent events' parts that are due (protocol 21)
            // and wanted client script blobs (protocol 6), half each while both have something to send. Latent events
            // wait for the backlog and, after a join or a move, until all of it arrived.
            p.settling = match p.settling {
                Settling::Sending(left) if left == 0 || p.backlog.is_empty() => Settling::Until(p.conn.events_mark()),
                Settling::Until(mark) if p.conn.events_arrived(mark) => Settling::Done,
                other => other,
            };
            let room = p.conn.bulk_room(now_us);
            let latent = if p.settling != Settling::Done {
                0
            } else if p.delivery.is_idle() || p.latent_out.is_empty() {
                room
            } else {
                p.latent_turn ^= room % 2 == 1;
                (room + usize::from(p.latent_turn)) / 2
            };
            let parts = p.latent_out.poll(now_us, latent);
            let left = room - parts.len();
            for ev in parts {
                p.conn.send_event(ev);
            }
            for _ in 0..left {
                let Some(ev) = p.delivery.next(&self.client_files, &mut self.delivery_stats) else { break };
                p.conn.send_event(ev);
            }
            // SixM v0.2: stream transitions ride in this tick's snapshot packet.
            let own = p.state.as_ref().map(|(_, own)| own.pos);
            let mut stream = Vec::new();
            // SixM: preserve heartbeat and reliable delivery even if no movement is due.
            let mut due = Vec::with_capacity(states.len());
            for (at, (id, _, s)) in states.iter().enumerate().filter(|(_, (id, ..))| *id != p.id) {
                if self.cfg.scoped_sync {
                    let (send, change) = p.scope.due(*id, own, s.pos, now_us, &self.cfg.streaming);
                    stream.extend(change);
                    if !send {
                        continue;
                    }
                }
                let far2 = own.map_or(0.0, |own| (0..3).map(|i| (own[i] - s.pos[i]).powi(2)).sum());
                due.push(snapshot::Due { at, far2, waited_us: p.scope.waited_us(*id, now_us) });
            }
            p.movement.refill(self.cfg.movement_rate); // SixM v0.3
            if p.movement.tight(due.len()) {
                snapshot::order(&mut due);
            }
            for ev in stream {
                p.conn.send_event(ev);
            }
            let entries = due.iter().map(|d| {
                let (id, t, s) = &states[d.at];
                SnapshotEntry { id: *id, age_ms: (now_us.saturating_sub(*t) / 1000).min(u16::MAX as u64) as u16, state: *s }
            });
            let (packets, sent) = snapshot::movement(&mut p.conn, now_us, &mut p.movement, entries);
            out.extend(packets.into_iter().map(|q| (q, p.addr)));
            for d in &due[..sent] {
                p.scope.sent(states[d.at].0, now_us);
            }
            // Reliable events still waiting (e.g. a 515-byte Outfit that doesn't fit beside a full
            // in-vehicle batch): give them a packet of their own each tick until acked (B100).
            for _ in 0..EVENT_PACKETS {
                if !p.conn.events_due() {
                    break;
                }
                out.push((p.conn.build(Message::Events), p.addr));
            }
            out.extend(p.conn.bulk_poll(now_us).into_iter().map(|q| (q, p.addr)));
        }
        self.player_scopes(); // SixM: once this tick's stream decisions are made
        out
    }

    /// Bye to everyone, for a clean shutdown.
    pub fn shutdown(&mut self) -> Vec<(Packet, SocketAddr)> {
        // SixM: send Bye to every bucket.
        let mut out: Vec<_> = self.players.values_mut().map(|p| (p.conn.build(Message::Bye { reason: bye::SHUTDOWN }), p.addr)).collect();
        for world in self.buckets.values_mut() {
            out.extend(world.shutdown());
        }
        self.players.clear();
        self.by_addr.clear();
        out
    }
}

/// Trims, drops control characters and cuts to `MAX_NAME` bytes on a char boundary.
fn clean_name(name: &str) -> String {
    let mut s: String = name.trim().chars().filter(|c| !c.is_control()).collect();
    while s.len() > MAX_NAME {
        s.pop();
    }
    s
}

/// SixM v0.2 (protocol 11): the event that tells a game about a vehicle's class state.
fn vehicle_event(net: NetId, epoch: u16, v: netid::VehicleInfo) -> Event {
    Event::NetVehicle { net, epoch, class: v.class, ext: v.ext, engine: v.engine }
}
