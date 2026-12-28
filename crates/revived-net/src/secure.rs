//! SixM (protocol 27): encrypted channels (docs/protocol.md "Encrypted channel").
//!
//! Before anything that says who a player is, the client sends a one-time X25519 key and the server answers with its
//! own, signed with the key players know it by. Both derive one key per direction from the two, and every packet after
//! that is sealed with ChaCha20-Poly1305. The channel's id is the hash of the server's key and both one-time keys; the
//! password hash and the player's identity proof cover it.
//!
//! So a server in the middle can pass datagrams on, as a router does, but it can't use a proof it was given on another
//! server, and it can't read, change or take over a session it passes on.
//!
//! No I/O and no clock here: [`crate::Socket`] does both.

use std::cell::Cell;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr, SocketAddr};

use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce};
use revived_proto::{ChannelId, Message, Packet, MAGIC, PROTO};
use x25519_dalek::{x25519, X25519_BASEPOINT_BYTES};

use crate::identity::random_bytes;
use crate::Identity;

/// First bytes of a sealed datagram.
pub const SEALED_MAGIC: [u8; 4] = *b"SXS1";
/// Magic, channel tag and counter: sent in the clear, covered by the seal.
const HEAD: usize = 12;
const TAG: usize = 16;
/// Magic and protocol version of the packet inside, the same for every packet of a channel, so not sent.
const IMPLIED: usize = 6;
/// What sealing adds to a packet.
pub const SEALED_OVERHEAD: usize = HEAD + TAG - IMPLIED;
/// Counters with this bit are packets sealed ahead of time ([`Channel::seal`]); they are numbered and checked apart.
const AHEAD: u32 = 1 << 31;

const CHANNEL_CONTEXT: &[u8] = b"SixM channel v1\0";
const TO_SERVER_CONTEXT: &[u8] = b"SixM channel to server v1\0";
const TO_CLIENT_CONTEXT: &[u8] = b"SixM channel to client v1\0";

/// How often an unanswered key request is sent again.
pub const REQUEST_EVERY_US: u64 = 500_000;
/// A channel the server's players and joins don't need ([`Channels::keep`]) is forgotten this long after it was made or
/// last needed, whatever it sends.
const LAPSE_US: u64 = 10_000_000;
/// Most of those, in all: ones nothing valid came over, which forged addresses can make, and ones in use. Past it the
/// oldest goes. Apart, so forged requests don't push out a player who is on the way in.
const MAX_UNUSED: usize = 256;
const MAX_USED: usize = 1024;
/// And of either kind from one host (one /64 network on IPv6).
const MAX_PER_HOST: usize = 16;
/// Key requests answered a second (each costs about 0.1 ms), and how many at once after a quiet time. Forged addresses
/// can use this up, which keeps new players out while it lasts but never touches those already in.
const ANSWERS_PER_S: u64 = 200;
const ANSWERS_BURST: u64 = 100;
/// Of those, for one host.
const ANSWERS_PER_HOST_S: u32 = 20;
/// Most hosts counted in one second; past it only the limit for all applies.
const MAX_HOSTS: usize = 4096;

/// `files` (the address the server says its files are at) is in it, so the signature of the channel covers that too.
fn channel_id(server: &[u8; 32], client_key: &[u8; 32], server_key: &[u8; 32], files: &str) -> ChannelId {
    revived_proto::sha256(&[CHANNEL_CONTEXT, &PROTO.to_le_bytes(), server, client_key, server_key, files.as_bytes()].concat())
}

/// Which copies of a counter arrived: the newest 960 or more, any order.
#[derive(Default)]
struct Window {
    newest: Option<u32>,
    bits: [u64; Window::BLOCKS as usize],
}

impl Window {
    const BLOCKS: u32 = 16;

    fn fresh(&self, n: u32) -> bool {
        let Some(newest) = self.newest else { return true };
        if n > newest {
            return true;
        }
        newest / 64 - n / 64 < Self::BLOCKS && self.bits[(n / 64 % Self::BLOCKS) as usize] & 1 << (n % 64) == 0
    }

    fn mark(&mut self, n: u32) {
        let was = self.newest.map_or(0, |v| v / 64);
        if self.newest.is_none_or(|v| n > v) {
            for b in (was + 1..=n / 64).rev().take(Self::BLOCKS as usize) {
                self.bits[(b % Self::BLOCKS) as usize] = 0;
            }
            self.newest = Some(n);
        }
        self.bits[(n / 64 % Self::BLOCKS) as usize] |= 1 << (n % 64);
    }
}

