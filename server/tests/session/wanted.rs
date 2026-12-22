//! SixM v0.2 (protocol 17): wanted levels and police over the encoded wire, under loss and reordering: the server
//! holds and caps players' levels, buckets keep their own rules, late joiners and movers learn them, the wanted
//! player hosts the police of its area and the area moves on when it leaves, and server scripts set it all.

use super::*;
use revived_net::proto::{dispatch, MAX_WANTED_LEVEL};
use revived_server::config::perms::{Perms, RolesConfig};
use revived_server::console::{Console, Source};
use revived_server::scripting::Scripting;
use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::Manager;

/// Everyone in one spot (one ambient area).
fn together(w: &mut World, steps: usize) {
    for _ in 0..steps {
        w.step(|ci, _| Some(PlayerState { pos: [ci as f64 * 5.0, 0.0, 10.0], ..Default::default() }));
    }
}

fn sets(c: &Client) -> Vec<u8> {
    c.events.iter().filter_map(|e| match e { LinkEvent::Event(Event::WantedSet { level }) => Some(*level), _ => None }).collect()
}

fn rules(c: &Client) -> Vec<(u8, u32)> {
    c.events
        .iter()
        .filter_map(|e| match e { LinkEvent::Event(Event::WantedRules { max, dispatch_off }) => Some((*max, *dispatch_off)), _ => None })
        .collect()
}

/// The newest wanted level `c` heard for player `id`.
fn heard(c: &Client, id: u8) -> Option<u8> {
    c.events.iter().rev().find_map(|e| match e { LinkEvent::Event(Event::Wanted { id: i, level }) if *i == id => Some(*level), _ => None })
}

fn lossy(c: Config) -> World {
    World::new(c)
}

/// From now on, 20% of packets are lost both ways and the rest arrive reordered.
fn rough(w: &mut World) {
    w.loss = 0.2;
    w.reorder = true;
}

#[test]
fn the_server_caps_reports_at_the_bucket_maximum_and_relays_them() {
    let mut w = lossy(Config::default());
    let (a, b) = (w.add(cfg("ann", "")), w.add(cfg("bob", "")));
    together(&mut w, 20);
    rough(&mut w);
    let (ann, bob) = (id_of(&w.clients[a]), id_of(&w.clients[b]));
    // Joiners hear the bucket's rules: the game's own maximum, every service on.
    assert_eq!(rules(&w.clients[a]), [(MAX_WANTED_LEVEL, 0)]);
    w.clients[a].link.send_event(Event::Wanted { id: 0, level: 4 });
    together(&mut w, 30);
    assert_eq!(w.server.player_wanted(ann), Some(4));
    assert_eq!(heard(&w.clients[b], ann), Some(4));
    assert!(sets(&w.clients[a]).is_empty(), "under the maximum: nothing to correct");

    // A script lowers the maximum to 2: everyone hears it, and ann's 4 comes down at once.
    w.server.set_max_wanted(0, 2);
    together(&mut w, 30);
    assert_eq!(rules(&w.clients[b]).last(), Some(&(2, 0)));
    assert_eq!(sets(&w.clients[a]), [2]);
    assert_eq!(w.server.player_wanted(ann), Some(2));
    assert_eq!(heard(&w.clients[b], ann), Some(2));
    // A game that reports above it anyway (an older cap still in force there) is told again.
    w.clients[b].link.send_event(Event::Wanted { id: 0, level: 5 });
    together(&mut w, 30);
    assert_eq!(w.server.player_wanted(bob), Some(2));
    assert_eq!(sets(&w.clients[b]), [2]);
    assert_eq!(heard(&w.clients[a], bob), Some(2));
    assert_eq!(w.server.wanted_stats.capped, 1);
    // Clearing goes through as a report.
    w.clients[a].link.send_event(Event::Wanted { id: 0, level: 0 });
    together(&mut w, 30);
    assert_eq!((w.server.player_wanted(ann), heard(&w.clients[b], ann)), (Some(0), Some(0)));
}

