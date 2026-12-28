//! SixM v0.2 (protocol 38): locks, damage, parts, plates, dents and fuel of cars over the encoded wire, under loss and
//! reordering: owners' reports, scripts' changes, late joiners, new owners, other routing buckets, and refused ones.

use super::*;
use revived_net::netview::{NetView, PlayerCar};
use revived_net::proto::car::{CarRef, Change, Condition, Dents, Plate, Sheet, MAX_DENTS};
use revived_net::proto::{net_kind, NetId, VehicleState};
use revived_server::cars::CarEdit;

const AT: [f64; 3] = [5.0, 0.0, 10.0];

fn view(c: &Client) -> NetView {
    let mut v = NetView::default();
    for e in &c.events {
        match e {
            LinkEvent::Joined { .. } => v.clear(),
            LinkEvent::Event(ev) => {
                v.apply_event(ev);
            }
            _ => {}
        }
    }
    v
}

fn sheet(w: &World, ci: usize, net: NetId) -> Sheet {
    view(&w.clients[ci]).get(net).map(|e| e.sheet.clone()).unwrap_or_default()
}

fn held(w: &World, net: NetId) -> Sheet {
    w.server.net.get(net).unwrap().sheet().cloned().unwrap_or_default()
}

fn send(w: &mut World, ci: usize, ev: Event) {
    w.clients[ci].link.send_event(ev);
}

fn dents(n: usize) -> Vec<u8> {
    Dents { groups: vec![1, 7], points: vec![[0.5, -1.0, 0.25]; n] }.pack().unwrap()
}

/// `n` players, a car of the first one's making, and a lossy link.
fn world(n: usize) -> (World, NetId) {
    let mut w = World::new(Config::default());
    (w.loss, w.reorder) = (0.2, true);
    for i in 0..n {
        w.add(cfg(&format!("p{i}"), ""));
    }
    w.run(40);
    send(&mut w, 0, Event::NetCreate { req: 1, kind: net_kind::VEHICLE, model: 0xCA2, pos: AT.map(|c| c as f32) });
    w.run(30);
    let net = *view(&w.clients[0]).created.get(&1).expect("made");
    (w, net)
}

fn hurt() -> Condition {
    Condition { lock: 2, doors_open: 1, doors_broken: 4, tyres: 2, windows_gone: 9, dirt: 30, body: 400, engine: 700, tank: 900, fuel: 500, capacity: 600, ..Default::default() }
}

fn whole() -> Sheet {
    Sheet { condition: Some(hurt()), parts: Some(vec![3, 9, 0xDEAD_BEEF]), plate: Some(Plate::new("SIXM 38")), dents: Some(dents(400).into()) }
}

fn report(w: &mut World, ci: usize, net: NetId, epoch: u16, rev: u16, s: &Sheet) {
    s.events(CarRef::Net { net, epoch }, [rev; 4]).into_iter().for_each(|ev| send(w, ci, ev));
}

#[test]
fn everyone_sees_a_damaged_and_tuned_car_and_so_does_who_comes_later() {
    let (mut w, net) = world(3);
    report(&mut w, 0, net, 1, 0, &whole());
    w.run(60);
    assert_eq!(held(&w, net), whole());
    for i in [1, 2] {
        assert_eq!(sheet(&w, i, net), whole(), "player {i}");
    }
    assert!(sheet(&w, 0, net).is_empty(), "the owner isn't told its own reports");
    let late = w.add(cfg("late", ""));
    w.run(60);
    assert_eq!(sheet(&w, late, net), whole());
}

