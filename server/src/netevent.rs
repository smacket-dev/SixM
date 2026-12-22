//! SixM v0.4 (protocol 5): script network events on the server (docs/protocol.md "Network events").
//!
//! Behaviour follows FiveM's public documentation of network events (`TriggerClientEvent` to one player or `-1`
//! for every connected player, `TriggerServerEvent`, `RegisterNetEvent`, `source`), not its source.
//!
//! - **In.** Chunks from a player are joined per player ([`revived_net::proto::netevent::Reassembly`]), checked
//!   against that player's event and byte budgets, and queued whole for the script runtime with the sender's id
//!   and routing bucket ([`Server::take_script_events`]). Nothing a client sends is relayed to other clients:
//!   only server scripts can send to clients.
//! - **Out.** [`Server::trigger_client_event`] splits a payload into chunks and queues them on each target's
//!   reliable connection, after everything queued before. A target with too much still waiting is skipped
//!   (counted), so a stalled client can't hold the server's memory.

use revived_net::proto::netevent::{split, ChunkHead, SendError, MAX_EVENT_PAYLOAD};

use crate::combat::Bucket;
use crate::Server;

/// Script events a player may send: this many a second on average...
pub const EVENT_RATE: f64 = 20.0;
/// ...with bursts up to this many.
pub const EVENT_BURST: f64 = 50.0;
/// Payload bytes a player may send: this many a second on average...
pub const BYTE_RATE: f64 = 8.0 * 1024.0;
/// ...with bursts up to this many (two of the largest events).
pub const BYTE_BURST: f64 = 2.0 * MAX_EVENT_PAYLOAD as f64;
/// Reliable events that may wait for one player before the server skips it for a script event
/// (about 240 KiB of the largest chunks).
pub const MAX_PLAYER_BACKLOG: usize = 512;

/// Whole events from players that may wait for the script runtime (per world); more are dropped and counted
/// as `rate_dropped`. The main loop drains them every pass.
pub const MAX_QUEUED_IN: usize = 4096;

/// A whole script event from a player, for the script runtime.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptEventIn {
    /// The sender's player id: `source` in the handler.
    pub source: u8,
    /// The sender's routing bucket.
    pub bucket: u8,
    pub name: String,
    /// The packed arguments (`revived_net::proto::netevent::unpack`).
    pub payload: Vec<u8>,
}

/// Who a server script event goes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventTarget {
    /// Every connected player in every routing bucket (FiveM's `-1`).
    All,
    /// The players of one routing bucket.
    Bucket(u8),
    /// One player, wherever it is.
    Player(u8),
}

/// Counters for logs and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScriptEventStats {
    /// Whole events from players queued for scripts.
    pub received: u64,
    /// Events from players dropped by their event or byte budget.
    pub rate_dropped: u64,
    /// Chunks that made no sense (see `Reassembly::broken`).
    pub broken: u64,
    /// Events sent to players (one per recipient).
    pub sent: u64,
    /// Recipients skipped because too much was waiting for them.
    pub backlog_dropped: u64,
}

impl ScriptEventStats {
    fn add(&mut self, o: &ScriptEventStats) {
        self.received += o.received;
        self.rate_dropped += o.rate_dropped;
        self.broken += o.broken;
        self.sent += o.sent;
        self.backlog_dropped += o.backlog_dropped;
    }
}

/// A player's inbound script event state.
#[derive(Debug)]
pub struct Inbound {
    rx: revived_net::proto::netevent::Reassembly,
    events: Bucket,
    bytes: Bucket,
    /// Dropping the rest of an event that went over budget.
    skipping: bool,
}

impl Default for Inbound {
    fn default() -> Self {
        Self { rx: Default::default(), events: Bucket::new(EVENT_BURST), bytes: Bucket::new(BYTE_BURST), skipping: false }
    }
}

impl Inbound {
    /// A new session for the same player: a half-received event is gone.
    pub fn reset(&mut self) {
        self.rx.reset();
        self.skipping = false;
    }

