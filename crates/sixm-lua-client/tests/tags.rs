//! Checkpoints and gamer tags against the mock game: what is drawn, from where it can be seen, limits, and what is left when a
//! resource stops, from Lua and JavaScript.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::rc::Rc;

use revived_net::proto::resource::{self, FileList};
use revived_net::proto::{Event, PlayerState};
use revived_net::LinkEvent;
use sixm_lua_client::{remote_ped, Anchor, ClientScripts, Draw, EntityInfo, EntityKind, Feature, Limits, MockHost, Stroke, MAX_CHECKPOINTS_PER_RESOURCE, MAX_TAGS_PER_RESOURCE};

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

fn drawn(h: &Rc<RefCell<MockHost>>) -> Vec<Draw> {
    h.borrow().drawn.clone()
}

/// Every text drawn, with its colour.
fn texts(h: &Rc<RefCell<MockHost>>) -> Vec<(String, [u8; 4])> {
    drawn(h).into_iter().filter_map(|d| if let Draw::Text { text, style, .. } = d { Some((text, style.rgba)) } else { None }).collect()
}

fn names(h: &Rc<RefCell<MockHost>>) -> Vec<String> {
    texts(h).into_iter().map(|(t, _)| t).collect()
}

fn shapes(h: &Rc<RefCell<MockHost>>) -> usize {
    drawn(h).iter().filter(|d| matches!(d, Draw::Shape { .. })).count()
}

fn rects(h: &Rc<RefCell<MockHost>>) -> Vec<([f32; 2], [u8; 4])> {
    drawn(h).into_iter().filter_map(|d| if let Draw::Rect { size, rgba, .. } = d { Some((size, rgba)) } else { None }).collect()
}

fn paths(h: &Rc<RefCell<MockHost>>) -> Vec<(Vec<[f64; 3]>, [u8; 4], Stroke)> {
    drawn(h).into_iter().filter_map(|d| if let Draw::Path { points, rgba, how } = d { Some((points, rgba, how)) } else { None }).collect()
}

fn bea(c: &mut ClientScripts, pos: [f64; 3]) {
    c.on_link_event(&LinkEvent::Event(Event::Join { id: 7, name: "Bea".into() }));
    c.set_remote_players([(7, PlayerState { pos, health: 100, armor: 50, model: 0xAB, ..Default::default() })]);
}

