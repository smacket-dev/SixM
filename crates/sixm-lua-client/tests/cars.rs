//! SixM v0.2 (protocol 38): scripts on cars' locks, damage, parts, plates and fuel, against the mock game.

use std::cell::RefCell;
use std::rc::Rc;

use revived_net::proto::car::{Change, Dents, Edit, Plate};
use revived_net::proto::resource::{self, FileList};
use revived_net::proto::{Event, PlayerState};
use revived_net::LinkEvent;
use sixm_lua_client::{ClientScripts, EntityKind, Feature, Limits, MockHost};

const CAR: u64 = 0x1111_2222_3333_4444;

struct Game {
    c: ClientScripts,
    host: Rc<RefCell<MockHost>>,
    t: u64,
    n: usize,
}

impl Game {
    fn new() -> Self {
        let mut m = MockHost { player: Some(PlayerState { health: 180, model: 1, ..Default::default() }), ..Default::default() };
        m.models.insert(CAR, EntityKind::Vehicle);
        m.model_names.insert("coquette".into(), CAR);
        let host = Rc::new(RefCell::new(m));
        let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
        c.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![] });
        let mut g = Game { c, host, t: 0, n: 0 };
        assert_eq!(g.script("RequestModel('coquette') while not HasModelLoaded('coquette') do Wait(0) end car = CreateVehicle('coquette', 0.0, 0.0, 0.0, 0.0, false, false)"), "");
        g
    }

    fn run(&mut self, ms: u64) {
        for _ in 0..ms / 50 {
            self.t += 50;
            let _ = self.c.tick(self.t);
        }
    }

    /// Runs `src` in a resource of its own and gives what it printed.
    fn script(&mut self, src: &str) -> String {
        self.n += 1;
        self.c.take_log();
        // The first one makes the car, for as long as its resource runs.
        let src = &if self.n == 1 { src.to_owned() } else { format!("local car = {}\n{src}", self.car()) };
        let name = format!("r{}", self.n);
        let files = vec![("client.lua".to_string(), src.as_bytes().to_vec())];
        let list = FileList::of(&files).encode();
        self.c.on_link_event(&LinkEvent::Event(Event::ResourceStart { name, list: resource::digest(&list), size: list.len() as u32, more: false }));
        for blob in [&list, &files[0].1] {
            resource::split(blob).into_iter().for_each(|ev| self.c.on_link_event(&LinkEvent::Event(ev)));
        }
        self.run(200);
        self.c.take_log().into_iter().filter(|l| !l.contains("started") && !l.contains("resource list")).collect::<Vec<_>>().join("\n")
    }

    fn car(&self) -> sixm_lua_client::Entity {
        *self.host.borrow().cars.keys().next().unwrap()
    }
}