#[test]
fn late_joiners_and_movers_get_their_bucket_rules_and_who_is_wanted() {
    let mut w = lossy(Config::default());
    let a = w.add(cfg("ann", ""));
    together(&mut w, 20);
    rough(&mut w);
    let ann = id_of(&w.clients[a]);
    w.clients[a].link.send_event(Event::Wanted { id: 0, level: 3 });
    w.server.set_dispatch(0, dispatch::POLICE_HELICOPTER, false);
    together(&mut w, 30);
    let c = w.add(cfg("cat", ""));
    together(&mut w, 120);
    let cat = id_of(&w.clients[c]);
    assert_eq!(rules(&w.clients[c]), [(MAX_WANTED_LEVEL, 1 << dispatch::POLICE_HELICOPTER)]);
    assert_eq!(heard(&w.clients[c], ann), Some(3), "a late joiner knows who is wanted");

    // Bucket 7 allows one star and no police. Ann moves there: its 3 stars come down to 1 and it hears bucket 7's rules.
    w.server.set_max_wanted(7, 1);
    for s in 1..=dispatch::MAX {
        assert!(w.server.set_dispatch(7, s, false));
    }
    assert!(!w.server.set_dispatch(7, 0, false) && !w.server.set_dispatch(7, 16, false));
    assert_eq!(w.server.wanted_rules(0).max, MAX_WANTED_LEVEL, "the default world keeps its own");
    assert!(w.server.set_player_bucket(ann, 7, w.now));
    together(&mut w, 30);
    assert_eq!(rules(&w.clients[a]).last(), Some(&(1, dispatch::ALL)));
    assert_eq!(sets(&w.clients[a]), [1]);
    assert_eq!(w.server.player_wanted(ann), Some(1));
    // Cat, back in bucket 0, never hears ann's new level (another world).
    assert_eq!(heard(&w.clients[c], ann), Some(3));
    assert_eq!(w.server.player_wanted(cat), Some(0));
}

/// The police respond to the wanted player's own game, so it hosts its area; when it leaves, the area goes to the
/// next most wanted player and the others follow that one. With police dispatch off, a wanted level moves nothing.
#[test]
fn the_wanted_player_hosts_the_police_and_the_area_moves_on_when_it_leaves() {
    let mut w = lossy(Config { ambient: true, ..Config::default() });
    for n in ["ann", "bob", "cat"] {
        w.add(cfg(n, ""));
    }
    together(&mut w, 20);
    rough(&mut w);
    for c in &mut w.clients {
        c.link.send_event(Event::AmbientOffer { on: true });
    }
    together(&mut w, 40);
    let ids: Vec<u8> = w.clients.iter().map(id_of).collect();
    let (ann, bob, cat) = (ids[0], ids[1], ids[2]);
    let host = w.server.ambient.source_of(ann);
    assert!(ids.iter().all(|id| w.server.ambient.source_of(*id) == host), "one area, one host");
    assert_ne!(host, bob);

    // Bob gets two stars: he hosts, and everyone's game hears it.
    w.clients[1].link.send_event(Event::Wanted { id: 0, level: 2 });
    together(&mut w, 30);
    assert!(ids.iter().all(|id| w.server.ambient.source_of(*id) == bob), "the wanted player hosts");
    assert_eq!(ambient_host_seen(&w.clients[0]).last(), Some(&bob));
    // Cat gets one star while bob still hosts: bob (more wanted, already hosting) keeps the area.
    w.clients[2].link.send_event(Event::Wanted { id: 0, level: 1 });
    together(&mut w, 30);
    assert_eq!(w.server.ambient.source_of(cat), bob);

    // Bob leaves. Cat, the wanted one, hosts the police from now on; ann follows cat once its area settles.
    assert!(w.server.drop_player(bob, "bye", "test", w.now));
    together(&mut w, 20);
    assert_eq!(w.server.ambient.source_of(cat), cat, "the wanted player hosts");
    together(&mut w, 220); // 11 s: the hand-over dwell
    assert_eq!(w.server.ambient.source_of(ann), cat, "and the other follows it");
    assert_eq!(ambient_host_seen(&w.clients[0]).last(), Some(&cat));

    // With the police off here, cat's wanted level moves nothing: ann takes the area back only by the usual rules.
    for s in 1..=dispatch::MAX {
        w.server.set_dispatch(0, s, false);
    }
    w.clients[0].link.send_event(Event::Wanted { id: 0, level: 3 });
    together(&mut w, 30);
    assert_eq!(w.server.player_wanted(ann), Some(3), "the level is still held");
    assert_eq!(w.server.ambient.source_of(ann), cat, "no police come, so no hand-over");
    // Police back on: the most wanted (ann, 3 stars) takes the area over.
    w.server.set_dispatch(0, dispatch::POLICE_AUTOMOBILE, true);
    together(&mut w, 30);
    assert_eq!(w.server.ambient.source_of(cat), ann);
}

