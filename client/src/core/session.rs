//! The tick side of the client: everything that happens once a frame,
//! against any `GameApi` (the real game or `MockGame`). No I/O: it takes messages from the net
//! thread, returns messages for it, and keeps what the overlay (A67) and the status file need.
//!
//! M1 (ghosts) only reads the game: local state goes out at 20 Hz, remote players are
//! interpolated (revived-net `InterpBuffer`) and projected with the game camera. Puppets (M2) will
//! call `puppet_*` from here.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use revived_net::proto::{AmbientEntity, Event, PlayerState, RefuseReason};
use revived_net::{InterpBuffer, SampleKind};

/// SixM v0.3 (protocol 22): the newest Welcome's player limit and how many players already in were left out of its
/// roster, set by the network thread (net.rs) before it passes the Welcome on as `FromNet::Joined`.
pub static WELCOME_MAX_PLAYERS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

/// The server's player limit, 16 until a Welcome says.
pub fn welcome_max_players() -> u8 {
    match WELCOME_MAX_PLAYERS.load(std::sync::atomic::Ordering::Relaxed) { 0 => 16, n => n }
}
pub static WELCOME_MORE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

use crate::game::{Camera, GameApi, PuppetId};
use crate::sixm::map_rules;

/// A failed `puppet_create` is retried this often per player.
pub const PUPPET_RETRY_US: u64 = 1_000_000;

/// Local state goes out this often (the server relays at 20 Hz).
pub const SEND_EVERY_US: u64 = 50_000;

/// Net thread → tick.
#[derive(Clone, Debug, PartialEq)]
pub enum FromNet {
    Joined { player_id: u8, players: Vec<(u8, String)> },
    Refused { reason: RefuseReason, text: String },
    /// SixM v0.3 (protocol 8): server scripts' progress text while they check our join, and our queue place.
    Connecting { text: String, position: u16, queued: u16 },
    /// SixM (protocol 39): the form a script shows us while we join (its number and Adaptive Card), or none any more.
    Card(Option<(u32, String)>),
    /// Other players' states, each with the server time it was taken at.
    Snapshot(Vec<(u8, u64, PlayerState)>),
    Event(Event),
    /// Server clock minus our clock (µs) and the round trip, from the net thread's ClockSync.
    Clock { offset_us: i64, rtt_us: u64 },
    /// B99: one relay message of the ambient host's entities near us.
    Ambient { server_time_us: u64, entities: Vec<AmbientEntity> },
    /// SixM v0.2: owners' writes about network entities, one relay message.
    Entities { server_time_us: u64, writes: Vec<revived_net::proto::EntityWrite> },
    /// The session ended; `None` when the net thread could not open a socket at all.
    Closed(Option<revived_net::CloseReason>),
    /// SixM: coming back to a server that restarted or went silent.
    Rejoin(RejoinNews),
    /// SixM v0.4: the player left (the console's `disconnect` or `connect`); `next` is the server being joined now.
    Left { next: Option<String> },
}

/// SixM v0.4: a server to join, from the console's `connect`.
#[derive(Clone)]
pub struct Join {
    /// `host:port` as typed.
    pub name: String,
    pub server: std::net::SocketAddr,
    /// Which key it must prove.
    pub trust: revived_net::known::Trust,
    pub password: String,
}

/// Without the password: this ends up in logs and test output.
impl std::fmt::Debug for Join {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Join({})", self.name)
    }
}

/// SixM v0.4: how the player leaves the server they are on.
#[derive(Clone, Debug)]
pub enum Leave {
    Disconnect,
    Connect(Box<Join>),
    /// Ends the game too, telling the server why.
    Quit(String),
}

/// By what they do; keys and passwords aren't compared.
impl PartialEq for Leave {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Disconnect, Self::Disconnect) => true,
            (Self::Connect(a), Self::Connect(b)) => a.name == b.name && a.server == b.server,
            (Self::Quit(a), Self::Quit(b)) => a == b,
            _ => false,
        }
    }
}

/// SixM: what the net thread does about a lost session (`revived_net::rejoin`).
#[derive(Clone, Debug, PartialEq)]
pub enum RejoinNews {
    /// Joining again at `at_us` (the shared client clock).
    Waiting { attempt: u32, at_us: u64 },
    Trying { attempt: u32 },
    /// No more tries, and why.
    Over(String),
}

/// SixM: the player is being taken back to the server: what the panel shows.
#[derive(Clone, Debug, PartialEq)]
pub struct Rejoining {
    pub attempt: u32,
    /// When the next try starts; `None` while one runs.
    pub at_us: Option<u64>,
    /// Since when the stop key is held.
    held_since: Option<u64>,
    /// It has been up since the panel came, so a key held from before doesn't count.
    key_was_up: bool,
}

/// SixM v0.4: how scripts see a session the player ended.
pub(super) const LEFT: revived_net::CloseReason = revived_net::CloseReason::Ended { reason: revived_net::proto::bye::LEAVING };

/// SixM: how long the stop key must be held, so a stray press doesn't end it.
pub const STOP_HOLD_US: u64 = 1_000_000;

/// Tick → net thread.
#[derive(Clone, Debug, PartialEq)]
pub enum ToNet {
    /// SixM (protocol 39): the player's answer to a form: its number and a JSON object.
    Card(u32, String),
    State(PlayerState),
    /// SixM v0.2: the game shows the health the server sent under this revision; states after this one say so.
    HealthApplied(u8),
    /// SixM v0.4 (protocol 31): the newest order of the server's the next state was read after.
    OrdersDone(u16),
    Chat(String),
    /// The local outfit (A77).
    Outfit(Vec<[u32; 2]>),
    /// SixM v0.2 (protocol 25): the long guns the local player carries.
    BackWeapons(Vec<u32>),
    /// A shot the local player fired (B103/A78).
    Shot { origin: [f64; 3], dir: [f32; 3], weapon: u32 },
    /// B108/A79: the local player's shot with `weapon` hit `target`'s body for `damage`, of a full bar of 200 (shooter
    /// decides).
    Hit { target: u8, damage: u16, weapon: u32 },
    /// B99: we can host ambient sync (sent once per join when the `ambient` switch is on).
    AmbientOffer(bool),
    /// B99: our ambient entities, as the host (5 Hz).
    Ambient(Vec<AmbientEntity>),
    /// SixM v0.2: where the network entities this player owns are.
    Entities(Vec<revived_net::proto::EntityWrite>),
    /// B111: the outfit of our ambient ped `key`, as the host (once per ped, from game::AMBIENT_OUTFITS_OUT).
    AmbientOutfit { key: u16, items: Vec<[u32; 2]> },
    /// A110: our copy of the host's ambient ped `key` died here (from game::AMBIENT_KILLS_OUT).
    AmbientKill { key: u16, how: u8 },
    /// A114: a vehicle's parts changed: key 0 = the car we sit in, else our ambient vehicle `key` (host).
    VehicleStatus { key: u16, bits: [u8; 6] },
    /// A116: what our ambient ped `key` does with a gun (host; from game::AMBIENT_COMBAT_OUT).
    AmbientCombat { key: u16, weapon: u32, target: u8, flags: u8, shots: u8 },
    /// A116: our wanted level (from game::WANTED_OUT).
    Wanted(u8),
    /// A123: an object of the world broke / was looted here (from game::OBJECTS_OUT).
    WorldObject { model: u32, pos: [f32; 3], state: u8 },
    /// A114: the parts fitted to the car we sit in (key 0) or to our ambient vehicle `key` (host).
    VehicleLook { key: u16, items: Vec<u32> },
    /// A113: the title's weather here (every 5 s; the server uses the authority's).
    WorldWeather { prev: u32, next: u32, blend: f32 },
    /// SixM v0.4: an event as it goes on the wire (client scripts: network events, state bag writes, downloads).
    Raw(Event),
    /// SixM: the player doesn't want to go back to the server.
    StopRejoin,
    /// SixM v0.4: the player leaves, from the console.
    Leave(Leave),
}

/// B99: how often the host reports its ambient entities, and the most per report.
pub const AMBIENT_REPORT_EVERY_US: u64 = 100_000;
pub const MAX_AMBIENT_REPORT: usize = 128;
/// B99: relay messages kept for the game between two ticks (36 entities per relay = 3 messages).
const MAX_AMBIENT_INBOX: usize = 12;
/// B111: ped outfits kept for the game between two ticks, and most taken from the game per tick as host.
const MAX_AMBIENT_OUTFIT_INBOX: usize = 128;
const MAX_AMBIENT_OUTFITS_PER_TICK: usize = 8;
/// B99: ambient sync as the session sees it.
#[derive(Debug, Default)]
pub struct AmbientSync {
    /// The `ambient` switch (revived.toml / REVIVED_AMBIENT).
    pub on: bool,
    /// The host's player id, 0 = nobody.
    pub host: u8,
    offered: bool,
    /// The game hasn't heard about the newest host yet.
    host_dirty: bool,
    /// SixM v0.2: with ambient sync off here, the game was told the server's "no population" (to undo it later).
    population_off: bool,
    inbox: Vec<(u64, Vec<AmbientEntity>)>,
    /// B111: the host's ped outfits, handed to game::AMBIENT_OUTFITS_IN after the game heard of the host.
    outfit_inbox: Vec<(u16, Vec<[u32; 2]>)>,
    last_report_us: Option<u64>,
    pub reports_sent: u64,
    pub entities_sent: u64,
    pub entities_received: u64,
    pub outfits_sent: u64,
    pub outfits_received: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Connecting,
    Joined,
    Refused,
    Closed,
    /// SixM: the session was lost; waiting to join again.
    Rejoining,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Connecting => "connecting",
            Phase::Joined => "joined",
            Phase::Refused => "refused",
            Phase::Closed => "closed",
            Phase::Rejoining => "rejoining",
        }
    }
}

/// A remote player as the overlay draws it this frame.
#[derive(Clone, Debug, PartialEq)]
pub struct GhostView {
    pub id: u8,
    pub name: String,
    pub state: PlayerState,
    pub kind: SampleKind,
    /// Metres from the camera.
    pub dist: f64,
    /// 0..1 screen coordinates (outside 0..1 = off screen); `None` behind the camera or no camera.
    pub screen: Option<[f32; 2]>,
    /// Where the name tag goes: [`TAG_HEIGHT`] above `state.pos`, same convention as `screen`.
    pub tag: Option<[f32; 2]>,
    /// Which side the player is on, 0 = far left .. 1 = far right, also when behind the camera
    /// (for edge arrows). 0.5 without a camera.
    pub side: f32,
}

/// Name tags sit this far above a player's position (the ped's position is about hip height; the
/// head is ~0.9 m above it, A66).
pub const TAG_HEIGHT: f64 = 1.25;

/// 0..1 left-to-right side of `world` as seen from `cam`, valid behind the camera too: clip x over |w|.
fn side_of(cam: &Camera, world: [f64; 3]) -> f32 {
    let rel = [(world[0] - cam.pos[0]) as f32, (world[1] - cam.pos[1]) as f32, (world[2] - cam.pos[2]) as f32, 1.0];
    let m = &cam.view_proj;
    let x: f32 = (0..4).map(|r| rel[r] * m[r][0]).sum();
    let w: f32 = (0..4).map(|r| rel[r] * m[r][3]).sum();
    if w.abs() < 1e-6 {
        return if x < 0.0 { 0.0 } else { 1.0 };
    }
    (0.5 + 0.5 * x / w.abs()).clamp(0.0, 1.0)
}

