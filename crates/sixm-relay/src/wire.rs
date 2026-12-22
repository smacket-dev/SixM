//! The relay's datagrams. Every one starts with [`MAGIC`] and [`VERSION`], then a kind byte; numbers are
//! big-endian. They never parse as game packets (those start with the game's own magic), so one UDP socket can
//! carry both, and a SixM build that knows nothing of relays drops them as invalid.
//!
//! | Kind | Direction | Body |
//! | --- | --- | --- |
//! | `REGISTER` 0x01 | server → relay | nonce (16), unix time (8), wanted port (2), cookie (16), MAC (32) |
//! | `KEEPALIVE` 0x02 | server → relay | token (8), 8 zero bytes (so a refusal is never bigger) |
//! | `SERVER_DATA` 0x03 | server → relay | token (8), player address, payload |
//! | `UNREGISTER` 0x04 | server → relay | token (8) |
//! | `REGISTERED` 0x11 | relay → server | token (8), public port (2), the server's address as the relay sees it, lease seconds (2) |
//! | `DENIED` 0x12 | relay → server | reason (1), about (8: the token, or the registration nonce's first 8 bytes), text (UTF-8, rest) |
//! | `RELAY_DATA` 0x13 | relay → server | token (8), player address, payload |
//! | `PUNCH` 0x14 | relay → server | token (8), player address |
//! | `ALIVE` 0x15 | relay → server | token (8) |
//! | `COOKIE` 0x16 | relay → server | nonce (16), cookie (16): send the registration again with it |
//! | `PUNCH_REQUEST` 0x21 | player → relay (public port) | nonce (8), cookie (16: zeros, or the one the relay sent), zero padding to [`PUNCH_REQUEST_LEN`] bytes, so the answer is never bigger |
//! | `PUNCH_INFO` 0x22 | relay → player | the server's address as the relay sees it, the request's nonce (8), a cookie for this player's address (16) |
//! | `PUNCH_HELLO` 0x31 | server → player | nothing (opens the server's NAT towards the player) |
//!
//! An address is a family byte (4 or 6), the IP (4 or 16 bytes) and the port (2).
//!
//! Nothing the relay sends to an address it hasn't verified is bigger than what arrived from it, so it can't be
//! used to amplify traffic at someone else. A registration first gets a `COOKIE` (smaller than the request) and
//! only the registration that echoes it back gets a port, so a forged source address can't register.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

/// The first four bytes of every relay datagram.
pub const MAGIC: [u8; 4] = *b"SXRL";
/// The relay protocol version, separate from the game protocol. A relay answers a `REGISTER` of another version
/// with `DENIED` ([`deny::VERSION`]) in that version's layout, which is the same for every version.
pub const VERSION: u8 = 1;

pub const REGISTER: u8 = 0x01;
pub const KEEPALIVE: u8 = 0x02;
pub const SERVER_DATA: u8 = 0x03;
pub const UNREGISTER: u8 = 0x04;
pub const REGISTERED: u8 = 0x11;
pub const DENIED: u8 = 0x12;
pub const RELAY_DATA: u8 = 0x13;
pub const PUNCH: u8 = 0x14;
pub const ALIVE: u8 = 0x15;
pub const COOKIE: u8 = 0x16;
pub const PUNCH_REQUEST: u8 = 0x21;
pub const PUNCH_INFO: u8 = 0x22;
pub const PUNCH_HELLO: u8 = 0x31;

/// Why a relay refused a registration.
pub mod deny {
    /// Another relay protocol version.
    pub const VERSION: u8 = 1;
    /// The shared secret didn't match (or the server sent none and the relay wants one).
    pub const SECRET: u8 = 2;
    /// The timestamp was too far from the relay's clock, or the nonce was seen before.
    pub const STALE: u8 = 3;
    /// No free public port, or too many servers.
    pub const FULL: u8 = 4;
    /// Too many registrations from this address.
    pub const RATE: u8 = 5;
    /// A keepalive for a registration the relay doesn't hold (it restarted, or the lease ran out): register again.
    pub const UNKNOWN: u8 = 6;
}

