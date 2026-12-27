//! SixM v0.2: server-issued network ids over the encoded wire: creation, owner writes, migration when
//! the owner leaves, refused stale writes (previous owner, old epoch, reused id), joiners and a
//! mismatched protocol version.

use super::*;
use revived_net::netview::NetView;
use revived_net::proto::{net_kind, EntityWrite, Message, NetId, PROTO};
use revived_server::netid::REUSE_DELAY_US;

/// What client `c` knows of the world's network entities, rebuilt from everything it received.
fn view(c: &Client) -> NetView {
    let mut v = NetView::default();
    for e in &c.events {
        match e {
            LinkEvent::Joined { .. } => v.clear(),
            LinkEvent::Event(ev) => {
                v.apply_event(ev);
            }
            LinkEvent::Entities { server_time_us, writes } => {
                for w in writes {
                    v.apply_write(*server_time_us, w);
                }
            }
            _ => {}
        }
    }
    v
}

/// (id, owner, epoch) of every entity, as the server has them and as client `ci` sees them.
fn owners_on_server(w: &World) -> Vec<(NetId, u8, u16)> {
    w.server.net.entities().map(|e| (e.id, e.owner, e.epoch)).collect()
}

fn owners_seen(w: &World, ci: usize) -> Vec<(NetId, u8, u16)> {
    view(&w.clients[ci]).entities().map(|e| (e.id, e.owner, e.epoch)).collect()
}

fn create(w: &mut World, ci: usize, req: u16, x: f64) {
    w.clients[ci].link.send_event(Event::NetCreate { req, kind: net_kind::VEHICLE, model: 0xC0DE, pos: [x as f32, 0.0, 10.0] });
}

/// The id client `ci` got for its request `req`.
fn created(w: &World, ci: usize, req: u16) -> NetId {
    *view(&w.clients[ci]).created.get(&req).expect("the server answered the create")
}

fn write(net: NetId, epoch: u16, x: f64) -> EntityWrite {
    EntityWrite { net, epoch, pos: [x, 0.0, 10.0], rot: [0.0, 0.0, 0.0, 1.0], vel: [0.0; 3], health: 1000 }
}

/// Owner writes from client `ci`, built now; returned instead of sent when `hold` (a delayed packet).
fn send_writes(w: &mut World, ci: usize, writes: &[EntityWrite], hold: bool) -> Vec<Packet> {
    let pk = w.clients[ci].link.send_entities(writes, w.now);
    if hold {
        return pk;
    }
    let a = w.clients[ci].addr;
    for p in pk {
        w.put(None, a, p);
    }
    w.deliver();
    Vec::new()
}

fn deliver_late(w: &mut World, ci: usize, held: Vec<Packet>) {
    let a = w.clients[ci].addr;
    for p in held {
        w.put(None, a, p);
    }
    w.deliver();
}

fn pos_seen(w: &World, ci: usize, net: NetId) -> Option<f64> {
    view(&w.clients[ci]).get(net).map(|e| e.pos[0])
}

#[test]
fn owner_writes_reach_others_and_a_previous_owners_late_writes_are_refused() {
    let mut w = World::new(Config::default());
    let (a, b) = (w.add(cfg("alice", "")), w.add(cfg("bob", "")));
    w.run(10);
    create(&mut w, a, 1, 5.0);
    w.run(4);
    let net = created(&w, a, 1);
    assert_eq!(net, NetId { index: 1, gen: 1 });
    assert_eq!(owners_seen(&w, b), vec![(net, 1, 1)]);
    send_writes(&mut w, a, &[write(net, 1, 6.0)], false);
    w.run(2);
    assert_eq!(pos_seen(&w, b, net), Some(6.0));
    // Two writes alice sends while she owns it, delayed in the network.
    let late1 = send_writes(&mut w, a, &[write(net, 1, 66.0)], true);
    let late2 = send_writes(&mut w, a, &[write(net, 1, 77.0)], true);
    // The server gives the entity to bob, then back to alice.
    assert!(w.server.set_entity_owner(net, 2));
    w.run(2);
    assert_eq!(owners_seen(&w, a), vec![(net, 2, 2)]);
    deliver_late(&mut w, a, late1);
    w.run(2);
    assert_eq!(w.server.net.stats.writes_not_owner, 1, "alice no longer owns it");
    send_writes(&mut w, a, &[write(net, 2, 8.0)], false); // a write under bob's epoch, from alice
    assert_eq!(w.server.net.stats.writes_not_owner, 2);
    send_writes(&mut w, b, &[write(net, 2, 7.0)], false);
    w.run(2);
    assert_eq!(pos_seen(&w, a, net), Some(7.0), "the new owner's write reaches the old one");
    assert!(w.server.set_entity_owner(net, 1));
    w.run(2);
    deliver_late(&mut w, a, late2);
    w.run(2);
    assert_eq!(w.server.net.stats.writes_stale_epoch, 1, "alice owns it again, but that write is from before");
    assert_eq!(w.server.net.get(net).unwrap().pos[0], 7.0, "the late write moved nothing");
    send_writes(&mut w, a, &[write(net, 3, 9.0)], false);
    w.run(2);
    assert_eq!(pos_seen(&w, b, net), Some(9.0), "her current writes reach bob");
    for ci in [a, b] {
        assert_eq!(owners_seen(&w, ci), owners_on_server(&w));
    }
}

