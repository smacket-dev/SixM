//! SixM v0.3 (protocol 8): the stretch of a join between the identity proof and Welcome: connection deferrals and
//! the join queue (docs/sixm/joining.md).
//!
//! Once a player's identity proof passes and no ban or allowlist refuses it, the join becomes a [`Pending`] with a
//! temporary id (FiveM's `playerConnecting` source, [`FIRST_TEMP_ID`] and up). Then:
//!
//! 0. **Mods** (SixM v0.5, protocol 19). With a client mod policy ([`crate::mods`]) the player's game is asked for its
//!    mods. A refused mod ends the join here, before scripts hear of it. Without a policy this stage is skipped.
//! 1. **Deferrals.** With scripts attached ([`crate::Server::set_deferrals`]) the host runs `playerConnecting` and
//!    answers with [`crate::Server::connect_update`] (progress text the player sees) and
//!    [`crate::Server::connect_done`] (admit, or refuse with a reason). A script that never finishes can't hold the
//!    join forever: after `deferral_timeout` seconds it is refused. Without scripts this stage is skipped.
//! 2. **Queue.** Joins that passed wait in one queue for the whole server (every routing bucket shares the player
//!    limit): highest priority first ([`crate::Server::set_connect_priority`], from ACE principals), then first come
//!    first served. While there is room the head is admitted at once. A full server keeps up to `queue_size` waiting
//!    and refuses the rest; `queue_size = 0` refuses every join to a full server, as before protocol 8.
//!
//! A waiting player resends its proof every 0.5 s (`revived_net::client::HELLO_RESEND_US`); the server answers each
//! with the current `Connecting` message. A player silent for [`CONNECT_SILENT_US`] (or that sends Bye) has left: its
//! join ends and frees its queue place. Nothing here holds a player slot: slots are taken only at Welcome.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use revived_net::proto::card::{self, AnswerIn, CardMsg};
use revived_net::proto::{ChannelId, Message, Packet, RefuseReason, MAX_CONNECTING_TEXT};
use revived_net::proto::host::HostInfo;
use revived_net::proto::mods::ModEntry;
use revived_net::raw;

use crate::{mods, LogLine, Server};

/// FiveM's temporary ids for connecting players start past every real player id.
pub const FIRST_TEMP_ID: u32 = 65_536;
/// A waiting player silent this long has left (it resends its proof every 0.5 s).
pub const CONNECT_SILENT_US: u64 = 5_000_000;
/// Default `deferral_timeout`, in seconds.
pub const DEFAULT_DEFERRAL_TIMEOUT_S: u32 = 120;
/// Most joins one world holds between proof and Welcome (deferring and queued together, beyond `queue_size`'s own
/// bound), so a flood of proofs can't grow memory.
pub const MAX_CONNECTING: usize = 256;
/// SixM v0.5: most joins from one address (one /64 network on IPv6) whose mods are still being checked, so one host
/// can't hold every place above while never answering. An honest game answers within a second or so.
pub const MAX_CHECKING_PER_HOST: usize = 8;
/// Progress text shown before any script says something.
pub const CHECKING_TEXT: &str = "Checking your connection...";
/// Progress text while queued (the client adds the place).
pub const QUEUED_TEXT: &str = "The server is full: waiting for a free slot";

static NEXT_TEMP: AtomicU32 = AtomicU32::new(FIRST_TEMP_ID);
static NEXT_SEQ: AtomicU64 = AtomicU64::new(1);

/// A new temporary id, unique in this process until it wraps (after four billion joins).
fn next_temp() -> u32 {
    loop {
        let t = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
        if t >= FIRST_TEMP_ID {
            return t;
        }
        let _ = NEXT_TEMP.compare_exchange(t.wrapping_add(1), FIRST_TEMP_ID, Ordering::Relaxed, Ordering::Relaxed);
    }
}

fn next_seq() -> u64 {
    NEXT_SEQ.fetch_add(1, Ordering::Relaxed)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// SixM v0.5: waiting for the game to report its mods; refused once `deadline_us` passes.
    Mods { deadline_us: u64 },
    /// Scripts are checking the join; refused once `deadline_us` passes.
    Deferring { deadline_us: u64 },
    /// Waiting for a free slot.
    Queued,
}

