//! `ClientLink`: the client side of a session (Hello → Challenge → AuthChallenge → AuthProof → Welcome, then State, Ping and
//! events). No I/O and no clock: the caller passes times in µs and sends the packets it returns.
//! Shared by revived-bot and the client DLL's net thread.

use revived_proto::{password_hash, AmbientEntity, EntityWrite, Event, Header, Message, Packet, PlayerState, RefuseReason, SnapshotEntry, MAX_AMBIENT_PER_MSG, MAX_WRITES_PER_MSG};

use crate::baseline::HeardStates;
use revived_proto::mods::{ModEntry, MAX_MODS, MAX_MODS_PER_MSG};

use crate::{ClockSync, Connection};

/// Hello is resent this often until the server answers.
pub const HELLO_RESEND_US: u64 = 500_000;
/// A Ping goes out this often once joined (docs/protocol.md kind 7).
pub const PING_EVERY_US: u64 = 1_000_000;
/// Give up on a server silent this long (joining or joined).
pub const SERVER_TIMEOUT_US: u64 = 10_000_000;

#[derive(Clone, Debug)]
pub struct ClientConfig {
    pub name: String,
    /// Empty when the server has no password.
    pub password: String,
    /// ReVIved version, `[0, milestone, n]`.
    pub version: [u16; 3],
    /// SHA-256 of the title exe (larp.exe), for the server's build check.
    pub exe_sha256: [u8; 32],
    /// SixM v0.3: who this player is. Signs the server's challenge; the server derives the player's `sixm:`
    /// identifier from it.
    pub identity: crate::Identity,
    /// SixM (protocol 29): what this player's game runs on.
    pub game_host: revived_proto::host::HostInfo,
}

#[derive(Clone, Debug, PartialEq)]
pub enum LinkState {
    Connecting,
    Joined { player_id: u8 },
    Refused { reason: RefuseReason, text: String },
    /// Server said Bye, or went silent for `SERVER_TIMEOUT_US`.
    Closed,
}

/// What the caller should act on after `receive` or `poll`.
#[derive(Clone, Debug, PartialEq)]
pub enum LinkEvent {
    Joined { player_id: u8, players: Vec<(u8, String)> },
    Refused { reason: RefuseReason, text: String },
    /// SixM v0.3 (protocol 8): the server accepted our identity and is still deciding: its scripts' progress text
    /// (FiveM's deferrals), and our place in its join queue (`position` 1 = next; both 0 while not queued). Sent
    /// only when something changed since the last one passed on.
    Connecting { text: String, position: u16, queued: u16 },
    /// SixM (protocol 39): a script's card to show while we wait, `None`: no more. Answer it with
    /// [`ClientLink::answer_card`]. Joining, a refusal or the end of the link takes it away too, without this.
    Card(Option<(u32, String)>),
    /// SixM v0.5 (protocol 19): the server has a client mod policy and waits for the mods loaded in our game: give
    /// them with [`ClientLink::set_mods`]. Repeated until then.
    ModsWanted,
    /// Other players' states. The server splits one tick into batches of up to 7 players, so a
    /// snapshot can be passed on out of order: each entry is kept only if it is newer
    /// (`server_time_us`) than anything already passed on for that player (B97). Per player, times
    /// only go forward.
    Snapshot { server_time_us: u64, players: Vec<SnapshotEntry> },
    Event(Event),
    /// B99: the ambient host's vehicles and peds near us, one message of a relay (a relay can take
    /// several). Messages from an older relay than one already passed on are dropped.
    Ambient { server_time_us: u64, entities: Vec<AmbientEntity> },
    /// SixM v0.2: owner writes of network entities, relayed by the server. Apply them through
    /// [`crate::netview::NetView`], which drops stale ones.
    Entities { server_time_us: u64, writes: Vec<EntityWrite> },
    Closed(CloseReason),
    /// SixM v0.3 (protocol 9): one voice frame of player `speaker`, not stale (its generation and our epoch are
    /// current, and it isn't from a player who left). `mode` is how to play it
    /// ([`revived_proto::voice::voice_mode`]), `range_m` where a proximity frame fades out; `seq` counts the
    /// speaker's frames.
    Voice { speaker: u8, mode: u8, range_m: f32, seq: u16, frame: Vec<u8> },
}