#[test]
fn a_new_owner_goes_on_from_the_damage_and_the_old_one_is_no_longer_heard() {
    let (mut w, net) = world(3);
    report(&mut w, 0, net, 1, 0, &whole());
    w.run(2); // still on its way
    let bye = w.clients[0].link.bye();
    let from = w.clients[0].addr;
    w.loss = 0.0;
    w.put(None, from, bye);
    w.loss = 0.2;
    w.run(60);
    let e = w.server.net.get(net).unwrap();
    let (owner, epoch) = (e.owner, e.epoch);
    assert!(owner > 1 && epoch > 1);
    let (new, other) = if owner == 2 { (1, 2) } else { (2, 1) };
    // Whatever of it arrived, all agree, the new owner too.
    assert_eq!(sheet(&w, new, net), held(&w, net));
    assert_eq!(sheet(&w, other, net), held(&w, net));
    // The new owner wrecks it further; one who doesn't own it, or an old epoch, changes nothing.
    let worse = Sheet { condition: Some(Condition { engine: 0, ..hurt() }), ..whole() };
    report(&mut w, new, net, epoch, 0, &worse);
    report(&mut w, other, net, epoch, 0, &Sheet { condition: Some(Condition::default()), ..Default::default() });
    report(&mut w, new, net, epoch - 1, 0, &Sheet { condition: Some(Condition::default()), ..Default::default() });
    w.run(60);
    assert_eq!(held(&w, net), worse);
    assert_eq!(sheet(&w, other, net), worse);
    assert_eq!(w.server.net.stats.car_refused, 2);
}

#[test]
fn a_repair_reaches_everyone_and_a_report_from_before_it_does_not_undo_it() {
    let (mut w, net) = world(2);
    report(&mut w, 0, net, 1, 0, &whole());
    w.run(60);
    assert!(w.server.edit_car(0, net, CarEdit::Change(Change::Fix)));
    // The owner's game hasn't heard yet.
    report(&mut w, 0, net, 1, 0, &whole());
    w.run(60);
    let fixed = Sheet { condition: Some(hurt().fixed()), dents: Some(Vec::new().into()), ..whole() };
    assert_eq!(held(&w, net), fixed);
    assert_eq!(sheet(&w, 1, net), fixed);
    let sets = |i: usize| w.clients[i].events.iter().filter(|e| matches!(e, LinkEvent::Event(Event::CarSet { change: Change::Fix, rev: 1, .. }))).count();
    assert_eq!((sets(0), sets(1)), (1, 0), "only the owner's game carries it out");
    // From the new revision on it is heard again.
    report(&mut w, 0, net, 1, 1, &whole());
    w.run(60);
    assert_eq!(held(&w, net), whole());
}

#[test]
fn damage_that_crosses_a_scripts_changes_is_not_lost() {
    let (mut w, net) = world(2);
    w.loss = 0.0;
    // A fuel script that is faster than the owner's answers.
    for i in 0..40u16 {
        assert!(w.server.edit_car(0, net, CarEdit::Change(Change::Fuel(900 - i))));
        if i == 20 {
            let rev = view(&w.clients[0]).get(net).unwrap().rev[0];
            send(&mut w, 0, Event::CarCondition { net, epoch: 1, rev, condition: Condition { fuel: 1, ..hurt() } });
        }
        w.run(1);
    }
    w.run(20);
    let want = Some(Condition { fuel: 861, ..hurt() });
    assert_eq!((held(&w, net).condition, sheet(&w, 1, net).condition), (want, want));
    // Ones it never had are refused.
    send(&mut w, 0, Event::CarCondition { net, epoch: 1, rev: 41, condition: Condition::default() });
    send(&mut w, 0, Event::CarCondition { net, epoch: 1, rev: 65_500, condition: Condition::default() });
    w.run(20);
    assert_eq!(held(&w, net).condition, want);
}

#[test]
fn a_slow_owners_queue_does_not_fill_with_old_changes() {
    let (mut w, net) = world(2);
    w.loss = 1.0;
    for i in 0..100u16 {
        assert!(w.server.edit_car(0, net, CarEdit::Change(Change::Fuel(900 - i))));
        assert!(w.server.edit_car(0, net, CarEdit::Change(Change::Body(900 - i))));
        w.run(1);
    }
    w.loss = 0.0;
    let before = w.clients[0].events.len();
    w.run(60);
    let sets = w.clients[0].events[before..].iter().filter(|e| matches!(e, LinkEvent::Event(Event::CarSet { .. }))).count();
    assert!((2..140).contains(&sets), "{sets} of 200");
    assert_eq!(sheet(&w, 0, net).condition.map(|c| c.fuel), Some(801));
}

