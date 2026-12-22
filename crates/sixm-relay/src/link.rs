//! The game server's side of a relay: registration, keepalives, wrapping and unwrapping players' datagrams, and
//! the punch datagrams that open the server's router towards a player trying a direct path. No I/O: the caller
//! (`revived_net::Socket`) sends what [`Link::poll`] returns and passes in what arrives from the relay.

use std::collections::HashMap;
use std::net::SocketAddr;

use crate::wire::{deny, Msg};

/// Retry a registration this often while the relay doesn't answer.
pub const REGISTER_RETRY_US: u64 = 2_000_000;
/// Wait this long after a refusal before trying again (the operator may fix the secret or clock meanwhile).
pub const DENIED_RETRY_US: u64 = 30_000_000;
/// A keepalive goes out this often; well inside routers' usual 30 s UDP mapping timeout.
pub const KEEPALIVE_US: u64 = 5_000_000;
/// The relay is taken as lost after this long without an answer, and the server registers again.
pub const LOST_AFTER_US: u64 = 20_000_000;
/// A relayed player's route is forgotten after this long without relayed traffic.
pub const ROUTE_IDLE_US: u64 = 60_000_000;
/// When punch datagrams go out after a punch request, from the first.
pub const PUNCH_SCHEDULE_US: [u64; 4] = [0, 200_000, 600_000, 1_500_000];
/// A player punching again within this long isn't noted again.
pub const NOTE_AGAIN_US: u64 = 30_000_000;
/// Players being punched towards at once (more requests than this are ignored until some finish).
pub const MAX_PUNCHES: usize = 64;

/// What the operator should hear about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// Registered (or registered again): players join on the relay's host at `public_port`. `seen` is this server's
    /// address as the relay sees it.
    Registered { public_port: u16, seen: SocketAddr },
    /// The relay refused us ([`crate::wire::deny`]).
    Denied { reason: u8, text: String },
    /// No answer for [`LOST_AFTER_US`]: registering again.
    Lost,
    /// A player asked to try a direct path; punch datagrams are going out to it.
    Punch(SocketAddr),
}

pub struct Link {
    pub relay: SocketAddr,
    secret: Option<Vec<u8>>,
    token: Option<u64>,
    /// The registration waiting for an answer: (nonce, time), resent with the relay's cookie when it comes.
    pending: Option<([u8; 16], u64)>,
    /// The public port last granted; asked for again on re-registration so join codes keep working.
    public_port: u16,
    last_heard_us: u64,
    next_register_us: u64,
    next_keepalive_us: u64,
    routes: HashMap<SocketAddr, u64>,
    punches: Vec<(SocketAddr, usize, u64)>,
    answers: Vec<(Vec<u8>, SocketAddr)>,
    /// When each player was last noted as punching, so one join attempt (several requests) is one log line.
    noted: HashMap<SocketAddr, u64>,
    pub notes: Vec<Note>,
}

impl Link {
    pub fn new(relay: SocketAddr, secret: Option<Vec<u8>>) -> Self {
        Self {
            relay,
            secret,
            token: None,
            pending: None,
            public_port: 0,
            last_heard_us: 0,
            next_register_us: 0,
            next_keepalive_us: 0,
            routes: HashMap::new(),
            punches: Vec::new(),
            answers: Vec::new(),
            noted: HashMap::new(),
            notes: Vec::new(),
        }
    }

    /// The relay port players join on, while registered.
    pub fn public_port(&self) -> Option<u16> {
        self.token.map(|_| self.public_port)
    }

    /// Players currently reaching us through the relay.
    pub fn relayed(&self) -> usize {
        self.routes.len()
    }

