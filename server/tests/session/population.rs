//! SixM v0.2: population control. `SetRoutingBucketPopulationEnabled` per routing bucket (isolation from other
//! buckets, host handoff while it is off, moves between buckets) and `entityCreating` for a host's ambient NPCs
//! and cars (cancel, population types, the host told to delete), over the encoded wire with bots.

use super::*;
use revived_net::netevent::ClientEvents;
use revived_net::proto::netevent::Arg;
use revived_net::proto::{AmbientEntity, AmbientKind, AMBIENT_POPULATION_OFF};
use revived_server::config::perms::{Perms, RolesConfig};
use revived_server::console::{Console, Source};
use revived_server::routing::AMBIENT_REMOVE_EVENT;
use revived_server::scripting::Scripting;
use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::Manager;

fn together(w: &mut World, steps: usize) {
    for _ in 0..steps {
        w.step(|_, _| Some(PlayerState::default()));
    }
}

/// The newest ambient host client `c` was told.
fn last_host(c: &Client) -> Option<u8> {
    ambient_host_seen(c).last().copied()
}

/// What client `c` got in Ambient messages after its first `skip` events.
fn keys_after(c: &Client, skip: usize) -> std::collections::BTreeSet<u16> {
    c.events[skip..]
        .iter()
        .filter_map(|e| match e {
            LinkEvent::Ambient { entities, .. } => Some(entities.iter().map(|e| e.key)),
            _ => None,
        })
        .flatten()
        .collect()
}

fn report(w: &mut World, host: usize, entities: &[AmbientEntity]) {
    let a = w.clients[host].addr;
    let now = w.now;
    for p in w.clients[host].link.send_ambient(entities, now) {
        w.put(None, a, p);
    }
    w.deliver();
}

fn car(key: u16, model: u32) -> AmbientEntity {
    AmbientEntity { key, model, kind: AmbientKind::Vehicle, pos: [key as f64, 0.0, 0.0], rot: [0.0, 0.0, 0.0, 1.0], flags: revived_net::proto::ambient_flags::DRIVEN, ..Default::default() }
}

/// Two worlds: Ari and Bea in bucket 0, Cam and Dee in bucket 1; Ari and Cam host (they offer first).
fn two_worlds() -> World {
    let mut w = World::new(Config::parse("bucket.1 = \"Cam,Dee\"\nambient = true").unwrap());
    for name in ["Ari", "Cam", "Bea", "Dee"] {
        w.add(cfg(name, ""));
    }
    together(&mut w, 6);
    for i in [0, 1, 2, 3] {
        w.clients[i].link.send_event(Event::AmbientOffer { on: true });
        together(&mut w, 3);
    }
    together(&mut w, 4);
    w
}

#[test]
fn population_off_in_one_bucket_leaves_the_other_alone() {
    let mut w = two_worlds();
    let (ari, cam) = (id_of(&w.clients[0]), id_of(&w.clients[1]));
    assert_eq!(last_host(&w.clients[2]), Some(ari));
    assert_eq!(last_host(&w.clients[3]), Some(cam));

    assert!(w.server.set_population(1, false));
    assert!(!w.server.set_population(1, false), "already off");
    assert!(!w.server.population(1) && w.server.population(0));
    together(&mut w, 4);
    // Everyone in bucket 1 (the host too) is told its game makes no population; bucket 0 hears nothing new.
    assert_eq!(last_host(&w.clients[1]), Some(AMBIENT_POPULATION_OFF));
    assert_eq!(last_host(&w.clients[3]), Some(AMBIENT_POPULATION_OFF));
    assert_eq!(last_host(&w.clients[0]), Some(ari));
    assert_eq!(last_host(&w.clients[2]), Some(ari));

    // Both hosts report at the same place: only bucket 0's reach their followers.
    let (bea_from, dee_from) = (w.clients[2].events.len(), w.clients[3].events.len());
    let cars: Vec<_> = (1..=5).map(|k| car(k, 9)).collect();
    for _ in 0..3 {
        report(&mut w, 0, &cars);
        report(&mut w, 1, &cars);
        together(&mut w, 3);
    }
    assert_eq!(keys_after(&w.clients[2], bea_from).len(), 5);
    assert!(keys_after(&w.clients[3], dee_from).is_empty());
    assert!(w.server.ambient_stats().population_off >= 3);

    // On again: each hears its real source and reports flow.
    assert!(w.server.set_population(1, true));
    together(&mut w, 4);
    assert_eq!(last_host(&w.clients[1]), Some(cam));
    assert_eq!(last_host(&w.clients[3]), Some(cam));
    let dee_from = w.clients[3].events.len();
    for _ in 0..3 {
        report(&mut w, 1, &cars);
        together(&mut w, 3);
    }
    assert_eq!(keys_after(&w.clients[3], dee_from).len(), 5);
}

