//! The relay on loopback with a server-side `Link` and raw player sockets: registration, forwarding both ways,
//! punch introductions, the shared secret and the limits.

use std::net::{SocketAddr, UdpSocket};
use std::time::Duration;

use sixm_relay::link::{Link, Note};
use sixm_relay::relay::{Options, Relay};
use sixm_relay::wire::{deny, Msg};

fn opts() -> Options {
    Options { bind: "127.0.0.1:0".parse().unwrap(), ports: None, ..Default::default() }
}

fn sock() -> UdpSocket {
    let s = UdpSocket::bind("127.0.0.1:0").unwrap();
    s.set_read_timeout(Some(Duration::from_millis(5))).unwrap();
    s
}

struct Rig {
    relay: Relay,
    server: UdpSocket,
    link: Link,
    now: u64,
}

impl Rig {
    fn new(o: Options, secret: Option<&[u8]>) -> Self {
        let relay = Relay::bind(o).unwrap();
        let link = Link::new(relay.local_addr().unwrap(), secret.map(<[u8]>::to_vec));
        Self { relay, server: sock(), link, now: 1 }
    }

    /// One round: the link sends, the relay moves, the server reads. Returns game payloads the server got.
    fn step(&mut self) -> Vec<(SocketAddr, Vec<u8>)> {
        self.now += 10_000;
        for (b, to) in self.link.poll(self.now, sixm_relay::unix_now()) {
            self.server.send_to(&b, to).unwrap();
        }
        for _ in 0..3 {
            self.relay.poll(self.now, sixm_relay::unix_now());
            std::thread::sleep(Duration::from_millis(1));
        }
        let mut got = Vec::new();
        let mut buf = [0u8; 2048];
        while let Ok((n, from)) = self.server.recv_from(&mut buf) {
            if from == self.link.relay {
                if let Some((p, payload)) = self.link.handle(&buf[..n], self.now) {
                    self.link.saw_relayed(p, self.now);
                    got.push((p, payload.to_vec()));
                }
                for (b, to) in self.link.answers() {
                    self.server.send_to(&b, to).unwrap();
                }
            }
        }
        got
    }

    fn up(&mut self) -> SocketAddr {
        for _ in 0..50 {
            self.step();
            if let Some(p) = self.link.public_port() {
                return SocketAddr::from(([127, 0, 0, 1], p));
            }
        }
        panic!("never registered: {:?}", self.link.notes);
    }
}

fn recv(s: &UdpSocket) -> Option<(Vec<u8>, SocketAddr)> {
    let mut buf = [0u8; 2048];
    s.recv_from(&mut buf).ok().map(|(n, f)| (buf[..n].to_vec(), f))
}

#[test]
fn players_reach_the_server_and_back_with_their_own_address() {
    let mut rig = Rig::new(opts(), None);
    let public = rig.up();
    assert!(matches!(rig.link.notes[0], Note::Registered { seen, .. } if seen == rig.server.local_addr().unwrap()));
    let player = sock();
    let me = player.local_addr().unwrap();
    player.send_to(b"hello server", public).unwrap();
    let got = rig.step();
    assert_eq!(got, vec![(me, b"hello server".to_vec())], "the server sees the player's real address");
    let wrapped = rig.link.wrap(me, b"welcome").unwrap();
    rig.server.send_to(&wrapped, rig.link.relay).unwrap();
    rig.step();
    let (b, from) = recv(&player).expect("answer through the relay");
    assert_eq!((b.as_slice(), from), (&b"welcome"[..], public));
    assert_eq!((rig.relay.servers(), rig.relay.sessions()), (1, 1));
    // The server can't use the relay to reach someone without a session.
    let stranger = sock();
    let spoof = Msg::ServerData { token: 0, player: stranger.local_addr().unwrap(), payload: b"x" }.encode();
    rig.server.send_to(&spoof, rig.link.relay).unwrap();
    rig.step();
    assert!(recv(&stranger).is_none());
    assert!(rig.relay.stats.dropped_unknown >= 1);
    // Unregister closes the port.
    let bye = rig.link.goodbye().unwrap();
    rig.server.send_to(&bye, rig.link.relay).unwrap();
    rig.step();
    assert_eq!(rig.relay.servers(), 0);
}