#[test]
fn entities_migrate_to_the_nearest_player_when_their_owner_leaves() {
    let mut w = World::new(Config::default());
    // walker() puts client n at x = n * 100.
    let (a, b, c) = (w.add(cfg("alice", "")), w.add(cfg("bob", "")), w.add(cfg("carol", "")));
    w.run(10);
    create(&mut w, a, 1, 190.0); // near carol
    create(&mut w, a, 2, 90.0); // near bob
    w.run(4);
    let (near_c, near_b) = (created(&w, a, 1), created(&w, a, 2));
    let bye = w.clients[a].link.bye();
    let addr_a = w.clients[a].addr;
    w.put(None, addr_a, bye);
    w.run(4);
    let on_server = owners_on_server(&w);
    assert!(on_server.contains(&(near_c, 3, 2)) && on_server.contains(&(near_b, 2, 2)), "{on_server:?}");
    assert_eq!(w.server.net.stats.migrations, 2);
    for ci in [b, c] {
        assert_eq!(owners_seen(&w, ci), on_server);
    }
    // The heirs write under the new epoch; each sees the other's write.
    send_writes(&mut w, c, &[write(near_c, 2, 191.0)], false);
    send_writes(&mut w, b, &[write(near_b, 2, 91.0)], false);
    w.run(2);
    assert_eq!((pos_seen(&w, b, near_c), pos_seen(&w, c, near_b)), (Some(191.0), Some(91.0)));
    // A late joiner learns both under their current owners.
    let d = w.add(cfg("dave", ""));
    w.run(10);
    assert_eq!(owners_seen(&w, d), owners_on_server(&w));
    // Everyone leaves: client-created entities are cleaned up with the last player.
    for ci in [b, c, d] {
        let bye = w.clients[ci].link.bye();
        let addr = w.clients[ci].addr;
        w.put(None, addr, bye);
    }
    w.run(2);
    assert!(w.server.net.is_empty());
}

#[test]
fn a_reused_id_never_takes_writes_meant_for_its_previous_entity() {
    let mut w = World::new(Config::default());
    let (a, b) = (w.add(cfg("alice", "")), w.add(cfg("bob", "")));
    w.run(10);
    create(&mut w, a, 1, 0.0);
    w.run(4);
    let old = created(&w, a, 1);
    w.clients[a].link.send_event(Event::NetDelete { net: old });
    w.run(4);
    assert!(w.server.net.get(old).is_none() && view(&w.clients[b]).get(old).is_none());
    // The slot cools down, then bob's next entity gets it under a new generation.
    w.run((REUSE_DELAY_US / TICK_US) as usize + 1);
    create(&mut w, b, 9, 100.0);
    w.run(4);
    let new = created(&w, b, 9);
    assert_eq!((new.index, new.gen), (old.index, old.gen + 1));
    send_writes(&mut w, b, &[write(new, 1, 101.0)], false);
    w.run(2);
    // A write for the deleted entity arrives now, naming the reused slot: refused. (A packet this late is
    // already dropped by the connection's 32-packet window; this is a game that kept writing an entity it
    // had deleted, the case the generation exists for.)
    send_writes(&mut w, a, &[write(old, 1, 500.0)], false);
    w.run(2);
    assert_eq!(w.server.net.stats.writes_stale_generation, 1);
    assert_eq!(pos_seen(&w, a, new), Some(101.0));
    assert_eq!(w.server.net.get(new).unwrap().pos[0], 101.0);
    // A stale delete for the old id does nothing either.
    w.clients[a].link.send_event(Event::NetDelete { net: old });
    w.run(4);
    assert!(w.server.net.get(new).is_some());
    for ci in [a, b] {
        assert_eq!(owners_seen(&w, ci), vec![(new, 2, 1)]);
    }
}