pub struct Session {
    /// B105: local shots thrown away (not joined, out of the world, or over the per-tick cap).
    pub shots_dropped: u64,
    /// B108: hits we reported, hits reported on us (and their damage), local hits thrown away.
    pub hits_sent: u64,
    pub hits_taken: u64,
    pub damage_taken: u64,
    pub hits_dropped: u64,
    outfit_sent: Vec<[u32; 2]>,
    outfit_sent_us: Option<u64>,
    /// SixM v0.2 (protocol 25): the long guns this server was last told of (a new session starts with none).
    back_sent: Vec<u32>,
    pub phase: Phase,
    /// A113: when our weather was last sent.
    weather_sent_us: Option<u64>,
    pub player_id: Option<u8>,
    pub refused: Option<String>,
    /// SixM v0.3 (protocol 8): the server's newest progress line while we wait to join (deferrals, queue).
    pub connecting: Option<String>,
    /// Why the session ended: shutdown, another Bye or a silent server (None while open).
    pub closed: Option<String>,
    /// SixM: set from the first wait until we are back in or it is over.
    pub rejoin: Option<Rejoining>,
    names: BTreeMap<u8, String>,
    pub join_alerts: Vec<String>,
    /// SixM v0.3 (protocol 22): the server's player limit (16 until a Welcome says), and how many of the next
    /// Joins are players who were already in (the rest of the Welcome roster: no "connected" alert for them).
    max_players: u8,
    roster_more: u8,
    buffers: BTreeMap<u8, InterpBuffer>,
    offset_us: Option<i64>,
    pub rtt_us: Option<u64>,
    last_send_us: Option<u64>,
    pub views: Vec<GhostView>,
    pub body_scope: crate::sixm::streaming::BodyScope, // SixM: separate from roster and blips
    pub local: Option<PlayerState>,
    pub camera: Option<Camera>,
    pub in_world: bool,
    pub states_sent: u64,
    pub snapshots: u64,
    pub chat: Vec<(u8, String)>,
    /// A68: give remote players bodies through `puppet_*` (the `puppets` switch).
    pub puppets_on: bool,
    puppets: BTreeMap<u8, PuppetId>,
    puppet_retry_us: BTreeMap<u8, u64>,
    last_tick_us: Option<u64>,
    /// Set by the entry from the game's own report (log + status file).
    pub puppet_lines: Vec<String>,
    /// B99: ambient sync (off unless `ambient.on`).
    pub ambient: AmbientSync,
    /// SixM v0.4: the server's client scripts (None = off).
    pub scripts: Option<crate::sixm::scripts::Scripts>,
    /// SixM v0.2 (protocol 12): the map state the server holds for our routing bucket (IPLs, entity sets, doors).
    /// Shown in the status file and handed to the game side (`sixm::map_rules::MAP`), which applies it.
    pub map: revived_net::proto::map::MapView,
    map_noted: bool,
    /// SixM v0.4: the player's console, and the figures it turns on (`resmon`, `netgraph`...).
    pub console: crate::sixm::console::Console,
    /// Its key was down at the last tick.
    console_key: bool,
    meter: crate::sixm::perf::Meter,
    pub figures: Option<crate::overlay::figures::Figures>,
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    pub fn new() -> Self {
        Self {
            shots_dropped: 0,
            hits_sent: 0,
            hits_taken: 0,
            damage_taken: 0,
            hits_dropped: 0,
            phase: Phase::Connecting,
            weather_sent_us: None,
            player_id: None,
            refused: None,
            connecting: None,
            closed: None,
            rejoin: None,
            names: BTreeMap::new(),
            join_alerts: Vec::new(),
            max_players: 16,
            roster_more: 0,
            buffers: BTreeMap::new(),
            offset_us: None,
            rtt_us: None,
            last_send_us: None,
            outfit_sent: Vec::new(),
            outfit_sent_us: None,
            back_sent: Vec::new(),
            views: Vec::new(),
            body_scope: Default::default(), // SixM
            local: None,
            camera: None,
            in_world: false,
            states_sent: 0,
            snapshots: 0,
            chat: Vec::new(),
            puppets_on: false,
            puppets: BTreeMap::new(),
            puppet_retry_us: BTreeMap::new(),
            last_tick_us: None,
            puppet_lines: Vec::new(),
            ambient: AmbientSync::default(),
            scripts: None,
            map: Default::default(),
            map_noted: false,
            console: Default::default(),
            console_key: false,
            meter: Default::default(),
            figures: None,
        }
    }

    /// Takes in one message from the net thread. Returns a line for the log, if it's worth one.
    pub fn on_net(&mut self, m: FromNet) -> Option<String> {
        self.tell_console(&m);
        // SixM v0.4: client scripts see the session as the link does.
        if let Some(s) = &mut self.scripts {
            let ev = match &m {
                FromNet::Joined { player_id, players } => Some(revived_net::LinkEvent::Joined { player_id: *player_id, players: players.clone() }),
                FromNet::Event(e) => Some(revived_net::LinkEvent::Event(e.clone())),
                FromNet::Entities { server_time_us, writes } => Some(revived_net::LinkEvent::Entities { server_time_us: *server_time_us, writes: writes.clone() }),
                FromNet::Closed(Some(why)) => Some(revived_net::LinkEvent::Closed(*why)),
                FromNet::Closed(None) => Some(revived_net::LinkEvent::Closed(revived_net::CloseReason::Silent)),
                FromNet::Left { .. } => Some(revived_net::LinkEvent::Closed(LEFT)),
                _ => None,
            };
            if let Some(ev) = ev {
                s.on_link_event(&ev);
            }
            if matches!(m, FromNet::Joined { .. } | FromNet::Refused { .. } | FromNet::Closed(_) | FromNet::Left { .. } | FromNet::Rejoin(_)) {
                s.end_card();
            }
            if matches!(m, FromNet::Left { .. }) {
                s.forget_server();
            }
        }
        match m {
            FromNet::Entities { .. } => None, // the script runtime took it above
            FromNet::Joined { player_id, players } => {
                self.phase = Phase::Joined;
                self.rejoin = None;
                crate::game::reset_wanted(); // SixM v0.2 (protocol 17): this server sends its own rules next
                self.refused = None;
                self.closed = None;
                self.connecting = None;
                self.offset_us = None;
                self.rtt_us = None;
                self.last_send_us = None;
                self.outfit_sent_us = None;
                self.back_sent.clear();
                if let Ok(mut backs) = crate::game::REMOTE_BACKS.lock() {
                    backs.clear();
                }
                self.weather_sent_us = None;
                self.views.clear();
                if let Ok(mut outfits) = crate::game::REMOTE_OUTFITS.lock() {
                    outfits.clear();
                }
                // SixM v0.2 (protocol 24): seats and attachments: this server tells the others', and hears ours.
                crate::game::forget_stance(None);
                if let Ok(mut q) = crate::game::STANCE_OUT.lock() {
                    q.clear();
                }
                crate::game::STANCE_JOINS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                self.map = Default::default(); // SixM v0.2 (protocol 12): a new session gets its bucket's state again
                map_rules::map(|m| m.clear());
                self.player_id = Some(player_id);
                crate::game::LOCAL_ID.store(player_id, std::sync::atomic::Ordering::Relaxed);
                // A137: a new session: PvP states come again from this server.
                if let Ok(mut m) = crate::game::PVP_IN.lock() {
                    m.clear();
                }
                self.names = players.iter().cloned().collect();
                self.body_scope.clear(); // SixM: ids are session-local
                self.buffers.clear();
                self.join_alerts.clear();
                // SixM v0.3 (protocol 22): a Welcome from an older test path carries no limit; keep 16 then.
                self.max_players = welcome_max_players();
                self.roster_more = WELCOME_MORE.load(std::sync::atomic::Ordering::Relaxed);
                let total = self.names.len() + 1 + usize::from(self.roster_more);
                self.join_alerts.push(format!("Connected  |  {total}/{} players", self.max_players));
                // B99: a new session: offer again; the server says who hosts (nobody until it does).
                self.ambient.offered = false;
                self.set_ambient_host(0);
                Some(format!("joined as #{player_id}; already in: {players:?}"))
            }
            FromNet::Connecting { text, position, queued } => {
                if self.phase != Phase::Connecting {
                    return None;
                }
                let line = connecting_line(&text, position, queued);
                if self.connecting.as_ref() == Some(&line) {
                    return None;
                }
                self.connecting = Some(line.clone());
                push_join_alert(&mut self.join_alerts, format!("Connecting  |  {line}"));
                Some(format!("connecting: {line}"))
            }
            FromNet::Card(card) => {
                let shown = card.is_some() && self.phase == Phase::Connecting;
                if let Some(s) = &mut self.scripts {
                    match card.filter(|_| shown) {
                        Some((id, json)) => s.show_card(id, &json, self.in_world),
                        None => s.hide_card(),
                    }
                } else if shown {
                    push_join_alert(&mut self.join_alerts, NO_FORMS.into());
                }
                shown.then(|| "the server shows a form".to_string())
            }
            FromNet::Refused { reason, text } => {
                if !matches!(self.phase, Phase::Connecting | Phase::Refused) {
                    return None;
                }
                if self.phase == Phase::Connecting {
                    self.join_alerts.clear();
                }
                self.phase = Phase::Refused;
                self.rejoin = None;
                self.connecting = None;
                self.refused = Some(format!("{reason:?}: {text}"));
                // SixM v0.3: the in-game alert says why (a script's deferral reason, a full queue, a ban).
                let alert = format!("Refused  |  {text}");
                if self.join_alerts.last() != Some(&alert) {
                    push_join_alert(&mut self.join_alerts, alert);
                }
                Some(format!("refused by the server: {reason:?}: {text}"))
            }
            FromNet::Snapshot(players) => {
                self.snapshots += 1;
                for (id, t, state) in players {
                    if Some(id) != self.player_id {
                        self.buffers.entry(id).or_default().push(t, state);
                    }
                }
                None
            }
            // SixM v0.2 (protocol 4): the server's stream decisions (bodies follow them in `tick`).
            FromNet::Event(ev @ (Event::StreamPolicy { .. } | Event::StreamIn { .. } | Event::StreamOut { .. })) => {
                match self.body_scope.server.apply(&ev) {
                    Some(revived_net::stream::Change::In(id)) => Some(format!("#{id} streamed in")),
                    Some(revived_net::stream::Change::Out(id)) => Some(format!("#{id} streamed out")),
                    None => match ev {
                        Event::StreamPolicy { enter_m, exit_m, interval_ms } => {
                            Some(format!("server streams players: in at {enter_m} m, out past {exit_m} m, distant every {interval_ms} ms"))
                        }
                        _ => None,
                    },
                }
            }
            FromNet::Event(Event::Join { id, name }) => {
                self.body_scope.server.apply(&Event::Join { id, name: String::new() }); // SixM: a reused slot starts streamed in
                let line = format!("#{id} {name:?} joined");
                let already_in = self.roster_more > 0; // SixM v0.3 (protocol 22): the rest of the Welcome roster
                self.roster_more = self.roster_more.saturating_sub(1);
                if Some(id) != self.player_id && self.names.insert(id, name.clone()).is_none() && !already_in {
                    push_join_alert(&mut self.join_alerts, format!("{name} connected  |  {}/{} players", self.names.len() + 1, self.max_players));
                }
                Some(line)
            }
            FromNet::Event(Event::Outfit { id, items }) => {
                let n = items.len();
                if let Ok(mut m) = crate::game::REMOTE_OUTFITS.lock() {
                    m.insert(id, items);
                }
                Some(format!("#{id} outfit: {n} items"))
            }
            FromNet::Event(Event::BackWeapons { id, weapons }) => {
                if let Ok(mut m) = crate::game::REMOTE_BACKS.lock() {
                    m.insert(id, weapons);
                }
                None
            }
            FromNet::Event(Event::Sit { id, scenario }) => {
                if let Ok(mut m) = crate::game::REMOTE_SITTING.lock() {
                    if scenario == 0 { m.remove(&id) } else { m.insert(id, scenario) };
                }
                Some(if scenario == 0 { format!("#{id} got up") } else { format!("#{id} sits ({scenario:#010x})") })
            }
            FromNet::Event(Event::WeaponLook { id, weapon, items }) => {
                let line = format!("#{id} weapon {weapon:#010x}: {} attachments", items.len());
                if let Ok(mut m) = crate::game::REMOTE_WEAPON_LOOKS.lock() {
                    m.insert(id, (weapon, items));
                }
                Some(line)
            }
            FromNet::Event(Event::Shot { id, origin, dir, weapon }) => {
                if let Ok(mut q) = crate::game::REMOTE_SHOTS.lock() {
                    if q.len() < 64 {
                        q.push((id, origin, dir, weapon));
                    }
                }
                None
            }
            FromNet::Event(Event::Projectile { id, weapon, model, origin, vel }) => {
                if let Ok(mut q) = crate::game::PROJECTILES_IN.lock() {
                    if q.len() < 64 {
                        q.push((id, crate::sixm::throws::Launch { weapon, model, pos: origin, vel }));
                    }
                }
                None
            }
            FromNet::Event(Event::Hit { id, damage, .. }) => {
                // B108: the server only delivers hits meant for us (target = us).
                self.hits_taken += 1;
                self.damage_taken += u64::from(damage);
                // SixM v0.2: the server took the damage off already and its health follows; the game then only hears
                // who it was.
                let left = if self.scripts.as_ref().is_some_and(|s| s.holds_health()) { 0 } else { damage };
                if let Ok(mut q) = crate::game::REMOTE_HITS.lock() {
                    if q.len() < MAX_REMOTE_HITS {
                        q.push((id, left));
                    }
                }
                Some(format!("hit by #{id} for {damage}"))
            }
            FromNet::Event(Event::Leave { id }) => {
                self.buffers.remove(&id);
                self.body_scope.forget(id); // SixM: slot reuse starts outside the hysteresis band
                self.body_scope.server.apply(&Event::Leave { id }); // SixM v0.2: gone from the session, not just streamed out
                if let Ok(mut m) = crate::game::PVP_IN.lock() {
                    m.remove(&id);
                }
                if let Ok(mut m) = crate::game::REMOTE_OUTFITS.lock() {
                    m.remove(&id);
                }
                if let Ok(mut m) = crate::game::REMOTE_BACKS.lock() {
                    m.remove(&id);
                }
                crate::game::forget_stance(Some(id));
                Some(format!("#{id} {:?} left", self.names.remove(&id).unwrap_or_default()))
            }
            FromNet::Event(Event::PvpState { id, flags, team }) => {
                if let Ok(mut m) = crate::game::PVP_IN.lock() {
                    m.insert(id, (flags, team));
                }
                Some(format!("pvp #{id}: flags={flags:#04x} team={team}"))
            }
            FromNet::Event(Event::Chat { id, text }) => {
                let line = format!("chat #{id}: {text}");
                crate::game::chat_line(id, self.names.get(&id).map(String::as_str), text.clone());
                self.chat.push((id, text));
                if self.chat.len() > 50 {
                    self.chat.remove(0);
                }
                Some(line)
            }
            FromNet::Event(Event::AmbientHost { id }) => {
                self.set_ambient_host(id);
                Some(match id {
                    0 => "ambient: no host (ambient sync off)".to_string(),
                    revived_net::proto::AMBIENT_POPULATION_OFF => "ambient: the server turned population off here (no NPCs or traffic)".to_string(),
                    id if Some(id) == self.player_id => "ambient: we are the host".to_string(),
                    id => format!("ambient: host is #{id}"),
                })
            }
            FromNet::Event(Event::AmbientKill { key, how }) => {
                // A110: only the host acts on it (the server sends it to the host only).
                if self.ambient.on && self.ambient.host != 0 && Some(self.ambient.host) == self.player_id {
                    if let Ok(mut q) = crate::game::AMBIENT_KILLS_IN.lock() {
                        if q.len() < 64 {
                            q.push((key, how));
                        }
                    }
                }
                None
            }
            FromNet::Event(Event::AmbientOutfit { key, items }) => {
                // B111: same rule as relays. Kept until the tick, so a host change in the same batch (the game
                // clears its outfits on it) can't wipe them.
                if self.ambient.on && self.ambient.host != 0 && Some(self.ambient.host) != self.player_id {
                    self.ambient.outfits_received += 1;
                    if self.ambient.outfit_inbox.len() >= MAX_AMBIENT_OUTFIT_INBOX {
                        self.ambient.outfit_inbox.remove(0);
                    }
                    self.ambient.outfit_inbox.push((key, items));
                }
                None
            }
            FromNet::Ambient { server_time_us, entities } => {
                // Only while someone else hosts; a late relay after a host change is dropped.
                if self.ambient.on && self.ambient.host != 0 && Some(self.ambient.host) != self.player_id {
                    self.ambient.entities_received += entities.len() as u64;
                    if self.ambient.inbox.len() >= MAX_AMBIENT_INBOX {
                        self.ambient.inbox.remove(0);
                    }
                    self.ambient.inbox.push((server_time_us, entities));
                }
                None
            }
            FromNet::Event(Event::AmbientCombat { key, weapon, target, flags, shots }) => {
                // A116: only while someone else hosts (keys are that host's).
                if self.ambient.on && self.ambient.host != 0 && Some(self.ambient.host) != self.player_id {
                    if let Ok(mut q) = crate::game::AMBIENT_COMBAT_IN.lock() {
                        if q.len() < 256 {
                            q.push((key, weapon, target, flags, shots));
                        }
                    }
                }
                None
            }
            FromNet::Event(Event::VehicleLook { id, key, items }) => {
                if let Ok(mut q) = crate::game::VEHICLE_LOOK_IN.lock() {
                    if q.len() < 256 {
                        q.push((id, key, items));
                    }
                }
                None
            }
            FromNet::Event(Event::WorldObject { model, pos, state, .. }) => {
                if let Ok(mut q) = crate::game::OBJECTS_IN.lock() {
                    if q.len() < 2048 {
                        q.push((model, pos, state));
                    }
                }
                None
            }
            // SixM v0.2 (protocol 17): the server set our wanted level, or our bucket's wanted rules.
            FromNet::Event(Event::WantedSet { level }) => {
                if let Ok(mut f) = crate::game::WANTED_FORCE.lock() {
                    *f = Some(level);
                }
                None
            }
            FromNet::Event(Event::WantedRules { max, dispatch_off }) => {
                crate::game::WANTED_RULES.store(crate::game::pack_wanted(max, dispatch_off), std::sync::atomic::Ordering::Relaxed);
                None
            }
            FromNet::Event(Event::Wanted { id, level }) => {
                if let Ok(mut q) = crate::game::WANTED_IN.lock() {
                    if q.len() < 64 {
                        q.push((id, level));
                    }
                }
                None
            }
            FromNet::Event(Event::VehicleStatus { id, key, doors_open, doors_broken, tyres, windows, body, engine }) => {
                // A114: for the game side to apply to that player's car or to the host's vehicle copy.
                if let Ok(mut q) = crate::game::VEHICLE_STATUS_IN.lock() {
                    if q.len() < 256 {
                        q.push((id, key, [doors_open, doors_broken, tyres, windows, body, engine]));
                    }
                }
                None
            }
            FromNet::Event(Event::WorldWeather { prev, next, blend }) => {
                // A113: the authority's weather, for the game side to set.
                if let Ok(mut w) = crate::game::WEATHER_IN.lock() {
                    *w = Some((prev, next, blend));
                }
                None
            }
            FromNet::Event(Event::Clock { minutes }) => {
                // A100: hand the server's game clock to the game side, which sets the title's clock.
                use std::sync::atomic::Ordering::Relaxed;
                let n = (crate::game::SERVER_CLOCK.load(Relaxed) >> 16) + 1;
                crate::game::SERVER_CLOCK.store(n << 16 | u64::from(minutes % 1440), Relaxed);
                None
            }
            // SixM v0.2 (protocol 12): our routing bucket's map state, for the game side to apply.
            FromNet::Event(e @ (Event::MapIpl { .. } | Event::MapEntitySet { .. } | Event::MapDoor { .. } | Event::MapReset)) => {
                self.map.apply(&e);
                map_rules::map(|m| m.apply(&e));
                (!std::mem::replace(&mut self.map_noted, true)).then(|| "server map state received".to_string())
            }
            FromNet::Event(Event::Pickup { .. } | Event::PickupOut { .. }) => None, // SixM v0.2: shown by the script runtime (above)
            FromNet::Event(Event::Latent { .. }) => None, // SixM v0.4: for the scripts (above), up to 4 MiB of parts
            FromNet::Event(e) => Some(format!("event: {e:?}")),
            FromNet::Clock { offset_us, rtt_us } => {
                self.offset_us = Some(offset_us);
                self.rtt_us = Some(rtt_us);
                None
            }
            FromNet::Closed(why) => {
                let why = why.map_or_else(|| "no network socket".to_string(), |w| w.to_string());
                self.over(why)
            }
            FromNet::Left { next } => {
                self.rejoin = None;
                let line = self.over("you disconnected".into());
                let Some(next) = next else { return line };
                self.phase = Phase::Connecting;
                self.closed = None;
                self.join_alerts.clear();
                Some(format!("left; joining {next}"))
            }
            FromNet::Rejoin(RejoinNews::Waiting { attempt, at_us }) => {
                self.phase = Phase::Rejoining;
                self.connecting = None;
                let r = self.rejoin.get_or_insert(Rejoining { attempt, at_us: None, held_since: None, key_was_up: false });
                (r.attempt, r.at_us) = (attempt, Some(at_us));
                Some(format!("rejoining: try {attempt} in {} s", self.rejoin_in_s().unwrap_or(0)))
            }
            FromNet::Rejoin(RejoinNews::Trying { attempt }) => {
                self.phase = Phase::Connecting;
                if let Some(r) = &mut self.rejoin {
                    (r.attempt, r.at_us) = (attempt, None);
                }
                Some(format!("rejoining: try {attempt}"))
            }
            FromNet::Rejoin(RejoinNews::Over(why)) => {
                self.phase = Phase::Closed;
                self.rejoin = None;
                self.connecting = None;
                push_join_alert(&mut self.join_alerts, format!("Not rejoining  |  {why}"));
                let line = format!("not rejoining: {why}");
                self.closed = Some(match self.closed.take() {
                    Some(lost) => format!("{lost}; {line}"),
                    None => line.clone(),
                });
                Some(line)
            }
        }
    }

