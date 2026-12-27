//! SixM v0.2 (protocol 13): client scripts' animations, scenarios, props and attachments against the mock game:
//! what the game is asked, what goes to the server, what other players' events do here, cleanup when a
//! resource stops or a player leaves, and turned-off groups.

use std::cell::RefCell;
use std::rc::Rc;

use revived_net::proto::anim::{anim_flags, clear_how};
use revived_net::proto::resource::{self, FileList};
use revived_net::proto::{EntityRef, Event, PlayerState};
use revived_net::LinkEvent;
use sixm_lua_client::{remote_ped, ClientScripts, EntityKind, Feature, Limits, MockHost, BONE_TAG, LOCAL_PED};

const PHONE: u64 = 0x0000_0001_7777_0001;
const ME: u8 = 4;
const OTHER: u8 = 7;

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

fn setup() -> (ClientScripts, Rc<RefCell<MockHost>>) {
    let mut m = MockHost { player: Some(PlayerState { pos: [1.0, 2.0, 3.0], health: 200, ..Default::default() }), ..Default::default() };
    m.models.insert(PHONE, EntityKind::Object);
    m.remote_peds.insert(OTHER);
    let host = Rc::new(RefCell::new(m));
    let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
    c.on_link_event(&LinkEvent::Joined { player_id: ME, players: vec![(OTHER, "other".into())] });
    let _ = c.tick(0);
    (c, host)
}

/// Ticks `n` frames 10 ms apart from `t`; returns the wire events.
fn run(c: &mut ClientScripts, t: &mut u64, n: usize) -> Vec<Event> {
    let mut out = Vec::new();
    for _ in 0..n {
        *t += 10;
        out.extend(c.tick(*t));
    }
    out.retain(|e| matches!(e, Event::Anim { .. } | Event::AnimStop { .. } | Event::TaskClear { .. } | Event::Scenario { .. } | Event::Attach { .. } | Event::Detach { .. }));
    out
}

fn printed(c: &mut ClientScripts) -> Vec<String> {
    c.take_log()
}

const DANCER: &str = r#"
RegisterCommand('dance', function()
    RequestAnimDict('anim@dance')
    while not HasAnimDictLoaded('anim@dance') do Wait(0) end
    TaskPlayAnim(PlayerPedId(), 'anim@dance', 'loop', 8.0, -8.0, -1, 1, 0, false, false, false)
    TaskPlayAnim(PlayerPedId(), 'gestures', 'wave', 8.0, -8.0, -1, 48, 0, false, false, false)
    print('dancing', IsEntityPlayingAnim(PlayerPedId(), 'anim@dance', 'loop', 3), IsEntityPlayingAnim(PlayerPedId(), 'gestures', 'wave', 3))
end)
RegisterCommand('check', function()
    print('check', IsEntityPlayingAnim(PlayerPedId(), 'anim@dance', 'loop', 3), IsEntityPlayingAnim(PlayerPedId(), 'gestures', 'wave', 3),
        IsPedUsingAnyScenario(PlayerPedId()), IsPedUsingScenario(PlayerPedId(), 'world_human_smoking'))
end)
RegisterCommand('stop', function() StopAnimTask(PlayerPedId(), 'anim@dance', 'loop', 3.0) end)
RegisterCommand('smoke', function() TaskStartScenarioInPlace(PlayerPedId(), 'WORLD_HUMAN_SMOKING', 0, true) end)
RegisterCommand('clear', function() ClearPedTasks(PlayerPedId()) end)
RegisterCommand('phone', function()
    RequestModel(0x177770001)
    while not HasModelLoaded(0x177770001) do Wait(0) end
    phone = CreateObject(0x177770001, 0.0, 0.0, 0.0, true, true, false)
    AttachEntityToEntity(phone, PlayerPedId(), GetPedBoneIndex(PlayerPedId(), 28422), 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, true, true, false, false, 2, true)
    print('phone', IsEntityAttached(phone), IsEntityAttachedToEntity(phone, PlayerPedId()), GetEntityAttachedTo(phone) == PlayerPedId())
end)
RegisterCommand('drop', function() DeleteObject(phone) end)
RegisterCommand('carry', function()
    local other = GetPlayerPed(GetPlayerFromServerId(7))
    AttachEntityToEntity(PlayerPedId(), other, 0, 0.0, 0.3, 0.6, 0.0, 0.0, 0.0, false, false, false, true, 2, true)
    print('carried', GetEntityAttachedTo(PlayerPedId()) == other, other ~= 0)
end)
RegisterCommand('uncarry', function() DetachEntity(PlayerPedId(), true, false) end)
RegisterCommand('watch', function()
    local other = GetPlayerPed(7)
    print('watch', IsEntityPlayingAnim(other, 'anim@sit', 'idle', 3))
end)
RegisterCommand('raw', function() TaskPlayAnim(PlayerPedId(), 'a', 'b', 8.0, 8.0, -1, 1, 0) end)
RegisterCommand('bad', function() print('bad', pcall(TaskPlayAnim, PlayerPedId(), 'has space', 'x')) end)
"#;

