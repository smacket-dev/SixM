//! Thin non-blocking UDP socket that speaks `Packet`s and drops anything that isn't one.
//!
//! SixM (protocol 27): packets travel only on encrypted channels ([`crate::secure`]). A server's socket answers key
//! requests itself once it has the server's key ([`Socket::serve`]); a client's opens its channel first
//! ([`Socket::dial`], [`Socket::dial_poll`]). In the clear there are only those two messages, status queries, and the
//! Hello and Refuse that tell a peer of another protocol version why it can't join.

use std::collections::{HashMap, HashSet};
use std::io;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs, UdpSocket};

use crate::secure::{sealed_tag, Channels, Dial, Dialed};
use revived_proto::{Message, Packet};
use sixm_relay::forward::{Header, HEADER};

/// SixM: what a socket has moved. UDP payload bytes only, without IP and UDP headers.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Traffic {
    pub datagrams_out: u64,
    pub bytes_out: u64,
    pub datagrams_in: u64,
    pub bytes_in: u64,
}

/// SixM v0.2: a Hello from a peer on another protocol version, for the server to answer with a Refuse
/// stamped with that version ([`Packet::encode_as`]).
#[derive(Clone, Debug, PartialEq)]
pub struct MismatchedHello {
    pub proto: u16,
    pub from: SocketAddr,
    /// The SixM version its Hello gave.
    pub version: [u16; 3],
}

/// SixM: what a remote console request and its answer start with (docs/sixm/console.md). No SixM packet does.
pub const RCON_HEAD: [u8; 4] = [0xff; 4];

/// Whether the address is a trusted proxy's, and with a player's address, whether it may speak for that player.
pub type ProxyRule = dyn Fn(IpAddr, Option<IpAddr>) -> bool + Send;

struct Behind {
    proxy: SocketAddr,
    header: [u8; HEADER],
}

/// From this many players followed behind proxies on, those without an encrypted channel are forgotten. A server has at most
/// about a thousand channels, so there is always room.
const MANY_BEHIND: usize = 2048;
/// The same for the ways back of questions, of which those still waiting for an answer stay: at most 128.
const MANY_ASKED: usize = 256;

pub struct Socket {
    inner: UdpSocket,
    buf: Box<[u8; sixm_relay::wire::MAX_DATAGRAM]>,
    /// Datagrams dropped because they weren't valid packets of our `PROTO`.
    pub rejected: u64,
    /// A139: status queries (`info::query`) waiting for an answer: (nonce, from). At most 64 kept; a client
    /// socket never answers them (the server drains them).
    pub queries: Vec<(u32, SocketAddr)>,
    /// SixM v0.2: Hellos from peers on another protocol version, at most 64 kept (the server drains them).
    pub mismatched: Vec<MismatchedHello>,
    /// SixM: whose remote console requests ([`RCON_HEAD`]) go into [`Socket::rcon`]. All others are dropped like noise.
    pub rcon_from: Option<Box<dyn Fn(std::net::IpAddr) -> bool + Send>>,
    /// SixM: remote console requests, unchecked, straight from their senders (never through a relay, where anyone can
    /// write any address on one). At most 16 are kept, 8 of them from other machines; more are dropped.
    pub rcon: Vec<(Vec<u8>, SocketAddr)>,
    /// SixM: datagrams and bytes moved, for performance reports (see `traffic`).
    traffic: std::cell::Cell<Traffic>,
    /// SixM: the relay this server is reachable through, if any (docs/sixm/hosting.md).
    relay: Option<sixm_relay::link::Link>,
    /// SixM: relay datagrams that arrived without a relay link (a client's punch answers), at most 16 kept.
    pub relay_msgs: Vec<(Vec<u8>, SocketAddr)>,
    /// SixM: which addresses are this server's own proxies, and whom they may speak for: datagrams with a
    /// [`sixm_relay::forward::Header`] count as the player's it names (docs/sixm/proxies.md). From all others they are noise.
    pub proxies: Option<Box<ProxyRule>>,
    /// The players who came through one, with the header their packets get. Only a packet on a player's own channel gets
    /// them in here, and they stay as long as the channel does: losing the way would show them this server's address.
    behind: HashMap<SocketAddr, Behind>,
    /// Who asked something in the clear through one ([`Socket::queries`], [`Socket::mismatched`]), until it is answered.
    asked_behind: HashMap<SocketAddr, Behind>,
    /// SixM, testing only: a home router stand-in ([`Socket::emulate_nat`]) and what it dropped.
    nat: Option<Nat>,
    pub nat_dropped: u64,
    epoch: std::time::Instant,
    /// SixM (protocol 27): the server's key and its players' channels, or the client's one channel.
    channels: Option<Channels>,
    dial: Option<Dial>,
}

