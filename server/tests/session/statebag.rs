//! SixM v0.2 (protocol 2): state bags over the encoded wire: global, player and entity bags, who may write
//! them, revisions against late copies, late joiners, routing buckets, an entity bag removed with its id and
//! never reaching the slot's next entity, loss and reordering, and builds of the previous protocols refused.

use super::*;
use revived_net::proto::netevent::{Arg, Vector};
use revived_net::proto::{net_kind, state_refuse, BagId, Message, NetId, Value, PROTO};
use revived_net::statebag::{BagFilter, StateView};
use revived_server::netid::REUSE_DELAY_US;
use revived_server::statebag::StateChange;
use std::sync::{Arc, Mutex};

/// What client `c` holds, rebuilt from everything it received (a new session starts over).
fn view(c: &Client) -> StateView {
    let mut v = StateView::default();
    for e in &c.events {
        match e {
            LinkEvent::Joined { player_id, .. } => {
                v.clear();
                v.me = Some(*player_id);
            }
            LinkEvent::Event(ev) => {
                v.apply_event(ev);
            }
            _ => {}
        }
    }
    v
}

fn int(n: i64) -> Option<Value> {
    Some(Value::Int(n))
}

fn seen(w: &World, ci: usize, bag: BagId, key: &str) -> Option<Value> {
    view(&w.clients[ci]).get(bag, key).cloned()
}

fn on_server(w: &World, bucket: u8, bag: BagId, key: &str) -> Option<Value> {
    w.server.state(bucket, bag, key).filter(|e| e.replicated).map(|e| e.value.clone())
}

fn write(w: &mut World, ci: usize, bag: BagId, key: &str, value: Option<Value>) {
    w.clients[ci].link.send_event(Event::StateWrite { bag, key: key.into(), value });
}

fn refusals(c: &Client) -> Vec<(BagId, String, u8)> {
    c.events
        .iter()
        .filter_map(|e| match e {
            LinkEvent::Event(Event::StateRefused { bag, key, why }) => Some((*bag, key.clone(), *why)),
            _ => None,
        })
        .collect()
}

fn id(w: &World, ci: usize) -> u8 {
    w.clients[ci].link.player_id().unwrap()
}

fn handler_log(w: &mut World) -> Arc<Mutex<Vec<StateChange>>> {
    let log = Arc::new(Mutex::new(Vec::new()));
    let l = log.clone();
    w.server.add_state_handler(None, None, move |c| l.lock().unwrap().push(c.clone()));
    log
}

#[test]
fn server_state_replicates_and_handlers_see_every_change() {
    let mut w = World::new(Config::default());
    let (a, b) = (w.add(cfg("alice", "")), w.add(cfg("bob", "")));
    w.run(10);
    let log = handler_log(&mut w);
    let jobs = Arc::new(Mutex::new(0));
    let j = jobs.clone();
    w.server.add_state_handler(Some("job"), Some(BagFilter::AnyPlayer), move |_| *j.lock().unwrap() += 1);
    let alice = BagId::Player(id(&w, a));
    w.server.set_state(0, BagId::Global, "weather", Some(Value::Str("rain".into())), true).unwrap();
    w.server.set_state(0, alice, "job", Some(Value::Str("medic".into())), true).unwrap();
    w.server.set_state(0, alice, "secret", int(42), false).unwrap();
    let car = w.server.create_entity(net_kind::VEHICLE, 7, [0.0; 3], w.now).unwrap();
    w.server.set_state(0, BagId::Entity(car), "fuel", Some(Value::Float(0.75)), true).unwrap();
    w.run(5);
    for ci in [a, b] {
        assert_eq!(seen(&w, ci, BagId::Global, "weather"), Some(Value::Str("rain".into())));
        assert_eq!(seen(&w, ci, alice, "job"), Some(Value::Str("medic".into())));
        assert_eq!(seen(&w, ci, alice, "secret"), None, "local-only state stays on the server");
        assert_eq!(seen(&w, ci, BagId::Entity(car), "fuel"), Some(Value::Float(0.75)));
    }
    assert_eq!(w.server.state(0, alice, "secret").unwrap().value, Value::Int(42));
    // Alice writes her own bag: everyone (alice too) gets the server's copy, and handlers hear who wrote it.
    write(&mut w, a, alice, "job", Some(Value::Str("police".into())));
    w.run(5);
    for ci in [a, b] {
        assert_eq!(seen(&w, ci, alice, "job"), Some(Value::Str("police".into())));
    }
    let log = log.lock().unwrap();
    assert_eq!(log.len(), 5);
    assert_eq!((log[4].source, log[4].bag, log[4].replicated), (id(&w, a), alice, true));
    assert!(log.windows(2).all(|p| p[0].rev < p[1].rev), "one counter, rising");
    assert_eq!(*jobs.lock().unwrap(), 2);
    // Removing a key removes it everywhere.
    drop(log);
    w.server.set_state(0, BagId::Global, "weather", None, true).unwrap();
    w.run(3);
    assert_eq!(seen(&w, b, BagId::Global, "weather"), None);
}

