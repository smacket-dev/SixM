//! SixM: a UDP forwarder in front of a game server that players do reach, so they don't learn its address
//! (docs/sixm/proxies.md). Unlike the [relay](crate::relay) it needs no registration: the server's owner points it at the
//! server and names its address in `sv_proxyIPRanges`.
//!
//! Every datagram to and from the server starts with [`Header`], which says which player it is about: 38 bytes, laid out
//! like Cloudflare's Simple Proxy Protocol. So the server sees players' own addresses, and the forwarder has nothing to
//! remember.

use std::io;
use std::net::{IpAddr, Ipv6Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

/// First bytes of every forwarded datagram. No SixM, status or remote console datagram starts like this.
pub const MAGIC: [u8; 2] = [0x56, 0xEC];
/// Size of a [`Header`].
pub const HEADER: usize = 38;

/// Whom a forwarded datagram is from or for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub player: SocketAddr,
    /// Where the player's datagram arrived.
    pub proxy: SocketAddr,
}

fn put(a: SocketAddr) -> ([u8; 16], [u8; 2]) {
    let ip = match a.ip() {
        IpAddr::V4(v4) => v4.to_ipv6_mapped(),
        IpAddr::V6(v6) => v6,
    };
    (ip.octets(), a.port().to_be_bytes())
}

fn get(b: &[u8; HEADER], ip: usize, port: usize) -> SocketAddr {
    let ip: [u8; 16] = b[ip..ip + 16].try_into().expect("16 bytes");
    SocketAddr::new(IpAddr::V6(Ipv6Addr::from(ip)).to_canonical(), u16::from_be_bytes([b[port], b[port + 1]]))
}

impl Header {
    pub fn encode(&self) -> [u8; HEADER] {
        let ((player, player_port), (proxy, proxy_port)) = (put(self.player), put(self.proxy));
        let mut b = [0; HEADER];
        b[..2].copy_from_slice(&MAGIC);
        b[2..18].copy_from_slice(&player);
        b[18..34].copy_from_slice(&proxy);
        b[34..36].copy_from_slice(&player_port);
        b[36..].copy_from_slice(&proxy_port);
        b
    }

    /// The header of a forwarded datagram and what follows it. IPv4 addresses come out as such.
    pub fn split(b: &[u8]) -> Option<(Self, &[u8])> {
        let (head, rest) = b.split_first_chunk::<HEADER>()?;
        (head[..2] == MAGIC).then(|| (Self { player: get(head, 2, 34), proxy: get(head, 18, 36) }, rest))
    }
}

/// What went through.
#[derive(Debug, Default)]
pub struct Counts {
    pub to_server: AtomicU64,
    pub to_players: AtomicU64,
    /// Datagrams from the server without a header: it doesn't trust this address.
    pub odd: AtomicU64,
}

/// A running forwarder's two sockets.
pub struct Forwarder {
    players: UdpSocket,
    server: UdpSocket,
    at: SocketAddr,
    pub counts: Counts,
}

const MAX: usize = crate::wire::MAX_DATAGRAM;

/// Errors that say nothing about this socket: an earlier datagram found nobody, or there was nothing to read.
fn passing(e: &io::Error) -> bool {
    use io::ErrorKind::*;
    matches!(e.kind(), WouldBlock | TimedOut | Interrupted | ConnectionReset | ConnectionRefused | HostUnreachable | NetworkUnreachable)
}

impl Forwarder {
    pub fn bind(listen: SocketAddr, to: SocketAddr) -> io::Result<Self> {
        let players = UdpSocket::bind(listen)?;
        // Connected, so the system passes on datagrams from the server only.
        let server = UdpSocket::bind(if to.is_ipv6() { "[::]:0" } else { "0.0.0.0:0" })?;
        server.connect(to)?;
        for s in [&players, &server] {
            s.set_read_timeout(Some(Duration::from_millis(200)))?;
        }
        Ok(Self { at: players.local_addr()?, players, server, counts: Counts::default() })
    }

    pub fn addr(&self) -> SocketAddr {
        self.at
    }

    /// The address the server sees, for `sv_proxyIPRanges`.
    pub fn from(&self) -> io::Result<IpAddr> {
        self.server.local_addr().map(|a| a.ip().to_canonical())
    }

