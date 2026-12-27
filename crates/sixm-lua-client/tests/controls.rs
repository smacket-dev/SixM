//! `IsControlJustPressed` and the like: FiveM's numbered controls read from the keyboard and mouse.

use std::cell::RefCell;
use std::rc::Rc;

use revived_net::proto::resource::{self, FileList};
use revived_net::proto::Event;
use revived_net::LinkEvent;
use sixm_lua_client::{BlockedControls, ClientScripts, Feature, Limits, MockHost};

/// The server starts resource `name`.
fn begin(c: &mut ClientScripts, name: &str, file: &str, code: &str) {
    let files = vec![(file.to_string(), code.as_bytes().to_vec())];
    let list = FileList::of(&files).encode();
    c.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: name.into(), list: resource::digest(&list), size: list.len() as u32, more: false }));
    for ev in [&list, &files[0].1].into_iter().flat_map(|b| resource::split(b)) {
        c.on_link_event(&LinkEvent::Event(ev));
    }
}

fn setup(file: &str, code: &str) -> (ClientScripts, Rc<RefCell<MockHost>>) {
    let host = Rc::new(RefCell::new(MockHost::default()));
    let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
    c.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![] });
    begin(&mut c, "t", file, code);
    assert_eq!(c.take_log(), ["started t"]);
    (c, host)
}

const LUA: &str = r#"
CreateThread(function()
    while true do
        local s = ''
        if IsControlJustPressed(0, 38) then s = s .. 'pressed ' end
        if IsControlPressed(0, 51) then s = s .. 'held ' end
        if IsControlJustReleased(1, 38) then s = s .. 'released ' end
        if IsDisabledControlJustPressed(0, 24) then s = s .. 'shot ' end
        if s ~= '' then print(s) end
        Wait(0)
    end
end)
"#;

const JS: &str = r#"
setTick(() => {
    let s = '';
    if (IsControlJustPressed(0, 38)) s += 'pressed ';
    if (IsControlPressed(0, 51)) s += 'held ';
    if (IsControlJustReleased(1, 38)) s += 'released ';
    if (IsDisabledControlJustPressed(0, 24)) s += 'shot ';
    if (s !== '') console.log(s);
});
"#;

#[test]
fn a_press_and_a_release_each_show_for_one_frame() {
    for (file, code) in [("c.lua", LUA), ("c.js", JS)] {
        let (mut c, host) = setup(file, code);
        let mut t = 0;
        let mut frame = |c: &mut ClientScripts| {
            t += 16;
            c.tick(t);
            c.take_log()
        };
        // A key already down when a script first asks was not just pressed.
        host.borrow_mut().held.insert("KEYBOARD:E".into());
        assert_eq!(frame(&mut c), ["[t] held "], "{file}");
        host.borrow_mut().held.clear();
        assert_eq!(frame(&mut c), ["[t] released "], "{file}");
        assert!(frame(&mut c).is_empty());
        host.borrow_mut().held.insert("KEYBOARD:E".into());
        assert_eq!(frame(&mut c), ["[t] pressed held "], "{file}");
        assert_eq!(frame(&mut c), ["[t] held "], "{file}");
        host.borrow_mut().held = ["MOUSE_BUTTON:MOUSE_LEFT".to_string()].into();
        assert_eq!(frame(&mut c), ["[t] released shot "], "{file}");
        assert!(frame(&mut c).is_empty());
    }
}

#[test]
fn a_control_without_a_key_is_never_pressed_and_said_once() {
    let (mut c, _) = setup("c.lua", "CreateThread(function() for i = 1, 3 do print(IsControlPressed(0, 359), IsControlJustPressed(0, 9999)) Wait(0) end end)");
    for t in 1..5 {
        c.tick(t * 16);
    }
    let log = c.take_log();
    assert_eq!(log.iter().filter(|l| *l == "[t] false\tfalse").count(), 3, "{log:?}");
    assert_eq!(log.iter().filter(|l| l.contains("control 359 has no key in SixM")).count(), 1, "{log:?}");
}