#[test]
fn local_animations_reach_the_game_and_the_server() {
    let (mut c, host) = setup();
    let mut t = 0;
    deliver(&mut c, "dancer", DANCER);
    c.run_command("dance");
    let out = run(&mut c, &mut t, 5);
    assert_eq!(out.len(), 2, "{out:?}");
    assert!(matches!(&out[0], Event::Anim { ped: EntityRef::Player(ME), dict, flags: 1, .. } if dict == "anim@dance"));
    assert!(matches!(&out[1], Event::Anim { flags: 48, .. }));
    let names: Vec<String> = host.borrow().playing[&LOCAL_PED].iter().map(|a| a.name.clone()).collect();
    assert_eq!(names, ["loop", "wave"]);
    assert!(printed(&mut c).iter().any(|l| l.contains("dancing\ttrue\ttrue")));
    // A one-shot reads as playing for a while; a loop until stopped.
    run(&mut c, &mut t, 400);
    c.run_command("check");
    assert!(printed(&mut c).iter().any(|l| l.contains("check\ttrue\tfalse\tfalse\tfalse")));
    c.run_command("stop");
    let out = run(&mut c, &mut t, 1);
    assert!(matches!(&out[..], [Event::AnimStop { ped: EntityRef::Player(ME), name, blend_out, .. }] if name == "loop" && *blend_out == 3.0));
    // A scenario replaces the full-body task; ClearPedTasks ends it.
    c.run_command("smoke");
    c.run_command("check");
    let out = run(&mut c, &mut t, 1);
    assert!(matches!(&out[..], [Event::Scenario { name, flags: 2, .. }] if name == "WORLD_HUMAN_SMOKING"));
    assert!(printed(&mut c).iter().any(|l| l.contains("check\tfalse\tfalse\ttrue\ttrue")));
    c.run_command("clear");
    let out = run(&mut c, &mut t, 1);
    assert_eq!(out, [Event::TaskClear { id: 0, ped: EntityRef::Player(ME), how: clear_how::TASKS }]);
    assert!(host.borrow().scenarios.is_empty());
    c.run_command("bad");
    run(&mut c, &mut t, 1);
    assert!(printed(&mut c).iter().any(|l| l.contains("bad\tfalse") && l.contains("printable ASCII")));
}

#[test]
fn props_and_carries_are_attachments_others_see() {
    let (mut c, host) = setup();
    let mut t = 0;
    deliver(&mut c, "dancer", DANCER);
    c.run_command("phone");
    let out = run(&mut c, &mut t, 5);
    assert!(printed(&mut c).iter().any(|l| l.contains("phone\ttrue\ttrue\ttrue")));
    let [Event::Attach { entity: EntityRef::Prop { owner: ME, key, model: PHONE }, to: EntityRef::Player(ME), bone, flags, .. }] = out[..] else { panic!("{out:?}") };
    assert_eq!(bone, BONE_TAG | 28422);
    assert_eq!(flags, 1 | 8); // soft pinning, fixed rotation
    c.run_command("drop");
    let out = run(&mut c, &mut t, 1);
    assert!(matches!(&out[..], [Event::Detach { entity: EntityRef::Prop { owner: ME, key: k, .. }, .. }] if *k == key));
    // Our own ped on another player's.
    c.run_command("carry");
    let out = run(&mut c, &mut t, 1);
    assert!(printed(&mut c).iter().any(|l| l.contains("carried\ttrue\ttrue")));
    assert!(matches!(&out[..], [Event::Attach { entity: EntityRef::Player(ME), to: EntityRef::Player(OTHER), .. }]));
    assert_eq!(host.borrow().attached[&LOCAL_PED].to, remote_ped(OTHER));
    c.run_command("uncarry");
    let out = run(&mut c, &mut t, 1);
    assert_eq!(out, [Event::Detach { id: 0, entity: EntityRef::Player(ME), flags: 1 }]);
}