    /// Passes datagrams on both ways until `stop` says so.
    pub fn run(&self, stop: &(dyn Fn() -> bool + Sync)) -> io::Result<()> {
        std::thread::scope(|s| {
            let up = s.spawn(|| self.up(stop));
            let down = self.down(stop);
            up.join().unwrap_or_else(|_| Err(io::Error::other("the forwarder's thread stopped"))).and(down)
        })
    }

    fn up(&self, stop: &(dyn Fn() -> bool + Sync)) -> io::Result<()> {
        let mut b = [0u8; HEADER + MAX];
        while !stop() {
            let (n, player) = match self.players.recv_from(&mut b[HEADER..]) {
                Ok(got) => got,
                Err(e) if passing(&e) => continue,
                Err(e) => return Err(e),
            };
            b[..HEADER].copy_from_slice(&Header { player, proxy: self.at }.encode());
            if self.server.send(&b[..HEADER + n]).is_ok() {
                self.counts.to_server.fetch_add(1, Ordering::Relaxed);
            }
        }
        Ok(())
    }

    fn down(&self, stop: &(dyn Fn() -> bool + Sync)) -> io::Result<()> {
        let mut b = [0u8; HEADER + MAX];
        while !stop() {
            let n = match self.server.recv(&mut b) {
                Ok(n) => n,
                Err(e) if passing(&e) => continue,
                Err(e) => return Err(e),
            };
            let Some((head, rest)) = Header::split(&b[..n]).filter(|(h, _)| h.proxy.port() == self.at.port()) else {
                self.counts.odd.fetch_add(1, Ordering::Relaxed);
                continue;
            };
            let to = match (self.at, head.player.ip()) {
                (SocketAddr::V6(_), IpAddr::V4(v4)) => SocketAddr::new(v4.to_ipv6_mapped().into(), head.player.port()),
                _ => head.player,
            };
            if self.players.send_to(rest, to).is_ok() {
                self.counts.to_players.fetch_add(1, Ordering::Relaxed);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_header_reads_back_and_only_whole_ones_do() {
        for player in ["25.1.2.3:50000", "[2001:db8::1]:7777"] {
            let h = Header { player: player.parse().unwrap(), proxy: "25.9.9.9:7777".parse().unwrap() };
            let mut b = h.encode().to_vec();
            b.extend(b"SXS1");
            assert_eq!(Header::split(&b), Some((h, &b"SXS1"[..])));
            assert_eq!(Header::split(&b[..HEADER]), Some((h, &[][..])));
            for cut in 0..HEADER {
                assert_eq!(Header::split(&b[..cut]), None);
            }
            b[0] ^= 1;
            assert_eq!(Header::split(&b), None);
        }
        // The layout, byte for byte.
        let b = Header { player: "25.1.2.3:4660".parse().unwrap(), proxy: "25.9.9.9:22136".parse().unwrap() }.encode();
        assert_eq!(b[..18], [0x56, 0xEC, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 25, 1, 2, 3]);
        assert_eq!(b[34..], [0x12, 0x34, 0x56, 0x78]);
    }

    #[test]
    fn datagrams_go_both_ways_with_the_players_address() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let f = Forwarder::bind("127.0.0.1:0".parse().unwrap(), server.local_addr().unwrap()).unwrap();
        let stop = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| f.run(&|| stop.load(Ordering::Relaxed)).unwrap());
            let players: Vec<UdpSocket> = (0..3).map(|_| UdpSocket::bind("127.0.0.1:0").unwrap()).collect();
            let mut b = [0; 2048];
            for (i, p) in players.iter().enumerate() {
                p.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                p.send_to(&[i as u8; 1300], f.addr()).unwrap();
                let (n, from) = server.recv_from(&mut b).unwrap();
                let (h, rest) = Header::split(&b[..n]).unwrap();
                assert_eq!((h.player, h.proxy, rest), (p.local_addr().unwrap(), f.addr(), &[i as u8; 1300][..]));
                let mut answer = h.encode().to_vec();
                answer.push(i as u8);
                server.send_to(&answer, from).unwrap();
                // Someone who isn't the server can't have it send anything.
                let _ = players[0].send_to(&answer, from);
                let (n, from) = p.recv_from(&mut b).unwrap();
                assert_eq!((&b[..n], from), (&[i as u8][..], f.addr()));
            }
            stop.store(true, Ordering::Relaxed);
        });
        assert_eq!(f.counts.to_players.load(Ordering::Relaxed), 3);
    }
}