/// Why the server side of a session ended, so callers can tell a shutdown from a lost connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseReason {
    /// The server said Bye because it is stopping (`bye::SHUTDOWN`).
    Shutdown,
    /// SixM v0.5: the server removed this player (`bye::KICKED`): kicked, banned or dropped by a script. The reason
    /// arrived just before as a server chat line.
    Removed,
    /// The server said Bye with another reason (an older or newer server's code).
    Ended { reason: u8 },
    /// Nothing heard for `SERVER_TIMEOUT_US`: the server or the network went away.
    Silent,
}

impl CloseReason {
    pub fn from_bye(reason: u8) -> Self {
        match reason {
            revived_proto::bye::SHUTDOWN => Self::Shutdown,
            revived_proto::bye::KICKED => Self::Removed,
            reason => Self::Ended { reason },
        }
    }
}

impl std::fmt::Display for CloseReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Shutdown => f.write_str("the server shut down"),
            Self::Removed => f.write_str("the server removed you (see its last chat line for why)"),
            Self::Ended { reason } => write!(f, "the server ended the session (reason {reason})"),
            Self::Silent => write!(f, "the server stopped answering for {} s", SERVER_TIMEOUT_US / 1_000_000),
        }
    }
}

#[derive(Clone, Copy, Default)]
enum PeerSample {
    #[default]
    Unseen,
    Seen(u64),
    Departed,
    Rejoined(u64),
}

pub struct ClientLink {
    cfg: ClientConfig,
    state: LinkState,
    salt: Option<[u8; 16]>,
    /// SixM v0.3: the server's scope and our signed answer to its newest AuthChallenge. While set, the
    /// answer is resent instead of the Hello until Welcome.
    proof: Option<([u8; 32], Packet)>,
    conn: Connection,
    /// SixM (protocol 27): the encrypted channel the server's packets come in on. The password hash and the identity
    /// proof cover it.
    channel: revived_proto::ChannelId,
    clock: ClockSync,
    last_hello_us: Option<u64>,
    last_ping_us: Option<u64>,
    last_heard_us: Option<u64>,
    started_us: Option<u64>,
    peers: [PeerSample; 256],
    retired: std::collections::VecDeque<u32>,
    /// `time_us` of the newest Ambient relay passed on (B99).
    ambient_time: Option<u64>,
    /// SixM v0.3 (protocol 8): the last progress passed on as [`LinkEvent::Connecting`].
    progress: Option<(String, u16, u16)>,
    /// SixM (protocol 39): the card shown, and the number of the one passed on last.
    card: revived_proto::card::CardIn,
    card_told: Option<u32>,
    /// SixM v0.5 (protocol 19): our game's mods once known, and the nonce of the server's request for them.
    mods: Option<Vec<ModEntry>>,
    mods_asked: Option<[u8; 32]>,
    /// SixM v0.2 (protocol 7): the newest `Event::Health` revision the game applied ([`ClientLink::health_applied`]),
    /// sent with every state.
    health_rev: Option<u8>,
    /// SixM v0.4 (protocol 31): the newest order behind our game.
    order_rev: u16,
    /// The newest order received in this session.
    order_seen: u16,
    /// SixM v0.3 (protocol 9): per speaker, the oldest voice generation still current (from `VoiceEnd`), and our
    /// own receiver epoch. Frames older than either are dropped and counted in `voice_stale`.
    voice_gen: [Option<u8>; 256],
    voice_epoch: u8,
    pub voice_stale: u64,
    /// SixM v0.2 (protocol 20): the states snapshot deltas refer to, for this session.
    heard: HeardStates,
    /// Snapshot packets dropped because a state they build on is missing. The server only builds on states we
    /// acknowledged, so this stays 0 (but for a copy delayed so long that it would be dropped as stale anyway).
    pub snapshots_unresolved: u64,
    /// SixM v0.3 (protocol 22): the server's player limit and how many players already in were left out of the
    /// Welcome roster, from the newest Welcome. `roster_more` counts down as their reliable `Join`s arrive.
    max_players: u8,
    roster_more: u8,
}

