//! Game control natives against the mock game: entities, health and armour, weapons, models and spawning,
//! vehicles, clock, weather, notifications and help text; turned-off groups; cleanup when a resource stops.

use std::cell::RefCell;
use std::rc::Rc;

use revived_net::proto::resource::{self, FileList};
use revived_net::proto::{Event, PlayerState};
use revived_net::LinkEvent;
use sixm_lua_client::{hash_key, ClientScripts, EntityKind, Feature, Limits, MockHost, LOCAL_PED};

const CAR: u64 = 0x1111_2222_3333_4444;
const DOG: u64 = 0x5555_6666_7777_8888;

fn deliver(c: &mut ClientScripts, name: &str, src: &str) {
    let files = vec![("client.lua".to_string(), src.as_bytes().to_vec())];
    let list = FileList::of(&files).encode();
    c.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: name.into(), list: resource::digest(&list), size: list.len() as u32, more: false }));
    for blob in [&list, &files[0].1] {
        for ev in resource::split(blob) {
            c.on_link_event(&LinkEvent::Event(ev));
        }
    }
}

fn stop(c: &mut ClientScripts, name: &str) {
    c.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: name.into() }));
}

fn game() -> Rc<RefCell<MockHost>> {
    let mut m = MockHost {
        player: Some(PlayerState { pos: [100.0, 200.0, 30.0], health: 180, model: 0x9999_0001, ..Default::default() }),
        ..Default::default()
    };
    m.models.insert(CAR, EntityKind::Vehicle);
    m.models.insert(DOG, EntityKind::Ped);
    m.models.insert(0xABCD_0000_9999_0001, EntityKind::Ped);
    m.model_names.insert("coquette".into(), CAR);
    m.weapon_types.insert(hash_key(b"WEAPON_PISTOL") as u32);
    m.weather_types.insert(hash_key(b"RAIN") as u32);
    m.weather_types.insert(hash_key(b"CLEAR") as u32);
    Rc::new(RefCell::new(m))
}

fn setup() -> (ClientScripts, Rc<RefCell<MockHost>>) {
    let host = game();
    let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
    c.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![] });
    let _ = c.tick(0);
    (c, host)
}

/// Ticks `n` frames, 10 ms apart, from `t`.
fn run(c: &mut ClientScripts, t: &mut u64, n: usize) {
    for _ in 0..n {
        *t += 10;
        let _ = c.tick(*t);
    }
}

