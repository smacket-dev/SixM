//! Thin non-blocking UDP socket that speaks `Packet`s and drops anything that isn't one.

use std::io;
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};

use revived_proto::{Header, Message, Packet, MAX_PACKET};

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
    buf: Box<[u8; MAX_PACKET + 1]>,
    /// Datagrams dropped because they weren't valid packets of our `PROTO`.
    pub rejected: u64,
    /// A139: status queries (`info::query`) waiting for an answer: (nonce, from). At most 64 kept; a client
    /// socket never answers them (the server drains them).
    pub queries: Vec<(u32, SocketAddr)>,
    /// SixM v0.2: Hellos from peers on another protocol version, at most 64 kept (the server drains them).
    pub mismatched: Vec<MismatchedHello>,
    /// SixM: datagrams and bytes moved, for performance reports (see `traffic`).
    traffic: std::cell::Cell<Traffic>,
}

impl Socket {
    pub fn bind(addr: impl ToSocketAddrs) -> io::Result<Self> {
        let inner = UdpSocket::bind(addr)?;
        inner.set_nonblocking(true)?;
        Ok(Self { inner, buf: Box::new([0; MAX_PACKET + 1]), rejected: 0, queries: Vec::new(), mismatched: Vec::new(), traffic: Default::default() })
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
        let n = self.inner.send_to(bytes, to)?;
        self.count(true, n);
        Ok(n)
    }

    /// The next valid packet, or `None` when nothing is waiting. Invalid datagrams are counted
    /// in `rejected` and skipped.
    pub fn recv(&mut self) -> io::Result<Option<(Packet, SocketAddr)>> {
        loop {
            match self.inner.recv_from(&mut self.buf[..]) {
                Ok((n, from)) => match {
                    self.count(false, n);
                    Packet::decode(&self.buf[..n])
                } {
                    Ok(p) => return Ok(Some((p, from))),
                    Err(_) => match revived_proto::info::parse_query(&self.buf[..n]) {
                        Some(nonce) => {
                            if self.queries.len() >= 64 {
                                self.queries.remove(0);
                            }
                            self.queries.push((nonce, from));
                        }
                        // SixM v0.2: another protocol version. Its Hello is kept for an explicit refusal;
                        // its Refuse is passed on (the layout is shared), so a client can show why.
                        None => match Packet::decode_mismatched(&self.buf[..n]) {
                            Ok(m) => match m.msg {
                                Message::Hello { version, .. } => {
                                    self.rejected += 1;
                                    if self.mismatched.len() >= 64 {
                                        self.mismatched.remove(0);
                                    }
                                    self.mismatched.push(MismatchedHello { proto: m.proto, from, version });
                                }
                                msg => return Ok(Some((Packet { header: Header::default(), events: Vec::new(), msg }, from))),
                            },
                            Err(_) => self.rejected += 1,
                        },
                    },
                },
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                // Windows reports an ICMP port-unreachable from an earlier send as a recv error.
                Err(e) if e.kind() == io::ErrorKind::ConnectionReset => continue,
                Err(e) => return Err(e),
            }
        }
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