/// SixM v0.3: whether wrapping counter `v` is older than `floor` (within half the range).
fn older(v: u8, floor: u8) -> bool {
    v.wrapping_sub(floor) >= 128
}

impl ClientLink {
    pub fn new(cfg: ClientConfig) -> Self {
        Self {
            cfg,
            state: LinkState::Connecting,
            salt: None,
            proof: None,
            conn: Connection::new(0),
            channel: Default::default(),
            clock: ClockSync::new(),
            last_hello_us: None,
            last_ping_us: None,
            last_heard_us: None,
            started_us: None,
            peers: [PeerSample::Unseen; 256],
            retired: Default::default(),
            ambient_time: None,
            progress: None,
            card: Default::default(),
            card_told: None,
            mods: None,
            mods_asked: None,
            health_rev: None,
            order_rev: 0,
            order_seen: 0,
            voice_gen: [None; 256],
            voice_epoch: 0,
            voice_stale: 0,
            heard: HeardStates::default(),
            snapshots_unresolved: 0,
            max_players: 0,
            roster_more: 0,
        }
    }

    /// SixM v0.3 (protocol 22): the server's player limit from its Welcome (0 before one).
    pub fn max_players(&self) -> u8 {
        self.max_players
    }

    /// SixM v0.3 (protocol 22): players already in when we joined whose reliable `Join` has not arrived yet. While
    /// it is above 0 the roster from the Welcome and the `Join`s so far is not yet complete.
    pub fn roster_pending(&self) -> u8 {
        self.roster_more
    }

    /// SixM v0.2 (protocol 7): the game has set its own health and armor to those of the `Event::Health` with
    /// revision `rev`. From now on states say so, and the server takes their health and armor again (it ignores
    /// them while they may still predate its newest value). Call only after the game applied it.
    pub fn health_applied(&mut self, rev: u8) {
        self.health_rev = Some(rev);
    }

    /// SixM v0.4 (protocol 31): the game has every `Event::PlayerOrder` up to `rev` behind it, carried out or refused,
    /// and the states sent from now on were read after that.
    pub fn orders_done(&mut self, rev: u16) {
        // The game's side may still speak of the session before: that isn't about this session's orders.
        let known = rev == 0 || (self.order_seen != 0 && crate::proto::order::reached(self.order_seen, rev));
        if known {
            self.order_rev = rev;
        }
    }

    /// SixM v0.5 (protocol 19): the mods loaded in our game, for servers that ask. They are sent only when a server
    /// asks; the packets returned answer a request that is already waiting.
    pub fn set_mods(&mut self, mods: Vec<ModEntry>) -> Vec<Packet> {
        self.mods = Some(mods);
        match (&self.state, self.mods_asked) {
            (LinkState::Connecting, Some(nonce)) => self.mods_report(nonce),
            _ => Vec::new(),
        }
    }

    fn mods_report(&self, nonce: [u8; 32]) -> Vec<Packet> {
        let Some(mods) = &self.mods else { return Vec::new() };
        let total = u16::try_from(mods.len()).unwrap_or(u16::MAX);
        let part = |(i, c): (usize, &[ModEntry])| raw(Message::ModsReport { nonce, total, part: i as u8, mods: c.to_vec() });
        if mods.is_empty() {
            return vec![part((0, &[]))];
        }
        mods[..mods.len().min(MAX_MODS)].chunks(MAX_MODS_PER_MSG).enumerate().map(part).collect()
    }

    /// SixM (protocol 39): the player's answer to card `card`, a JSON object. `false`: that card isn't shown any more, or the
    /// answer is too long. It goes out with the next [`ClientLink::poll`].
    pub fn answer_card(&mut self, card: u32, json: &str) -> bool {
        self.state == LinkState::Connecting && self.card.answer(card, json)
    }

    fn card_due(&mut self, now_us: u64) -> Vec<Packet> {
        self.card.due(now_us).into_iter().map(|m| raw(Message::Card(m))).collect()
    }

    /// SixM v0.3 (protocol 8): the newest progress text and queue place the server sent while we wait to join.
    pub fn progress(&self) -> Option<&(String, u16, u16)> {
        self.progress.as_ref()
    }

