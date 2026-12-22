//! Thin non-blocking UDP socket that speaks `Packet`s and drops anything that isn't one.

use std::io;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};

use revived_proto::{Header, Message, Packet};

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
    /// SixM: datagrams and bytes moved, for performance reports (see `traffic`).
    traffic: std::cell::Cell<Traffic>,
    /// SixM: the relay this server is reachable through, if any (docs/sixm/hosting.md).
    relay: Option<sixm_relay::link::Link>,
    /// SixM: relay datagrams that arrived without a relay link (a client's punch answers), at most 16 kept.
    pub relay_msgs: Vec<(Vec<u8>, SocketAddr)>,
    /// SixM, testing only: a home router stand-in ([`Socket::emulate_nat`]) and what it dropped.
    nat: Option<Nat>,
    pub nat_dropped: u64,
    epoch: std::time::Instant,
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
            traffic: Default::default(),
            relay: None,
            relay_msgs: Vec::new(),
            nat: None,
            nat_dropped: 0,
            epoch: std::time::Instant::now(),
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

    pub fn send(&self, p: &Packet, to: SocketAddr) -> io::Result<usize> {
        let bytes = p.encode().map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
        self.send_raw(&bytes, to)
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
        if let Some(nat) = &self.nat {
            nat.allowed.borrow_mut().insert(to);
        }
        let n = self.inner.send_to(bytes, to)?;
        self.count(true, n);
        Ok(n)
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
                                let now = self.epoch.elapsed().as_micros() as u64;
                                let got = link.handle(bytes, now).map(|(player, payload)| (player, payload.to_vec()));
                                for (b, to) in link.answers() {
                                    if let Ok(n) = self.inner.send_to(&b, to) {
                                        self.count(true, n);
                                    }
                                }
                                if let Some((player, payload)) = got {
                                    let before = (self.queries.len(), self.mismatched.len());
                                    let p = take(&payload, player, &mut self.queries, &mut self.mismatched, &mut self.rejected);
                                    // Only something that proved to be ours routes the player through the relay.
                                    if p.is_some() || before != (self.queries.len(), self.mismatched.len()) {
                                        if let Some(link) = &mut self.relay {
                                            link.saw_relayed(player, now);
                                        }
                                    }
                                    if let Some(p) = p {
                                        return Ok(Some((p, player)));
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
                    if let Some(p) = take(&self.buf[..n], from, &mut self.queries, &mut self.mismatched, &mut self.rejected) {
                        // A valid packet straight from a relayed player: it moved to the direct path.
                        if let Some(link) = &mut self.relay {
                            link.saw_direct(from);
                        }
                        return Ok(Some((p, from)));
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

/// One datagram's meaning: a packet to return, or a status query or other-version Hello kept for the server.
fn take(b: &[u8], from: SocketAddr, queries: &mut Vec<(u32, SocketAddr)>, mismatched: &mut Vec<MismatchedHello>, rejected: &mut u64) -> Option<Packet> {
    match Packet::decode(b) {
        Ok(p) => Some(p),
        Err(_) => match revived_proto::info::parse_query(b) {
            Some(nonce) => {
                if queries.len() >= 64 {
                    queries.remove(0);
                }
                queries.push((nonce, from));
                None
            }
            // SixM v0.2: another protocol version. Its Hello is kept for an explicit refusal;
            // its Refuse is passed on (the layout is shared), so a client can show why.
            None => match Packet::decode_mismatched(b) {
                Ok(m) => match m.msg {
                    Message::Hello { version, .. } => {
                        *rejected += 1;
                        if mismatched.len() >= 64 {
                            mismatched.remove(0);
                        }
                        mismatched.push(MismatchedHello { proto: m.proto, from, version });
                        None
                    }
                    msg => Some(Packet { header: Header::default(), events: Vec::new(), msg }),
                },
                Err(_) => {
                    *rejected += 1;
                    None
                }
            },
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use revived_proto::{Header, Message};

    #[test]
    fn loopback_round_trip_and_garbage_is_skipped() {
        let a = Socket::bind("127.0.0.1:0").unwrap();
        let mut b = Socket::bind("127.0.0.1:0").unwrap();
        let to = b.local_addr().unwrap();
        a.inner.send_to(b"not a packet", to).unwrap();
        let p = Packet { header: Header { seq: 7, ..Default::default() }, events: vec![], msg: Message::Ping { t0: 5 } };
        a.send(&p, to).unwrap();
        let mut got = None;
        for _ in 0..200 {
            if let Some((q, _)) = b.recv().unwrap() {
                got = Some(q);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let len = p.encode().unwrap().len() as u64;
        assert_eq!(got, Some(p));
        assert_eq!(b.rejected, 1);
        // The garbage was sent around the counters; both arrivals count.
        assert_eq!(a.traffic(), Traffic { datagrams_out: 1, bytes_out: len, ..Default::default() });
        assert_eq!(b.traffic(), Traffic { datagrams_in: 2, bytes_in: len + 12, ..Default::default() });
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
        let hello = Packet { header: Header::default(), events: vec![], msg: Message::Hello { name: "old".into(), password_hash: [0; 32], version: [0, 0, 91], exe_sha256: [0; 32] } };
        let mut bytes = hello.encode().unwrap();
        bytes[4..6].copy_from_slice(&(PROTO - 1).to_le_bytes());
        client.send_raw(&bytes, to_server).unwrap();
        let ping = Packet { header: Header::default(), events: vec![], msg: Message::Ping { t0: 1 } };
        server.send(&ping, to_server).unwrap(); // something valid after it, so recv returns
        assert_eq!(recv_one(&mut server).map(|p| p.0), Some(ping));
        assert_eq!(server.mismatched, vec![MismatchedHello { proto: PROTO - 1, from: to_client, version: [0, 0, 91] }]);
        // The answer in the sender's version reaches a client of any version as a Refuse.
        let refuse = Packet { header: Header::default(), events: vec![], msg: Message::Refuse { reason: RefuseReason::WrongVersion, text: "update".into() } };
        server.send_raw(&refuse.encode_as(PROTO + 1).unwrap(), to_client).unwrap();
        assert_eq!(recv_one(&mut client).map(|p| p.0), Some(refuse));
    }
}
