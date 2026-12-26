//! `IsControlJustPressed` and the like: FiveM's numbered controls read from the keyboard and mouse.

use std::cell::RefCell;
use std::rc::Rc;

use revived_net::proto::resource::{self, FileList};
use revived_net::proto::Event;
use revived_net::LinkEvent;
use sixm_lua_client::{ClientScripts, Limits, MockHost};

fn setup(file: &str, code: &str) -> (ClientScripts, Rc<RefCell<MockHost>>) {
    let host = Rc::new(RefCell::new(MockHost::default()));
    let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
    c.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![] });
    let files = vec![(file.to_string(), code.as_bytes().to_vec())];
    let list = FileList::of(&files).encode();
    c.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: "t".into(), list: resource::digest(&list), size: list.len() as u32 }));
    for ev in [&list, &files[0].1].into_iter().flat_map(|b| resource::split(b)) {
        c.on_link_event(&LinkEvent::Event(ev));
    }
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