#[test]
fn who_loses_a_car_hears_what_everyone_else_knows_of_it() {
    let (mut w, net) = world(2);
    report(&mut w, 0, net, 1, 0, &whole());
    w.run(60);
    assert!(sheet(&w, 0, net).is_empty());
    assert!(w.server.set_entity_owner(net, 2));
    w.run(60);
    assert_eq!(sheet(&w, 0, net), whole());
}

#[test]
fn a_script_sets_what_nobody_reported_and_the_owner_is_told_too() {
    let (mut w, net) = world(2);
    for edit in [CarEdit::Change(Change::Lock(2)), CarEdit::Parts(vec![5, 6]), CarEdit::Plate(Plate::new("TAXI")), CarEdit::Dents(dents(3))] {
        assert!(w.server.edit_car(0, net, edit));
    }
    for bad in [CarEdit::Change(Change::Lock(200)), CarEdit::Parts(vec![6, 5]), CarEdit::Plate(Plate(*b"lower   ")), CarEdit::Dents(vec![1, 2, 3])] {
        assert!(!w.server.edit_car(0, net, bad));
    }
    assert!(!w.server.edit_car(0, NetId { index: net.index, gen: net.gen + 1 }, CarEdit::Change(Change::Fix)));
    w.run(60);
    let want = Sheet { condition: Some(Condition { lock: 2, ..Default::default() }), parts: Some(vec![5, 6]), plate: Some(Plate::new("TAXI")), dents: Some(dents(3).into()) };
    assert_eq!(sheet(&w, 0, net), want);
    assert_eq!(sheet(&w, 1, net), want);
    let rev = |i: usize| view(&w.clients[i]).get(net).unwrap().rev;
    assert_eq!((rev(0), rev(1)), ([1; 4], [1; 4]));
}

#[test]
fn a_script_change_during_an_owner_change_reaches_the_new_owner() {
    let (mut w, net) = world(2);
    report(&mut w, 0, net, 1, 0, &whole());
    w.run(60);
    assert!(w.server.edit_car(0, net, CarEdit::Change(Change::DoorOpen(1, true))));
    assert!(w.server.set_entity_owner(net, 2));
    w.run(60);
    let open = Condition { doors_open: 3, ..hurt() };
    assert_eq!(held(&w, net).condition, Some(open));
    assert_eq!(sheet(&w, 1, net).condition, Some(open));
    assert_eq!(sheet(&w, 0, net).condition, Some(open), "and the old one, which had not carried it out");
}

#[test]
fn forged_and_oversized_reports_change_nothing() {
    let (mut w, net) = world(2);
    w.loss = 0.0;
    let car = CarRef::Net { net, epoch: 1 };
    // Not of a car's shape, though each packet decodes.
    let mut odd = dents(200);
    odd[0] = 9;
    Dents::events(car, 0, &odd).into_iter().for_each(|e| send(&mut w, 0, e));
    // More than a car can have: the last part never makes a whole.
    for part in 0..15 {
        send(&mut w, 0, Event::CarDents { car, rev: 0, part, parts: 15, data: vec![1; 860] });
    }
    send(&mut w, 0, Event::CarSet { net, epoch: 1, rev: 0, change: Change::Fix }); // only the server says this
    send(&mut w, 0, Event::CarCondition { net: NetId { index: 900, gen: 1 }, epoch: 1, rev: 0, condition: hurt() });
    // A prop has no doors.
    send(&mut w, 0, Event::NetCreate { req: 2, kind: net_kind::OBJECT, model: 5, pos: [0.0; 3] });
    w.run(20);
    let prop = *view(&w.clients[0]).created.get(&2).unwrap();
    send(&mut w, 0, Event::CarCondition { net: prop, epoch: 1, rev: 0, condition: hurt() });
    w.run(40);
    assert!(w.server.net.entities().all(|e| e.sheet().is_none()));
    assert!(sheet(&w, 1, net).is_empty());
}