#[test]
fn a_joiner_converges_while_entities_migrate_under_its_backlog() {
    let mut w = World::new(Config::default());
    let (a, b) = (w.add(cfg("alice", "")), w.add(cfg("bob", "")));
    w.run(10);
    for req in 1..=30 {
        create(&mut w, a, req, 50.0);
    }
    let kept = w.server.create_entity(net_kind::OBJECT, 0xF00D, [0.0, 0.0, 10.0], w.now).unwrap();
    w.run(20);
    assert_eq!(w.server.net.len(), 31);
    // Carol joins; her backlog of 31 spawns drains a few per tick. Alice leaves at once.
    let c = w.add(cfg("carol", ""));
    w.step(|ci, t| Some(walker(ci, t)));
    let bye = w.clients[a].link.bye();
    let addr_a = w.clients[a].addr;
    w.put(None, addr_a, bye);
    w.run(60);
    let on_server = owners_on_server(&w);
    assert_eq!(on_server.len(), 31);
    assert!(on_server.iter().all(|(_, owner, _)| *owner == 2 || *owner == 3), "{on_server:?}");
    for ci in [b, c] {
        assert_eq!(owners_seen(&w, ci), on_server, "client {ci}");
    }
    // A server-created entity outlives everyone and goes to the next player.
    for ci in [b, c] {
        let bye = w.clients[ci].link.bye();
        let addr = w.clients[ci].addr;
        w.put(None, addr, bye);
    }
    w.run(2);
    assert_eq!(owners_on_server(&w).iter().map(|e| e.0).collect::<Vec<_>>(), vec![kept]);
    let d = w.add(cfg("dave", ""));
    w.run(10);
    let id_d = w.clients[d].link.player_id().unwrap();
    assert_eq!(owners_seen(&w, d), vec![(kept, id_d, w.server.net.get(kept).unwrap().epoch)]);
}

#[test]
fn creation_limits_are_answered() {
    let mut w = World::new(Config::default());
    let a = w.add(cfg("alice", ""));
    w.run(10);
    w.clients[a].link.send_event(Event::NetCreate { req: 4, kind: net_kind::PED, model: 1, pos: [f32::NAN, 0.0, 0.0] });
    w.run(4);
    assert!(w.clients[a].events.contains(&LinkEvent::Event(Event::NetRefused { req: 4, why: revived_net::proto::net_refuse::BAD_VALUE })));
    assert!(w.server.net.is_empty());
}