    /// Datagrams to send now, each with where it goes.
    pub fn poll(&mut self, now_us: u64, unix_s: u64) -> Vec<(Vec<u8>, SocketAddr)> {
        let mut out = Vec::new();
        if self.token.is_some() && now_us.saturating_sub(self.last_heard_us) > LOST_AFTER_US {
            self.token = None;
            self.notes.push(Note::Lost);
            self.next_register_us = now_us;
        }
        match self.token {
            None if now_us >= self.next_register_us => {
                self.next_register_us = now_us + REGISTER_RETRY_US;
                let nonce = crate::random::<16>().unwrap_or_else(|_| {
                    let mut n = [0u8; 16];
                    n[..8].copy_from_slice(&now_us.to_be_bytes());
                    n[8..].copy_from_slice(&unix_s.to_be_bytes());
                    n
                });
                self.pending = Some((nonce, unix_s));
                out.push((self.register(nonce, unix_s, [0; 16]), self.relay));
            }
            Some(token) if now_us >= self.next_keepalive_us => {
                self.next_keepalive_us = now_us + KEEPALIVE_US;
                out.push((Msg::Keepalive { token }.encode(), self.relay));
            }
            _ => {}
        }
        let hello = Msg::PunchHello.encode();
        for (to, sent, next) in &mut self.punches {
            if now_us >= *next {
                out.push((hello.clone(), *to));
                *sent += 1;
                if let Some(at) = PUNCH_SCHEDULE_US.get(*sent) {
                    *next += at - PUNCH_SCHEDULE_US[*sent - 1];
                }
            }
        }
        self.punches.retain(|(_, sent, _)| *sent < PUNCH_SCHEDULE_US.len());
        self.routes.retain(|_, last| now_us.saturating_sub(*last) <= ROUTE_IDLE_US);
        self.noted.retain(|_, t| now_us.saturating_sub(*t) <= NOTE_AGAIN_US);
        out
    }

    fn register(&self, nonce: [u8; 16], time: u64, cookie: [u8; 16]) -> Vec<u8> {
        let mac = crate::register_mac(self.secret.as_deref(), &nonce, time, self.public_port);
        Msg::Register { nonce, time, want_port: self.public_port, cookie, mac }.encode()
    }

    /// Datagrams to send at once in answer to what [`Link::handle`] just took in (the registration with its cookie).
    pub fn answers(&mut self) -> Vec<(Vec<u8>, SocketAddr)> {
        std::mem::take(&mut self.answers)
    }