#[test]
fn clients_write_only_their_own_bag_and_entities_they_own() {
    let mut w = World::new(Config::default());
    let (a, b) = (w.add(cfg("alice", "")), w.add(cfg("bob", "")));
    w.run(10);
    let bob = BagId::Player(id(&w, b));
    w.clients[a].link.send_event(Event::NetCreate { req: 1, kind: net_kind::VEHICLE, model: 7, pos: [0.0; 3] });
    w.run(4);
    let car = w.server.net.entities().next().unwrap().id;
    let car_bag = BagId::Entity(car);
    write(&mut w, a, BagId::Global, "g", int(1));
    write(&mut w, a, bob, "job", int(1));
    write(&mut w, b, car_bag, "fuel", int(1));
    write(&mut w, a, car_bag, "fuel", int(50));
    write(&mut w, b, bob, "job", int(2));
    w.run(5);
    assert_eq!(
        refusals(&w.clients[a]),
        vec![(BagId::Global, "g".into(), state_refuse::READ_ONLY), (bob, "job".into(), state_refuse::READ_ONLY)]
    );
    assert_eq!(refusals(&w.clients[b]), vec![(car_bag, "fuel".into(), state_refuse::NOT_OWNER)]);
    assert_eq!(on_server(&w, 0, car_bag, "fuel"), int(50));
    assert_eq!(on_server(&w, 0, bob, "job"), int(2));
    assert_eq!(on_server(&w, 0, BagId::Global, "g"), None);
    assert_eq!(seen(&w, b, car_bag, "fuel"), int(50));
    // The entity moves to bob: now he may write it and alice may not.
    assert!(w.server.set_entity_owner(car, id(&w, b)));
    w.run(2);
    write(&mut w, a, car_bag, "fuel", int(10));
    write(&mut w, b, car_bag, "fuel", int(40));
    w.run(5);
    assert_eq!(refusals(&w.clients[a]).last(), Some(&(car_bag, "fuel".into(), state_refuse::NOT_OWNER)));
    assert_eq!(seen(&w, a, car_bag, "fuel"), int(40));
}

#[test]
fn strict_mode_refuses_every_client_write() {
    let mut w = World::new(Config::parse("state_bag_strict = true").unwrap());
    let a = w.add(cfg("alice", ""));
    w.run(10);
    let alice = BagId::Player(id(&w, a));
    write(&mut w, a, alice, "job", int(1));
    w.run(5);
    assert_eq!(refusals(&w.clients[a]), vec![(alice, "job".into(), state_refuse::READ_ONLY)]);
    assert_eq!(on_server(&w, 0, alice, "job"), None);
    // The server itself still writes.
    w.server.set_state(0, alice, "job", int(3), true).unwrap();
    w.run(3);
    assert_eq!(seen(&w, a, alice, "job"), int(3));
}