/// A punch request's length with its padding: never smaller than the answer (at most 49 bytes).
pub const PUNCH_REQUEST_LEN: usize = 56;
/// A keepalive's padding, so the refusal of an unknown one (15 bytes) is never bigger.
pub const KEEPALIVE_PAD: usize = 8;

/// The largest datagram either side sends: the game's largest packet plus the relay header.
pub const MAX_DATAGRAM: usize = 2048;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Msg<'a> {
    Register { nonce: [u8; 16], time: u64, want_port: u16, cookie: [u8; 16], mac: [u8; 32] },
    Keepalive { token: u64 },
    ServerData { token: u64, player: SocketAddr, payload: &'a [u8] },
    Unregister { token: u64 },
    Registered { token: u64, public_port: u16, seen: SocketAddr, lease_s: u16 },
    Denied { reason: u8, about: u64, text: String },
    RelayData { token: u64, player: SocketAddr, payload: &'a [u8] },
    Punch { token: u64, player: SocketAddr },
    Alive { token: u64 },
    Cookie { nonce: [u8; 16], cookie: [u8; 16] },
    PunchRequest { nonce: [u8; 8], cookie: [u8; 16] },
    PunchInfo { server: SocketAddr, nonce: [u8; 8], cookie: [u8; 16] },
    PunchHello,
}

/// True if `b` is a relay datagram of any version (worth handing to the relay code rather than the game).
pub fn is_relay(b: &[u8]) -> bool {
    b.len() >= 6 && b[..4] == MAGIC
}

fn put_addr(out: &mut Vec<u8>, a: SocketAddr) {
    match a.ip() {
        IpAddr::V4(ip) => {
            out.push(4);
            out.extend_from_slice(&ip.octets());
        }
        IpAddr::V6(ip) => {
            out.push(6);
            out.extend_from_slice(&ip.octets());
        }
    }
    out.extend_from_slice(&a.port().to_be_bytes());
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if self.0.len() < n {
            return None;
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Some(a)
    }
    fn arr<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N).map(|s| s.try_into().unwrap())
    }
    fn u16(&mut self) -> Option<u16> {
        self.arr().map(u16::from_be_bytes)
    }
    fn u64(&mut self) -> Option<u64> {
        self.arr().map(u64::from_be_bytes)
    }
    fn addr(&mut self) -> Option<SocketAddr> {
        let ip = match self.take(1)?[0] {
            4 => IpAddr::V4(Ipv4Addr::from(self.arr::<4>()?)),
            6 => IpAddr::V6(Ipv6Addr::from(self.arr::<16>()?)),
            _ => return None,
        };
        Some(SocketAddr::new(ip, self.u16()?))
    }
    fn done(&self) -> Option<()> {
        self.0.is_empty().then_some(())
    }
}

