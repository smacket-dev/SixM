//! The relay: one control socket for servers, one public UDP port per registered server for its players.
//!
//! A server registers from its game socket, so the relay learns the address its router gives that socket and can
//! reach it through the router without any port forward. Players send to the server's public port on the relay;
//! the relay wraps each datagram with the player's address and passes it to the server, and passes the server's
//! answers back to the player. It also answers players' punch requests (see [`crate::wire`]), so the two sides can
//! try a direct path first.
//!
//! Abuse: a registration gets a port only after it echoes a cookie sent to its source address, so a forged
//! source can't register (or point a port at a victim). A player proves its address the same way, by echoing the
//! cookie from a punch answer. Until then a server may send it at most [`UNPROVEN_PER_BYTE`] times what arrived
//! from that address, with no head start, so a datagram with a forged source gains an attacker almost nothing;
//! once proven, [`CREDIT_PER_BYTE`] times, as game snapshots are bigger than inputs. The relay's own answers to
//! unverified addresses are never bigger than the request.
//!
//! Limits, all per relay: servers in all and per address, sessions (players) in all and per address, new sessions
//! and datagrams a second per player address, and registrations a minute per address. With a shared secret only
//! servers that know it can register. Answers go only to players that have a session, so a server can't use the
//! relay to send to anyone else.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};

use crate::wire::{self, deny, Msg};

#[derive(Clone, Debug)]
pub struct Options {
    /// The control socket servers register with.
    pub bind: SocketAddr,
    /// Public ports handed to servers, inclusive. `None`: any free port the OS picks.
    pub ports: Option<(u16, u16)>,
    /// Only servers that know this may register (`None`: anyone may, up to the limits).
    pub secret: Option<Vec<u8>>,
    pub max_servers: usize,
    pub servers_per_ip: usize,
    pub registers_per_ip_per_min: u32,
    /// Players across all servers.
    pub max_sessions: usize,
    pub sessions_per_ip: usize,
    pub new_sessions_per_ip_per_min: u32,
    /// Datagrams a second one player address may send (bursts of twice that are allowed).
    pub packets_per_ip_per_s: u32,
    /// Seconds a server stays registered without a keepalive.
    pub lease_s: u16,
    /// Seconds a player's session stays open without traffic.
    pub session_idle_s: u16,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            bind: SocketAddr::from(([0, 0, 0, 0], crate::DEFAULT_PORT)),
            ports: Some((crate::DEFAULT_PORT + 1, crate::DEFAULT_PORT + 64)),
            secret: None,
            max_servers: 32,
            servers_per_ip: 4,
            registers_per_ip_per_min: 12,
            max_sessions: 512,
            sessions_per_ip: 8,
            new_sessions_per_ip_per_min: 30,
            packets_per_ip_per_s: 400,
            lease_s: 30,
            session_idle_s: 30,
        }
    }
}

/// Counters since the relay started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub registered: u64,
    pub denied: u64,
    pub to_server: u64,
    pub to_players: u64,
    pub punches: u64,
    /// Player datagrams dropped by the per-address rate limit.
    pub dropped_rate: u64,
    /// New sessions refused by the session caps.
    pub dropped_cap: u64,
    /// Server datagrams for a player without a session, or with a wrong token.
    pub dropped_unknown: u64,
    /// Server datagrams past what the player's own traffic allows ([`CREDIT_PER_BYTE`]).
    pub dropped_credit: u64,
}

/// Bytes a server may send a proven player for each byte the player sent (game snapshots are bigger than inputs).
pub const CREDIT_PER_BYTE: u64 = 32;
/// The head start a player gets once it proves its address, and the most credit a proven session can hold.
pub const CREDIT_START: u64 = 16 * 1024;
pub const CREDIT_MAX: u64 = 512 * 1024;
/// Bytes a server may send an unproven address for each byte that arrived from it, and the most it can bank.
pub const UNPROVEN_PER_BYTE: u64 = 3;
pub const UNPROVEN_MAX: u64 = 16 * 1024;
/// How long a proof lasts for an address without a session.
pub const PROOF_US: u64 = 120_000_000;
/// New addresses the relay starts tracking a minute, so forged sources can't fill the table and lock players out.
pub const NEW_ADDRESSES_PER_MIN: u32 = 8192;
/// Addresses (IPv6: /64 networks) whose limits are tracked at once; past this, new ones are refused until the
/// minute turns. Registration nonces kept at once (only with a secret).
pub const MAX_TRACKED: usize = 65_536;

