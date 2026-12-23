//! SixM: which address a client sends to when its server may be behind a router (docs/sixm/hosting.md).
//!
//! With no relay, everything goes to the server's address as before. With a relay (a join code or invitation that
//! names one), the client first asks the relay to introduce it: the relay answers with the server's public address
//! and tells the server to send punch datagrams to the client, which opens the server's router towards it. The
//! client tries that direct path for [`DIRECT_TRY_US`]; if the server hasn't answered by then, it joins through the
//! relay instead, but only if the relay answered: a relay address that never did (a wrong or hostile listing) is
//! never sent game traffic. Once a path is chosen it stays for the session.
//!
//! No I/O and no clock: the caller sends what [`Route::extra`] returns, passes in relay datagrams
//! (`Socket::relay_msgs`), and sends the session's packets to [`Route::target`].

use std::net::SocketAddr;

use sixm_relay::wire::Msg;

/// How long the direct path gets before the client falls back to the relay.
pub const DIRECT_TRY_US: u64 = 3_000_000;
/// Punch requests are resent this often while trying the direct path.
pub const PUNCH_REQUEST_EVERY_US: u64 = 500_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Path {
    /// Trying the direct path (only with a relay).
    Trying,
    Direct,
    Relayed,
}

#[derive(Clone, Debug)]
pub struct Route {
    /// The server's address as given (the join code's address, or what the player typed).
    given: SocketAddr,
    /// The server's public address as the relay sees it, once the relay said.
    learned: Option<SocketAddr>,
    relay: Option<SocketAddr>,
    path: Path,
    started_us: Option<u64>,
    last_request_us: Option<u64>,
    /// Ours, echoed in the relay's answer, so only an answer to our request counts.
    nonce: [u8; 8],
    /// The relay's cookie for our address; sending it back proves the address, which lifts the relay's cap on what it
    /// passes us. Sent in up to [`PROOFS`] requests.
    cookie: Option<[u8; 16]>,
    proofs: u8,
}

/// Requests carrying the cookie (in case one is lost).
pub const PROOFS: u8 = 3;

impl Route {
    pub fn new(server: SocketAddr, relay: Option<SocketAddr>) -> Self {
        let relay = relay.filter(|r| *r != server);
        let nonce = sixm_relay::random::<8>().unwrap_or([0x5a; 8]);
        Self {
            given: server,
            learned: None,
            relay,
            path: if relay.is_some() { Path::Trying } else { Path::Direct },
            started_us: None,
            last_request_us: None,
            nonce,
            cookie: None,
            proofs: 0,
        }
    }

    pub fn path(&self) -> Path {
        self.path
    }

    pub fn relay(&self) -> Option<SocketAddr> {
        self.relay
    }

    fn direct(&self) -> SocketAddr {
        self.learned.unwrap_or(self.given)
    }

    /// Where the session's packets go now.
    pub fn target(&mut self, now_us: u64) -> SocketAddr {
        let started = *self.started_us.get_or_insert(now_us);
        if self.path == Path::Trying && now_us.saturating_sub(started) >= DIRECT_TRY_US {
            self.path = if self.learned.is_some() { Path::Relayed } else { Path::Direct };
        }
        match (self.path, self.relay) {
            (Path::Relayed, Some(r)) => r,
            _ => self.direct(),
        }
    }

    /// Punch requests to send now, with where they go: every [`PUNCH_REQUEST_EVERY_US`] while trying the direct
    /// path, and on the relay path until the cookie went back [`PROOFS`] times.
    pub fn extra(&mut self, now_us: u64) -> Vec<(Vec<u8>, SocketAddr)> {
        let Some(relay) = self.relay else { return Vec::new() };
        let wanted = match self.path {
            Path::Trying => true,
            Path::Relayed => self.cookie.is_some() && self.proofs < PROOFS,
            Path::Direct => false,
        };
        if !wanted || self.last_request_us.is_some_and(|t| now_us.saturating_sub(t) < PUNCH_REQUEST_EVERY_US) {
            return Vec::new();
        }
        self.started_us.get_or_insert(now_us);
        self.last_request_us = Some(now_us);
        if self.cookie.is_some() {
            self.proofs += 1;
        }
        vec![(Msg::PunchRequest { nonce: self.nonce, cookie: self.cookie.unwrap_or([0; 16]) }.encode(), relay)]
    }

