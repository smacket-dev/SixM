//! SixM v0.2: network entities against the mock game: which copies it has, where they go, who moves them, and what
//! this player's own ones report.

use std::cell::RefCell;
use std::rc::Rc;

use revived_net::proto::{
    ext_bits, net_kind, veh_class, BagId, EntityWrite, Event, NetId, PlayerState, Value, VehicleExt, VehicleState, HEALTH_UNKNOWN,
};
use revived_net::proto::resource::{self, FileList};
use revived_net::LinkEvent;
use sixm_lua_client::{ClientScripts, Entity, EntityKind, Feature, Limits, MockHost, Motion, RemoteVehicle, LOCAL_PED, MAKES_PER_FRAME, MAX_NET_ENTITIES_SHOWN, REMOVES_PER_FRAME};

const CAR: u64 = 0x0000_0002_8888_0002;
const PED: u64 = 0x0000_0003_9999_0003;
const BOX: u64 = 0x0000_0001_7777_0001;
/// This player, and another one.
const ME: u8 = 1;
const BOB: u8 = 2;
/// The server's clock runs this far ahead of the game's.
const SERVER_US: u64 = 77_000_000;

struct Game {
    c: ClientScripts,
    host: Rc<RefCell<MockHost>>,
    now: u64,
    writes: Vec<EntityWrite>,
    sent: Vec<Event>,
}

fn id(index: u16) -> NetId {
    NetId { index, gen: 1 }
}

impl Game {
    fn new() -> Self {
        let mut m = MockHost { player: Some(PlayerState::default()), ..Default::default() };
        m.models.insert(BOX, EntityKind::Object);
        m.models.insert(PED, EntityKind::Ped);
        m.models.insert(CAR, EntityKind::Vehicle);
        let host = Rc::new(RefCell::new(m));
        let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
        c.on_link_event(&LinkEvent::Joined { player_id: ME, players: vec![(BOB, "bob".into())] });
        Game { c, host, now: 1_000, writes: Vec::new(), sent: Vec::new() }
    }

    fn ev(&mut self, ev: Event) {
        self.c.on_link_event(&LinkEvent::Event(ev));
    }

    fn spawn(&mut self, net: NetId, owner: u8, kind: u8, model: u64, x: f32) {
        self.ev(Event::NetSpawn { net, owner, epoch: 1, req: 0, kind, model: model as u32, pos: [x, 0.0, 0.0] });
    }

    fn car(&mut self, net: NetId, owner: u8, x: f32) {
        self.spawn(net, owner, net_kind::VEHICLE, CAR, x);
        if owner == ME {
            self.relay(EntityWrite { health: HEALTH_UNKNOWN, ..write(net, 1, f64::from(x)) });
        }
    }

    fn owner(&mut self, net: NetId, owner: u8, epoch: u16) {
        self.ev(Event::NetOwner { net, owner, epoch });
    }

    /// The server passes on (or makes) a write, now.
    fn relay(&mut self, w: EntityWrite) {
        self.c.on_link_event(&LinkEvent::Entities { server_time_us: SERVER_US + self.now * 1000, writes: vec![w] });
    }

    fn step(&mut self) {
        self.now += 50;
        self.sent.extend(self.c.tick(self.now));
        self.writes.extend(self.c.take_entity_writes());
    }

    fn run(&mut self, ms: u64) {
        for _ in 0..ms / 50 {
            self.step();
        }
    }

    fn handle(&self, net: NetId) -> Option<Entity> {
        self.c.network_entity(net)
    }

    fn x(&self, net: NetId) -> f64 {
        self.host.borrow().entities[&self.handle(net).expect("shown")].pos[0]
    }

    fn at(&mut self, x: f64) {
        self.host.borrow_mut().player.as_mut().unwrap().pos = [x, 0.0, 0.0];
    }

