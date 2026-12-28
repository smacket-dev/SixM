//! SixM v0.2 (protocol 38): cars' locks, damage, parts, plates, dents and fuel against the mock game.

use super::*;
use revived_net::netview::PlayerCar;
use revived_net::proto::car::{CarRef, Change, Condition, Dents, Edit, Plate, Sheet, FULL};

fn bent(x: f32) -> Vec<u8> {
    Dents { groups: vec![1], points: vec![[x, 0.0, 0.0]; 5] }.pack().unwrap()
}

fn car(epoch: u16) -> CarRef {
    CarRef::Net { net: id(1), epoch }
}

fn wreck() -> Sheet {
    let condition = Condition { lock: 2, doors_broken: 1, doors_open: 2, tyres: 4, windows_gone: 1, dirt: 50, body: 300, engine: 200, tank: 900, fuel: 250, capacity: 600, ..Default::default() };
    Sheet { condition: Some(condition), parts: Some(vec![102, 201]), plate: Some(Plate::new("BOB 1")), dents: Some(bent(0.5).into()) }
}

impl Game {
    fn told(&mut self, s: &Sheet, epoch: u16, rev: u16) {
        s.events(car(epoch), [rev; 4]).into_iter().for_each(|e| self.ev(e));
    }

    fn has(&self) -> Sheet {
        self.host.borrow().cars[&self.handle(id(1)).unwrap()].clone()
    }

    fn game(&mut self, f: impl FnOnce(&mut Sheet)) {
        let e = self.handle(id(1)).unwrap();
        f(self.host.borrow_mut().cars.get_mut(&e).unwrap());
    }

    fn hurt(&mut self, f: impl FnOnce(&mut Condition)) {
        self.game(|s| f(s.condition.as_mut().unwrap()));
    }

    /// Reports sent since the last call.
    fn reports(&mut self) -> Vec<Event> {
        let is = |e: &Event| matches!(e, Event::CarCondition { .. } | Event::CarParts { .. } | Event::CarPlate { .. } | Event::CarDents { .. });
        std::mem::take(&mut self.sent).into_iter().filter(is).collect()
    }
}

#[test]
fn a_wreck_comes_into_sight_as_one_and_a_repair_mends_it() {
    let mut g = Game::new();
    g.car(id(1), BOB, 5.0);
    g.told(&wreck(), 1, 0);
    g.run(500);
    assert_eq!(g.has(), wreck());
    let n = g.host.borrow().car_edits.len();
    g.run(2_000);
    assert_eq!(g.host.borrow().car_edits.len(), n, "nothing is done twice");
    assert!(g.reports().is_empty(), "it isn't this player's to report");
    let fixed = Sheet { condition: wreck().condition.map(|c| c.fixed()), dents: Some(Vec::new().into()), ..wreck() };
    g.ev(Event::CarCondition { net: id(1), epoch: 1, rev: 1, condition: fixed.condition.unwrap() });
    Dents::events(car(1), 1, &[]).into_iter().for_each(|e| g.ev(e));
    g.run(200);
    assert_eq!(g.has(), fixed);
    assert!(g.host.borrow().car_edits[n..].iter().any(|(_, e)| *e == Edit::Change(Change::Fix)));
}

#[test]
fn a_new_door_does_not_take_the_dents_that_stay() {
    let mut g = Game::new();
    g.car(id(1), BOB, 5.0);
    g.told(&wreck(), 1, 0);
    g.run(500);
    let doors = Condition { doors_broken: 0, ..wreck().condition.unwrap() };
    g.ev(Event::CarCondition { net: id(1), epoch: 1, rev: 0, condition: doors });
    g.run(200);
    assert_eq!(g.has(), Sheet { condition: Some(doors), ..wreck() });
}

#[test]
fn the_owner_reports_what_happens_to_its_car_and_not_every_wobble() {
    let mut g = Game::new();
    g.car(id(1), ME, 5.0);
    g.run(3_000);
    let first = g.reports();
    assert_eq!(first.len(), 3, "how it was made, once: {first:?}");
    assert!(first.contains(&Event::CarCondition { net: id(1), epoch: 1, rev: 0, condition: MockHost::factory().condition.unwrap() }));
    g.hurt(|c| (c.body, c.fuel) = (998, 995));
    g.run(1_000);
    assert_eq!(g.reports(), []);
    g.hurt(|c| c.body = 700);
    g.game(|s| s.dents = Some(bent(0.2).into()));
    g.run(1_000);
    let r = g.reports();
    assert!(matches!(r[..], [Event::CarCondition { condition: Condition { body: 700, .. }, .. }, Event::CarDents { part: 0, parts: 1, .. }]), "{r:?}");
    // A crash that goes on: four a second and dents every three.
    for i in 0..100u16 {
        g.hurt(|c| c.body = 700 - i * 5);
        g.game(|s| s.dents = Some(bent(0.2 + f32::from(i) * 0.1).into()));
        g.run(100);
    }
    let r = g.reports();
    let dents = r.iter().filter(|e| matches!(e, Event::CarDents { .. })).count();
    assert!(r.len() - dents <= 41 && r.len() - dents > 15, "{}", r.len());
    assert!((3..=4).contains(&dents), "{dents}");
}