#[test]
fn distances_take_numbers_or_vectors() {
    let (mut c, _) = setup("c.lua", r#"
        CreateThread(function()
            print(GetDistanceBetweenCoords(0.0, 0.0, 0.0, 3.0, 4.0, 12.0, true), GetDistanceBetweenCoords(0.0, 0.0, 0.0, 3.0, 4.0, 12.0, false))
            print(GetDistanceBetweenCoords(vector3(0, 0, 0), vector3(3, 4, 12), true), Vdist(vector3(1, 0, 0), 4.0, 4.0, 0.0), Vdist2(1, 0, 0, 4, 4, 0))
        end)
    "#);
    c.tick(16);
    assert_eq!(c.take_log(), ["[t] 13.0\t5.0", "[t] 13.0\t5.0\t25.0"]);
}

/// `GetHashKey` of an action's name.
fn action(name: &str) -> u32 {
    sixm_lua_client::hash_key(name.as_bytes()) as u32
}

#[test]
fn a_disabled_control_is_off_for_the_frame_and_comes_back() {
    const LUA: &str = r#"
        CreateThread(function()
            for i = 1, 3 do
                DisableControlAction(0, 24, true)
                DisableControlAction(0, 257, false)
                print(IsControlPressed(0, 24), IsControlJustPressed(0, 24), IsControlReleased(0, 24), IsControlEnabled(0, 24), IsDisabledControlPressed(0, 24), IsControlEnabled(0, 25))
                Wait(0)
            end
            print('back', IsControlPressed(0, 24), IsControlEnabled(0, 24))
            Wait(0)
            DisableAllControlActions(0)
            EnableControlAction(0, 249, true)
            print('all', IsControlEnabled(0, 38), IsControlEnabled(0, 249))
            Wait(0)
            DisableControlAction(0, 24, true)
            EnableControlAction(0, 24, true)
        end)
    "#;
    const JS: &str = r#"
        (async () => {
            for (let i = 0; i < 3; i++) {
                DisableControlAction(0, 24, true);
                DisableControlAction(0, 257, false);
                console.log([IsControlPressed(0, 24), IsControlJustPressed(0, 24), IsControlReleased(0, 24), IsControlEnabled(0, 24), IsDisabledControlPressed(0, 24), IsControlEnabled(0, 25)].join('\t'));
                await Wait(0);
            }
            console.log(['back', IsControlPressed(0, 24), IsControlEnabled(0, 24)].join('\t'));
            await Wait(0);
            DisableAllControlActions(0);
            EnableControlAction(0, 249, true);
            console.log(['all', IsControlEnabled(0, 38), IsControlEnabled(0, 249)].join('\t'));
            await Wait(0);
            DisableControlAction(0, 24, true);
            EnableControlAction(0, 24, true);
        })();
    "#;
    for (file, code) in [("c.lua", LUA), ("c.js", JS)] {
        let host = Rc::new(RefCell::new(MockHost::default()));
        host.borrow_mut().held.insert("MOUSE_BUTTON:MOUSE_LEFT".into());
        let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
        begin(&mut c, "t", file, code);
        let (mut log, mut blocked) = (c.take_log(), vec![]);
        for t in 1..=7 {
            c.tick(t * 16);
            log.extend(c.take_log());
            blocked.push(host.borrow().blocked.clone());
        }
        let said: Vec<_> = log.iter().filter(|l| l.contains("no known action")).collect();
        assert!(said.len() == 1 && said[0].contains("control 257"), "{log:?}");
        let lines: Vec<_> = log.iter().filter(|l| !l.contains("no known action") && *l != "started t").map(|l| l.trim_start_matches("[t] ")).collect();
        let off = "false\tfalse\ttrue\tfalse\ttrue\ttrue";
        assert_eq!(lines, [off, off, off, "back\ttrue\ttrue", "all\tfalse\ttrue"], "{file}");
        let attack = BlockedControls { off: vec![(0, action("INPUT_ATTACK"), true)], ..Default::default() };
        let all = BlockedControls { all: vec![0], on: vec![(0, action("INPUT_PUSH_TO_TALK"))], ..Default::default() };
        blocked.retain(|b| *b != BlockedControls::default());
        // The first JavaScript round runs as the resource starts, before the first frame, and shares it with the second.
        assert_eq!(blocked.iter().filter(|b| **b == attack).count(), if file == "c.js" { 2 } else { 3 }, "{file}");
        assert_eq!(blocked.last(), Some(&all), "{file}");
    }
}

#[test]
fn a_stopped_resources_controls_come_back_and_others_stay_off() {
    let host = Rc::new(RefCell::new(MockHost::default()));
    let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
    let each = |list: &str| format!("CreateThread(function() while true do for _, k in ipairs({{ {list} }}) do DisableControlAction(0, k, true) end Wait(0) end end)\n\
        AddEventHandler('onClientResourceStop', function(r) if r == GetCurrentResourceName() then DisableControlAction(0, 25, true) end end)");
    begin(&mut c, "a", "c.lua", &each("24, 22"));
    begin(&mut c, "b", "c.lua", &each("24"));
    c.tick(16);
    let of = |names: &[&str]| {
        let mut off: Vec<_> = names.iter().map(|n| (0, action(n), true)).collect();
        off.sort_by_key(|o| ["INPUT_JUMP", "INPUT_ATTACK"].iter().position(|n| action(n) == o.1));
        BlockedControls { off, ..Default::default() }
    };
    assert_eq!(host.borrow().blocked, of(&["INPUT_JUMP", "INPUT_ATTACK"]));
    c.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: "a".into() }));
    c.tick(32);
    assert_eq!(host.borrow().blocked, of(&["INPUT_ATTACK"]));
    // The session ends: nothing stays off.
    c.on_link_event(&LinkEvent::Closed(revived_net::CloseReason::Shutdown));
    c.tick(48);
    assert_eq!(host.borrow().blocked, BlockedControls::default());
}

#[test]
fn a_game_without_the_natives_keeps_its_controls() {
    let host = Rc::new(RefCell::new(MockHost::default()));
    host.borrow_mut().off.insert(Feature::Controls, "not in this game".into());
    let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
    begin(&mut c, "t", "c.lua", "CreateThread(function() for i = 1, 3 do DisableControlAction(0, 24, true) DisableAllControlActions(0) print(IsControlEnabled(0, 24)) Wait(0) end end)");
    for t in 1..=3 {
        c.tick(t * 16);
    }
    assert_eq!(host.borrow().blocked, BlockedControls::default());
    let log = c.take_log();
    assert_eq!(log.iter().filter(|l| l.contains("not in this game")).count(), 2, "once for each native: {log:?}");
}