struct Session {
    /// When the player last sent something; only the player's own traffic keeps a session open.
    last_us: u64,
    credit: u64,
    /// The player echoed a cookie we sent its address.
    proven: bool,
}

struct Hosted {
    addr: SocketAddr,
    port: u16,
    sock: UdpSocket,
    last_us: u64,
    sessions: HashMap<SocketAddr, Session>,
}

#[derive(Default)]
struct PerIp {
    tokens: f64,
    refilled_us: u64,
    minute: u64,
    new_sessions: u32,
    registers: u32,
    punches: u32,
    unknowns: u32,
}

/// Punch requests one address may make a minute.
pub const PUNCHES_PER_IP_PER_MIN: u32 = 30;
/// Answers to keepalives for unknown registrations one address gets a minute.
pub const UNKNOWNS_PER_IP_PER_MIN: u32 = 12;

pub struct Relay {
    ctl: UdpSocket,
    opts: Options,
    servers: HashMap<u64, Hosted>,
    by_addr: HashMap<SocketAddr, u64>,
    per_ip: HashMap<IpAddr, PerIp>,
    /// Registration nonces seen, until the unix time they could no longer pass the clock check (with a secret only).
    nonces: HashMap<[u8; 16], u64>,
    /// Keys the address cookies (new every start).
    cookie_key: [u8; 32],
    /// Player addresses that echoed a cookie, until when (for a session that starts after the proof).
    proven: HashMap<SocketAddr, u64>,
    /// New tracked addresses this minute: (minute, count).
    new_addresses: (u64, u32),
    buf: Box<[u8; wire::MAX_DATAGRAM]>,
    pub stats: Stats,
    /// Lines for the operator (registrations, expiries, refusals), drained by the caller.
    pub log: Vec<String>,
}

fn nonblocking(addr: SocketAddr) -> io::Result<UdpSocket> {
    let s = UdpSocket::bind(addr)?;
    s.set_nonblocking(true)?;
    Ok(s)
}

/// What one address counts as for limits: IPv4 seen through an IPv6 socket as plain IPv4, IPv6 by its /64 (one
/// home network gets a whole /64, so per-address limits would mean nothing otherwise).
fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => IpAddr::V4(v4),
            None => {
                let s = v6.segments();
                IpAddr::V6(std::net::Ipv6Addr::new(s[0], s[1], s[2], s[3], 0, 0, 0, 0))
            }
        },
        ip => ip,
    }
}

fn addr_bytes(a: SocketAddr) -> Vec<u8> {
    let mut b = match a.ip() {
        IpAddr::V4(v) => v.octets().to_vec(),
        IpAddr::V6(v) => v.octets().to_vec(),
    };
    b.extend_from_slice(&a.port().to_be_bytes());
    b
}

