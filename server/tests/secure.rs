//! SixM (protocol 27): the server proves its key, and nobody in between can use what passes through them
//! (docs/protocol.md "Encrypted channel", docs/sixm/server-identity.md). Real sockets on loopback, one thread.

use std::net::{SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::time::Instant;

use revived_net::known::Trust;
use revived_net::proto::{Event, Message, Packet, PlayerState, RefuseReason, PROTO};
use revived_net::secure::Dialed;
use revived_net::{raw, ClientConfig, ClientLink, CloseReason, Identity, LinkEvent, LinkState, Socket};
use revived_server::{Config, Server, TICK_US};

const V: [u16; 3] = [0, 0, 1];

fn key(seed: u8) -> [u8; 32] {
    Identity::from_seed([seed; 32]).server_key()
}

/// A server on a real socket.
struct Host {
    sock: Socket,
    server: Server,
    next_tick: u64,
}

impl Host {
    fn new(seed: u8, config: Config) -> Self {
        let mut sock = Socket::bind("127.0.0.1:0").unwrap();
        sock.serve(Identity::from_seed([seed; 32]), "");
        Self { sock, server: Server::new(config, V), next_tick: 0 }
    }

    fn addr(&self) -> SocketAddr {
        self.sock.local_addr().unwrap()
    }

    fn step(&mut self, now: u64) {
        while let Ok(Some((p, from))) = self.sock.recv() {
            for (q, to) in self.server.handle(p, from, now) {
                self.sock.send(&q, to).unwrap();
            }
        }
        for m in std::mem::take(&mut self.sock.mismatched) {
            let bytes = self.server.refuse_mismatched(m.from, m.proto, m.version).unwrap();
            self.sock.send_raw(&bytes, m.from).unwrap();
        }
        if now >= self.next_tick {
            self.next_tick = now + TICK_US;
            self.sock.keep(&self.server.channels());
            for (q, to) in self.server.tick(now) {
                self.sock.send(&q, to).unwrap();
            }
        }
    }
}

/// A player, as the client's net thread drives one.
struct Player {
    sock: Socket,
    link: ClientLink,
    to: SocketAddr,
    events: Vec<LinkEvent>,
    dialed: Option<Dialed>,
}

impl Player {
    fn new(name: &str, password: &str, to: SocketAddr, expected: Option<[u8; 32]>) -> Self {
        let mut sock = Socket::bind("127.0.0.1:0").unwrap();
        sock.dial(expected, V).unwrap();
        let cfg = ClientConfig { name: name.into(), password: password.into(), version: V, game_host: Default::default(), exe_sha256: [7; 32], identity: Identity::for_bot(name) };
        Self { sock, link: ClientLink::new(cfg), to, events: Vec::new(), dialed: None }
    }

    fn step(&mut self, now: u64) {
        if let Some(d) = self.sock.dial_poll(self.to) {
            self.dialed = Some(d);
        }
        if self.sock.dialed() {
            let (mut out, ev) = self.link.poll(now);
            out.extend(self.link.send_state(PlayerState::default(), now));
            self.events.extend(ev);
            out.iter().for_each(|p| {
                self.sock.send(p, self.to).unwrap();
            });
        }
        while let Ok(Some((p, _))) = self.sock.recv() {
            let (out, ev) = self.link.receive(p, now);
            self.events.extend(ev);
            out.iter().for_each(|p| {
                self.sock.send(p, self.to).unwrap();
            });
        }
    }

    fn joined(&self) -> bool {
        matches!(self.link.state(), LinkState::Joined { .. })
    }

    fn refused(&self) -> Option<RefuseReason> {
        match self.link.state() {
            LinkState::Refused { reason, .. } => Some(*reason),
            _ => None,
        }
    }
}

/// Runs `step` every millisecond until it says so, or for `limit_s`. Whether it did.
fn until(start: Instant, limit_s: f64, mut step: impl FnMut(u64) -> bool) -> bool {
    let end = start.elapsed().as_secs_f64() + limit_s;
    while start.elapsed().as_secs_f64() < end {
        if step(start.elapsed().as_micros() as u64) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    false
}

/// Someone between a player and a server who passes datagrams on, and keeps them. `lose`: one in this many is dropped.
struct Middle {
    to_player: UdpSocket,
    to_server: UdpSocket,
    server: SocketAddr,
    player: Option<SocketAddr>,
    up: Vec<Vec<u8>>,
    down: Vec<Vec<u8>>,
    lose: u64,
    rng: u64,
}

impl Middle {
    fn new(server: SocketAddr, lose: u64) -> Self {
        let bind = || {
            let s = UdpSocket::bind("127.0.0.1:0").unwrap();
            s.set_nonblocking(true).unwrap();
            s
        };
        Self { to_player: bind(), to_server: bind(), server, player: None, up: vec![], down: vec![], lose, rng: 0x9E37_79B9_7F4A_7C15 }
    }

    fn addr(&self) -> SocketAddr {
        self.to_player.local_addr().unwrap()
    }

    fn lost(&mut self) -> bool {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        self.lose > 0 && self.rng % self.lose == 0
    }

    fn step(&mut self) {
        let mut b = [0; 2048];
        while let Ok((n, from)) = self.to_player.recv_from(&mut b) {
            self.player = Some(from);
            self.up.push(b[..n].to_vec());
            if !self.lost() {
                self.to_server.send_to(&b[..n], self.server).unwrap();
            }
        }
        while let Ok((n, _)) = self.to_server.recv_from(&mut b) {
            self.down.push(b[..n].to_vec());
            if let (Some(p), false) = (self.player, self.lost()) {
                self.to_player.send_to(&b[..n], p).unwrap();
            }
        }
    }
}

fn holds(datagrams: &[Vec<u8>], what: &[u8]) -> bool {
    datagrams.iter().any(|d| d.windows(what.len()).any(|w| w == what))
}

/// A server that opens the player's channel itself and joins another one with what the player sends it.
#[test]
fn a_server_cannot_pass_a_players_proof_or_password_on() {
    for password in ["", "secret"] {
        let start = Instant::now();
        let mut real = Host::new(1, Config { password: password.into(), identity_scope: Some([9; 32]), ..Config::default() });
        // The impostor: one socket players join, one joining the real server.
        let mut front = Socket::bind("127.0.0.1:0").unwrap();
        front.serve(Identity::from_seed([2; 32]), "");
        let mut back = Socket::bind("127.0.0.1:0").unwrap();
        back.dial(Some(key(1)), V).unwrap();
        let mut victim = Player::new("alice", password, front.local_addr().unwrap(), None);
        let (mut player, mut passed, mut answer) = (None, 0, None);
        until(start, 5.0, |now| {
            real.step(now);
            victim.step(now);
            let _ = back.dial_poll(real.addr());
            while let Ok(Some((p, from))) = front.recv() {
                player = Some((from, p.header.channel));
                passed += matches!(p.msg, Message::AuthProof { .. }) as u32;
                if back.dialed() {
                    back.send(&p, real.addr()).unwrap();
                }
            }
            while let Ok(Some((mut p, _))) = back.recv() {
                if let Message::Refuse { reason, .. } = p.msg {
                    answer = Some(reason);
                }
                if let Some((to, channel)) = player {
                    p.header.channel = channel;
                    front.send(&p, to).unwrap();
                }
            }
            answer.is_some()
        });
        // With a password it doesn't even get that far: the hash is good only between it and the player.
        let (reason, proofs) = if password.is_empty() { (RefuseReason::Identity, 1) } else { (RefuseReason::Password, 0) };
        assert_eq!((answer, passed.min(1), real.server.player_count()), (Some(reason), proofs, 0));
    }
}

/// Someone who only passes datagrams on is a router: the player plays, and they can't read, forge or take over.
#[test]
fn passing_a_session_on_gives_nothing_to_read_replay_or_take_over() {
    let start = Instant::now();
    let mut host = Host::new(1, Config { password: "secret".into(), ..Config::default() });
    let mut m = Middle::new(host.addr(), 0);
    let mut p = Player::new("alice-of-vice", "secret", m.addr(), Some(key(1)));
    assert!(until(start, 5.0, |now| {
        host.step(now);
        m.step();
        p.step(now);
        p.joined()
    }));
    p.link.send_event(Event::Chat { id: 0, text: "meet me at the pier".into() });
    until(start, 0.4, |now| {
        host.step(now);
        m.step();
        p.step(now);
        false
    });
    assert!(host.server.log.iter().any(|l| matches!(l, revived_server::LogLine::Chat { text, .. } if text == "meet me at the pier")));
    for clear in [&b"alice-of-vice"[..], b"meet me at the pier", &Identity::for_bot("alice-of-vice").public_key(&host.server.identity_scope())] {
        assert!(!holds(&m.up, clear) && !holds(&m.down, clear));
    }
    // Now they cut the player off and speak to the server from the address it knows.
    until(start, 0.1, |now| {
        host.step(now); // what was still on its way
        false
    });
    let rejected = host.sock.rejected;
    for d in m.up.iter().filter(|d| d.starts_with(b"SXS1")) {
        m.to_server.send_to(d, host.addr()).unwrap(); // everything the player ever said
        let mut bent = d.clone();
        *bent.last_mut().unwrap() ^= 1;
        m.to_server.send_to(&bent, host.addr()).unwrap();
    }
    for msg in [Message::Bye { reason: 0 }, Message::Ping { t0: 1 }, Message::Hello { name: "alice-of-vice".into(), password_hash: [0; 32], version: V, exe_sha256: [7; 32] }] {
        m.to_server.send_to(&raw(msg).encode().unwrap(), host.addr()).unwrap();
    }
    let before = host.server.states().iter().map(|s| s.2).max();
    until(start, 0.3, |now| {
        host.step(now);
        false
    });
    assert!(host.sock.rejected >= rejected + 6);
    assert_eq!(host.server.states().iter().map(|s| s.2).max(), before, "nothing they sent was taken for the player's");
    // A channel of their own from that address doesn't speak for the player either.
    let request = |b: &mut [u8]| -> usize {
        let offer = revived_net::secure::Offer::new().unwrap();
        m.to_server.send_to(&offer.request().encode().unwrap(), host.addr()).unwrap();
        while m.to_server.recv_from(&mut [0; 2048]).is_ok() {}
        until(start, 1.0, |now| {
            host.step(now);
            matches!(m.to_server.recv_from(b), Ok((n, _)) if Packet::decode(&b[..n]).is_ok())
        });
        let (_, theirs, _) = (0..b.len()).find_map(|n| Packet::decode(&b[..n]).ok()).and_then(|a| offer.accept(&a)).unwrap();
        for msg in [Message::Bye { reason: 0 }, Message::Ping { t0: 1 }] {
            m.to_server.send_to(&theirs.seal(&raw(msg), false).unwrap(), host.addr()).unwrap();
        }
        until(start, 0.1, |now| {
            host.step(now);
            false
        });
        host.server.player_count()
    };
    assert_eq!({ request }(&mut [0; 2048]), 1);
    // And the player goes on where they were.
    p.link.send_event(Event::Chat { id: 0, text: "still here".into() });
    assert!(until(start, 3.0, |now| {
        host.step(now);
        m.step();
        p.step(now);
        host.server.log.iter().any(|l| matches!(l, revived_server::LogLine::Chat { text, .. } if text == "still here"))
    }));
}

/// First join, reconnect, another key, the player's yes: through the file the launcher and the game share.
#[test]
fn a_changed_key_stops_the_join_until_the_player_accepts_it() {
    let dir = std::env::temp_dir().join(format!("sixm-secure-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let file: PathBuf = dir.join(revived_net::known::KNOWN_FILE);
    let name = "play.example:7777";
    let trust = || Trust::new(&file, name, ([25, 1, 2, 3], 7777).into(), None).unwrap();
    let mut spied = Vec::new();
    // Joins the server with this key, through someone who writes down what the player sends.
    let mut join = |seed: u8| {
        let (start, trust) = (Instant::now(), trust());
        let mut host = Host::new(seed, Config::default());
        let mut m = Middle::new(host.addr(), 0);
        let mut p = Player::new("alice", "", m.addr(), trust.expected);
        until(start, 1.5, |now| {
            host.step(now);
            m.step();
            p.step(now);
            p.joined()
        });
        spied = m.up;
        match p.dialed.unwrap() {
            Dialed::Ready { key, .. } => Ok((p.link.state().clone(), trust.joined(key))),
            Dialed::Changed { expected, key } => Err((host.server.log.len(), trust.refused(expected, key))),
            Dialed::Silent => panic!(),
        }
    };
    let (state, said) = join(1).unwrap();
    assert!(matches!(state, LinkState::Joined { .. }) && said.contains("now remembered"), "{said}");
    assert!(join(1).unwrap().1.contains("the same as before"));
    let (heard, said) = join(2).unwrap_err();
    assert_eq!(heard, 0, "the impostor never heard of the player");
    assert!(said.contains(&revived_net::proto::fingerprint(&key(1))) && said.contains(&revived_net::proto::fingerprint(&key(2))), "{said}");
    assert!(join(2).is_err(), "asking again doesn't wear the answer down");
    assert!(join(1).is_ok(), "the real one still works");
    let mut known = revived_net::known::KnownServers::load(&file).unwrap();
    known.accept(name, key(2)).unwrap();
    assert!(join(2).unwrap().1.contains("the same as before"));
    assert!(join(1).is_err());
    // All an unaccepted server ever saw: one-time keys and Hellos with nothing in them.
    for d in &spied {
        match Packet::decode(d).unwrap().msg {
            Message::KeyRequest { .. } => {}
            Message::Hello { name, password_hash, exe_sha256, .. } => assert_eq!((name.as_str(), password_hash, exe_sha256), ("", [0; 32], [0; 32])),
            m => panic!("{m:?}"),
        }
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Someone who can use a player's address, such as a relay, joins from it as themselves: over a channel of their own, with
/// an identity of their own.
#[test]
fn joining_from_a_players_address_does_not_push_the_player_out() {
    let start = Instant::now();
    let mut server = Server::new(Config::default(), V);
    let at: SocketAddr = ([25, 1, 2, 3], 5000).into();
    let cfg = |name: &str| ClientConfig { name: name.into(), password: String::new(), version: V, game_host: Default::default(), exe_sha256: [7; 32], identity: Identity::for_bot(name) };
    let mut run = |link: &mut ClientLink, channel: u8, from_us: u64, to_us: u64| {
        for now in (from_us..to_us).step_by(TICK_US as usize) {
            let (mut out, _) = link.poll(now);
            out.extend(link.send_state(PlayerState::default(), now));
            while let Some(mut p) = out.pop() {
                p.header.channel = [channel; 32];
                for (q, _) in server.handle(p, at, now).into_iter().filter(|(q, _)| q.header.channel == [channel; 32]) {
                    out.extend(link.receive(q, now).0);
                }
            }
            server.tick(now);
        }
        (link.state().clone(), server.player_names().iter().map(|p| p.1.to_string()).collect::<Vec<_>>())
    };
    let (mut alice, mut mallory) = (ClientLink::new(cfg("alice")), ClientLink::new(cfg("mallory")));
    assert!(matches!(run(&mut alice, 1, 0, 1_000_000).0, LinkState::Joined { .. }));
    let (state, players) = run(&mut mallory, 2, 1_000_000, 1_500_000);
    assert!(matches!(state, LinkState::Refused { reason: RefuseReason::Identity, .. }), "{state:?}");
    assert_eq!(players, ["alice"]);
    // Gone quiet: the address is free for the next one.
    let mut bob = ClientLink::new(cfg("bob"));
    assert_eq!(run(&mut bob, 3, 4_000_000, 5_000_000).1, ["bob"]);
    assert!(start.elapsed().as_secs() < 5);
}

/// Two joins from one address over two channels, step by step: neither spoils the other's password salt or challenge.
#[test]
fn joins_over_two_channels_do_not_mix() {
    let mut server = Server::new(Config { password: "pw".into(), ..Config::default() }, V);
    let at: SocketAddr = ([25, 1, 2, 3], 5000).into();
    let mut say = |channel: u8, msg: Message| {
        let mut p = raw(msg);
        p.header.channel = [channel; 32];
        let out = server.handle(p, at, 1);
        assert!(out.iter().all(|(q, _)| q.header.channel == [channel; 32]));
        out.into_iter().next().unwrap().0.msg
    };
    let hello = |name: &str, password_hash| Message::Hello { name: name.into(), password_hash, version: V, exe_sha256: [7; 32] };
    let mut salts = Vec::new();
    for channel in [1, 2] {
        let Message::Challenge { salt } = say(channel, hello("p", [0; 32])) else { panic!() };
        salts.push(salt);
    }
    let mut nonces = Vec::new();
    for (channel, salt) in [(1u8, salts[0]), (2, salts[1])] {
        let hash = revived_net::proto::password_hash("pw", &salt, &[channel; 32]);
        let Message::AuthChallenge { nonce, .. } = say(channel, hello("p", hash)) else { panic!("channel {channel}") };
        nonces.push(nonce);
    }
    let Message::AuthChallenge { nonce, .. } = say(1, hello("p", revived_net::proto::password_hash("pw", &salts[0], &[1; 32]))) else { panic!() };
    assert_eq!(nonce, nonces[0], "the first one's challenge still stands");
}

#[test]
fn a_lossy_line_still_joins_and_plays() {
    for seed in 0..3u64 {
        let start = Instant::now();
        let mut host = Host::new(1, Config { password: "pw".into(), ..Config::default() });
        let mut m = Middle::new(host.addr(), 3);
        m.rng ^= seed << 40;
        let mut p = Player::new("alice", "pw", m.addr(), Some(key(1)));
        let mut said = false;
        assert!(
            until(start, 9.0, |now| {
                host.step(now);
                m.step();
                p.step(now);
                if p.joined() && !said {
                    said = true;
                    p.link.send_event(Event::Chat { id: 0, text: "made it".into() });
                }
                host.server.log.iter().any(|l| matches!(l, revived_server::LogLine::Chat { text, .. } if text == "made it"))
            }),
            "seed {seed}: {:?}",
            p.link.state()
        );
        assert_eq!(host.server.player_count(), 1);
    }
}

/// A restarted game on the same port: its new channel takes the session over, the old one is dead.
#[test]
fn a_player_can_come_back_from_the_same_port() {
    let start = Instant::now();
    let mut host = Host::new(1, Config::default());
    let mut p = Player::new("alice", "", host.addr(), Some(key(1)));
    let mut old = None;
    for round in 0..2 {
        assert!(
            until(start, 5.0, |now| {
                host.step(now);
                p.step(now);
                p.joined()
            }),
            "round {round}"
        );
        until(start, 0.1, |now| {
            host.step(now);
            p.step(now);
            false
        });
        assert_eq!(host.server.player_count(), 1);
        if round == 0 {
            old = Some(p.sock.seal(&p.link.bye(), host.addr(), false).unwrap());
            p.sock.dial(Some(key(1)), V).unwrap();
            p.link = ClientLink::new(ClientConfig { name: "alice".into(), password: String::new(), version: V, game_host: Default::default(), exe_sha256: [7; 32], identity: Identity::for_bot("alice") });
        }
    }
    p.sock.send_raw(&old.unwrap(), host.addr()).unwrap();
    until(start, 0.1, |now| {
        host.step(now);
        false
    });
    assert_eq!(host.server.player_count(), 1, "the old session's Bye is not the new one's");
}

#[test]
fn builds_of_other_protocols_are_told_why() {
    // An older game at our server.
    let start = Instant::now();
    let mut host = Host::new(1, Config::default());
    let old = UdpSocket::bind("127.0.0.1:0").unwrap();
    old.set_nonblocking(true).unwrap();
    let hello = raw(Message::Hello { name: "old".into(), password_hash: [0; 32], version: [0, 0, 91], exe_sha256: [0; 32] });
    let mut bytes = hello.encode().unwrap();
    bytes[4..6].copy_from_slice(&(PROTO - 1).to_le_bytes());
    old.send_to(&bytes, host.addr()).unwrap();
    let mut b = [0; 2048];
    let mut why = None;
    until(start, 3.0, |now| {
        host.step(now);
        while let Ok((n, _)) = old.recv_from(&mut b) {
            assert_eq!(b[4..6], (PROTO - 1).to_le_bytes(), "in the version the old game reads");
            why = Some(Packet::decode_mismatched(&b[..n]).unwrap().msg);
        }
        why.is_some()
    });
    assert!(matches!(&why, Some(Message::Refuse { reason: RefuseReason::WrongVersion, text }) if text.contains(&format!("protocol {PROTO}"))), "{why:?}");

    // Our game at an older server: it doesn't know the key request, but answers the blank Hello in our version.
    let older = UdpSocket::bind("127.0.0.1:0").unwrap();
    older.set_nonblocking(true).unwrap();
    let mut p = Player::new("alice", "", older.local_addr().unwrap(), None);
    assert!(until(start, 3.0, |now| {
        p.step(now);
        while let Ok((n, from)) = older.recv_from(&mut b) {
            // What a protocol 25 server reads: a Hello of any version.
            b[4..6].copy_from_slice(&(PROTO + 1).to_le_bytes());
            if let Ok(m) = Packet::decode_mismatched(&b[..n]) {
                assert!(matches!(m.msg, Message::Hello { version: V, .. }));
                let refuse = raw(Message::Refuse { reason: RefuseReason::WrongVersion, text: "this server speaks SixM protocol 25".into() });
                older.send_to(&refuse.encode_as(PROTO).unwrap(), from).unwrap();
            }
        }
        p.refused().is_some()
    }));
    assert_eq!(p.refused(), Some(RefuseReason::WrongVersion));
    assert!(p.events.iter().any(|e| matches!(e, LinkEvent::Refused { text, .. } if text.contains("use the same release") && !text.contains("speaks SixM"))), "our words, not theirs");
}

#[test]
fn a_server_that_stops_says_so_and_a_silent_one_is_noticed() {
    let start = Instant::now();
    let mut host = Host::new(1, Config::default());
    let mut p = Player::new("alice", "", host.addr(), None);
    until(start, 5.0, |now| {
        host.step(now);
        p.step(now);
        p.joined()
    });
    for (q, to) in host.server.shutdown() {
        host.sock.send(&q, to).unwrap();
    }
    assert!(until(start, 2.0, |now| {
        p.step(now);
        p.events.contains(&LinkEvent::Closed(CloseReason::Shutdown))
    }));
}