#[test]
fn entities_health_armour_and_weapons_of_the_local_ped() {
    let (mut c, host) = setup();
    deliver(&mut c, "self", r#"
        local ped = PlayerPedId()
        SetEntityHeading(ped, 450)
        SetEntityHealth(ped, 120)
        SetPedArmour(ped, 40); AddArmourToPed(ped, 10)
        print(math.floor(GetEntityHeading(ped) + 0.5), GetEntityHealth(ped), GetEntityMaxHealth(ped), GetPedArmour(ped))
        print(GetEntityType(ped), IsEntityAPed(ped), IsEntityAVehicle(ped), IsEntityDead(ped), GetEntityModel(ped) == 0xABCD000099990001)
        GiveWeaponToPed(ped, GetHashKey('WEAPON_PISTOL'), 60, false, true)
        print(HasPedGotWeapon(ped, GetHashKey('weapon_pistol')), GetSelectedPedWeapon(ped) == GetHashKey('WEAPON_PISTOL'))
        local armed, w = GetCurrentPedWeapon(ped, true); print(armed, w == GetHashKey('WEAPON_PISTOL'))
        SetCurrentPedWeapon(ped, GetHashKey('WEAPON_UNARMED'), true)
        print(GetSelectedPedWeapon(ped) == GetHashKey('WEAPON_UNARMED'), (GetCurrentPedWeapon(ped)))
        RemoveWeaponFromPed(ped, 'WEAPON_PISTOL'); print(HasPedGotWeapon(ped, GetHashKey('WEAPON_PISTOL')))
        GiveWeaponToPed(ped, 'WEAPON_NOPE', 1, false, false)
        GiveWeaponToPed(ped, 'WEAPON_NOPE', 1, false, false)
        print(GetEntityHealth(0), GetEntityCoords(77), GetEntityHeading(77), GetEntityType(77))
    "#);
    let log = c.take_log();
    assert_eq!(log[0], "started self");
    assert_eq!(log[1], "[self] 90\t120\t200\t50");
    assert_eq!(log[2], "[self] 1\ttrue\tfalse\tfalse\ttrue");
    assert_eq!(log[3], "[self] true\ttrue");
    assert_eq!(log[4], "[self] true\ttrue");
    assert_eq!(log[5], "[self] true\tfalse");
    assert_eq!(log[6], "[self] false");
    assert_eq!(log[7], "[self] GiveWeaponToPed: the game has no weapon 0xf5f04584 (logged once)", "{log:?}");
    assert_eq!(log[8], "[self] 0\tvector3(0.0, 0.0, 0.0)\t0.0\t0");
    assert_eq!(log.len(), 9, "{log:?}");
    let h = host.borrow();
    assert_eq!(h.player.unwrap().health, 120);
    assert_eq!(h.local_armour, 50);
}

#[test]
fn models_stream_in_then_vehicles_and_peds_spawn_and_seat() {
    let (mut c, host) = setup();
    let mut t = 0;
    deliver(&mut c, "spawn", r#"
        CreateThread(function()
            local car = 0x1111222233334444
            print(IsModelValid(car), IsModelInCdimage(car), IsModelAVehicle(car), IsModelAPed(car), HasModelLoaded(car))
            print(CreateVehicle(car, 1.0, 2.0, 3.0, 90.0, true, false))
            RequestModel(car)
            local frames = 0
            while not HasModelLoaded(car) do frames = frames + 1; Wait(0) end
            local veh = CreateVehicle(car, 1.0, 2.0, 3.0, 450.0, true, false)
            print('frames', frames, veh ~= 0, DoesEntityExist(veh), GetEntityType(veh), GetEntityModel(veh) == car,
                GetEntityCoords(veh), GetEntityHeading(veh))
            SetModelAsNoLongerNeeded(car)
            RequestModel('coquette'); RequestModel(0x77778888)
            local dog = 0x5555666677778888
            RequestModel(dog); while not HasModelLoaded(dog) do Wait(0) end
            local ped = CreatePed(28, dog, vector3(5.0, 5.0, 5.0), 180.0, false, true)
            print('ped', ped ~= veh, GetEntityType(ped), IsEntityAPed(ped), GetEntityHealth(ped))
            SetPedIntoVehicle(PlayerPedId(), veh, -1)
            TaskEnterVehicle(ped, veh, 5000, 0, 1.0, 16, 0)
            print('in', IsPedInAnyVehicle(PlayerPedId(), false), GetVehiclePedIsIn(PlayerPedId(), false) == veh,
                IsPedInVehicle(ped, veh, false))
            SetEntityCoords(veh, 10.0, 20.0, 30.0); SetEntityHeading(veh, 45.0)
            print(GetEntityCoords(veh), GetEntityHeading(veh))
            DeleteEntity(ped)
            print('gone', DoesEntityExist(ped), IsPedInAnyVehicle(PlayerPedId()))
            print(IsModelValid(0x0BAD), IsModelValid('no such car'), IsModelValid(0x33334444))
            keep = veh
        end)
    "#);
    run(&mut c, &mut t, 10);
    let log = c.take_log();
    assert_eq!(log[0], "started spawn");
    assert_eq!(log[1], "[spawn] true\ttrue\ttrue\tfalse\tfalse");
    assert_eq!(log[2], "[spawn] CreateVehicle: model 0x1111222233334444 isn't loaded (RequestModel, then wait for HasModelLoaded) (logged once)");
    assert_eq!(log[3], "[spawn] 0");
    assert_eq!(log[4], "[spawn] frames\t1\ttrue\ttrue\t2\ttrue\tvector3(1.0, 2.0, 3.0)\t90.0");
    assert_eq!(log[5], "[spawn] ped\ttrue\t1\ttrue\t200");
    assert_eq!(log[6], "[spawn] in\ttrue\ttrue\ttrue");
    assert_eq!(log[7], "[spawn] vector3(10.0, 20.0, 30.0)\t45.0");
    assert_eq!(log[8], "[spawn] gone\tfalse\ttrue");
    // A 32-bit value is the low half of a 64-bit model hash (0x33334444 is CAR's).
    assert_eq!(log[9], "[spawn] IsModelValid: no model named \"no such car\" (GTA VI models are 64-bit hashes; pass one) (logged once)");
    assert_eq!(log[10], "[spawn] false\tfalse\ttrue");
    assert_eq!(log.len(), 11, "{log:?}");
    {
        let h = host.borrow();
        assert_eq!(h.entities.len(), 1);
        assert_eq!(h.released, [CAR]);
        assert!(h.loaded.contains(&DOG));
    }
    // Stopping the resource deletes what it made and drops its model requests.
    stop(&mut c, "spawn");
    let log = c.take_log();
    assert_eq!(log, ["[spawn] cleanup: 1 entities deleted, 2 model requests released, 0 blips removed", "stopped spawn"]);
    let h = host.borrow();
    assert!(h.entities.is_empty());
    assert_eq!(h.local_vehicle, 0);
    assert_eq!(h.released, [CAR, CAR, DOG]);
}

#[test]
fn clock_weather_and_text() {
    let (mut c, host) = setup();
    let mut t = 0;
    deliver(&mut c, "world", r#"
        print(GetClockHours(), GetClockMinutes(), GetClockSeconds())
        NetworkOverrideClockTime(23, 75, -4)
        print(GetClockHours(), GetClockMinutes(), GetClockSeconds())
        SetWeatherTypeNowPersist('RAIN')
        print(GetPrevWeatherTypeHashName() == GetHashKey('rain'), GetNextWeatherTypeHashName() == GetHashKey('RAIN'))
        SetWeatherTypeOverTime('EXTRASUNNY', 15.0)
        AddTextEntry('MY_HELP', 'Press ~INPUT_CONTEXT~ to open ~a~ (~1~ left)')
        BeginTextCommandDisplayHelp('MY_HELP')
        AddTextComponentSubstringPlayerName('the ~r~shop~s~')
        AddTextComponentInteger(3.4)
        EndTextCommandDisplayHelp(0, false, true, -1)
        BeginTextCommandThefeedPost('STRING')
        AddTextComponentSubstringPlayerName('~g~Saved~s~ your car~n~ok')
        print(EndTextCommandThefeedPostTicker(false, true))
        SetNotificationTextEntry('STRING'); AddTextComponentString('old style'); DrawNotification(false, false)
        DisplayHelpTextThisFrame('MY_HELP', false)
        SetTextComponentFormat('STRING'); AddTextComponentString('legacy help'); DisplayHelpTextFromStringLabel(0, 0, 1, -1)
    "#);
    run(&mut c, &mut t, 1);
    assert!(host.borrow().clock_held && host.borrow().weather_held);
    let log = c.take_log();
    assert_eq!(log[1], "[world] 12\t0\t0");
    assert_eq!(log[2], "[world] 23\t59\t0");
    assert_eq!(log[3], "[world] true\ttrue");
    assert_eq!(log[4], "[world] SetWeatherTypeOverTime: the game has no weather type 0x97aa0a79 (logged once)");
    assert_eq!(log[5], "[world] 1");
    let h = host.borrow();
    assert_eq!(h.notifications, ["Saved your car\nok", "old style"]);
    assert_eq!(h.help, [("Press [E] to open the shop (3 left)".to_string(), -1), ("Press [E] to open  ( left)".to_string(), 0), ("legacy help".to_string(), -1)]);
}

#[test]
fn releasing_clock_and_weather() {
    let (mut c, host) = setup();
    deliver(&mut c, "w", "SetClockTime(1, 2, 3); SetOverrideWeather('CLEAR'); NetworkClearClockTimeOverride(); ClearOverrideWeather()");
    let h = host.borrow();
    assert_eq!(h.clock, [1, 2, 3]);
    assert!(!h.clock_held && !h.weather_held);
    assert_eq!(h.weather.to, hash_key(b"CLEAR") as u32);
}

#[test]
fn turned_off_groups_log_once_and_do_nothing() {
    let host = game();
    host.borrow_mut().off.insert(Feature::Weapons, "weapon commands differ from build 1.0.2.1".into());
    host.borrow_mut().off.insert(Feature::Spawning, "test".into());
    let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
    c.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![] });
    deliver(&mut c, "off", r#"
        for i = 1, 3 do GiveWeaponToPed(PlayerPedId(), GetHashKey('WEAPON_PISTOL'), 1, false, true) end
        print(HasPedGotWeapon(PlayerPedId(), GetHashKey('WEAPON_PISTOL')))
        print(CreateVehicle(0x1111222233334444, 0, 0, 0, 0))
        print(pcall(SetEntityCoords, PlayerPedId(), 'x', 1, 2))
    "#);
    let log = c.take_log();
    assert_eq!(log[1], "[off] GiveWeaponToPed is turned off in this game (weapon commands differ from build 1.0.2.1); calls do nothing");
    assert_eq!(log[2], "[off] HasPedGotWeapon is turned off in this game (weapon commands differ from build 1.0.2.1); calls do nothing");
    assert_eq!(log[3], "[off] false");
    assert_eq!(log[4], "[off] CreateVehicle is turned off in this game (test); calls do nothing");
    assert_eq!(log[5], "[off] 0");
    assert!(log[6].starts_with("[off] false\t") && log[6].contains("coordinates must be numbers"), "{}", log[6]);
    assert!(host.borrow().arms.is_empty());
    // The local ped is still readable.
    assert!(host.borrow().entities.is_empty());
}

#[test]
fn out_of_the_world_the_local_ped_is_zero() {
    let (mut c, host) = setup();
    host.borrow_mut().player = None;
    deliver(&mut c, "late", "print(PlayerPedId(), DoesEntityExist(1), GetEntityHealth(PlayerPedId())); SetEntityHealth(1, 5)");
    assert_eq!(c.take_log(), ["started late", "[late] 0\tfalse\t0", "[late] SetEntityHealth: the player isn't in the world (logged once)"]);
    assert_eq!(LOCAL_PED, 1);
}

/// SixM v0.2 (protocol 11): landing gear, rotors, nozzles, anchors and trains against the mock game.
#[test]
fn boats_aircraft_and_trains() {
    const JET: u64 = 0x1A7E_0000_0000_0001;
    const BOAT: u64 = 0x30A7_0000_0000_0002;
    const TRAIN: u64 = 0x7A11_0000_0000_0003;
    let (mut c, host) = setup();
    {
        let mut h = host.borrow_mut();
        for (m, class) in [(JET, 1u8), (BOAT, 9), (TRAIN, 12)] {
            h.models.insert(m, EntityKind::Vehicle);
            h.model_classes.insert(m, class);
            h.loaded.insert(m);
        }
    }
    deliver(&mut c, "fleet", &format!(r#"
        local jet = CreateVehicle({JET}, 0.0, 0.0, 100.0, 0.0, true, false)
        local boat = CreateVehicle({BOAT}, 0.0, 50.0, 0.0, 0.0, true, false)
        local train = CreateVehicle({TRAIN}, 0.0, 90.0, 0.0, 0.0, true, false)
        print(IsThisModelAPlane({JET}), IsThisModelAHeli({JET}), IsThisModelABoat({BOAT}), IsThisModelATrain({TRAIN}), IsThisModelAPlane({CAR}))
        print(GetLandingGearState(jet))
        ControlLandingGear(jet, 3); SetHeliBladesFullSpeed(jet); SetVehicleFlightNozzlePosition(jet, 0.5)
        SetVehicleEngineOn(jet, true, true, false)
        print(GetLandingGearState(jet), GetIsVehicleEngineRunning(jet), math.floor(GetVehicleFlightNozzlePosition(jet) * 100 + 0.5))
        SetBoatAnchor(boat, true); print(IsBoatAnchored(boat))
        SetTrainCruiseSpeed(train, 18.0); SetTrainStopsForStations(train, true); SetTrainSpeed(train, 5.0)
        print(GetTrainCarriageIndex(train))
        SetBoatAnchor(jet, true)
        print(pcall(ControlLandingGear, jet, 7))
        print(CreateMissionTrain(1, 0.0, 0.0, 0.0, true))
    "#));
    let log = c.take_log();
    assert_eq!(log[1], "[fleet] true\tfalse\ttrue\ttrue\tfalse", "{log:?}");
    assert_eq!(log[2], "[fleet] 0");
    assert_eq!(log[3], "[fleet] 3\ttrue\t50");
    assert_eq!(log[4], "[fleet] true");
    assert_eq!(log[5], "[fleet] -1");
    assert!(log[6].contains("SetBoatAnchor") && log[6].contains("not that kind of vehicle"), "{log:?}");
    assert!(log[7].starts_with("[fleet] false\t") && log[7].contains("0 (deploy)"), "{log:?}");
    assert!(log[8].contains("CreateMissionTrain is turned off"), "{log:?}");
    assert_eq!(log[9], "[fleet] 0");
    let h = host.borrow();
    let train = h.vehicle_states.values().find(|(c, _)| *c == 12).unwrap().1;
    assert_eq!((train.cruise, train.has(revived_net::proto::ext_bits::TRAIN_STOPS)), (18.0, true));
    drop(h);
    // A host without the aircraft group: the natives do nothing and log once.
    host.borrow_mut().off.insert(Feature::Aircraft, "build mismatch".into());
    deliver(&mut c, "off", &format!("local j = CreateVehicle({JET}, 0.0, 0.0, 1.0, 0.0) ControlLandingGear(j, 3) ControlLandingGear(j, 0) print(GetLandingGearState(j))"));
    let log = c.take_log();
    assert_eq!(log[1], "[off] ControlLandingGear is turned off in this game (build mismatch); calls do nothing", "{log:?}");
    assert_eq!(log[2], "[off] 0");
}

/// SixM v0.2 (protocol 25): sirens, lights, righting and long guns on the back against the mock game.
#[test]
fn sirens_lights_righting_and_back_weapons() {
    let (mut c, host) = setup();
    host.borrow_mut().loaded.insert(CAR);
    deliver(&mut c, "lights", &format!(r#"
        car = CreateVehicle({CAR}, 0.0, 0.0, 1.0, 0.0, true, false)
        print(IsVehicleSirenOn(car), IsVehicleSirenAudioOn(car), GetVehicleLightsState(car))
        SetVehicleSiren(car, true); print(IsVehicleSirenOn(car), IsVehicleSirenAudioOn(car))
        SetVehicleHasMutedSirens(car, true); print(IsVehicleSirenOn(car), IsVehicleSirenAudioOn(car))
        SetVehicleLights(car, 2); SetVehicleFullbeam(car, true); print(GetVehicleLightsState(car))
        SetVehicleIndicatorLights(car, 1, true); print(GetVehicleIndicatorLights(car))
        SetVehicleIndicatorLights(car, 0, true); print(GetVehicleIndicatorLights(car))
        SetVehicleIndicatorLights(car, 1, false); print(GetVehicleIndicatorLights(car))
        print(pcall(SetVehicleLights, car, 7))
        print(GetVehicleLightsState(9999))
        SixM.ShowBackWeapons(false)
    "#));
    let log = c.take_log();
    assert_eq!(log[1], "[lights] false\tfalse\ttrue\t0\t0", "{log:?}");
    assert_eq!(log[2], "[lights] true\ttrue");
    assert_eq!(log[3], "[lights] true\tfalse");
    assert_eq!(log[4], "[lights] true\t1\t1");
    assert_eq!((&log[5][..], &log[6][..], &log[7][..]), ("[lights] 1", "[lights] 3", "[lights] 2"));
    assert!(log[8].starts_with("[lights] false\t") && log[8].contains("1 (off)"), "{log:?}");
    assert!(log[9].contains("GetVehicleLightsState"), "{log:?}");
    assert_eq!(log[10], "[lights] false\t0\t0");
    assert!(host.borrow().back_hidden);
    // Another resource showing them doesn't undo it; the resource that hid them stopping does.
    deliver(&mut c, "other", "SixM.ShowBackWeapons(true)");
    assert!(host.borrow().back_hidden);
    c.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: "lights".into() }));
    assert!(!host.borrow().back_hidden);

    c.take_log();
    deliver(&mut c, "tip", &format!("car = CreateVehicle({CAR}, 0.0, 0.0, 1.0, 0.0) CreateThread(function() Wait(100) print(IsEntityUpsidedown(car), IsEntityUpright(car, 60.0), GetEntityUprightValue(car)) print(SetVehicleOnGroundProperly(car)) print(IsEntityUpsidedown(car), IsEntityUpright(car, 60.0)) end)"));
    host.borrow_mut().entities.values_mut().for_each(|i| i.upright = -1.0);
    for t in 1..10 {
        c.tick(10_000 + t * 50);
    }
    let log = c.take_log();
    assert_eq!(log[1..], ["[tip] true\tfalse\t-1.0", "[tip] true", "[tip] false\ttrue"], "{log:?}");
    // Turned off as a group: nothing done, logged once.
    host.borrow_mut().off.insert(Feature::Sirens, "build mismatch".into());
    deliver(&mut c, "off", &format!("local v = CreateVehicle({CAR}, 0.0, 0.0, 1.0, 0.0) SetVehicleSiren(v, true) SetVehicleSiren(v, true) print(IsVehicleSirenOn(v))"));
    let log = c.take_log();
    assert_eq!(log[1..], ["[off] SetVehicleSiren is turned off in this game (build mismatch); calls do nothing", "[off] false"], "{log:?}");
}

/// SixM v0.2 (protocol 17): wanted levels, the maximum and dispatch against the mock game, under the server's rules.
#[test]
fn wanted_levels_follow_the_server_rules() {
    let (mut c, host) = setup();
    c.on_link_event(&LinkEvent::Event(Event::Join { id: 7, name: "bob".into() }));
    c.on_link_event(&LinkEvent::Event(Event::Wanted { id: 7, level: 3 }));
    c.on_link_event(&LinkEvent::Event(Event::WantedRules { max: 4, dispatch_off: 1 << 2 }));
    deliver(&mut c, "cops", r#"
        SetPlayerWantedLevel(PlayerId(), 6, false); SetPlayerWantedLevelNow(PlayerId(), false)
        print(GetPlayerWantedLevel(PlayerId()), GetPlayerWantedLevel(7), IsPlayerWantedLevelGreater(7, 2), GetMaxWantedLevel())
        print(IsDispatchServiceActive(1), IsDispatchServiceActive(2))
        SetMaxWantedLevel(2); EnableDispatchService(1, false)
        print(GetPlayerWantedLevel(-1), GetMaxWantedLevel(), IsDispatchServiceActive(1))
        SetMaxWantedLevel(6); print(GetMaxWantedLevel())
        SetPlayerWantedLevel(7, 1, false)
        ClearPlayerWantedLevel(PlayerId()); print(GetPlayerWantedLevel(PlayerId()))
        print(pcall(SetDispatchServiceActive, 0, false))
    "#);
    let log = c.take_log();
    assert_eq!(log[1], "[cops] 4\t3\ttrue\t4", "{log:?}");
    assert_eq!(log[2], "[cops] true\tfalse");
    assert_eq!(log[3], "[cops] 2\t2\tfalse");
    assert_eq!(log[4], "[cops] 4", "the server's maximum still holds");
    assert!(log[5].contains("SetPlayerWantedLevel") && log[5].contains("only the local player"), "{log:?}");
    assert_eq!(log[6], "[cops] 0");
    assert!(log[7].starts_with("[cops] false\t") && log[7].contains("1 to 15"), "{log:?}");
    assert_eq!(host.borrow().wanted_limits, (6, 1 << 1));
    // Bob leaves: his level is forgotten.
    c.on_link_event(&LinkEvent::Event(Event::Leave { id: 7 }));
    deliver(&mut c, "after", "print(GetPlayerWantedLevel(7))");
    assert_eq!(c.take_log()[1], "[after] 0");
}

#[test]
fn wanted_limits_do_not_outlive_the_session() {
    let (mut c, host) = setup();
    c.on_link_event(&LinkEvent::Event(Event::Join { id: 7, name: "bob".into() }));
    c.on_link_event(&LinkEvent::Event(Event::Wanted { id: 7, level: 3 }));
    c.on_link_event(&LinkEvent::Event(Event::WantedRules { max: 4, dispatch_off: 1 << 2 }));
    deliver(&mut c, "cops", "SetMaxWantedLevel(1); SetDispatchServiceActive(1, false)");
    assert_eq!(host.borrow().wanted_limits, (1, 1 << 1));
    // The session ends and the player joins another server: neither the old server's rules nor the script's
    // limits apply there, and the game gets the title's own maximum and police back.
    c.on_link_event(&LinkEvent::Closed(revived_net::CloseReason::Shutdown));
    assert_eq!(host.borrow().wanted_limits, (6, 0));
    c.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![(7, "bob".into())] });
    deliver(&mut c, "next", "print(GetMaxWantedLevel(), IsDispatchServiceActive(1), IsDispatchServiceActive(2), GetPlayerWantedLevel(7))");
    let log = c.take_log();
    assert_eq!(log.last().map(String::as_str), Some("[next] 6\ttrue\ttrue\t0"), "{log:?}");
}

/// What FiveM's frameworks call as they load and spawn the player.
#[test]
fn frameworks_find_what_they_call_while_spawning() {
    let (mut c, host) = setup();
    let pistol = sixm_lua_client::hash_key(b"WEAPON_PISTOL") as u32;
    host.borrow_mut().body = Some(sixm_lua_client::LocalBody { weapons: Some([(pistol, 60)].into()), ..Default::default() });
    deliver(&mut c, "core", r#"
        local ped = PlayerPedId()
        Citizen.CreateThreadNow(function() print('first') Wait(0) print('third') end)
        print('second')
        RequestCollisionAtCoord(1.0, 2.0, 3.0)
        SetEntityCollision(ped, false, false); SetEntityCollision(ped, true, true)
        NetworkResurrectLocalPlayer(5.0, 6.0, 30.0, 90.0, 0, true)
        print(GetEntityCoords(ped).x, math.floor(GetEntityHeading(ped) + 0.5), HasCollisionLoadedAroundEntity(ped), IsPedOnFoot(ped), IsPedFatallyInjured(ped))
        print(GetAmmoInPedWeapon(ped, 'WEAPON_PISTOL'), GetAmmoInPedWeapon(ped, 'WEAPON_RPG'), GetAmmoInPedWeapon(77, 'WEAPON_PISTOL'))
        SetPlayerControl(PlayerId(), false, 0)
        CreateThread(function() Wait(100) SetPlayerControl(PlayerId(), true, 0) end)
    "#);
    let log = c.take_log();
    assert_eq!(log[1..], [
        "[core] first", "[core] second", "[core] SetEntityCollision does nothing in SixM yet",
        "[core] 5.0\t90\ttrue\ttrue\tfalse", "[core] 60\t0\t0",
    ], "{log:?}");
    let _ = c.tick(20);
    let _ = c.tick(40);
    assert_eq!(c.take_log(), ["[core] third"]);
    assert_ne!(host.borrow().blocked, Default::default(), "without control");
    for t in [200, 220, 240] {
        let _ = c.tick(t);
    }
    assert_eq!(host.borrow().blocked, Default::default(), "given back");
}
