//! SixM v0.6: the stock admin menu's client script (resources/[sixm]/adminmenu) against the mock game: noclip holds
//! and flies the ped with its keys, teleports, the server's freeze, weather and time through state bags, heal,
//! spectating (and its fallback where the game can't), and letting everything go when the resource stops.

use std::cell::RefCell;
use std::rc::Rc;

use revived_net::proto::netevent::{pack, split, Arg};
use revived_net::proto::resource::{self, FileList};
use revived_net::proto::{BagId, Event, PlayerState, Value};
use revived_net::LinkEvent;
use sixm_lua_client::{hash_key, ClientScripts, Feature, Limits, MockHost, LOCAL_PED};

const MENU: &str = include_str!("../../../resources/[sixm]/adminmenu/client.lua");
const ME: u8 = 4;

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

fn server_event(c: &mut ClientScripts, name: &str, args: &[Arg]) {
    for ev in split(name, &pack(args)).unwrap() {
        c.on_link_event(&LinkEvent::Event(ev));
    }
}

fn state(c: &mut ClientScripts, bag: BagId, key: &str, rev: u64, value: Option<Value>) {
    c.on_link_event(&LinkEvent::Event(Event::StateSet { bag, key: key.into(), rev, value }));
}

fn run(c: &mut ClientScripts, t: &mut u64, ms: u64) -> Vec<Event> {
    let mut out = Vec::new();
    let end = *t + ms;
    while *t < end {
        *t += 50;
        out.extend(c.tick(*t));
    }
    out
}

fn s(text: &str) -> Arg {
    Arg::Str(text.as_bytes().to_vec())
}

fn setup() -> (ClientScripts, Rc<RefCell<MockHost>>, u64) {
    let mut host = MockHost { player: Some(PlayerState { pos: [100.0, 200.0, 30.0], health: 120, ..Default::default() }), ..Default::default() };
    host.weather_types.insert(hash_key(b"RAIN") as u32);
    let host = Rc::new(RefCell::new(host));
    let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
    c.on_link_event(&LinkEvent::Joined { player_id: ME, players: vec![] });
    let _ = c.tick(0);
    deliver(&mut c, "adminmenu", MENU);
    let mut t = 0;
    let out = run(&mut c, &mut t, 200);
    assert!(out.iter().any(|e| matches!(e, Event::ScriptEvent { .. })), "says hello to the server: {out:?}");
    (c, host, t)
}

fn errors(c: &mut ClientScripts) -> Vec<String> {
    // The mock has no browser, so the page's messages are dropped (said once); anything else failing counts.
    c.take_log().into_iter().filter(|l| (l.contains("error") || l.contains("failed")) && !l.contains("nui: has no open page")).collect()
}

#[test]
fn noclip_holds_the_ped_and_flies_it_with_its_keys() {
    let (mut c, host, mut t) = setup();
    server_event(&mut c, "adminmenu:noclip", &[Arg::Bool(true)]);
    run(&mut c, &mut t, 100);
    assert!(host.borrow().frozen.contains(&LOCAL_PED), "noclip holds the ped");

    // Heading 0 faces +y. One second of W at 10 m/s, then Space to rise; no long teleports.
    host.borrow_mut().held.insert("KEYBOARD:W".into());
    run(&mut c, &mut t, 1000);
    host.borrow_mut().held.clear();
    host.borrow_mut().held.insert("KEYBOARD:SPACE".into());
    run(&mut c, &mut t, 500);
    host.borrow_mut().held.clear();
    let p = host.borrow().player.unwrap().pos;
    assert!((p[0] - 100.0).abs() < 0.01, "{p:?}");
    assert!((p[1] - 210.0).abs() < 1.6, "about 10 m forward: {p:?}");
    assert!((p[2] - 35.0).abs() < 1.6, "about 5 m up: {p:?}");
    assert!(host.borrow().teleports.is_empty(), "flying moves the held ped directly");

    server_event(&mut c, "adminmenu:noclip", &[Arg::Bool(false)]);
    run(&mut c, &mut t, 100);
    assert!(!host.borrow().frozen.contains(&LOCAL_PED));
    host.borrow_mut().held.insert("KEYBOARD:W".into());
    run(&mut c, &mut t, 500);
    assert_eq!(host.borrow().player.unwrap().pos, p, "the keys do nothing once noclip is off");
    assert_eq!(errors(&mut c), Vec::<String>::new());
}

