//! SixM v0.2 (protocol 13): scripted animations, scenarios and attachments over the encoded wire: relayed with
//! the sender's id, refused on entities that aren't the sender's, replayed to late joiners and players moved
//! into the bucket, kept apart by routing bucket, cleaned up on leave, death and bucket moves, and started by
//! server scripts.

use super::*;
use revived_net::proto::anim::{anim_flags, clear_how, MAX_PROPS_PER_PLAYER};
use revived_net::proto::{hit_flags, EntityRef};
use revived_server::config::perms::{Perms, RolesConfig};
use revived_server::console::{Console, Source};
use revived_server::scripting::Scripting;
use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::Manager;

fn near(ci: usize) -> PlayerState {
    PlayerState { pos: [ci as f64 * 2.0, 0.0, 10.0], ..Default::default() }
}

fn steps(w: &mut World, n: usize) {
    for _ in 0..n {
        w.step(|ci, _| Some(near(ci)));
    }
}

fn world(n: usize) -> World {
    let mut w = World::new(Config::default());
    for ci in 0..n {
        w.add(cfg(&format!("a{ci}"), ""));
    }
    steps(&mut w, 10);
    w
}

fn smoke(ped: EntityRef) -> Event {
    Event::Anim { id: 0, ped, dict: "amb@world_human_smoking@male@male_a@base".into(), name: "base".into(), blend_in: 8.0, blend_out: 8.0, duration_ms: -1, flags: anim_flags::LOOP | anim_flags::UPPERBODY, rate: 0.0 }
}

fn prop(owner: u8, key: u16) -> EntityRef {
    EntityRef::Prop { owner, key, model: 0x0000_0001_DEAD_BEEF }
}

fn attach(entity: EntityRef, to: EntityRef) -> Event {
    Event::Attach { id: 0, entity, to, bone: 28422, offset: [0.01, 0.02, 0.0], rot: [0.0, 0.0, 90.0], flags: 0 }
}

/// The animation events client `ci` heard.
fn anims(c: &Client) -> Vec<Event> {
    c.events
        .iter()
        .filter_map(|e| match e {
            LinkEvent::Event(ev @ (Event::Anim { .. } | Event::AnimStop { .. } | Event::TaskClear { .. } | Event::Scenario { .. } | Event::Attach { .. } | Event::Detach { .. })) => Some(ev.clone()),
            _ => None,
        })
        .collect()
}

fn clear(w: &mut World) {
    for c in &mut w.clients {
        c.events.clear();
    }
}

fn send(w: &mut World, ci: usize, ev: Event) {
    w.clients[ci].link.send_event(ev);
}

#[test]
fn relayed_with_the_senders_id_and_refused_on_others_entities() {
    let mut w = world(3);
    let ids: Vec<u8> = w.clients.iter().map(id_of).collect();
    clear(&mut w);
    send(&mut w, 0, smoke(EntityRef::Player(ids[0])));
    send(&mut w, 0, attach(prop(ids[0], 1), EntityRef::Player(ids[0])));
    steps(&mut w, 4);
    for ci in [1, 2] {
        let got = anims(&w.clients[ci]);
        assert_eq!(got.len(), 2, "client {ci}: {got:?}");
        assert!(matches!(&got[0], Event::Anim { id, ped: EntityRef::Player(p), .. } if *id == ids[0] && *p == ids[0]));
        assert!(matches!(&got[1], Event::Attach { id, .. } if *id == ids[0]));
    }
    assert!(anims(&w.clients[0]).is_empty(), "the sender's own game already plays it");
    // Another player's ped, another player's prop, a prop on someone else's prop, a missing player: refused.
    clear(&mut w);
    send(&mut w, 1, smoke(EntityRef::Player(ids[0])));
    send(&mut w, 1, Event::Detach { id: 0, entity: prop(ids[0], 1), flags: 0 });
    send(&mut w, 1, attach(prop(ids[1], 1), prop(ids[0], 1)));
    send(&mut w, 1, attach(EntityRef::Player(ids[1]), EntityRef::Player(200)));
    steps(&mut w, 4);
    assert!(w.clients.iter().all(|c| anims(c).is_empty()));
    assert_eq!(w.server.anim_subjects(), 2);
    // A ped carried by another: allowed (its own ped on another player's ped); a loop back is not.
    send(&mut w, 1, attach(EntityRef::Player(ids[1]), EntityRef::Player(ids[2])));
    send(&mut w, 2, attach(EntityRef::Player(ids[2]), EntityRef::Player(ids[1])));
    steps(&mut w, 4);
    assert_eq!(w.server.anim_attached_to(EntityRef::Player(ids[1])), Some(EntityRef::Player(ids[2])));
    assert_eq!(w.server.anim_attached_to(EntityRef::Player(ids[2])), None);
}