    /// The session is over: everything about its players and its world goes.
    fn over(&mut self, why: String) -> Option<String> {
        self.phase = Phase::Closed;
        self.connecting = None;
        self.refused = None;
        self.closed = Some(why.clone());
        self.body_scope.clear(); // SixM
        // SixM v0.2 (protocol 12): the server's map state goes with its session.
        self.map = Default::default();
        map_rules::map(|m| m.clear());
        crate::game::LOCAL_ID.store(0, std::sync::atomic::Ordering::Relaxed);
        crate::game::reset_wanted(); // SixM v0.2 (protocol 17)
        self.set_ambient_host(0);
        self.join_alerts.clear();
        // SixM: the in-game alert names why the session ended (shutdown, kick, lost server).
        self.join_alerts.push(format!("Disconnected  |  {why}"));
        self.buffers.clear();
        self.views.clear();
        forget_server();
        Some(format!("session closed: {why}"))
    }

    /// SixM v0.4: what the player's console says about the session, and the server's own words.
    fn tell_console(&self, m: &FromNet) {
        use crate::sixm::console::Kind;
        let now_us = self.last_tick_us.unwrap_or(0);
        let from = |kind, text: &str| self.console.screen.print_from([(kind, text)], now_us);
        match m {
            FromNet::Event(Event::Chat { id: 0, text }) => from(Kind::Server, text),
            FromNet::Joined { player_id, players } => self.console.screen.print(Kind::Text, &format!("Joined as player {player_id}, with {} others", players.len())),
            FromNet::Refused { text, .. } if self.phase == Phase::Connecting => from(Kind::Error, &format!("Not joined: {text}")),
            FromNet::Closed(why) => from(Kind::Error, &format!("Disconnected: {}", why.map_or_else(|| "no network socket".to_string(), |w| w.to_string()))),
            FromNet::Rejoin(RejoinNews::Waiting { attempt: 1, .. }) => from(Kind::Text, "Rejoining when the server is back"),
            FromNet::Rejoin(RejoinNews::Over(why)) => from(Kind::Error, &format!("Not rejoining: {why}")),
            FromNet::Left { next: None } => from(Kind::Text, "Disconnected"),
            _ => {}
        }
    }

    /// SixM v0.4: runs what the player typed into the console or bound to keys, in the world or not.
    fn console_step(&mut self, now_us: u64, out: &mut Vec<ToNet>) {
        let key = crate::sixm::input::console_down();
        if key && !std::mem::replace(&mut self.console_key, key) {
            if let Err(why) = crate::overlay::console::show(self.console.screen.clone()) {
                self.console.screen.print(crate::sixm::console::Kind::Error, &format!("The console didn't open: {why}"));
            }
        }
        self.console_key = key;
        let asked = self.console.step(crate::sixm::console::Env {
            scripts: self.scripts.as_mut(),
            joined: self.phase == Phase::Joined,
            busy: matches!(self.phase, Phase::Joined | Phase::Connecting | Phase::Rejoining),
            now_us,
        });
        for m in asked {
            // Scripts hear of the end first, so what they keep on this PC is written before the game goes.
            if let (ToNet::Leave(Leave::Quit(_)), Some(s)) = (&m, &mut self.scripts) {
                s.on_link_event(&revived_net::LinkEvent::Closed(LEFT));
            }
            out.push(m);
        }
        if let Some(f) = self.meter.poll(now_us, || self.scripts.as_mut().map(|s| s.usage()).unwrap_or_default()) {
            self.figures = f;
        }
    }

    /// Whole seconds until the next try, as of the last tick.
    fn rejoin_in_s(&self) -> Option<u64> {
        let at = self.rejoin.as_ref()?.at_us?;
        Some(at.saturating_sub(self.last_tick_us.unwrap_or(0)).div_ceil(1_000_000))
    }

    /// SixM: what the rejoin panel says now (`overlay::rejoin`).
    pub fn rejoin_panel(&self) -> Option<crate::overlay::rejoin::Panel> {
        let r = self.rejoin.as_ref()?;
        let why = self.closed.as_deref().unwrap_or("the connection was lost");
        let mut title: String = why.chars().take(1).flat_map(char::to_uppercase).collect();
        title.extend(why.chars().skip(1));
        let line = match (self.rejoin_in_s(), &self.connecting) {
            (Some(s), _) if r.attempt > 1 => format!("Rejoining in {s} s (try {})", r.attempt),
            (Some(s), _) => format!("Rejoining in {s} s"),
            (None, Some(progress)) => format!("Rejoining: {progress}"),
            (None, None) => "Rejoining now...".to_string(),
        };
        let held = r.held_since.map_or(0, |t| self.last_tick_us.unwrap_or(t).saturating_sub(t));
        Some(crate::overlay::rejoin::Panel { title, line, held: (held as f32 / STOP_HOLD_US as f32).min(1.0) })
    }

