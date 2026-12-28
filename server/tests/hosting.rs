//! SixM easy hosting on one machine (docs/sixm/hosting.md): a server behind a simulated home router, a relay and a
//! bot-like client, all on loopback in one thread.
//!
//! - No relay: the router drops the client's Hello, so the join fails (the problem being solved).
//! - Relay, router that keeps one port for every destination: hole punching works and the client joins directly;
//!   the relay carries no game traffic.
//! - Relay, symmetric router: punching can't work, so the client falls back to the relay, and the server still
//!   sees the player's real address (its `ip:` identifier).
//! - The player's end of either path checks the server's key (docs/sixm/server-identity.md).

use std::net::SocketAddr;

use revived_net::relay::link::Link;
use revived_net::proto::Event;
use revived_net::route::{Path, Route};
use revived_net::secure::Dialed;
use revived_net::{ClientConfig, ClientLink, Identity, LinkEvent, NatMode, Socket};
use revived_server::netevent::EventTarget;
use revived_server::{Config, Server, TICK_US};
use sixm_relay::relay::{Options, Relay};

struct Outcome {
    joined: bool,
    /// The server proved another key than the player expected.
    changed: bool,
    /// Joins the server heard of.
    heard: usize,
    path: Path,
    relayed_to_server: u64,
    dropped_credit: u64,
    identifiers: Vec<String>,
    nat_dropped: u64,
    /// Seconds the download took.
    took_s: f64,
}

/// Joins, then has the server send a latent event of `download` bytes.
fn run(nat: NatMode, with_relay: bool, download: usize) -> Outcome {
    run_expecting(1, nat, with_relay, download)
}