    /// This player gets into the driver's seat of `net`, or out.
    fn drive(&mut self, net: Option<NetId>) {
        let e = net.map_or(0, |n| self.handle(n).unwrap());
        let mut h = self.host.borrow_mut();
        h.local_vehicle = e;
        let pos = h.entities.get(&e).map_or([0.0; 3], |i| i.pos);
        h.player.as_mut().unwrap().set_vehicle((e != 0).then(|| VehicleState { model: CAR as u32, seat: 0, pos, rot: [0.0, 0.0, 0.0, 1.0], ..Default::default() }));
    }

    /// This game's physics moves one.
    fn push(&mut self, net: NetId, x: f64) {
        let e = self.handle(net).unwrap();
        self.host.borrow_mut().entities.get_mut(&e).unwrap().pos[0] = x;
    }

    fn script(&mut self, name: &str, file: &str, code: &str) {
        let files = [(file.to_string(), code.as_bytes().to_vec())];
        let list = FileList::of(&files).encode();
        self.ev(Event::ResourceStart { name: name.into(), list: resource::digest(&list), size: list.len() as u32, more: false });
        for blob in [&list, &files[0].1] {
            for ev in resource::split(blob) {
                self.ev(ev);
            }
        }
    }

    fn log(&mut self) -> String {
        self.c.take_log().join("\n")
    }
}

fn write(net: NetId, epoch: u16, x: f64) -> EntityWrite {
    EntityWrite { net, epoch, pos: [x, 0.0, 0.0], rot: [0.0, 0.0, 0.0, 1.0], vel: [0.0; 3], health: 900 }
}

#[test]
fn each_kind_appears_near_the_player_and_goes_with_its_id() {
    let mut g = Game::new();
    g.car(id(1), BOB, 5.0);
    g.spawn(id(2), BOB, net_kind::PED, PED, 6.0);
    g.spawn(id(3), BOB, net_kind::OBJECT, BOX, 7.0);
    g.run(500);
    let kinds: Vec<_> = [1, 2, 3].map(|i| g.host.borrow().entities[&g.handle(id(i)).unwrap()].kind).into();
    assert_eq!(kinds, [EntityKind::Vehicle, EntityKind::Ped, EntityKind::Object]);
    assert_eq!(g.c.network_entities(), (3, 3));
    assert_eq!(g.host.borrow().released.len(), 3, "models are let go once their copies stand");
    g.ev(Event::NetDelete { net: id(2) });
    assert!(g.handle(id(2)).is_none(), "unbound at once");
    g.run(100);
    assert_eq!(g.host.borrow().entities.len(), 2);
    g.c.on_link_event(&LinkEvent::Closed(revived_net::CloseReason::Silent));
    assert!(g.host.borrow().entities.is_empty());
}

#[test]
fn a_copy_follows_its_owner_smoothly_and_takes_no_other_players_word() {
    let mut g = Game::new();
    g.car(id(1), BOB, 0.0);
    g.run(200);
    // 10 m/s, a write every 100 ms, every third lost.
    let mut last = 0.0f64;
    let mut worst = 0.0f64;
    for i in 0..60u64 {
        let x = i as f64 * 0.5;
        if i % 2 == 0 && i % 3 != 0 {
            g.relay(EntityWrite { vel: [10.0, 0.0, 0.0], ..write(id(1), 1, x) });
        }
        g.step();
        let now = g.x(id(1));
        if i > 20 {
            worst = worst.max((now - last - 0.5).abs());
            assert!((x - now).abs() < 3.5, "{x} shown at {now}");
        }
        last = now;
    }
    assert!(worst < 0.3, "a step was {worst} m off");
    assert_eq!(g.host.borrow().entities.values().next().unwrap().health, 900);
    // It stops, then a write of an old epoch and one for another generation change nothing.
    g.relay(write(id(1), 1, 40.0));
    g.run(1_500);
    assert_eq!(g.x(id(1)), 40.0);
    g.relay(write(id(1), 9, 1.0));
    g.relay(EntityWrite { net: NetId { index: 1, gen: 2 }, ..write(id(1), 1, 1.0) });
    g.run(500);
    assert_eq!(g.x(id(1)), 40.0);
    // A script moves it far away: no gliding there.
    g.relay(EntityWrite { health: HEALTH_UNKNOWN, ..write(id(1), 1, 200.0) });
    g.run(250);
    assert_eq!(g.x(id(1)), 200.0);
    assert_eq!(g.host.borrow().entities.values().next().unwrap().health, 900, "a health nobody knows changes none");
    assert!(g.writes.is_empty(), "nothing here is this player's to report");
}