#[test]
fn entities_stay_in_their_world() {
    let mut w = World::new(Config::parse(r#"bucket.1 = "alice""#).unwrap());
    let (a, b) = (w.add(cfg("alice", "")), w.add(cfg("bob", "")));
    w.run(10);
    create(&mut w, a, 1, 0.0);
    w.run(4);
    let net = created(&w, a, 1);
    send_writes(&mut w, a, &[write(net, 1, 3.0)], false);
    w.run(4);
    assert_eq!(view(&w.clients[a]).len(), 1);
    assert!(view(&w.clients[b]).is_empty());
    assert!(w.clients[b].events.iter().all(|e| !matches!(e, LinkEvent::Entities { .. })));
}

/// A build one protocol version behind (SixM 0.0.91 speaks protocol 0) gets an explicit refusal it can
/// read, and is never admitted.
#[test]
fn a_mismatched_protocol_version_is_refused_in_its_own_version() {
    let mut w = World::new(Config::default());
    let hello = Packet {
        header: Default::default(),
        events: vec![],
        msg: Message::Hello { name: "old".into(), password_hash: [0; 32], version: [0, 0, 91], exe_sha256: [7; 32] },
    };
    let mut bytes = hello.encode().unwrap();
    bytes[4..6].copy_from_slice(&(PROTO - 1).to_le_bytes());
    // What the server's socket does with it (revived_net::Socket::mismatched), then the answer.
    let m = Packet::decode_mismatched(&bytes).unwrap();
    assert_eq!(m.proto, PROTO - 1);
    let Message::Hello { version, .. } = m.msg else { unreachable!() };
    let answer = w.server.refuse_mismatched(addr(50), m.proto, version).unwrap();
    assert_eq!(Packet::peek_proto(&answer), Ok(PROTO - 1), "stamped with the old build's version");
    let refuse = Packet::decode_mismatched(&answer).unwrap().msg;
    let Message::Refuse { reason, text } = refuse.clone() else { panic!("{refuse:?}") };
    assert_eq!(reason, RefuseReason::WrongVersion);
    assert!(text.contains(&format!("protocol {PROTO}")) && text.contains(&format!("protocol {}", PROTO - 1)), "{text}");
    assert_eq!(w.server.player_count(), 0);
    assert!(w.server.log.iter().any(|l| matches!(l, revived_server::LogLine::Refused { reason: RefuseReason::WrongVersion, .. })));
    // A client of any version that reads it stops with the reason instead of retrying in silence.
    let mut link = ClientLink::new(cfg("old", ""));
    let (_, evs) = link.receive(Packet { header: Default::default(), events: vec![], msg: refuse }, 0);
    assert!(matches!(&evs[..], [LinkEvent::Refused { reason: RefuseReason::WrongVersion, .. }]));
    assert!(matches!(link.state(), LinkState::Refused { .. }));
}

/// A server that never falls quiet: scripts create, delete and write state every tick while a player joins. The world's
/// history may not wait for a pause that doesn't come.
#[test]
fn a_late_joiner_catches_up_while_the_world_keeps_changing() {
    use revived_net::proto::{BagId, Value};
    for loss in [0.0, 0.2] {
        let mut w = World::new(Config::default());
        w.loss = loss;
        w.reorder = loss > 0.0;
        w.add(cfg("alice", ""));
        w.run(20);
        let old: Vec<NetId> = (0..100).map(|i| w.server.create_entity_in(0, net_kind::OBJECT, 7, [f64::from(i), 0.0, 10.0], 0.0, w.now).unwrap()).collect();
        for i in 0..60 {
            w.server.set_state(0, BagId::Global, &format!("old{i}"), Some(Value::Int(i)), true).unwrap();
        }
        w.run(60);
        let late = w.add(cfg("bob", ""));
        let busy = |w: &mut World, ticks: i64| {
            for t in 0..ticks {
                for k in 0..5 {
                    w.server.set_state(0, BagId::Global, &format!("live{k}"), Some(Value::Int(t)), true).unwrap();
                }
                let gone = w.server.create_entity_in(0, net_kind::OBJECT, 8, [0.0, 0.0, 10.0], 0.0, w.now).unwrap();
                w.run(1);
                assert!(w.server.delete_entity_in(0, gone, w.now), "tick {t}");
            }
        };
        busy(&mut w, 400);
        let depth = w.server.queue_depth();
        assert_eq!(depth.replay_total, 0, "loss {loss}: still waiting for the world after 20 s");
        assert!(depth.reliable_max_one < 100, "loss {loss}: {} events wait", depth.reliable_max_one);
        let seen = view(&w.clients[late]);
        assert!(old.iter().all(|id| seen.get(*id).is_some()), "loss {loss}: an object is missing");
        w.run(60);
        let mut there = owners_on_server(&w);
        let mut here = owners_seen(&w, late);
        there.sort();
        here.sort();
        assert_eq!(here, there, "loss {loss}");
    }
}

/// More changes than a link carries: the newest values wait for it, not every one there was.
#[test]
fn changes_do_not_pile_up_for_a_player_whose_link_is_too_slow() {
    use revived_net::proto::{BagId, Value};
    let mut w = World::new(Config::default());
    w.add(cfg("alice", "")); // who owns the entities, and hears of moves until it repeats them
    let a = w.add(cfg("bob", ""));
    w.run(40);
    let mut made = std::collections::VecDeque::new();
    let mut moved = Vec::new();
    for t in 0..400i64 {
        for k in 0..60 {
            w.server.set_state(0, BagId::Global, &format!("k{k}"), Some(Value::Int(t)), true).unwrap();
        }
        made.push_back(w.server.create_entity_in(0, net_kind::OBJECT, 8, [0.0, 0.0, 10.0], 0.0, w.now).unwrap());
        if made.len() > 5 {
            assert!(w.server.delete_entity_in(0, made.pop_front().unwrap(), w.now));
        }
        if (100..140).contains(&t) {
            let id = w.server.create_entity_in(0, net_kind::OBJECT, 9, [0.0, 0.0, 10.0], 0.0, w.now).unwrap();
            moved.push((id, t));
        }
        // Moved while the spawn waits, and never again.
        if let Some((id, at)) = moved.iter().find(|(_, at)| *at == t) {
            assert!(w.server.move_entity_in(0, *id, Some([*at as f64, 50.0, 10.0]), Some(90.0), w.now));
        }
        w.run(1);
        let depth = w.server.queue_depth();
        assert!(depth.reliable_max_one < 256 && depth.replay_max_one < 100, "tick {t}: {depth:?}");
    }
    // Still too much to carry, so what lies still has to be repaired meanwhile.
    let seen = view(&w.clients[a]);
    for (id, at) in &moved {
        let there = seen.get(*id).expect("the object");
        assert_eq!(there.pos[..2], [*at as f64, 50.0], "{id:?}");
        assert!(there.last.is_some(), "{id:?} has no heading");
    }
    w.run(60);
    for k in 0..60 {
        let got = w.clients[a].events.iter().rev().find_map(|e| match e {
            revived_net::LinkEvent::Event(Event::StateSet { key, value, .. }) if *key == format!("k{k}") => Some(value.clone()),
            _ => None,
        });
        assert_eq!(got, Some(Some(Value::Int(399))), "k{k}");
    }
    let (mut there, mut here) = (owners_on_server(&w), owners_seen(&w, a));
    there.sort();
    here.sort();
    assert_eq!(here, there);
}