/// A join between the identity proof and Welcome.
pub(crate) struct Pending {
    pub temp: u32,
    pub addr: SocketAddr,
    pub name: String,
    pub version: [u16; 3],
    pub salt: [u8; 16],
    pub key: [u8; 32],
    pub nonce: [u8; 32],
    /// SixM (protocol 27): the encrypted channel the proof came in on.
    pub channel: ChannelId,
    pub identifiers: Vec<String>,
    /// SixM (protocol 29): what its game runs on.
    pub game_host: HostInfo,
    pub last_heard_us: u64,
    /// When it proved itself.
    pub since_us: u64,
    pub stage: Stage,
    /// The newest progress text (scripts' `deferrals.update`), cut to [`MAX_CONNECTING_TEXT`].
    pub text: String,
    /// Higher goes first in the queue.
    pub priority: i32,
    /// Assigned on first queue entry. A reconnect keeps this order through a new script check.
    pub seq: Option<u64>,
    /// The last Connecting sent: (text, position, queued).
    pub sent: Option<(String, u16, u16)>,
    /// SixM v0.5: the mod report so far, and the warning to show once in the game.
    pub mods: mods::Report,
    pub warning: Option<String>,
    pub card: CardSide,
}

/// SixM (protocol 39): the card a script shows this player, and their answer to it.
#[derive(Default)]
pub(crate) struct CardSide {
    /// Its number and JSON.
    shown: Option<(u32, String)>,
    /// How many times what is shown changed.
    change: u16,
    last: u32,
    answer: AnswerIn,
    /// Bytes of cards that may go out now, and when that was; whole answers taken likewise.
    room: Option<(f64, u64)>,
    answered: Option<(f64, u64)>,
    /// An answer was ignored, and the log says so, once.
    ignored: bool,
}

/// Someone may take their time over a form: taking a card and answering it give scripts and player `deferral_timeout` anew,
/// but no join is checked for longer than this (or than `deferral_timeout`, if that is more).
pub const MOST_WITH_CARDS_US: u64 = 900_000_000;
/// How fast a waiting player gets cards, in bytes a second, and how much at once.
const CARD_RATE: f64 = 512.0 * 1024.0;
const CARD_BURST: f64 = 128.0 * 1024.0;
/// How many answers a second reach scripts from one player, and how many at once.
const ANSWER_RATE: f64 = 2.0;
const ANSWER_BURST: f64 = 4.0;

/// Takes `cost` from a budget that refills by `rate` a second up to `burst`.
fn afford(budget: &mut Option<(f64, u64)>, cost: f64, rate: f64, burst: f64, now_us: u64) -> bool {
    let (left, at) = budget.unwrap_or((burst, now_us));
    let left = (left + now_us.saturating_sub(at) as f64 / 1e6 * rate).min(burst);
    let ok = left >= cost;
    *budget = Some((if ok { left - cost } else { left }, now_us));
    ok
}

impl CardSide {
    fn show(&mut self, json: Option<String>) {
        self.change = self.change.wrapping_add(1);
        self.answer = AnswerIn::default();
        self.shown = json.map(|json| {
            self.last = self.last.wrapping_add(1).max(1);
            (self.last, json)
        });
    }

    /// What is shown now; `None`: there never was a card.
    fn offer(&self) -> Option<CardMsg> {
        let (card, size) = self.shown.as_ref().map_or((0, 0), |(id, json)| (*id, json.len() as u32));
        (self.change != 0 || card != 0).then_some(CardMsg::Offer { card, size, change: self.change })
    }
}

impl Pending {
    fn card_packet(&self, m: CardMsg) -> (Packet, SocketAddr) {
        (on_channel(raw(Message::Card(m)), self.channel), self.addr)
    }

    /// Why this join ended, for the log. Before the mod check is done no line has named the player yet.
    fn ended(&self, why: &str) -> String {
        if matches!(self.stage, Stage::Mods { .. }) { format!("{why} ({:?} from {}, mods not checked yet)", self.name, self.addr) } else { why.into() }
    }

    /// This join's answer now, for its channel.
    fn packet(&self) -> (Packet, SocketAddr) {
        (on_channel(raw(self.message()), self.channel), self.addr)
    }

    fn message(&self) -> Message {
        if matches!(self.stage, Stage::Mods { .. }) {
            return Message::ModsRequest { nonce: self.nonce };
        }
        let (text, position, queued) = self.sent.clone().unwrap_or_else(|| (self.text.clone(), 0, 0));
        Message::Connecting { text, position, queued }
    }
}