#[test]
fn a_script_damages_and_repairs_a_car_with_fivems_functions() {
    let mut g = Game::new();
    let out = g.script(
        r#"
        print(GetVehicleDoorLockStatus(car), GetVehicleBodyHealth(car), GetVehicleEngineHealth(car), GetVehiclePetrolTankHealth(car), GetVehicleDirtLevel(car))
        SetVehicleDoorsLocked(car, 2) SetVehicleBodyHealth(car, 400.4) SetVehicleEngineHealth(car, -4000.0) SetVehicleDirtLevel(car, 99)
        SetVehicleDoorOpen(car, 1, false, false) SetVehicleDoorBroken(car, 0, true) SetVehicleDoorOpen(car, 99, false, false)
        SmashVehicleWindow(car, 2) RollDownWindow(car, 1) SetVehicleTyreBurst(car, 3, true, 1000.0)
        print(GetVehicleDoorLockStatus(car), GetVehicleBodyHealth(car), GetVehicleEngineHealth(car), GetVehicleDirtLevel(car))
        print(GetVehicleDoorStatus(car, 1), GetVehicleDoorStatus(car, 0), IsVehicleDoorDamaged(car, 0), IsVehicleDoorDamaged(car, 1))
        print(IsVehicleWindowIntact(car, 2), IsVehicleWindowIntact(car, 0), IsVehicleTyreBurst(car, 3, false), IsVehicleTyreBurst(car, 0, false))
        SetVehicleTyreFixed(car, 3) SetVehicleDoorShut(car, 1, true) SetVehicleTyresCanBurst(car, false) SetVehicleTyreBurst(car, 0, true, 1000.0)
        print(IsVehicleTyreBurst(car, 3, false), GetVehicleDoorStatus(car, 1), GetVehicleTyresCanBurst(car), IsVehicleTyreBurst(car, 0, false))
        SetVehicleFixed(car)
        print(GetVehicleBodyHealth(car), IsVehicleDoorDamaged(car, 0), IsVehicleWindowIntact(car, 2), GetVehicleDoorLockStatus(car))
        print(pcall(SetVehicleBodyHealth, car, 'x'))
        print(GetVehicleBodyHealth(0), IsVehicleWindowIntact(0, 0), GetVehicleNumberPlateText(0))
        "#,
    );
    let want = [
        "0\t1000.0\t1000.0\t1000.0\t0.0",
        "2\t400.0\t0.0\t15.0",
        "7\t0\ttrue\tfalse",
        "false\ttrue\ttrue\tfalse",
        "false\t0\tfalse\tfalse",
        "1000.0\tfalse\ttrue\t2",
    ];
    assert!(want.iter().all(|w| out.contains(w)), "{out}");
    assert!(out.contains("SetVehicleBodyHealth: expected a number"), "{out}");
    assert!(out.contains("0.0\tfalse\tnil"), "{out}");
}