#[test]
fn a_late_joiners_copy_stands_where_the_newest_write_put_it() {
    let mut g = Game::new();
    g.car(id(1), BOB, 5.0);
    let rot = Motion::still([0.0; 3], 90.0).rot;
    g.relay(EntityWrite { rot, ..write(id(1), 1, 25.0) });
    g.run(200);
    let e = g.host.borrow().entities[&g.handle(id(1)).unwrap()];
    assert_eq!((e.pos[0], e.heading.round()), (25.0, 90.0));
}

#[test]
fn a_reused_slot_gets_a_new_copy_and_the_old_ones_words_dont_reach_it() {
    let mut g = Game::new();
    g.car(id(1), BOB, 5.0);
    g.run(200);
    let old = g.handle(id(1)).unwrap();
    g.relay(write(id(1), 1, 6.0));
    let late = write(id(1), 1, 9.0);
    // The delete got lost with an old session; the slot's next entity is a prop.
    let next = NetId { index: 1, gen: 2 };
    g.spawn(next, BOB, net_kind::OBJECT, BOX, 50.0);
    assert!(g.handle(id(1)).is_none());
    g.relay(late);
    g.run(300);
    assert_ne!(g.handle(next), Some(old));
    assert_eq!(g.x(next), 50.0);
    assert_eq!(g.host.borrow().entities.len(), 1);
}

/// `SetPlayerRoutingBucket`: every entity goes and the new bucket's come, one of them under the very same id.
#[test]
fn another_bucket_may_use_the_same_id_for_something_else() {
    let mut g = Game::new();
    g.car(id(1), BOB, 5.0);
    g.relay(write(id(1), 1, 6.0));
    g.run(300);
    g.ev(Event::StateSet { bag: BagId::Entity(id(1)), key: "fuel".into(), rev: 1, value: Some(Value::Int(9)) });
    let late = LinkEvent::Entities { server_time_us: SERVER_US + 900_000, writes: vec![write(id(1), 1, 66.0)] };
    g.ev(Event::NetDelete { net: id(1) });
    g.spawn(id(1), BOB, net_kind::OBJECT, BOX, 20.0);
    g.c.on_link_event(&late);
    g.run(300);
    let all: Vec<_> = g.host.borrow().entities.values().map(|e| (e.kind, e.pos[0])).collect();
    assert_eq!(all, [(EntityKind::Object, 20.0)]);
    assert!(g.c.state().keys(BagId::Entity(id(1))).is_empty());
}

#[test]
fn a_delete_while_the_model_loads_leaves_nothing_behind() {
    let mut g = Game::new();
    g.car(id(1), BOB, 5.0);
    g.step();
    assert!(g.host.borrow().requested.contains(&CAR));
    g.ev(Event::NetDelete { net: id(1) });
    g.run(500);
    assert!(g.host.borrow().entities.is_empty());
    assert_eq!(g.host.borrow().released, [CAR]);
}

#[test]
fn a_model_this_game_lacks_is_noted_once_and_holds_up_nothing() {
    let mut g = Game::new();
    for i in 1..=5 {
        g.spawn(id(i), BOB, net_kind::VEHICLE, 0xBAD, 1.0);
    }
    // A ped's model on a vehicle is none either.
    g.spawn(id(6), BOB, net_kind::VEHICLE, PED, 1.0);
    g.car(id(7), BOB, 5.0);
    g.run(2_000);
    assert_eq!(g.c.network_entities(), (7, 1));
    let log = g.log();
    assert_eq!(log.matches("0xbad is no vehicle").count(), 1, "{log}");
    assert_eq!(log.matches("0x99990003 is no vehicle").count(), 1, "{log}");
}