    /// SixM v0.6: the moderator's warning the player has to confirm.
    pub fn warning_panel(&self) -> Option<crate::overlay::warning::Panel> {
        self.scripts.as_ref()?.warning()
    }

    fn stop_step(&mut self, down: bool, now_us: u64) -> Option<ToNet> {
        self.hold_stop(down, now_us).then_some(ToNet::StopRejoin)
    }

    /// SixM: the stop key is up or down this tick. True once it was held long enough.
    fn hold_stop(&mut self, down: bool, now_us: u64) -> bool {
        let Some(r) = &mut self.rejoin else { return false };
        if !down {
            (r.held_since, r.key_was_up) = (None, true);
            return false;
        }
        r.key_was_up && now_us.saturating_sub(*r.held_since.get_or_insert(now_us)) >= STOP_HOLD_US
    }

    /// The once-a-frame work. `now_us` is the shared client clock (the one the net thread uses).
    /// Returns messages for the net thread.
    fn set_ambient_host(&mut self, id: u8) {
        if self.ambient.host != id {
            self.ambient.host = id;
            self.ambient.host_dirty = true;
            self.ambient.inbox.clear();
            self.ambient.outfit_inbox.clear();
        }
    }

    /// B99: offer once per join, tell the game about host changes, hand it the relays, and report
    /// our entities at 5 Hz when we host.
    fn ambient_tick<G: GameApi>(&mut self, game: &mut G, now_us: u64, out: &mut Vec<ToNet>) {
        let a = &mut self.ambient;
        if !a.on {
            // SixM v0.2: the server's "no population here" holds even when this client doesn't take part in
            // ambient sync (the game suppresses its own population as when following a host).
            if a.host_dirty {
                a.host_dirty = false;
                let off = a.host == revived_net::proto::AMBIENT_POPULATION_OFF;
                if off || a.population_off {
                    a.population_off = off;
                    game.ambient_host(if off { a.host } else { 0 }, false);
                }
            }
            return;
        }
        if self.phase == Phase::Joined && !a.offered {
            a.offered = true;
            out.push(ToNet::AmbientOffer(true));
        }
        let me = self.player_id.is_some_and(|p| p == a.host);
        if a.host_dirty {
            a.host_dirty = false;
            game.ambient_host(a.host, me);
        }
        if !a.outfit_inbox.is_empty() {
            if let Ok(mut m) = crate::game::AMBIENT_OUTFITS_IN.lock() {
                m.extend(a.outfit_inbox.drain(..));
            }
        }
        for (t, entities) in a.inbox.drain(..) {
            game.ambient_apply(t, &entities);
        }
        // A110: not the host: report copies of the host's peds that died here (a few per tick).
        if !me && a.host != 0 && self.phase == Phase::Joined {
            if let Ok(mut q) = crate::game::AMBIENT_KILLS_OUT.lock() {
                let n = q.len().min(4);
                for (key, how) in q.drain(..n) {
                    out.push(ToNet::AmbientKill { key, how });
                }
            }
        }
        // B111: as host, send the game's captured ped outfits (a few per tick; the rest wait in the queue).
        if me && self.phase == Phase::Joined {
            if let Ok(mut q) = crate::game::AMBIENT_OUTFITS_OUT.lock() {
                let n = q.len().min(MAX_AMBIENT_OUTFITS_PER_TICK);
                for (key, items) in q.drain(..n) {
                    a.outfits_sent += 1;
                    out.push(ToNet::AmbientOutfit { key, items });
                }
            }
        }
        if me && self.phase == Phase::Joined && a.last_report_us.is_none_or(|t| now_us.saturating_sub(t) >= AMBIENT_REPORT_EVERY_US) {
            a.last_report_us = Some(now_us);
            let mut v = game.ambient_report();
            v.truncate(MAX_AMBIENT_REPORT);
            if !v.is_empty() {
                a.reports_sent += 1;
                a.entities_sent += v.len() as u64;
                out.push(ToNet::Ambient(v));
            }
        }
    }

    pub fn tick<G: GameApi>(&mut self, game: &mut G, now_us: u64) -> Vec<ToNet> {
        let mut out = Vec::new();
        let lap = std::time::Instant::now(); // SixM: profile (client/src/sixm/profile.rs)
        self.ambient_tick(game, now_us, &mut out);
        crate::sixm::profile::lap(crate::sixm::profile::Part::Ambient, lap); // SixM
        // A114: vehicle part changes the game side found (a few per tick).
        if self.phase == Phase::Joined {
            if let Ok(mut q) = crate::game::VEHICLE_STATUS_OUT.lock() {
                let n = q.len().min(6);
                for (key, bits) in q.drain(..n) {
                    out.push(ToNet::VehicleStatus { key, bits });
                }
            }
        }
        // A116: our armed NPCs (as a host) and our own wanted level.
        if self.phase == Phase::Joined {
            if let Ok(mut q) = crate::game::AMBIENT_COMBAT_OUT.lock() {
                let n = q.len().min(12);
                for (key, weapon, target, flags, shots) in q.drain(..n) {
                    out.push(ToNet::AmbientCombat { key, weapon, target, flags, shots });
                }
            }
            // A137: chat and server commands from the F8 menu (a few per tick).
            if let Ok(mut q) = crate::game::CHAT_OUT.lock() {
                let n = q.len().min(4);
                for text in q.drain(..n) {
                    // SixM v0.4: a `/command` a client script registered runs here instead.
                    if self.scripts.as_mut().is_some_and(|s| s.run_command(&text)) {
                        continue;
                    }
                    out.push(ToNet::Chat(text));
                }
            }
            // SixM v0.2 (protocol 24): how we sit and what is fitted to our gun.
            if let Ok(mut q) = crate::game::STANCE_OUT.lock() {
                out.extend(q.drain(..).map(ToNet::Raw));
            }
            if let Some(level) = crate::game::WANTED_OUT.lock().ok().and_then(|mut w| w.take()) {
                out.push(ToNet::Wanted(level));
            }
            if let Ok(mut q) = crate::game::OBJECTS_OUT.lock() {
                let n = q.len().min(8);
                for (model, pos, state) in q.drain(..n) {
                    out.push(ToNet::WorldObject { model, pos, state });
                }
            }
            // A114: vehicle looks the game side read (a few per tick: each is up to 800 bytes).
            if let Ok(mut q) = crate::game::VEHICLE_LOOK_OUT.lock() {
                let n = q.len().min(3);
                for (key, items) in q.drain(..n) {
                    out.push(ToNet::VehicleLook { key, items });
                }
            }
        }
        // A113: our weather to the server every 5 s (it relays the authority's only).
        if self.phase == Phase::Joined && self.weather_sent_us.is_none_or(|t| now_us.saturating_sub(t) >= 5_000_000) {
            if let Some((prev, next, blend)) = crate::game::LOCAL_WEATHER.lock().ok().and_then(|w| *w) {
                self.weather_sent_us = Some(now_us);
                out.push(ToNet::WorldWeather { prev, next, blend });
            }
        }
        let dt = self.last_tick_us.map_or(0.0, |t| now_us.saturating_sub(t) as f32 / 1e6);
        self.last_tick_us = Some(now_us);
        // SixM: the player may stop being taken back.
        if self.rejoin.is_some() {
            out.extend(self.stop_step(crate::sixm::input::panel_key_down(), now_us));
        }
        self.console_step(now_us, &mut out); // SixM v0.4
        // Players who left (or a closed session): hand their peds back.
        let gone: Vec<u8> = self.puppets.keys().filter(|id| !self.buffers.contains_key(id)).copied().collect();
        for id in gone {
            if let Some(p) = self.puppets.remove(&id) {
                game.puppet_remove(p);
            }
            self.puppet_retry_us.remove(&id);
        }
        let lap = std::time::Instant::now(); // SixM: profile
        self.in_world = game.in_world();
        // The death camera isn't the gameplay camera, so in_world is false while the local player is
        // dead. Keep sending (others must see the death for as long as it lasts) and keep the
        // others' bodies (A74).
        let local = game.local_state();
        crate::sixm::profile::lap(crate::sixm::profile::Part::Reads, lap); // SixM
        // SixM v0.4: client scripts run every tick, in the world or not (out of it, PlayerPedId() is 0).
        let mut from_scripts = Vec::new();
        if let Some(s) = &mut self.scripts {
            // SixM v0.6: a moderator's warning is confirmed by holding a key, in the world or not.
            if s.warning().is_some() {
                s.hold_warning(crate::sixm::input::panel_key_down(), now_us);
            }
            let in_world = self.in_world.then_some(local).flatten();
            // The camera is last tick's (read below); scripts project world points with it.
            let camera = if self.in_world { self.camera } else { None };
            s.set_remote_players(self.views.iter().map(|v| (v.id, v.state)));
            // SixM v0.2: who sits in what (as last tick drew it), so a network vehicle someone drives isn't shown twice.
            s.set_remote_vehicles(
                self.views
                    .iter()
                    .filter(|v| !v.state.has(revived_proto::flags::DEAD) && self.body_scope.contains(v.id)) // the game shows no body of theirs at a wheel
                    .filter_map(|v| v.state.vehicle.map(|c| sixm_lua_client::RemoteVehicle { player: v.id, model: c.model, seat: c.seat, pos: c.pos, vel: c.vel }))
                    .collect(),
            );
            from_scripts = s.tick(in_world, camera, now_us);
            for ask in s.take_card_asks() {
                use sixm_lua_client::sixm_nui::card::Ask;
                match ask {
                    Ask::Submit { card, json } => out.push(ToNet::Card(card, json)),
                    Ask::Leave => out.push(ToNet::Leave(Leave::Disconnect)),
                    Ask::OpenUrl(url) => crate::sixm::nui::open_in_browser(&url),
                    Ask::CantShow(why) => {
                        push_join_alert(&mut self.join_alerts, NO_FORMS.into());
                        self.console.screen.print(crate::sixm::console::Kind::Error, &format!("The server's form can't be shown: {why}"));
                    }
                }
            }
            let writes = s.take_entity_writes();
            if !writes.is_empty() && self.phase == Phase::Joined {
                out.push(ToNet::Entities(writes));
            }
        }
        // B103/B105: take the game's shots every tick, so none pile up before the join or during loading
        // and go out later as a burst from old positions. Sent below only when joined. SixM v0.2: taken after the scripts
        // read the game, so every shot missing from an ammo report is here.
        let shots: Vec<([f64; 3], [f32; 3], u32)> =
            crate::game::LOCAL_SHOTS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
        // B108: hits too, for the same reason.
        let hits: Vec<(u8, u16, u32)> = crate::game::LOCAL_HITS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
        // SixM v0.4: and what blew up or was launched here.
        let blasts: Vec<Event> = crate::game::BLASTS_OUT.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default();
        let dead = local.is_some_and(|s| s.has(revived_proto::flags::DEAD));
        if !self.in_world && !dead {
            self.shots_dropped += shots.len() as u64;
            self.hits_dropped += hits.len() as u64;
            out.extend(from_scripts.into_iter().map(ToNet::Raw));
            self.views.clear();
            return out;
        }
        self.local = local;
        let lap = std::time::Instant::now(); // SixM: profile
        self.camera = game.camera();
        crate::sixm::profile::lap(crate::sixm::profile::Part::Reads, lap); // SixM
        let joined = self.phase == Phase::Joined && self.local.is_some();
        let (shots, hits, sent) = queue_ours(shots, hits, from_scripts, if joined { self.player_id } else { None }, &mut out);
        self.shots_dropped += shots;
        self.hits_dropped += hits;
        self.hits_sent += sent;
        queue_blasts(blasts, if joined { self.player_id } else { None }, &mut out);
        if self.phase == Phase::Joined {
            if let Some(s) = self.local {
                // A77: our outfit, when it changes and every 10 s (late joiners get it within 10 s).
                let outfit = crate::game::LOCAL_OUTFIT.lock().map(|o| o.clone()).unwrap_or_default();
                if !outfit.is_empty()
                    && (outfit != self.outfit_sent || self.outfit_sent_us.is_none_or(|t| now_us.saturating_sub(t) >= 10_000_000))
                {
                    self.outfit_sent_us = Some(now_us);
                    self.outfit_sent = outfit.clone();
                    out.push(ToNet::Outfit(outfit));
                }
                // SixM v0.2 (protocol 25): the long guns we carry, when they change (the server keeps them for joiners).
                let back = crate::game::LOCAL_BACK.lock().map(|b| b.clone()).unwrap_or_default();
                if back != self.back_sent {
                    self.back_sent.clone_from(&back);
                    out.push(ToNet::BackWeapons(back));
                }
                if self.last_send_us.is_none_or(|t| now_us.saturating_sub(t) >= SEND_EVERY_US) {
                    self.last_send_us = Some(now_us);
                    self.states_sent += 1;
                    let mut s = s;
                    if let Some(v) = self.scripts.as_ref().and_then(|x| x.vitals()) {
                        v.fill(&mut s);
                        out.push(ToNet::HealthApplied(v.rev));
                    }
                    // SixM v0.4 (protocol 31): 0 before any, as the link has it.
                    if let Some(rev) = self.scripts.as_ref().map(|x| x.orders_done()) {
                        out.push(ToNet::OrdersDone(rev));
                    }
                    out.push(ToNet::State(s));
                }
            }
        }
        self.views.clear();
        let Some(offset) = self.offset_us else { return out };
        let server_now = (now_us as i64).saturating_add(offset).max(0) as u64;
        for (&id, buf) in self.buffers.iter_mut() {
            // SixM v0.2: streamed-out players are sampled sparsely: draw them further back so a lost sample
            // is bridged instead of freezing them.
            self.body_scope.server.tune(id, buf);
            let Some((state, kind)) = buf.sample(server_now) else { continue };
            let head = [state.pos[0], state.pos[1], state.pos[2] + TAG_HEIGHT];
            let (dist, screen, tag, side) = match &self.camera {
                Some(c) => (c.distance(state.pos), c.project(state.pos), c.project(head), side_of(c, state.pos)),
                None => (f64::NAN, None, None, 0.5),
            };
            let name = self.names.get(&id).cloned().unwrap_or_else(|| format!("#{id}"));
            self.views.push(GhostView { id, name, state, kind, dist, screen, tag, side });
        }
        let lap = std::time::Instant::now(); // SixM: profile
        // SixM: keep all views for the map and roster. Only the physical copies stream out.
        self.body_scope.refresh(self.local.as_ref().map(|s| s.pos), &self.views);
        if self.puppets_on {
            // SixM: give back distant puppets before trying to borrow any new ones.
            self.puppets.retain(|id, puppet| {
                let keep = self.body_scope.contains(*id);
                if !keep {
                    game.puppet_remove(*puppet);
                }
                keep
            });
            self.puppet_retry_us.retain(|id, _| self.body_scope.contains(*id));
            for v in self.views.iter().filter(|v| self.body_scope.contains(v.id)) {
                let id = match self.puppets.get(&v.id) {
                    Some(&p) => p,
                    None => {
                        if self.puppet_retry_us.get(&v.id).is_some_and(|&t| now_us < t) {
                            continue;
                        }
                        match game.puppet_create(v.state.model) {
                            Some(p) => {
                                self.puppets.insert(v.id, p);
                                p
                            }
                            None => {
                                self.puppet_retry_us.insert(v.id, now_us + PUPPET_RETRY_US);
                                continue;
                            }
                        }
                    }
                };
                game.puppet_apply(id, &v.state, dt);
            }
        }
        crate::sixm::profile::lap(crate::sixm::profile::Part::Bodies, lap); // SixM
        out
    }