#[test]
fn a_punch_request_introduces_both_sides() {
    let mut rig = Rig::new(opts(), None);
    let public = rig.up();
    rig.link.notes.clear();
    let player = sock();
    player.send_to(&Msg::PunchRequest { nonce: [8; 8], cookie: [0; 16] }.encode(), public).unwrap();
    rig.step();
    let (b, _) = recv(&player).unwrap();
    let Some(Msg::PunchInfo { server, nonce, .. }) = Msg::decode(&b) else { panic!() };
    assert_eq!((server, nonce), (rig.server.local_addr().unwrap(), [8; 8]), "the server's address and our nonce");
    assert_eq!(rig.link.notes, vec![Note::Punch(player.local_addr().unwrap())]);
    // The server's punch datagrams go straight to the player.
    rig.step();
    let (b, from) = recv(&player).unwrap();
    assert_eq!((Msg::decode(&b), from), (Some(Msg::PunchHello), rig.server.local_addr().unwrap()));
    assert_eq!(rig.relay.sessions(), 0, "a punch request opens no session");
}

#[test]
fn the_shared_secret_is_required_and_checked() {
    let o = Options { secret: Some(b"letmein".to_vec()), ..opts() };
    let mut wrong = Rig::new(o.clone(), Some(b"nope"));
    for _ in 0..5 {
        wrong.step();
    }
    assert_eq!(wrong.link.public_port(), None);
    assert!(matches!(&wrong.link.notes[..], [Note::Denied { reason: deny::SECRET, .. }]), "{:?}", wrong.link.notes);
    let mut none = Rig::new(o.clone(), None);
    none.step();
    none.step();
    assert!(matches!(&none.link.notes[..], [Note::Denied { reason: deny::SECRET, .. }]));
    let mut right = Rig::new(o, Some(b"letmein"));
    right.up();
}

/// Sends `b` to the relay from `s` and returns the relay's answers.
fn ask(relay: &mut Relay, s: &UdpSocket, b: &[u8]) -> Vec<Vec<u8>> {
    s.send_to(b, relay.local_addr().unwrap()).unwrap();
    std::thread::sleep(Duration::from_millis(5));
    relay.poll(1, sixm_relay::unix_now());
    let mut out = Vec::new();
    while let Some((b, _)) = recv(s) {
        out.push(b);
    }
    out
}

#[test]
fn a_registration_needs_the_cookie_sent_to_its_address() {
    let mut relay = Relay::bind(opts()).unwrap();
    let at = relay.local_addr().unwrap();
    let s = sock();
    let mut link = Link::new(at, None);
    let (reg, _) = link.poll(0, sixm_relay::unix_now()).remove(0);
    // Without the cookie: only a cookie comes back, smaller than the request, and no port is given.
    let a = ask(&mut relay, &s, &reg);
    assert_eq!(a.len(), 1);
    assert!(a[0].len() < reg.len(), "{} >= {}", a[0].len(), reg.len());
    let Some(Msg::Cookie { cookie, .. }) = Msg::decode(&a[0]) else { panic!("{:?}", Msg::decode(&a[0])) };
    assert_eq!(relay.servers(), 0);
    // Someone else's cookie (here: another address's) doesn't work.
    let other = sock();
    link.handle(&a[0], 1);
    let with = link.answers().remove(0).0;
    let a2 = ask(&mut relay, &other, &with);
    assert!(matches!(Msg::decode(&a2[0]), Some(Msg::Cookie { .. })), "a cookie for another address is just asked again");
    assert_eq!(relay.servers(), 0);
    let a3 = ask(&mut relay, &s, &with);
    assert!(matches!(Msg::decode(&a3[0]), Some(Msg::Registered { .. })));
    let _ = cookie;
}