#[test]
fn client_writes_are_rate_limited() {
    let mut w = World::new(Config::default());
    let a = w.add(cfg("alice", ""));
    w.run(10);
    let alice = BagId::Player(id(&w, a));
    for i in 0..200 {
        write(&mut w, a, alice, "n", int(i));
    }
    w.run(80);
    let rate = refusals(&w.clients[a]).iter().filter(|r| r.2 == state_refuse::RATE).count();
    assert!(rate > 100, "{rate}");
    // The last value it holds is one the server accepted, and alice sees the same.
    assert_eq!(seen(&w, a, alice, "n"), on_server(&w, 0, alice, "n"));
}

/// A late joiner learns the world's state through its paced backlog. A live change made while that backlog is
/// still draining takes the backlog's place, so the older replayed value never overwrites it.
#[test]
fn late_joiner_replay_is_never_overtaken_by_an_older_copy() {
    let mut w = World::new(Config::default());
    let a = w.add(cfg("alice", ""));
    w.run(10);
    let mut cars = Vec::new();
    for i in 0..60 {
        let car = w.server.create_entity(net_kind::VEHICLE, 7, [i as f64, 0.0, 0.0], w.now).unwrap();
        w.server.set_state(0, BagId::Entity(car), "plate", int(i), true).unwrap();
        cars.push(car);
    }
    w.server.set_state(0, BagId::Global, "phase", int(1), true).unwrap();
    w.run(40);
    let late = w.add(cfg("late", ""));
    w.run(2);
    // Still draining 120 backlog events a few at a time: these changes reach it live.
    for (i, car) in cars.iter().enumerate().step_by(7) {
        w.server.set_state(0, BagId::Entity(*car), "plate", int(1000 + i as i64), true).unwrap();
    }
    w.server.set_state(0, BagId::Global, "phase", int(2), true).unwrap();
    w.server.delete_entity(cars[59], w.now);
    w.run(200);
    for ci in [a, late] {
        let v = view(&w.clients[ci]);
        for car in &cars[..59] {
            assert_eq!(v.get(BagId::Entity(*car), "plate").cloned(), on_server(&w, 0, BagId::Entity(*car), "plate"), "{car}");
        }
        assert_eq!(v.get(BagId::Entity(cars[59]), "plate"), None);
        assert_eq!(v.get(BagId::Global, "phase"), Some(&Value::Int(2)));
        assert_eq!(v.stats.unknown_bag, 0, "no state for an entity the client never had");
    }
}

/// An entity's bag goes with its id. The slot's next entity (same index, next generation) starts with an empty
/// bag on the server and on every client, and a late write naming the old id is refused.
#[test]
fn deleted_entity_bags_never_reach_the_next_entity_in_the_slot() {
    let mut w = World::new(Config::default());
    let (a, b) = (w.add(cfg("alice", "")), w.add(cfg("bob", "")));
    w.run(10);
    let old = w.server.create_entity(net_kind::VEHICLE, 7, [0.0; 3], w.now).unwrap();
    w.server.set_state(0, BagId::Entity(old), "owner_name", Some(Value::Str("alice".into())), true).unwrap();
    w.run(5);
    assert_eq!(seen(&w, b, BagId::Entity(old), "owner_name"), Some(Value::Str("alice".into())));
    assert!(w.server.delete_entity(old, w.now));
    w.run(5);
    assert_eq!(w.server.state(0, BagId::Entity(old), "owner_name"), None);
    for _ in 0..(REUSE_DELAY_US / TICK_US) {
        w.run(1);
    }
    let new = w.server.create_entity(net_kind::VEHICLE, 7, [0.0; 3], w.now).unwrap();
    assert_eq!((new.index, new.gen), (old.index, old.gen + 1));
    // Alice owns the new one (nearest); her late write still names the old id.
    let owner = w.server.net.get(new).unwrap().owner;
    let ci = if owner == id(&w, a) { a } else { b };
    write(&mut w, ci, BagId::Entity(old), "owner_name", Some(Value::Str("stale".into())));
    assert_eq!(w.server.set_state(0, BagId::Entity(old), "x", int(1), true), Err(state_refuse::UNKNOWN_BAG));
    w.run(5);
    assert_eq!(refusals(&w.clients[ci]), vec![(BagId::Entity(old), "owner_name".into(), state_refuse::UNKNOWN_BAG)]);
    for c in [a, b] {
        let v = view(&w.clients[c]);
        assert!(v.keys(BagId::Entity(new)).is_empty() && v.keys(BagId::Entity(old)).is_empty());
    }
    assert_eq!(w.server.state.bag_count(), 0);
    // A player's bag goes with the player.
    let bob = BagId::Player(id(&w, b));
    w.server.set_state(0, bob, "job", int(1), true).unwrap();
    w.run(3);
    let bye = w.clients[b].link.bye();
    let addr_b = w.clients[b].addr;
    w.put(None, addr_b, bye);
    w.run(3);
    assert!(view(&w.clients[a]).keys(bob).is_empty());
    assert_eq!(w.server.state(0, bob, "job"), None);
}