const RULES: &str = r#"
RegisterCommand('stars', function(_, args)
    SetPlayerWantedLevel(args[1], tonumber(args[2]), false)
    print('stars', GetPlayerWantedLevel(args[1]))
end)
RegisterCommand('clear', function(_, args)
    ClearPlayerWantedLevel(args[1])
end)
RegisterCommand('cap', function(_, args)
    SetMaxWantedLevel(tonumber(args[1]), tonumber(args[2]))
    SetDispatchServiceActive(2, false, tonumber(args[2]))
    print('cap', GetMaxWantedLevel(tonumber(args[2])), IsDispatchServiceActive(2, tonumber(args[2])), IsDispatchServiceActive(1, tonumber(args[2])))
end)
RegisterCommand('look', function(_, args)
    print('look', GetPlayerWantedLevel(args[1]), IsPlayerWantedLevelGreater(args[1], 1), GetMaxWantedLevel(), GetMaxWantedLevel(3))
end)
RegisterCommand('bad', function()
    SetDispatchServiceActive(16, false)
end)
"#;

fn scripted(name: &str) -> (World, Console<LuaRuntime>, Scripting) {
    let dir = std::env::temp_dir().join(format!("sixm-wanted-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let res = dir.join("resources/police");
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(res.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n").unwrap();
    std::fs::write(res.join("server.lua"), RULES).unwrap();
    let root = dir.join("resources");
    let m = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), dir);
    assert_eq!(console.run(Source::Console, "ensure police"), ["started police"]);
    let mut w = lossy(Config::default());
    w.add(cfg("ann", ""));
    w.add(cfg("bob", ""));
    together(&mut w, 20);
    rough(&mut w);
    let s = Scripting::attach(&mut w.server);
    for l in std::mem::take(&mut w.server.log) {
        s.player_event(&mut console, &l);
    }
    (w, console, s)
}

fn pump(w: &mut World, console: &mut Console<LuaRuntime>, s: &mut Scripting, steps: usize) -> Vec<String> {
    let mut out = Vec::new();
    for _ in 0..steps {
        together(w, 1);
        for l in std::mem::take(&mut w.server.log) {
            s.player_event(console, &l);
        }
        out.extend(s.pump(console, &mut w.server, Some(w.now / 1000)));
    }
    out.extend(console.resources.as_mut().unwrap().runtime_mut().take_log().into_iter().map(|l| l.text));
    out
}

fn said<'a>(log: &'a [String], word: &str) -> Vec<&'a str> {
    log.iter().filter(|l| l.contains(word)).map(|l| l.as_str()).collect()
}