#[test]
fn a_replayed_or_stale_registration_is_refused() {
    let o = Options { secret: Some(b"k".to_vec()), ..opts() };
    let mut relay = Relay::bind(o).unwrap();
    let at = relay.local_addr().unwrap();
    let s = sock();
    let mut link = Link::new(at, Some(b"k".to_vec()));
    let (reg, _) = link.poll(0, sixm_relay::unix_now()).remove(0);
    let c = ask(&mut relay, &s, &reg).remove(0);
    link.handle(&c, 1);
    let with = link.answers().remove(0).0;
    assert!(matches!(Msg::decode(&ask(&mut relay, &s, &with)[0]), Some(Msg::Registered { .. })));
    assert!(matches!(Msg::decode(&ask(&mut relay, &s, &with)[0]), Some(Msg::Denied { reason: deny::STALE, .. })), "replayed");
    // A stale clock is refused too.
    let mut late = Link::new(at, Some(b"k".to_vec()));
    let (reg, _) = late.poll(0, sixm_relay::unix_now() - 3600).remove(0);
    let c = ask(&mut relay, &s, &reg).remove(0);
    late.handle(&c, 1);
    let with = late.answers().remove(0).0;
    assert!(matches!(Msg::decode(&ask(&mut relay, &s, &with)[0]), Some(Msg::Denied { reason: deny::STALE, .. })));
}

#[test]
fn nothing_unverified_gets_a_bigger_answer_than_it_sent() {
    let mut relay = Relay::bind(opts()).unwrap();
    let s = sock();
    // Another version's (short) registration, an unknown keepalive, a cookie-less registration.
    let mut short = Msg::Keepalive { token: 1 }.encode();
    short[4] = 9;
    short[5] = sixm_relay::wire::REGISTER;
    assert!(ask(&mut relay, &s, &short).is_empty(), "too short to answer without amplifying");
    for b in [Msg::Keepalive { token: 5 }.encode(), Link::new(relay.local_addr().unwrap(), None).poll(0, sixm_relay::unix_now()).remove(0).0] {
        for a in ask(&mut relay, &s, &b) {
            assert!(a.len() <= b.len(), "{} bytes for {}", a.len(), b.len());
        }
    }
    // Unknown keepalives get only a few answers a minute.
    let mut answers = 0;
    for _ in 0..40 {
        answers += ask(&mut relay, &s, &Msg::Keepalive { token: 5 }.encode()).len();
    }
    assert!(answers <= sixm_relay::relay::UNKNOWNS_PER_IP_PER_MIN as usize, "{answers}");
}

/// Sends `n` datagrams of 1000 bytes from the server to `to` and counts what arrives.
fn flood(rig: &mut Rig, player: &UdpSocket) -> u64 {
    let to = player.local_addr().unwrap();
    let big = vec![7u8; 1000];
    for _ in 0..100 {
        let w = rig.link.wrap(to, &big).unwrap();
        rig.server.send_to(&w, rig.link.relay).unwrap();
    }
    rig.step();
    rig.step();
    let mut got = 0;
    while let Some((b, _)) = recv(player) {
        // Only the flood counts, not the server's punch datagrams.
        got += u64::from(b.len() == 1000);
    }
    got
}

#[test]
fn an_unproven_address_gets_little_more_than_it_sent() {
    // A datagram with a forged source is just a datagram from an address that never proved itself.
    let mut rig = Rig::new(opts(), None);
    let public = rig.up();
    let player = sock();
    player.send_to(&[1u8; 400], public).unwrap();
    rig.step();
    let got = flood(&mut rig, &player);
    assert_eq!(got, 400 * sixm_relay::relay::UNPROVEN_PER_BYTE / 1000, "{got} kB arrived for 400 bytes sent");
    assert!(rig.relay.stats.dropped_credit > 0);
}