/// One side of an encrypted channel.
pub struct Channel {
    pub id: ChannelId,
    seal: ChaCha20Poly1305,
    open: ChaCha20Poly1305,
    /// The next counter, and the next one ahead of time. A counter is never used twice with one key.
    next: Cell<u32>,
    next_ahead: Cell<u32>,
    seen: [Window; 2],
}

fn nonce(counter: u32) -> Nonce {
    let mut n = [0u8; 12];
    n[..4].copy_from_slice(&counter.to_le_bytes());
    n.into()
}

impl Channel {
    /// `None`: the other side's key is one that makes the secret predictable.
    fn new(id: ChannelId, ours: [u8; 32], theirs: [u8; 32], is_server: bool) -> Option<Self> {
        let shared = x25519(ours, theirs);
        if shared == [0; 32] {
            return None;
        }
        let key = |context: &[u8]| ChaCha20Poly1305::new(&revived_proto::sha256(&[context, &id, &shared].concat()).into());
        let (up, down) = (key(TO_SERVER_CONTEXT), key(TO_CLIENT_CONTEXT));
        let (seal, open) = if is_server { (down, up) } else { (up, down) };
        Some(Self { id, seal, open, next: Cell::new(0), next_ahead: Cell::new(AHEAD), seen: Default::default() })
    }

    fn tag(&self) -> [u8; 4] {
        self.id[..4].try_into().expect("four bytes")
    }

    /// `packet` as a sealed datagram. `ahead`: it is kept and may be sent after any number of later ones (the client's
    /// parting Bye).
    pub fn seal(&self, packet: &Packet, ahead: bool) -> revived_proto::Result<Vec<u8>> {
        let plain = packet.encode()?;
        let next = if ahead { &self.next_ahead } else { &self.next };
        let counter = next.get();
        let last = if ahead { u32::MAX } else { AHEAD - 1 };
        if counter == last {
            return Err(revived_proto::Error::BadValue("this session has sent too many packets: join again"));
        }
        next.set(counter + 1);
        let mut out = Vec::with_capacity(plain.len() + SEALED_OVERHEAD);
        out.extend_from_slice(&SEALED_MAGIC);
        out.extend_from_slice(&self.tag());
        out.extend_from_slice(&counter.to_le_bytes());
        let sealed = self.seal.encrypt(&nonce(counter), Payload { msg: &plain[IMPLIED..], aad: &out });
        out.extend(sealed.map_err(|_| revived_proto::Error::BadValue("can't be sealed"))?);
        Ok(out)
    }

    /// The packet in a sealed datagram of this channel, once.
    fn open(&mut self, b: &[u8]) -> Option<Packet> {
        let counter = u32::from_le_bytes(b.get(8..HEAD)?.try_into().ok()?);
        let (lane, n) = ((counter >> 31) as usize, counter & !AHEAD);
        if !self.seen[lane].fresh(n) {
            return None;
        }
        let inner = self.open.decrypt(&nonce(counter), Payload { msg: &b[HEAD..], aad: &b[..HEAD] }).ok()?;
        self.seen[lane].mark(n);
        let mut plain = Vec::with_capacity(IMPLIED + inner.len());
        plain.extend_from_slice(&MAGIC.to_le_bytes());
        plain.extend_from_slice(&PROTO.to_le_bytes());
        plain.extend(inner);
        let mut p = Packet::decode(&plain).ok()?;
        p.header.channel = self.id;
        Some(p)
    }
}

/// The channel tag of a sealed datagram; `None`: it isn't one.
pub fn sealed_tag(b: &[u8]) -> Option<[u8; 4]> {
    (b.len() >= HEAD + TAG && b[..4] == SEALED_MAGIC).then(|| b[4..8].try_into().expect("four bytes"))
}

/// The client's half of the opening, before the server answered.
pub struct Offer {
    secret: [u8; 32],
    key: [u8; 32],
}

impl Offer {
    pub fn new() -> std::io::Result<Self> {
        let secret = random_bytes()?;
        Ok(Self { secret, key: x25519(secret, X25519_BASEPOINT_BYTES) })
    }