#[test]
fn props_per_player_and_the_rate_are_capped() {
    let mut w = world(2);
    let me = id_of(&w.clients[0]);
    for key in 1..=(MAX_PROPS_PER_PLAYER as u16 + 5) {
        send(&mut w, 0, attach(prop(me, key), EntityRef::Player(me)));
        if key % 10 == 0 {
            steps(&mut w, 20); // under the rate
        }
    }
    steps(&mut w, 20);
    assert_eq!(w.server.anim_subjects(), MAX_PROPS_PER_PLAYER);
    let before = w.server.anim_stats();
    for _ in 0..200 {
        send(&mut w, 0, smoke(EntityRef::Player(me)));
    }
    steps(&mut w, 200);
    let s = w.server.anim_stats();
    let (relayed, limited) = (s.relayed - before.relayed, s.rate_limited - before.rate_limited);
    assert_eq!(relayed + limited, 200);
    assert!(limited > 0 && relayed < 200, "a burst of 40, then 20 a second: {relayed} relayed");
}

#[test]
fn late_joiners_get_what_still_plays_and_hangs() {
    let mut w = world(2);
    let a = id_of(&w.clients[0]);
    send(&mut w, 0, smoke(EntityRef::Player(a)));
    send(&mut w, 0, attach(prop(a, 2), prop(a, 1))); // refused: prop 1 isn't attached yet
    send(&mut w, 0, attach(prop(a, 1), EntityRef::Player(a)));
    send(&mut w, 0, attach(prop(a, 2), prop(a, 1)));
    // A one-shot clip isn't replayed; a scenario is.
    send(&mut w, 0, Event::Anim { id: 0, ped: EntityRef::Player(a), dict: "gestures".into(), name: "wave".into(), blend_in: 8.0, blend_out: 8.0, duration_ms: -1, flags: anim_flags::UPPERBODY, rate: 0.0 });
    let b = id_of(&w.clients[1]);
    send(&mut w, 1, Event::Scenario { id: 0, ped: EntityRef::Player(b), name: "WORLD_HUMAN_SMOKING".into(), pos: [0.0; 3], heading: 0.0, flags: 0 });
    steps(&mut w, 4);
    let late = w.add(cfg("late", ""));
    steps(&mut w, 20);
    let got = anims(&w.clients[late]);
    let attaches: Vec<EntityRef> = got.iter().filter_map(|e| if let Event::Attach { entity, .. } = e { Some(entity.key()) } else { None }).collect();
    assert_eq!(attaches, [prop(a, 1).key(), prop(a, 2).key()], "parents first");
    assert!(got.iter().any(|e| matches!(e, Event::Anim { name, id, .. } if name == "base" && *id == a)));
    assert!(!got.iter().any(|e| matches!(e, Event::Anim { name, .. } if name == "wave")));
    assert!(got.iter().any(|e| matches!(e, Event::Scenario { name, .. } if name == "WORLD_HUMAN_SMOKING")));
    // Stopped and cleared things are not replayed.
    send(&mut w, 0, Event::TaskClear { id: 0, ped: EntityRef::Player(a), how: clear_how::SECONDARY });
    send(&mut w, 0, Event::Detach { id: 0, entity: prop(a, 2), flags: 0 });
    steps(&mut w, 4);
    let later = w.add(cfg("later", ""));
    steps(&mut w, 20);
    let got = anims(&w.clients[later]);
    assert_eq!(got.iter().filter(|e| matches!(e, Event::Attach { .. })).count(), 1);
    assert!(!got.iter().any(|e| matches!(e, Event::Anim { .. })));
}