impl<'a> Msg<'a> {
    pub fn encode(&self) -> Vec<u8> {
        let mut o = Vec::with_capacity(64);
        o.extend_from_slice(&MAGIC);
        o.push(VERSION);
        match self {
            Msg::Register { nonce, time, want_port, cookie, mac } => {
                o.push(REGISTER);
                o.extend_from_slice(nonce);
                o.extend_from_slice(&time.to_be_bytes());
                o.extend_from_slice(&want_port.to_be_bytes());
                o.extend_from_slice(cookie);
                o.extend_from_slice(mac);
            }
            Msg::Keepalive { token } => {
                o.push(KEEPALIVE);
                o.extend_from_slice(&token.to_be_bytes());
                o.extend_from_slice(&[0; KEEPALIVE_PAD]);
            }
            Msg::ServerData { token, player, payload } => {
                o.push(SERVER_DATA);
                o.extend_from_slice(&token.to_be_bytes());
                put_addr(&mut o, *player);
                o.extend_from_slice(payload);
            }
            Msg::Unregister { token } => {
                o.push(UNREGISTER);
                o.extend_from_slice(&token.to_be_bytes());
            }
            Msg::Registered { token, public_port, seen, lease_s } => {
                o.push(REGISTERED);
                o.extend_from_slice(&token.to_be_bytes());
                o.extend_from_slice(&public_port.to_be_bytes());
                put_addr(&mut o, *seen);
                o.extend_from_slice(&lease_s.to_be_bytes());
            }
            Msg::Denied { reason, about, text } => {
                o.push(DENIED);
                o.push(*reason);
                o.extend_from_slice(&about.to_be_bytes());
                o.extend_from_slice(text.as_bytes());
            }
            Msg::RelayData { token, player, payload } => {
                o.push(RELAY_DATA);
                o.extend_from_slice(&token.to_be_bytes());
                put_addr(&mut o, *player);
                o.extend_from_slice(payload);
            }
            Msg::Punch { token, player } => {
                o.push(PUNCH);
                o.extend_from_slice(&token.to_be_bytes());
                put_addr(&mut o, *player);
            }
            Msg::Alive { token } => {
                o.push(ALIVE);
                o.extend_from_slice(&token.to_be_bytes());
            }
            Msg::Cookie { nonce, cookie } => {
                o.push(COOKIE);
                o.extend_from_slice(nonce);
                o.extend_from_slice(cookie);
            }
            Msg::PunchRequest { nonce, cookie } => {
                o.push(PUNCH_REQUEST);
                o.extend_from_slice(nonce);
                o.extend_from_slice(cookie);
                o.resize(PUNCH_REQUEST_LEN, 0);
            }
            Msg::PunchInfo { server, nonce, cookie } => {
                o.push(PUNCH_INFO);
                put_addr(&mut o, *server);
                o.extend_from_slice(nonce);
                o.extend_from_slice(cookie);
            }
            Msg::PunchHello => o.push(PUNCH_HELLO),
        }
        o
    }

    /// The datagram as a message of this version, or `None` (another version, a bad kind or a bad length).
    pub fn decode(b: &'a [u8]) -> Option<Self> {
        if !is_relay(b) || b[4] != VERSION {
            return None;
        }
        let mut r = Reader(&b[6..]);
        let m = match b[5] {
            REGISTER => {
                let m = Msg::Register { nonce: r.arr()?, time: r.u64()?, want_port: r.u16()?, cookie: r.arr()?, mac: r.arr()? };
                r.done()?;
                m
            }
            KEEPALIVE => {
                let token = r.u64()?;
                r.take(KEEPALIVE_PAD)?;
                Msg::Keepalive { token }
            }
            SERVER_DATA => Msg::ServerData { token: r.u64()?, player: r.addr()?, payload: r.0 },
            UNREGISTER => Msg::Unregister { token: r.u64()? },
            REGISTERED => Msg::Registered { token: r.u64()?, public_port: r.u16()?, seen: r.addr()?, lease_s: r.u16()? },
            DENIED => Msg::Denied { reason: r.take(1)?[0], about: r.u64()?, text: String::from_utf8_lossy(r.0).into_owned() },
            RELAY_DATA => Msg::RelayData { token: r.u64()?, player: r.addr()?, payload: r.0 },
            PUNCH => Msg::Punch { token: r.u64()?, player: r.addr()? },
            ALIVE => Msg::Alive { token: r.u64()? },
            COOKIE => {
                let m = Msg::Cookie { nonce: r.arr()?, cookie: r.arr()? };
                r.done()?;
                m
            }
            PUNCH_REQUEST => {
                if b.len() < PUNCH_REQUEST_LEN {
                    return None;
                }
                Msg::PunchRequest { nonce: r.arr()?, cookie: r.arr()? }
            }
            PUNCH_INFO => {
                let m = Msg::PunchInfo { server: r.addr()?, nonce: r.arr()?, cookie: r.arr()? };
                r.done()?;
                m
            }
            PUNCH_HELLO => Msg::PunchHello,
            _ => return None,
        };
        Some(m)
    }
}