#[test]
fn a_flood_of_reports_is_cut_and_the_last_word_still_counts() {
    let (mut w, net) = world(2);
    w.loss = 0.0;
    // Its health changes every 50 ms: watchers hear of it four times a second.
    let before = w.clients[1].events.len();
    for i in 0..200u16 {
        send(&mut w, 0, Event::CarCondition { net, epoch: 1, rev: 0, condition: Condition { body: 500 - i, ..hurt() } });
        w.run(1);
    }
    w.run(20);
    let heard = w.clients[1].events[before..].iter().filter(|e| matches!(e, LinkEvent::Event(Event::CarCondition { .. }))).count();
    assert!((30..=45).contains(&heard), "{heard}");
    assert_eq!(sheet(&w, 1, net).condition.map(|c| c.body), Some(301));
    let before = w.clients[1].events.len();
    let worst = Dents { groups: (0..256).collect(), points: vec![[1.0; 3]; 2048] }.pack().unwrap();
    assert_eq!(worst.len(), MAX_DENTS);
    for i in 0..200u16 {
        send(&mut w, 0, Event::CarCondition { net, epoch: 1, rev: 0, condition: Condition { body: i, ..hurt() } });
        if i % 10 == 0 {
            Dents::events(CarRef::Net { net, epoch: 1 }, 0, &worst).into_iter().for_each(|e| send(&mut w, 0, e));
        }
        w.run(1);
    }
    w.run(100);
    send(&mut w, 0, Event::CarCondition { net, epoch: 1, rev: 0, condition: hurt() });
    w.run(40);
    let news = &w.clients[1].events[before..];
    let count = |f: fn(&Event) -> bool| news.iter().filter(|e| matches!(e, LinkEvent::Event(ev) if f(ev))).count();
    let (conditions, parts) = (count(|e| matches!(e, Event::CarCondition { .. })), count(|e| matches!(e, Event::CarDents { .. })));
    assert!((2..=80).contains(&conditions), "{conditions}");
    assert!((15..=120).contains(&parts), "{parts} of 300 dent parts");
    assert_eq!(sheet(&w, 1, net).condition, Some(hurt()));
}

#[test]
fn a_car_being_wrecked_costs_each_watcher_little() {
    let (mut w, net) = world(2);
    w.loss = 0.0;
    let bytes = |w: &World| -> usize {
        w.clients[1].events.iter().map(|e| match e {
            LinkEvent::Event(ev @ (Event::CarCondition { .. } | Event::CarDents { .. })) => {
                let mut o = revived_net::proto::Writer::default();
                ev.encode(&mut o);
                o.buf.len()
            }
            _ => 0,
        }).sum()
    };
    // Ten seconds of damage in every report a game makes (four a second), with new dents every three.
    for i in 0..40u16 {
        send(&mut w, 0, Event::CarCondition { net, epoch: 1, rev: 0, condition: Condition { body: 1000 - i * 20, ..Default::default() } });
        if i % 12 == 0 {
            Dents::events(CarRef::Net { net, epoch: 1 }, 0, &dents(300 + usize::from(i))).into_iter().for_each(|e| send(&mut w, 0, e));
        }
        w.run(5);
    }
    w.run(40);
    let total = bytes(&w);
    assert!((5_000..12_000).contains(&total), "{total} bytes in 10 s");
    // And a car nobody touches costs nothing.
    let quiet = w.clients[1].events.len();
    w.run(200);
    assert!(!w.clients[1].events[quiet..].iter().any(|e| matches!(e, LinkEvent::Event(_))));
}

#[test]
fn a_car_keeps_all_of_it_in_another_routing_bucket() {
    let (mut w, net) = world(2);
    report(&mut w, 0, net, 1, 0, &whole());
    w.run(60);
    let (p, now) = (id_of(&w.clients[1]), w.now);
    w.server.set_player_bucket(p, 7, now);
    let new = w.server.move_entity_to(0, net, 7, now).unwrap();
    w.run(60);
    assert_eq!(w.server.entity_in(7, new).unwrap().sheet(), Some(&whole()));
    assert_eq!(sheet(&w, 1, new), whole());
}