    /// A datagram that came from the relay's address. Game data for us comes back as (player, payload); control
    /// messages are taken in and give `None`.
    pub fn handle<'a>(&mut self, b: &'a [u8], now_us: u64) -> Option<(SocketAddr, &'a [u8])> {
        match Msg::decode(b) {
            Some(Msg::Cookie { nonce, cookie }) => {
                if let Some((n, time)) = self.pending.filter(|(n, _)| *n == nonce) {
                    let b = self.register(n, time, cookie);
                    self.answers.push((b, self.relay));
                }
                None
            }
            Some(Msg::Registered { token, public_port, seen, .. }) if self.pending.is_some() => {
                self.pending = None;
                self.token = Some(token);
                self.public_port = public_port;
                self.last_heard_us = now_us;
                self.next_keepalive_us = now_us + KEEPALIVE_US;
                self.notes.push(Note::Registered { public_port, seen });
                None
            }
            // Unknown: the relay forgot us (restart or lease); register again at once. Routes stay, so answers to
            // relayed players are held back meanwhile rather than sent where they can't arrive.
            Some(Msg::Denied { reason: deny::UNKNOWN, about, .. }) if Some(about) == self.token => {
                self.token = None;
                self.next_register_us = now_us;
                None
            }
            // A refusal of our pending registration: back off.
            Some(Msg::Denied { reason, about, text })
                if reason != deny::UNKNOWN && self.pending.is_some_and(|(n, _)| n[..8] == about.to_be_bytes()) =>
            {
                self.pending = None;
                self.token = None;
                self.routes.clear();
                self.next_register_us = now_us + DENIED_RETRY_US;
                self.notes.push(Note::Denied { reason, text });
                None
            }
            Some(Msg::Alive { token }) if Some(token) == self.token => {
                self.last_heard_us = now_us;
                None
            }
            Some(Msg::RelayData { token, player, payload }) if Some(token) == self.token => {
                self.last_heard_us = now_us;
                Some((player, payload))
            }
            Some(Msg::Punch { token, player }) if Some(token) == self.token => {
                self.last_heard_us = now_us;
                if self.punches.len() < MAX_PUNCHES && !self.punches.iter().any(|p| p.0 == player) {
                    self.punches.push((player, 0, now_us));
                    if self.noted.get(&player).is_none_or(|t| now_us.saturating_sub(*t) > NOTE_AGAIN_US) {
                        self.notes.push(Note::Punch(player));
                    }
                    self.noted.insert(player, now_us);
                }
                None
            }
            _ => None,
        }
    }

    /// A valid game packet came from `player` through the relay: answers to it go back that way.
    pub fn saw_relayed(&mut self, player: SocketAddr, now_us: u64) {
        self.routes.insert(player, now_us);
    }

    /// A valid game packet came straight from `from`: that player uses the direct path now.
    pub fn saw_direct(&mut self, from: SocketAddr) {
        self.routes.remove(&from);
    }

    /// True if `to` reached us through the relay, even while re-registering (its answers wait for the relay then).
    pub fn is_routed(&self, to: SocketAddr) -> bool {
        self.routes.contains_key(&to)
    }

    /// `payload` for `to`, wrapped for the relay, if `to` reaches us through it.
    pub fn wrap(&self, to: SocketAddr, payload: &[u8]) -> Option<Vec<u8>> {
        let token = self.token?;
        self.routes.contains_key(&to).then(|| Msg::ServerData { token, player: to, payload }.encode())
    }

    /// The datagram that tells the relay we're leaving (on quit), if registered.
    pub fn goodbye(&mut self) -> Option<Vec<u8>> {
        let token = self.token.take()?;
        Some(Msg::Unregister { token }.encode())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relay() -> SocketAddr {
        "25.1.2.3:7800".parse().unwrap()
    }

    fn registered(l: &mut Link, now: u64) -> u64 {
        for (b, _) in l.poll(now, 1000) {
            let Some(Msg::Register { want_port, .. }) = Msg::decode(&b) else { panic!() };
            assert_eq!(want_port, l.public_port);
        }
        let b = Msg::Registered { token: 77, public_port: 7801, seen: "25.9.9.9:7777".parse().unwrap(), lease_s: 30 }.encode();
        assert_eq!(l.handle(&b, now), None);
        77
    }

    #[test]
    fn registers_keeps_alive_and_registers_again_when_lost() {
        let mut l = Link::new(relay(), Some(b"s".to_vec()));
        assert_eq!(l.public_port(), None);
        let out = l.poll(0, 1000);
        let Some(Msg::Register { nonce, time, want_port, mac, .. }) = Msg::decode(&out[0].0) else { panic!() };
        assert_eq!(mac, crate::register_mac(Some(b"s"), &nonce, time, want_port));
        assert!(l.poll(1_000_000, 1001).is_empty(), "retries wait");
        assert_eq!(l.poll(REGISTER_RETRY_US, 1002).len(), 1, "then retry");
        registered(&mut l, 3_000_000);
        assert_eq!(l.public_port(), Some(7801));
        assert_eq!(l.notes.drain(..).next(), Some(Note::Registered { public_port: 7801, seen: "25.9.9.9:7777".parse().unwrap() }));
        assert!(l.poll(4_000_000, 1004).is_empty());
        let ka = l.poll(3_000_000 + KEEPALIVE_US, 1008);
        assert_eq!(Msg::decode(&ka[0].0), Some(Msg::Keepalive { token: 77 }));
        // Silence: lost, and a new registration asks for the same port.
        let out = l.poll(3_000_000 + LOST_AFTER_US + 1, 1030);
        assert_eq!(l.notes, vec![Note::Lost]);
        let Some(Msg::Register { want_port, .. }) = Msg::decode(&out[0].0) else { panic!("{out:?}") };
        assert_eq!(want_port, 7801);
    }

    #[test]
    fn relayed_players_are_routed_until_they_come_direct() {
        let mut l = Link::new(relay(), None);
        let token = registered(&mut l, 0);
        let p: SocketAddr = "25.4.4.4:5000".parse().unwrap();
        assert_eq!(l.wrap(p, b"x"), None);
        let data = Msg::RelayData { token, player: p, payload: b"hello" }.encode();
        assert_eq!(l.handle(&data, 10), Some((p, &b"hello"[..])));
        assert_eq!(l.wrap(p, b"x"), None, "routed only once the payload proved to be a game packet");
        l.saw_relayed(p, 10);
        // A wrong token is ignored.
        assert_eq!(l.handle(&Msg::RelayData { token: 1, player: p, payload: b"x" }.encode(), 10), None);
        let w = l.wrap(p, b"answer").unwrap();
        assert_eq!(Msg::decode(&w), Some(Msg::ServerData { token, player: p, payload: b"answer" }));
        assert_eq!(l.relayed(), 1);
        l.saw_direct(p);
        assert_eq!(l.wrap(p, b"answer"), None);
        // Idle routes go (the relay keeps answering keepalives meanwhile).
        l.handle(&data, 20);
        l.saw_relayed(p, 20);
        l.handle(&Msg::Alive { token }.encode(), ROUTE_IDLE_US);
        l.poll(20 + ROUTE_IDLE_US + 1, 0);
        assert_eq!(l.relayed(), 0);
        assert_eq!(Msg::decode(&l.goodbye().unwrap()), Some(Msg::Unregister { token }));
        assert_eq!(l.goodbye(), None);
    }

    #[test]
    fn punches_follow_the_schedule_once_per_player() {
        let mut l = Link::new(relay(), None);
        let token = registered(&mut l, 0);
        l.notes.clear();
        let p: SocketAddr = "25.4.4.4:5000".parse().unwrap();
        let punch = Msg::Punch { token, player: p }.encode();
        l.handle(&punch, 1_000_000);
        l.handle(&punch, 1_000_001);
        assert_eq!(l.notes, vec![Note::Punch(p)]);
        let mut sent = Vec::new();
        for t in (1_000_000..4_000_000).step_by(50_000) {
            for (b, to) in l.poll(t, 0) {
                if Msg::decode(&b) == Some(Msg::PunchHello) {
                    assert_eq!(to, p);
                    sent.push(t - 1_000_000);
                }
            }
        }
        assert_eq!(sent, PUNCH_SCHEDULE_US.to_vec());
    }

    #[test]
    fn a_refusal_backs_off_but_a_forgotten_registration_retries_at_once() {
        let mut l = Link::new(relay(), None);
        let token = registered(&mut l, 0);
        l.notes.clear();
        let p: SocketAddr = "25.4.4.4:5000".parse().unwrap();
        l.saw_relayed(p, 0);
        // A refusal that names neither our token nor our registration is someone else's (or forged): ignored.
        l.handle(&Msg::Denied { reason: deny::UNKNOWN, about: 1, text: String::new() }.encode(), 50);
        assert_eq!(l.public_port(), Some(7801));
        l.handle(&Msg::Denied { reason: deny::UNKNOWN, about: token, text: String::new() }.encode(), 100);
        assert!(l.notes.is_empty());
        assert!(l.is_routed(p), "routes wait for the new registration");
        assert_eq!(l.wrap(p, b"x"), None);
        let out = l.poll(100, 0);
        let Some(Msg::Register { nonce, cookie, .. }) = Msg::decode(&out[0].0) else { panic!() };
        assert_eq!(cookie, [0; 16]);
        // The relay's cookie: the same registration goes back with it.
        l.handle(&Msg::Cookie { nonce: [9; 16], cookie: [1; 16] }.encode(), 110);
        assert!(l.answers().is_empty(), "a cookie for another registration");
        l.handle(&Msg::Cookie { nonce, cookie: [1; 16] }.encode(), 110);
        let again = l.answers();
        let Some(Msg::Register { nonce: n2, cookie: c2, .. }) = Msg::decode(&again[0].0) else { panic!() };
        assert_eq!((n2, c2), (nonce, [1; 16]));
        let about = u64::from_be_bytes(nonce[..8].try_into().unwrap());
        l.handle(&Msg::Denied { reason: deny::SECRET, about, text: "wrong".into() }.encode(), 200);
        assert_eq!(l.notes, vec![Note::Denied { reason: deny::SECRET, text: "wrong".into() }]);
        assert!(l.poll(300 + REGISTER_RETRY_US, 0).is_empty());
        assert_eq!(l.poll(200 + DENIED_RETRY_US, 0).len(), 1);
    }
}