impl Socket {
    pub fn bind(addr: impl ToSocketAddrs) -> io::Result<Self> {
        let inner = UdpSocket::bind(addr)?;
        inner.set_nonblocking(true)?;
        Ok(Self {
            inner,
            buf: Box::new([0; sixm_relay::wire::MAX_DATAGRAM]),
            rejected: 0,
            queries: Vec::new(),
            mismatched: Vec::new(),
            rcon_from: None,
            rcon: Vec::new(),
            traffic: Default::default(),
            relay: None,
            relay_msgs: Vec::new(),
            proxies: None,
            behind: HashMap::new(),
            asked_behind: HashMap::new(),
            nat: None,
            nat_dropped: 0,
            epoch: std::time::Instant::now(),
            channels: None,
            dial: None,
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    /// A second handle on the same OS socket (same local port), e.g. for a send from another
    /// thread or from `DllMain` after this one's thread is gone.
    pub fn try_clone_std(&self) -> io::Result<UdpSocket> {
        self.inner.try_clone()
    }

    /// SixM (protocol 27): a server's socket: answers clients that ask for an encrypted channel, with this key.
    /// `files`: where the server's files are, for clients; empty: at its own address.
    pub fn serve(&mut self, identity: crate::Identity, files: &str) {
        self.channels = Some(Channels::new(identity, files.to_string()));
    }

    /// SixM (protocol 27): a client's socket: opens a channel to a server ([`Socket::dial_poll`]). `expected` is the key
    /// the server must have, `version` our SixM version. Replaces an earlier channel.
    pub fn dial(&mut self, expected: Option<[u8; 32]>, version: [u16; 3]) -> io::Result<()> {
        self.dial = Some(Dial::new(expected, version)?);
        Ok(())
    }

    /// Whether the client's channel is open: until then nothing can be sent.
    pub fn dialed(&self) -> bool {
        self.dial.as_ref().is_some_and(|d| d.channel().is_some())
    }

    /// Sends the key requests that are due to `to`, and says how the dial ended, once. Call it every loop.
    pub fn dial_poll(&mut self, to: SocketAddr) -> Option<Dialed> {
        let now = self.now_us();
        let (out, news) = self.dial.as_mut()?.poll(to, now);
        for p in out {
            if let Ok(b) = p.encode() {
                let _ = self.send_raw(&b, to);
            }
        }
        news
    }

    fn now_us(&self) -> u64 {
        self.epoch.elapsed().as_micros() as u64
    }

    /// Sends `p` sealed: a server on the channel the packet names, a client on its own.
    pub fn send(&self, p: &Packet, to: SocketAddr) -> io::Result<usize> {
        let bytes = self.seal(p, to, false)?;
        self.send_raw(&bytes, to)
    }

    /// `p` as the datagram [`Socket::send`] would send. `ahead`: to keep and send later, after any number of others.
    pub fn seal(&self, p: &Packet, to: SocketAddr, ahead: bool) -> io::Result<Vec<u8>> {
        let channel = match &self.channels {
            Some(c) => c.get(&p.header.channel, to),
            None => self.dial.as_ref().and_then(Dial::channel),
        };
        let channel = channel.ok_or_else(|| io::Error::new(io::ErrorKind::NotConnected, "no encrypted channel"))?;
        channel.seal(p, ahead).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))
    }

    /// A server's channels in use ([`crate::secure::Channels::keep`]), on every tick. The others lapse.
    pub fn keep(&mut self, ids: &[revived_proto::ChannelId]) {
        let now = self.now_us();
        if let Some(c) = &mut self.channels {
            c.keep(ids, now);
        }
    }

    /// Totals since the socket opened: every datagram sent or received, valid or not.
    pub fn traffic(&self) -> Traffic {
        self.traffic.get()
    }

    fn count(&self, outgoing: bool, bytes: usize) {
        let mut t = self.traffic.get();
        if outgoing {
            t.datagrams_out += 1;
            t.bytes_out += bytes as u64;
        } else {
            t.datagrams_in += 1;
            t.bytes_in += bytes as u64;
        }
        self.traffic.set(t);
    }

    /// A139: a raw datagram (a status answer).
    pub fn send_raw(&self, bytes: &[u8], to: SocketAddr) -> io::Result<usize> {
        // SixM: a player who reached us through the relay gets its answers the same way.
        if let Some(link) = self.relay.as_ref().filter(|l| l.is_routed(to)) {
            // While the server re-registers, answers wait (are dropped) rather than go where they can't arrive.
            if let Some(wrapped) = link.wrap(to, bytes) {
                let n = self.inner.send_to(&wrapped, link.relay)?;
                self.count(true, n);
            }
            return Ok(bytes.len());
        }
        if let Some(b) = self.behind.get(&to).or_else(|| self.asked_behind.get(&to)) {
            return self.send_behind(bytes, b.proxy, &b.header);
        }
        if let Some(nat) = &self.nat {
            nat.allowed.borrow_mut().insert(to);
        }
        let n = self.inner.send_to(bytes, to)?;
        self.count(true, n);
        Ok(n)
    }

    fn send_behind(&self, bytes: &[u8], proxy: SocketAddr, header: &[u8; HEADER]) -> io::Result<usize> {
        let n = self.inner.send_to(&[header, bytes].concat(), proxy)?;
        self.count(true, n);
        Ok(bytes.len())
    }

    /// Whether a player's datagrams come through one of the server's proxies.
    pub fn is_behind(&self, player: SocketAddr) -> bool {
        self.behind.contains_key(&player)
    }

    /// `player` came through a proxy: answers go the same way.
    fn saw_behind(&mut self, player: SocketAddr, proxy: SocketAddr, header: [u8; HEADER]) {
        if self.behind.len() >= MANY_BEHIND && !self.behind.contains_key(&player) {
            let held = self.channels.as_ref().map(Channels::players).unwrap_or_default();
            self.behind.retain(|a, _| held.contains(a));
        }
        self.asked_behind.remove(&player);
        self.behind.insert(player, Behind { proxy, header });
    }

    /// Someone asked something through a proxy that gets its answer later.
    fn asked_behind(&mut self, who: SocketAddr, proxy: SocketAddr, header: [u8; HEADER]) {
        if self.asked_behind.len() >= MANY_ASKED {
            let waiting: HashSet<SocketAddr> = self.queries.iter().map(|q| q.1).chain(self.mismatched.iter().map(|m| m.from)).collect();
            self.asked_behind.retain(|a, _| waiting.contains(a));
        }
        self.asked_behind.insert(who, Behind { proxy, header });
    }

    /// The next valid packet, or `None` when nothing is waiting. Invalid datagrams are counted
    /// in `rejected` and skipped.
    ///
    /// SixM: with a relay ([`Socket::set_relay`]), datagrams the relay passes on come back from the player's own
    /// address, and answers to that address go back through the relay ([`Socket::send_raw`]). Without one, relay
    /// datagrams (a punch answer for a client) are kept in `relay_msgs`.
    pub fn recv(&mut self) -> io::Result<Option<(Packet, SocketAddr)>> {
        loop {
            match self.inner.recv_from(&mut self.buf[..]) {
                Ok((n, from)) => {
                    self.count(false, n);
                    let now = self.now_us();
                    if let Some(nat) = &self.nat {
                        if !nat.allowed.borrow().contains(&from) {
                            self.nat_dropped += 1;
                            continue;
                        }
                    }
                    let bytes = &self.buf[..n];
                    if sixm_relay::wire::is_relay(bytes) {
                        match &mut self.relay {
                            Some(link) if from == link.relay => {
                                let got = link.handle(bytes, now).map(|(player, payload)| (player, payload.to_vec()));
                                for (b, to) in link.answers() {
                                    if let Ok(n) = self.inner.send_to(&b, to) {
                                        self.count(true, n);
                                    }
                                }
                                if let Some((player, payload)) = got {
                                    let got = self.take(&payload, player, now);
                                    // Anyone can send the relay something in the clear with a player's address on it. That
                                    // never moves a player who is in; only a packet of theirs does.
                                    let moves = match got {
                                        Got::Packet(_) => true,
                                        Got::Asked(_) => !self.channels.as_ref().is_some_and(|c| c.is_kept(player)),
                                        Got::Nothing => false,
                                    };
                                    if moves {
                                        self.behind.remove(&player);
                                        self.asked_behind.remove(&player);
                                        if let Some(link) = &mut self.relay {
                                            link.saw_relayed(player, now);
                                        }
                                    }
                                    match got {
                                        Got::Packet(p) => return Ok(Some((p, player))),
                                        Got::Asked(Some(answer)) => drop(self.send_raw(&answer, player)),
                                        _ => {}
                                    }
                                }
                            }
                            Some(_) => self.rejected += 1,
                            None => {
                                if self.relay_msgs.len() >= 16 {
                                    self.relay_msgs.remove(0);
                                }
                                self.relay_msgs.push((bytes.to_vec(), from));
                            }
                        }
                        continue;
                    }
                    let own = |player| self.proxies.as_ref().is_some_and(|f| f(from.ip(), player));
                    if let Some((head, payload)) = Header::split(bytes).filter(|_| own(None)) {
                        let player = head.player;
                        if player.port() == 0 || !own(Some(player.ip())) {
                            self.rejected += 1;
                            continue;
                        }
                        let (header, payload) = (head.encode(), payload.to_vec());
                        let got = self.take(&payload, player, now);
                        match got {
                            Got::Packet(_) => {
                                if let Some(link) = &mut self.relay {
                                    link.saw_direct(player);
                                }
                                self.saw_behind(player, from, header);
                            }
                            // As with a relay: what someone could have sent in another's name never moves a player who is in.
                            Got::Asked(None) if !self.channels.as_ref().is_some_and(|c| c.is_kept(player)) => self.asked_behind(player, from, header),
                            _ => {}
                        }
                        match got {
                            Got::Packet(p) => return Ok(Some((p, player))),
                            Got::Asked(Some(answer)) => drop(self.send_behind(&answer, from, &header)),
                            _ => {}
                        }
                        continue;
                    }
                    if bytes.starts_with(&RCON_HEAD) && self.rcon_from.as_ref().is_some_and(|f| f(from.ip())) {
                        let room = if from.ip().to_canonical().is_loopback() { 16 } else { 8 };
                        if self.rcon.len() < room && bytes.len() <= 1400 {
                            self.rcon.push((bytes.to_vec(), from));
                        }
                        continue;
                    }
                    let bytes = bytes.to_vec();
                    match self.take(&bytes, from, now) {
                        Got::Packet(p) => {
                            // A valid packet straight from a relayed player: it moved to the direct path.
                            if let Some(link) = &mut self.relay {
                                link.saw_direct(from);
                            }
                            self.behind.remove(&from);
                            self.asked_behind.remove(&from);
                            return Ok(Some((p, from)));
                        }
                        Got::Asked(None) => {
                            self.asked_behind.remove(&from);
                        }
                        // The answer goes back the way the request came, whatever path the player used before.
                        Got::Asked(Some(answer)) => {
                            if let Ok(n) = self.inner.send_to(&answer, from) {
                                self.count(true, n);
                            }
                        }
                        Got::Nothing => {}
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                // Windows reports an ICMP port-unreachable from an earlier send as a recv error.
                Err(e) if e.kind() == io::ErrorKind::ConnectionReset => continue,
                Err(e) => return Err(e),
            }
        }
    }

    /// SixM: reach players through a relay as well as directly (docs/sixm/hosting.md). Call
    /// [`Socket::relay_poll`] every tick after this.
    pub fn set_relay(&mut self, link: sixm_relay::link::Link) {
        self.relay = Some(link);
    }

    pub fn relay(&self) -> Option<&sixm_relay::link::Link> {
        self.relay.as_ref()
    }

    pub fn relay_mut(&mut self) -> Option<&mut sixm_relay::link::Link> {
        self.relay.as_mut()
    }

    /// SixM: sends the relay link's registration, keepalives and punch datagrams that are due.
    pub fn relay_poll(&mut self, unix_s: u64) {
        let now = self.epoch.elapsed().as_micros() as u64;
        let Some(link) = &mut self.relay else { return };
        let relay = link.relay;
        for (b, to) in link.poll(now, unix_s) {
            // A punch datagram opens a mapping only on a router whose mapping doesn't depend on the destination.
            if let Some(nat) = &mut self.nat {
                if to == relay || nat.mode == NatMode::Restricted {
                    nat.allowed.borrow_mut().insert(to);
                }
            }
            if let Ok(n) = self.inner.send_to(&b, to) {
                self.count(true, n);
            }
        }
    }

    /// SixM: leave the relay (on quit), if registered.
    pub fn relay_goodbye(&mut self) {
        if let Some(link) = &mut self.relay {
            let relay = link.relay;
            if let Some(b) = link.goodbye() {
                let _ = self.inner.send_to(&b, relay);
            }
        }
    }

    /// Testing only: behave as if behind a home router ([`NatMode`]). Datagrams from anyone this socket hasn't
    /// sent to are dropped (counted in `nat_dropped`).
    #[doc(hidden)]
    pub fn emulate_nat(&mut self, mode: NatMode) {
        self.nat = Some(Nat { mode, allowed: Default::default() });
    }
}

/// SixM, testing only: which home router [`Socket::emulate_nat`] stands in for. Both drop unsolicited datagrams.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NatMode {
    /// One public port for every destination, so a punch datagram lets a player's direct packets in.
    Restricted,
    /// A new public port per destination, so punching can't work and only the relay gets through.
    Symmetric,
}

struct Nat {
    mode: NatMode,
    allowed: std::cell::RefCell<std::collections::HashSet<SocketAddr>>,
}

/// One datagram's meaning.
enum Got {
    Packet(Packet),
    /// Something of ours that isn't for the caller (a status query, a key request, an other-version Hello), with a key
    /// request's answer.
    Asked(Option<Vec<u8>>),
    Nothing,
}

/// What a Refuse in the clear is taken for. Anyone can have sent it, so its reason and text aren't shown.
fn other_version() -> Packet {
    let text = format!("this server seems to run a SixM version that doesn't fit yours (protocol {}): use the same release as the server", revived_proto::PROTO);
    crate::raw(Message::Refuse { reason: revived_proto::RefuseReason::WrongVersion, text })
}

impl Socket {
    fn take(&mut self, b: &[u8], from: SocketAddr, now_us: u64) -> Got {
        let got = self.take_one(b, from, now_us);
        if matches!(got, Got::Nothing) {
            self.rejected += 1;
        }
        got
    }

    fn take_one(&mut self, b: &[u8], from: SocketAddr, now_us: u64) -> Got {
        if sealed_tag(b).is_some() {
            let p = match (&mut self.channels, &mut self.dial) {
                (Some(c), _) => c.open(b, from),
                (None, Some(d)) => d.open(b),
                _ => None,
            };
            return p.map_or(Got::Nothing, Got::Packet);
        }
        // In the clear: only what comes before a channel, or never gets one.
        if let Ok(p) = Packet::decode(b) {
            return match (&p.msg, &mut self.channels, &mut self.dial) {
                (Message::KeyRequest { key }, Some(c), _) => Got::Asked(c.answer(*key, from, now_us)),
                (Message::ServerKey { .. }, None, Some(d)) => if d.answered(&p, from) { Got::Asked(None) } else { Got::Nothing },
                // A server of another protocol version says why it refuses, stamped with ours. Only while no server has
                // proved its key: after that it's forged.
                (Message::Refuse { .. }, None, Some(d)) if d.waiting_for(from) => Got::Packet(other_version()),
                // The blank Hello beside a key request, for servers of other versions.
                (Message::Hello { .. }, Some(_), _) => Got::Asked(None),
                _ => Got::Nothing,
            };
        }
        if let Some(nonce) = revived_proto::info::parse_query(b) {
            if self.queries.len() >= 64 {
                self.queries.remove(0);
            }
            self.queries.push((nonce, from));
            return Got::Asked(None);
        }
        // SixM v0.2: another protocol version. Its Hello is kept for an explicit refusal; a Refuse stamped with its own
        // version is passed on under the same rule.
        match Packet::decode_mismatched(b) {
            Ok(m) => match m.msg {
                Message::Hello { version, .. } => {
                    if self.mismatched.len() >= 64 {
                        self.mismatched.remove(0);
                    }
                    self.mismatched.push(MismatchedHello { proto: m.proto, from, version });
                    self.rejected += 1;
                    Got::Asked(None)
                }
                _ if self.dial.as_ref().is_some_and(|d| d.waiting_for(from)) => Got::Packet(other_version()),
                _ => Got::Nothing,
            },
            Err(_) => Got::Nothing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use revived_proto::Header as Header_;
    use revived_proto::Message;

    /// A client and a server socket with an open channel, and the client as the server sees it.
    fn pair() -> (Socket, Socket, SocketAddr) {
        let (mut c, mut s) = (Socket::bind("127.0.0.1:0").unwrap(), Socket::bind("127.0.0.1:0").unwrap());
        s.serve(crate::Identity::from_seed([1; 32]), "");
        c.dial(None, [0, 0, 1]).unwrap();
        let to = s.local_addr().unwrap();
        for _ in 0..200 {
            if let Some(d) = c.dial_poll(to) {
                assert_eq!(d, Dialed::Ready { key: crate::Identity::from_seed([1; 32]).server_key(), from: to, files: String::new() });
                break;
            }
            assert!(s.recv().unwrap().is_none() && c.recv().unwrap().is_none());
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert!(c.dialed());
        (c, s, to)
    }

    fn ping(t0: u64) -> Packet {
        Packet { header: Header_ { seq: 7, ..Default::default() }, events: vec![], msg: Message::Ping { t0 } }
    }

    #[test]
    fn packets_travel_sealed_and_everything_else_is_skipped() {
        let (mut c, mut s, to) = pair();
        let (sent, got) = (c.traffic(), s.traffic());
        c.inner.send_to(b"not a packet", to).unwrap();
        // A real packet in the clear, as an onlooker who knows the session could forge it.
        c.inner.send_to(&ping(4).encode().unwrap(), to).unwrap();
        c.send(&ping(5), to).unwrap();
        let (p, from) = recv_one(&mut s).unwrap();
        assert_eq!(p.msg, Message::Ping { t0: 5 });
        assert_eq!(s.rejected, 2);
        let len = (ping(5).encode().unwrap().len() + crate::secure::SEALED_OVERHEAD) as u64;
        // The first two were sent around the counters; all three arrivals count.
        assert_eq!(c.traffic().bytes_out - sent.bytes_out, len);
        assert_eq!((s.traffic().datagrams_in - got.datagrams_in, s.traffic().bytes_in - got.bytes_in), (3, 12 + ping(4).encode().unwrap().len() as u64 + len));
        // The answer goes out on the channel it names, and never without one.
        assert!(s.send(&ping(6), from).is_err());
        s.send(&Packet { header: Header_ { channel: p.header.channel, ..Default::default() }, ..ping(6) }, from).unwrap();
        assert_eq!(recv_one(&mut c).unwrap().0.msg, Message::Ping { t0: 6 });
        // Once the server proved its key, a Refuse in the clear is forged.
        let refuse = crate::raw(Message::Refuse { reason: revived_proto::RefuseReason::Rejected, text: "go away".into() });
        s.send_raw(&refuse.encode().unwrap(), from).unwrap();
        s.send_raw(&refuse.encode_as(revived_proto::PROTO + 1).unwrap(), from).unwrap();
        s.send(&Packet { header: Header_ { channel: p.header.channel, ..Default::default() }, ..ping(8) }, from).unwrap();
        assert_eq!(recv_one(&mut c).unwrap().0.msg, Message::Ping { t0: 8 });
        assert_eq!(c.rejected, 2);
    }

    #[test]
    fn players_behind_a_trusted_proxy_have_their_own_address() {
        let (mut c, mut s) = (Socket::bind("127.0.0.1:0").unwrap(), Socket::bind("127.0.0.1:0").unwrap());
        s.serve(crate::Identity::from_seed([1; 32]), "https://files.example.com");
        // A proxy written out: it adds the header one way and takes it off the other way.
        let proxy = UdpSocket::bind("127.0.0.1:0").unwrap();
        proxy.set_read_timeout(Some(std::time::Duration::from_millis(100))).unwrap();
        let (at, server, client) = (proxy.local_addr().unwrap(), s.local_addr().unwrap(), c.local_addr().unwrap());
        let player: SocketAddr = "25.1.2.3:5000".parse().unwrap();
        let head = |player| Header { player, proxy: at }.encode();
        let mut b = [0; 2048];
        let mut up = |c: &mut Socket, s: &mut Socket, player: SocketAddr| {
            // What the client sent goes on to the server.
            let mut got = Vec::new();
            while let Ok((n, _)) = proxy.recv_from(&mut b) {
                match Header::split(&b[..n]) {
                    Some((h, rest)) => {
                        assert_eq!(h.player, player);
                        proxy.send_to(rest, client).unwrap();
                    }
                    None => drop(proxy.send_to(&[&head(player)[..], &b[..n]].concat(), server).unwrap()),
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
                while let Some(p) = s.recv().unwrap() {
                    got.push(p);
                }
                while let Some(p) = c.recv().unwrap() {
                    got.push(p);
                }
            }
            got
        };
        // Not trusted yet: noise.
        c.dial(None, [0, 0, 1]).unwrap();
        c.dial_poll(at);
        assert!(up(&mut c, &mut s, player).is_empty());
        assert!(!c.dialed() && s.rejected == 2);
        s.proxies = Some(Box::new(|proxy, player| proxy.is_loopback() && player.is_none_or(|p| !p.is_multicast())));
        c.dial(None, [0, 0, 1]).unwrap();
        c.dial_poll(at);
        assert!(up(&mut c, &mut s, player).is_empty());
        assert_eq!(c.dial_poll(at), Some(Dialed::Ready { key: crate::Identity::from_seed([1; 32]).server_key(), from: at, files: "https://files.example.com".into() }));
        c.send(&ping(5), at).unwrap();
        let got = up(&mut c, &mut s, player);
        let [(p, from)] = &got[..] else { panic!("{got:?}") };
        assert_eq!((&p.msg, *from), (&Message::Ping { t0: 5 }, player));
        let id = p.header.channel;
        assert!(s.is_behind(player));
        s.send(&Packet { header: Header_ { channel: id, ..Default::default() }, ..ping(6) }, player).unwrap();
        assert_eq!(up(&mut c, &mut s, player)[0].0.msg, Message::Ping { t0: 6 });
        // Copying the player's packet with another address on it does nothing, and neither do addresses nobody has, remote
        // console requests or a second header.
        s.keep(&[id]);
        let before = s.rejected;
        let sealed = c.seal(&ping(7), at, false).unwrap();
        for (who, what) in [("25.1.2.4:5000", &sealed[..]), ("224.0.0.1:5", &sealed), ("25.1.2.3:0", &sealed), ("25.1.2.3:5000", b"\xff\xff\xff\xffrcon pw status")] {
            proxy.send_to(&[&head(who.parse().unwrap())[..], what].concat(), server).unwrap();
        }
        proxy.send_to(&[&head(player)[..], &head(player), &sealed].concat(), server).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        assert!(s.recv().unwrap().is_none() && s.rcon.is_empty());
        assert_eq!(s.rejected, before + 5);
        // A request in the player's name from elsewhere doesn't move them away from the proxy.
        assert_eq!(s.behind.len(), 1);
        // However many ask something through the proxy, and however long this player is quiet: what the server sends them
        // goes through it, and never shows them the server's address. So do the answers.
        let who = |i: u32| SocketAddr::from((std::net::Ipv4Addr::from(0x1909_0000 + i), 5));
        for i in 0..6000 {
            proxy.send_to(&[&head(who(i))[..], &revived_proto::info::query(i)].concat(), server).unwrap();
            if i % 50 == 49 {
                std::thread::sleep(std::time::Duration::from_millis(1));
                assert!(s.recv().unwrap().is_none());
            }
        }
        for i in 0..5000 {
            s.saw_behind(who(i), at, head(who(i)));
        }
        assert!(s.asked_behind.len() <= MANY_ASKED && s.behind.len() <= MANY_BEHIND);
        let mut b = [0; 2048];
        while c.recv().unwrap().is_some() || proxy.recv_from(&mut b).is_ok() {}
        s.send(&Packet { header: Header_ { channel: id, ..Default::default() }, ..ping(9) }, player).unwrap();
        let (n, _) = proxy.recv_from(&mut b).expect("through the proxy");
        assert_eq!(Header::split(&b[..n]).unwrap().0.player, player);
        assert_eq!(s.queries.len(), 64);
        for (nonce, from) in std::mem::take(&mut s.queries) {
            assert_eq!(from, who(nonce));
            s.send_raw(b"answer", from).unwrap();
            let (n, _) = proxy.recv_from(&mut b).expect("through the proxy");
            assert_eq!(Header::split(&b[..n]).map(|(h, rest)| (h.player, rest)), Some((from, &b"answer"[..])));
        }
    }

    #[test]
    fn nothing_is_sent_before_the_server_proved_its_key() {
        let mut c = Socket::bind("127.0.0.1:0").unwrap();
        let to = SocketAddr::from(([127, 0, 0, 1], 9));
        assert!(c.send(&ping(1), to).is_err());
        c.dial(Some([3; 32]), [0, 0, 1]).unwrap();
        assert!(c.send(&ping(1), to).is_err());
        assert_eq!(c.traffic(), Traffic::default());
    }

    #[test]
    fn only_allowed_senders_fill_the_remote_console_queue() {
        let (mut s, c) = (Socket::bind("127.0.0.1:0").unwrap(), UdpSocket::bind("127.0.0.1:0").unwrap());
        let to = s.local_addr().unwrap();
        let send = || (0..40).for_each(|_| drop(c.send_to(b"\xff\xff\xff\xffrcon pw status", to).unwrap()));
        let settle = || std::thread::sleep(std::time::Duration::from_millis(50));
        send();
        settle();
        assert!(s.recv().unwrap().is_none() && s.rcon.is_empty(), "off");
        s.rcon_from = Some(Box::new(|_| false));
        send();
        settle();
        assert!(s.recv().unwrap().is_none() && s.rcon.is_empty(), "not allowed");
        s.rcon_from = Some(Box::new(|ip| ip.is_loopback()));
        send();
        settle();
        assert!(s.recv().unwrap().is_none());
        assert_eq!(s.rcon.len(), 16);
        assert_eq!(s.rcon[0], (b"\xff\xff\xff\xffrcon pw status".to_vec(), c.local_addr().unwrap()));
    }

    fn recv_one(s: &mut Socket) -> Option<(Packet, SocketAddr)> {
        for _ in 0..200 {
            if let Some(p) = s.recv().unwrap() {
                return Some(p);
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        None
    }

    #[test]
    fn mismatched_version_hello_is_kept_and_its_refuse_is_readable() {
        use revived_proto::{RefuseReason, PROTO};
        let mut client = Socket::bind("127.0.0.1:0").unwrap();
        let mut server = Socket::bind("127.0.0.1:0").unwrap();
        let (to_server, to_client) = (server.local_addr().unwrap(), client.local_addr().unwrap());
        // A Hello from a build one protocol version behind.
        let hello = Packet { header: Header_::default(), events: vec![], msg: Message::Hello { name: "old".into(), password_hash: [0; 32], version: [0, 0, 91], exe_sha256: [0; 32] } };
        let mut bytes = hello.encode().unwrap();
        bytes[4..6].copy_from_slice(&(PROTO - 1).to_le_bytes());
        client.send_raw(&bytes, to_server).unwrap();
        for _ in 0..200 {
            assert!(server.recv().unwrap().is_none());
            if !server.mismatched.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(server.mismatched, vec![MismatchedHello { proto: PROTO - 1, from: to_client, version: [0, 0, 91] }]);
        // The answer in the sender's version reaches a client of any version as a Refuse, but not in the sender's words,
        // which anyone could have sent.
        let refuse = Packet { header: Header_::default(), events: vec![], msg: Message::Refuse { reason: RefuseReason::WrongVersion, text: "update".into() } };
        client.dial(None, [0, 0, 1]).unwrap();
        client.dial_poll(to_server);
        server.send_raw(&refuse.encode_as(PROTO + 1).unwrap(), to_client).unwrap();
        assert_eq!(recv_one(&mut client).map(|p| p.0), Some(other_version()));
    }
}