impl Relay {
    pub fn bind(opts: Options) -> io::Result<Self> {
        if let Some((a, b)) = opts.ports {
            if a == 0 || a > b {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("public ports {a}-{b} aren't a range")));
            }
        }
        let ctl = nonblocking(opts.bind)?;
        Ok(Self {
            ctl,
            opts,
            servers: HashMap::new(),
            by_addr: HashMap::new(),
            per_ip: HashMap::new(),
            nonces: HashMap::new(),
            cookie_key: crate::random::<32>()?,
            proven: HashMap::new(),
            new_addresses: (0, 0),
            buf: Box::new([0; wire::MAX_DATAGRAM]),
            stats: Stats::default(),
            log: Vec::new(),
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.ctl.local_addr()
    }

    pub fn servers(&self) -> usize {
        self.servers.len()
    }

    fn cookie(&self, addr: SocketAddr, unix_s: u64) -> [u8; 16] {
        // Players and servers share the scheme: either proves only that the address receives our datagrams.
        let mac = crate::hmac_sha256(&self.cookie_key, &[b"cookie", &addr_bytes(addr), &(unix_s / 60).to_be_bytes()]);
        mac[..16].try_into().unwrap()
    }

    /// True if `c` is the cookie this relay sent `addr` this minute or the one before.
    fn cookie_ok(&self, addr: SocketAddr, c: &[u8; 16], unix_s: u64) -> bool {
        let pad = |x: [u8; 16]| {
            let mut y = [0u8; 32];
            y[..16].copy_from_slice(&x);
            y
        };
        [unix_s, unix_s.saturating_sub(60)].iter().any(|t| crate::same(&pad(self.cookie(addr, *t)), &pad(*c)))
    }

    pub fn sessions(&self) -> usize {
        self.servers.values().map(|s| s.sessions.len()).sum()
    }

    /// The public port of the server registered from `addr`.
    pub fn port_of(&self, addr: SocketAddr) -> Option<u16> {
        self.by_addr.get(&addr).and_then(|t| self.servers.get(t)).map(|s| s.port)
    }

    /// Runs until `stop` is set.
    pub fn run(&mut self, start: std::time::Instant, stop: &AtomicBool, mut log: impl FnMut(String)) {
        while !stop.load(Ordering::Relaxed) {
            let busy = self.poll(start.elapsed().as_micros() as u64, crate::unix_now());
            for l in self.log.drain(..) {
                log(l);
            }
            if !busy {
                std::thread::sleep(std::time::Duration::from_micros(500));
            }
        }
    }

    /// Moves what is waiting and expires what is old. True if any datagram moved.
    pub fn poll(&mut self, now_us: u64, unix_s: u64) -> bool {
        let mut busy = false;
        for _ in 0..256 {
            match self.ctl.recv_from(&mut self.buf[..]) {
                Ok((n, from)) => {
                    busy = true;
                    let b = self.buf[..n].to_vec();
                    self.control(&b, from, now_us, unix_s);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::ConnectionReset => continue,
                Err(_) => break,
            }
        }
        let tokens: Vec<u64> = self.servers.keys().copied().collect();
        for token in tokens {
            for _ in 0..256 {
                let Some(srv) = self.servers.get(&token) else { break };
                match srv.sock.recv_from(&mut self.buf[..]) {
                    Ok((n, from)) => {
                        busy = true;
                        let b = self.buf[..n].to_vec();
                        self.from_player(token, &b, from, now_us, unix_s);
                    }
                    Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::ConnectionReset => continue,
                    Err(_) => break,
                }
            }
        }
        self.expire(now_us, unix_s);
        busy
    }

    fn send_ctl(&self, m: &Msg, to: SocketAddr) {
        let _ = self.ctl.send_to(&m.encode(), to);
    }

    /// Refuses a registration from a verified address. `about`: the first 8 bytes of its nonce.
    fn deny(&mut self, from: SocketAddr, reason: u8, about: u64, text: &str) {
        self.stats.denied += 1;
        self.log.push(format!("refused a server at {from}: {text}"));
        self.send_ctl(&Msg::Denied { reason, about, text: text.into() }, from);
    }

    /// The limits of `ip`'s address, or `None` when too many addresses are tracked already (refuse).
    fn ip_entry(&mut self, ip: IpAddr, now_us: u64) -> Option<&mut PerIp> {
        let rate = f64::from(self.opts.packets_per_ip_per_s);
        let key = canonical(ip);
        if !self.per_ip.contains_key(&key) {
            let minute = now_us / 60_000_000;
            if self.new_addresses.0 != minute {
                self.new_addresses = (minute, 0);
            }
            if self.new_addresses.1 >= NEW_ADDRESSES_PER_MIN {
                return None;
            }
            if self.per_ip.len() >= MAX_TRACKED {
                self.per_ip.retain(|_, e| e.minute == minute);
                if self.per_ip.len() >= MAX_TRACKED {
                    return None;
                }
            }
            self.new_addresses.1 += 1;
        }
        let e = self.per_ip.entry(key).or_insert_with(|| PerIp { tokens: rate * 2.0, refilled_us: now_us, minute: now_us / 60_000_000, ..Default::default() });
        let minute = now_us / 60_000_000;
        if e.minute != minute {
            e.minute = minute;
            e.new_sessions = 0;
            e.registers = 0;
            e.punches = 0;
            e.unknowns = 0;
        }
        e.tokens = (e.tokens + now_us.saturating_sub(e.refilled_us) as f64 * rate / 1e6).min(rate * 2.0);
        e.refilled_us = now_us;
        Some(e)
    }

    fn control(&mut self, b: &[u8], from: SocketAddr, now_us: u64, unix_s: u64) {
        if wire::is_relay(b) && b[4] != wire::VERSION && b[5] == wire::REGISTER {
            // Answered only when the refusal is no bigger than the request.
            let reply = wire::denied_as(b[4], deny::VERSION, &format!("relay protocol {}", wire::VERSION));
            if reply.len() <= b.len() {
                self.stats.denied += 1;
                let _ = self.ctl.send_to(&reply, from);
            }
            return;
        }
        match Msg::decode(b) {
            Some(Msg::Register { nonce, time, want_port, cookie, mac }) => {
                if self.cookie_ok(from, &cookie, unix_s) {
                    self.register(from, nonce, time, want_port, mac, now_us, unix_s);
                } else {
                    // Prove the source address first; the cookie answer is smaller than the request.
                    self.send_ctl(&Msg::Cookie { nonce, cookie: self.cookie(from, unix_s) }, from);
                }
            }
            Some(Msg::Keepalive { token }) => match self.servers.get_mut(&token) {
                Some(s) if s.addr == from => {
                    s.last_us = now_us;
                    self.send_ctl(&Msg::Alive { token }, from);
                }
                _ => {
                    let limit = UNKNOWNS_PER_IP_PER_MIN;
                    if let Some(e) = self.ip_entry(from.ip(), now_us) {
                        e.unknowns += 1;
                        if e.unknowns <= limit {
                            self.send_ctl(&Msg::Denied { reason: deny::UNKNOWN, about: token, text: String::new() }, from);
                        }
                    }
                }
            },
            Some(Msg::ServerData { token, player, payload }) => match self.servers.get_mut(&token) {
                Some(s) if s.addr == from => match s.sessions.get_mut(&player) {
                    Some(sess) if sess.credit >= payload.len() as u64 => {
                        s.last_us = now_us;
                        sess.credit -= payload.len() as u64;
                        if s.sock.send_to(payload, player).is_ok() {
                            self.stats.to_players += 1;
                        }
                    }
                    Some(_) => self.stats.dropped_credit += 1,
                    None => self.stats.dropped_unknown += 1,
                },
                _ => self.stats.dropped_unknown += 1,
            },
            Some(Msg::Unregister { token }) => {
                if self.servers.get(&token).is_some_and(|s| s.addr == from) {
                    self.drop_server(token, "unregistered");
                }
            }
            _ => {}
        }
    }

    /// A registration from an address that proved it receives our datagrams (it echoed the cookie).
    #[allow(clippy::too_many_arguments)]
    fn register(&mut self, from: SocketAddr, nonce: [u8; 16], time: u64, want_port: u16, mac: [u8; 32], now_us: u64, unix_s: u64) {
        let about = u64::from_be_bytes(nonce[..8].try_into().unwrap());
        if let Some(secret) = &self.opts.secret {
            if !crate::same(&mac, &crate::register_mac(Some(secret), &nonce, time, want_port)) {
                return self.deny(from, deny::SECRET, about, "wrong relay_secret (ask the relay's operator for it)");
            }
        }
        let limit = self.opts.registers_per_ip_per_min;
        match self.ip_entry(from.ip(), now_us) {
            Some(e) if e.registers < limit => e.registers += 1,
            _ => return self.deny(from, deny::RATE, about, "too many registrations from this address; wait a minute"),
        }
        if time.abs_diff(unix_s) > crate::MAX_SKEW_S {
            return self.deny(from, deny::STALE, about, "the server's clock is more than 5 minutes off the relay's");
        }
        // Replays matter only with a secret: without one, anyone at that address may register anyway.
        if self.opts.secret.is_some() {
            if self.nonces.contains_key(&nonce) {
                return self.deny(from, deny::STALE, about, "replayed registration");
            }
            if self.nonces.len() >= MAX_TRACKED {
                return self.deny(from, deny::RATE, about, "this relay is busy; try again in a minute");
            }
            self.nonces.insert(nonce, time + crate::MAX_SKEW_S + 1);
        }
        // A server registering again from the same address (its keepalives were lost, or it restarted) keeps its port.
        if let Some(old) = self.by_addr.get(&from).copied() {
            if let Some(mut s) = self.servers.remove(&old) {
                let token = self.new_token();
                s.last_us = now_us;
                let port = s.port;
                self.servers.insert(token, s);
                self.by_addr.insert(from, token);
                self.stats.registered += 1;
                self.send_ctl(&Msg::Registered { token, public_port: port, seen: from, lease_s: self.opts.lease_s }, from);
                return;
            }
        }
        if self.servers.len() >= self.opts.max_servers {
            return self.deny(from, deny::FULL, about, "this relay has no room for another server");
        }
        let ip = canonical(from.ip());
        if self.servers.values().filter(|s| canonical(s.addr.ip()) == ip).count() >= self.opts.servers_per_ip {
            return self.deny(from, deny::FULL, about, "too many servers from this address on this relay");
        }
        let Some(sock) = self.open_port(want_port) else {
            return self.deny(from, deny::FULL, about, "no free public port on this relay");
        };
        let port = sock.local_addr().map(|a| a.port()).unwrap_or(0);
        let token = self.new_token();
        self.servers.insert(token, Hosted { addr: from, port, sock, last_us: now_us, sessions: HashMap::new() });
        self.by_addr.insert(from, token);
        self.stats.registered += 1;
        self.log.push(format!("server at {from} registered: players join on port {port}"));
        self.send_ctl(&Msg::Registered { token, public_port: port, seen: from, lease_s: self.opts.lease_s }, from);
    }

    fn new_token(&self) -> u64 {
        loop {
            let t = crate::random::<8>().map(u64::from_be_bytes).unwrap_or_else(|_| {
                // No OS randomness: still unique, though guessable. Tokens are a second check after the address.
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1)
            });
            if t != 0 && !self.servers.contains_key(&t) {
                return t;
            }
        }
    }

    fn open_port(&self, want: u16) -> Option<UdpSocket> {
        let ip = self.opts.bind.ip();
        let used = |p: u16| self.servers.values().any(|s| s.port == p);
        match self.opts.ports {
            None => {
                if want != 0 && !used(want) {
                    if let Ok(s) = nonblocking(SocketAddr::new(ip, want)) {
                        return Some(s);
                    }
                }
                nonblocking(SocketAddr::new(ip, 0)).ok()
            }
            Some((a, b)) => {
                let wanted = (a..=b).contains(&want).then_some(want);
                wanted.into_iter().chain(a..=b).filter(|p| !used(*p)).find_map(|p| nonblocking(SocketAddr::new(ip, p)).ok())
            }
        }
    }

    fn from_player(&mut self, token: u64, b: &[u8], from: SocketAddr, now_us: u64, unix_s: u64) {
        match self.ip_entry(from.ip(), now_us) {
            Some(e) if e.tokens >= 1.0 => e.tokens -= 1.0,
            _ => {
                self.stats.dropped_rate += 1;
                return;
            }
        }
        let Some(srv) = self.servers.get(&token) else { return };
        let server = srv.addr;
        if wire::is_relay(b) {
            // The answer is no bigger than the (padded) request; the game server's punches are capped per address.
            if let Some(Msg::PunchRequest { nonce, cookie }) = Msg::decode(b) {
                let ok = self.ip_entry(from.ip(), now_us).is_some_and(|e| {
                    e.punches += 1;
                    e.punches <= PUNCHES_PER_IP_PER_MIN
                });
                if !ok {
                    self.stats.dropped_rate += 1;
                    return;
                }
                self.stats.punches += 1;
                if self.cookie_ok(from, &cookie, unix_s) {
                    self.prove(from, now_us);
                }
                let fresh = self.cookie(from, unix_s);
                if let Some(srv) = self.servers.get(&token) {
                    let _ = srv.sock.send_to(&Msg::PunchInfo { server, nonce, cookie: fresh }.encode(), from);
                }
                self.send_ctl(&Msg::Punch { token, player: from }, server);
            }
            return;
        }
        if !srv.sessions.contains_key(&from) {
            let ip = canonical(from.ip());
            let total = self.sessions();
            let same_ip = self.servers.values().flat_map(|s| s.sessions.keys()).filter(|a| canonical(a.ip()) == ip).count();
            let (cap, per_ip, rate) = (self.opts.max_sessions, self.opts.sessions_per_ip, self.opts.new_sessions_per_ip_per_min);
            let ok = total < cap
                && same_ip < per_ip
                && self.ip_entry(from.ip(), now_us).is_some_and(|e| {
                    e.new_sessions += 1;
                    e.new_sessions <= rate
                });
            if !ok {
                self.stats.dropped_cap += 1;
                return;
            }
            let proven = self.proven.get(&from).is_some_and(|until| *until >= now_us);
            if let Some(srv) = self.servers.get_mut(&token) {
                srv.sessions.insert(from, Session { last_us: now_us, credit: if proven { CREDIT_START } else { 0 }, proven });
            }
        }
        if let Some(sess) = self.servers.get_mut(&token).and_then(|s| s.sessions.get_mut(&from)) {
            sess.last_us = now_us;
            let (per, max) = if sess.proven { (CREDIT_PER_BYTE, CREDIT_MAX) } else { (UNPROVEN_PER_BYTE, UNPROVEN_MAX) };
            sess.credit = (sess.credit + b.len() as u64 * per).min(max);
        }
        self.stats.to_server += 1;
        self.send_ctl(&Msg::RelayData { token, player: from, payload: b }, server);
    }

    /// `addr` echoed our cookie: its sessions (now and for [`PROOF_US`]) get the full send credit.
    fn prove(&mut self, addr: SocketAddr, now_us: u64) {
        for srv in self.servers.values_mut() {
            if let Some(sess) = srv.sessions.get_mut(&addr) {
                if !sess.proven {
                    sess.proven = true;
                    sess.credit = sess.credit.max(CREDIT_START);
                }
            }
        }
        if self.proven.len() < MAX_TRACKED || self.proven.contains_key(&addr) {
            self.proven.insert(addr, now_us + PROOF_US);
        }
    }

    fn drop_server(&mut self, token: u64, why: &str) {
        if let Some(s) = self.servers.remove(&token) {
            self.by_addr.remove(&s.addr);
            self.log.push(format!("server at {} {why}: port {} closed ({} players dropped)", s.addr, s.port, s.sessions.len()));
        }
    }

    fn expire(&mut self, now_us: u64, unix_s: u64) {
        let lease = u64::from(self.opts.lease_s) * 1_000_000;
        let idle = u64::from(self.opts.session_idle_s) * 1_000_000;
        let gone: Vec<u64> = self.servers.iter().filter(|(_, s)| now_us.saturating_sub(s.last_us) > lease).map(|(t, _)| *t).collect();
        for t in gone {
            self.drop_server(t, "stopped sending keepalives");
        }
        for s in self.servers.values_mut() {
            s.sessions.retain(|_, sess| now_us.saturating_sub(sess.last_us) <= idle);
        }
        self.nonces.retain(|_, until| *until >= unix_s);
        self.proven.retain(|_, until| *until >= now_us);
        if self.per_ip.len() > MAX_TRACKED / 2 {
            let minute = now_us / 60_000_000;
            self.per_ip.retain(|_, e| e.minute == minute);
        }
    }
}