/// [`run`] by a player who knows the server by the key of seed `known`; it has that of seed 1.
fn run_expecting(known: u8, nat: NatMode, with_relay: bool, download: usize) -> Outcome {
    let start = std::time::Instant::now();
    let now = || start.elapsed().as_micros() as u64;
    let mut relay = Relay::bind(Options { bind: "127.0.0.1:0".parse().unwrap(), ports: None, secret: Some(b"secret".to_vec()), ..Default::default() }).unwrap();
    let mut ssock = Socket::bind("127.0.0.1:0").unwrap();
    ssock.emulate_nat(nat);
    ssock.serve(Identity::from_seed([1; 32]), "");
    let server_addr = ssock.local_addr().unwrap();
    if with_relay {
        ssock.set_relay(Link::new(relay.local_addr().unwrap(), Some(b"secret".to_vec())));
    }
    let mut server = Server::new(Config::default(), [0, 0, 1]);
    // Wait for the registration, as a player only gets the relay address once the server has one.
    let mut public = None;
    for _ in 0..200 {
        ssock.relay_poll(sixm_relay::unix_now());
        relay.poll(now(), sixm_relay::unix_now());
        while let Ok(Some(_)) = ssock.recv() {}
        public = ssock.relay().and_then(|l| l.public_port()).map(|p| SocketAddr::from(([127, 0, 0, 1], p)));
        if public.is_some() || !with_relay {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    assert_eq!(public.is_some(), with_relay, "registration");
    // The player on another address than the relay and server, so the server provably records the player's own.
    let mut csock = Socket::bind("127.0.0.2:0").unwrap();
    let mut route = Route::new(server_addr, public);
    csock.dial(Some(Identity::from_seed([known; 32]).server_key()), [0, 0, 1]).unwrap();
    let mut link = ClientLink::new(ClientConfig {
        name: "punchy".into(),
        password: String::new(),
        version: [0, 0, 1],
        game_host: Default::default(), exe_sha256: [0; 32],
        identity: Identity::from_seed([5; 32]),
    });
    let (mut joined, mut changed) = (false, false);
    let mut next_tick = 0;
    let (mut got, mut joined_at) = (0, None);
    let until = now() + 8_000_000;
    while now() < until && !(joined && got >= download) && !changed {
        if joined && joined_at.is_none() {
            joined_at = Some(now());
            if download > 0 {
                server.trigger_latent_client_event(EventTarget::All, 1, "big", vec![7; download], 0).unwrap();
            }
        }
        let t = now();
        for (b, to) in route.extra(t) {
            csock.send_raw(&b, to).unwrap();
        }
        match csock.dial_poll(route.target(t)) {
            Some(Dialed::Ready { from, .. }) => {
                route.answered(from);
            },
            Some(Dialed::Changed { .. }) => changed = true,
            _ => {}
        }
        let out = if csock.dialed() { link.poll(t).0 } else { Vec::new() };
        for p in out {
            let _ = csock.send(&p, route.target(t));
        }
        relay.poll(now(), sixm_relay::unix_now());
        ssock.relay_poll(sixm_relay::unix_now());
        while let Ok(Some((p, from))) = ssock.recv() {
            for (q, to) in server.handle(p, from, now()) {
                let _ = ssock.send(&q, to);
            }
        }
        if now() >= next_tick {
            next_tick = now() + TICK_US;
            ssock.keep(&server.channels());
            for (q, to) in server.tick(now()) {
                let _ = ssock.send(&q, to);
            }
        }
        relay.poll(now(), sixm_relay::unix_now());
        while let Ok(Some((p, from))) = csock.recv() {
            if route.heard(from) {
                let (out, ev) = link.receive(p, now());
                for q in out {
                    let _ = csock.send(&q, route.target(now()));
                }
                got += ev.iter().map(|e| if let LinkEvent::Event(Event::Latent { data, .. }) = e { data.len() } else { 0 }).sum::<usize>();
                joined |= ev.iter().any(|e| matches!(e, LinkEvent::Joined { .. }));
            }
        }
        for (b, from) in std::mem::take(&mut csock.relay_msgs) {
            route.relay_datagram(&b, from);
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let identifiers = server.player_names().first().map(|p| p.0).and_then(|id| server.identifiers(id)).map(<[String]>::to_vec).unwrap_or_default();
    Outcome { joined, changed, heard: server.log.len(), path: route.path(), relayed_to_server: relay.stats.to_server, dropped_credit: relay.stats.dropped_credit, identifiers, nat_dropped: ssock.nat_dropped, took_s: joined_at.map_or(0.0, |t| (now() - t) as f64 / 1e6) }
}

#[test]
fn without_a_relay_a_server_behind_a_router_cant_be_joined() {
    let o = run(NatMode::Restricted, false, 0);
    assert!(!o.joined);
    assert!(o.nat_dropped > 0, "the router dropped the Hellos");
}

#[test]
fn hole_punching_gives_a_direct_path_through_a_cone_router() {
    let o = run(NatMode::Restricted, true, 0);
    assert!(o.joined, "joined");
    assert_eq!(o.path, Path::Direct);
    assert_eq!(o.relayed_to_server, 0, "no game traffic went through the relay");
}

#[test]
fn a_symmetric_router_falls_back_to_the_relay_with_the_real_address() {
    let o = run(NatMode::Symmetric, true, 0);
    assert!(o.joined, "joined through the relay");
    assert_eq!(o.path, Path::Relayed);
    assert!(o.relayed_to_server > 0);
    assert_eq!(o.dropped_credit, 0, "the client proved its address, so the relay held nothing back");
    assert!(o.identifiers.iter().any(|i| i == "ip:127.0.0.2"), "{:?}", o.identifiers);
}

/// SixM v0.4 (protocol 23): a download through the relay keeps inside the bytes it lets a server send a player.
#[test]
fn a_download_through_the_relay_earns_its_credit() {
    let o = run(NatMode::Symmetric, true, 500_000);
    assert_eq!(o.path, Path::Relayed);
    assert_eq!(o.dropped_credit, 0);
    assert!(o.took_s > 1.0 && o.took_s < 4.0, "500,000 bytes at 256 KiB/s: {} s", o.took_s);
}

#[test]
fn another_key_behind_the_relay_stops_the_join() {
    for nat in [NatMode::Restricted, NatMode::Symmetric] {
        let o = run_expecting(2, nat, true, 0);
        assert!(o.changed && !o.joined);
        assert_eq!(o.heard, 0, "the server never heard of the player");
    }
}