#[test]
fn the_server_moves_freezes_heals_and_sets_the_world() {
    let (mut c, host, mut t) = setup();
    server_event(&mut c, "adminmenu:teleport", &[Arg::Float(-5.0), Arg::Float(6.0), Arg::Float(7.5)]);
    run(&mut c, &mut t, 100);
    assert_eq!(host.borrow().teleports, [[-5.0, 6.0, 7.5]]);

    state(&mut c, BagId::Player(ME), "adminFrozen", 1, Some(Value::Bool(true)));
    run(&mut c, &mut t, 600);
    assert!(host.borrow().frozen.contains(&LOCAL_PED), "frozen by the server");
    state(&mut c, BagId::Player(ME), "adminFrozen", 2, None);
    run(&mut c, &mut t, 600);
    assert!(!host.borrow().frozen.contains(&LOCAL_PED), "and let go");

    server_event(&mut c, "adminmenu:healed", &[s("Ada")]);
    run(&mut c, &mut t, 100);
    assert_eq!(host.borrow().player.unwrap().health, 200);
    assert_eq!(host.borrow().notifications.last().map(String::as_str), Some("Ada healed you."));

    state(&mut c, BagId::Global, "adminWeather", 1, Some(Value::Str("RAIN".into())));
    state(&mut c, BagId::Global, "adminTime", 2, Some(Value::Str("22:05".into())));
    run(&mut c, &mut t, 600);
    {
        let h = host.borrow();
        assert!(h.weather_held && h.clock_held);
        assert_eq!(h.weather.to, hash_key(b"RAIN") as u32);
        assert_eq!(h.clock, [22, 5, 0]);
    }
    state(&mut c, BagId::Global, "adminTime", 3, None);
    run(&mut c, &mut t, 600);
    assert!(!host.borrow().clock_held, "back to the server's clock");

    server_event(&mut c, "adminmenu:announce", &[s("Ada"), s("restart soon")]);
    server_event(&mut c, "adminmenu:warned", &[s("Mo"), s("no ramming")]);
    run(&mut c, &mut t, 100);
    assert_eq!(host.borrow().chat, ["Announcement from Ada: restart soon", "Warning from Mo: no ramming"]);

    // Stopping the menu lets the game go.
    state(&mut c, BagId::Player(ME), "adminFrozen", 4, Some(Value::Bool(true)));
    run(&mut c, &mut t, 600);
    assert!(host.borrow().frozen.contains(&LOCAL_PED));
    c.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: "adminmenu".into() }));
    run(&mut c, &mut t, 100);
    let h = host.borrow();
    assert!(!h.frozen.contains(&LOCAL_PED) && !h.weather_held);
    drop(h);
    assert_eq!(errors(&mut c), Vec::<String>::new());
}

#[test]
fn spectating_where_the_game_can_and_a_fallback_where_it_cant() {
    let (mut c, host, mut t) = setup();
    server_event(&mut c, "adminmenu:spectate", &[Arg::Int(7), s("Bo")]);
    run(&mut c, &mut t, 100);
    assert_eq!(host.borrow().spectating, Some(7));
    server_event(&mut c, "adminmenu:teleport", &[Arg::Float(1.0), Arg::Float(2.0), Arg::Float(3.0)]);
    run(&mut c, &mut t, 100);
    assert_eq!(host.borrow().spectating, None, "a teleport ends spectating");

    host.borrow_mut().off.insert(Feature::Spectate, "not mapped".into());
    server_event(&mut c, "adminmenu:spectate", &[Arg::Int(7), s("Bo")]);
    run(&mut c, &mut t, 100);
    assert_eq!(host.borrow().spectating, None);
    let log = c.take_log();
    assert!(log.iter().any(|l| l.contains("SixM.SpectatePlayer is turned off in this game (not mapped)")), "{log:?}");
}