    /// Remote players that have a puppet now.
    pub fn puppet_count(&self) -> usize {
        self.puppets.len()
    }

    /// The local player's state as a revived-bot path line (`t x y z heading move`), for recording a
    /// real walk that follows the ground (`REVIVED_RECORD_PATH`). `None` outside the world.
    pub fn path_line(&self, t_s: f64) -> Option<String> {
        let l = self.local.filter(|_| self.in_world)?;
        Some(format!("{t_s:.2} {:.3} {:.3} {:.3} {:.4} {}", l.pos[0], l.pos[1], l.pos[2], l.heading, l.move_mode as u8))
    }

    /// The overlay's one-line HUD.
    pub fn hud(&self, version: &str) -> String {
        let mut s = format!("SixM {version} | {}", self.phase.name()); // SixM: name
        if let Some(p) = self.player_id {
            let others = self.names.keys().filter(|&&id| id != p).count();
            let _ = write!(s, " as #{p} | {others} other{}", if others == 1 { "" } else { "s" });
        }
        if let Some(r) = self.rtt_us {
            let _ = write!(s, " | {:.0} ms", r as f64 / 1000.0);
        }
        if let Some(c) = &self.closed {
            let _ = write!(s, " | {c}"); // SixM: the reason stays on the HUD after the alert fades
        }
        // SixM v0.3 (protocol 8): deferral progress and queue place while waiting; why a join was refused.
        match (self.phase, &self.connecting, &self.refused) {
            (Phase::Connecting, Some(c), _) => {
                let _ = write!(s, " | {c}");
            }
            (Phase::Refused, _, Some(r)) => {
                let _ = write!(s, " | {r}");
            }
            (Phase::Rejoining, ..) => {
                let _ = write!(s, " | in {} s", self.rejoin_in_s().unwrap_or(0));
            }
            _ => {}
        }
        s
    }

    /// One log line on where things stand.
    pub fn summary(&self) -> String {
        let mut s = format!(
            "{}{}, in world {}, sent {}, snapshots {}, rtt {}",
            self.phase.name(),
            self.player_id.map(|p| format!(" as #{p}")).unwrap_or_default(),
            self.in_world,
            self.states_sent,
            self.snapshots,
            self.rtt_us.map(|r| format!("{:.1} ms", r as f64 / 1000.0)).unwrap_or("-".into())
        );
        if let Some(l) = &self.local {
            let _ = write!(s, ", me at ({:.1}, {:.1}, {:.1}) heading {:.0} deg", l.pos[0], l.pos[1], l.pos[2], l.heading.to_degrees());
        }
        if self.shots_dropped > 0 {
            let _ = write!(s, ", local shots dropped {}", self.shots_dropped);
        }
        if self.hits_sent + self.hits_taken + self.hits_dropped > 0 {
            let _ = write!(
                s,
                ", hits sent {} taken {} (damage {}) dropped {}",
                self.hits_sent, self.hits_taken, self.damage_taken, self.hits_dropped
            );
        }
        if self.ambient.on {
            let a = &self.ambient;
            let _ = write!(s, ", ambient host #{} (sent {} in {} reports, received {})", a.host, a.entities_sent, a.reports_sent, a.entities_received);
            let _ = write!(s, ", ped outfits sent {} received {}", a.outfits_sent, a.outfits_received);
        }
        for v in &self.views {
            let _ = write!(
                s,
                "; {} at ({:.1}, {:.1}, {:.1}) {:.1} m {:?} screen {}",
                v.name,
                v.state.pos[0],
                v.state.pos[1],
                v.state.pos[2],
                v.dist,
                v.kind,
                v.screen.map(|p| format!("({:.3}, {:.3})", p[0], p[1])).unwrap_or("behind".into())
            );
        }
        s
    }

    /// The status file for the runner (JSON, written by the entry thread about once a second).
    pub fn status_json(&self, version: &str, budget: Option<&super::budget::BudgetReport>) -> String {
        let mut j = format!(
            "{{\"revived\":\"{version}\",\"phase\":\"{}\",\"player_id\":{},\"in_world\":{},\"states_sent\":{},\"snapshots\":{},\"rtt_ms\":{}",
            self.phase.name(),
            self.player_id.map_or("null".into(), |p| p.to_string()),
            self.in_world,
            self.states_sent,
            self.snapshots,
            self.rtt_us.map_or("null".into(), |r| format!("{:.2}", r as f64 / 1000.0)),
        );
        if let Some(r) = &self.refused {
            let _ = write!(j, ",\"refused\":\"{}\"", esc(r));
        }
        if let (Phase::Connecting, Some(c)) = (self.phase, &self.connecting) {
            let _ = write!(j, ",\"connecting\":\"{}\"", esc(c));
        }
        if let Some(c) = &self.closed {
            let _ = write!(j, ",\"closed\":\"{}\"", esc(c));
        }
        // SixM v0.2 (protocol 12): the routing bucket's map state as the server holds it.
        if !self.map.is_empty() {
            // What the game was asked to do, not what is seen: see docs/sixm/map-state.md.
            let (applied, waiting, problems) = map_rules::map(|m| (*m.want == self.map && m.applied(), m.waiting, m.problems.join("; ")));
            let _ = write!(j, ",\"map\":\"{}\",\"map_applied\":{applied},\"map_waiting\":{waiting}", esc(&self.map.summary()));
            if !problems.is_empty() {
                let _ = write!(j, ",\"map_problems\":\"{}\"", esc(&problems));
            }
        }
        match &self.local {
            Some(l) => {
                let _ = write!(j, ",\"me\":[{:.2},{:.2},{:.2}]", l.pos[0], l.pos[1], l.pos[2]);
            }
            None => j.push_str(",\"me\":null"),
        }
        // SixM: requested bodies, independent of delayed engine spawns and map visibility.
        if self.body_scope.reported() {
            let ids: Vec<_> = self.views.iter().filter(|v| self.body_scope.contains(v.id)).map(|v| v.id).collect();
            let _ = write!(j, ",\"body_scope\":{ids:?}");
        }
        j.push_str(",\"ghosts\":[");
        for (i, v) in self.views.iter().enumerate() {
            if i > 0 {
                j.push(',');
            }
            let _ = write!(
                j,
                "{{\"id\":{},\"name\":\"{}\",\"pos\":[{:.2},{:.2},{:.2}],\"dist\":{},\"kind\":\"{:?}\",\"screen\":{}}}",
                v.id,
                esc(&v.name),
                v.state.pos[0],
                v.state.pos[1],
                v.state.pos[2],
                if v.dist.is_finite() { format!("{:.2}", v.dist) } else { "null".into() },
                v.kind,
                v.screen.map_or("null".into(), |p| format!("[{:.4},{:.4}]", p[0], p[1]))
            );
        }
        j.push(']');
        if self.puppets_on {
            j.push_str(",\"puppets\":[");
            for (i, l) in self.puppet_lines.iter().enumerate() {
                if i > 0 {
                    j.push(',');
                }
                let _ = write!(j, "\"{}\"", esc(l));
            }
            j.push(']');
        }
        if let Some(b) = budget {
            let _ = write!(j, ",\"budget\":{{\"ticks\":{},\"avg_us\":{:.1},\"max_us\":{:.1},\"over\":{}}}", b.ticks, b.avg_us, b.max_us, b.over);
        }
        j.push('}');
        j
    }
}

/// SixM: what the game side holds of a session that ended: other players' things, and reports for that server which the
/// next one must not get. What the game reports only on a change it says again after a join (`STANCE_JOINS`).
fn forget_server() {
    use crate::game as g;
    fn empty<T: Default>(m: &std::sync::Mutex<T>) {
        if let Ok(mut m) = m.lock() {
            *m = T::default();
        }
    }
    empty(&g::REMOTE_OUTFITS);
    empty(&g::REMOTE_BACKS);
    empty(&g::REMOTE_SHOTS);
    empty(&g::REMOTE_HITS);
    empty(&g::BLASTS_OUT);
    empty(&g::PROJECTILES_IN);
    empty(&g::PVP_IN);
    empty(&g::WANTED_IN);
    empty(&g::OBJECTS_IN);
    empty(&g::VEHICLE_LOOK_IN);
    empty(&g::VEHICLE_STATUS_IN);
    empty(&g::AMBIENT_COMBAT_IN);
    empty(&g::AMBIENT_KILLS_IN);
    empty(&g::STANCE_OUT);
    empty(&g::CHAT_OUT);
    empty(&g::OBJECTS_OUT);
    empty(&g::VEHICLE_LOOK_OUT);
    empty(&g::VEHICLE_STATUS_OUT);
    empty(&g::AMBIENT_COMBAT_OUT);
    empty(&g::AMBIENT_KILLS_OUT);
    empty(&g::AMBIENT_OUTFITS_OUT);
    g::forget_stance(None);
}

fn push_join_alert(alerts: &mut Vec<String>, line: String) {
    const LIMIT: usize = 16;
    if alerts.len() >= LIMIT {
        alerts.drain(..=alerts.len() - LIMIT);
    }
    alerts.push(line);
}

/// SixM v0.3 (protocol 8): one line for a Connecting message: the scripts' text, then the queue place if queued.
pub fn connecting_line(text: &str, position: u16, queued: u16) -> String {
    match (text.is_empty(), position) {
        (_, 0) => text.to_string(),
        (true, p) => format!("in the queue: {p} of {queued}"),
        (false, p) => format!("{text} (in the queue: {p} of {queued})"),
    }
}

fn esc(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            c if (c as u32) < 0x20 => {
                let _ = write!(o, "\\u{:04x}", c as u32);
            }
            c => o.push(c),
        }
    }
    o
}

/// Most local shots sent per tick (B103); a tick is 16-50 ms, so this only bites on a backlog.
pub const MAX_SHOTS_PER_TICK: usize = 16;

