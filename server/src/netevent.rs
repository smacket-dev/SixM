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
//! - **Latent** (protocol 21). [`Server::trigger_latent_client_event`] leaves the payload with each target's
//!   [`LatentSender`], shared between them, and `tick` feeds its parts into the connection at the event's rate,
//!   only while little else waits there. Players' latent events have a byte budget of their own.

use std::collections::BTreeMap;
use std::sync::Arc;

use revived_net::latent::{LatentReceiver, LatentSender};
use revived_net::proto::netevent::{split, unpack_event, Arg, COMMAND_EVENT, MAX_COMMAND_LINE, MAX_QUIT_REASON, QUIT_EVENT, FUNC_CALL_EVENT, FUNC_REPLY_EVENT, FUNC_RESET_EVENT, ChunkHead, LatentPart, SendError, MAX_EVENT_PAYLOAD};
use sixm_lua::LatentProgress;

use crate::combat::Bucket;
use crate::limiters::Limits;
use crate::{ChatCommand, ChatCommandBinding, Server};

/// Script events a player may send: this many a second on average...
pub const EVENT_RATE: f64 = 20.0;
/// ...with bursts up to this many.
pub const EVENT_BURST: f64 = 50.0;
/// Payload bytes a player may send: this many a second on average...
pub const BYTE_RATE: f64 = 8.0 * 1024.0;
/// ...with bursts up to this many (two of the largest events).
pub const BYTE_BURST: f64 = 2.0 * MAX_EVENT_PAYLOAD as f64;
/// SixM v0.4 (protocol 21): latent payload bytes a player may send: this many a second on average (a client keeps
/// to `CLIENT_LATENT_RATE`, two thirds of it)...
pub const LATENT_BYTE_RATE: f64 = 96.0 * 1024.0;
/// ...with bursts up to this many.
pub const LATENT_BYTE_BURST: f64 = 256.0 * 1024.0;
/// Latent events a player may start: this many a second on average (a client starts at most half as many)...
pub const LATENT_START_RATE: f64 = 20.0;
/// ...with bursts up to this many. Apart from the ordinary events' budget, so an honest client, which paces the two
/// separately, stays inside both.
pub const LATENT_START_BURST: f64 = 50.0;
/// Bytes of half-received latent events the whole server holds. Past it, the player holding the most loses theirs.
pub const LATENT_MEMORY: usize = 64 * 1024 * 1024;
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
    /// SixM v0.4: latent events queued to players (one per recipient).
    pub latent_queued: u64,
    /// Recipients skipped because too much was waiting for them.
    pub backlog_dropped: u64,
}

impl ScriptEventStats {
    fn add(&mut self, o: &ScriptEventStats) {
        self.received += o.received;
        self.rate_dropped += o.rate_dropped;
        self.broken += o.broken;
        self.sent += o.sent;
        self.latent_queued += o.latent_queued;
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
    /// SixM v0.4 (protocol 33): answers this player still owes to calls of its functions. They come because the server
    /// asked, so they are outside the budgets.
    answers: u32,
    /// SixM v0.4 (protocol 21): latent events on the way in, and their budgets.
    latent: LatentReceiver,
    latent_starts: Bucket,
    latent_bytes: Bucket,
}

impl Default for Inbound {
    fn default() -> Self {
        Self { rx: Default::default(), events: Bucket::new(EVENT_BURST), bytes: Bucket::new(BYTE_BURST), skipping: false, answers: 0, latent: LatentReceiver::from_client(), latent_starts: Bucket::new(LATENT_START_BURST), latent_bytes: Bucket::new(LATENT_BYTE_BURST) }
    }
}

impl Inbound {
    /// A new session for the same player: a half-received event is gone.
    pub fn reset(&mut self) {
        self.rx.reset();
        self.skipping = false;
        self.answers = 0;
        self.latent.reset();
    }

    /// SixM v0.4: one part of latent event `id`. An event over a budget is dropped with the rest of its parts.
    fn push_latent(&mut self, id: u32, part: LatentPart, data: &[u8], now_us: u64, stats: &mut ScriptEventStats) -> Option<(String, Vec<u8>)> {
        let first = matches!(part, LatentPart::First { .. });
        let broken = self.latent.broken;
        let refused = self.latent.refused(id);
        let out = self.latent.push(id, part, data);
        stats.broken += self.latent.broken - broken;
        let over = (first && !self.latent_starts.take(now_us, LATENT_START_RATE, LATENT_START_BURST))
            || (!data.is_empty() && !self.latent_bytes.take_n(now_us, LATENT_BYTE_RATE, LATENT_BYTE_BURST, data.len() as f64));
        if over && !refused {
            self.latent.refuse(id);
            stats.rate_dropped += 1;
            return None;
        }
        out
    }