/// What stops, or whose player leaves, while a joiner still waits for it leaves nothing behind for the joiner.
#[test]
fn a_joiner_never_hears_a_start_after_its_stop() {
    let mut w = world(3);
    let (a, b) = (id_of(&w.clients[0]), id_of(&w.clients[1]));
    for (ci, id) in [(0, a), (1, b)] {
        send(&mut w, ci, attach(prop(id, 1), EntityRef::Player(id)));
        send(&mut w, ci, smoke(EntityRef::Player(id)));
    }
    steps(&mut w, 6);
    assert_eq!(w.server.anim_subjects(), 4);
    // Pickups don't come before animations, state does: it keeps the joiner's backlog busy.
    for i in 0..60 {
        w.server.set_state(0, revived_net::proto::BagId::Global, &format!("k{i}"), Some(revived_net::proto::Value::Int(i)), true).unwrap();
    }
    let late = w.add(cfg("late", ""));
    for _ in 0..50 {
        steps(&mut w, 1);
        if w.clients[late].link.player_id().is_some() {
            break;
        }
    }
    assert!(anims(&w.clients[late]).is_empty(), "still waiting");
    send(&mut w, 0, Event::Detach { id: 0, entity: prop(a, 1), flags: 0 });
    send(&mut w, 0, Event::TaskClear { id: 0, ped: EntityRef::Player(a), how: clear_how::IMMEDIATELY });
    let (bye, at) = (w.clients[1].link.bye(), w.clients[1].addr);
    w.put(None, at, bye);
    steps(&mut w, 60);
    let got = anims(&w.clients[late]);
    let last = |hit: &dyn Fn(&Event) -> bool| got.iter().rposition(hit);
    let (on, off) = (last(&|e| matches!(e, Event::Attach { .. })), last(&|e| matches!(e, Event::Detach { .. })));
    assert!(on < off, "{got:?}");
    let (on, off) = (last(&|e| matches!(e, Event::Anim { .. })), last(&|e| matches!(e, Event::TaskClear { .. })));
    assert!(on < off, "{got:?}");
    assert!(!got.iter().any(|e| matches!(e, Event::Attach { id, .. } | Event::Anim { id, .. } if *id == b)), "{got:?}");
}

#[test]
fn leaving_dying_and_moving_clean_up() {
    let mut w = world(3);
    let ids: Vec<u8> = w.clients.iter().map(id_of).collect();
    // Client 1 is carried by client 0, client 2 holds a prop and carries nobody.
    send(&mut w, 1, attach(EntityRef::Player(ids[1]), EntityRef::Player(ids[0])));
    send(&mut w, 0, attach(prop(ids[0], 1), EntityRef::Player(ids[0])));
    send(&mut w, 0, smoke(EntityRef::Player(ids[0])));
    steps(&mut w, 4);
    // Client 0 dies: its tasks end and client 1 comes off; its prop stays (the game keeps it).
    clear(&mut w);
    send(&mut w, 2, Event::Hit { id: 0, target: ids[0], damage: 1, weapon: 0x1111, component: 0, flags: hit_flags::WILL_KILL, time_ms: 0 });
    steps(&mut w, 6);
    assert!(w.clients[2].events.iter().any(|e| matches!(e, LinkEvent::Event(Event::Death { id, .. }) if *id == ids[0])));
    let got = anims(&w.clients[1]);
    assert!(got.contains(&Event::TaskClear { id: 0, ped: EntityRef::Player(ids[0]), how: clear_how::IMMEDIATELY }), "{got:?}");
    assert!(got.contains(&Event::Detach { id: 0, entity: EntityRef::Player(ids[1]), flags: 0 }), "{got:?}");
    assert_eq!(w.server.anim_attached_to(prop(ids[0], 1)), Some(EntityRef::Player(ids[0])));
    // Client 2 hangs on client 0 and client 0 leaves: client 2 is told it came off.
    send(&mut w, 2, attach(EntityRef::Player(ids[2]), EntityRef::Player(ids[0])));
    steps(&mut w, 4);
    clear(&mut w);
    let p = w.clients[0].link.bye();
    let a0 = w.clients[0].addr;
    w.put(None, a0, p);
    steps(&mut w, 4);
    assert!(anims(&w.clients[2]).contains(&Event::Detach { id: 0, entity: EntityRef::Player(ids[2]), flags: 0 }));
    assert_eq!(w.server.anim_subjects(), 0, "the leaver's prop goes with it");
    // A bucket move: the mover's ped animation and props go along; the old bucket forgets them.
    send(&mut w, 1, smoke(EntityRef::Player(ids[1])));
    send(&mut w, 1, attach(prop(ids[1], 4), EntityRef::Player(ids[1])));
    steps(&mut w, 4);
    let watcher = w.add(cfg("watcher", ""));
    steps(&mut w, 10);
    let wid = id_of(&w.clients[watcher]);
    assert!(w.server.set_player_bucket(wid, 5, w.now));
    steps(&mut w, 4);
    clear(&mut w);
    assert!(w.server.set_player_bucket(ids[1], 5, w.now));
    steps(&mut w, 10);
    let got = anims(&w.clients[watcher]);
    assert!(got.iter().any(|e| matches!(e, Event::Attach { entity, .. } if entity.key() == prop(ids[1], 4).key())), "{got:?}");
    assert!(got.iter().any(|e| matches!(e, Event::Anim { ped: EntityRef::Player(p), .. } if *p == ids[1])), "{got:?}");
    assert!(anims(&w.clients[2]).is_empty(), "bucket 0 isn't told about bucket 5");
    // Reports stay in their own bucket.
    clear(&mut w);
    send(&mut w, 2, smoke(EntityRef::Player(ids[2])));
    steps(&mut w, 4);
    assert!(anims(&w.clients[watcher]).is_empty() && anims(&w.clients[1]).is_empty());
}