#[test]
fn plates_and_parts() {
    let mut g = Game::new();
    let out = g.script(
        r#"
        SetVehicleNumberPlateText(car, 'sixm 42 and more')
        print('[' .. GetVehicleNumberPlateText(car) .. ']')
        SetVehicleModKit(car, 0)
        print(GetVehicleModKit(car), GetNumVehicleMods(car, 0x51), GetVehicleMod(car, 0x51), GetVehicleMod(car, 0x52))
        SetVehicleMod(car, 0x51, 2, false) SetVehicleMod(car, 0x52, 9, false)
        print(GetVehicleMod(car, 0x51), GetVehicleMod(car, 0x52))
        RemoveVehicleMod(car, 0x51)
        print(GetVehicleMod(car, 0x51), json.encode(SixM.GetVehicleParts(car)))
        local s = SixM.GetVehicleModSlots(car)
        print(#s, s[1].slot, s[1].options[3])
        print(GetNumVehicleMods(car, 11), GetVehicleMod(car, 11))
        SixM.SetVehicleParts(car, { 202, 103, 202 })
        print(json.encode(SixM.GetVehicleParts(car)), pcall(SixM.SetVehicleParts, car, { 'x' }))
        "#,
    );
    let want = ["[SIXM 42 ]", "0\t3\t0\t0", "2\t0", "-1\t[201]", "2\t81\t103", "0\t-1", "[103,202]\tfalse"];
    assert!(want.iter().all(|w| out.contains(w)), "{out}");
}

#[test]
fn a_garage_saves_a_car_and_gives_it_back() {
    let mut g = Game::new();
    let e = g.car();
    let dents = Dents { groups: vec![3], points: vec![[0.1, 0.2, 0.3]; 40] }.pack().unwrap();
    g.host.borrow_mut().cars.get_mut(&e).unwrap().dents = Some(dents.clone().into());
    let out = g.script(
        r#"
        SetVehicleDoorBroken(car, 2, true) SetVehicleFuelLevel(car, 12.0) SetVehicleNumberPlateText(car, 'KEEP')
        local text = json.encode(SixM.GetVehicleProperties(car))
        SetVehicleFixed(car) SetVehicleFuelLevel(car, 60.0) SetVehicleNumberPlateText(car, 'OTHER')
        SixM.SetVehicleParts(car, {})
        print(IsVehicleDoorDamaged(car, 2), GetVehicleFuelLevel(car))
        SixM.SetVehicleProperties(car, json.decode(text))
        print(IsVehicleDoorDamaged(car, 2), GetVehicleFuelLevel(car), json.encode(SixM.GetVehicleProperties(car)) == text)
        -- Only what is named changes.
        SixM.SetVehicleProperties(car, { bodyHealth = 5 })
        print(GetVehicleBodyHealth(car), IsVehicleDoorDamaged(car, 2), GetVehicleNumberPlateText(car))
        for _, bad in ipairs({ 5, { bodyHealth = {} }, { doorsOpen = 1 }, { dents = 'AAAA' }, { dents = '!' }, { lockStatus = 99 }, { parts = { 0 } } }) do
            print('bad', pcall(SixM.SetVehicleProperties, car, bad))
        end
        print(GetEntityModel(car) == SixM.GetVehicleProperties(car).model, SixM.GetVehicleProperties(0))
        "#,
    );
    let want = ["false\t60.0", "true\t12.0\ttrue", "5.0\ttrue\tKEEP    ", "true\tnil"];
    assert!(want.iter().all(|w| out.contains(w)), "{out}");
    assert_eq!(out.matches("bad\tfalse").count(), 7, "{out}");
    assert_eq!(g.host.borrow().cars[&e].bent(), dents);
    assert_eq!(g.host.borrow().cars[&e].plate, Some(Plate::new("KEEP")));
}

#[test]
fn fuel_goes_as_fast_as_a_script_says() {
    let mut g = Game::new();
    let e = g.car();
    let out = g.script(
        r#"
        print(GetVehicleFuelLevel(car), DoesVehicleUseFuel(car), GetVehicleHandlingFloat(car, 'CHandlingData', 'fPetrolTankVolume'))
        print(GetFuelConsumptionState(), GetFuelConsumptionRateMultiplier())
        SetFuelConsumptionRateMultiplier(-3.0) print(GetFuelConsumptionRateMultiplier())
        SetFuelConsumptionRateMultiplier(3.0) print(GetFuelConsumptionRateMultiplier())
        "#,
    );
    assert!(out.contains("60.0\ttrue\t60.0") && out.contains("true\t1.0") && out.contains("0.0\n") && out.contains("3.0"), "{out}");
    g.host.borrow_mut().local_vehicle = e;
    let burn = |g: &mut Game| {
        // The game's own use: a tenth of the tank in 10 s.
        for _ in 0..100 {
            g.run(100);
            if let Some(c) = g.host.borrow_mut().cars.get_mut(&e).unwrap().condition.as_mut() {
                c.fuel = c.fuel.saturating_sub(1);
            }
        }
        g.run(1_000);
        g.host.borrow().cars[&e].condition.unwrap().fuel
    };
    let left = burn(&mut g);
    assert!((695..=710).contains(&left), "three times as fast: {left}");
    g.script("SetFuelConsumptionState(false) print(GetFuelConsumptionState())");
    let left = burn(&mut g);
    assert!((692..=712).contains(&left), "held: {left}");
    // Filling up counts as it is.
    g.script("SetVehicleFuelLevel(car, 60.0)");
    let left = burn(&mut g);
    assert!((990..=1000).contains(&left), "{left}");
    g.script("SetFuelConsumptionState(true) SetFuelConsumptionRateMultiplier(1.0)");
    let edits = g.host.borrow().car_edits.len();
    assert!((890..=901).contains(&burn(&mut g)));
    assert_eq!(g.host.borrow().car_edits.len(), edits, "as the game does it: left alone");
    // An empty tank stays at nothing.
    g.script("SetFuelConsumptionRateMultiplier(100.0)");
    assert_eq!(burn(&mut g), 0);
}

#[test]
fn a_game_without_these_says_so_once() {
    let mut g = Game::new();
    g.host.borrow_mut().off.insert(Feature::Plates, "another build".into());
    let out = g.script("SetVehicleNumberPlateText(car, 'A') SetVehicleNumberPlateText(car, 'B') print(GetVehicleNumberPlateText(car)) SetVehicleBodyHealth(car, 1)");
    assert_eq!(out.matches("SetVehicleNumberPlateText is turned off in this game (another build)").count(), 1, "{out}");
    assert!(out.contains("nil"), "{out}");
    assert!(matches!(g.host.borrow().car_edits[..], [(_, Edit::Change(Change::Body(1)))]));
}