/// B105: queues `shots` as `ToNet::Shot` when `send`, at most [`MAX_SHOTS_PER_TICK`]. Returns how many
/// were dropped.
fn queue_shots(shots: Vec<([f64; 3], [f32; 3], u32)>, send: bool, out: &mut Vec<ToNet>) -> u64 {
    let n = shots.len();
    if !send {
        return n as u64;
    }
    let keep = n.min(MAX_SHOTS_PER_TICK);
    out.extend(shots.into_iter().take(keep).map(|(origin, dir, weapon)| ToNet::Shot { origin, dir, weapon }));
    (n - keep) as u64
}

/// A local shot: origin, direction, weapon.
type LocalShot = ([f64; 3], [f32; 3], u32);

/// SixM v0.2: this tick's shots and hits, then the scripts' events. An ammo report among those leaves out the shots
/// already, and the server takes a shot off what it holds when it hears it: it must hear the shots first. Returns
/// (shots dropped, hits dropped, hits sent).
fn queue_ours(shots: Vec<LocalShot>, hits: Vec<(u8, u16, u32)>, scripts: Vec<Event>, me: Option<u8>, out: &mut Vec<ToNet>) -> (u64, u64, u64) {
    let shots = queue_shots(shots, me.is_some(), out);
    let before = out.len();
    let dropped = queue_hits(hits, me, out);
    let sent = (out.len() - before) as u64;
    out.extend(scripts.into_iter().map(ToNet::Raw));
    (shots, dropped, sent)
}

/// SixM v0.4: what blew up or was launched here, in our name, when joined as `me`.
fn queue_blasts(blasts: Vec<Event>, me: Option<u8>, out: &mut Vec<ToNet>) {
    let Some(me) = me else { return };
    out.extend(blasts.into_iter().map(|mut e| {
        if let Event::Explosion { owner, .. } = &mut e {
            *owner = u32::from(me);
        }
        ToNet::Raw(e)
    }));
}

/// SixM: the alert for a server's form that can't be shown; the console says why.
const NO_FORMS: &str = "This server asks you to fill in a form, which SixM can't show here";

/// B108: most hits sent per tick (the server allows 20/s, burst 30), and most kept for the game.
pub const MAX_HITS_PER_TICK: usize = 16;
const MAX_REMOTE_HITS: usize = 64;