    pub fn state(&self) -> &LinkState {
        &self.state
    }

    pub fn player_id(&self) -> Option<u8> {
        match self.state {
            LinkState::Joined { player_id } => Some(player_id),
            _ => None,
        }
    }

    pub fn clock(&self) -> &ClockSync {
        &self.clock
    }

    pub fn conn(&self) -> &Connection {
        &self.conn
    }

    /// SixM v0.3: the `sixm:` identifier this server knows us by, once it has challenged us (for the log, so a
    /// player can give it to the server's owner for a role).
    pub fn server_identifier(&self) -> Option<String> {
        self.proof.as_ref().map(|(scope, _)| self.cfg.identity.identifier(scope))
    }

    fn hello(&self) -> Packet {
        let password_hash = match &self.salt {
            Some(salt) => password_hash(&self.cfg.password, salt, &self.channel),
            None => [0; 32],
        };
        raw(Message::Hello {
            name: self.cfg.name.clone(),
            password_hash,
            version: self.cfg.version,
            exe_sha256: self.cfg.exe_sha256,
        })
    }

    /// Timers: Hello resends while connecting, Ping while joined, and the silence timeout.
    /// Call every frame or tick; returns packets to send.
    pub fn poll(&mut self, now_us: u64) -> (Vec<Packet>, Option<LinkEvent>) {
        let started = *self.started_us.get_or_insert(now_us);
        let heard = self.last_heard_us.unwrap_or(started);
        let mut out = Vec::new();
        match self.state {
            LinkState::Connecting | LinkState::Joined { .. } if now_us.saturating_sub(heard) > SERVER_TIMEOUT_US => {
                self.progress = None;
                self.state = LinkState::Closed;
                return (out, Some(LinkEvent::Closed(CloseReason::Silent)));
            }
            LinkState::Connecting if self.last_hello_us.is_none_or(|t| now_us.saturating_sub(t) >= HELLO_RESEND_US) => {
                self.last_hello_us = Some(now_us);
                // SixM v0.3: once challenged, the proof stands for the Hello (the server answers it with Welcome).
                out.push(match &self.proof {
                    Some((_, p)) => p.clone(),
                    None => self.hello(),
                });
            }
            LinkState::Joined { .. } if self.last_ping_us.is_none_or(|t| now_us.saturating_sub(t) >= PING_EVERY_US) => {
                self.last_ping_us = Some(now_us);
                out.push(self.conn.build(Message::Ping { t0: now_us }));
            }
            _ => {}
        }
        if self.state == LinkState::Connecting {
            out.extend(self.card_due(now_us));
        }
        if self.player_id().is_some() {
            out.extend(self.conn.bulk_poll(now_us)); // SixM v0.4 (protocol 23)
        }
        (out, None)
    }

    /// The local player's state, to send at the tick rate. `None` until joined.
    /// Until Health is applied, the State carries movement without a health acknowledgement.
    pub fn send_state(&mut self, state: PlayerState, now_us: u64) -> Option<Packet> {
        self.player_id()?;
        Some(self.conn.build(Message::State { client_time_us: now_us, state, health_rev: self.health_rev, order_rev: self.order_rev }))
    }

    /// B99: our ambient entities as host, split into messages of [`MAX_AMBIENT_PER_MSG`]. Empty until
    /// joined.
    pub fn send_ambient(&mut self, entities: &[AmbientEntity], now_us: u64) -> Vec<Packet> {
        if self.player_id().is_none() {
            return Vec::new();
        }
        entities
            .chunks(MAX_AMBIENT_PER_MSG)
            .map(|c| self.conn.build(Message::Ambient { time_us: now_us, entities: c.to_vec() }))
            .collect()
    }

    /// SixM v0.2: writes for the network entities this client owns, in as many messages as they need.
    /// Each must carry the epoch the server gave it; the server drops any that aren't current.
    pub fn send_entities(&mut self, writes: &[EntityWrite], now_us: u64) -> Vec<Packet> {
        if self.player_id().is_none() {
            return Vec::new();
        }
        writes.chunks(MAX_WRITES_PER_MSG).map(|c| self.conn.build(Message::Entities { time_us: now_us, writes: c.to_vec() })).collect()
    }

