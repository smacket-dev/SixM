//! Map and screen helpers and key mappings against the mock game: blips, markers, 2D and 3D text, rectangles,
//! subtitles, `~INPUT_~` codes for mapped commands, `RegisterKeyMapping` with `+`/`-` commands and rebinding,
//! turned-off groups, cleanup when a resource stops, and the same natives from JavaScript.

use std::cell::RefCell;
use std::rc::Rc;

use revived_net::proto::resource::{self, FileList};
use revived_net::proto::{Event, PlayerState};
use revived_net::LinkEvent;
use sixm_lua_client::keys;
use sixm_lua_client::{Align, Anchor, BlipAt, ClientScripts, Device, Draw, Feature, Limits, Mapper, MockHost, Rebind, FIRST_BLIP};

fn deliver(c: &mut ClientScripts, name: &str, file: &str, src: &str) {
    let files = vec![(file.to_string(), src.as_bytes().to_vec())];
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

fn setup() -> (ClientScripts, Rc<RefCell<MockHost>>) {
    let host = Rc::new(RefCell::new(MockHost {
        player: Some(PlayerState { pos: [100.0, 200.0, 30.0], health: 180, ..Default::default() }),
        camera: Some([100.0, 190.0, 30.0]),
        ..Default::default()
    }));
    let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
    c.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![] });
    let _ = c.tick(0);
    (c, host)
}

fn run(c: &mut ClientScripts, t: &mut u64, n: usize) {
    for _ in 0..n {
        *t += 10;
        let _ = c.tick(*t);
    }
}