#[test]
fn a_proven_player_gets_the_full_credit() {
    let mut rig = Rig::new(opts(), None);
    let public = rig.up();
    let player = sock();
    player.send_to(&Msg::PunchRequest { nonce: [1; 8], cookie: [0; 16] }.encode(), public).unwrap();
    rig.step();
    let mut cookie = None;
    while let Some((b, _)) = recv(&player) {
        if let Some(Msg::PunchInfo { cookie: c, .. }) = Msg::decode(&b) {
            cookie = Some(c);
        }
    }
    // Echo it: the address is proven, so the session that starts next gets the head start.
    player.send_to(&Msg::PunchRequest { nonce: [1; 8], cookie: cookie.unwrap() }.encode(), public).unwrap();
    rig.step();
    while recv(&player).is_some() {}
    player.send_to(b"x", public).unwrap();
    rig.step();
    let got = flood(&mut rig, &player);
    let allowed = (sixm_relay::relay::CREDIT_START + sixm_relay::relay::CREDIT_PER_BYTE) / 1000;
    assert_eq!(got, allowed, "{got} arrived");
    // A wrong cookie proves nothing.
    let other = sock();
    other.send_to(&Msg::PunchRequest { nonce: [1; 8], cookie: cookie.unwrap() }.encode(), public).unwrap();
    rig.step();
    while recv(&other).is_some() {}
    other.send_to(b"x", public).unwrap();
    rig.step();
    assert_eq!(flood(&mut rig, &other), 0);
}

#[test]
fn another_relay_version_gets_a_refusal_it_can_read() {
    let mut relay = Relay::bind(opts()).unwrap();
    let at = relay.local_addr().unwrap();
    let s = sock();
    let mut reg = Link::new(at, None).poll(0, sixm_relay::unix_now()).remove(0).0;
    reg[4] = 2;
    let _ = &mut relay;
    s.send_to(&reg, at).unwrap();
    std::thread::sleep(Duration::from_millis(5));
    relay.poll(1, sixm_relay::unix_now());
    let mut b = recv(&s).unwrap().0;
    assert_eq!(b[4], 2);
    b[4] = sixm_relay::wire::VERSION;
    assert!(matches!(Msg::decode(&b), Some(Msg::Denied { reason: deny::VERSION, .. })));
}

#[test]
fn session_caps_and_rate_limits_hold() {
    let o = Options { max_sessions: 2, packets_per_ip_per_s: 50, ..opts() };
    let mut rig = Rig::new(o, None);
    let public = rig.up();
    let players: Vec<UdpSocket> = (0..3).map(|_| sock()).collect();
    for p in &players {
        p.send_to(b"hi", public).unwrap();
    }
    let got = rig.step();
    assert_eq!(got.len(), 2, "the third player is over the cap");
    assert_eq!(rig.relay.stats.dropped_cap, 1);
    // A flood from one address is cut to the burst allowance (twice the per-second rate).
    // Sent in parts, so the socket's receive buffer (its size differs between systems) drops none of it.
    let mut through = 0;
    for _ in 0..5 {
        for _ in 0..60 {
            players[0].send_to(b"flood", public).unwrap();
        }
        through += rig.step().len();
    }
    assert!(through <= 110, "{through} got through");
    assert!(rig.relay.stats.dropped_rate >= 150);
}

#[test]
fn a_relay_restart_makes_the_server_register_again_on_the_same_port() {
    let mut rig = Rig::new(opts(), None);
    let public = rig.up();
    let at = rig.link.relay;
    drop(std::mem::replace(&mut rig.relay, Relay::bind(Options { bind: "127.0.0.1:0".parse().unwrap(), ..opts() }).unwrap()));
    // Bring a relay back on the same control address.
    rig.relay = Relay::bind(Options { bind: at, ..opts() }).unwrap();
    rig.now += sixm_relay::link::KEEPALIVE_US;
    for _ in 0..20 {
        rig.step();
    }
    assert_eq!(rig.link.public_port(), Some(public.port()), "the same public port, so join codes still work");
}