fn fixture_dir(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!("sixm-anims-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    std::fs::create_dir_all(&path).unwrap();
    path
}

const ANIMATOR: &str = r#"
RegisterCommand('dance', function(_, args)
    local ped = GetPlayerPed(tonumber(args[1]))
    TaskPlayAnim(ped, 'anim@amb@nightclub@dancers@solomun_entourage@', 'mi_dance_facedj_17_v1_female^1', 8.0, -8.0, -1, 1, 0, false, false, false)
end, true)
RegisterCommand('stopdance', function(_, args)
    ClearPedTasksImmediately(GetPlayerPed(tonumber(args[1])))
end, true)
RegisterCommand('cuff', function(_, args)
    local ok = AttachEntityToEntity(GetPlayerPed(tonumber(args[1])), GetPlayerPed(tonumber(args[2])), 11816, 0.0, 0.6, 0.0, 0.0, 0.0, 0.0, false, false, false, true, 2, true)
end, true)
RegisterCommand('uncuff', function(_, args)
    DetachEntity(GetPlayerPed(tonumber(args[1])), true, false)
end, true)
RegisterCommand('badanim', function(_, args)
    local ok, err = pcall(TaskPlayAnim, GetPlayerPed(tonumber(args[1])), 'has space', 'x')
    print('badanim', ok, err)
end, true)
"#;

#[test]
fn server_scripts_animate_and_attach_players_peds() {
    let dir = fixture_dir("anims-script");
    let res = dir.join("resources/animator");
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(res.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n").unwrap();
    std::fs::write(res.join("server.lua"), ANIMATOR).unwrap();
    let root = dir.join("resources");
    let m = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), dir);
    assert_eq!(console.run(Source::Console, "ensure animator"), ["started animator"]);
    let mut w = world(2);
    let mut s = Scripting::attach(&mut w.server);
    let ids: Vec<u8> = w.clients.iter().map(id_of).collect();
    let mut run = |w: &mut World, console: &mut Console<LuaRuntime>, line: &str| {
        let mut out: Vec<String> = console.run(Source::Console, line);
        for _ in 0..6 {
            steps(w, 1);
            for l in std::mem::take(&mut w.server.log) {
                s.player_event(console, &l);
            }
            out.extend(s.pump(console, &mut w.server, Some(w.now / 1000)));
        }
        out
    };
    run(&mut w, &mut console, "");
    clear(&mut w);
    run(&mut w, &mut console, &format!("dance {}", ids[0]));
    // Everyone gets it, the dancer's own game too (it plays it), from the server (id 0).
    for c in &w.clients {
        assert!(anims(c).iter().any(|e| matches!(e, Event::Anim { id: 0, ped: EntityRef::Player(p), flags: 1, .. } if *p == ids[0])));
    }
    run(&mut w, &mut console, &format!("cuff {} {}", ids[1], ids[0]));
    assert_eq!(w.server.anim_attached_to(EntityRef::Player(ids[1])), Some(EntityRef::Player(ids[0])));
    run(&mut w, &mut console, &format!("uncuff {}", ids[1]));
    assert_eq!(w.server.anim_attached_to(EntityRef::Player(ids[1])), None);
    assert!(anims(&w.clients[1]).iter().any(|e| matches!(e, Event::Detach { flags: 1, .. })));
    run(&mut w, &mut console, &format!("stopdance {}", ids[0]));
    assert_eq!(w.server.anim_subjects(), 0);
    let out = run(&mut w, &mut console, &format!("badanim {}", ids[0]));
    assert!(out.iter().any(|l| l.contains("badanim") && l.contains("false") && l.contains("printable ASCII")), "{out:?}");
}