#[test]
fn server_scripts_set_wanted_levels_and_bucket_rules() {
    let (mut w, mut console, mut s) = scripted("natives");
    let (ann, bob) = (id_of(&w.clients[0]), id_of(&w.clients[1]));
    // SetPlayerWantedLevel: the script reads its own change at once; the game is told; the other player hears it.
    console.run(Source::Console, &format!("stars {ann} 3"));
    let log = pump(&mut w, &mut console, &mut s, 30);
    assert!(said(&log, "stars").iter().any(|l| l.ends_with("stars\t3")), "{log:?}");
    assert_eq!(w.server.player_wanted(ann), Some(3));
    assert_eq!(sets(&w.clients[0]), [3]);
    assert_eq!(heard(&w.clients[1], ann), Some(3));
    // The game's own report later changes what scripts read.
    w.clients[1].link.send_event(Event::Wanted { id: 0, level: 2 });
    console.run(Source::Console, &format!("look {bob}"));
    let log = pump(&mut w, &mut console, &mut s, 30);
    console.run(Source::Console, &format!("look {bob}"));
    let log2 = pump(&mut w, &mut console, &mut s, 2);
    assert!(said(&log, "look").len() == 1 && said(&log2, "look")[0].ends_with("look\t2\ttrue\t6\t6"), "{log:?} {log2:?}");

    // SetMaxWantedLevel and SetDispatchServiceActive for bucket 3 leave bucket 0 alone.
    console.run(Source::Console, "cap 1 3");
    let log = pump(&mut w, &mut console, &mut s, 4);
    assert!(said(&log, "cap").iter().any(|l| l.ends_with("cap\t1\tfalse\ttrue")), "{log:?}");
    assert_eq!(w.server.wanted_rules(3).max, 1);
    assert_eq!(w.server.wanted_rules(3).dispatch_off, 1 << dispatch::POLICE_HELICOPTER);
    assert_eq!(w.server.wanted_rules(0).max, MAX_WANTED_LEVEL);
    // Then the default world: ann's 3 stars come down to 1.
    console.run(Source::Console, "cap 1 0");
    pump(&mut w, &mut console, &mut s, 30);
    assert_eq!(w.server.player_wanted(ann), Some(1));
    assert_eq!(sets(&w.clients[0]), [3, 1]);
    // A level above the maximum is capped by the script call too.
    console.run(Source::Console, &format!("stars {ann} 5"));
    let log = pump(&mut w, &mut console, &mut s, 30);
    assert!(said(&log, "stars").iter().any(|l| l.ends_with("stars\t1")), "{log:?}");
    console.run(Source::Console, &format!("clear {ann}"));
    pump(&mut w, &mut console, &mut s, 30);
    assert_eq!(w.server.player_wanted(ann), Some(0));
    assert_eq!(heard(&w.clients[1], ann), Some(0));
    // An unknown dispatch service is an error in the script, not a change.
    console.run(Source::Console, "bad");
    let log = pump(&mut w, &mut console, &mut s, 2);
    assert!(log.iter().any(|l| l.contains("dispatchService must be 1 to 15")), "{log:?}");
}

#[test]
fn a_stale_report_does_not_undo_a_set_level_and_a_clear_is_never_rate_limited() {
    let mut w = lossy(Config::default());
    let (a, b) = (w.add(cfg("ann", "")), w.add(cfg("bob", "")));
    together(&mut w, 20);
    let (ann, bob) = (id_of(&w.clients[a]), id_of(&w.clients[b]));
    w.clients[a].link.send_event(Event::Wanted { id: 0, level: 2 });
    together(&mut w, 10);
    assert_eq!(w.server.player_wanted(ann), Some(2));

    // A script clears ann while her game's periodic report of 2 is still on the way: the report is stale.
    assert!(w.server.set_player_wanted(ann, 0));
    w.clients[a].link.send_event(Event::Wanted { id: 0, level: 2 });
    together(&mut w, 10);
    assert_eq!(w.server.player_wanted(ann), Some(0), "the server keeps what the script set");
    assert_eq!(heard(&w.clients[b], ann), Some(0));
    assert_eq!(w.server.wanted_stats.stale, 1);
    // Her game applies it and echoes 0: that ends the grace, so a new crime counts at once.
    w.clients[a].link.send_event(Event::Wanted { id: 0, level: 0 });
    together(&mut w, 2);
    w.clients[a].link.send_event(Event::Wanted { id: 0, level: 3 });
    together(&mut w, 10);
    assert_eq!(w.server.player_wanted(ann), Some(3));
    // A game that never applies a set (no wanted natives) is believed again once the grace runs out.
    assert!(w.server.set_player_wanted(ann, 5));
    together(&mut w, 50);
    w.clients[a].link.send_event(Event::Wanted { id: 0, level: 3 });
    together(&mut w, 10);
    assert_eq!(w.server.player_wanted(ann), Some(3));

    // Bob's game loops on raises: the budget runs out, but his final 0 still gets through.
    rough(&mut w);
    for l in [1, 2, 3, 4, 5, 6, 1, 2, 3, 4] {
        w.clients[b].link.send_event(Event::Wanted { id: 0, level: l });
    }
    w.clients[b].link.send_event(Event::Wanted { id: 0, level: 0 });
    together(&mut w, 40);
    assert!(w.server.combat.wanted_dropped >= 3, "the raises after the burst were dropped");
    assert_eq!(w.server.player_wanted(bob), Some(0));
    assert_eq!(heard(&w.clients[a], bob), Some(0));
}