/// A `DENIED` for a peer of another relay version: the layout of `DENIED` is fixed for every version.
pub fn denied_as(version: u8, reason: u8, text: &str) -> Vec<u8> {
    let mut o = Msg::Denied { reason, about: 0, text: text.into() }.encode();
    o[4] = version;
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_message_round_trips() {
        let v4: SocketAddr = "25.1.2.3:7777".parse().unwrap();
        let v6: SocketAddr = "[2001:db8::1]:40000".parse().unwrap();
        let msgs = [
            Msg::Register { nonce: [7; 16], time: 1_800_000_000, want_port: 7801, cookie: [3; 16], mac: [9; 32] },
            Msg::Cookie { nonce: [7; 16], cookie: [3; 16] },
            Msg::Keepalive { token: 42 },
            Msg::ServerData { token: 42, player: v4, payload: b"game bytes" },
            Msg::ServerData { token: 42, player: v6, payload: b"" },
            Msg::Unregister { token: 1 },
            Msg::Registered { token: 3, public_port: 7801, seen: v6, lease_s: 30 },
            Msg::Denied { reason: deny::SECRET, about: 9, text: "wrong secret".into() },
            Msg::RelayData { token: 3, player: v6, payload: &[1, 2, 3] },
            Msg::Punch { token: 3, player: v4 },
            Msg::Alive { token: 3 },
            Msg::PunchRequest { nonce: [1; 8], cookie: [2; 16] },
            Msg::PunchInfo { server: v4, nonce: [1; 8], cookie: [2; 16] },
            Msg::PunchHello,
        ];
        for m in msgs {
            let b = m.encode();
            assert!(is_relay(&b));
            assert_eq!(Msg::decode(&b), Some(m.clone()), "{m:?}");
        }
    }

    #[test]
    fn junk_other_versions_and_truncations_are_refused() {
        assert_eq!(Msg::decode(b""), None);
        assert_eq!(Msg::decode(b"SXRL"), None);
        assert_eq!(Msg::decode(b"RVPK\x01\x02"), None);
        let mut b = Msg::Keepalive { token: 1 }.encode();
        b[4] = 2;
        assert_eq!(Msg::decode(&b), None);
        assert!(is_relay(&b));
        let b = Msg::Register { nonce: [0; 16], time: 1, want_port: 0, cookie: [0; 16], mac: [0; 32] }.encode();
        for n in 6..b.len() {
            assert_eq!(Msg::decode(&b[..n]), None, "{n}");
        }
        let mut long = b.clone();
        long.push(0);
        assert_eq!(Msg::decode(&long), None);
        let b = Msg::Punch { token: 1, player: "1.2.3.4:5".parse().unwrap() }.encode();
        let mut bad = b.clone();
        bad[14] = 5; // family byte
        assert_eq!(Msg::decode(&bad), None);
        assert_eq!(Msg::decode(&b[..b.len() - 1]), None);
        // A Denied for another version keeps its layout.
        let d = denied_as(9, deny::VERSION, "relay protocol 1");
        assert_eq!(d[4], 9);
        let mut back = d.clone();
        back[4] = VERSION;
        assert_eq!(Msg::decode(&back), Some(Msg::Denied { reason: deny::VERSION, about: 0, text: "relay protocol 1".into() }));
        // An unpadded punch request isn't one, and the answer is never bigger than the request.
        assert_eq!(Msg::decode(&[&MAGIC[..], &[VERSION, PUNCH_REQUEST], &[0; 24]].concat()), None);
        let info = Msg::PunchInfo { server: "[2001:db8::1]:1".parse().unwrap(), nonce: [0; 8], cookie: [0; 16] }.encode();
        assert!(info.len() <= Msg::PunchRequest { nonce: [0; 8], cookie: [0; 16] }.encode().len());
        let unknown = Msg::Denied { reason: deny::UNKNOWN, about: 1, text: String::new() }.encode();
        assert!(unknown.len() <= Msg::Keepalive { token: 1 }.encode().len());
    }
}