/// B108: queues `hits` as `ToNet::Hit` when joined as `me`, at most [`MAX_HITS_PER_TICK`]; hits on
/// ourselves or with no damage are dropped. Returns how many were dropped.
fn queue_hits(hits: Vec<(u8, u16, u32)>, me: Option<u8>, out: &mut Vec<ToNet>) -> u64 {
    let n = hits.len();
    let Some(me) = me else { return n as u64 };
    let before = out.len();
    out.extend(
        hits.into_iter()
            .filter(|&(target, damage, _)| target != me && target != 0 && damage > 0)
            .take(MAX_HITS_PER_TICK)
            .map(|(target, damage, weapon)| ToNet::Hit { target, damage, weapon }),
    );
    (n - (out.len() - before)) as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::mock::MockGame;

    fn at(x: f64, y: f64) -> PlayerState {
        PlayerState { pos: [x, y, 0.0], ..Default::default() }
    }

    #[test]
    fn join_alerts_count_the_local_player_and_ignore_duplicate_joins() {
        let mut session = Session::new();
        session.on_net(FromNet::Joined { player_id: 1, players: vec![(2, "already here".into())] });
        let join = Event::Join { id: 3, name: "bot1".into() };
        session.on_net(FromNet::Event(join.clone()));
        session.on_net(FromNet::Event(join));
        assert_eq!(session.join_alerts, [
            "Connected  |  2/16 players",
            "bot1 connected  |  3/16 players",
        ]);
    }

    #[test]
    fn nothing_goes_out_before_joining_or_outside_the_world() {
        let mut s = Session::new();
        let mut g = MockGame::new();
        assert!(s.tick(&mut g, 0).is_empty());
        s.on_net(FromNet::Joined { player_id: 1, players: vec![] });
        let mut l = MockGame::loading();
        assert!(s.tick(&mut l, 1_000_000).is_empty());
        assert!(!s.in_world);
    }

    #[test]
    fn state_goes_out_at_20_hz() {
        let mut s = Session::new();
        let mut g = MockGame::new();
        s.on_net(FromNet::Joined { player_id: 1, players: vec![(2, "bot".into())] });
        let mut sent = 0;
        for f in 0..60u64 {
            g.advance(1.0 / 60.0);
            sent += s.tick(&mut g, f * 16_667).iter().filter(|m| matches!(m, ToNet::State(_))).count();
        }
        assert!((19..=21).contains(&sent), "{sent}");
    }

    #[test]
    fn server_clock_event_reaches_the_game_side_with_a_new_count() {
        // B115: The A100 hook. The only test that writes SERVER_CLOCK, so the count is ours.
        use std::sync::atomic::Ordering::Relaxed;
        let mut s = Session::new();
        let before = crate::game::SERVER_CLOCK.load(Relaxed) >> 16;
        assert_eq!(s.on_net(FromNet::Event(Event::Clock { minutes: 1439 })), None);
        let v = crate::game::SERVER_CLOCK.load(Relaxed);
        assert_eq!((v >> 16, v & 0xffff), (before + 1, 1439));
        // A bad value from a newer/buggy server stays a valid time of day.
        s.on_net(FromNet::Event(Event::Clock { minutes: 1440 + 5 }));
        let v = crate::game::SERVER_CLOCK.load(Relaxed);
        assert_eq!((v >> 16, v & 0xffff), (before + 2, 5));
    }

    #[test]
    fn ghosts_are_interpolated_named_projected_and_leave() {
        let mut s = Session::new();
        let mut g = MockGame::new();
        s.on_net(FromNet::Joined { player_id: 1, players: vec![(2, "bot".into())] });
        // Server clock = ours + 1 s.
        s.on_net(FromNet::Clock { offset_us: 1_000_000, rtt_us: 2_000 });
        let me = g.local_state().unwrap().pos;
        // The bot 10 m in front of the mock's chase camera, moving +x; a snapshot of mine is ignored.
        let ahead = |dx: f64| at(me[0] + dx, me[1] + 10.0);
        s.on_net(FromNet::Snapshot(vec![(2, 1_000_000, ahead(0.0)), (1, 1_000_000, at(0.0, 0.0))]));
        s.on_net(FromNet::Snapshot(vec![(2, 1_050_000, ahead(1.0))]));
        // Local 150 ms → server 1.15 s, drawn 100 ms behind = 1.05 s: the second snapshot.
        s.tick(&mut g, 125_000);
        assert_eq!(s.views.len(), 1);
        let v = &s.views[0];
        assert_eq!((v.id, v.name.as_str()), (2, "bot"));
        assert!((v.state.pos[0] - (me[0] + 0.5)).abs() < 1e-6, "{:?}", v.state.pos);
        assert!(v.dist > 5.0 && v.screen.is_some());
        let tag = v.tag.unwrap();
        assert!(tag[1] < v.screen.unwrap()[1], "tag above the feet");
        assert!(v.side > 0.5, "a bit right of centre: {}", v.side);
        assert_eq!(s.hud("0.0.4"), "SixM 0.0.4 | joined as #1 | 1 other | 2 ms"); // SixM: name
        let line = s.summary();
        assert!(line.contains("joined as #1") && line.contains("bot at"), "{line}");
        let json = s.status_json("0.0.2", None);
        assert!(json.contains("\"phase\":\"joined\"") && json.contains("\"name\":\"bot\""), "{json}");
        s.on_net(FromNet::Event(Event::Leave { id: 2 }));
        s.tick(&mut g, 200_000);
        assert!(s.views.is_empty());
    }

    #[test]
    fn side_works_behind_the_camera() {
        let g = MockGame::new();
        let cam = g.camera().unwrap();
        // The mock camera looks along +y from (0, -5, 2): +x is to the right.
        assert!(side_of(&cam, [3.0, 5.0, 0.0]) > 0.5);
        assert!(side_of(&cam, [-3.0, 5.0, 0.0]) < 0.5);
        assert!(cam.project([3.0, -20.0, 0.0]).is_none());
        assert!(side_of(&cam, [3.0, -20.0, 0.0]) > 0.5, "behind and to the right");
        assert!(side_of(&cam, [-3.0, -20.0, 0.0]) < 0.5);
    }

    #[test]
    fn puppets_follow_ghosts_only_when_on() {
        use crate::core::mock::Call;
        let mut s = Session::new();
        let mut g = MockGame::new();
        s.on_net(FromNet::Joined { player_id: 1, players: vec![(2, "bot".into())] });
        s.on_net(FromNet::Clock { offset_us: 0, rtt_us: 1 });
        s.on_net(FromNet::Snapshot(vec![(2, 0, at(0.0, 10.0))]));
        s.tick(&mut g, 200_000);
        assert_eq!(s.views.len(), 1);
        assert!(g.take_calls().iter().all(|c| !matches!(c, Call::PuppetCreate { .. })), "off by default");
        s.puppets_on = true;
        s.tick(&mut g, 216_000);
        s.tick(&mut g, 232_000);
        let calls = g.take_calls();
        assert_eq!(calls.iter().filter(|c| matches!(c, Call::PuppetCreate { .. })).count(), 1, "{calls:?}");
        assert_eq!(calls.iter().filter(|c| matches!(c, Call::PuppetApply { .. })).count(), 2, "{calls:?}");
        assert_eq!(s.puppet_count(), 1);
        s.on_net(FromNet::Event(Event::Leave { id: 2 }));
        s.tick(&mut g, 248_000);
        assert!(g.take_calls().iter().any(|c| matches!(c, Call::PuppetRemove { .. })));
        assert_eq!(s.puppet_count(), 0);
    }

    #[test]
    fn refused_and_closed() {
        let mut s = Session::new();
        s.on_net(FromNet::Refused { reason: RefuseReason::Password, text: "no".into() });
        assert_eq!(s.phase, Phase::Refused);
        assert!(s.status_json("v", None).contains("\"refused\":\"Password: no\""));
        assert_eq!(s.on_net(FromNet::Closed(Some(revived_net::CloseReason::Shutdown))).as_deref(), Some("session closed: the server shut down"));
        assert_eq!(s.phase, Phase::Closed);
        assert!(s.status_json("v", None).contains("\"closed\":\"the server shut down\""));
        assert_eq!(s.join_alerts, ["Disconnected  |  the server shut down"]);
        assert!(s.hud("v").ends_with("| closed | the server shut down"), "{}", s.hud("v"));
        let mut s = Session::new();
        s.on_net(FromNet::Closed(Some(revived_net::CloseReason::Silent)));
        assert!(s.status_json("v", None).contains("\"closed\":\"the server stopped answering for 10 s\""));
    }

    /// What the last server's players did, and what was still to be told to it, doesn't reach the next session.
    #[test]
    fn a_closed_session_leaves_nothing_for_the_next() {
        use crate::game as g;
        let mut s = Session::new();
        s.on_net(FromNet::Joined { player_id: 1, players: vec![] });
        // Far ids, as other tests use these too.
        g::REMOTE_OUTFITS.lock().unwrap().insert(201, vec![[1, 2]]);
        g::VEHICLE_STATUS_IN.lock().unwrap().push((201, 0, [1; 6]));
        g::WANTED_IN.lock().unwrap().push((201, 3));
        g::CHAT_OUT.lock().unwrap().push("for the last server".into());
        s.on_net(FromNet::Closed(Some(revived_net::CloseReason::Shutdown)));
        assert!(!g::REMOTE_OUTFITS.lock().unwrap().contains_key(&201));
        assert!(!g::VEHICLE_STATUS_IN.lock().unwrap().iter().any(|v| v.0 == 201));
        assert!(!g::WANTED_IN.lock().unwrap().iter().any(|v| v.0 == 201));
        assert!(!g::CHAT_OUT.lock().unwrap().iter().any(|l| l == "for the last server"));
    }

    #[test]
    fn the_way_back_counts_down_and_stops_only_when_the_key_is_held() {
        let mut s = Session::new();
        let mut g = MockGame::new();
        s.on_net(FromNet::Joined { player_id: 1, players: vec![] });
        s.on_net(FromNet::Closed(Some(revived_net::CloseReason::Silent)));
        s.on_net(FromNet::Rejoin(RejoinNews::Waiting { attempt: 1, at_us: 9_000_000 }));
        // Held since before the panel: doesn't count until let go.
        assert!(!s.hold_stop(true, 100_000) && !s.hold_stop(true, 1_400_000));
        assert!(s.tick(&mut g, 1_500_000).is_empty());
        assert_eq!(s.phase, Phase::Rejoining);
        let p = s.rejoin_panel().unwrap();
        assert_eq!((p.title.as_str(), p.line.as_str(), p.held), ("The server stopped answering for 10 s", "Rejoining in 8 s", 0.0));
        assert!(s.hud("v").ends_with("in 8 s"), "{}", s.hud("v"));
        assert!(s.status_json("v", None).contains("\"phase\":\"rejoining\""));
        s.hold_stop(false, 5_000_000);
        assert!(!s.hold_stop(true, 5_100_000));
        s.tick(&mut g, 5_600_000); // the real key is up
        assert!(!s.hold_stop(true, 5_700_000) && !s.hold_stop(true, 6_600_000));
        assert!(matches!(s.stop_step(true, 6_700_000), Some(ToNet::StopRejoin)));
        s.on_net(FromNet::Rejoin(RejoinNews::Trying { attempt: 1 }));
        assert_eq!(s.rejoin_panel().unwrap().line, "Rejoining now...");
        s.on_net(FromNet::Connecting { text: String::new(), position: 2, queued: 5 });
        assert_eq!(s.rejoin_panel().unwrap().line, "Rejoining: in the queue: 2 of 5");
        s.on_net(FromNet::Rejoin(RejoinNews::Waiting { attempt: 2, at_us: 20_000_000 }));
        assert!(s.rejoin_panel().unwrap().line.ends_with("(try 2)"));
        s.on_net(FromNet::Rejoin(RejoinNews::Over("you stopped rejoining".into())));
        assert_eq!((s.phase, s.rejoin_panel()), (Phase::Closed, None));
        assert!(s.hud("v").contains("stopped answering") && s.hud("v").contains("you stopped rejoining"));
        assert!(!s.hold_stop(true, 30_000_000));
    }

    #[test]
    fn connecting_progress_then_refusal_reach_the_hud_and_alerts() {
        let mut s = Session::new();
        let line = s.on_net(FromNet::Connecting { text: "Checking your whitelist".into(), position: 0, queued: 0 });
        assert_eq!(line.as_deref(), Some("connecting: Checking your whitelist"));
        assert!(s.hud("v").ends_with("| connecting | Checking your whitelist"), "{}", s.hud("v"));
        s.on_net(FromNet::Connecting { text: "Waiting for a slot".into(), position: 2, queued: 5 });
        assert!(s.status_json("v", None).contains("\"connecting\":\"Waiting for a slot (in the queue: 2 of 5)\""));
        s.on_net(FromNet::Refused { reason: RefuseReason::Rejected, text: "You are not on the list".into() });
        assert!(s.hud("v").ends_with("| refused | Rejected: You are not on the list"), "{}", s.hud("v"));
        assert!(!s.status_json("v", None).contains("\"connecting\""));
        assert_eq!(s.join_alerts.last().map(String::as_str), Some("Refused  |  You are not on the list"));
        assert_eq!(connecting_line("", 1, 1), "in the queue: 1 of 1");
    }

    /// Off Windows there is no browser: the page is asked for, and the player hears that it can't be shown.
    #[test]
    #[cfg(not(windows))]
    fn a_servers_form_is_shown_only_while_joining() {
        let _one = crate::sixm::scripts::tests::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = Session::new();
        s.scripts = Some(crate::sixm::scripts::Scripts::new(None));
        let views = |s: &Session| s.scripts.as_ref().unwrap().nui_views();
        let card = || FromNet::Card(Some((1, r#"{"type":"AdaptiveCard"}"#.into())));
        assert!(s.on_net(card()).is_some());
        assert_eq!(views(&s), ["join.card"]);
        for end in [FromNet::Refused { reason: RefuseReason::Rejected, text: "no".into() }, FromNet::Joined { player_id: 1, players: vec![] }] {
            s.phase = Phase::Connecting;
            s.on_net(card());
            s.on_net(end);
            assert!(views(&s).is_empty());
            assert!(s.on_net(card()).is_none(), "too late");
            assert!(views(&s).is_empty());
        }
        s.phase = Phase::Connecting;
        s.on_net(card());
        let mut g = MockGame::new();
        (g.in_world, g.local) = (true, Some(PlayerState::default()));
        for t in 1..4 {
            s.tick(&mut g, t * 100_000);
        }
        assert!(s.join_alerts.iter().any(|a| a == NO_FORMS), "{:?}", s.join_alerts);
    }

    #[test]
    fn join_history_is_bounded_and_drops_stale_progress() {
        let mut s = Session::new();
        for n in 0..40 {
            s.on_net(FromNet::Connecting { text: format!("wait {n}"), position: 0, queued: 0 });
            assert!(s.join_alerts.len() <= 16);
        }
        assert_eq!(s.join_alerts[0], "Connecting  |  wait 24");
        assert!(s.on_net(FromNet::Connecting { text: "wait 39".into(), position: 0, queued: 0 }).is_none());
        for n in 0..40 {
            s.on_net(FromNet::Refused { reason: RefuseReason::Rejected, text: format!("reason {n}") });
            assert!(s.join_alerts.len() <= 16);
        }
        assert_eq!(s.join_alerts.len(), 16);
        assert_eq!(s.join_alerts[0], "Refused  |  reason 24");
        assert_eq!(s.join_alerts[15], "Refused  |  reason 39");
        assert!(s.on_net(FromNet::Connecting { text: "late".into(), position: 1, queued: 2 }).is_none());
        assert!(s.connecting.is_none());
        assert!(s.hud("v").ends_with("Rejected: reason 39"));
    }

    #[test]
    fn queue_status_escapes_text_and_resets_after_close_and_join() {
        let mut s = Session::new();
        let text = "café \"A\"\\B\n";
        s.on_net(FromNet::Connecting { text: text.into(), position: 2, queued: 3 });
        assert!(s.status_json("v", None).contains(r#""connecting":"café \"A\"\\B\u000a (in the queue: 2 of 3)""#));
        s.on_net(FromNet::Closed(None));
        assert!(s.connecting.is_none());
        assert_eq!(s.join_alerts, ["Disconnected  |  no network socket"]);
        assert!(!s.status_json("v", None).contains("\"connecting\":"));
        s.on_net(FromNet::Joined { player_id: 1, players: vec![] });
        assert!(s.closed.is_none());
        assert!(!s.hud("v").contains("socket"));
        assert_eq!(s.join_alerts, ["Connected  |  1/16 players"]);
        let mut s = Session::new();
        s.on_net(FromNet::Refused { reason: RefuseReason::Rejected, text: text.into() });
        assert!(s.status_json("v", None).contains(r#""refused":"Rejected: café \"A\"\\B\u000a""#));
        s.on_net(FromNet::Closed(None));
        assert!(s.refused.is_none());
        assert!(!s.status_json("v", None).contains("\"refused\":"));
    }

    /// SixM v0.2 (protocol 12): the bucket's map state is held, shown in the status file (not applied while the game
    /// side hasn't taken it in), emptied by a bucket move, by a new session and when the session ends.
    #[test]
    fn map_state_is_held_shown_and_reset() {
        let mut s = Session::new();
        s.on_net(FromNet::Joined { player_id: 1, players: vec![] });
        assert!(!s.status_json("v", None).contains("\"map\""));
        let line = s.on_net(FromNet::Event(Event::MapIpl { name: "hei_carrier".into(), state: 1 }));
        assert!(line.unwrap().contains("map state received"));
        assert!(s.on_net(FromNet::Event(Event::MapDoor { hash: 1, model: 2, pos: [0.0; 3], state: 1, ratio: None })).is_none());
        let j = s.status_json("v", None);
        assert!(j.contains("\"map\":\"ipls=1 sets=0 doors=1 digest=") && j.contains("\"map_applied\":false"), "{j}");
        s.on_net(FromNet::Event(Event::MapReset));
        assert!(s.map.is_empty());
        for end in [FromNet::Joined { player_id: 1, players: vec![] }, FromNet::Closed(None)] {
            s.on_net(FromNet::Event(Event::MapIpl { name: "a".into(), state: 2 }));
            assert!(!s.map.is_empty());
            s.on_net(end);
            assert!(s.map.is_empty());
        }
    }

    #[test]
    fn admission_replaces_queue_alerts_and_ignores_delayed_progress() {
        let mut s = Session::new();
        s.on_net(FromNet::Connecting { text: String::new(), position: 1, queued: 3 });
        assert!(s.hud("v").ends_with("in the queue: 1 of 3"));
        s.on_net(FromNet::Joined { player_id: 1, players: vec![] });
        assert!(s.on_net(FromNet::Connecting { text: "late".into(), position: 1, queued: 2 }).is_none());
        assert!(s.connecting.is_none());
        assert_eq!(s.join_alerts, ["Connected  |  1/16 players"]);
        assert!(!s.status_json("v", None).contains("\"connecting\":"));
        assert!(!s.hud("v").contains("queue"));
    }

    #[test]
    fn successive_identical_refusal_alerts_are_collapsed() {
        let mut s = Session::new();
        for _ in 0..20 {
            s.on_net(FromNet::Refused { reason: RefuseReason::Rejected, text: "Wait".into() });
        }
        assert_eq!(s.join_alerts, ["Refused  |  Wait"]);
        s.on_net(FromNet::Refused { reason: RefuseReason::Password, text: "Wait".into() });
        assert!(s.hud("v").ends_with("Password: Wait"));
        assert_eq!(s.join_alerts.len(), 1);
        for text in ["Retry", "Wait"] {
            s.on_net(FromNet::Refused { reason: RefuseReason::Rejected, text: text.into() });
        }
        assert_eq!(s.join_alerts, ["Refused  |  Wait", "Refused  |  Retry", "Refused  |  Wait"]);
    }

    #[test]
    fn json_escapes() {
        assert_eq!(esc("a\"b\\c\n"), "a\\\"b\\\\c\\u000a");
    }

    #[test]
    fn local_shots_go_out_only_when_joined_and_capped() {
        let shot = ([1.0, 2.0, 3.0], [0.0, 1.0, 0.0], 7u32);
        let mut out = Vec::new();
        assert_eq!(queue_shots(vec![shot; 3], false, &mut out), 3, "not joined: all dropped");
        assert!(out.is_empty());
        assert_eq!(queue_shots(vec![shot; 2], true, &mut out), 0);
        assert_eq!(out.len(), 2);
        assert!(matches!(out[0], ToNet::Shot { weapon: 7, .. }));
        out.clear();
        assert_eq!(queue_shots(vec![shot; MAX_SHOTS_PER_TICK + 4], true, &mut out), 4, "backlog over the cap");
        assert_eq!(out.len(), MAX_SHOTS_PER_TICK);
    }

    #[test]
    fn shots_and_hits_go_out_before_the_ammo_report_that_leaves_them_out() {
        let report = Event::Loadout { rev: 0, current: 7, weapons: vec![(7, 29)] };
        let mut out = Vec::new();
        let r = queue_ours(vec![([1.0; 3], [0.0, 1.0, 0.0], 7)], vec![(2, 30, 7)], vec![report.clone()], Some(1), &mut out);
        assert_eq!(r, (0, 0, 1));
        assert!(matches!(&out[..], [ToNet::Shot { .. }, ToNet::Hit { .. }, ToNet::Raw(e)] if *e == report), "{out:?}");
        out.clear();
        assert_eq!(queue_ours(vec![([1.0; 3], [0.0, 1.0, 0.0], 7)], vec![(2, 30, 7)], vec![report], None, &mut out), (1, 1, 0));
        assert_eq!(out.len(), 1, "scripts' events go out all the same");
    }

    #[test]
    fn local_hits_go_out_only_when_joined_skip_self_and_are_capped() {
        let mut out = Vec::new();
        assert_eq!(queue_hits(vec![(2, 30, 7); 3], None, &mut out), 3, "not joined: all dropped");
        assert!(out.is_empty());
        assert_eq!(queue_hits(vec![(2, 30, 7), (1, 30, 7), (3, 0, 7), (0, 5, 7), (4, 12, 8)], Some(1), &mut out), 3, "self, zero damage, id 0");
        assert_eq!(out, vec![ToNet::Hit { target: 2, damage: 30, weapon: 7 }, ToNet::Hit { target: 4, damage: 12, weapon: 8 }]);
        out.clear();
        assert_eq!(queue_hits(vec![(2, 1, 7); MAX_HITS_PER_TICK + 5], Some(1), &mut out), 5, "backlog over the cap");
        assert_eq!(out.len(), MAX_HITS_PER_TICK);
    }

    /// Tests that use `REMOTE_HITS` run one at a time.
    static HITS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn hits_on_us_reach_the_game() {
        let _hits = HITS.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = Session::new();
        s.on_net(FromNet::Joined { player_id: 1, players: vec![(2, "shooter".into())] });
        crate::game::REMOTE_HITS.lock().unwrap().clear();
        s.on_net(FromNet::Event(Event::Hit { id: 2, target: 1, damage: 40, weapon: 0, component: 0, flags: 0, time_ms: 0 }));
        s.on_net(FromNet::Event(Event::Hit { id: 2, target: 1, damage: 25, weapon: 0, component: 0, flags: 0, time_ms: 0 }));
        assert_eq!((s.hits_taken, s.damage_taken), (2, 65));
        let q: Vec<(u8, u16)> = std::mem::take(&mut *crate::game::REMOTE_HITS.lock().unwrap());
        assert_eq!(q, vec![(2, 40), (2, 25)]);
        assert!(s.summary().contains("hits sent 0 taken 2 (damage 65) dropped 0"));
    }

    #[test]
    fn explosions_and_projectiles_go_out_in_our_name_only_when_joined() {
        let boom = |owner| Event::Explosion { id: 0, kind: 2, pos: [1.0, 2.0, 3.0], scale: 1.0, shake: 1.0, flags: 1, owner };
        let throw = Event::Projectile { id: 0, weapon: 9, model: 10, origin: [1.0, 2.0, 3.0], vel: [0.0, 20.0, 5.0] };
        let mut out = Vec::new();
        queue_blasts(vec![throw.clone(), boom(0)], None, &mut out);
        assert_eq!(out, []);
        queue_blasts(vec![throw.clone(), boom(0)], Some(5), &mut out);
        assert_eq!(out, [ToNet::Raw(throw), ToNet::Raw(boom(5))]);
    }

    #[test]
    fn others_projectiles_reach_the_game() {
        let _one = HITS.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = Session::new();
        s.on_net(FromNet::Joined { player_id: 5, players: vec![(2, "thrower".into())] });
        crate::game::PROJECTILES_IN.lock().unwrap().clear();
        s.on_net(FromNet::Event(Event::Projectile { id: 2, weapon: 9, model: 10, origin: [1.0, 2.0, 3.0], vel: [0.0, 20.0, 5.0] }));
        let launch = crate::sixm::throws::Launch { weapon: 9, model: 10, pos: [1.0, 2.0, 3.0], vel: [0.0, 20.0, 5.0] };
        assert_eq!(std::mem::take(&mut *crate::game::PROJECTILES_IN.lock().unwrap()), [(2, launch)]);
    }

    /// SixM v0.2: once the game shows the server's health, states carry it on the server's scale after saying so, and a
    /// hit only names the shooter.
    #[test]
    fn the_servers_health_goes_back_in_our_states_and_hits_take_nothing_twice() {
        use crate::sixm::game_bridge as bridge;
        let _one = crate::sixm::scripts::tests::SERIAL.lock().unwrap_or_else(|e| e.into_inner());
        let _hits = HITS.lock().unwrap_or_else(|e| e.into_inner());
        let mut s = Session::new();
        s.scripts = Some(crate::sixm::scripts::Scripts::new(None));
        s.on_net(FromNet::Joined { player_id: 1, players: vec![(2, "shooter".into())] });
        s.on_net(FromNet::Event(Event::Health { id: 1, health: 120, armor: 30, rev: 4 }));
        let body = sixm_lua_client::LocalBody { health: 60.0, max_health: 100.0, ..Default::default() };
        *bridge::SNAPSHOT.lock().unwrap() = Some(std::sync::Arc::new(bridge::Snapshot { body: Some(body), ..Default::default() }));
        let out = s.tick(&mut MockGame::new(), 1_000_000);
        let i = out.iter().position(|m| *m == ToNet::HealthApplied(4)).expect("said first");
        assert_eq!(out[i + 1], ToNet::OrdersDone(0), "none of the server's orders yet");
        assert!(matches!(&out[i + 2], ToNet::State(p) if (p.health, p.armor) == (120, 30)), "{:?}", out[i + 2]);
        crate::game::REMOTE_HITS.lock().unwrap().clear();
        s.on_net(FromNet::Event(Event::Hit { id: 2, target: 1, damage: 40, weapon: 0, component: 0, flags: 0, time_ms: 0 }));
        assert_eq!(std::mem::take(&mut *crate::game::REMOTE_HITS.lock().unwrap()), [(2, 0)]);
        *bridge::SNAPSHOT.lock().unwrap() = None;
        bridge::ACTIVE.store(false, std::sync::atomic::Ordering::Relaxed);
    }

    fn car(key: u16) -> AmbientEntity {
        AmbientEntity { key, rot: [0.0, 0.0, 0.0, 1.0], ..Default::default() }
    }

    /// SixM v0.2 (protocol 25): our long guns go out when they change and again to a new session; others' are kept until
    /// they leave.
    #[test]
    fn back_weapons_go_out_on_change_and_others_are_kept() {
        let mut s = Session::new();
        let mut g = MockGame::new();
        let sent = |out: Vec<ToNet>| out.into_iter().filter_map(|m| if let ToNet::BackWeapons(w) = m { Some(w) } else { None }).collect::<Vec<_>>();
        let hold = |w: &[u32]| *crate::game::LOCAL_BACK.lock().unwrap() = w.to_vec();
        s.on_net(FromNet::Joined { player_id: 1, players: vec![] });
        assert!(sent(s.tick(&mut g, 10_000)).is_empty(), "nothing carried, nothing said");
        hold(&[7, 9]);
        assert_eq!(sent(s.tick(&mut g, 20_000)), [vec![7, 9]]);
        assert!(sent(s.tick(&mut g, 30_000)).is_empty());
        s.on_net(FromNet::Joined { player_id: 1, players: vec![] });
        assert_eq!(sent(s.tick(&mut g, 40_000)), [vec![7, 9]], "a new session starts with none");
        hold(&[]);
        assert_eq!(sent(s.tick(&mut g, 50_000)), [Vec::<u32>::new()]);
        // Another test's join may clear the shared map in between, so try again.
        assert!((0..100).any(|_| {
            s.on_net(FromNet::Event(Event::BackWeapons { id: 201, weapons: vec![5] }));
            crate::game::REMOTE_BACKS.lock().unwrap().get(&201) == Some(&vec![5])
        }));
        s.on_net(FromNet::Event(Event::Leave { id: 201 }));
        assert_eq!(crate::game::REMOTE_BACKS.lock().unwrap().get(&201), None);
    }

    /// B111: the ambient outfit queues are process-wide statics; tests that touch them take turns.
    static AMBIENT_STATICS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn ambient_outfits_go_out_as_host_and_reach_the_game_after_a_host_change() {
        let _turn = AMBIENT_STATICS.lock().unwrap_or_else(|e| e.into_inner());
        crate::game::AMBIENT_OUTFITS_IN.lock().unwrap().clear();
        let mut s = Session::new();
        s.ambient.on = true;
        let mut g = MockGame::new();
        s.on_net(FromNet::Joined { player_id: 1, players: vec![] });
        s.on_net(FromNet::Event(Event::AmbientHost { id: 1 }));
        crate::game::AMBIENT_OUTFITS_OUT.lock().unwrap().extend((0..10u16).map(|k| (k, vec![[k as u32, 0]])));
        let sent = |out: &[ToNet]| out.iter().filter(|m| matches!(m, ToNet::AmbientOutfit { .. })).count();
        assert_eq!(sent(&s.tick(&mut g, 10_000)), MAX_AMBIENT_OUTFITS_PER_TICK, "a few per tick");
        assert_eq!(sent(&s.tick(&mut g, 20_000)), 2, "then the rest");
        // #2 takes over, and its first outfits arrive in the same batch as the AmbientHost event.
        s.on_net(FromNet::Event(Event::AmbientHost { id: 2 }));
        s.on_net(FromNet::Event(Event::AmbientOutfit { key: 7, items: vec![[1, 2]] }));
        crate::game::AMBIENT_OUTFITS_IN.lock().unwrap().insert(99, vec![]); // stale, from host #1's time
        s.tick(&mut g, 30_000);
        let inn = crate::game::AMBIENT_OUTFITS_IN.lock().unwrap().clone();
        assert_eq!(inn.get(&7), Some(&vec![[1, 2]]), "{inn:?}");
        assert!(s.summary().contains("ped outfits sent 10 received 1"), "{}", s.summary());
        // Not the host: our game's captures aren't sent.
        crate::game::AMBIENT_OUTFITS_OUT.lock().unwrap().push((3, vec![]));
        assert_eq!(sent(&s.tick(&mut g, 40_000)), 0);
        crate::game::AMBIENT_OUTFITS_OUT.lock().unwrap().clear();
        crate::game::AMBIENT_OUTFITS_IN.lock().unwrap().clear();
    }

    #[test]
    fn ambient_host_offers_once_reports_at_10_hz_and_hears_handover() {
        let _turn = AMBIENT_STATICS.lock().unwrap_or_else(|e| e.into_inner());
        use crate::core::mock::Call;
        let mut s = Session::new();
        s.ambient.on = true;
        let mut g = MockGame::new();
        g.ambient = (0..MAX_AMBIENT_REPORT as u16 + 24).map(car).collect();
        assert!(!s.tick(&mut g, 0).iter().any(|m| matches!(m, ToNet::AmbientOffer(_))), "not joined yet");
        s.on_net(FromNet::Joined { player_id: 1, players: vec![] });
        let out = s.tick(&mut g, 10_000);
        assert_eq!(out.iter().filter(|m| matches!(m, ToNet::AmbientOffer(true))).count(), 1);
        assert!(!s.tick(&mut g, 20_000).iter().any(|m| matches!(m, ToNet::AmbientOffer(_))), "once per join");
        // The server picks us.
        s.on_net(FromNet::Event(Event::AmbientHost { id: 1 }));
        let mut reports = 0;
        for t in (100_000..1_100_000).step_by(16_000) {
            for m in s.tick(&mut g, t) {
                if let ToNet::Ambient(v) = m {
                    assert_eq!(v.len(), MAX_AMBIENT_REPORT, "capped");
                    reports += 1;
                }
            }
        }
        assert_eq!(reports, 9, "every 100 ms, on a 16 ms tick: 9 in 1 s");
        assert!(g.calls.contains(&Call::AmbientHost { host: 1, is_me: true }));
        // Handover to #2: we stop reporting and pass #2's relays to the game.
        s.on_net(FromNet::Event(Event::AmbientHost { id: 2 }));
        s.on_net(FromNet::Ambient { server_time_us: 5, entities: vec![car(1), car(2)] });
        let out = s.tick(&mut g, 2_000_000);
        assert!(!out.iter().any(|m| matches!(m, ToNet::Ambient(_))));
        assert!(g.calls.contains(&Call::AmbientHost { host: 2, is_me: false }));
        assert_eq!(g.ambient_seen.len(), 2);
        // A new session: offer again, host unknown until the server says.
        s.on_net(FromNet::Joined { player_id: 3, players: vec![] });
        let out = s.tick(&mut g, 2_100_000);
        assert!(out.iter().any(|m| matches!(m, ToNet::AmbientOffer(true))));
        assert!(g.calls.ends_with(&[Call::AmbientHost { host: 0, is_me: false }]));
    }

    #[test]
    fn ambient_off_sends_nothing_and_ignores_relays() {
        let mut s = Session::new();
        let mut g = MockGame::new();
        g.ambient = vec![car(1)];
        s.on_net(FromNet::Joined { player_id: 1, players: vec![] });
        s.on_net(FromNet::Event(Event::AmbientHost { id: 1 }));
        s.on_net(FromNet::Ambient { server_time_us: 1, entities: vec![car(2)] });
        for t in (0..1_000_000).step_by(16_000) {
            assert!(!s.tick(&mut g, t).iter().any(|m| matches!(m, ToNet::Ambient(_) | ToNet::AmbientOffer(_))));
        }
        assert!(g.ambient_seen.is_empty());
    }

    #[test]
    fn population_off_reaches_the_game_even_with_ambient_sync_off() {
        use crate::core::mock::Call;
        use revived_net::proto::AMBIENT_POPULATION_OFF as OFF;
        let mut s = Session::new();
        let mut g = MockGame::new();
        s.on_net(FromNet::Joined { player_id: 1, players: vec![] });
        // Another player hosting means nothing to a client outside ambient sync.
        s.on_net(FromNet::Event(Event::AmbientHost { id: 2 }));
        s.tick(&mut g, 10_000);
        assert!(!g.calls.iter().any(|c| matches!(c, Call::AmbientHost { .. })));
        // The server turns population off: the game suppresses its own; on again, it gets it back.
        s.on_net(FromNet::Event(Event::AmbientHost { id: OFF }));
        s.tick(&mut g, 20_000);
        assert!(g.calls.ends_with(&[Call::AmbientHost { host: OFF, is_me: false }]));
        s.on_net(FromNet::Event(Event::AmbientHost { id: 0 }));
        s.tick(&mut g, 30_000);
        assert!(g.calls.ends_with(&[Call::AmbientHost { host: 0, is_me: false }]));
        let n = g.calls.len();
        s.on_net(FromNet::Event(Event::AmbientHost { id: 2 }));
        s.tick(&mut g, 40_000);
        assert_eq!(g.calls.len(), n);
    }
}