#[test]
fn with_scoped_sync_a_car_comes_near_with_its_damage() {
    let mut w = World::new(Config::parse("scoped_sync = true\nstream_radius = 200\nstream_hysteresis = 50").unwrap());
    (w.loss, w.reorder) = (0.2, true);
    w.add(cfg("near", ""));
    w.add(cfg("far", ""));
    let stand = |far: f64| move |ci: usize, _: u64| Some(PlayerState { pos: [if ci == 0 { 0.0 } else { far }, 0.0, 10.0], ..Default::default() });
    (0..60).for_each(|_| w.step(stand(3000.0)));
    let net = w.server.create_entity_in(0, net_kind::VEHICLE, 7, AT, 0.0, w.now).unwrap();
    (0..60).for_each(|_| w.step(stand(3000.0)));
    let epoch = w.server.net.get(net).unwrap().epoch;
    report(&mut w, 0, net, epoch, 0, &whole());
    (0..60).for_each(|_| w.step(stand(3000.0)));
    assert!(!w.clients[1].events.iter().any(|e| matches!(e, LinkEvent::Event(Event::CarCondition { .. } | Event::CarDents { .. }))));
    (0..80).for_each(|_| w.step(stand(100.0)));
    assert_eq!(sheet(&w, 1, net), whole());
}

fn driver(model: u32) -> PlayerState {
    let mut s = PlayerState { pos: [0.0, 0.0, 10.0], ..Default::default() };
    s.set_vehicle(Some(VehicleState { model, pos: [0.0, 0.0, 10.0], rot: [0.0, 0.0, 0.0, 1.0], ..Default::default() }));
    s
}

#[test]
fn a_players_own_car_shows_its_plate_dents_and_damage_to_who_comes_later() {
    let mut w = World::new(Config::default());
    (w.loss, w.reorder) = (0.2, true);
    w.add(cfg("driver", ""));
    w.add(cfg("watcher", ""));
    let drive = |model: u32| move |ci: usize, t: u64| Some(if ci == 0 { driver(model) } else { walker(ci, t) });
    (0..60).for_each(|_| w.step(drive(77)));
    let car = |model| CarRef::Player { id: 0, model };
    let status = |body| Event::VehicleStatus { id: 0, key: 0, doors_open: 0, doors_broken: 1, tyres: 0, windows: 0, body, engine: 250 };
    send(&mut w, 0, Event::CarPlate { car: car(78), rev: 0, plate: Plate::new("OTHER") }); // of its last car
    send(&mut w, 0, Event::CarPlate { car: car(77), rev: 0, plate: Plate::new("MINE") });
    Dents::events(car(77), 0, &dents(400)).into_iter().for_each(|e| send(&mut w, 0, e));
    send(&mut w, 0, status(99));
    send(&mut w, 0, Event::VehicleLook { id: 0, key: 0, items: vec![4, 5] });
    (0..60).for_each(|_| w.step(drive(77)));
    let id = id_of(&w.clients[0]);
    let want = PlayerCar { model: 77, plate: Some(Plate::new("MINE")), dents: Some(dents(400).into()) };
    assert_eq!(view(&w.clients[1]).player_car(id), Some(&want));
    let late = w.add(cfg("late", ""));
    (0..60).for_each(|_| w.step(drive(77)));
    assert_eq!(view(&w.clients[late]).player_car(id), Some(&want));
    let told = |w: &World, ci: usize, f: fn(&Event) -> bool| w.clients[ci].events.iter().any(|e| matches!(e, LinkEvent::Event(ev) if f(ev)));
    assert!(told(&w, late, |e| matches!(e, Event::VehicleStatus { key: 0, body: 99, .. })));
    assert!(told(&w, late, |e| matches!(e, Event::VehicleLook { key: 0, items, .. } if items == &[4, 5])));
    // In another car, none of that is said of it.
    (0..20).for_each(|_| w.step(drive(78)));
    let later = w.add(cfg("later", ""));
    (0..60).for_each(|_| w.step(drive(78)));
    assert_eq!(view(&w.clients[later]).player_car(id), None);
    assert!(!told(&w, later, |e| matches!(e, Event::VehicleStatus { .. } | Event::VehicleLook { .. })));
}