#[test]
fn a_game_that_cant_make_entities_says_so_once_and_keeps_the_rest_going() {
    let mut g = Game::new();
    g.host.borrow_mut().off.insert(Feature::Spawning, "bytes differ".into());
    g.car(id(1), ME, 5.0);
    g.run(1_000);
    assert!(g.host.borrow().entities.is_empty() && g.writes.is_empty());
    assert_eq!(g.log().matches("bytes differ").count(), 1);
}

#[test]
fn many_at_once_come_and_go_a_few_a_frame_nearest_first() {
    let mut g = Game::new();
    for i in 1..=200u16 {
        g.car(id(i), BOB, f32::from(i));
    }
    g.car(id(500), BOB, 400.0);
    g.run(200);
    assert!(g.handle(id(1)).is_some() && g.handle(id(100)).is_none());
    g.run(10_000);
    assert_eq!(g.c.network_entities(), (201, MAX_NET_ENTITIES_SHOWN));
    assert!(g.handle(id(128)).is_some() && g.handle(id(129)).is_none());
    let made = g.host.borrow().next_handle;
    g.run(2_000);
    assert_eq!(g.host.borrow().next_handle, made, "nothing swaps places at the limit");
    // Far away: they all go, and the one there comes.
    g.at(700.0);
    g.run(10_000);
    assert_eq!(g.host.borrow().entities.len(), 1);
    assert!(g.handle(id(500)).is_some());
    let most = g.host.borrow().churn_max;
    assert!(most.0 <= MAKES_PER_FRAME && most.1 <= REMOVES_PER_FRAME, "{most:?}");
}

#[test]
fn a_dead_or_loading_player_keeps_what_is_there() {
    let mut g = Game::new();
    g.car(id(1), BOB, 5.0);
    g.run(200);
    let p = g.host.borrow_mut().player.take();
    g.car(id(2), BOB, 5.0);
    g.run(500);
    assert!(g.handle(id(1)).is_some() && g.handle(id(2)).is_none());
    g.host.borrow_mut().player = p;
    g.run(200);
    assert!(g.handle(id(2)).is_some());
}

#[test]
fn an_owner_reports_moves_repeats_the_last_one_and_then_rests() {
    let mut g = Game::new();
    g.car(id(1), ME, 5.0);
    g.run(200);
    assert_eq!(g.writes[0].pos[0], 5.0);
    assert_eq!((g.writes[0].net, g.writes[0].epoch, g.writes[0].health), (id(1), 1, 1000));
    g.run(3_000);
    g.writes.clear();
    for i in 0..20 {
        g.push(id(1), 5.0 + f64::from(i) * 0.5);
        g.step();
    }
    let n = g.writes.len();
    assert!((9..=11).contains(&n), "10 a second while it moves, not {n}");
    g.writes.clear();
    g.run(3_000);
    assert!((4..=7).contains(&g.writes.len()), "a stop is repeated: {}", g.writes.len());
    assert!(g.writes.iter().all(|w| w.pos[0] == 14.5));
    g.writes.clear();
    g.run(20_000);
    assert!((3..=5).contains(&g.writes.len()), "one at rest is mentioned now and then: {}", g.writes.len());
}

#[test]
fn a_script_on_the_server_moves_the_owners_copy() {
    let mut g = Game::new();
    // CreateVehicle with a heading: the spawn has none, the server's first write does.
    g.spawn(id(1), ME, net_kind::VEHICLE, CAR, 5.0);
    g.run(200);
    assert!(g.writes.is_empty(), "it doesn't know yet which way the car faces");
    let rot = Motion::still([0.0; 3], 90.0).rot;
    let first = EntityWrite { rot, health: HEALTH_UNKNOWN, ..write(id(1), 1, 5.0) };
    g.relay(first);
    g.step();
    let e = g.host.borrow().entities[&g.handle(id(1)).unwrap()];
    assert_eq!((e.pos[0], e.heading.round(), e.health), (5.0, 90.0, 1000));
    // It drives off; the server repeats the move because no write showed it yet: it isn't pulled back.
    g.push(id(1), 6.0);
    g.relay(first);
    g.step();
    assert_eq!(g.x(id(1)), 6.0);
    // SetEntityCoords, a while later.
    g.run(1_000);
    g.writes.clear();
    g.relay(write(id(1), 1, 80.0));
    g.step();
    assert_eq!(g.x(id(1)), 80.0);
    assert_eq!(g.writes[0].pos[0], 80.0, "the server hears it at once");
}