    /// One chunk. Returns the whole event once it's in; counts what it drops in `stats`.
    fn push(&mut self, head: ChunkHead, data: Vec<u8>, now_us: u64, stats: &mut ScriptEventStats) -> Option<(String, Vec<u8>)> {
        if let ChunkHead::First { total, .. } = &head {
            self.skipping = false;
            // The whole event's bytes are charged up front, so a big event is refused before it is buffered.
            let cost = (*total as usize).max(1) as f64;
            if !self.events.take(now_us, EVENT_RATE, EVENT_BURST) || !self.bytes.take_n(now_us, BYTE_RATE, BYTE_BURST, cost) {
                self.rx.reset();
                self.skipping = true;
                stats.rate_dropped += 1;
                return None;
            }
        } else if self.skipping {
            return None;
        }
        let before = self.rx.broken;
        let out = self.rx.push(head, data);
        stats.broken += self.rx.broken - before;
        out
    }
}

impl Server {
    /// A chunk of a script event from player `id` (handle_local).
    pub(crate) fn script_chunk(&mut self, id: u8, head: ChunkHead, data: Vec<u8>, now_us: u64) {
        let Some(p) = self.players.get_mut(&id) else { return };
        let (dropped, broken) = (self.script_stats.rate_dropped, self.script_stats.broken);
        let whole = p.script_in.push(head, data, now_us, &mut self.script_stats);
        // SixM v0.8: floods and nonsense chunks are evidence (anticheat.rs).
        if self.script_stats.rate_dropped > dropped {
            self.flag(id, crate::anticheat::Check::Events, format!("network events over budget ({EVENT_RATE}/s, {} KiB/s)", BYTE_RATE / 1024.0), now_us);
        } else if self.script_stats.broken > broken {
            self.flag(id, crate::anticheat::Check::Events, "sent network event chunks that don't fit together".into(), now_us);
        }
        if let Some((name, payload)) = whole {
            if self.script_events.len() >= MAX_QUEUED_IN {
                self.script_stats.rate_dropped += 1;
                return;
            }
            self.script_stats.received += 1;
            self.script_events.push(ScriptEventIn { source: id, bucket: self.bucket_id, name, payload });
        }
    }

    /// Whole script events from players in every world since the last call, in arrival order per world.
    pub fn take_script_events(&mut self) -> Vec<ScriptEventIn> {
        let mut out = std::mem::take(&mut self.script_events);
        for w in self.buckets.values_mut() {
            out.append(&mut w.script_events);
        }
        out
    }

    /// Script event counters over every world.
    pub fn script_event_stats(&self) -> ScriptEventStats {
        let mut s = self.script_stats;
        for w in self.buckets.values() {
            s.add(&w.script_stats);
        }
        s
    }

    /// FiveM's `TriggerClientEvent`: sends event `name` with packed arguments `payload` to `target`. Returns how
    /// many players it was queued for. Fails for a bad name or an oversized payload; for one player, also if
    /// there is no such player or too much is still waiting for it (for `All` and `Bucket` such players are
    /// skipped and counted in `backlog_dropped`).
    pub fn trigger_client_event(&mut self, target: EventTarget, name: &str, payload: &[u8]) -> Result<usize, SendError> {
        let chunks = split(name, payload)?;
        let mut sent = 0;
        let mut full = false;
        let root_bucket = self.bucket_id;
        let mut send = |w: &mut Server, only: Option<u8>| {
            for p in w.players.values_mut().filter(|p| only.is_none_or(|o| o == p.id)) {
                if p.conn.unacked_events() + chunks.len() > MAX_PLAYER_BACKLOG {
                    w.script_stats.backlog_dropped += 1;
                    full = true;
                    continue;
                }
                for c in &chunks {
                    p.conn.send_event(c.clone());
                }
                w.script_stats.sent += 1;
                sent += 1;
            }
        };
        match target {
            EventTarget::All => {
                send(self, None);
                for w in self.buckets.values_mut() {
                    send(w, None);
                }
            }
            EventTarget::Bucket(b) if b == root_bucket => send(self, None),
            EventTarget::Bucket(b) => {
                if let Some(w) = self.buckets.get_mut(&b) {
                    send(w, None);
                }
            }
            EventTarget::Player(id) => match self.world_of(id) {
                Some(b) if b == root_bucket => send(self, Some(id)),
                Some(b) => send(self.buckets.get_mut(&b).expect("world of a player"), Some(id)),
                None => return Err(SendError::NoTarget),
            },
        }
        if full && matches!(target, EventTarget::Player(_)) {
            return Err(SendError::Backlog);
        }
        Ok(sent)
    }
}