#[test]
fn what_the_server_changes_is_done_and_not_reported_back_half_way() {
    let mut g = Game::new();
    g.car(id(1), ME, 5.0);
    g.run(3_000);
    // Damaged further than the server knows.
    g.hurt(|c| c.body = 990);
    g.reports();
    g.ev(Event::CarSet { net: id(1), epoch: 1, rev: 1, change: Change::Lock(2) });
    g.run(50);
    assert_eq!(g.has().condition.map(|c| (c.lock, c.body)), Some((2, 990)));
    // The game takes a moment to show new parts.
    g.reports();
    g.host.borrow_mut().deaf.insert(Feature::VehicleParts);
    g.ev(Event::CarParts { net: id(1), epoch: 1, rev: 2, items: vec![103, 202] });
    g.step();
    g.game(|s| s.parts = Some(vec![103, 201]));
    g.run(3_000);
    assert!(!g.reports().iter().any(|e| matches!(e, Event::CarParts { items, .. } if items == &[103, 201])));
    g.host.borrow_mut().deaf.clear();
    g.game(|s| s.parts = Some(vec![103, 202]));
    g.run(12_000);
    g.reports();
    // From then on it is this game's again, under the new revision.
    g.game(|s| s.parts = Some(vec![103]));
    g.run(1_000);
    assert_eq!(g.reports(), [Event::CarParts { net: id(1), epoch: 1, rev: 2, items: vec![103] }]);
}

#[test]
fn a_report_that_crossed_a_change_is_made_again() {
    let mut g = Game::new();
    g.car(id(1), ME, 5.0);
    g.run(3_000);
    g.reports();
    g.game(|s| s.dents = Some(bent(1.0).into()));
    g.run(300);
    assert_eq!(g.reports().len(), 1);
    // The server had smoothed the dents before that arrived, so it refused it. The game doesn't manage to.
    g.host.borrow_mut().deaf.insert(Feature::Dents);
    Dents::events(car(1), 1, &[]).into_iter().for_each(|e| g.ev(e));
    g.run(8_000);
    assert_eq!(g.reports(), Dents::events(car(1), 1, &bent(1.0)));
    // A new plate has nothing to do with them.
    g.ev(Event::CarPlate { car: car(1), rev: 1, plate: Plate::new("NEW") });
    g.run(5_000);
    assert_eq!(g.has().plate, Some(Plate::new("NEW")));
    assert!(!g.reports().iter().any(|e| matches!(e, Event::CarDents { .. } | Event::CarCondition { .. })));
}

#[test]
fn whoever_takes_over_a_car_goes_on_from_its_damage() {
    let mut g = Game::new();
    g.car(id(1), BOB, 5.0);
    g.told(&wreck(), 1, 3);
    g.run(2_000);
    g.owner(id(1), ME, 2);
    g.relay(write(id(1), 2, 5.0));
    g.run(12_000);
    assert_eq!(g.has(), wreck());
    assert_eq!(g.reports(), [], "nothing new to say");
    g.hurt(|c| c.tyres = 12);
    g.run(300);
    assert!(matches!(g.reports()[..], [Event::CarCondition { epoch: 2, rev: 3, condition: Condition { tyres: 12, .. }, .. }]));
    // Out of range and back: as it was.
    g.at(5_000.0);
    g.owner(id(1), BOB, 3);
    g.run(1_000);
    assert_eq!(g.handle(id(1)), None);
    g.at(0.0);
    g.run(1_000);
    assert_eq!(g.has().condition.map(|c| (c.tyres, c.engine)), Some((12, 200)));
}

#[test]
fn a_game_that_can_not_do_one_thing_does_the_others() {
    let mut g = Game::new();
    for f in [Feature::Dents, Feature::Plates, Feature::Fuel] {
        g.host.borrow_mut().off.insert(f, "another build".into());
    }
    g.car(id(1), BOB, 5.0);
    g.told(&wreck(), 1, 0);
    g.run(500);
    let made = MockHost::factory();
    let want = Condition { fuel: FULL, ..wreck().condition.unwrap() };
    assert_eq!(g.has(), Sheet { condition: Some(want), parts: wreck().parts, ..made });
    // And as the owner it doesn't tell others of a full tank it can't read.
    g.owner(id(1), ME, 2);
    g.relay(write(id(1), 2, 5.0));
    g.run(12_000);
    let said = g.reports();
    assert!(said.iter().all(|e| !matches!(e, Event::CarPlate { .. } | Event::CarDents { .. })), "{said:?}");
}