#[test]
fn an_owner_change_in_mid_drive_moves_it_neither_back_nor_away() {
    let mut g = Game::new();
    g.car(id(1), BOB, 0.0);
    g.run(200);
    for i in 0..20 {
        g.relay(EntityWrite { vel: [10.0, 0.0, 0.0], ..write(id(1), 1, f64::from(i) * 0.5) });
        g.step();
    }
    // This player takes the wheel (bob rides along); until the server says so nobody moves it but this game.
    g.drive(Some(id(1)));
    let start = g.x(id(1));
    for i in 0..6 {
        g.push(id(1), start + f64::from(i));
        g.relay(write(id(1), 1, 9.5));
        g.step();
        assert_eq!(g.x(id(1)), start + f64::from(i));
    }
    assert!(g.writes.is_empty(), "not its owner yet");
    g.owner(id(1), ME, 2);
    g.step();
    assert_eq!((g.writes[0].epoch, g.writes[0].pos[0]), (2, start + 5.0));
    // Bob's last writes and the server's memory of where bob had it come late.
    g.relay(write(id(1), 1, 9.5));
    g.relay(write(id(1), 2, 9.5));
    g.step();
    assert_eq!(g.x(id(1)), start + 5.0);
    // Bob gets it back: it goes on from here to where bob has it, without a jump.
    g.drive(None);
    g.owner(id(1), BOB, 3);
    g.writes.clear();
    g.step();
    let mut last = g.x(id(1));
    assert_eq!(last, start + 5.0);
    for i in 0..40 {
        g.relay(write(id(1), 3, start + 5.0 + f64::from(i) * 0.25));
        g.step();
        assert!((g.x(id(1)) - last).abs() < 1.5, "{i}: {last} to {}", g.x(id(1)));
        last = g.x(id(1));
    }
    assert!((last - (start + 5.0 + 39.0 * 0.25)).abs() < 1.5);
    assert!(g.writes.is_empty());
}

#[test]
fn a_player_in_a_removed_vehicle_gets_out_first() {
    let mut g = Game::new();
    g.car(id(1), ME, 5.0);
    g.run(200);
    let e = g.handle(id(1)).unwrap();
    g.drive(Some(id(1)));
    g.ev(Event::NetDelete { net: id(1) });
    g.step();
    assert_eq!(g.host.borrow().left, [(LOCAL_PED, e)]);
    assert!(g.host.borrow().entities.contains_key(&e), "not from under them");
    g.step();
    assert!(g.host.borrow().entities.is_empty());
    // A game that can't get them out doesn't keep it forever.
    g.car(id(2), ME, 5.0);
    g.run(200);
    g.host.borrow_mut().off.insert(Feature::EnterVehicle, "bytes differ".into());
    g.drive(Some(id(2)));
    g.ev(Event::NetDelete { net: id(2) });
    g.run(1_000);
    assert_eq!(g.host.borrow().entities.len(), 1);
    g.run(1_500);
    assert!(g.host.borrow().entities.is_empty());
}

#[test]
fn the_vehicle_a_player_rides_stays_whatever_the_server_thinks_of_its_place() {
    let mut g = Game::new();
    g.car(id(1), BOB, 5.0);
    g.run(200);
    g.drive(Some(id(1)));
    g.at(900.0);
    g.push(id(1), 900.0);
    g.run(1_000);
    assert!(g.handle(id(1)).is_some());
    assert_eq!(g.x(id(1)), 900.0);
}