    pub fn request(&self) -> Packet {
        crate::raw(Message::KeyRequest { key: self.key })
    }

    /// The server's answer: its proven key, the channel, and where its files are (empty: at its own address). `None`: not an
    /// answer to this request, or not signed.
    pub fn accept(&self, answer: &Packet) -> Option<([u8; 32], Channel, String)> {
        let Message::ServerKey { server, key, signature, files } = &answer.msg else { return None };
        let id = channel_id(server, &self.key, key, files);
        if !revived_proto::verify_channel(server, signature, &id) {
            return None;
        }
        Some((*server, Channel::new(id, self.secret, *key, false)?, files.clone()))
    }
}

struct Held {
    channel: Channel,
    addr: SocketAddr,
    /// A valid packet came over it.
    used: bool,
    /// A player or a waiting join has it.
    kept: bool,
    /// When it was made or last kept.
    since_us: u64,
    /// The client's key and our answer, to give the same one when the request comes again.
    request: [u8; 32],
    answer: Vec<u8>,
}

/// The server's side: its key and every channel it holds.
pub struct Channels {
    identity: Identity,
    files: String,
    held: HashMap<[u8; 4], Held>,
    allowance: u64, // answers, in millionths
    allowance_at_us: u64,
    /// Answers per host in the second that began at `swept_us`.
    asked: HashMap<IpAddr, u32>,
    swept_us: u64,
}

fn host(addr: SocketAddr) -> IpAddr {
    match addr.ip().to_canonical() {
        IpAddr::V6(ip) => Ipv6Addr::from(u128::from(ip) >> 64 << 64).into(),
        v4 => v4,
    }
}

impl Channels {
    /// `files`: where the server's files are, for clients; empty: at its own address.
    pub fn new(identity: Identity, files: String) -> Self {
        Self { identity, files, held: HashMap::new(), allowance: ANSWERS_BURST * 1_000_000, allowance_at_us: 0, asked: HashMap::new(), swept_us: 0 }
    }

    /// The answer to a [`Message::KeyRequest`] from `from`, as a datagram.
    pub fn answer(&mut self, request: [u8; 32], from: SocketAddr, now_us: u64) -> Option<Vec<u8>> {
        self.sweep(now_us);
        if let Some(h) = self.held.values().find(|h| h.addr == from && h.request == request) {
            return Some(h.answer.clone());
        }
        if self.asked.get(&host(from)).is_some_and(|n| *n >= ANSWERS_PER_HOST_S) {
            return None;
        }
        let earned = now_us.saturating_sub(self.allowance_at_us).saturating_mul(ANSWERS_PER_S);
        self.allowance = self.allowance.saturating_add(earned).min(ANSWERS_BURST * 1_000_000);
        self.allowance_at_us = now_us;
        self.allowance = self.allowance.checked_sub(1_000_000)?;
        if self.asked.len() < MAX_HOSTS || self.asked.contains_key(&host(from)) {
            *self.asked.entry(host(from)).or_default() += 1;
        }
        let secret = random_bytes().ok()?;
        let key = x25519(secret, X25519_BASEPOINT_BYTES);
        let server = self.identity.server_key();
        let id = channel_id(&server, &request, &key, &self.files);
        let channel = Channel::new(id, secret, request, true)?;
        let tag = channel.tag();
        if self.held.contains_key(&tag) {
            return None; // one in four billion: the client asks again
        }
        let answer = crate::raw(Message::ServerKey { server, key, signature: self.identity.sign_channel(&id), files: self.files.clone() }).encode().ok()?;
        self.make_room(false, host(from));
        self.held.insert(tag, Held { channel, addr: from, used: false, kept: false, since_us: now_us, request, answer: answer.clone() });
        Some(answer)
    }

    /// Makes room for one more channel of `ip` that is `used` or not, and not kept.
    fn make_room(&mut self, used: bool, ip: IpAddr) {
        let all = if used { MAX_USED } else { MAX_UNUSED };
        for (of, most) in [(Some(ip), MAX_PER_HOST), (None, all)] {
            let same = |h: &Held| h.used == used && !h.kept && of.is_none_or(|ip| host(h.addr) == ip);
            let (mut n, mut oldest) = (0, None);
            for (tag, h) in self.held.iter().filter(|(_, h)| same(h)) {
                n += 1;
                if oldest.is_none_or(|(_, since)| h.since_us < since) {
                    oldest = Some((*tag, h.since_us));
                }
            }
            if let Some((tag, _)) = oldest.filter(|_| n >= most) {
                self.held.remove(&tag);
            }
        }
    }