#[test]
fn a_host_leaving_while_population_is_off_hands_over_quietly() {
    let mut w = two_worlds();
    let dee = id_of(&w.clients[3]);
    w.server.set_population(1, false);
    together(&mut w, 4);
    let told = ambient_host_seen(&w.clients[3]).len();
    // Cam (bucket 1's host) leaves: Dee takes the area over in the books, but its game stays without population.
    let (bye, from) = (w.clients[1].link.bye(), w.clients[1].addr);
    w.put(None, from, bye);
    w.deliver();
    together(&mut w, 8);
    assert_eq!(ambient_host_seen(&w.clients[3]).len(), told, "no host change reaches a bucket without population");
    assert_eq!(w.server.population(1), false);
    w.server.set_population(1, true);
    together(&mut w, 4);
    assert_eq!(last_host(&w.clients[3]), Some(dee), "Dee hosts its own area now");
}

#[test]
fn players_moved_by_scripts_take_the_population_of_where_they_go() {
    let mut w = two_worlds();
    let (ari, bea) = (id_of(&w.clients[0]), id_of(&w.clients[2]));
    w.server.set_population(2, false); // made by the first use, like any script bucket
    // Ari (bucket 0's host) goes to bucket 2: told "no host", then "no population"; Bea hosts bucket 0 now.
    assert!(w.server.set_player_bucket(ari, 2, w.now));
    together(&mut w, 6);
    let seen = ambient_host_seen(&w.clients[0]);
    assert_eq!(seen[seen.len() - 2..], [0, AMBIENT_POPULATION_OFF]);
    assert_eq!(last_host(&w.clients[2]), Some(bea));
    // Back to bucket 0: "no host", then its source there (Bea hosts; Ari follows).
    assert!(w.server.set_player_bucket(ari, 0, w.now));
    together(&mut w, 6);
    let seen = ambient_host_seen(&w.clients[0]);
    assert_eq!(seen[seen.len() - 2..], [0, bea]);
}

const CREATING: &str = r#"
AddEventHandler('entityCreating', function(h)
    local m = GetEntityModel(h)
    print('creating', GetEntityType(h), m, GetEntityPopulationType(h), GetEntityRoutingBucket(h), NetworkGetEntityOwner(h), DoesEntityExist(h))
    if m == 77 then CancelEvent() end
    last = h
end)
RegisterCommand('after', function() print('after', DoesEntityExist(last), GetEntityPopulationType(last)) end)
RegisterCommand('off', function(_, a) SetRoutingBucketPopulationEnabled(tonumber(a[1]), a[2] == 'on') end)
RegisterCommand('bad', function() print(pcall(SetRoutingBucketPopulationEnabled, 1, 'maybe')) end)
"#;

fn scripted(c: Config) -> (World, Console<LuaRuntime>, Scripting) {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!("sixm-population-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    let res = dir.join("resources/pop");
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(res.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n").unwrap();
    std::fs::write(res.join("server.lua"), CREATING).unwrap();
    let root = dir.join("resources");
    let m = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), dir);
    assert_eq!(console.run(Source::Console, "ensure pop"), ["started pop"]);
    let mut w = World::new(c);
    let s = Scripting::attach(&mut w.server);
    (w, console, s)
}

fn run(w: &mut World, console: &mut Console<LuaRuntime>, s: &mut Scripting, steps: usize) -> Vec<String> {
    let mut out = Vec::new();
    for _ in 0..steps {
        w.step(|_, _| Some(PlayerState::default()));
        for l in std::mem::take(&mut w.server.log) {
            s.player_event(console, &l);
        }
        out.extend(s.pump(console, &mut w.server, Some(w.now / 1000)));
    }
    out
}

/// What host client `c` was asked to remove, in order.
fn removals(c: &Client) -> Vec<Vec<Arg>> {
    let mut d = ClientEvents::default();
    d.register(AMBIENT_REMOVE_EVENT);
    c.events.iter().filter_map(|e| d.on_link_event(e)).map(|d| d.args).collect()
}