#[test]
fn blips_are_made_changed_read_back_and_removed_when_the_resource_stops() {
    let (mut c, host) = setup();
    host.borrow_mut().off.insert(Feature::BlipRoutes, "GPS routes aren't mapped for this build".into());
    host.borrow_mut().off.insert(Feature::RadiusBlips, "no radius blips".into());
    deliver(&mut c, "map", "c.lua", r#"
        local b = AddBlipForCoord(vector3(10.0, 20.0, 3.0))
        SetBlipSprite(b, 225); SetBlipColour(b, 2); SetBlipScale(b, 0.8); SetBlipAsShortRange(b, true)
        BeginTextCommandSetBlipName('STRING'); AddTextComponentSubstringPlayerName('Garage'); EndTextCommandSetBlipName(b)
        SetBlipRoute(b, true); SetBlipRoute(b, true)
        print(DoesBlipExist(b), GetBlipSprite(b), GetBlipColour(b), DoesBlipHaveGpsRoute(b), IsBlipShortRange(b), GetBlipCoords(b).y)
        SetBlipCoords(b, 11.0, 21.0, 3.0)
        print(AddBlipForRadius(0.0, 0.0, 0.0, 50.0))
        local me = AddBlipForEntity(PlayerPedId())
        print(GetBlipFromEntity(PlayerPedId()) == me, GetBlipCoords(me).x, AddBlipForEntity(999))
        local gone = AddBlipForCoord(1.0, 2.0, 3.0)
        RemoveBlip(gone)
        print(DoesBlipExist(gone), GetBlipSprite(gone), b >= 65536)
    "#);
    let log = c.take_log();
    assert_eq!(&log[1..], [
        "[map] SetBlipRoute is turned off in this game (GPS routes aren't mapped for this build); calls do nothing",
        "[map] true\t225\t2\tfalse\ttrue\t20.0",
        "[map] AddBlipForRadius is turned off in this game (no radius blips); calls do nothing",
        "[map] 0",
        "[map] AddBlipForEntity: no entity 999 (logged once)",
        "[map] true\t100.0\t0",
        "[map] false\t0\ttrue",
    ], "{log:#?}");
    {
        let h = host.borrow();
        assert_eq!(h.blips.len(), 2);
        let b = &h.blips[&FIRST_BLIP];
        assert_eq!((b.sprite, b.colour, b.name.as_str(), b.short_range, b.route), (225, 2, "Garage", true, false));
        assert_eq!(b.at, BlipAt::Coord([11.0, 21.0, 3.0]));
        assert!((b.scale - 0.8).abs() < 1e-6);
        assert_eq!(h.blips[&(FIRST_BLIP + 1)].at, BlipAt::Entity(1));
    }
    assert_eq!(c.blips().len(), 2);
    stop(&mut c, "map");
    assert!(host.borrow().blips.is_empty());
    assert!(c.blips().is_empty());
    assert_eq!(c.take_log(), ["[map] cleanup: 0 entities deleted, 0 model requests released, 2 blips removed", "stopped map"]);
}

#[test]
fn markers_text_and_rects_last_one_frame_and_project_from_the_world() {
    let (mut c, host) = setup();
    deliver(&mut c, "hud", "c.lua", r#"
        local frames = 0
        CreateThread(function()
            while frames < 2 do
                frames = frames + 1
                DrawMarker(1, 100.0, 210.0, 29.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.5, 1.5, 0.5, 255, 128, 0, 100, false, true, 2, false, nil, nil, false)
                SetTextFont(4); SetTextScale(0.0, 0.5); SetTextColour(255, 0, 0, 200); SetTextCentre(true); SetTextOutline()
                BeginTextCommandDisplayText('STRING'); AddTextComponentSubstringPlayerName('Shop~n~open'); EndTextCommandDisplayText(0.5, 0.9)
                SetDrawOrigin(100.0, 220.0, 31.0, 0)
                BeginTextCommandDisplayText('STRING'); AddTextComponentSubstringPlayerName('3D'); EndTextCommandDisplayText(0.0, 0.0)
                DrawRect(0.0, 0.01, 0.05, 0.02, 0, 0, 0, 150)
                ClearDrawOrigin()
                Wait(0)
            end
        end)
        print(World3dToScreen2d(110.0, 290.0, 30.0))
        print(GetScreenCoordFromWorldCoord(100.0, 100.0, 30.0))
    "#);
    let log = c.take_log();
    assert_eq!(&log[1..], ["[hud] true\t0.6\t0.5", "[hud] false\t-1.0\t-1.0"]);
    // The first frame's draws reach the host at the end of the next tick.
    let mut t = 0;
    run(&mut c, &mut t, 1);
    let drawn = host.borrow().drawn.clone();
    assert_eq!(drawn.len(), 4, "{drawn:#?}");
    let Draw::Marker(m) = &drawn[0] else { panic!("{drawn:?}") };
    assert_eq!((m.kind, m.pos, m.rgba, m.face_camera, m.bob), (1, [100.0, 210.0, 29.0], [255, 128, 0, 100], true, false));
    let Draw::Text { text, at, style } = &drawn[1] else { panic!() };
    assert_eq!((text.as_str(), *at, style.font, style.align, style.rgba, style.outline), ("Shop\nopen", Anchor::Screen([0.5, 0.9]), 4, Align::Centre, [255, 0, 0, 200], true));
    assert!((style.scale - 0.5).abs() < 1e-6);
    // Style resets after each text; the draw origin holds until cleared.
    let Draw::Text { at, style, .. } = &drawn[2] else { panic!() };
    assert_eq!((*at, style.align, style.font), (Anchor::World([100.0, 220.0, 31.0], [0.0, 0.0]), Align::Left, 0));
    assert!(matches!(&drawn[3], Draw::Rect { at: Anchor::World(_, [x, y]), rgba: [0, 0, 0, 150], .. } if *x == 0.0 && (*y - 0.01).abs() < 1e-6));
    run(&mut c, &mut t, 1);
    assert_eq!(host.borrow().drawn.len(), 4);
    run(&mut c, &mut t, 1);
    assert!(host.borrow().drawn.is_empty(), "nothing drawn this frame clears the last one");
    assert_eq!(host.borrow().draw_frames, 2);
}

#[test]
fn drawing_turned_off_logs_once_and_subtitles_and_mapped_inputs_show_as_text() {
    let (mut c, host) = setup();
    host.borrow_mut().off.insert(Feature::Draw, "the overlay is off".into());
    deliver(&mut c, "t", "c.lua", r#"
        RegisterKeyMapping('+handsup', 'Hands up', 'keyboard', 'i')
        for i = 1, 3 do DrawRect(0.5, 0.5, 0.1, 0.1, 255, 255, 255, 255) end
        print(GetScreenCoordFromWorldCoord(110.0, 290.0, 30.0))
        BeginTextCommandPrint('STRING'); AddTextComponentSubstringPlayerName('Go to the ~y~shop~s~.'); EndTextCommandPrint(4000, true)
        local code = ('~INPUT_%08X~'):format(GetHashKey('+handsup') | 0x80000000)
        BeginTextCommandDisplayHelp('STRING'); AddTextComponentSubstringKeyboardDisplay('Press ' .. code .. ' to raise your hands'); EndTextCommandDisplayHelp(0, false, true, -1)
        BeginTextCommandDisplayHelp('STRING'); AddTextComponentSubstringKeyboardDisplay('~INPUT_12345678~'); EndTextCommandDisplayHelp(0, false, true, -1)
    "#);
    let log = c.take_log();
    assert_eq!(&log[1..], [
        "[t] DrawRect is turned off in this game (the overlay is off); calls do nothing",
        "[t] GetScreenCoordFromWorldCoord is turned off in this game (the overlay is off); calls do nothing",
        "[t] false\t-1.0\t-1.0",
    ]);
    let h = host.borrow();
    assert_eq!(h.subtitles, [("Go to the shop.".to_string(), 4000)]);
    assert_eq!(h.help[0].0, "Press [I] to raise your hands");
    assert_eq!(h.help[1].0, "[unbound]");
}

#[test]
fn key_mappings_run_plus_and_minus_commands_and_follow_the_players_bindings() {
    let dir = std::env::temp_dir().join(format!("sixm-keymap-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let host = Rc::new(RefCell::new(MockHost { player: Some(PlayerState::default()), ..Default::default() }));
    let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None).with_key_bindings(dir.join("key-bindings.tsv"));
    c.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![] });
    deliver(&mut c, "emotes", "c.lua", r#"
        RegisterCommand('+handsup', function() print('up') end, false)
        RegisterCommand('-handsup', function() print('down') end, false)
        RegisterCommand('wave', function() print('wave') end, false)
        RegisterKeyMapping('+handsup', 'Hands up', 'keyboard', 'i')
        RegisterKeyMapping('wave', 'Wave', 'keyboard', 'I')
        RegisterKeyMapping('wave', 'Wave', 'pad_digitalbuttonany', 'RUP_INDEX')
        RegisterKeyMapping('ghost', 'Not a command', 'mouse_button', 'MOUSE_EXTRABTN1')
        RegisterKeyMapping('scroll', 'Scroll', 'mouse_wheel', 'IOM_WHEEL_UP')
        RegisterKeyMapping('bad', 'Bad', 'keyboard', 'MOUSE_LEFT')
        RegisterKeyMapping('bad', 'Bad', 'joystick_button', '1')
    "#);
    let log = c.take_log();
    assert_eq!(&log[1..], [
        "[emotes] RegisterKeyMapping bad: \"MOUSE_LEFT\" is not a KEYBOARD key name",
        "[emotes] RegisterKeyMapping bad: unknown input mapper \"joystick_button\" (keyboard, mouse_button, mouse_wheel, pad_digitalbutton)",
    ]);
    let list = c.key_mappings();
    assert_eq!(list.len(), 5);
    let hands = list.iter().find(|m| m.command == "+handsup").unwrap();
    assert_eq!((hands.description.as_str(), hands.key.as_ref().unwrap().name.as_str(), hands.clashes.clone()), ("Hands up", "I", vec!["emotes/wave".to_string()]));

    let mut t = 0;
    host.borrow_mut().held.insert("KEYBOARD:I".into());
    run(&mut c, &mut t, 2);
    host.borrow_mut().held.clear();
    host.borrow_mut().held.insert("MOUSE_BUTTON:MOUSE_EXTRABTN1".into());
    run(&mut c, &mut t, 2);
    host.borrow_mut().held.insert("PAD_DIGITALBUTTON:RUP_INDEX".into());
    run(&mut c, &mut t, 1);
    assert_eq!(c.take_log(), [
        "key mappings: MOUSE_WHEEL IOM_WHEEL_UP can't be read in this game (not supported on this game: the mock can't scroll); /scroll has no key",
        "[emotes] up",
        "[emotes] wave",
        "[emotes] down",
        "[emotes] key mapping: no client command /ghost is registered",
        "[emotes] wave",
    ]);

    // The player moves hands up to H in the settings list; I now only waves. The choice is saved.
    c.rebind("emotes", "+handsup", Device::KeyboardMouse, Rebind::To(keys::key(Mapper::Keyboard, "h").unwrap())).unwrap();
    host.borrow_mut().held = ["KEYBOARD:I".to_string()].into();
    run(&mut c, &mut t, 1);
    host.borrow_mut().held = ["KEYBOARD:H".to_string()].into();
    run(&mut c, &mut t, 1);
    assert_eq!(c.take_log(), ["[emotes] wave", "[emotes] up"]);
    assert!(std::fs::read_to_string(dir.join("key-bindings.tsv")).unwrap().contains("emotes\t+handsup\tkbm\tKEYBOARD\tH"));

    // Stopping the resource forgets its mappings (no stray '-handsup' later); the saved choice stays for its return.
    stop(&mut c, "emotes");
    assert!(c.key_mappings().is_empty());
    host.borrow_mut().held.clear();
    run(&mut c, &mut t, 1);
    let mut again = ClientScripts::new(Limits::default(), Box::new(host.clone()), None).with_key_bindings(dir.join("key-bindings.tsv"));
    again.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![] });
    deliver(&mut again, "emotes", "c.lua", "RegisterKeyMapping('+handsup', 'Hands up', 'keyboard', 'i')");
    assert_eq!(again.key_mappings()[0].key.as_ref().unwrap().name, "H");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_same_helpers_from_javascript() {
    let (mut c, host) = setup();
    deliver(&mut c, "js", "c.js", r#"
        RegisterCommand('+boost', () => console.log('boost'), false);
        RegisterKeyMapping('+boost', 'Boost', 'keyboard', 'LSHIFT');
        const b = AddBlipForCoord(1.0, 2.0, 3.0);
        SetBlipSprite(b, 1); SetBlipColour(b, 3);
        console.log(DoesBlipExist(b), GetBlipColour(b));
        setTick(() => {
            SetTextScale(0.0, 0.4);
            BeginTextCommandDisplayText('STRING');
            AddTextComponentSubstringPlayerName('hello');
            EndTextCommandDisplayText(0.1, 0.1);
        });
    "#);
    let mut t = 0;
    host.borrow_mut().held.insert("KEYBOARD:LSHIFT".into());
    run(&mut c, &mut t, 2);
    let log = c.take_log();
    assert_eq!(&log[1..], ["[js] true 3", "[js] boost"], "{log:#?}");
    assert!(matches!(&host.borrow().drawn[..], [Draw::Text { text, .. }] if text == "hello"));
    assert_eq!(c.key_mappings()[0].command, "+boost");
}

#[test]
fn the_screen_fades_out_and_in_and_comes_back_when_its_resource_stops() {
    let (mut c, host) = setup();
    deliver(&mut c, "doors", "c.lua", r#"
        CreateThread(function()
            print(IsScreenFadedIn(), IsScreenFadedOut())
            DoScreenFadeOut(100)
            while not IsScreenFadedOut() do Wait(0) end
            print('dark', IsScreenFadingOut(), IsScreenFadedIn())
            DoScreenFadeIn(100)
            print(IsScreenFadingIn(), IsScreenFadedIn())
            while not IsScreenFadedIn() do Wait(0) end
            DoScreenFadeOut(0)
        end)
    "#);
    let black = |host: &Rc<RefCell<MockHost>>| match host.borrow().drawn.last() {
        Some(Draw::Rect { at: Anchor::Screen([0.5, 0.5]), size: [1.0, 1.0], rgba: [0, 0, 0, a] }) => *a,
        None => 0,
        other => panic!("{other:?}"),
    };
    let mut t = 0;
    let mut most = Vec::new();
    for _ in 0..60 {
        run(&mut c, &mut t, 1);
        most.push(black(&host));
    }
    assert!(most.iter().any(|a| (50..200).contains(a)), "{most:?}");
    assert_eq!(most.last(), Some(&255));
    assert_eq!(c.take_log()[1..], ["[doors] true\tfalse", "[doors] dark\tfalse\tfalse", "[doors] true\tfalse"]);
    c.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: "doors".into() }));
    run(&mut c, &mut t, 1);
    assert_eq!(black(&host), 0);
}