    /// One chunk. Returns the whole event once it's in; counts what it drops in `stats`.
    fn push(&mut self, head: ChunkHead, data: Vec<u8>, now_us: u64, limits: &Limits, stats: &mut ScriptEventStats) -> Option<(String, Vec<u8>)> {
        let answer = matches!(&head, ChunkHead::First { name, .. } if name == FUNC_REPLY_EVENT) && self.answers > 0;
        if answer {
            self.skipping = false;
            self.answers -= 1;
        } else if let ChunkHead::First { total, .. } = &head {
            self.skipping = false;
            // The whole event's bytes are charged up front, so a big event is refused before it is buffered.
            let cost = (*total as usize).max(1) as f64;
            if !self.events.take(now_us, limits.net_event.rate, limits.net_event.burst) || !self.bytes.take_n(now_us, limits.net_event_size.rate, limits.net_event_size.burst, cost) {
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
    /// SixM v0.4 (protocol 36): a line of player `id`'s own console: a command, known or not, never chat.
    fn console_line(&mut self, id: u8, line: String, now_us: u64) {
        let limit = self.limits.net_command;
        let Some(p) = self.players.get_mut(&id) else { return };
        // SixM: more than rateLimiter_netCommand allows are dropped (limiters.rs), as with commands in the chat.
        if !p.command_budget.take(now_us, limit.rate, limit.burst) {
            return;
        }
        let (name, binding) = (p.name.clone(), ChatCommandBinding::of(p));
        if let Some(r) = self.pvp.command(&name, &format!("/{line}"), now_us) {
            self.pvp_answer(id, r);
            return;
        }
        self.commands.push(ChatCommand { id, name, line, binding });
    }

    /// A chunk of a script event from player `id` (handle_local).
    pub(crate) fn script_chunk(&mut self, id: u8, head: ChunkHead, data: Vec<u8>, now_us: u64) {
        let limits = self.limits.clone();
        self.script_in(id, now_us, |rx, stats| rx.push(head, data, now_us, &limits, stats));
    }

    /// SixM v0.4 (protocol 21): a part of a latent event from player `id` (handle_local).
    pub(crate) fn latent_part(&mut self, id: u8, event: u32, part: LatentPart, data: Vec<u8>, now_us: u64) {
        self.script_in(id, now_us, |rx, stats| rx.push_latent(event, part, &data, now_us, stats));
    }

    fn script_in(&mut self, id: u8, now_us: u64, push: impl FnOnce(&mut Inbound, &mut ScriptEventStats) -> Option<(String, Vec<u8>)>) {
        let Some(p) = self.players.get_mut(&id) else { return };
        let (dropped, broken) = (self.script_stats.rate_dropped, self.script_stats.broken);
        let whole = push(&mut p.script_in, &mut self.script_stats);
        // SixM v0.8: floods and nonsense chunks are evidence (anticheat.rs).
        if self.script_stats.rate_dropped > dropped {
            self.flag(id, crate::anticheat::Check::Events, format!("network events over budget ({}/s, {} KiB/s, latent {} KiB/s)", self.limits.net_event.rate, self.limits.net_event_size.rate / 1024.0, LATENT_BYTE_RATE / 1024.0), now_us);
        } else if self.script_stats.broken > broken {
            self.flag(id, crate::anticheat::Check::Events, "sent network event chunks that don't fit together".into(), now_us);
        }
        if let Some((name, payload)) = whole {
            if name == FUNC_RESET_EVENT {
                self.script_stats.broken += 1;
                self.flag(id, crate::anticheat::Check::Events, format!("sent {name:?}, which only the server uses"), now_us);
                return;
            }
            // SixM v0.4 (protocol 36): what the player types into the game's own console, and why they leave.
            if name == COMMAND_EVENT || name == QUIT_EVENT {
                let line = match revived_net::proto::netevent::unpack(&payload).as_deref() {
                    Ok([Arg::Str(line)]) => String::from_utf8(line.clone()).ok(),
                    _ => None,
                };
                let longest = if name == COMMAND_EVENT { MAX_COMMAND_LINE } else { MAX_QUIT_REASON };
                match line.filter(|l| l.len() <= longest && !l.chars().any(char::is_control)) {
                    Some(line) if name == COMMAND_EVENT => self.console_line(id, line, now_us),
                    Some(reason) => {
                        if let Some(p) = self.players.get_mut(&id) {
                            p.quit_reason = Some(reason).filter(|r| !r.trim().is_empty());
                        }
                    }
                    None => self.script_stats.broken += 1,
                }
                return;
            }
            if self.script_events.len() >= MAX_QUEUED_IN {
                self.script_stats.rate_dropped += 1;
                return;
            }
            self.script_stats.received += 1;
            self.script_events.push(ScriptEventIn { source: id, bucket: self.bucket_id, name, payload });
        }
    }

    /// SixM v0.4 (protocol 33): player `id` starts a new session here: what it sent before this belongs to the last one.
    pub(crate) fn script_session_reset(&mut self, id: u8) {
        if let Some(p) = self.players.get_mut(&id) {
            p.script_in.reset();
            self.script_events.push(ScriptEventIn { source: id, bucket: self.bucket_id, name: FUNC_RESET_EVENT.into(), payload: Vec::new() });
        }
    }

    /// SixM v0.4: bytes of half-received latent events held for every player in every world.
    pub fn latent_held(&self) -> usize {
        self.all_players().map(|p| p.script_in.latent.pending()).sum()
    }

    /// SixM v0.4: drops latent events from players that stopped coming, then the largest holders' until the server is
    /// inside [`Server::latent_memory`]. Neither is evidence of cheating: the first may be a bad connection, the second
    /// is about all players together.
    pub(crate) fn tidy_latent(&mut self, now_us: u64) {
        self.each_world(|_, w| {
            for p in w.players.values_mut() {
                w.script_stats.broken += p.script_in.latent.expire(now_us);
            }
        });
        while self.latent_held() > self.latent_memory {
            let Some(id) = self.all_players().max_by_key(|p| p.script_in.latent.pending()).map(|p| p.id) else { break };
            self.each_world(|_, w| {
                if let Some(p) = w.players.get_mut(&id) {
                    w.script_stats.rate_dropped += p.script_in.latent.refuse_all();
                }
            });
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

    /// SixM v0.4 (protocol 21), FiveM's `TriggerLatentClientEvent`: sends event `name` to `target` little by
    /// little, `bps` payload bytes a second to each player (0: as fast as its connection allows). `id` names it
    /// in [`Server::latent_progress`] and [`Server::cancel_latent`] and must be unused. Players who join later
    /// don't get it; one who leaves or starts a new session loses the rest. Returns how many players get it.
    pub fn trigger_latent_client_event(&mut self, target: EventTarget, id: u32, name: &str, payload: Vec<u8>, bps: u32) -> Result<usize, SendError> {
        self.send_latent_client_event(target, id, name, payload, bps).map(|to| to.len())
    }

    /// [`Self::trigger_latent_client_event`], returning which players get it.
    pub fn send_latent_client_event(&mut self, target: EventTarget, id: u32, name: &str, payload: Vec<u8>, bps: u32) -> Result<Vec<u8>, SendError> {
        LatentSender::check(name, payload.len())?;
        let payload: Arc<[u8]> = payload.into();
        let mut queued = Vec::new();
        self.each_world(|bucket, w| {
            for p in w.players.values_mut() {
                let meant = match target {
                    EventTarget::All => true,
                    EventTarget::Bucket(b) => b == bucket,
                    EventTarget::Player(only) => only == p.id,
                };
                if meant && p.latent_out.push(id, name, payload.clone(), bps).is_ok() {
                    w.script_stats.latent_queued += 1;
                    queued.push(p.id);
                }
            }
        });
        if queued.is_empty() && matches!(target, EventTarget::Player(_)) {
            return Err(SendError::NoTarget);
        }
        Ok(queued)
    }

    /// SixM v0.4: stops latent event `id` for everyone still getting it. Returns how many that were.
    pub fn cancel_latent(&mut self, id: u32) -> usize {
        let mut n = 0;
        self.each_world(|_, w| {
            for p in w.players.values_mut() {
                let (was, tell) = p.latent_out.cancel(id);
                n += usize::from(was);
                if let Some(ev) = tell {
                    p.conn.send_event(ev);
                }
            }
        });
        n
    }

    /// SixM v0.4: every latent event still being sent: what the slowest player has, and how many still get it.
    pub fn latent_progress(&self) -> BTreeMap<u32, LatentProgress> {
        let mut out: BTreeMap<u32, LatentProgress> = BTreeMap::new();
        for (_, w) in self.worlds() {
            for (id, sent, _) in w.players.values().flat_map(|p| p.latent_out.progress()) {
                let e = out.entry(id).or_insert(LatentProgress { sent, receivers: 0 });
                e.sent = e.sent.min(sent);
                e.receivers += 1;
            }
        }
        out
    }

    /// FiveM's `TriggerClientEvent`: sends event `name` with packed arguments `payload` to `target`. Returns how
    /// many players it was queued for. Fails for a bad name or an oversized payload; for one player, also if
    /// there is no such player or too much is still waiting for it (for `All` and `Bucket` such players are
    /// skipped and counted in `backlog_dropped`).
    pub fn trigger_client_event(&mut self, target: EventTarget, name: &str, payload: &[u8]) -> Result<usize, SendError> {
        self.send_client_event(target, name, payload).map(|to| to.len())
    }

    /// [`Self::trigger_client_event`], returning which players it was queued for.
    pub fn send_client_event(&mut self, target: EventTarget, name: &str, payload: &[u8]) -> Result<Vec<u8>, SendError> {
        let chunks = split(name, payload)?;
        // A call numbered 0 wants no answer.
        let calls = name == FUNC_CALL_EVENT && !matches!(unpack_event(payload).as_deref(), Ok([_, Arg::Int(0), ..]));
        let mut sent = Vec::new();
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
                if calls {
                    p.script_in.answers = p.script_in.answers.saturating_add(1);
                }
                w.script_stats.sent += 1;
                sent.push(p.id);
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

#[cfg(test)]
mod tests {
    use super::*;
    use revived_net::latent::CLIENT_LATENT_RATE;
    use revived_net::proto::netevent::LATENT_CHUNK;

    fn first(total: usize) -> LatentPart {
        LatentPart::First { name: "x".into(), total: total as u32 }
    }

    #[test]
    fn a_latent_sender_at_the_clients_rate_is_never_over_budget() {
        let (mut rx, mut stats) = (Inbound::default(), ScriptEventStats::default());
        let total = 2_000_000;
        let (mut sent, mut now, mut whole) = (0, 1, None);
        while sent < total {
            let part = if sent == 0 { first(total) } else { LatentPart::More };
            let n = LATENT_CHUNK.min(total - sent);
            whole = rx.push_latent(1, part, &vec![7; n], now, &mut stats);
            sent += n;
            now += (n as f64 / CLIENT_LATENT_RATE * 1e6) as u64;
        }
        assert_eq!(whole.map(|(_, p)| p.len()), Some(total));
        assert_eq!((stats.rate_dropped, stats.broken), (0, 0));
    }

    #[test]
    fn latent_starts_leave_the_ordinary_event_budget_alone() {
        let (mut rx, mut stats) = (Inbound::default(), ScriptEventStats::default());
        for id in 0..EVENT_BURST as u32 {
            rx.push(ChunkHead::First { name: "x".into(), total: 1 }, vec![1], 1, &Limits::default(), &mut stats);
            rx.push_latent(id, first(1), b"a", 1, &mut stats);
        }
        assert_eq!(stats.rate_dropped, 0);
    }

    #[test]
    fn a_latent_flood_is_dropped_once_and_frees_its_memory() {
        let (mut rx, mut stats) = (Inbound::default(), ScriptEventStats::default());
        let total = LATENT_CHUNK * 1000;
        for i in 0..1000 {
            let part = if i == 0 { first(total) } else { LatentPart::More };
            assert_eq!(rx.push_latent(1, part, &[7; LATENT_CHUNK], 1, &mut stats), None);
        }
        assert_eq!((stats.rate_dropped, stats.broken, rx.latent.pending()), (1, 0, 0));
        // Later events are judged on their own.
        assert!(rx.push_latent(1, first(3), b"abc", 5_000_000, &mut stats).is_some());
        // Opening events has a budget too.
        for id in 0..200 {
            rx.push_latent(id, first(1), b"a", 5_000_000, &mut stats);
        }
        assert!(stats.rate_dropped > 100, "{stats:?}");
    }
}