    /// Queues a reliable event (Chat, ...). It rides on the next packets until acked.
    /// SixM v0.3 (protocol 9): one Opus frame of our voice to voice target `target` (0 = normal talking). `None`
    /// until joined.
    pub fn send_voice(&mut self, target: u8, seq: u16, frame: Vec<u8>) -> Option<Packet> {
        self.player_id()?;
        Some(self.conn.build(Message::Voice { speaker: 0, gen: 0, epoch: 0, target, range_dm: 0, seq, frame }))
    }

    pub fn send_event(&mut self, ev: Event) {
        self.conn.send_event(ev);
    }

    /// SixM v0.4 (protocol 23): how many more latent event parts to queue now ([`Connection::bulk_room`]).
    pub fn bulk_room(&mut self, now_us: u64) -> usize {
        self.conn.bulk_room(now_us)
    }

    /// Reliable events sent and not yet acknowledged by the server.
    pub fn unacked_events(&self) -> usize {
        self.conn.unacked_events()
    }

    /// A Bye to send when leaving. The link is closed afterwards.
    pub fn bye(&mut self) -> Packet {
        let p = if self.player_id().is_some() { self.conn.build(Message::Bye { reason: 0 }) } else { raw(Message::Bye { reason: 0 }) };
        self.progress = None;
        self.state = LinkState::Closed;
        p
    }

    /// A Bye that can be sent later without the link (B92 clean leave): numbered `PARTING_AHEAD`
    /// past the next packet, so the server still takes it after up to that many more packets. The
    /// client core refreshes it while joined and sends it from `DLL_PROCESS_DETACH`, when the net
    /// thread is already gone. `None` until joined.
    pub fn parting_bye(&self) -> Option<Packet> {
        self.player_id()?;
        Some(self.conn.build_detached(Message::Bye { reason: 0 }, PARTING_AHEAD))
    }