#[test]
fn a_checkpoint_stays_until_it_is_deleted() {
    let (mut c, host) = setup();
    let mut t = 0;
    deliver(&mut c, "race", "c.lua", r#"
        cp = CreateCheckpoint(0, vector3(100.0, 230.0, 30.0), vector3(100.0, 330.0, 30.0), 8.0, 255, 134, 88, 200, 0)
        SetCheckpointCylinderHeight(cp, 4.0, 9.0, 12.0)
        SetCheckpointIconRgba(cp, 1, 2, 3, 250)
        RegisterCommand('paint', function() SetCheckpointRgba(cp, 9, 8, 7, 100); SetCheckpointIconHeight(cp, 3.0) end)
        RegisterCommand('gone', function() DeleteCheckpoint(cp); DeleteCheckpoint(cp); DeleteCheckpoint(77) end)
        print(cp)
    "#);
    assert_eq!(c.take_log()[1..], ["[race] 1"]);
    run(&mut c, &mut t, 3);
    let Draw::Marker(m) = drawn(&host)[0] else { panic!("{:?}", drawn(&host)) };
    assert_eq!((m.kind, m.pos, m.rgba, m.scale), (1, [100.0, 230.0, 30.0], [255, 134, 88, 200], [8.0, 8.0, 9.0]));
    // One arrowhead, two metres up, pointing north to the next checkpoint.
    let arrow = paths(&host);
    assert_eq!(arrow.len(), 3);
    assert!(arrow.iter().all(|(_, rgba, _)| *rgba == [1, 2, 3, 250]));
    let tip = arrow[0].0[1];
    assert!(tip[1] > 230.0 && (tip[0] - 100.0).abs() < 1e-9 && (tip[2] - 32.0).abs() < 1e-9, "{tip:?}");
    assert!(arrow[2].0.iter().all(|p| p[1] < 230.0), "its wings are behind the tip: {arrow:?}");

    // Near it, the cylinder is lower.
    host.borrow_mut().player.as_mut().unwrap().pos = [100.0, 219.0, 30.0];
    c.run_command("paint");
    run(&mut c, &mut t, 1);
    let Draw::Marker(m) = drawn(&host)[0] else { panic!() };
    assert_eq!((m.scale[2], m.rgba), (4.0, [9, 8, 7, 100]));
    assert!((paths(&host)[0].0[1][2] - 36.0).abs() < 1e-9);

    c.run_command("gone");
    run(&mut c, &mut t, 1);
    assert!(drawn(&host).is_empty());
}

#[test]
fn checkpoint_types_have_their_bodies_and_icons() {
    let (mut c, host) = setup();
    let mut t = 0;
    deliver(&mut c, "types", "c.lua", r#"
        local cp
        RegisterCommand('type', function(_, args)
            if cp then DeleteCheckpoint(cp) end
            cp = CreateCheckpoint(tonumber(args[1]), 100.0, 230.0, 30.0, 100.0, 330.0, 30.0, 8.0, 255, 255, 255, 255, tonumber(args[2] or 0))
        end)
    "#);
    let mut show = |what: &str| {
        c.run_command(&format!("type {what}"));
        run(&mut c, &mut t, 1);
        assert!(paths(&host).iter().flat_map(|(p, ..)| p).flatten().all(|v| v.is_finite()));
        let body = drawn(&host).iter().filter(|d| matches!(d, Draw::Marker(_))).count();
        (body, paths(&host).len())
    };
    assert_eq!(show("2"), (1, 9), "three arrows");
    assert_eq!(show("4"), (1, 17), "a flag of 16 squares and its edge");
    assert_eq!(show("42"), (0, 2), "a ring");
    assert_eq!(show("12"), (0, 5), "a ring and an arrow");
    assert_eq!(show("17"), (0, 3), "an arrow alone");
    assert_eq!(show("47"), (1, 0), "a cylinder alone");
    assert_eq!(show("44 7"), (1, 1), "a digit of one stroke");
    assert_eq!(show("44 47"), (1, 3), "4 has two");
    assert_eq!(show("44 127"), (1, 4), "three arrowheads and a 7");
    assert_eq!(show("44 100000"), (1, 1));
    assert_eq!(show("-5 -5"), (1, 0));
    // A flat icon faces the camera, which is south of it: it is as wide from west to east as it can be.
    show("4");
    assert!(paths(&host).iter().flat_map(|(p, ..)| p).all(|p| (p[1] - 230.0).abs() < 1e-9));
}

#[test]
fn far_checkpoints_arent_drawn_and_the_nearest_come_first() {
    let (mut c, host) = setup();
    let mut t = 0;
    deliver(&mut c, "many", "c.lua", r#"
        for i = 1, 100 do CreateCheckpoint(47, 100.0, 200.0 + i, 30.0, 0.0, 0.0, 0.0, 2.0, 255, 255, 255, 255, 0) end
        CreateCheckpoint(47, 100.0, 5000.0, 30.0, 0.0, 0.0, 0.0, 2.0, 255, 255, 255, 255, 0)
    "#);
    run(&mut c, &mut t, 1);
    let ys: Vec<f64> = drawn(&host).iter().filter_map(|d| if let Draw::Marker(m) = d { Some(m.pos[1]) } else { None }).collect();
    assert_eq!((ys.len(), ys[0], ys[63]), (64, 264.0, 201.0));
}

#[test]
fn checkpoints_have_a_limit_and_go_with_their_resource() {
    let (mut c, host) = setup();
    let mut t = 0;
    deliver(&mut c, "greedy", "c.lua", r#"
        local last, made = 0, 0
        for i = 1, 200 do
            last = CreateCheckpoint(47, 100.0, 230.0, 30.0, 0.0, 0.0, 0.0, 2.0, 255, 255, 255, 255, 0)
            if last ~= 0 then made = made + 1 end
        end
        print(made, last, pcall(CreateCheckpoint, 0, 0/0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 1, 1, 1, 1, 0))
    "#);
    let log = c.take_log();
    assert!(log[1].contains("CreateCheckpoint: this resource has 128 checkpoints"), "{log:?}");
    assert!(log[2].starts_with(&format!("[greedy] {MAX_CHECKPOINTS_PER_RESOURCE}\t0\tfalse\t")), "{log:?}");
    assert_eq!(log.len(), 3);
    deliver(&mut c, "js", "c.js", "const cp = CreateCheckpoint(4, 100, 230, 30, 0, 0, 0, 2, 1, 2, 3, 255, 0); SetCheckpointCylinderHeight(cp, 3, 3, 0); console.log(cp > 0);");
    assert_eq!(c.take_log(), ["started js", "[js] true"]);
    stop(&mut c, "greedy");
    assert_eq!(c.take_log(), ["[greedy] cleanup: 128 checkpoints, 0 gamer tags and 0 voice submixes removed", "stopped greedy"]);
    run(&mut c, &mut t, 1);
    let markers: Vec<_> = drawn(&host).into_iter().filter_map(|d| if let Draw::Marker(m) = d { Some((m.rgba, m.scale[2])) } else { None }).collect();
    assert_eq!(markers, [([1, 2, 3, 255], 3.0)], "another resource's stays");
}

/// FiveM's documentation has this example: a name over a ped, then its parts one by one.
#[test]
fn a_fake_tag_shows_what_the_script_turns_on() {
    let (mut c, host) = setup();
    let mut t = 0;
    host.borrow_mut().entities.insert(500, EntityInfo { kind: EntityKind::Ped, model: 1, pos: [100.0, 210.0, 30.0], heading: 0.0, health: 150, max_health: 200, armour: 0, vehicle: 0, weapon: 0, upright: 1.0 });
    deliver(&mut c, "shop", "c.lua", r#"
        tag = CreateFakeMpGamerTag(500, 'Ana ~r~<b>', false, false, 'SIX', 12)
        RegisterCommand('all', function() SetMpGamerTagVisibilityAll(tag, true) end)
        RegisterCommand('none', function() SetMpGamerTagVisibilityAll(tag, false) end)
        RegisterCommand('health', function() SetMpGamerTagVisibility(tag, 2, true); SetMpGamerTagAlpha(tag, 2, 255); SetMpGamerTagHealthBarColour(tag, 6) end)
        RegisterCommand('own', function() SetMpGamerTagDisablePlayerHealthSync(tag, true); SetMpGamerTagOverridePlayerHealth(tag, 1, 4) end)
        RegisterCommand('talk', function() SetMpGamerTagVisibility(tag, 4, 1); SetMpGamerTagColour(tag, 4, 18) end)
        RegisterCommand('wanted', function() SetMpGamerTagWantedLevel(tag, 3); SetMpGamerTagVisibility(tag, 7, true) end)
        RegisterCommand('rename', function()
            SetMpGamerTagName(tag, 'Bo'); SetMpGamerTagColour(tag, 0, 6); SetMpGamerTagBigText(tag, 'hey'); SetMpGamerTagVisibility(tag, 3, true)
            SetMpGamerTagVisibility(tag, 0, true); SetMpGamerTagColour(tag, 99, 6); SetMpGamerTagColour(tag, 0, 9999)
            SixM.SetMpGamerTagRgb(tag, 3, 1, 2, 3)
        end)
        RegisterCommand('gone', function() RemoveMpGamerTag(tag); print(IsMpGamerTagActive(tag), IsMpGamerTagFree(tag)) end)
        print(tag, IsMpGamerTagActive(tag), IsMpGamerTagFree(tag), IsMpGamerTagMovieActive(), CreateFakeMpGamerTag(999, 'x', false, false, '', 0))
    "#);
    assert_eq!(c.take_log()[1..], ["[shop] CreateFakeMpGamerTag: no ped 999 (logged once)", "[shop] 256\ttrue\tfalse\ttrue\t-1"]);
    run(&mut c, &mut t, 2);
    assert_eq!(texts(&host), [("Ana ~r~<b>".to_string(), [240, 240, 240, 255])], "only the name at first");
    assert!(matches!(&drawn(&host)[0], Draw::Text { at: Anchor::World([x, y, z], _), .. } if (*x, *y) == (100.0, 210.0) && *z > 31.0));

    c.run_command("health");
    run(&mut c, &mut t, 1);
    let bars = rects(&host);
    assert_eq!(bars.len(), 2, "the back and the health, no armour");
    let whole = bars[1].0[0] / 0.75;
    assert_eq!(bars[1].1, [224, 50, 50, 255]);
    c.run_command("own");
    run(&mut c, &mut t, 1);
    assert!((rects(&host)[1].0[0] / whole - 0.25).abs() < 1e-3);

    c.run_command("none");
    run(&mut c, &mut t, 1);
    assert!(drawn(&host).is_empty());
    c.run_command("talk");
    run(&mut c, &mut t, 1);
    assert_eq!((shapes(&host), names(&host).len()), (3, 0), "the loudspeaker");
    assert!(drawn(&host).iter().all(|d| matches!(d, Draw::Shape { rgba: [114, 204, 114, 255], .. })));
    c.run_command("none");
    c.run_command("wanted");
    c.run_command("rename");
    run(&mut c, &mut t, 1);
    assert_eq!(texts(&host), [("Bo".into(), [224, 50, 50, 255]), ("hey".into(), [1, 2, 3, 255]), ("3".into(), [255, 255, 255, 255])]);
    c.run_command("all");
    run(&mut c, &mut t, 1);
    assert!(names(&host).contains(&"[SIX]".to_string()) && names(&host).contains(&"12".to_string()), "{:?}", names(&host));

    c.take_log();
    c.run_command("gone");
    assert_eq!(c.take_log(), ["[shop] false\ttrue"]);
    run(&mut c, &mut t, 1);
    assert!(drawn(&host).is_empty());
}

#[test]
fn a_players_tag_starts_hidden_and_goes_when_they_leave() {
    let (mut c, host) = setup();
    let mut t = 0;
    bea(&mut c, [110.0, 210.0, 30.0]);
    deliver(&mut c, "names", "c.lua", r#"
        local player = GetPlayerFromServerId(7)
        tag = CreateMpGamerTagWithCrewColor(player, GetPlayerName(player), false, false, 'SIX', 0, 10, 20, 30)
        print(tag, IsMpGamerTagActive(7), CreateMpGamerTagWithCrewColor(GetPlayerPed(player), 'Bea', false, false, 'SIX', 0, 10, 20, 30),
            CreateMpGamerTagWithCrewColor(99, 'x', false, false, '', 0, 0, 0, 0), CreateMpGamerTagWithCrewColor(PlayerId(), 'me', false, false, '', 0, 0, 0, 0))
        RegisterCommand('show', function() for _, i in ipairs({ 0, 1, 2 }) do SetMpGamerTagVisibility(7, i, true); SetMpGamerTagAlpha(7, i, 200) end end)
        RegisterCommand('active', function() print(IsMpGamerTagActive(7)) end)
    "#);
    assert_eq!(c.take_log()[1..], ["[names] CreateMpGamerTagWithCrewColor: there is no such player (logged once)", "[names] 7\ttrue\t7\t-1\t4"]);
    run(&mut c, &mut t, 1);
    assert!(drawn(&host).is_empty());
    c.run_command("show");
    run(&mut c, &mut t, 1);
    assert_eq!(texts(&host), [("[SIX]".into(), [10, 20, 30, 200]), ("Bea".into(), [240, 240, 240, 200])]);
    let bars = rects(&host);
    assert_eq!(bars.len(), 4, "armour over health: {bars:?}");
    assert!((bars[1].0[0] - bars[3].0[0]).abs() < 1e-6, "both half full");

    c.on_link_event(&LinkEvent::Event(Event::Leave { id: 7 }));
    c.run_command("active");
    assert_eq!(c.take_log(), ["[names] false"]);
}

#[test]
fn tags_far_away_or_behind_a_wall_are_hidden() {
    let (mut c, host) = setup();
    let mut t = 0;
    bea(&mut c, [100.0, 250.0, 30.0]);
    const TAG: &str = "CreateFakeMpGamerTag(GetPlayerPed(7), 'Bea', false, false, '', 0)";
    deliver(&mut c, "names", "c.lua", &format!("{TAG}; RegisterCommand('near', function() SetMpGamerTagsVisibleDistance(20.0) end)"));
    run(&mut c, &mut t, 1);
    assert_eq!(names(&host), ["Bea"]);
    assert_eq!(host.borrow().watched, BTreeSet::from([remote_ped(7)]), "the host asks the game about it");
    host.borrow_mut().hidden.insert(remote_ped(7));
    run(&mut c, &mut t, 1);
    assert!(names(&host).is_empty(), "behind a wall");
    host.borrow_mut().hidden.clear();
    run(&mut c, &mut t, 1);
    assert_eq!(names(&host), ["Bea"]);

    c.run_command("near");
    run(&mut c, &mut t, 1);
    assert!(names(&host).is_empty(), "60 m from the camera");
    assert!(host.borrow().watched.is_empty(), "and the game isn't asked about it");
    // The distance was that resource's wish.
    stop(&mut c, "names");
    deliver(&mut c, "other", "c.lua", TAG);
    run(&mut c, &mut t, 1);
    assert_eq!(names(&host), ["Bea"]);
    c.set_remote_players([(7, PlayerState { pos: [100.0, 291.0, 30.0], health: 100, ..Default::default() })]);
    run(&mut c, &mut t, 1);
    assert!(names(&host).is_empty(), "101 m");
    c.set_remote_players([]);
    run(&mut c, &mut t, 1);
    assert!(names(&host).is_empty(), "not in this game");
}

#[test]
fn a_game_that_cant_tell_walls_says_so_and_shows_the_tag() {
    let (mut c, host) = setup();
    let mut t = 0;
    host.borrow_mut().off.insert(Feature::Sight, "not found in this build".into());
    host.borrow_mut().hidden.insert(remote_ped(7));
    bea(&mut c, [100.0, 250.0, 30.0]);
    deliver(&mut c, "names", "c.js", "CreateFakeMpGamerTag(GetPlayerPed(7), 'Bea', false, false, '', 0); CreateFakeMpGamerTag(GetPlayerPed(7), 'Bea', false, false, '', 0);");
    let log = c.take_log();
    assert_eq!(log[1..], ["[names] Hiding gamer tags behind walls is turned off in this game (not found in this build); calls do nothing"]);
    run(&mut c, &mut t, 1);
    assert_eq!(names(&host), ["Bea", "Bea"]);
}

/// A name that is a table must not run code of the script's in the middle of a change, or bring a text of any length.
#[test]
fn a_name_is_only_text() {
    let (mut c, host) = setup();
    let mut t = 0;
    deliver(&mut c, "sly", "c.lua", r#"
        local tag
        local sly = setmetatable({}, { __tostring = function()
            SetMpGamerTagWantedLevel(tag or 0, 1); IsMpGamerTagActive(1)
            return ('x'):rep(100000)
        end })
        tag = CreateFakeMpGamerTag(PlayerPedId(), sly, false, false, sly, 0)
        SetMpGamerTagName(tag, sly); SetMpGamerTagBigText(tag, sly)
        CreateFakeMpGamerTag(PlayerPedId(), ('y'):rep(100000), false, false, '', 0)
        CreateFakeMpGamerTag(PlayerPedId(), 42, false, false, '', 0)
    "#);
    run(&mut c, &mut t, 1);
    let mut got = names(&host);
    got.sort();
    assert_eq!(got, ["42".to_string(), "y".repeat(128)]);
}

#[test]
fn tags_have_a_limit_and_go_with_their_resource() {
    let (mut c, host) = setup();
    let mut t = 0;
    deliver(&mut c, "greedy", "c.lua", r#"
        local made = 0
        for i = 1, 300 do if CreateFakeMpGamerTag(PlayerPedId(), 'x', false, false, '', 0) >= 0 then made = made + 1 end end
        print(made)
    "#);
    let log = c.take_log();
    assert!(log[1].contains("this resource has 256 gamer tags"), "{log:?}");
    assert_eq!(log[2], format!("[greedy] {MAX_TAGS_PER_RESOURCE}"));
    run(&mut c, &mut t, 1);
    assert_eq!(names(&host).len(), 64, "what one frame draws is bounded");
    stop(&mut c, "greedy");
    assert_eq!(c.take_log(), ["[greedy] cleanup: 0 checkpoints, 256 gamer tags and 0 voice submixes removed", "stopped greedy"]);
    run(&mut c, &mut t, 1);
    assert!(drawn(&host).is_empty());
}