#[test]
fn a_players_own_car_shows_its_plate_and_dents() {
    let mut g = Game::new();
    let mine = |plate: &str, dents: Vec<u8>| Sheet { plate: Some(Plate::new(plate)), dents: Some(dents.into()), ..Default::default() };
    g.host.borrow_mut().own_car = Some((1, 77, mine("MINE", vec![])));
    g.run(4_000);
    let me = |model| CarRef::Player { id: 0, model };
    assert_eq!(g.reports(), [Event::CarPlate { car: me(77), rev: 0, plate: Plate::new("MINE") }, Dents::events(me(77), 0, &[])[0].clone()]);
    g.host.borrow_mut().own_car = Some((1, 77, mine("MINE", bent(1.0))));
    g.run(4_000);
    assert_eq!(g.reports(), Dents::events(me(77), 0, &bent(1.0)));
    // Another car, even of the same model, starts over.
    g.host.borrow_mut().own_car = Some((2, 77, mine("OTHER", vec![])));
    g.run(4_000);
    assert_eq!(g.reports().len(), 2);
    // Others' reach the game.
    let bobs = CarRef::Player { id: BOB, model: 5 };
    g.ev(Event::CarPlate { car: bobs, rev: 0, plate: Plate::new("BOB") });
    Dents::events(bobs, 0, &bent(1.0)).into_iter().for_each(|e| g.ev(e));
    assert_eq!(g.host.borrow().player_cars[&BOB], PlayerCar { model: 5, plate: Some(Plate::new("BOB")), dents: Some(bent(1.0).into()) });
}

#[test]
fn a_plate_the_game_puts_in_the_middle_is_still_the_same() {
    let mut g = Game::new();
    g.car(id(1), ME, 5.0);
    g.told(&wreck(), 1, 0);
    g.run(500);
    let n = g.host.borrow().car_edits.len();
    g.game(|s| s.plate = Some(Plate::new(" BOB 1")));
    g.run(6_000);
    assert!(g.reports().is_empty());
    g.game(|s| s.plate = Some(Plate::new(" BOB 2")));
    g.run(2_000);
    assert_eq!(g.reports(), [Event::CarPlate { car: car(1), rev: 0, plate: Plate::new(" BOB 2") }]);
    assert_eq!(g.host.borrow().car_edits.len(), n);
}

#[test]
fn damage_is_heard_of_while_a_script_sets_the_fuel_all_the_time() {
    let mut g = Game::new();
    g.car(id(1), ME, 5.0);
    g.run(3_000);
    g.reports();
    g.hurt(|c| (c.doors_broken, c.engine) = (1, 100));
    g.host.borrow_mut().deaf.insert(Feature::Fuel);
    for i in 0..5u16 {
        g.ev(Event::CarSet { net: id(1), epoch: 1, rev: i + 1, change: Change::Fuel(900 - i * 10) });
        g.run(200);
    }
    let r = g.reports();
    assert!(matches!(r[..], [Event::CarCondition { condition: Condition { doors_broken: 1, engine: 100, fuel: 900.., .. }, .. }]), "{r:?}");
}

#[test]
fn what_happened_to_a_copy_does_not_count_when_its_player_takes_the_car() {
    let mut g = Game::new();
    g.car(id(1), BOB, 5.0);
    g.told(&wreck(), 1, 3);
    g.run(2_000);
    // Shot at here only, and its dents never took.
    g.hurt(|c| c.tyres = 15);
    g.game(|s| s.dents = Some(Vec::new().into()));
    g.run(1_000);
    g.owner(id(1), ME, 2);
    g.relay(write(id(1), 2, 5.0));
    g.run(12_000);
    assert_eq!(g.reports(), []);
    assert_eq!(g.has(), wreck());
}

#[test]
fn a_player_who_left_leaves_no_plate_for_the_next_with_their_number() {
    let mut g = Game::new();
    let plate = Event::CarPlate { car: CarRef::Player { id: BOB, model: 5 }, rev: 0, plate: Plate::new("BOB") };
    for gone in [Event::Leave { id: BOB }, Event::Join { id: BOB, name: "New".into() }] {
        g.ev(plate.clone());
        assert_eq!(g.host.borrow().player_cars.len(), 1);
        g.ev(gone);
        assert!(g.host.borrow().player_cars.is_empty());
    }
}