#[test]
fn another_player_at_the_wheel_is_shown_in_the_network_vehicle() {
    let mut g = Game::new();
    g.car(id(1), ME, 5.0);
    g.car(id(2), ME, 9.0);
    g.run(200);
    let bob = |x: f64, seat: u8, v: f32| RemoteVehicle { player: BOB, model: CAR as u32, seat, pos: [x, 0.0, 0.0], vel: [v, 0.0, 0.0] };
    // A passenger drives nothing, nor does a driver of some other car out in the street.
    g.c.set_remote_vehicles(vec![bob(5.0, 1, 0.0)]);
    g.step();
    assert!(g.host.borrow().net_drivers.is_empty());
    g.c.set_remote_vehicles(vec![bob(60.0, 0, 0.0)]);
    g.step();
    assert!(g.host.borrow().net_drivers.is_empty());
    // Nor one going past at speed.
    g.c.set_remote_vehicles(vec![bob(5.5, 0, 10.0)]);
    g.step();
    assert!(g.host.borrow().net_drivers.is_empty());
    // Bob takes the wheel, and the server makes them the owner a moment later.
    g.c.set_remote_vehicles(vec![bob(5.5, 0, 0.0)]);
    g.step();
    let e = g.handle(id(1)).unwrap();
    assert_eq!(g.host.borrow().net_drivers.get(&BOB), Some(&e));
    g.owner(id(1), BOB, 2);
    for i in 0..100 {
        let x = 5.5 + f64::from(i) * 0.5;
        g.c.set_remote_vehicles(vec![bob(x, 0, 10.0)]);
        g.push(id(1), x);
        g.relay(write(id(1), 2, x - 1.0));
        g.step();
        assert_eq!(g.host.borrow().net_drivers.get(&BOB), Some(&e));
        assert!(g.host.borrow().following.contains_key(&e), "for a game that doesn't show bob at the wheel");
    }
    // Out again: it follows bob's writes.
    g.c.set_remote_vehicles(Vec::new());
    g.relay(write(id(1), 2, 56.0));
    g.run(2_000);
    assert!(g.host.borrow().net_drivers.is_empty());
    assert_eq!(g.x(id(1)), 56.0);
}

/// A copy of a traffic car next to a network vehicle of the same model: its driver never becomes the owner.
#[test]
fn a_traffic_car_beside_a_network_vehicle_is_not_taken_for_it_for_long() {
    let mut g = Game::new();
    g.car(id(1), ME, 5.0);
    g.run(200);
    let bob = RemoteVehicle { player: BOB, model: CAR as u32, seat: 0, pos: [7.0, 0.0, 0.0], vel: [0.0; 3] };
    g.c.set_remote_vehicles(vec![bob]);
    g.step();
    assert_eq!(g.host.borrow().net_drivers.len(), 1);
    g.run(3_100);
    assert!(g.host.borrow().net_drivers.is_empty());
    g.run(5_000);
    assert!(g.host.borrow().net_drivers.is_empty(), "and stays that way");
}

#[test]
fn nobody_else_is_put_at_the_wheel_of_the_car_this_player_drives() {
    let mut g = Game::new();
    g.car(id(1), ME, 5.0);
    g.car(id(2), ME, 60.0);
    g.run(200);
    g.drive(Some(id(1)));
    let bob = |x: f64, v: f32| RemoteVehicle { player: BOB, model: CAR as u32, seat: 0, pos: [x, 0.0, 0.0], vel: [v, 0.0, 0.0] };
    g.c.set_remote_vehicles(vec![bob(5.5, 0.0)]);
    g.step();
    assert!(g.host.borrow().net_drivers.is_empty());
    // Nor in a parked one he only drives past.
    g.c.set_remote_vehicles(vec![bob(61.0, 20.0)]);
    g.step();
    assert!(g.host.borrow().net_drivers.is_empty());
}

#[test]
fn a_write_no_game_could_take_is_left_out() {
    let mut g = Game::new();
    g.car(id(1), BOB, 5.0);
    g.run(500);
    for (pos, vel) in [([1e300, 0.0, 0.0], [0.0; 3]), ([5.0, 0.0, 0.0], [3e38, 0.0, 0.0])] {
        g.relay(EntityWrite { pos, vel, ..write(id(1), 1, 5.0) });
        g.run(300);
        assert!(g.host.borrow().following.values().all(|m| m.pos[0] < 6.0 && m.vel[0] == 0.0), "{:?}", g.host.borrow().following);
    }
}