#[test]
fn other_players_animations_and_props_play_here_and_go_with_them() {
    let (mut c, host) = setup();
    let mut t = 0;
    deliver(&mut c, "dancer", DANCER);
    let other = EntityRef::Player(OTHER);
    c.on_link_event(&LinkEvent::Event(Event::Anim { id: OTHER, ped: other, dict: "anim@sit".into(), name: "idle".into(), blend_in: 8.0, blend_out: 8.0, duration_ms: -1, flags: anim_flags::LOOP, rate: 0.0 }));
    let prop = EntityRef::Prop { owner: OTHER, key: 3, model: PHONE };
    c.on_link_event(&LinkEvent::Event(Event::Attach { id: OTHER, entity: prop, to: other, bone: BONE_TAG | 28422, offset: [0.0; 3], rot: [0.0; 3], flags: 0 }));
    assert_eq!(host.borrow().playing[&remote_ped(OTHER)][0].name, "idle");
    assert_eq!(c.prop_copies(), 0, "waits for the model");
    let out = run(&mut c, &mut t, 3);
    assert!(out.is_empty(), "nothing goes back: {out:?}");
    assert_eq!(c.prop_copies(), 1);
    let copy = *host.borrow().attached.iter().find(|(_, a)| a.to == remote_ped(OTHER)).expect("attached").0;
    c.run_command("watch");
    run(&mut c, &mut t, 1);
    assert!(printed(&mut c).iter().any(|l| l.contains("watch\ttrue")));
    // A server script's clear on our own ped plays here and isn't sent back.
    c.on_link_event(&LinkEvent::Event(Event::TaskClear { id: 0, ped: EntityRef::Player(ME), how: clear_how::IMMEDIATELY }));
    assert!(host.borrow().tasks_cleared.contains(&(LOCAL_PED, clear_how::IMMEDIATELY)));
    assert!(run(&mut c, &mut t, 1).is_empty());
    // Its prop comes off: the copy goes. A new one goes when its owner leaves.
    c.on_link_event(&LinkEvent::Event(Event::Detach { id: OTHER, entity: prop, flags: 0 }));
    assert!(!host.borrow().entities.contains_key(&copy));
    c.on_link_event(&LinkEvent::Event(Event::Attach { id: OTHER, entity: prop, to: other, bone: 0, offset: [0.0; 3], rot: [0.0; 3], flags: 0 }));
    run(&mut c, &mut t, 3);
    assert_eq!(c.prop_copies(), 1);
    c.on_link_event(&LinkEvent::Event(Event::Leave { id: OTHER }));
    assert_eq!(c.prop_copies(), 0);
    assert!(host.borrow().entities.values().all(|e| e.kind != EntityKind::Object));
}

#[test]
fn a_stopping_resource_ends_what_it_started_and_turned_off_groups_do_nothing() {
    let (mut c, host) = setup();
    let mut t = 0;
    deliver(&mut c, "dancer", DANCER);
    c.run_command("dance");
    c.run_command("phone");
    run(&mut c, &mut t, 5);
    c.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: "dancer".into() }));
    let out = run(&mut c, &mut t, 1);
    assert_eq!(out.iter().filter(|e| matches!(e, Event::AnimStop { .. })).count(), 2, "{out:?}");
    assert!(out.iter().any(|e| matches!(e, Event::Detach { entity: EntityRef::Prop { owner: ME, .. }, .. })));
    assert!(host.borrow().playing.get(&LOCAL_PED).is_none_or(|l| l.is_empty()));
    assert!(printed(&mut c).iter().any(|l| l.contains("animations, scenarios and attachments ended")));
    // Animations off: nothing played, nothing sent, one line logged.
    host.borrow_mut().off.insert(Feature::Animations, "not mapped".into());
    deliver(&mut c, "dancer2", DANCER);
    c.run_command("raw");
    c.run_command("raw");
    let out = run(&mut c, &mut t, 3);
    assert!(out.is_empty(), "{out:?}");
    let log = printed(&mut c);
    assert_eq!(log.iter().filter(|l| l.contains("TaskPlayAnim is turned off")).count(), 1, "{log:?}");
}