/// SixM (protocol 27): `p` for the encrypted channel `channel`.
pub(crate) fn on_channel(mut p: Packet, channel: ChannelId) -> Packet {
    p.header.channel = channel;
    p
}

/// What counts as one host for [`MAX_CHECKING_PER_HOST`].
fn host(addr: SocketAddr) -> std::net::IpAddr {
    match addr.ip().to_canonical() {
        std::net::IpAddr::V6(ip) => std::net::Ipv6Addr::from(u128::from(ip) >> 64 << 64).into(),
        v4 => v4,
    }
}

/// Cuts `text` to [`MAX_CONNECTING_TEXT`] bytes on a character boundary and drops control characters.
pub fn clean_text(text: &str) -> String {
    let mut s: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    if s.len() > MAX_CONNECTING_TEXT {
        let mut end = MAX_CONNECTING_TEXT;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s.truncate(end);
    }
    s
}

/// One join waiting, as the host sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectingInfo {
    pub temp: u32,
    pub name: String,
    pub identifiers: Vec<String>,
    pub stage: Stage,
    pub priority: i32,
    /// Place in the queue (1 = next), 0 before it.
    pub position: u16,
}

impl Server {
    /// SixM v0.3: scripts check joins (`playerConnecting` with deferrals). Off: joins skip straight to the queue.
    pub fn set_deferrals(&mut self, on: bool) {
        for world in self.buckets.values_mut() {
            world.deferrals = on;
        }
        self.deferrals = on;
    }