#[test]
fn entity_creating_cancels_ambient_spawns_and_the_host_deletes_them() {
    let (mut w, mut console, mut s) = scripted(Config { ambient: true, ..Config::default() });
    w.add(cfg("Ari", ""));
    w.add(cfg("Bea", ""));
    run(&mut w, &mut console, &mut s, 6);
    w.clients[0].link.send_event(Event::AmbientOffer { on: true });
    run(&mut w, &mut console, &mut s, 6);
    let ari = id_of(&w.clients[0]);
    let parked = AmbientEntity { flags: revived_net::proto::ambient_flags::PARKED, ..car(3, 9) };
    // A ped standing in a scenario (A109's activity word: rot[0] is the scenario type's low 24 bits).
    let ped = AmbientEntity { key: 2, model: 77, kind: AmbientKind::Ped, rot: [123.0, 0.0, 0.0, 1.0], ..Default::default() };
    let walker = AmbientEntity { key: 4, model: 78, kind: AmbientKind::Ped, rot: [0.0, 0.0, 0.0, 1.0], ..Default::default() };
    let batch = [car(1, 9), ped, parked, walker];
    let mut log = Vec::new();
    let from = w.clients[1].events.len();
    for _ in 0..4 {
        report(&mut w, 0, &batch);
        log.extend(run(&mut w, &mut console, &mut s, 3));
    }
    let lines: Vec<&String> = log.iter().filter(|l| l.contains("creating")).collect();
    // Once per entity, in report order: (type, model, population type, bucket, owner, exists).
    assert_eq!(lines.len(), 4, "{log:?}");
    assert_eq!(*lines[0], format!("[pop] creating\t2\t9\t5\t0\t{ari}\ttrue"));
    assert_eq!(*lines[1], format!("[pop] creating\t1\t77\t4\t0\t{ari}\ttrue"));
    assert_eq!(*lines[2], format!("[pop] creating\t2\t9\t2\t0\t{ari}\ttrue"));
    assert_eq!(*lines[3], format!("[pop] creating\t1\t78\t5\t0\t{ari}\ttrue"));
    // The canceled ped never reaches the follower; the rest do. The host is asked to delete it (kind 1 = ped).
    let got = keys_after(&w.clients[1], from);
    assert_eq!(got, [1, 3, 4].into_iter().collect());
    assert_eq!(removals(&w.clients[0]), [vec![Arg::Int(1), Arg::Int(2)]]);
    assert!(removals(&w.clients[1]).is_empty(), "only the host is asked");
    let st = w.server.ambient_stats();
    assert_eq!((st.allowed_new, st.canceled_new), (3, 1));
    assert!(st.blocked >= 2, "later reports of the canceled ped are dropped: {st:?}");
    // The handle lasted only while the handler ran.
    let after = console.run(Source::Console, "after");
    assert_eq!(after, Vec::<String>::new());
    let log = run(&mut w, &mut console, &mut s, 1);
    assert_eq!(log, ["[pop] after\tfalse\t0"]);

    // A key that comes back with another model is a new entity and is asked about again.
    report(&mut w, 0, &[AmbientEntity { model: 99, ..ped }]);
    let log = run(&mut w, &mut console, &mut s, 3);
    assert_eq!(log, [format!("[pop] creating\t1\t99\t4\t0\t{ari}\ttrue")]);

    // Scripts turn a bucket off and on; a bad mode is a script error.
    console.run(Source::Console, "off 0 off");
    run(&mut w, &mut console, &mut s, 3);
    assert!(!w.server.population(0));
    assert_eq!(last_host(&w.clients[1]), Some(AMBIENT_POPULATION_OFF));
    console.run(Source::Console, "off 0 on");
    run(&mut w, &mut console, &mut s, 3);
    assert!(w.server.population(0));
    assert_eq!(last_host(&w.clients[1]), Some(ari));
    console.run(Source::Console, "bad");
    let log = run(&mut w, &mut console, &mut s, 1);
    assert!(log.len() == 1 && log[0].contains("false") && log[0].contains("true or false"), "{log:?}");
}

#[test]
fn without_an_entity_creating_handler_nothing_waits() {
    let mut w = World::new(Config { ambient: true, ..Config::default() });
    w.add(cfg("Ari", ""));
    w.add(cfg("Bea", ""));
    together(&mut w, 6);
    w.clients[0].link.send_event(Event::AmbientOffer { on: true });
    together(&mut w, 6);
    let from = w.clients[1].events.len();
    report(&mut w, 0, &[car(1, 9), car(2, 9)]);
    together(&mut w, 3);
    assert_eq!(keys_after(&w.clients[1], from).len(), 2, "relayed on the first report");
    assert_eq!(w.server.ambient_stats().held, 0);
}