    /// Takes in a packet from the server. Returns what happened and packets to send right away.
    pub fn receive(&mut self, p: Packet, now_us: u64) -> (Vec<Packet>, Vec<LinkEvent>) {
        let mut out = Vec::new();
        let mut evs = Vec::new();
        if self.state == LinkState::Connecting {
            self.channel = p.header.channel;
        }
        match (&self.state, p.msg) {
            (LinkState::Connecting, Message::Challenge { salt }) => {
                self.last_heard_us = Some(now_us);
                self.salt = Some(salt);
                self.proof = None;
                self.last_hello_us = Some(now_us);
                out.push(self.hello());
            }
            // SixM v0.3: sign the server's nonce with our key for this server. A newer challenge (the server
            // forgot the last one) replaces the answer.
            (LinkState::Connecting, Message::AuthChallenge { scope, nonce }) => {
                self.last_heard_us = Some(now_us);
                let (key, signature) = self.cfg.identity.sign(&scope, &nonce, &self.channel);
                let proof = raw(Message::AuthProof { nonce, key, signature, game_host: self.cfg.game_host.clone() });
                self.proof = Some((scope, proof.clone()));
                self.last_hello_us = Some(now_us);
                out.push(proof);
            }
            // SixM v0.3 (protocol 8): deferrals or the queue. The proof keeps being resent (it is our keepalive, and
            // the server answers each with this), so silence still ends the wait after SERVER_TIMEOUT_US.
            (LinkState::Connecting, Message::Connecting { text, position, queued }) => {
                self.last_heard_us = Some(now_us);
                let now = (text, position, queued);
                if self.progress.as_ref() != Some(&now) {
                    self.progress = Some(now.clone());
                    evs.push(LinkEvent::Connecting { text: now.0, position: now.1, queued: now.2 });
                }
            }
            // SixM (protocol 39). Only once we proved who we are: before that no script knows of us.
            (LinkState::Connecting, Message::Card(m)) if self.proof.is_some() => {
                self.last_heard_us = Some(now_us);
                self.card.on(m);
                let now = self.card.card();
                if now.map(|(id, _)| id) != self.card_told {
                    self.card_told = now.map(|(id, _)| id);
                    evs.push(LinkEvent::Card(now.map(|(id, json)| (id, json.to_string()))));
                }
                out.extend(self.card_due(now_us));
            }
            // SixM v0.5 (protocol 19): the server's mod policy. Asked again with every resent proof, so a lost report
            // is sent again. Only the join we proved may ask.
            (LinkState::Connecting, Message::ModsRequest { nonce })
                if matches!(&self.proof, Some((_, Packet { msg: Message::AuthProof { nonce: ours, .. }, .. })) if *ours == nonce) =>
            {
                self.last_heard_us = Some(now_us);
                self.mods_asked = Some(nonce);
                if self.mods.is_some() {
                    out.extend(self.mods_report(nonce));
                } else {
                    evs.push(LinkEvent::ModsWanted);
                }
            }
            (LinkState::Connecting, Message::Refuse { reason, text }) => {
                self.progress = None;
                self.state = LinkState::Refused { reason, text: text.clone() };
                evs.push(LinkEvent::Refused { reason, text });
            }
            // A Welcome while joined with a different session: the server started over (it took
            // a late Hello for a restart). Start over with it.
            (LinkState::Connecting, Message::Welcome { player_id, players, max_players, more, .. })
            | (LinkState::Joined { .. }, Message::Welcome { player_id, players, max_players, more, .. })
                if p.header.session != self.conn.session || self.state == LinkState::Connecting =>
            {
                // A duplicate Welcome can outlive the connection it established.
                if self.retired.contains(&p.header.session) {
                    return (out, evs);
                }
                if self.player_id().is_some() {
                    if self.retired.len() == 32 {
                        self.retired.pop_front();
                    }
                    self.retired.push_back(self.conn.session);
                }
                self.last_heard_us = Some(now_us);
                self.conn = Connection::new(p.header.session);
                self.conn.channel = self.channel;
                self.clock = ClockSync::new();
                self.ambient_time = None;
                self.health_rev = None; // A new session has not applied its initial Health yet.
                (self.order_rev, self.order_seen) = (0, 0);
                self.peers = [PeerSample::Unseen; 256];
                self.voice_gen = [None; 256];
                self.voice_epoch = 0;
                self.heard = HeardStates::default();
                self.progress = None;
                self.max_players = max_players;
                self.roster_more = more;
                self.state = LinkState::Joined { player_id };
                evs.push(LinkEvent::Joined { player_id, players });
                self.last_ping_us = Some(now_us);
                out.push(self.conn.build(Message::Ping { t0: now_us }));
            }
            (LinkState::Joined { .. }, msg) => {
                if p.header.session != self.conn.session {
                    return (out, evs);
                }
                // SixM v0.4 (protocol 23): the bulk lane has its own numbers and acks.
                let p = match self.conn.receive_bulk(Packet { header: p.header, events: p.events, msg }, now_us) {
                    Ok((events, packets)) => {
                        self.last_heard_us = Some(now_us);
                        evs.extend(events.into_iter().map(LinkEvent::Event));
                        return (packets, evs);
                    }
                    Err(p) => p,
                };
                let msg = p.msg;
                // Same-session Welcome resent after we joined (our first packets were lost): it
                // goes through `receive` like any packet and is otherwise ignored.
                let seq = p.header.seq;
                // SixM v0.2 (protocol 20): whole states before anything else. A packet we can't read in full counts
                // as lost: not acknowledged, so the server resends its events and stops building on what we lack.
                let mut entries = Vec::new();
                if let Message::Snapshot { players, .. } = &msg {
                    let Some(whole) = self.heard.resolve(self.conn.index_if_accepted(seq), players) else {
                        self.snapshots_unresolved += 1;
                        // What it says about our own packets stands on its own.
                        self.conn.process_acks(p.header.ack, p.header.ack_bits);
                        return (out, evs);
                    };
                    entries = whole;
                }
                let pkt = Packet { header: p.header, events: p.events, msg };
                let Some(r) = self.conn.receive(pkt) else { return (out, evs) };
                // SixM v0.3 (protocol 30): a crowd's voices can bring more packets between two of ours than one ack names.
                if self.conn.acks_overdue() {
                    out.push(self.conn.build(Message::Events));
                }
                self.last_heard_us = Some(now_us);
                let index = self.conn.packet_index(seq);
                self.heard.keep(index, &entries);
                for event in r.events {
                    // Leave is reliable, movement is not. A delayed batch must
                    // never recreate the old occupant after this slot changes hands.
                    match event {
                        Event::Leave { id } => self.peers[id as usize] = PeerSample::Departed,
                        // SixM v0.3 (protocol 22): the server queues the rest of the roster first, so the first
                        // `more` events of the session are those Joins.
                        // Ahead of the Departed arm below: safe because `peers` is reset when a session starts, so none of
                        // these ids can be Departed yet.
                        Event::Join { .. } if self.roster_more > 0 => self.roster_more -= 1,
                        Event::Join { id, .. } if matches!(self.peers[id as usize], PeerSample::Departed) => {
                            self.peers[id as usize] = PeerSample::Rejoined(index);
                            self.voice_gen[id as usize] = None; // SixM v0.3: a new player's voice starts over
                        }
                        Event::VoiceEnd { id, gen } => {
                            if self.player_id() == Some(id) {
                                self.voice_epoch = gen;
                            } else {
                                self.voice_gen[id as usize] = Some(gen);
                            }
                        }
                        _ => {}
                    }
                    if let Event::PlayerOrder { rev, .. } = event {
                        self.order_seen = rev;
                    }
                    evs.push(LinkEvent::Event(event));
                }
                match r.msg {
                    Message::Pong { t0, t1 } => self.clock.add(t0, t1, now_us),
                    Message::Snapshot { server_time_us, .. } => {
                        // Not "newest packet only": a late batch of the same (or an older) tick
                        // still carries the newest state of the players in it (B97).
                        let fresh: Vec<SnapshotEntry> = entries
                            .into_iter()
                            .filter(|e| {
                                let peer = &mut self.peers[e.id as usize];
                                let keep = match *peer {
                                    PeerSample::Unseen => true,
                                    PeerSample::Seen(old) => server_time_us > old,
                                    PeerSample::Departed => false,
                                    PeerSample::Rejoined(first) => index >= first,
                                };
                                if keep {
                                    *peer = PeerSample::Seen(server_time_us);
                                }
                                keep
                            })
                            .collect();
                        // An empty snapshot (nobody else on) only from the newest packet, as before.
                        if !fresh.is_empty() || r.newest {
                            evs.push(LinkEvent::Snapshot { server_time_us, players: fresh });
                        }
                    }
                    Message::Ambient { time_us, entities } => {
                        if self.ambient_time.is_none_or(|t| time_us >= t) {
                            self.ambient_time = Some(time_us);
                            evs.push(LinkEvent::Ambient { server_time_us: time_us, entities });
                        }
                    }
                    Message::Entities { time_us, writes } => evs.push(LinkEvent::Entities { server_time_us: time_us, writes }),
                    Message::Voice { speaker, gen, epoch, target, range_dm, seq, frame } => {
                        let gone = match self.peers[speaker as usize] {
                            PeerSample::Departed => true,
                            PeerSample::Rejoined(first) => index < first,
                            _ => false,
                        };
                        let stale_gen = self.voice_gen[speaker as usize].is_some_and(|floor| older(gen, floor));
                        if gone || stale_gen || older(epoch, self.voice_epoch) || Some(speaker) == self.player_id() {
                            self.voice_stale += 1;
                        } else {
                            evs.push(LinkEvent::Voice { speaker, mode: target, range_m: f32::from(range_dm) / 10.0, seq, frame });
                        }
                    }
                    Message::Bye { reason } => {
                        self.progress = None;
                        self.state = LinkState::Closed;
                        evs.push(LinkEvent::Closed(CloseReason::from_bye(reason)));
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        (out, evs)
    }
}

/// A packet outside any session (Hello, Challenge, Refuse, a Bye before joining).
/// How far ahead `parting_bye` numbers its packet (well inside half the u16 sequence space).
pub const PARTING_AHEAD: u16 = 4096;

pub fn raw(msg: Message) -> Packet {
    Packet { header: Header::default(), events: Vec::new(), msg }
}