    fn sweep(&mut self, now_us: u64) {
        if now_us.saturating_sub(self.swept_us) < 1_000_000 {
            return;
        }
        self.swept_us = now_us;
        self.asked.clear();
        self.held.retain(|_, h| h.kept || now_us.saturating_sub(h.since_us) < LAPSE_US);
    }

    /// The channels the server's players and waiting joins have now, on every tick. The others lapse.
    pub fn keep(&mut self, ids: &[ChannelId], now_us: u64) {
        for h in self.held.values_mut().filter(|h| h.kept) {
            (h.kept, h.since_us) = (false, now_us);
        }
        for id in ids {
            if let Some(h) = self.held.get_mut(&id[..4]).filter(|h| h.channel.id == *id) {
                h.kept = true;
            }
        }
        self.sweep(now_us);
    }

    /// Someone at this address has a player or a join here.
    pub fn is_kept(&self, addr: SocketAddr) -> bool {
        self.held.values().any(|h| h.kept && h.addr == addr)
    }

    /// Everyone with a channel.
    pub fn players(&self) -> std::collections::HashSet<SocketAddr> {
        self.held.values().map(|h| h.addr).collect()
    }

    /// The packet in a sealed datagram from `from`.
    pub fn open(&mut self, b: &[u8], from: SocketAddr) -> Option<Packet> {
        let tag = sealed_tag(b)?;
        let h = self.held.get_mut(&tag).filter(|h| h.addr == from)?;
        let p = h.channel.open(b)?;
        if !h.used {
            self.make_room(true, host(from));
            self.held.get_mut(&tag)?.used = true;
        }
        Some(p)
    }

    /// The channel a packet names, if it goes to the address that channel was made with.
    pub fn get(&self, id: &ChannelId, to: SocketAddr) -> Option<&Channel> {
        let tag: [u8; 4] = id[..4].try_into().expect("four bytes");
        self.held.get(&tag).filter(|h| h.channel.id == *id && h.addr == to).map(|h| &h.channel)
    }
}

/// How opening a channel to a server went.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dialed {
    /// The server proved `key`; packets can go. The first join of a server whose key wasn't known is this too. `files` is
    /// where it says its files are, empty: at its own address.
    Ready { key: [u8; 32], from: SocketAddr, files: String },
    /// The server proved another key than the one expected. Nothing about the player was sent, and nothing will be.
    Changed { expected: [u8; 32], key: [u8; 32] },
    /// No answer for [`crate::SERVER_TIMEOUT_US`].
    Silent,
}

/// The client's side: opens a channel, then holds it.
pub struct Dial {
    offer: Offer,
    expected: Option<[u8; 32]>,
    version: [u16; 3],
    /// Where requests went: only answers from there count.
    asked: Vec<SocketAddr>,
    started_us: Option<u64>,
    last_us: Option<u64>,
    channel: Option<Channel>,
    result: Option<Dialed>,
    told: bool,
}

impl Dial {
    /// `expected`: the key this server had before; `None`: any (the caller remembers it).
    pub fn new(expected: Option<[u8; 32]>, version: [u16; 3]) -> std::io::Result<Self> {
        Ok(Self { offer: Offer::new()?, expected, version, asked: Vec::new(), started_us: None, last_us: None, channel: None, result: None, told: false })
    }

    pub fn channel(&self) -> Option<&Channel> {
        self.channel.as_ref()
    }

    /// The requests due now, for the caller to send to `to`, and the outcome, once.
    pub fn poll(&mut self, to: SocketAddr, now_us: u64) -> (Vec<Packet>, Option<Dialed>) {
        let started = *self.started_us.get_or_insert(now_us);
        if self.result.is_none() && now_us.saturating_sub(started) > crate::SERVER_TIMEOUT_US {
            self.result = Some(Dialed::Silent);
        }
        if self.result.is_some() {
            let news = if std::mem::replace(&mut self.told, true) { None } else { self.result.clone() };
            return (Vec::new(), news);
        }
        if self.last_us.is_some_and(|t| now_us.saturating_sub(t) < REQUEST_EVERY_US) {
            return (Vec::new(), None);
        }
        self.last_us = Some(now_us);
        if !self.asked.contains(&to) {
            self.asked.push(to);
        }
        // Servers before protocol 27 don't know the request, but refuse a Hello of another version with a reason. This
        // one has no name, password or game in it. A server of our version ignores it.
        let blank = Message::Hello { name: String::new(), password_hash: [0; 32], version: self.version, exe_sha256: [0; 32] };
        (vec![self.offer.request(), crate::raw(blank)], None)
    }