#[test]
fn what_the_game_loses_comes_back() {
    let mut g = Game::new();
    g.car(id(1), BOB, 5.0);
    g.run(200);
    let e = g.handle(id(1)).unwrap();
    g.host.borrow_mut().entities.clear();
    g.run(4_000);
    assert_eq!(g.handle(id(1)), Some(e), "a hiccup is no loss");
    g.run(8_000);
    assert!(g.handle(id(1)).is_some_and(|n| n != e));
    assert_eq!(g.host.borrow().entities.len(), 1);
}

#[test]
fn vehicle_state_goes_from_its_owner_to_everyone_and_to_the_next_owner() {
    let mut g = Game::new();
    g.car(id(1), ME, 5.0);
    g.run(500);
    let mine = |g: &Game| g.sent.iter().filter(|e| matches!(e, Event::NetVehicle { .. })).cloned().collect::<Vec<_>>();
    assert_eq!(mine(&g), [Event::NetVehicle { net: id(1), epoch: 1, class: veh_class::CAR, ext: VehicleExt::default(), engine: NetId::NONE }]);
    let e = g.handle(id(1)).unwrap();
    g.host.borrow_mut().vehicle_states.get_mut(&e).unwrap().1.set(ext_bits::ENGINE_ON, true);
    g.run(500);
    let Some(Event::NetVehicle { ext, .. }) = mine(&g).get(1).cloned() else { panic!("{:?}", mine(&g)) };
    assert!(ext.has(ext_bits::ENGINE_ON) && mine(&g).len() == 2);
    // Bob's now; what bob says is shown, and this game says nothing more.
    g.owner(id(1), BOB, 2);
    g.ev(Event::NetVehicle { net: id(1), epoch: 2, class: veh_class::CAR, ext: VehicleExt::default(), engine: NetId::NONE });
    g.run(500);
    assert!(!g.host.borrow().vehicle_states[&e].1.has(ext_bits::ENGINE_ON));
    // A script turns it on while bob has it; the next owner carries on with that.
    g.ev(Event::NetVehicle { net: id(1), epoch: 2, class: veh_class::CAR, ext, engine: NetId::NONE });
    g.owner(id(1), ME, 3);
    g.run(1_000);
    assert!(g.host.borrow().vehicle_states[&e].1.has(ext_bits::ENGINE_ON));
    assert_eq!(mine(&g).len(), 2);
}

const SHOP: &str = r#"
AddStateBagChangeHandler('fuel', nil, function(bag, key, value)
    print('changed', bag, key, value, GetEntityFromStateBagName(bag) == NetToVeh(tonumber(bag:match('%d+'))))
end)
RegisterCommand('look', function(_, a)
    local net = tonumber(a[1])
    local v = NetworkGetEntityFromNetworkId(net)
    print('look', NetworkDoesNetworkIdExist(net), NetworkDoesEntityExistWithNetworkId(net), DoesEntityExist(v), GetEntityType(v),
        VehToNet(v) == net, NetworkGetEntityIsNetworked(v), NetworkGetEntityOwner(v), NetworkHasControlOfEntity(v), NetworkRequestControlOfEntity(v))
end)
RegisterCommand('fuel', function(_, a)
    local s = Entity(NetToVeh(tonumber(a[1]))).state
    local ok = pcall(function() s:set('fuel', tonumber(a[2]), a[3] ~= 'here') end)
    print('fuel', ok, s.fuel)
end)
RegisterCommand('del', function(_, a) DeleteEntity(NetToVeh(tonumber(a[1]))) end)
RegisterCommand('own', function()
    print('own', NetworkGetEntityOwner(PlayerPedId()), PedToNet(PlayerPedId()), NetToPed(2) ~= 0, NetToPed(77), pcall(Entity, PlayerPedId()))
end)
"#;