    /// The join that proved `key` from `from` starts waiting (called from `admit` once bans, the allowlist and the
    /// name passed). A reconnect of a join already waiting here (same identity) takes its place in the queue.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn start_connecting(
        &mut self,
        from: SocketAddr,
        name: String,
        version: [u16; 3],
        salt: [u8; 16],
        key: [u8; 32],
        nonce: [u8; 32],
        channel: ChannelId,
        identifiers: Vec<String>,
        game_host: HostInfo,
        now_us: u64,
        out: &mut Vec<(Packet, SocketAddr)>,
    ) {
        let mut seq = None;
        let mut priority = 0;
        let olds: Vec<usize> = (0..self.connecting.len()).rev().filter(|&i| self.connecting[i].addr == from || self.connecting[i].key == key).collect();
        for i in olds {
            let old = self.connecting.remove(i);
            if old.key == key && old.seq.is_some() {
                seq = old.seq;
                priority = old.priority;
            }
            if old.addr != from {
                let (p, to) = self.refuse(old.addr, RefuseReason::Identity, "you started joining again from another place".into());
                out.push((on_channel(p, old.channel), to));
            }
            self.log.push(LogLine::ConnectEnded { temp: old.temp, why: "joined again".into() });
        }
        if self.connecting.len() >= MAX_CONNECTING {
            out.push(self.refuse(from, RefuseReason::Full, "too many players are joining right now: try again in a minute".into()));
            return;
        }
        let checking = |p: &&Pending| matches!(p.stage, Stage::Mods { .. }) && host(p.addr) == host(from);
        if self.cfg.mods.active() && self.connecting.iter().filter(checking).count() >= MAX_CHECKING_PER_HOST {
            out.push(self.refuse(from, RefuseReason::Full, "too many players are joining from your network right now: try again in a minute".into()));
            return;
        }
        let temp = next_temp();
        let p = Pending {
            temp,
            addr: from,
            name,
            version,
            salt,
            key,
            nonce,
            channel,
            identifiers,
            game_host,
            last_heard_us: now_us,
            since_us: now_us,
            stage: Stage::Mods { deadline_us: now_us.saturating_add(mods::REPORT_TIMEOUT_US) },
            text: String::new(),
            priority,
            seq,
            sent: None,
            mods: Default::default(),
            warning: None,
            card: Default::default(),
        };
        if self.cfg.mods.active() {
            out.push(p.packet());
            self.connecting.push(p);
        } else {
            self.connecting_checked(p, now_us, out);
        }
    }

    /// The mod policy (if any) let the join on: scripts hear of it and check it, or it goes straight to the queue.
    fn connecting_checked(&mut self, mut p: Pending, now_us: u64, out: &mut Vec<(Packet, SocketAddr)>) {
        if self.deferrals {
            p.stage = Stage::Deferring { deadline_us: now_us.saturating_add(u64::from(self.cfg.deferral_timeout_s) * 1_000_000) };
            p.text = CHECKING_TEXT.into();
            p.sent = Some((p.text.clone(), 0, 0));
            out.push(p.packet());
        } else {
            p.stage = Stage::Queued;
            p.text = QUEUED_TEXT.into();
            p.seq.get_or_insert_with(next_seq);
        }
        self.log.push(LogLine::Connecting { temp: p.temp, name: p.name.clone(), addr: p.addr, identifiers: p.identifiers.clone() });
        self.connecting.push(p);
    }

    /// SixM v0.5 (protocol 19): part of a waiting player's mod report. The last one decides: refused with the mods'
    /// names, or on to scripts and the queue (with a warning to show in the game). Anything else is ignored.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn mods_report(&mut self, from: SocketAddr, nonce: &[u8; 32], channel: &ChannelId, total: u16, part: u8, list: Vec<ModEntry>, now_us: u64, out: &mut Vec<(Packet, SocketAddr)>) {
        let asked = |p: &Pending| p.addr == from && p.nonce == *nonce && p.channel == *channel && matches!(p.stage, Stage::Mods { .. });
        let Some(i) = self.connecting.iter().position(asked) else { return };
        self.connecting[i].last_heard_us = now_us;
        if !self.connecting[i].mods.add(total, part, list) {
            return;
        }
        let mut p = self.connecting.remove(i);
        let verdict = self.cfg.mods.judge(&std::mem::take(&mut p.mods));
        self.log.push(LogLine::Mods { name: p.name.clone(), addr: from, mods: verdict.log });
        if let Some(text) = verdict.refuse {
            out.push(self.refuse_pending((from, p.nonce, p.channel), RefuseReason::Rejected, text, now_us));
            return;
        }
        p.warning = verdict.warn;
        self.connecting_checked(p, now_us, out);
    }

    /// A waiting player resent its proof: it is still there. `true`: it was waiting here (answered).
    pub(crate) fn connecting_proof(&mut self, from: SocketAddr, nonce: &[u8; 32], key: &[u8; 32], channel: &ChannelId, now_us: u64, out: &mut Vec<(Packet, SocketAddr)>) -> bool {
        let Some(p) = self.connecting.iter_mut().find(|p| p.addr == from && p.nonce == *nonce && p.key == *key && p.channel == *channel) else {
            return false;
        };
        p.last_heard_us = now_us;
        out.push(p.packet());
        out.extend(p.card.offer().map(|m| p.card_packet(m)));
        true
    }

    /// SixM (protocol 39): a waiting player asks for pieces of the card it is shown, or answers it.
    pub(crate) fn connecting_card(&mut self, from: SocketAddr, channel: &ChannelId, m: CardMsg, now_us: u64, out: &mut Vec<(Packet, SocketAddr)>) {
        let Some(p) = self.connecting.iter_mut().find(|p| p.addr == from && p.channel == *channel) else { return };
        let Some((id, json)) = &p.card.shown else { return };
        let again = matches!(m, CardMsg::Get { card, from: 0, .. } | CardMsg::Answer { card, .. } if card == *id);
        if let (Stage::Deferring { deadline_us }, true) = (&mut p.stage, again) {
            let fresh = now_us.saturating_add(u64::from(self.cfg.deferral_timeout_s) * 1_000_000);
            *deadline_us = (*deadline_us).max(fresh.min(p.since_us.saturating_add(MOST_WITH_CARDS_US)));
        }
        match m {
            CardMsg::Get { card, from, count } if card == *id => {
                for m in card::pieces(card, json, from, count) {
                    let CardMsg::Piece { data, .. } = &m else { continue };
                    if !afford(&mut p.card.room, data.len() as f64, CARD_RATE, CARD_BURST, now_us) {
                        break; // it asks again
                    }
                    out.push((on_channel(raw(Message::Card(m)), p.channel), p.addr));
                }
            }
            CardMsg::Answer { card, n, piece, pieces, data } if card == *id => {
                let (have, whole) = p.card.answer.push(n, piece, pieces, data);
                if let Some(have) = have {
                    out.push(p.card_packet(CardMsg::Got { card, n, have }));
                }
                let temp = p.temp;
                match whole.map(String::from_utf8) {
                    None => {}
                    Some(Ok(data)) if afford(&mut p.card.answered, 1.0, ANSWER_RATE, ANSWER_BURST, now_us) => self.log.push(LogLine::CardAnswer { temp, card, data }),
                    Some(_) if !std::mem::replace(&mut p.card.ignored, true) => {
                        self.log.push(LogLine::ConnectNote { temp, text: "answers to cards are ignored: they aren't text, or there are too many".into() });
                    }
                    Some(_) => {}
                }
            }
            _ => {}
        }
    }

    /// SixM (protocol 39): shows join `temp` a card (JSON, at most [`card::MAX_CARD`] bytes) in place of any before it, with
    /// `text` for players whose game can't draw it. The answer comes as [`LogLine::CardAnswer`]. `false`: no such join is
    /// being checked.
    pub fn connect_card(&mut self, temp: u32, json: String, text: &str) -> bool {
        if json.len() > card::MAX_CARD || !self.connect_text(temp, text) {
            return false;
        }
        self.connect_show(temp, Some(json));
        true
    }

    fn connect_show(&mut self, temp: u32, json: Option<String>) {
        let Some(world) = self.connecting_world(temp) else { return };
        let p = world.connecting.iter_mut().find(|p| p.temp == temp).expect("found above");
        if json.is_none() && p.card.shown.is_none() {
            return;
        }
        p.card.show(json);
        let offer = p.card.offer().map(|m| p.card_packet(m));
        self.outbox.extend(offer);
    }

    /// A Bye (session 0) from a waiting player: it left.
    pub(crate) fn connecting_bye(&mut self, from: SocketAddr, channel: &ChannelId) -> bool {
        let Some(i) = self.connecting.iter().position(|p| p.addr == from && p.channel == *channel) else { return false };
        let p = self.connecting.remove(i);
        self.log.push(LogLine::ConnectEnded { temp: p.temp, why: p.ended("left while connecting") });
        true
    }

    /// A Refuse that ends a waiting join: sent, and kept so a proof resent because it was lost hears it again.
    pub(crate) fn refuse_pending(&mut self, p: (SocketAddr, [u8; 32], ChannelId), reason: RefuseReason, text: String, now_us: u64) -> (Packet, SocketAddr) {
        let (pkt, to) = self.refuse(p.0, reason, text);
        let pkt = on_channel(pkt, p.2);
        if self.auth_refused.len() >= 64 {
            self.auth_refused.pop_front();
        }
        self.auth_refused.push_back((p.0, p.1, pkt.clone(), now_us));
        (pkt, to)
    }

    pub(crate) fn is_connecting(&self, from: SocketAddr) -> bool {
        self.connecting.iter().any(|p| p.addr == from)
    }

    fn connecting_world(&mut self, temp: u32) -> Option<&mut Server> {
        if self.connecting.iter().any(|p| p.temp == temp) {
            return Some(self);
        }
        self.buckets.values_mut().find(|w| w.connecting.iter().any(|p| p.temp == temp))
    }

    /// SixM v0.3: a script's progress text for a join it is checking (`deferrals.update`), in place of any card.
    /// The player hears it at once. `false`: no such join is being checked.
    pub fn connect_update(&mut self, temp: u32, text: &str) -> bool {
        let is = self.connect_text(temp, text);
        if is {
            self.connect_show(temp, None);
        }
        is
    }

    fn connect_text(&mut self, temp: u32, text: &str) -> bool {
        let Some(world) = self.connecting_world(temp) else { return false };
        let p = world.connecting.iter_mut().find(|p| p.temp == temp).expect("found above");
        if !matches!(p.stage, Stage::Deferring { .. }) {
            return false;
        }
        p.text = clean_text(text);
        p.sent = Some((p.text.clone(), 0, 0));
        let pkt = p.packet();
        self.outbox.push(pkt);
        true
    }

    /// SixM v0.3: scripts finished checking join `temp`: `Ok` lets it on to the queue (and in, if there is room),
    /// `Err(reason)` refuses it with that reason. `false`: no such join is being checked (it left, timed out or was
    /// already decided).
    pub fn connect_done(&mut self, temp: u32, verdict: Result<(), String>, now_us: u64) -> bool {
        // A script can finish before the next tick but after its deadline.
        self.expire_connecting(now_us);
        let Some(world) = self.connecting_world(temp) else { return false };
        let i = world.connecting.iter().position(|p| p.temp == temp).expect("found above");
        if !matches!(world.connecting[i].stage, Stage::Deferring { .. }) {
            return false;
        }
        match verdict {
            Ok(()) => {
                let p = &mut world.connecting[i];
                p.stage = Stage::Queued;
                p.seq.get_or_insert_with(next_seq);
                p.text = QUEUED_TEXT.into();
                if p.card.shown.is_some() {
                    p.card.show(None);
                    let offer = p.card.offer().map(|m| p.card_packet(m));
                    world.outbox.extend(offer);
                }
            }
            Err(reason) => {
                let p = world.connecting.remove(i);
                let reason = clean_text(&reason);
                let text = if reason.trim().is_empty() { "a server script refused your connection".to_string() } else { reason };
                let pkt = world.refuse_pending((p.addr, p.nonce, p.channel), RefuseReason::Rejected, text.clone(), now_us);
                world.outbox.push(pkt);
                world.log.push(LogLine::ConnectEnded { temp, why: format!("refused by a script: {text}") });
            }
        }
        let mut lines: Vec<LogLine> = Vec::new();
        let mut packets = Vec::new();
        for w in self.buckets.values_mut() {
            lines.append(&mut w.log);
            packets.append(&mut w.outbox);
        }
        self.log.extend(lines);
        self.outbox.extend(packets);
        let more = self.run_queue(now_us);
        self.outbox.extend(more);
        true
    }

    /// SixM v0.3: join `temp`'s queue priority (higher goes first; 0 by default). The host sets it from the ACE
    /// principals the join's identifiers hold (`queue_priority`).
    pub fn set_connect_priority(&mut self, temp: u32, priority: i32) -> bool {
        let Some(world) = self.connecting_world(temp) else { return false };
        let p = world.connecting.iter_mut().find(|p| p.temp == temp).expect("found above");
        p.priority = priority;
        true
    }

    /// SixM v0.3: every join between proof and Welcome, in every world: still being checked first, then the queue in order.
    pub fn connecting(&self) -> Vec<ConnectingInfo> {
        let order = self.queue_order();
        let mut v: Vec<ConnectingInfo> = self
            .worlds()
            .flat_map(|(_, w)| w.connecting.iter())
            .filter(|p| p.stage != Stage::Queued)
            .map(|p| ConnectingInfo { temp: p.temp, name: p.name.clone(), identifiers: p.identifiers.clone(), stage: p.stage, priority: p.priority, position: 0 })
            .collect();
        for (i, (world, temp)) in order.iter().enumerate() {
            let w = self.worlds().find(|(id, _)| id == world).expect("listed").1;
            let p = w.connecting.iter().find(|p| p.temp == *temp).expect("listed");
            let position = u16::try_from(i + 1).unwrap_or(u16::MAX);
            v.push(ConnectingInfo { temp: p.temp, name: p.name.clone(), identifiers: p.identifiers.clone(), stage: p.stage, priority: p.priority, position });
        }
        v
    }

    /// Queued joins of every world in admission order: (world, temp).
    fn queue_order(&self) -> Vec<(u8, u32)> {
        let mut q: Vec<(i32, u64, u8, u32)> = self
            .worlds()
            .flat_map(|(id, w)| w.connecting.iter().filter(|p| p.stage == Stage::Queued).map(move |p| (p.priority, p.seq.expect("queued joins have a sequence"), id, p.temp)))
            .collect();
        q.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        q.into_iter().map(|(_, _, w, t)| (w, t)).collect()
    }

    /// Ends joins whose player went silent and deferrals past their deadline, in every world.
    pub(crate) fn expire_connecting(&mut self, now_us: u64) {
        let worlds: Vec<u8> = self.worlds().map(|(id, _)| id).collect();
        for id in worlds {
            let w = if id == 0 { &mut *self } else { self.buckets.get_mut(&id).expect("listed") };
            let mut i = 0;
            while i < w.connecting.len() {
                let p = &w.connecting[i];
                if now_us.saturating_sub(p.last_heard_us) > CONNECT_SILENT_US {
                    let p = w.connecting.remove(i);
                    w.log.push(LogLine::ConnectEnded { temp: p.temp, why: p.ended("left while connecting") });
                    continue;
                }
                let deadline = match p.stage {
                    Stage::Mods { deadline_us } => Some((deadline_us, "your game took too long to report its mods to this server: try again", "mod report timed out")),
                    Stage::Deferring { deadline_us } => Some((deadline_us, "the server took too long to check your connection: try again", "deferral timed out")),
                    Stage::Queued => None,
                };
                if let Some((deadline_us, text, why)) = deadline {
                    if now_us >= deadline_us {
                        let p = w.connecting.remove(i);
                        let text = text.to_string();
                        let pkt = w.refuse_pending((p.addr, p.nonce, p.channel), RefuseReason::Rejected, text, now_us);
                        w.outbox.push(pkt);
                        w.log.push(LogLine::ConnectEnded { temp: p.temp, why: p.ended(why) });
                        continue;
                    }
                }
                i += 1;
            }
            if id != 0 {
                let w = self.buckets.get_mut(&id).expect("listed");
                let (mut lines, mut packets) = (std::mem::take(&mut w.log), std::mem::take(&mut w.outbox));
                self.log.append(&mut lines);
                self.outbox.append(&mut packets);
            }
        }
    }

    /// Admits queued joins while there is room, in queue order; tells the rest their place, and refuses those past
    /// `queue_size`. Call on the root after anything that may free a slot or queue a join.
    pub(crate) fn run_queue(&mut self, now_us: u64) -> Vec<(Packet, SocketAddr)> {
        let mut out = Vec::new();
        let order = self.queue_order();
        if order.is_empty() {
            return out;
        }
        let max = usize::from(self.cfg.max_players);
        let mut waiting = Vec::new();
        for (world, temp) in order {
            if self.player_count() < max {
                let reserved: Vec<u8> = self.worlds().filter(|(id, _)| *id != world).flat_map(|(_, w)| w.players.keys().copied()).collect();
                let w = if world == 0 { &mut *self } else { self.buckets.get_mut(&world).expect("listed") };
                let i = w.connecting.iter().position(|p| p.temp == temp).expect("listed");
                let p = w.connecting.remove(i);
                w.join_now(p, now_us, &mut out, &reserved);
                if world != 0 {
                    let w = self.buckets.get_mut(&world).expect("listed");
                    let (mut lines, mut cmds) = (std::mem::take(&mut w.log), std::mem::take(&mut w.commands));
                    self.log.append(&mut lines);
                    self.commands.append(&mut cmds);
                }
            } else {
                waiting.push((world, temp));
            }
        }
        let size = self.cfg.queue_size as usize;
        let total = u16::try_from(waiting.len().min(size)).unwrap_or(u16::MAX);
        for (i, (world, temp)) in waiting.into_iter().enumerate() {
            let w = if world == 0 { &mut *self } else { self.buckets.get_mut(&world).expect("listed") };
            let at = w.connecting.iter().position(|p| p.temp == temp).expect("listed");
            if i >= size {
                let p = w.connecting.remove(at);
                let text = if size == 0 {
                    format!("server is full ({} players)", w.cfg.max_players)
                } else {
                    format!("server is full ({} players) and so is its queue ({size})", w.cfg.max_players)
                };
                out.push(w.refuse_pending((p.addr, p.nonce, p.channel), RefuseReason::Full, text, now_us));
                w.log.push(LogLine::ConnectEnded { temp, why: "server and queue full".into() });
            } else {
                let p = &mut w.connecting[at];
                let now = (p.text.clone(), u16::try_from(i + 1).unwrap_or(u16::MAX), total);
                if p.sent.as_ref() != Some(&now) {
                    p.sent = Some(now);
                    out.push(p.packet());
                }
            }
            if world != 0 {
                let w = self.buckets.get_mut(&world).expect("listed");
                let mut lines = std::mem::take(&mut w.log);
                self.log.append(&mut lines);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_host_is_an_ipv4_address_or_an_ipv6_network() {
        let h = |s: &str| host(s.parse().unwrap());
        assert_eq!(h("25.1.2.3:1"), h("[::ffff:25.1.2.3]:2"));
        assert_ne!(h("25.1.2.3:1"), h("25.1.2.4:1"));
        assert_eq!(h("[2001:db8:0:1::5]:1"), h("[2001:db8:0:1:ffff::9]:2"));
        assert_ne!(h("[2001:db8:0:1::5]:1"), h("[2001:db8:0:2::5]:1"));
    }
}