#[test]
fn buckets_keep_player_and_entity_bags_apart_and_share_global_state() {
    let mut w = World::new(Config::parse(r#"bucket.1 = "Ari,Bea""#).unwrap());
    let (ari, cam, bea, dee) = (w.add(cfg("Ari", "")), w.add(cfg("Cam", "")), w.add(cfg("Bea", "")), w.add(cfg("Dee", "")));
    w.run(10);
    let log = handler_log(&mut w);
    let ari_bag = BagId::Player(id(&w, ari));
    write(&mut w, ari, ari_bag, "team", Some(Value::Str("red".into())));
    // Each world's first entity gets the same id; their bags are separate.
    w.clients[ari].link.send_event(Event::NetCreate { req: 1, kind: net_kind::VEHICLE, model: 7, pos: [0.0; 3] });
    w.clients[cam].link.send_event(Event::NetCreate { req: 1, kind: net_kind::VEHICLE, model: 7, pos: [0.0; 3] });
    w.run(5);
    let net = NetId { index: 1, gen: 1 };
    write(&mut w, ari, BagId::Entity(net), "colour", int(1));
    write(&mut w, cam, BagId::Entity(net), "colour", int(0));
    w.server.set_state(0, BagId::Global, "event", Some(Value::Str("race".into())), true).unwrap();
    w.run(5);
    for ci in [bea, ari] {
        assert_eq!(seen(&w, ci, ari_bag, "team"), Some(Value::Str("red".into())));
        assert_eq!(seen(&w, ci, BagId::Entity(net), "colour"), int(1));
    }
    for ci in [cam, dee] {
        assert_eq!(seen(&w, ci, ari_bag, "team"), None, "another world's player bag never crosses");
        assert_eq!(seen(&w, ci, BagId::Entity(net), "colour"), int(0));
    }
    for ci in [ari, bea, cam, dee] {
        assert_eq!(seen(&w, ci, BagId::Global, "event"), Some(Value::Str("race".into())), "GlobalState reaches every world");
    }
    assert_eq!(w.server.state(1, BagId::Entity(net), "colour").map(|e| e.value.clone()), Some(Value::Int(1)));
    assert_eq!(w.server.state(0, BagId::Entity(net), "colour").map(|e| e.value.clone()), Some(Value::Int(0)));
    let log = log.lock().unwrap();
    assert_eq!(log.iter().filter(|c| c.bag == BagId::Global).count(), 1, "global changes are reported once");
    assert!(log.iter().any(|c| c.bucket == 1 && c.bag == ari_bag));
    assert!(log.iter().any(|c| c.bucket == 0 && c.bag == BagId::Entity(net)));
}

/// Heavy loss and reordering, server and client writes interleaved, a late joiner and an entity deleted on the
/// way: in the end every client holds exactly the server's replicated state.
#[test]
fn state_converges_under_loss_and_reordering() {
    let mut w = World::new(Config::default());
    w.loss = 0.2;
    w.reorder = true;
    let (a, b) = (w.add(cfg("alice", "")), w.add(cfg("bob", "")));
    w.run(60);
    let alice = BagId::Player(id(&w, a));
    let cars: Vec<NetId> = (0..8).map(|i| w.server.create_entity(net_kind::VEHICLE, 7, [i as f64, 0.0, 0.0], w.now).unwrap()).collect();
    let mut late = None;
    for round in 0..120i64 {
        w.server.set_state(0, BagId::Global, "tick", int(round), true).unwrap();
        let car = cars[round as usize % cars.len()];
        if w.server.net.get(car).is_some() {
            w.server.set_state(0, BagId::Entity(car), "speed", int(round * 3), true).unwrap();
        }
        write(&mut w, a, alice, "score", int(round));
        if round == 40 {
            late = Some(w.add(cfg("late", "")));
        }
        if round == 70 {
            w.server.delete_entity(cars[3], w.now);
        }
        w.run(1);
    }
    w.loss = 0.0;
    w.run(200);
    let late = late.unwrap();
    for ci in [a, b, late] {
        let v = view(&w.clients[ci]);
        assert_eq!(v.get(BagId::Global, "tick").cloned(), int(119), "client {ci}");
        assert_eq!(v.get(alice, "score").cloned(), on_server(&w, 0, alice, "score"), "client {ci}");
        assert!(on_server(&w, 0, alice, "score").is_some());
        for car in &cars {
            assert_eq!(v.get(BagId::Entity(*car), "speed").cloned(), on_server(&w, 0, BagId::Entity(*car), "speed"), "client {ci} {car}");
        }
    }
    assert_eq!(on_server(&w, 0, BagId::Entity(cars[3]), "speed"), None);
}

/// A table with a vector in it, `bytes` or a little more on the wire.
fn table(n: i64, bytes: usize) -> Option<Value> {
    let rows = (0..bytes as i64 / 100).map(|i| (Arg::Int(i + 1), Arg::Str(vec![b'a' + ((n + i) % 26) as u8; 98]))).collect();
    let v = Value::packed(Arg::Map(vec![
        (Arg::Str(b"n".to_vec()), Arg::Int(n)),
        (Arg::Str(b"pos".to_vec()), Arg::Vec(Vector::V3([n as f64, 2.5, -1.0]))),
        (Arg::Str(b"rows".to_vec()), Arg::Map(rows)),
    ]));
    Some(v.unwrap())
}

/// Tables larger than a packet, from the server and from a player, arrive whole and in order beside small values,
/// also for someone who joins in the middle.
#[test]
fn tables_converge_under_loss_and_reordering() {
    let mut w = World::new(Config::default());
    w.loss = 0.2;
    w.reorder = true;
    let (a, b) = (w.add(cfg("alice", "")), w.add(cfg("bob", "")));
    w.run(60);
    let alice = BagId::Player(id(&w, a));
    let car = w.server.create_entity(net_kind::VEHICLE, 7, [0.0; 3], w.now).unwrap();
    let mut late = None;
    for round in 0..90i64 {
        // Small and large values of one key take turns: a late piece must never undo a newer value.
        let shop = if round % 3 == 0 { int(round) } else { table(round, 6000) };
        w.server.set_state(0, BagId::Global, "shop", shop, true).unwrap();
        w.server.set_state(0, BagId::Entity(car), "cargo", table(round, 900), true).unwrap();
        if round % 10 == 0 {
            write(&mut w, a, alice, "inventory", table(round, 3000));
        }
        if round == 40 {
            late = Some(w.add(cfg("late", "")));
        }
        w.run(6);
    }
    w.loss = 0.0;
    w.run(300);
    assert_eq!(on_server(&w, 0, alice, "inventory"), table(80, 3000));
    for ci in [a, b, late.unwrap()] {
        assert_eq!(seen(&w, ci, BagId::Global, "shop"), table(89, 6000), "client {ci}");
        assert_eq!(seen(&w, ci, BagId::Entity(car), "cargo"), table(89, 900), "client {ci}");
        assert_eq!(seen(&w, ci, alice, "inventory"), table(80, 3000), "client {ci}");
    }
}

/// Everyone gets a copy of what a player writes, so large values have a budget of their own.
#[test]
fn large_client_writes_have_a_byte_budget() {
    let mut w = World::new(Config::default());
    let a = w.add(cfg("alice", ""));
    w.run(60);
    let alice = BagId::Player(id(&w, a));
    for i in 0..60 {
        write(&mut w, a, alice, "t", table(i, 7000));
        w.run(1);
    }
    w.run(700);
    let refused = refusals(&w.clients[a]);
    assert!((5..=50).contains(&refused.len()) && refused.iter().all(|r| r.2 == state_refuse::RATE), "{refused:?}");
    // The writer's own copy falls back to what the server holds, and it can write again later.
    assert_eq!(seen(&w, a, alice, "t"), on_server(&w, 0, alice, "t"));
    write(&mut w, a, alice, "t", table(99, 7000));
    w.run(100);
    assert_eq!(on_server(&w, 0, alice, "t"), table(99, 7000));
}

/// What a player's own game wrote stays counted against it when it changes routing bucket.
#[test]
fn a_bucket_move_does_not_refill_a_players_share_of_its_bag() {
    let mut w = World::new(Config::default());
    let a = w.add(cfg("alice", ""));
    w.run(60);
    for bucket in 1..=4u8 {
        let alice = BagId::Player(id(&w, a));
        for i in 0..3 {
            write(&mut w, a, alice, &format!("k{bucket}{i}"), table(i, 7000));
            w.run(120);
        }
        let alice = id(&w, a);
        assert!(w.server.set_player_bucket(alice, bucket, w.now));
        w.run(120);
    }
    let alice = BagId::Player(id(&w, a));
    let held = (1..=4).flat_map(|b| (0..3).map(move |i| format!("k{b}{i}"))).filter(|k| on_server(&w, 4, alice, k).is_some()).count();
    assert_eq!(held, 2, "16 KiB of 7 KiB values");
    w.server.set_state(4, alice, "job", table(1, 7000), true).unwrap();
}

/// A build of an older protocol (2: state bags without identity proofs; 1: network ids without state bags; 0: SixM
/// 0.0.91) is refused in its own version with a reason it can show, and never admitted.
#[test]
fn older_protocol_builds_are_refused_cleanly() {
    let mut w = World::new(Config::default());
    for old in (0..PROTO).rev() {
        let hello = Packet {
            header: Default::default(),
            events: vec![],
            msg: Message::Hello { name: "old".into(), password_hash: [0; 32], version: [0, 0, 91], exe_sha256: [7; 32] },
        };
        let mut bytes = hello.encode().unwrap();
        bytes[4..6].copy_from_slice(&old.to_le_bytes());
        assert!(Packet::decode(&bytes).is_err(), "never read as a current packet");
        let m = Packet::decode_mismatched(&bytes).unwrap();
        let Message::Hello { version, .. } = m.msg else { unreachable!() };
        let answer = w.server.refuse_mismatched(addr(60), m.proto, version).unwrap();
        assert_eq!(Packet::peek_proto(&answer), Ok(old));
        let Message::Refuse { reason, text } = Packet::decode_mismatched(&answer).unwrap().msg else { panic!() };
        assert_eq!(reason, RefuseReason::WrongVersion);
        assert!(text.contains(&format!("protocol {PROTO}")) && text.contains(&format!("protocol {old}")), "{text}");
    }
    assert_eq!(w.server.player_count(), 0);
    // A state event, identity challenge, stream event or script event from a newer build is unknown to an older
    // decoder: never sent across versions. Protocol 29 refuses protocols 0-28 (11: boats, aircraft and trains; 12:
    // interiors; 13: animations; 14 and 16 skipped; 15: synced sounds; 17: wanted levels; 18: explosions and fire;
    // 19: client mod reports; 20: snapshot deltas; 21: latent events; 22: a Welcome for up to 48 players;
    // 23: the bulk lane; 24: cover, seats and weapon attachments; 25: vehicle lights and guns on the back; 26: pickups;
    // 27: encrypted sessions; 28: replicated convars; 29: the player's game host; 30: up to 128 players, 32 reliable
    // events in flight; 31: server scripts control players; 32: vectors in events, tables in state bags; 38: cars' damage,
    // parts, plates and fuel; 39: files at another address, join cards).
    assert_eq!(PROTO, 39);
}