#[test]
fn scripts_go_between_ids_and_handles_and_use_entity_state() {
    let mut g = Game::new();
    g.script("shop", "shop.lua", SHOP);
    let (a, b) = (id(1), id(2));
    g.car(a, ME, 5.0);
    g.car(b, BOB, 9.0);
    g.car(id(3), BOB, 9_000.0);
    g.run(300);
    g.log();
    let cmd = |g: &mut Game, line: &str| {
        assert!(g.c.run_command(line), "{line}");
        g.run(100);
        g.log()
    };
    let [na, nb, nc] = [a, b, id(3)].map(|n| n.to_script());
    assert_eq!(cmd(&mut g, &format!("look {na}")), "[shop] look\ttrue\ttrue\ttrue\t2\ttrue\ttrue\t1\ttrue\ttrue");
    assert_eq!(cmd(&mut g, &format!("look {nb}")), "[shop] look\ttrue\ttrue\ttrue\t2\ttrue\ttrue\t2\tfalse\tfalse");
    assert_eq!(cmd(&mut g, &format!("look {nc}")), "[shop] look\ttrue\tfalse\tfalse\t0\tfalse\tfalse\t-1\tfalse\tfalse");
    // Its owner writes for everyone, others for themselves.
    g.sent.clear();
    assert_eq!(cmd(&mut g, &format!("fuel {na} 40")), format!("[shop] fuel\ttrue\t40\n[shop] changed\tentity:{na}\tfuel\t40\ttrue"));
    assert!(g.sent.contains(&Event::StateWrite { bag: BagId::Entity(a), key: "fuel".into(), value: Some(Value::Int(40)) }));
    assert_eq!(cmd(&mut g, &format!("fuel {nb} 40")), "[shop] fuel\tfalse\tnil");
    g.ev(Event::StateSet { bag: BagId::Entity(b), key: "fuel".into(), rev: 7, value: Some(Value::Int(7)) });
    assert_eq!(g.log(), format!("[shop] changed\tentity:{nb}\tfuel\t7\ttrue"));
    g.sent.clear();
    assert!(cmd(&mut g, &format!("fuel {nb} 8 here")).starts_with("[shop] fuel\ttrue\t8"));
    assert!(!g.sent.iter().any(|e| matches!(e, Event::StateWrite { .. })));
    // The owner deletes through the server; another player's stays.
    cmd(&mut g, &format!("del {na}"));
    assert!(g.sent.contains(&Event::NetDelete { net: a }) && g.handle(a).is_some());
    assert!(cmd(&mut g, &format!("del {nb}")).contains("another player owns"));
    assert_eq!(g.host.borrow().entities.len(), 2);
    assert!(cmd(&mut g, "own").starts_with("[shop] own\t1\t1\ttrue\t0\tfalse"));
    // A new entity under the same id starts with nothing.
    g.ev(Event::NetDelete { net: b });
    g.car(b, BOB, 9.0);
    g.run(300);
    g.log();
    assert_eq!(cmd(&mut g, &format!("fuel {nb} 1")), "[shop] fuel\tfalse\tnil");
}

#[test]
fn javascript_reads_and_writes_entity_state_too() {
    let mut g = Game::new();
    g.script(
        "shop",
        "shop.js",
        "AddStateBagChangeHandler(null, null, (bag, key, value) => console.log('changed', bag, key, value));\n\
         RegisterCommand('fuel', (_, a) => {\n\
             const v = NetworkGetEntityFromNetworkId(Number(a[0]));\n\
             const s = Entity(v).state;\n\
             s.fuel = 12;\n\
             console.log('fuel', s.fuel, NetworkGetNetworkIdFromEntity(v) === Number(a[0]), NetworkGetEntityOwner(v));\n\
             try { Entity(0); } catch (e) { console.log(e.message); }\n\
         }, false);",
    );
    g.car(id(1), ME, 5.0);
    g.run(300);
    g.log();
    let n = id(1).to_script();
    assert!(g.c.run_command(&format!("fuel {n}")));
    let log = g.log();
    assert!(log.contains("fuel 12 true 1") && log.contains("only a network entity") && log.contains(&format!("changed entity:{n} fuel 12")), "{log}");
}

#[path = "entities/cars.rs"]
mod cars;