    pub fn waiting_for(&self, from: SocketAddr) -> bool {
        self.result.is_none() && self.asked.contains(&from)
    }

    /// A [`Message::ServerKey`] arrived. `false`: it is no answer to our request.
    pub fn answered(&mut self, answer: &Packet, from: SocketAddr) -> bool {
        if !self.waiting_for(from) {
            return false;
        }
        let Some((key, channel, files)) = self.offer.accept(answer) else { return false };
        self.result = Some(match self.expected {
            Some(expected) if expected != key => Dialed::Changed { expected, key },
            _ => {
                self.channel = Some(channel);
                Dialed::Ready { key, from, files }
            }
        });
        true
    }

    /// The packet in a sealed datagram from the server.
    pub fn open(&mut self, b: &[u8]) -> Option<Packet> {
        let c = self.channel.as_mut().filter(|c| Some(c.tag()) == sealed_tag(b))?;
        c.open(b)
    }
}

/// Asks the server at `server`, or at `relay` if that one stays silent, for its key, without joining. For the launcher,
/// which checks it before it starts the game. Also returns where the server says its files are (empty: at its own
/// address). `None`: no answer within `wait`.
pub fn ask_key(server: SocketAddr, relay: Option<SocketAddr>, wait: std::time::Duration) -> std::io::Result<Option<([u8; 32], String)>> {
    let (start, offer) = (std::time::Instant::now(), Offer::new()?);
    let sock = std::net::UdpSocket::bind(if server.is_ipv6() { "[::]:0" } else { "0.0.0.0:0" })?;
    sock.set_read_timeout(Some(std::time::Duration::from_millis(50)))?;
    let request = offer.request().encode().map_err(std::io::Error::other)?;
    let relay = relay.filter(|r| r.is_ipv4() == server.is_ipv4() && *r != server);
    let direct = if relay.is_some() { wait / 2 } else { wait };
    let (mut next, mut relayed) = (std::time::Duration::ZERO, None);
    let mut buf = [0u8; 2048];
    while start.elapsed() < wait {
        if start.elapsed() >= next {
            next += std::time::Duration::from_micros(REQUEST_EVERY_US);
            for to in std::iter::once(server).chain(relay) {
                let _ = sock.send_to(&request, to);
            }
        }
        if let Ok((n, from)) = sock.recv_from(&mut buf) {
            let key = Packet::decode(&buf[..n]).ok().and_then(|p| offer.accept(&p)).map(|(key, _, files)| (key, files));
            match key {
                Some(k) if from == server => return Ok(Some(k)),
                Some(k) if Some(from) == relay => relayed = Some(k),
                _ => {}
            }
        }
        if relayed.is_some() && start.elapsed() >= direct {
            break;
        }
    }
    Ok(relayed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(port: u16) -> SocketAddr {
        SocketAddr::from(([25, 1, 2, 3], port))
    }

    fn ping(t0: u64) -> Packet {
        crate::raw(Message::Ping { t0 })
    }

    /// A client's channel and the server that holds the other end.
    fn open(server: &mut Channels, from: SocketAddr) -> Channel {
        let offer = Offer::new().unwrap();
        let answer = server.answer(offer.key, from, 0).unwrap();
        offer.accept(&Packet::decode(&answer).unwrap()).unwrap().1
    }

    #[test]
    fn both_ends_agree_and_nothing_else_opens() {
        let mut s = Channels::new(Identity::from_seed([1; 32]), String::new());
        let mut c = open(&mut s, at(1));
        let b = c.seal(&ping(7), false).unwrap();
        assert_eq!(b.len(), ping(7).encode().unwrap().len() + SEALED_OVERHEAD);
        assert!(s.open(&b, at(2)).is_none(), "from another address");
        for i in 0..b.len() {
            let mut bad = b.clone();
            bad[i] ^= 1;
            assert!(s.open(&bad, at(1)).is_none(), "byte {i} changed");
        }
        for n in 0..b.len() {
            assert!(s.open(&b[..n], at(1)).is_none(), "cut to {n}");
        }
        let got = s.open(&b, at(1)).unwrap();
        assert_eq!((got.header.channel, got.msg), (c.id, Message::Ping { t0: 7 }));
        assert!(s.open(&b, at(1)).is_none(), "a copy");
        assert!(c.open(&b).is_none(), "sent back to its sender");
        let other = open(&mut s, at(1));
        assert!(s.get(&c.id, at(1)).is_some() && s.get(&other.id, at(1)).is_some() && s.get(&c.id, at(2)).is_none());
        let down = s.get(&c.id, at(1)).unwrap().seal(&ping(8), false).unwrap();
        assert_eq!(c.open(&down).unwrap().msg, Message::Ping { t0: 8 });
    }

    #[test]
    fn only_a_signed_answer_to_this_request_counts() {
        let mut s = Channels::new(Identity::from_seed([1; 32]), String::new());
        let (mine, other) = (Offer::new().unwrap(), Offer::new().unwrap());
        let answer = Packet::decode(&s.answer(mine.key, at(1), 0).unwrap()).unwrap();
        assert_eq!(mine.accept(&answer).unwrap().0, Identity::from_seed([1; 32]).server_key());
        assert!(other.accept(&answer).is_none(), "someone else's answer");
        // An impostor can't put a known server's key on its own one-time key, nor its own key on the server's.
        for change in 0..4 {
            let mut fake = answer.clone();
            if let Message::ServerKey { server, key, signature, files } = &mut fake.msg {
                match change {
                    0 => *key = other.key,
                    1 => *server = Identity::from_seed([2; 32]).server_key(),
                    2 => *files = "http://25.9.9.9".into(),
                    _ => signature[5] ^= 1,
                }
            }
            assert!(mine.accept(&fake).is_none());
        }
        // A one-time key that makes the secret predictable is refused by both sides.
        assert!(s.answer([0; 32], at(1), 0).is_none());
        let id = channel_id(&Identity::from_seed([1; 32]).server_key(), &mine.key, &[0; 32], "");
        let zero = Message::ServerKey { server: Identity::from_seed([1; 32]).server_key(), key: [0; 32], signature: Identity::from_seed([1; 32]).sign_channel(&id), files: String::new() };
        assert!(mine.accept(&crate::raw(zero)).is_none());
    }

    #[test]
    fn late_and_shuffled_packets_open_once_and_old_ones_never() {
        let mut s = Channels::new(Identity::from_seed([1; 32]), String::new());
        let c = open(&mut s, at(1));
        let ahead = c.seal(&ping(9), true).unwrap();
        let all: Vec<_> = (0..3000u64).map(|i| c.seal(&ping(i), false).unwrap()).collect();
        for i in [5, 3, 4, 0, 900, 1, 899] {
            assert!(s.open(&all[i], at(1)).is_some(), "{i}");
            assert!(s.open(&all[i], at(1)).is_none(), "{i} again");
        }
        assert!(s.open(&all[2999], at(1)).is_some());
        assert!(s.open(&all[2100], at(1)).is_some(), "899 late");
        assert!(s.open(&all[1500], at(1)).is_none(), "too old to tell");
        for i in (0..3000).rev() {
            let _ = s.open(&all[i], at(1));
        }
        assert!(all.iter().all(|b| s.open(b, at(1)).is_none()));
        // Sealed before all of those, sent after.
        assert!(s.open(&ahead, at(1)).is_some() && s.open(&ahead, at(1)).is_none());
        c.next.set(AHEAD - 1);
        assert!(c.seal(&ping(0), false).is_err(), "a counter is never used twice");
    }

    #[test]
    fn the_server_repeats_answers_and_bounds_what_it_holds() {
        let mut s = Channels::new(Identity::from_seed([1; 32]), String::new());
        let key = Offer::new().unwrap();
        let a = s.answer(key.key, at(1), 0).unwrap();
        assert_eq!(s.answer(key.key, at(1), 0).unwrap(), a, "asked again: the same channel");
        let mut far = Channels::new(Identity::from_seed([1; 32]), "x".repeat(revived_proto::MAX_FILES_ADDRESS));
        for a in [&a, &far.answer(key.key, at(1), 0).unwrap()] {
            assert!(a.len() <= key.request().encode().unwrap().len(), "never larger than the request");
        }
        // A used channel survives a flood of requests; unused ones make room, per host and in all.
        let c = open(&mut s, at(2));
        s.open(&c.seal(&ping(1), false).unwrap(), at(2)).unwrap();
        let mut made = 0;
        for i in 0..2000u32 {
            let from = SocketAddr::from((std::net::Ipv4Addr::from(0x2900_0000 + i / 4), 5));
            made += s.answer(Offer::new().unwrap().key, from, u64::from(i) * 1000).is_some() as u32;
        }
        assert!((400..=510).contains(&made), "{made} answers in 2 s");
        assert!(s.held.len() <= MAX_UNUSED + 1);
        assert!(s.get(&c.id, at(2)).is_some());
        s.sweep(LAPSE_US * 2);
        assert!(s.held.is_empty(), "one no player has lapses, used or not");
    }

    #[test]
    fn one_host_cannot_fill_the_server_or_use_up_its_answers() {
        let mut s = Channels::new(Identity::from_seed([1; 32]), String::new());
        let mine = open(&mut s, at(1));
        s.keep(&[mine.id], 0);
        // As many channels as it gets, all in use.
        let (mut made, mut ports) = (0, 100..);
        for ms in 0..20_000u64 {
            let (from, offer) = (at(ports.next().unwrap()), Offer::new().unwrap());
            if let Some(a) = s.answer(offer.key, from, ms * 1000) {
                let c = offer.accept(&Packet::decode(&a).unwrap()).unwrap().1;
                assert!(s.open(&c.seal(&ping(1), false).unwrap(), from).is_some());
                made += 1;
            }
            if ms % 50 == 0 {
                s.keep(&[mine.id], ms * 1000);
            }
            assert!(s.held.len() <= 1 + 2 * MAX_PER_HOST);
        }
        assert!((380..=440).contains(&made), "{made} in 20 s");
        let other = SocketAddr::from(([25, 9, 9, 9], 5));
        assert!(s.answer(Offer::new().unwrap().key, other, 20_000_000).is_some(), "others still get theirs");
        assert!(s.get(&mine.id, at(1)).is_some() && s.is_kept(at(1)), "a player's stays, however long it is silent");
        s.keep(&[], 21_000_000);
        s.keep(&[], 21_000_000 + LAPSE_US - 1);
        assert!(s.get(&mine.id, at(1)).is_some(), "a last answer can still go out");
        s.keep(&[], 22_000_000 + LAPSE_US);
        assert!(s.held.is_empty());
    }

    #[test]
    fn a_dial_asks_until_it_knows_the_servers_key() {
        let me = Identity::from_seed([1; 32]);
        let mut s = Channels::new(me.clone(), String::new());
        let mut run = |expected| {
            let mut d = Dial::new(expected, [0, 0, 1]).unwrap();
            let (out, none) = d.poll(at(1), 0);
            assert!(none.is_none() && out.len() == 2 && d.poll(at(1), 1).0.is_empty());
            // What is sent before the server's key is known says nothing about the player.
            assert!(matches!(&out[1].msg, Message::Hello { name, password_hash: [0, ..], exe_sha256: [0, ..], .. } if name.is_empty()));
            let Message::KeyRequest { key } = out[0].msg else { panic!() };
            let answer = Packet::decode(&s.answer(key, at(9), 0).unwrap()).unwrap();
            assert!(!d.answered(&answer, at(2)), "from somewhere else");
            assert!(d.answered(&answer, at(1)));
            let got = d.poll(at(1), 2).1.unwrap();
            assert_eq!(d.poll(at(1), REQUEST_EVERY_US * 9), (Vec::new(), None), "said once");
            (got, d.channel().is_some())
        };
        let ready = (Dialed::Ready { key: me.server_key(), from: at(1), files: String::new() }, true);
        assert_eq!(run(None), ready);
        assert_eq!(run(Some(me.server_key())), ready);
        assert_eq!(run(Some([7; 32])), (Dialed::Changed { expected: [7; 32], key: me.server_key() }, false));
        let mut d = Dial::new(None, [0, 0, 1]).unwrap();
        d.poll(at(1), 0);
        assert_eq!(d.poll(at(1), crate::SERVER_TIMEOUT_US + 1).1, Some(Dialed::Silent));
    }
}