    /// A relay datagram arrived (from `Socket::relay_msgs`).
    pub fn relay_datagram(&mut self, b: &[u8], from: SocketAddr) {
        if Some(from) != self.relay || self.path == Path::Direct {
            return;
        }
        if let Some(Msg::PunchInfo { server, nonce, cookie }) = Msg::decode(b) {
            if nonce != self.nonce {
                return;
            }
            if self.cookie != Some(cookie) {
                self.cookie = Some(cookie);
                self.proofs = 0;
            }
            // Only take an address of the same family: a v4 client socket can't send to a v6 server.
            if self.path == Path::Trying && server.is_ipv4() == self.given.is_ipv4() {
                self.learned = Some(server);
            }
        }
    }

    /// The server's key answer came from `from` first, and the encrypted channel belongs to that path: it is the session's,
    /// also when the direct answer was only late and the relay is being tried by now.
    pub fn answered(&mut self, from: SocketAddr) {
        if Some(from) == self.relay {
            self.path = Path::Relayed;
        } else if from == self.given || Some(from) == self.learned {
            (self.path, self.learned) = (Path::Direct, Some(from));
        }
    }

    /// A game packet arrived from `from`. True if it is from the server (on either path); the first one on the
    /// direct path settles it.
    pub fn heard(&mut self, from: SocketAddr) -> bool {
        if self.path == Path::Trying && (from == self.direct() || from == self.given) {
            self.path = Path::Direct;
            return true;
        }
        match self.path {
            Path::Relayed => Some(from) == self.relay,
            _ => from == self.direct() || from == self.given,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(s: &str) -> SocketAddr {
        s.parse().unwrap()
    }

    /// The relay's answer to `r`'s request.
    fn info(r: &Route, server: &str) -> Vec<u8> {
        Msg::PunchInfo { server: a(server), nonce: r.nonce, cookie: [4; 16] }.encode()
    }

    #[test]
    fn without_a_relay_nothing_changes() {
        let mut r = Route::new(a("25.1.2.3:7777"), None);
        assert_eq!(r.target(0), a("25.1.2.3:7777"));
        assert!(r.extra(0).is_empty());
        assert!(r.heard(a("25.1.2.3:7777")));
        assert!(!r.heard(a("25.9.9.9:7777")));
        assert_eq!(r.path(), Path::Direct);
    }

    #[test]
    fn the_direct_path_wins_when_the_server_answers_in_time() {
        let mut r = Route::new(a("25.1.2.3:7777"), Some(a("25.5.5.5:7801")));
        let req = r.extra(0);
        assert_eq!(req, vec![(Msg::PunchRequest { nonce: r.nonce, cookie: [0; 16] }.encode(), a("25.5.5.5:7801"))]);
        assert!(r.extra(100_000).is_empty());
        assert_eq!(r.extra(PUNCH_REQUEST_EVERY_US).len(), 1);
        // The relay says the server's router maps its port to 40000.
        // An answer to someone else's request is ignored.
        r.relay_datagram(&Msg::PunchInfo { server: a("25.6.6.6:1"), nonce: [0; 8], cookie: [1; 16] }.encode(), a("25.5.5.5:7801"));
        assert_eq!(r.learned, None);
        r.relay_datagram(&info(&r, "25.1.2.3:40000"), a("25.5.5.5:7801"));
        assert_eq!(r.target(600_000), a("25.1.2.3:40000"));
        assert!(r.heard(a("25.1.2.3:40000")));
        assert_eq!(r.path(), Path::Direct);
        assert_eq!(r.target(DIRECT_TRY_US * 2), a("25.1.2.3:40000"), "settled");
        assert!(r.extra(DIRECT_TRY_US * 2).is_empty());
        assert!(!r.heard(a("25.5.5.5:7801")));
    }

    #[test]
    fn the_path_that_answered_first_is_the_sessions() {
        let (given, learned, relay) = (a("25.1.2.3:7777"), a("25.1.2.3:40000"), a("25.5.5.5:7801"));
        for (from, path) in [(given, Path::Direct), (learned, Path::Direct), (relay, Path::Relayed)] {
            let mut r = Route::new(given, Some(relay));
            r.extra(0);
            r.relay_datagram(&info(&r, "25.1.2.3:40000"), relay);
            // The direct answer comes when the relay is already being tried.
            assert_eq!(r.target(DIRECT_TRY_US), relay);
            r.answered(a("25.9.9.9:1"));
            assert_eq!(r.path(), Path::Relayed, "from somewhere else");
            r.answered(from);
            assert_eq!((r.path(), r.target(DIRECT_TRY_US * 2)), (path, from));
            assert!(r.heard(from));
        }
    }

    #[test]
    fn silence_on_the_direct_path_falls_back_to_the_relay() {
        let mut r = Route::new(a("25.1.2.3:7777"), Some(a("25.5.5.5:7801")));
        r.extra(0);
        r.relay_datagram(&info(&r, "25.1.2.3:7777"), a("25.5.5.5:7801"));
        assert_eq!(r.target(DIRECT_TRY_US - 1), a("25.1.2.3:7777"));
        assert_eq!(r.target(DIRECT_TRY_US), a("25.5.5.5:7801"));
        assert_eq!(r.path(), Path::Relayed);
        assert!(r.heard(a("25.5.5.5:7801")));
        assert!(!r.heard(a("25.1.2.3:7777")), "a late direct answer doesn't switch paths mid-join");
        // Punch info from elsewhere, or late, is ignored.
        r.relay_datagram(&info(&r, "25.6.6.6:1"), a("25.5.5.5:7801"));
        assert_eq!(r.target(DIRECT_TRY_US + 1), a("25.5.5.5:7801"));
        // On the relay path the cookie goes back a few times, proving our address.
        let proofs: Vec<_> = (0..10).flat_map(|i| r.extra(DIRECT_TRY_US + i * PUNCH_REQUEST_EVERY_US)).collect();
        assert_eq!(proofs.len(), PROOFS as usize);
        assert_eq!(Msg::decode(&proofs[0].0), Some(Msg::PunchRequest { nonce: r.nonce, cookie: [4; 16] }));
        let mut r = Route::new(a("25.1.2.3:7777"), Some(a("25.5.5.5:7801")));
        r.relay_datagram(&info(&r, "25.6.6.6:1"), a("25.7.7.7:7801"));
        r.relay_datagram(&info(&r, "[2001:db8::1]:1"), a("25.5.5.5:7801"));
        assert_eq!(r.target(0), a("25.1.2.3:7777"));
    }

    #[test]
    fn a_relay_that_never_answers_gets_no_game_traffic() {
        let mut r = Route::new(a("25.1.2.3:7777"), Some(a("25.5.5.5:7801")));
        r.extra(0);
        assert_eq!(r.target(DIRECT_TRY_US * 2), a("25.1.2.3:7777"));
        assert_eq!(r.path(), Path::Direct);
    }

    #[test]
    fn a_relay_that_is_the_server_address_is_just_direct() {
        let mut r = Route::new(a("25.5.5.5:7801"), Some(a("25.5.5.5:7801")));
        assert_eq!(r.path(), Path::Direct);
        assert!(r.extra(0).is_empty());
    }
}
