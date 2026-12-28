//! SixM v0.4: FiveM's server-side entity, player and routing bucket natives in a Lua resource linked to a
//! live server: entity lifetimes, moves seen by players, bucket moves of entities and players, entity
//! lockdown, and cleanup when the resource stops.

use super::*;
use revived_net::netview::NetView;
use revived_net::proto::{net_kind, net_refuse, BagId, Value};
use revived_server::config::perms::{Perms, RolesConfig};
use revived_server::console::{Console, Source};
use revived_server::scripting::Scripting;
use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::Manager;

const GARAGE: &str = r#"
RegisterCommand('spawn', function(_, args)
    local v = CreateVehicle(GetHashKey(args[1]), tonumber(args[2]), 2.0, 3.0, tonumber(args[3] or 0), true, false)
    print('made', v, DoesEntityExist(v), NetworkGetNetworkIdFromEntity(v))
    while not DoesEntityExist(v) do Wait(0) end
    local c = GetEntityCoords(v)
    print('exists', v, GetEntityModel(v) == GetHashKey(args[1]), c.x, c.y, c.z, GetEntityHeading(v),
        GetEntityRoutingBucket(v), GetEntityType(v), NetworkGetNetworkIdFromEntity(v) ~= 0)
end)
RegisterCommand('ped', function(_, args)
    local p = CreatePed(4, tonumber(args[1]), 0.0, 0.0, 0.0, 0.0, true, false)
    local o = CreateObject('prop_box', 1.0, 1.0, 1.0, true, false, false)
    Wait(0)
    print('kinds', GetEntityType(p), GetEntityType(o), GetEntityModel(p), GetEntityModel(o) == GetHashKey('PROP_BOX'))
end)
RegisterCommand('move', function(_, args)
    local e = tonumber(args[1])
    SetEntityCoords(e, 10.0, 20.0, 30.0, false, false, false, false)
    SetEntityHeading(e, 450.0)
    local c = GetEntityCoords(e)
    print('moved', c.x, c.y, c.z, GetEntityHeading(e))
end)
RegisterCommand('del', function(_, args) DeleteEntity(tonumber(args[1])) end)
RegisterCommand('info', function(_, args)
    local e = tonumber(args[1])
    print('info', DoesEntityExist(e), GetEntityRoutingBucket(e), NetworkGetNetworkIdFromEntity(e), NetworkGetEntityOwner(e))
end)
RegisterCommand('ebucket', function(_, args) SetEntityRoutingBucket(tonumber(args[1]), tonumber(args[2])) end)
local held, held_handle
SetHttpHandler(function(_, res)
    local before = held and held.fuel
    local wrote = pcall(function() held.fuel = 99 end)
    local found = pcall(Entity, held_handle)
    res.send(tostring(before) .. ':' .. tostring(wrote) .. ':' .. tostring(found))
end)
RegisterCommand('bag-watch', function()
    AddStateBagChangeHandler(nil, nil, function(bag, key, value, _, replicated)
        print('bag', bag, key, value, replicated)
    end)
end)
RegisterCommand('bag-spawn', function()
    local h = CreateVehicle(1, 1, 2, 3, 0)
    held_handle = h
    held = Entity(h).state
    held.fuel = 41
    print('made', h)
end)
RegisterCommand('bag-set', function(_, a)
    held = Entity(tonumber(a[1])).state
    held:set('fuel', tonumber(a[2]), a[3] ~= 'local')
end)
RegisterCommand('bag-get', function(_, a)
    local ok, entity = pcall(Entity, tonumber(a[1]))
    print('entity state', ok, ok and entity.state.fuel, held and held.fuel)
end)
RegisterCommand('bag-delete', function(_, a)
    local h = tonumber(a[1])
    held = Entity(h).state
    held.fuel = 177
    DeleteEntity(h)
    print('retired', held.fuel, (pcall(function() held.fuel = 178 end)))
end)
RegisterCommand('bag-other', function(_, a)
    GlobalState.garage = 'open'
    Player(tonumber(a[1])).state.job = 'driver'
end)
RegisterCommand('pbucket', function(_, args) SetPlayerRoutingBucket(args[1], tonumber(args[2])) end)
RegisterCommand('lock', function(_, args) SetRoutingBucketEntityLockdownMode(tonumber(args[1]), args[2]) end)
RegisterCommand('who', function(_, args)
    local ped = GetPlayerPed(args[1])
    print('who', ped ~= 0, DoesEntityExist(ped), GetPlayerRoutingBucket(args[1]), GetEntityRoutingBucket(ped),
        NetworkGetEntityOwner(ped), GetEntityCoords(ped).z, GetEntityType(ped))
end)
RegisterCommand('bad', function(_, args)
    print(pcall(SetPlayerRoutingBucket, 1, 300))
    print(pcall(SetRoutingBucketEntityLockdownMode, 0, 'off'))
    print(pcall(CreateVehicle, {}, 0.0, 0.0, 0.0, 0.0))
    print(pcall(CreateVehicle, 1, 0 / 0, 0.0, 0.0, 0.0))
    print(DoesEntityExist(123456), GetEntityCoords(123456).x, GetPlayerPed(99), NetworkGetEntityOwner(0))
end)
"#;

fn fixture_dir(name: &str) -> std::path::PathBuf {
    use std::sync::atomic::{AtomicU32, Ordering};

    static NEXT: AtomicU32 = AtomicU32::new(0);
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("sixm-script-world-{name}-{}-{n}", std::process::id()));
        match std::fs::create_dir(&path) {
            Ok(()) => return path,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("could not create script-world fixture: {e}"),
        }
    }
}

fn setup(name: &str) -> (World, Console<LuaRuntime>, Scripting) {
    setup_scripts(name, "", None)
}

fn setup_scripts(name: &str, lua: &str, js: Option<&str>) -> (World, Console<LuaRuntime>, Scripting) {
    setup_configured(name, lua, js, Config::default())
}

pub(super) fn setup_configured(name: &str, lua: &str, js: Option<&str>, config: Config) -> (World, Console<LuaRuntime>, Scripting) {
    let mut manifest = "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n".to_owned();
    let server = format!("{GARAGE}\n{lua}");
    let mut files = vec![("server.lua", server.as_bytes())];
    if let Some(js) = js {
        manifest.push_str("server_script 'read.js'\n");
        files.push(("read.js", js.as_bytes()));
    }
    files.push(("fxmanifest.lua", manifest.as_bytes()));
    setup_files(name, &files, config)
}

/// A server with one running resource, `garage`, made of these files.
pub(super) fn setup_files(name: &str, files: &[(&str, &[u8])], config: Config) -> (World, Console<LuaRuntime>, Scripting) {
    let dir = fixture_dir(name);
    let res = dir.join("resources/garage");
    std::fs::create_dir_all(&res).unwrap();
    for (file, body) in files {
        std::fs::create_dir_all(res.join(file).parent().unwrap()).unwrap();
        std::fs::write(res.join(file), body).unwrap();
    }
    let root = dir.join("resources");
    let m = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), dir);
    assert_eq!(console.run(Source::Console, "ensure garage"), ["started garage"]);
    let mut w = World::new(config);
    let s = Scripting::attach(&mut w.server);
    (w, console, s)
}

/// Runs the world as the server's main loop does; returns the script log.
fn run(w: &mut World, console: &mut Console<LuaRuntime>, s: &mut Scripting, steps: usize) -> Vec<String> {
    run_with(w, console, s, steps, |ci, t| Some(walker(ci, t)))
}

pub(super) fn run_with(w: &mut World, console: &mut Console<LuaRuntime>, s: &mut Scripting, steps: usize, state_of: impl Fn(usize, u64) -> Option<PlayerState>) -> Vec<String> {
    let mut out = Vec::new();
    for _ in 0..steps {
        w.step(&state_of);
        for l in std::mem::take(&mut w.server.log) {
            s.player_event(console, &l);
        }
        out.extend(s.pump(console, &mut w.server, Some(w.now / 1000)));
    }
    out
}

/// Runs a console line, then the world; returns the script log.
fn cmd(w: &mut World, console: &mut Console<LuaRuntime>, s: &mut Scripting, line: &str) -> Vec<String> {
    let mut out: Vec<String> = console.run(Source::Console, line);
    out.extend(run(w, console, s, 6));
    out
}

/// What client `ci` knows of its world's network entities.
fn view(c: &Client) -> NetView {
    let mut v = NetView::default();
    for e in &c.events {
        match e {
            LinkEvent::Joined { .. } => v.clear(),
            LinkEvent::Event(ev) => {
                v.apply_event(ev);
            }
            LinkEvent::Entities { server_time_us, writes } => {
                for wr in writes {
                    v.apply_write(*server_time_us, wr);
                }
            }
            _ => {}
        }
    }
    v
}

/// The other players client `c` sees now, from its Welcome, Joins and Leaves.
fn others(c: &Client) -> Vec<u8> {
    let mut seen = std::collections::BTreeSet::new();
    for e in &c.events {
        match e {
            LinkEvent::Joined { players, .. } => {
                seen = players.iter().map(|(id, _)| *id).collect();
            }
            LinkEvent::Event(Event::Join { id, .. }) => {
                seen.insert(*id);
            }
            LinkEvent::Event(Event::Leave { id }) => {
                seen.remove(id);
            }
            _ => {}
        }
    }
    seen.into_iter().collect()
}

/// The handle a `made` line names.
fn handle(log: &[String]) -> String {
    log.iter().find(|l| l.contains("\tmade\t") || l.starts_with("[garage] made")).expect("made").split('\t').nth(1).unwrap().to_string()
}

#[test]
fn entities_live_move_and_die_as_scripts_say() {
    let (mut w, mut console, mut s) = setup("life");
    let a = w.add(cfg("Ari", ""));
    run(&mut w, &mut console, &mut s, 10);

    // Created after the script yields: no network ID and not there yet, then there with its model and heading.
    let log = cmd(&mut w, &mut console, &mut s, "spawn adder 5 -90");
    let h = handle(&log);
    assert_eq!(log, [format!("[garage] made\t{h}\tfalse\t0"), format!("[garage] exists\t{h}\ttrue\t5.0\t2.0\t3.0\t270.0\t0\t2\ttrue")]);
    let (bucket, net) = s.world.entity(h.parse().unwrap()).unwrap();
    assert_eq!(bucket, 0);
    let e = w.server.entity_in(0, net).unwrap();
    assert_eq!((e.kind, e.model, e.owner), (net_kind::VEHICLE, sixm_lua::hash_key(b"adder") as u32, w.clients[a].link.player_id().unwrap()));
    // The player sees it, facing where the script said.
    let v = view(&w.clients[a]);
    let seen = v.get(net).expect("the player has it");
    assert_eq!(seen.model, sixm_lua::hash_key(b"adder") as u32);
    let rot = seen.last.expect("the heading arrived").1.rot;
    assert!((revived_server::netid::quat_yaw(rot).to_degrees().rem_euclid(360.0) - 270.0).abs() < 0.01);

    // Moves read back at once and reach the player, its owner, too.
    let log = cmd(&mut w, &mut console, &mut s, &format!("move {h}"));
    assert_eq!(log, ["[garage] moved\t10.0\t20.0\t30.0\t90.0"]);
    assert_eq!(view(&w.clients[a]).get(net).unwrap().pos, [10.0, 20.0, 30.0]);
    assert_eq!(w.server.entity_in(0, net).unwrap().pos, [10.0, 20.0, 30.0]);
    let log = cmd(&mut w, &mut console, &mut s, &format!("info {h}"));
    assert_eq!(log, [format!("[garage] info\ttrue\t0\t{}\t{}", net.to_script(), w.clients[a].link.player_id().unwrap())]);

    // Deleted: gone for the server, the player and the script.
    let log = cmd(&mut w, &mut console, &mut s, &format!("del {h}"));
    assert!(log.is_empty(), "{log:?}");
    assert!(w.server.entity_in(0, net).is_none() && view(&w.clients[a]).is_empty());
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("info {h}")), ["[garage] info\tfalse\t0\t0\t-1"]);
    assert!(s.world.entity(h.parse().unwrap()).is_none());

    // Peds and objects; a model can be a hash or a name.
    let log = cmd(&mut w, &mut console, &mut s, "ped 1234");
    assert_eq!(log, ["[garage] kinds\t1\t3\t1234\ttrue"]);
    assert_eq!(w.server.net.len(), 2);

    // Bad arguments are errors in the script; unknown handles read as FiveM's zeros.
    let log = cmd(&mut w, &mut console, &mut s, "bad");
    assert_eq!(log.len(), 5, "{log:?}");
    assert!(log[0].contains("false") && log[0].contains("routing buckets are 0 to 255"), "{}", log[0]);
    assert!(log[1].contains("false") && log[1].contains("strict, relaxed or inactive"), "{}", log[1]);
    assert!(log[2].contains("false") && log[2].contains("model"), "{}", log[2]);
    assert!(log[3].contains("false") && log[3].contains("finite"), "{}", log[3]);
    assert_eq!(log[4], "[garage] false\t0.0\t0\t-1");
}

#[test]
fn a_stopped_resource_takes_its_entities_and_a_full_world_refuses_more() {
    let (mut w, mut console, mut s) = setup("stop");
    let a = w.add(cfg("Ari", ""));
    run(&mut w, &mut console, &mut s, 10);
    cmd(&mut w, &mut console, &mut s, "spawn adder 1");
    cmd(&mut w, &mut console, &mut s, "ped 7");
    assert_eq!((w.server.net.len(), view(&w.clients[a]).len()), (3, 3));
    // A client's own entity isn't the resource's: it stays.
    w.clients[a].link.send_event(Event::NetCreate { req: 1, kind: net_kind::VEHICLE, model: 9, pos: [0.0; 3] });
    run(&mut w, &mut console, &mut s, 4);
    assert_eq!(w.server.net.len(), 4);

    let out = console.run(Source::Console, "stop garage");
    assert_eq!(out, ["stopped garage"]);
    run(&mut w, &mut console, &mut s, 6);
    assert_eq!(w.server.net.len(), 1);
    assert_eq!(view(&w.clients[a]).entities().map(|e| e.model).collect::<Vec<_>>(), [9]);

    // Restarted, it starts from nothing; past the world's entity limit a create is refused and logged.
    console.run(Source::Console, "ensure garage");
    for _ in 0..revived_net::proto::MAX_NET_ENTITIES {
        let _ = w.server.create_entity(net_kind::OBJECT, 1, [0.0; 3], w.now);
    }
    let log = cmd(&mut w, &mut console, &mut s, "spawn adder 1");
    assert_eq!(log.len(), 2, "{log:?}");
    assert!(log[0].contains("was not created: the routing bucket holds as many entities as it can"), "{log:?}");
    assert_eq!(s.world.refused, 1);
}

#[test]
fn scoped_ambient_look_replays_on_an_active_player_bucket_move() {
    use revived_net::proto::{AmbientEntity, AmbientKind};

    let config = Config::parse("ambient = true\nscoped_sync = true\nbucket.2 = \"HostB, Watcher, Late\"").unwrap();
    let (mut w, mut console, mut scripting) = setup_configured("scoped-buckets", "", None, config);
    let source = w.add(cfg("HostA", ""));
    let dest = w.add(cfg("HostB", ""));
    let moving = w.add(cfg("Moving", ""));
    let watcher = w.add(cfg("Watcher", ""));
    run(&mut w, &mut console, &mut scripting, 10);

    for host in [source, dest] {
        w.clients[host].link.send_event(Event::AmbientOffer { on: true });
    }
    w.run(6);
    // Both worlds' first appearance has the same revision and ambient key, but differs
    // in value and geometry. Neither host changes it during the move or the late join.
    for (host, model, part) in [(source, 101, 11), (dest, 202, 22)] {
        w.clients[host].link.send_event(Event::VehicleLook { id: 0, key: 7, items: vec![part] });
        let car = AmbientEntity {
            key: 7,
            model,
            pos: [275.0, 0.0, 10.0],
            rot: [0.0, 0.0, 0.0, 1.0],
            ..Default::default()
        };
        let client = &mut w.clients[host];
        let addr = client.addr;
        for report in client.link.send_ambient(&[car], w.now) {
            w.put(None, addr, report);
        }
    }
    w.run(8);
    let looks = |c: &Client| {
        c.events.iter().filter_map(|e| match e {
            LinkEvent::Event(Event::VehicleLook { id: 0, key: 7, items }) => Some(items.clone()),
            _ => None,
        }).collect::<Vec<_>>()
    };
    let reports_model = |e: &LinkEvent, model| matches!(e,
        LinkEvent::Ambient { entities, .. } if entities.iter().any(|a|
            a.kind == AmbientKind::Vehicle && a.key == 7 && a.model == model && a.pos == [275.0, 0.0, 10.0]));
    let sees_model = |c: &Client, model| c.events.iter().any(|e| reports_model(e, model));
    assert!(sees_model(&w.clients[moving], 101));
    assert!(sees_model(&w.clients[watcher], 202));
    assert_eq!(looks(&w.clients[moving]), [vec![11]]);
    assert_eq!(looks(&w.clients[watcher]), [vec![22]]);
    w.clients[moving].events.clear();
    w.clients[watcher].events.clear();

    let id = id_of(&w.clients[moving]);
    let late = w.add(cfg("Late", ""));
    assert!(cmd(&mut w, &mut console, &mut scripting, &format!("pbucket {id} 2")).is_empty());
    w.run(8);
    assert_eq!(w.server.world_of(id), Some(2));
    assert_eq!(w.clients[moving].link.player_id(), Some(id));
    assert!(!w.clients[moving].events.iter().any(|e| matches!(e, LinkEvent::Joined { .. } | LinkEvent::Closed(_))));
    assert!(sees_model(&w.clients[moving], 202) && sees_model(&w.clients[late], 202));
    // The first command-pump tick can still report the old world's geometry before the
    // script moves the player. It must be absent once the destination is being seen.
    let new_world = w.clients[moving].events.iter().position(|e| reports_model(e, 202)).unwrap();
    assert!(!w.clients[moving].events[new_world..].iter().any(|e| reports_model(e, 101)));
    assert_eq!(looks(&w.clients[late]), [vec![22]], "fresh join gets the settled destination look");
    assert_eq!(looks(&w.clients[moving]), [vec![22]], "an active mover needs the same settled destination look, not the old one");
    assert!(looks(&w.clients[watcher]).is_empty(), "stationary follower has no appearance replay");

    w.clients[moving].events.clear();
    assert!(cmd(&mut w, &mut console, &mut scripting, &format!("pbucket {id} 2")).is_empty());
    assert!(looks(&w.clients[moving]).is_empty(), "requesting the current bucket is not a move");
}

#[test]
fn players_and_entities_move_between_routing_buckets() {
    let (mut w, mut console, mut s) = setup("buckets");
    let a = w.add(cfg("Ari", ""));
    let b = w.add(cfg("Bea", ""));
    run(&mut w, &mut console, &mut s, 10);
    let (ia, ib) = (w.clients[a].link.player_id().unwrap(), w.clients[b].link.player_id().unwrap());
    assert_eq!((others(&w.clients[a]), others(&w.clients[b])), (vec![ib], vec![ia]));

    // A vehicle moves to bucket 2: same handle, a new network ID there, deleted for bucket 0's players.
    let h = handle(&cmd(&mut w, &mut console, &mut s, "spawn adder 1 45"));
    let (_, old) = s.world.entity(h.parse().unwrap()).unwrap();
    w.server.set_state(0, BagId::Entity(old), "fuel", Some(Value::Int(80)), true).unwrap();
    assert!(cmd(&mut w, &mut console, &mut s, &format!("ebucket {h} 2")).is_empty());
    let (bucket, net) = s.world.entity(h.parse().unwrap()).unwrap();
    assert_eq!(bucket, 2);
    assert!(w.server.entity_in(0, old).is_none() && w.server.net.is_empty());
    let e = w.server.entity_in(2, net).unwrap();
    assert_eq!((e.owner, e.pos), (0, [1.0, 2.0, 3.0]), "nobody is in bucket 2 to own it");
    assert!((e.heading_degrees() - 45.0).abs() < 0.01);
    assert_eq!(w.server.state(2, BagId::Entity(net), "fuel").map(|e| e.value.clone()), Some(Value::Int(80)));
    assert!(view(&w.clients[a]).is_empty() && view(&w.clients[b]).is_empty());
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("info {h}")), [format!("[garage] info\ttrue\t2\t{}\t-1", net.to_script())]);

    // Ari follows it, with their state bag. Bea sees Ari leave; Ari sees Bea leave and gets bucket 2's world,
    // where the vehicle waited for an owner.
    w.server.set_state(0, BagId::Player(ia), "job", Some(Value::Str("taxi".into())), true).unwrap();
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("who {ia}")), ["[garage] who\ttrue\ttrue\t0\t0\t".to_string() + &ia.to_string() + "\t10.0\t1"]);
    assert!(cmd(&mut w, &mut console, &mut s, &format!("pbucket {ia} 2")).is_empty());
    assert_eq!(w.server.world_of(ia), Some(2));
    assert_eq!(w.server.log.len(), 0, "the move is logged once, already drained");
    assert_eq!((others(&w.clients[a]), others(&w.clients[b])), (vec![], vec![]));
    let va = view(&w.clients[a]);
    assert_eq!(va.entities().map(|e| (e.id, e.owner)).collect::<Vec<_>>(), [(net, ia)]);
    assert_eq!(w.server.state(0, BagId::Player(ia), "job").map(|e| e.value.clone()), Some(Value::Str("taxi".into())));
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("who {ia}")), [format!("[garage] who\ttrue\ttrue\t2\t2\t{ia}\t10.0\t1")]);
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("info {h}")), [format!("[garage] info\ttrue\t2\t{}\t{ia}", net.to_script())]);

    // Bea joins them through her ped; now both see each other again.
    let ped_b = cmd(&mut w, &mut console, &mut s, &format!("who {ib}"));
    assert!(ped_b[0].contains("\t0\t0\t"), "{ped_b:?}");
    console.run(Source::Console, &format!("pbucket {ib} 2"));
    run(&mut w, &mut console, &mut s, 10);
    assert_eq!((others(&w.clients[a]), others(&w.clients[b])), (vec![ib], vec![ia]));
    assert_eq!(view(&w.clients[b]).len(), 1);

    // Chat and network events stay in the world; the moved players keep playing and can leave cleanly.
    w.clients[a].link.send_event(Event::Chat { id: 0, text: "hi".into() });
    run(&mut w, &mut console, &mut s, 6);
    assert!(chat(&w.clients[b]).iter().any(|(id, t)| *id == ia && t == "hi"));
    // A later joiner with no assignment lands in bucket 0, alone, and can't take a moved player's name.
    let c = w.add(cfg("ari", ""));
    run(&mut w, &mut console, &mut s, 10);
    assert!(w.clients[c].link.player_id().is_none(), "the name is taken in another bucket");
    let d = w.add(cfg("Cam", ""));
    run(&mut w, &mut console, &mut s, 10);
    assert!(others(&w.clients[d]).is_empty());
    let rosters: Vec<(u8, Vec<u8>)> = w.server.bucket_rosters().map(|(b, r)| (b, r.iter().map(|(id, _)| *id).collect())).collect();
    let id_d = w.clients[d].link.player_id().unwrap();
    assert_eq!(rosters, [(0, vec![id_d]), (2, vec![ia, ib])]);
}

#[test]
fn lockdown_refuses_players_entities_in_its_bucket_only() {
    let (mut w, mut console, mut s) = setup("lockdown");
    let a = w.add(cfg("Ari", ""));
    run(&mut w, &mut console, &mut s, 10);
    let refused = |c: &Client| {
        c.events.iter().filter_map(|e| match e {
            LinkEvent::Event(Event::NetRefused { req, why }) => Some((*req, *why)),
            _ => None,
        }).collect::<Vec<_>>()
    };
    let mut req = 0;
    let mut try_create = |w: &mut World, console: &mut Console<LuaRuntime>, s: &mut Scripting| {
        req += 1;
        w.clients[a].link.send_event(Event::NetCreate { req, kind: net_kind::VEHICLE, model: 9, pos: [0.0; 3] });
        run(w, console, s, 4);
        req
    };
    for (mode, ok) in [("strict", false), ("relaxed", false), ("inactive", true)] {
        cmd(&mut w, &mut console, &mut s, &format!("lock 0 {mode}"));
        let r = try_create(&mut w, &mut console, &mut s);
        assert_eq!(refused(&w.clients[a]).contains(&(r, net_refuse::LOCKDOWN)), !ok, "{mode}");
        assert_eq!(view(&w.clients[a]).created.contains_key(&r), ok, "{mode}");
    }
    // Scripts still create in a locked-down bucket, and another bucket's lockdown doesn't apply here.
    cmd(&mut w, &mut console, &mut s, "lock 0 strict");
    cmd(&mut w, &mut console, &mut s, "lock 5 strict");
    cmd(&mut w, &mut console, &mut s, "spawn adder 1");
    assert_eq!(w.server.net.len(), 2);
    assert_eq!(w.server.lockdown(5), revived_server::routing::Lockdown::Strict);
    cmd(&mut w, &mut console, &mut s, "lock 0 inactive");
    let r = try_create(&mut w, &mut console, &mut s);
    assert!(view(&w.clients[a]).created.contains_key(&r));
}

#[test]
fn a_moved_player_restarting_on_the_same_address_stays_in_its_bucket() {
    let (mut w, mut console, mut s) = setup("restart");
    let a = w.add(cfg("Ari", ""));
    let b = w.add(cfg("Bea", ""));
    run(&mut w, &mut console, &mut s, 10);
    let (ia, ib) = (w.clients[a].link.player_id().unwrap(), w.clients[b].link.player_id().unwrap());
    cmd(&mut w, &mut console, &mut s, &format!("pbucket {ia} 3"));
    cmd(&mut w, &mut console, &mut s, &format!("pbucket {ib} 3"));
    // Ari's game restarts on the same port: it comes back to bucket 3 with Bea, not to its assignment (0).
    w.clients[a].link = ClientLink::new(cfg("Ari", ""));
    w.clients[a].events.clear();
    run(&mut w, &mut console, &mut s, 10);
    assert_eq!(w.clients[a].link.player_id(), Some(ia));
    assert_eq!(w.server.world_of(ia), Some(3));
    assert_eq!(others(&w.clients[a]), [ib]);
}

#[test]
fn lua_entity_bags_follow_accepted_changes_across_moves_and_retire() {
    let (mut w, mut console, mut s) = setup("entity-bag");
    let a = w.add(cfg("Ari", ""));
    run(&mut w, &mut console, &mut s, 10);
    let ia = w.clients[a].link.player_id().unwrap();
    assert!(cmd(&mut w, &mut console, &mut s, "bag-watch").is_empty());
    let h1 = handle(&cmd(&mut w, &mut console, &mut s, "spawn adder 1"));
    let h2 = handle(&cmd(&mut w, &mut console, &mut s, "spawn adder 2"));
    let (_, root) = s.world.entity(h1.parse().unwrap()).unwrap();
    let (_, old) = s.world.entity(h2.parse().unwrap()).unwrap();
    w.server.set_state(0, BagId::Entity(old), "fuel", Some(Value::Int(80)), true).unwrap();
    // It was accepted at the old ID, but Lua has not received it when the pump begins the move.
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("ebucket {h2} 2")),
        [format!("[garage] bag\tentity:{h2}\tfuel\t80\ttrue")]);
    let (bucket, moved) = s.world.entity(h2.parse().unwrap()).unwrap();
    assert_eq!((bucket, moved), (2, root));
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("bag-get {h2}")),
        ["[garage] entity state\ttrue\t80\tnil"]);
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("bag-set {h1} 22 local")),
        [format!("[garage] bag\tentity:{h1}\tfuel\t22\tfalse")]);
    assert_eq!(w.server.state(0, BagId::Entity(root), "fuel").unwrap().value, Value::Int(22));
    assert_eq!(w.server.state(2, BagId::Entity(moved), "fuel").unwrap().value, Value::Int(80));

    let ordinary = cmd(&mut w, &mut console, &mut s, &format!("bag-other {ia}"));
    assert_eq!(ordinary, ["[garage] bag\tglobal\tgarage\topen\ttrue".to_owned(),
        format!("[garage] bag\tplayer:{ia}\tjob\tdriver\ttrue")]);

    w.server.set_state(2, BagId::Entity(moved), "fuel", Some(Value::Int(90)), true).unwrap();
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("bag-delete {h2}")),
        ["[garage] retired\tnil\tfalse"]);
    assert!(w.server.entity_in(2, moved).is_none());
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("bag-get {h2}")),
        ["[garage] entity state\tfalse\tfalse\tnil"]);
    assert_eq!(w.server.state(0, BagId::Entity(root), "fuel").unwrap().value, Value::Int(22));
}

#[test]
fn js_reads_and_writes_live_entity_bags() {
    const LUA: &str = r#"
        RegisterCommand('js-bag-spawn', function()
            local h = CreateVehicle(1, 1, 2, 3, 0)
            Entity(h).state.fuel = 41
            TriggerEvent('fixtureEntityPending', h)
            print('made', h)
        end)
    "#;
    const JS: &str = r#"
        let held;
        on('fixtureEntityPending', h => {
            held = Entity(h).state;
            console.log('pending=' + held.fuel);
        });
        RegisterCommand('js-bag-read', (_, a) => {
            const h = Number(a[0]);
            console.log('fuel=' + Entity(h).state.fuel + ' held=' + held.fuel);
        }, false);
        RegisterCommand('js-bag-read-invalid', (_, a) => {
            const ped = GetPlayerPed(Number(a[0]));
            const net = Number(a[1]);
            console.log('ids=' + ped + ',' + net + ' values=' +
                [ped, net, 4000000000].map(id => String(Entity(id).state.fuel)).join(','));
        }, false);
        RegisterCommand('js-bag-write', (_, a) => {
            held.fuel = held.fuel + 19;
            held.set('cargo', { crates: ['a', 'b'], at: GetEntityCoords(a[0]) }, true);
            held.set('note', 'mine', false);
            console.log('fuel=' + held.fuel + ' cargo=' + held.cargo.crates.length + ' note=' + held.note);
        }, false);
        RegisterCommand('js-bag-write-invalid', (_, a) => {
            let refused = 0;
            for (const id of [GetPlayerPed(Number(a[0])), 4000000000]) {
                try { Entity(id).state.fuel = 99; } catch (e) { refused++; }
            }
            try { held.f = () => 1; } catch (e) { refused++; }
            console.log('refused=' + refused);
        }, false);
    "#;
    let (mut w, mut console, mut s) = setup_scripts("js-entity-bag", LUA, Some(JS));
    let a = w.add(cfg("Ari", ""));
    run(&mut w, &mut console, &mut s, 10);
    let player = w.clients[a].link.player_id().unwrap();

    let log = cmd(&mut w, &mut console, &mut s, "js-bag-spawn");
    let h = handle(&log);
    assert_eq!(log, ["[garage] pending=undefined", &format!("[garage] made\t{h}")]);
    let (bucket, net) = s.world.entity(h.parse().unwrap()).unwrap();
    assert_eq!(w.server.state(bucket, BagId::Entity(net), "fuel").unwrap().value, Value::Int(41));
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("js-bag-read {h}")),
        ["[garage] fuel=41 held=41"]);
    let invalid = cmd(&mut w, &mut console, &mut s, &format!("js-bag-read-invalid {player} {}", net.to_script()));
    assert_eq!(invalid.len(), 1, "{invalid:?}");
    let line = invalid[0].strip_prefix("[garage] ids=").unwrap();
    let (ids, values) = line.split_once(" values=").unwrap();
    let (ped, wire) = ids.split_once(',').unwrap();
    assert_ne!(ped, "0");
    assert_ne!(ped, h);
    assert_ne!(wire, h);
    assert_eq!(values, "undefined,undefined,undefined");

    assert!(cmd(&mut w, &mut console, &mut s, &format!("ebucket {h} 2")).is_empty());
    let (bucket, net) = s.world.entity(h.parse().unwrap()).unwrap();
    assert_eq!(bucket, 2);
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("js-bag-read {h}")),
        ["[garage] fuel=41 held=41"]);
    assert!(cmd(&mut w, &mut console, &mut s, &format!("bag-set {h} 80")).is_empty());
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("js-bag-write {h}")), ["[garage] fuel=99 cargo=2 note=mine"]);
    let state = |key: &str| w.server.state(bucket, BagId::Entity(net), key).unwrap();
    assert_eq!(state("fuel").value, Value::Int(99));
    assert!(matches!(state("cargo").value, Value::Packed(_)) && state("cargo").replicated);
    assert!(!state("note").replicated);
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("js-bag-write-invalid {player}")), ["[garage] refused=3"]);
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("js-bag-read {h}")), ["[garage] fuel=99 held=99"]);

    assert!(cmd(&mut w, &mut console, &mut s, &format!("del {h}")).is_empty());
    assert!(w.server.entity_in(bucket, net).is_none());
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("js-bag-read {h}")),
        ["[garage] fuel=undefined held=undefined"]);
}


#[test]
fn js_queues_scalar_state_only_for_its_own_live_script_entity() {
    const LUA: &str = r#"
        AddEventHandler('owned-state-fixture-lua', function(h)
            Entity(h).state.fuel = 32
        end)
    "#;
    const JS: &str = r#"
        let h;
        const queue = SixMQueueOwnedEntityStateScalar;
        RegisterCommand('own-make', () => {
            h = CreateVehicle(1, 1, 2, 3, 0);
            console.log('pending=' + queue(h, 'fuel', 9));
            console.log('made\t' + h);
        }, false);
        RegisterCommand('own-write', () => {
            const bag = Entity(h).state;
            const queued = queue(h, 'fuel', 24);
            console.log('queued=' + queued + ' before=' + bag.fuel);
        }, false);
        RegisterCommand('own-order', () => {
            const first = queue(h, 'fuel', 31);
            emit('owned-state-fixture-lua', h);
            const last = queue(h, 'fuel', 33);
            console.log('order=' + first + ',' + last + ' mirror=' + Entity(h).state.fuel);
        }, false);
        RegisterCommand('own-delete-state', () => {
            console.log('delete=' + queue(h, 'fuel', null) + ' before=' + Entity(h).state.fuel);
        }, false);
        RegisterCommand('own-bad', (_, args) => {
            const ped = GetPlayerPed(Number(args[0]));
            console.log('bad=' + [
                queue(ped, 'fuel', 12), queue(4000000000, 'fuel', 12),
                queue(h, '', 12), queue(h, 'fuel', {}), queue(h, 'fuel', undefined),
                queue(h, 'fuel', NaN), queue(h, 'k'.repeat(65), 'x'),
                queue(h, 'fuel', 'é'.repeat(300)),
            ].join(','));
        }, false);
        RegisterCommand('own-limit', () => {
            let accepted = 0;
            for (let i = 0; i < 17; i++) if (queue(h, 'extra' + i, i, false)) accepted++;
            console.log('limit=' + accepted);
        }, false);
        RegisterCommand('own-read', () => console.log('read=' + Entity(h).state.fuel), false);
    "#;
    let (mut w, mut console, mut s) = setup_scripts("js-owned-state", LUA, Some(JS));
    let client = w.add(cfg("Ari", ""));
    run(&mut w, &mut console, &mut s, 10);
    let player = w.clients[client].link.player_id().unwrap();
    assert!(cmd(&mut w, &mut console, &mut s, "bag-watch").is_empty());

    let log = cmd(&mut w, &mut console, &mut s, "own-make");
    assert_eq!(log[0], "[garage] pending=false");
    let h = handle(&log);
    let script = h.parse::<u32>().unwrap();
    let (bucket, net) = s.world.entity(script).unwrap();
    assert!(w.server.state(bucket, BagId::Entity(net), "fuel").is_none());

    let alt = console.base.join("resources/other-author");
    std::fs::create_dir(&alt).unwrap();
    std::fs::write(alt.join("fxmanifest.lua"),
        "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'other.js'\n").unwrap();
    std::fs::write(alt.join("other.js"), r#"
        RegisterCommand('other-write', (_, args) => {
            console.log('other=' + SixMQueueOwnedEntityStateScalar(Number(args[0]), 'fuel', 9));
        }, false);
    "#).unwrap();
    console.run(Source::Console, "refresh");
    assert_eq!(console.run(Source::Console, "ensure other-author"), ["started other-author"]);
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("other-write {h}")), ["[other-author] other=false"]);
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("own-bad {player}")),
        ["[garage] bad=false,false,false,false,false,false,false,false"]);
    assert!(w.server.state(bucket, BagId::Entity(net), "fuel").is_none());

    let mut logs = console.run(Source::Console, "own-write");
    assert!(w.server.state(bucket, BagId::Entity(net), "fuel").is_none(), "queue is not acceptance");
    logs.extend(run(&mut w, &mut console, &mut s, 6));
    assert_eq!(logs, ["[garage] queued=true before=undefined",
        &format!("[garage] bag\tentity:{h}\tfuel\t24\ttrue")]);
    assert_eq!(w.server.state(bucket, BagId::Entity(net), "fuel").unwrap().value, Value::Int(24));
    assert_eq!(cmd(&mut w, &mut console, &mut s, "own-read"), ["[garage] read=24"]);

    let order = cmd(&mut w, &mut console, &mut s, "own-order");
    assert_eq!(order, ["[garage] order=true,true mirror=32",
        &format!("[garage] bag\tentity:{h}\tfuel\t31\ttrue"),
        &format!("[garage] bag\tentity:{h}\tfuel\t32\ttrue"),
        &format!("[garage] bag\tentity:{h}\tfuel\t33\ttrue")]);
    assert_eq!(w.server.state(bucket, BagId::Entity(net), "fuel").unwrap().value, Value::Int(33));

    assert!(cmd(&mut w, &mut console, &mut s, &format!("ebucket {h} 2")).is_empty());
    let (moved, moved_net) = s.world.entity(script).unwrap();
    assert_eq!(moved, 2);
    assert_eq!(w.server.state(moved, BagId::Entity(moved_net), "fuel").unwrap().value, Value::Int(33));
    let deleted = cmd(&mut w, &mut console, &mut s, "own-delete-state");
    assert_eq!(deleted, ["[garage] delete=true before=33", &format!("[garage] bag\tentity:{h}\tfuel\tnil\ttrue")]);
    assert!(w.server.state(moved, BagId::Entity(moved_net), "fuel").is_none());

    let limited = cmd(&mut w, &mut console, &mut s, "own-limit");
    assert_eq!(limited[0], "[garage] limit=16");
    assert_eq!(w.server.state(moved, BagId::Entity(moved_net), "extra15").unwrap().value, Value::Int(15));
    assert!(w.server.state(moved, BagId::Entity(moved_net), "extra16").is_none());

    let mut discarded = console.run(Source::Console, "own-write");
    discarded.extend(console.run(Source::Console, &format!("del {h}")));
    discarded.extend(run(&mut w, &mut console, &mut s, 6));
    assert!(discarded.iter().any(|l| l == "[garage] queued=true before=undefined"));
    assert!(!discarded.iter().any(|l| l.contains("\tfuel\t24\t")), "{discarded:?}");
    assert!(w.server.entity_in(moved, moved_net).is_none());
    assert_eq!(cmd(&mut w, &mut console, &mut s, "own-write"), ["[garage] queued=false before=undefined"]);

    let older = handle(&cmd(&mut w, &mut console, &mut s, "own-make")).parse::<u32>().unwrap();
    let (old_bucket, old_net) = s.world.entity(older).unwrap();
    console.run(Source::Console, "own-limit");
    let pending = console.resources.as_mut().unwrap().runtime_mut().take_log();
    assert!(pending.iter().any(|l| l.resource == "garage" && l.text == "limit=16"), "{pending:?}");
    assert_eq!(console.run(Source::Console, "stop garage"), ["stopped garage"]);
    assert_eq!(console.run(Source::Console, "ensure garage"), ["started garage"]);
    assert!(console.resources.as_mut().unwrap().runtime_mut().take_ordered_state_writes().is_empty(),
        "no pending writes survive the same-name resource replacement");
    run(&mut w, &mut console, &mut s, 6);
    assert!(w.server.entity_in(old_bucket, old_net).is_none());
    let newer = handle(&cmd(&mut w, &mut console, &mut s, "own-make")).parse::<u32>().unwrap();
    assert_ne!(older, newer);
    assert_eq!(cmd(&mut w, &mut console, &mut s, "own-limit"), ["[garage] limit=16"]);
    let (fresh_bucket, fresh_net) = s.world.entity(newer).unwrap();
    assert_eq!(w.server.state(fresh_bucket, BagId::Entity(fresh_net), "extra15").unwrap().value, Value::Int(15));
}

#[test]
fn rejected_lua_entity_move_keeps_the_state_and_accepted_change() {
    let (mut w, mut console, mut s) = setup("entity-bag-refused");
    assert!(cmd(&mut w, &mut console, &mut s, "bag-watch").is_empty());
    let h = handle(&cmd(&mut w, &mut console, &mut s, "spawn adder 1"));
    let (_, old) = s.world.entity(h.parse().unwrap()).unwrap();
    for _ in 0..revived_net::proto::MAX_NET_ENTITIES {
        w.server.create_entity_in(3, net_kind::OBJECT, 1, [0.0; 3], 0.0, w.now).unwrap();
    }
    w.server.set_state(0, BagId::Entity(old), "fuel", Some(Value::Int(33)), true).unwrap();
    let out = cmd(&mut w, &mut console, &mut s, &format!("ebucket {h} 3"));
    assert_eq!(out.len(), 2, "{out:?}");
    assert!(out[0].contains("could not move to routing bucket 3"));
    assert_eq!(out[1], format!("[garage] bag\tentity:{h}\tfuel\t33\ttrue"));
    assert_eq!(s.world.entity(h.parse().unwrap()), Some((0, old)));
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("bag-get {h}")),
        ["[garage] entity state\ttrue\t33\tnil"]);
}

#[test]
fn lua_entity_bag_on_pending_creation_is_committed_only_if_creation_succeeds() {
    let (mut w, mut console, mut s) = setup("entity-bag-pending");
    assert!(cmd(&mut w, &mut console, &mut s, "bag-watch").is_empty());
    let log = cmd(&mut w, &mut console, &mut s, "bag-spawn");
    let h = handle(&log);
    let (bucket, net) = s.world.entity(h.parse().unwrap()).unwrap();
    assert_eq!(w.server.state(bucket, BagId::Entity(net), "fuel").unwrap().value, Value::Int(41));
    assert_eq!(log[1], format!("[garage] bag\tentity:{h}\tfuel\t41\ttrue"));
    w.server.set_state(bucket, BagId::Entity(net), "fuel", Some(Value::Int(42)), true).unwrap();
    assert!(w.server.delete_entity_in(bucket, net, w.now));
    assert!(run(&mut w, &mut console, &mut s, 1).is_empty());
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("bag-get {h}")),
        ["[garage] entity state\tfalse\tfalse\tnil"]);

    for _ in 0..revived_net::proto::MAX_NET_ENTITIES {
        let _ = w.server.create_entity(net_kind::OBJECT, 1, [0.0; 3], w.now);
    }
    let log = cmd(&mut w, &mut console, &mut s, "bag-spawn");
    let refused = handle(&log);
    assert_ne!(refused, h);
    assert_eq!(log.len(), 2, "{log:?}");
    assert!(log[0].contains("was not created"), "{log:?}");
    assert!(s.world.entity(refused.parse().unwrap()).is_none());
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("bag-get {refused}")),
        ["[garage] entity state\tfalse\tfalse\tnil"]);
}

#[test]
fn lua_http_first_callback_cannot_observe_or_write_a_host_retired_bag() {
    let (mut w, mut console, mut s) = setup("entity-bag-http-retire");
    let log = cmd(&mut w, &mut console, &mut s, "bag-spawn");
    let h = handle(&log);
    let (bucket, net) = s.world.entity(h.parse().unwrap()).unwrap();
    assert_eq!(w.server.state(bucket, BagId::Entity(net), "fuel").unwrap().value, Value::Int(41));

    let (http_tx, http_rx) = std::sync::mpsc::channel();
    s.set_http(http_rx);
    let (tx, rx) = std::sync::mpsc::channel();
    assert!(w.server.delete_entity_in(bucket, net, w.now));
    http_tx.send(sixm_lua::HttpIncoming {
        resource: "garage".into(),
        method: "GET".into(),
        path: "/state".into(),
        headers: Vec::new(),
        body: Vec::new(),
        address: "127.0.0.1:50000".into(),
        reply: tx,
    }).unwrap();
    assert!(run(&mut w, &mut console, &mut s, 1).is_empty());
    let reply = rx.try_recv().expect("the first pump answered the request");
    assert_eq!(reply.status, 200);
    assert_eq!(String::from_utf8(reply.body).unwrap(), "nil:false:false");
}

#[test]
fn isolated_production_race_resources_score_and_restart_independently() {
    const RACE: &str = include_str!("../../../resources/race/server.js");
    let dir = fixture_dir("paired-races");
    let root = dir.join("resources");
    for (name, bucket) in [("race_a", 4), ("race_b", 7)] {
        let res = root.join(name);
        std::fs::create_dir_all(&res).unwrap();
        std::fs::write(res.join("fxmanifest.lua"),
            "fx_version 'cerulean'\ngame 'gta6'\nserver_scripts { 'server.js', 'probe.js' }\n").unwrap();
        std::fs::write(res.join("server.js"), RACE).unwrap();
        std::fs::write(res.join("probe.js"), format!(r#"
            const round = startObservedBucketRound([{{ center: [0, 0, 0], radius: 1 }}], 2, {bucket});
            on('fixtureRacePoll', () => {{
                round.tick();
                console.log(JSON.stringify(round.standings()));
            }});
        "#)).unwrap();
    }
    let m = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), dir.clone());
    let mut w = World::new(Config::default());
    let mut s = Scripting::attach(&mut w.server);
    let a = w.add(cfg("Ari", ""));
    let b = w.add(cfg("Bea", ""));
    run(&mut w, &mut console, &mut s, 10);
    let (ia, ib) = (w.clients[a].link.player_id().unwrap(), w.clients[b].link.player_id().unwrap());
    assert!(w.server.set_player_bucket(ia, 4, w.now));
    assert!(w.server.set_player_bucket(ib, 7, w.now));
    s.pump(&mut console, &mut w.server, Some(w.now / 1000));
    for name in ["race_a", "race_b"] {
        assert_eq!(console.run(Source::Console, &format!("ensure {name}")), [format!("started {name}")]);
    }
    let poll = |w: &mut World, console: &mut Console<LuaRuntime>, s: &mut Scripting, xa, xb| {
        w.step(|ci, _| Some(PlayerState { pos: [if ci == a { xa } else { xb }, 0.0, 0.0], ..Default::default() }));
        let mut log = s.pump(console, &mut w.server, Some(w.now / 1000));
        let rt = console.resources.as_mut().unwrap().runtime_mut();
        rt.trigger_event("fixtureRacePoll", vec![]);
        assert!(rt.engine().net_events().is_empty());
        log.extend(rt.take_log().iter().map(ToString::to_string));
        log.sort_unstable();
        log
    };
    let row = |name, id, score| format!(r#"[{name}] [{{"id":{id},"score":{score},"finished":{}}}]"#, score == 1);
    assert_eq!(poll(&mut w, &mut console, &mut s, 3.0, 3.0), [row("race_a", ia, 0), row("race_b", ib, 0)]);
    assert_eq!(poll(&mut w, &mut console, &mut s, 0.0, 3.0), [row("race_a", ia, 1), row("race_b", ib, 0)]);
    assert_eq!(poll(&mut w, &mut console, &mut s, 0.0, 0.0), [row("race_a", ia, 1), row("race_b", ib, 1)]);

    assert_eq!(console.run(Source::Console, "stop race_a"), ["stopped race_a"]);
    assert_eq!(poll(&mut w, &mut console, &mut s, 0.0, 0.0), [row("race_b", ib, 1)]);
    assert_eq!(console.run(Source::Console, "ensure race_a"), ["started race_a"]);
    assert_eq!(poll(&mut w, &mut console, &mut s, 0.0, 0.0), [row("race_a", ia, 0), row("race_b", ib, 1)]);
    assert_eq!(poll(&mut w, &mut console, &mut s, 3.0, 0.0), [row("race_a", ia, 0), row("race_b", ib, 1)]);
    assert_eq!(poll(&mut w, &mut console, &mut s, 0.0, 0.0), [row("race_a", ia, 1), row("race_b", ib, 1)]);
    drop(console);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn observed_lua_race_resources_score_and_retire_in_isolated_buckets() {
    const RACE: &str = include_str!("../../../resources/race-lua/server.lua");
    let dir = fixture_dir("paired-lua-races");
    let root = dir.join("resources");
    for (name, bucket) in [("race_a", 4), ("race_b", 7)] {
        let res = root.join(name);
        std::fs::create_dir_all(&res).unwrap();
        std::fs::write(res.join("fxmanifest.lua"),
            "fx_version 'cerulean'\ngame 'gta6'\nserver_scripts { 'server.lua', 'probe.lua' }\n").unwrap();
        std::fs::write(res.join("server.lua"), RACE).unwrap();
        std::fs::write(res.join("probe.lua"), format!(r#"
            local round = StartObservedLuaBucketRound({{{{ center = {{0, 0, 0}}, radius = 1 }}}}, 2, {bucket})
            AddEventHandler('fixtureRacePoll', function()
                round.tick()
                local rows = round.standings()
                if #rows == 0 then print('empty'); return end
                for _, row in ipairs(rows) do
                    print(row.id .. ':' .. row.score .. ':' .. tostring(row.finished))
                end
            end)
        "#)).unwrap();
    }
    let m = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), dir.clone());
    let mut w = World::new(Config::default());
    let mut s = Scripting::attach(&mut w.server);
    let a = w.add(cfg("Ari", ""));
    let b = w.add(cfg("Bea", ""));
    run(&mut w, &mut console, &mut s, 10);
    let (ia, ib) = (w.clients[a].link.player_id().unwrap(), w.clients[b].link.player_id().unwrap());
    assert!(w.server.set_player_bucket(ia, 4, w.now));
    assert!(w.server.set_player_bucket(ib, 7, w.now));
    s.pump(&mut console, &mut w.server, Some(w.now / 1000));
    for name in ["race_a", "race_b"] {
        assert_eq!(console.run(Source::Console, &format!("ensure {name}")), [format!("started {name}")]);
    }
    let poll = |w: &mut World, console: &mut Console<LuaRuntime>, s: &mut Scripting, xa, xb| {
        w.step(|ci, _| Some(PlayerState { pos: [if ci == a { xa } else { xb }, 0.0, 0.0], ..Default::default() }));
        let mut log = s.pump(console, &mut w.server, Some(w.now / 1000));
        let rt = console.resources.as_mut().unwrap().runtime_mut();
        rt.trigger_event("fixtureRacePoll", vec![]);
        assert!(rt.engine().net_events().is_empty());
        log.extend(rt.take_log().iter().map(ToString::to_string));
        log.sort_unstable();
        log
    };
    let row = |name, id, score| format!("[{name}] {id}:{score}:{}", score == 1);
    assert_eq!(poll(&mut w, &mut console, &mut s, 3.0, 3.0), [row("race_a", ia, 0), row("race_b", ib, 0)]);
    assert_eq!(poll(&mut w, &mut console, &mut s, 0.0, 3.0), [row("race_a", ia, 1), row("race_b", ib, 0)]);
    assert_eq!(poll(&mut w, &mut console, &mut s, 0.0, 0.0), [row("race_a", ia, 1), row("race_b", ib, 1)]);

    assert!(w.server.set_player_bucket(ia, 5, w.now));
    assert!(w.server.set_player_bucket(ia, 4, w.now));
    assert_eq!(poll(&mut w, &mut console, &mut s, 0.0, 0.0), ["[race_a] empty".to_owned(), row("race_b", ib, 1)]);
    drop(console);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn observed_lua_race_results_are_saved_only_when_explicitly_completed() {
    use sixm_lua::ScriptValue;
    use std::path::{Path, PathBuf};

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }

    let dir = Scratch(fixture_dir("lua-race-results"));
    let root = dir.0.join("resources");
    let res = root.join("race_result");
    let kvp = dir.0.join("kvp");
    let blocked = dir.0.join("not-a-directory");
    std::fs::write(&blocked, b"test fixture").unwrap();
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(res.join("fxmanifest.lua"),
        "fx_version 'cerulean'\ngame 'gta6'\nserver_scripts { 'server.lua', 'probe.lua' }\n").unwrap();
    std::fs::write(res.join("server.lua"), include_str!("../../../resources/race-lua/server.lua")).unwrap();
    std::fs::write(res.join("probe.lua"), r#"
        local rounds = {}
        local labels = {[4] = 'course-a', [7] = 'course-b'}
        AddEventHandler('fixtureResult', function(action, bucket)
            local key = ('race-lua:last:v1:%03d'):format(bucket)
            if action == 'begin' then
                rounds[bucket] = StartObservedLuaBucketRound({{ center = {0, 0, 0}, radius = 1 }}, 2, bucket)
            elseif action == 'tick' then
                for _, round in pairs(rounds) do round.tick() end
            elseif action == 'reset' then
                rounds[bucket].reset()
            elseif action == 'save' or action == 'bad-label' then
                local round = rounds[bucket]
                local before = json.encode(round.standings())
                local ok, reason = round.saveResult(action == 'save' and labels[bucket] or 'invalid/route')
                assert(before == json.encode(round.standings()))
                print((ok and 'saved' or reason) .. ':' .. bucket)
            elseif action == 'read' then
                local r, reason = GetObservedLuaRaceResult(bucket)
                if not r then print(reason .. ':' .. bucket); return end
                local fields = 0
                for _ in pairs(r) do fields = fields + 1 end
                assert(fields == 6 and r.id == nil and r.epoch == nil)
                print(('%d:%d:%s:%d:%d:%d'):format(r.schema, r.bucket, r.routeLabel, r.checkpoints, r.entrants, r.finishers))
            elseif action == 'neighbor' then
                SetResourceKvp(key .. ':neighbor', 'other key')
            elseif action == 'wrong-type' then
                SetResourceKvpInt(key, 17)
            elseif action == 'wrong-type-readback' then
                assert(GetResourceKvpInt(key) == 17)
            elseif action == 'malformed' then
                SetResourceKvp(key, '1|7|course-b|1|1|0')
            elseif action == 'malformed-readback' then
                assert(GetResourceKvpString(key) == '1|7|course-b|1|1|0')
            elseif action == 'clear-test-key' then
                DeleteResourceKvp(key)
            end
        end)
    "#).unwrap();

    let open = |dir_path: Option<&Path>, value_limit: Option<usize>| {
        let mut limits = Limits::default();
        if let Some(n) = value_limit { limits.kvp.value = n; }
        let mut runtime = LuaRuntime::new(&root, limits);
        runtime.set_kvp_dir(dir_path.map(Path::to_path_buf));
        let m = Manager::new(&root, runtime);
        Console::new(Perms::new(RolesConfig::default()), Some(m), dir.0.clone())
    };
    let call = |console: &mut Console<LuaRuntime>, action: &str, bucket: i64| {
        let rt = console.resources.as_mut().unwrap().runtime_mut();
        rt.trigger_event("fixtureResult", vec![ScriptValue::str(action), ScriptValue::Int(bucket)]);
        assert!(rt.engine().net_events().is_empty());
        rt.take_log().iter().map(ToString::to_string).collect::<Vec<_>>()
    };
    let mut w = World::new(Config::parse("bucket.4 = \"FixtureA\"\nbucket.7 = \"FixtureB\"").unwrap());
    let a = w.add(cfg("FixtureA", ""));
    let b = w.add(cfg("FixtureB", ""));
    let mut s = Scripting::attach(&mut w.server);
    let mut console = open(Some(&kvp), None);
    run(&mut w, &mut console, &mut s, 10);
    assert_eq!(w.server.world_of(id_of(&w.clients[a])), Some(4));
    assert_eq!(w.server.world_of(id_of(&w.clients[b])), Some(7));
    assert_eq!(console.run(Source::Console, "ensure race_result"), ["started race_result"]);

    let tick = |w: &mut World, console: &mut Console<LuaRuntime>, s: &mut Scripting, xa, xb| {
        w.step(|i, _| Some(PlayerState { pos: [if i == a { xa } else { xb }, 0.0, 0.0], ..Default::default() }));
        assert!(s.pump(console, &mut w.server, Some(w.now / 1000)).is_empty());
        assert!(call(console, "tick", 4).is_empty());
    };
    let expect = |console: &mut Console<LuaRuntime>, action, bucket, line| {
        assert_eq!(call(console, action, bucket), [format!("[race_result] {line}")]);
    };
    assert!(call(&mut console, "begin", 4).is_empty());
    assert!(call(&mut console, "begin", 7).is_empty());
    tick(&mut w, &mut console, &mut s, 3.0, 3.0);
    expect(&mut console, "save", 4, "not_complete:4");
    expect(&mut console, "read", 4, "not_found:4");
    assert!(call(&mut console, "neighbor", 4).is_empty());
    expect(&mut console, "read", 4, "not_found:4");
    tick(&mut w, &mut console, &mut s, 0.0, 3.0);
    expect(&mut console, "bad-label", 4, "invalid_label:4");
    expect(&mut console, "read", 4, "not_found:4");
    expect(&mut console, "save", 4, "saved:4");
    expect(&mut console, "save", 4, "already_saved:4");
    expect(&mut console, "save", 7, "not_complete:7");
    expect(&mut console, "read", 7, "not_found:7");

    tick(&mut w, &mut console, &mut s, 0.0, 0.0);
    for (set, readback) in [("wrong-type", "wrong-type-readback"), ("malformed", "malformed-readback")] {
        assert!(call(&mut console, set, 7).is_empty());
        expect(&mut console, "read", 7, "invalid_record:7");
        expect(&mut console, "save", 7, "invalid_record:7");
        assert!(call(&mut console, readback, 7).is_empty());
        assert!(call(&mut console, "clear-test-key", 7).is_empty());
    }
    expect(&mut console, "save", 7, "saved:7");

    assert!(call(&mut console, "begin", 4).is_empty());
    tick(&mut w, &mut console, &mut s, 3.0, 0.0);
    tick(&mut w, &mut console, &mut s, 0.0, 0.0);
    let ia = id_of(&w.clients[a]);
    assert!(w.server.set_player_bucket(ia, 5, w.now));
    assert!(w.server.set_player_bucket(ia, 4, w.now));
    s.pump(&mut console, &mut w.server, Some(w.now / 1000));
    expect(&mut console, "save", 4, "invalidated:4"); // No race tick has run since the move.
    assert!(call(&mut console, "reset", 4).is_empty());
    expect(&mut console, "save", 4, "not_complete:4");
    assert_eq!(console.run(Source::Console, "stop race_result"), ["stopped race_result"]);
    assert_eq!(console.run(Source::Console, "ensure race_result"), ["started race_result"]);
    expect(&mut console, "read", 4, "1:4:course-a:1:1:1");
    expect(&mut console, "read", 7, "1:7:course-b:1:1:1");
    drop(console);

    // Reopen through a fresh manager, not its prior in-memory KVP map.
    let mut console = open(Some(&kvp), None);
    assert_eq!(console.run(Source::Console, "ensure race_result"), ["started race_result"]);
    expect(&mut console, "read", 4, "1:4:course-a:1:1:1");
    expect(&mut console, "read", 7, "1:7:course-b:1:1:1");
    drop(console);

    // No success if KVP is disabled, its path is unavailable, or the setter rejects the value.
    let limited = dir.0.join("limited");
    for (path, limit) in [(None, None), (Some(blocked.as_path()), None), (Some(limited.as_path()), Some(5))] {
        let mut console = open(path, limit);
        let mut world = World::new(Config::parse("bucket.4 = \"FixtureA\"\nbucket.7 = \"FixtureB\"").unwrap());
        let mut scripting = Scripting::attach(&mut world.server);
        assert_eq!(world.add(cfg("FixtureA", "")), a);
        assert_eq!(world.add(cfg("FixtureB", "")), b);
        run(&mut world, &mut console, &mut scripting, 10);
        assert_eq!(console.run(Source::Console, "ensure race_result"), ["started race_result"]);
        assert!(call(&mut console, "begin", 7).is_empty());
        tick(&mut world, &mut console, &mut scripting, 0.0, 3.0);
        tick(&mut world, &mut console, &mut scripting, 0.0, 0.0);
        expect(&mut console, "save", 7, "storage_unavailable:7");
        expect(&mut console, "save", 7, "storage_unavailable:7");
        if limit.is_some() { expect(&mut console, "read", 7, "not_found:7"); }
    }
}

#[test]
fn selected_map_descriptors_drive_new_observed_lua_rounds() {
    use sixm_lua::ScriptValue;

    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    let dir = Scratch(fixture_dir("selected-lua-round"));
    let root = dir.0.join("resources");
    let game = root.join("race-lua");
    let selector = root.join("map-selection");
    std::fs::create_dir_all(&game).unwrap();
    std::fs::create_dir_all(&selector).unwrap();
    std::fs::write(selector.join("fxmanifest.lua"), include_str!("../../../resources/map-selection/fxmanifest.lua")).unwrap();
    std::fs::write(selector.join("server.js"), include_str!("../../../resources/map-selection/server.js")).unwrap();
    std::fs::write(game.join("fxmanifest.lua"), format!("{}\nserver_script 'probe.lua'\n",
        include_str!("../../../resources/race-lua/fxmanifest.lua"))).unwrap();
    std::fs::write(game.join("server.lua"), include_str!("../../../resources/race-lua/server.lua")).unwrap();
    std::fs::write(game.join("probe.lua"), r#"
        local rounds = {}
        AddEventHandler('fixtureMapRound', function(action, bucket, label, game, map)
            if action == 'select' then
                print(tostring(exports['map-selection']:select(bucket, game, map)))
            elseif action == 'start' or action == 'bad-capacity' then
                local round, reason = StartSelectedObservedLuaRound(bucket, action == 'start' and 2 or 0)
                if round ~= nil then rounds[label] = round end
                print(round and 'started' or reason)
            elseif action == 'tick' then
                for _, round in pairs(rounds) do round.tick() end
            elseif action == 'score' then
                local standings = rounds[label].standings()
                assert(#standings == 1)
                print(standings[1].score .. ':' .. tostring(standings[1].finished))
            elseif action == 'state' then
                print(GetResourceState(map))
            end
        end)
    "#).unwrap();
    let manifest = |name: &str, body: &str| {
        let path = root.join(name);
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("fxmanifest.lua"), format!("fx_version 'cerulean'\ngame 'gta6'\n{body}\n")).unwrap();
    };
    let track = |name: &str, rows: &[&str]| {
        let body = rows.iter().fold("sixm_map_for 'race'\n".to_string(), |mut out, raw| {
            out.push_str(&format!("sixm_race_checkpoint '{raw}'\n"));
            out
        });
        manifest(name, &body);
    };
    track("long-track", &["[0,0,0,1]", "[5,0,0,1]"]);
    track("short-track", &["[10,0,0,1]"]);
    track("no-route", &[]);
    track("out-of-range", &["[0,0,0,1]", "[0,0,0,0]"]);
    track("far-coordinate", &["[100001,0,0,1]"]);
    track("nonfinite", &["[1e999,0,0,1]"]);
    track("non-array", &[r#"{"1":0,"2":0,"3":0,"4":1}"#]);
    track("too-many", &["[0,0,0,1]"; 129]);
    track("oversize", &[&format!("{}[0,0,0,1]", " ".repeat(129))]);
    manifest("other-game", "sixm_game_type 'race'");

    let m = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), dir.0.clone());
    let mut w = World::new(Config::parse("bucket.4 = \"MapA\"\nbucket.7 = \"MapB\"").unwrap());
    let mut s = Scripting::attach(&mut w.server);
    let a = w.add(cfg("MapA", ""));
    let b = w.add(cfg("MapB", ""));
    run(&mut w, &mut console, &mut s, 10);
    assert_eq!(w.server.world_of(id_of(&w.clients[a])), Some(4));
    assert_eq!(w.server.world_of(id_of(&w.clients[b])), Some(7));
    for name in ["race-lua", "map-selection", "other-game", "long-track", "short-track",
                 "no-route", "out-of-range", "far-coordinate", "nonfinite", "non-array", "too-many", "oversize"] {
        assert_eq!(console.run(Source::Console, &format!("ensure {name}")), [format!("started {name}")]);
    }

    let call = |console: &mut Console<LuaRuntime>, action, bucket, label, game, map| {
        let rt = console.resources.as_mut().unwrap().runtime_mut();
        rt.trigger_event("fixtureMapRound", vec![ScriptValue::str(action), ScriptValue::Int(bucket),
            ScriptValue::str(label), ScriptValue::str(game), ScriptValue::str(map)]);
        assert!(rt.engine().net_events().is_empty());
        rt.take_log().iter().map(ToString::to_string).collect::<Vec<_>>()
    };
    let check = |console: &mut Console<LuaRuntime>, action, bucket, label, game, map, expected| {
        assert_eq!(call(console, action, bucket, label, game, map), [format!("[race-lua] {expected}")]);
    };
    let start = |c: &mut Console<LuaRuntime>, bucket, label, expected| check(c, "start", bucket, label, "", "", expected);
    let select = |c: &mut Console<LuaRuntime>, bucket, game, map| check(c, "select", bucket, "", game, map, "true");
    start(&mut console, 4, "", "no_selection");
    check(&mut console, "bad-capacity", 4, "", "", "", "invalid_round");
    select(&mut console, 4, "other-game", "long-track");
    start(&mut console, 4, "", "incompatible_selection");
    for name in ["no-route", "out-of-range", "far-coordinate", "nonfinite", "non-array", "too-many", "oversize"] {
        select(&mut console, 4, "race-lua", name);
        start(&mut console, 4, "", "invalid_checkpoints");
    }
    select(&mut console, 4, "race-lua", "long-track");
    select(&mut console, 7, "race-lua", "short-track");
    start(&mut console, 4, "long", "started");
    start(&mut console, 7, "bucket7", "started");
    track("long-track", &["[20,0,0,1]"]);
    assert_eq!(console.run(Source::Console, "refresh"), ["refreshed: 0 added, 0 removed, 1 changed; changed long-track"]);
    start(&mut console, 4, "after-scan", "started");
    select(&mut console, 4, "race-lua", "short-track");
    start(&mut console, 4, "rotated", "started");

    let tick = |w: &mut World, c: &mut Console<LuaRuntime>, s: &mut Scripting, x| {
        w.step(|_, _| Some(PlayerState { pos: [x, 0.0, 0.0], ..Default::default() }));
        assert!(s.pump(c, &mut w.server, Some(w.now / 1000)).is_empty());
        assert!(call(c, "tick", 0, "", "", "").is_empty());
    };
    let scores = |c: &mut Console<LuaRuntime>, long, short| {
        for label in ["long", "after-scan"] {
            check(c, "score", 4, label, "", "", long);
        }
        for (bucket, label) in [(4, "rotated"), (7, "bucket7")] {
            check(c, "score", bucket, label, "", "", short);
        }
    };
    tick(&mut w, &mut console, &mut s, 3.0);
    tick(&mut w, &mut console, &mut s, 0.0);
    scores(&mut console, "1:false", "0:false");
    tick(&mut w, &mut console, &mut s, 5.0);
    scores(&mut console, "2:true", "0:false");
    tick(&mut w, &mut console, &mut s, 10.0);
    scores(&mut console, "2:true", "1:true");

    assert_eq!(console.run(Source::Console, "stop short-track"), ["stopped short-track"]);
    start(&mut console, 4, "", "no_selection");
    start(&mut console, 7, "", "no_selection");
    check(&mut console, "state", 0, "", "", "short-track", "stopped");
    scores(&mut console, "2:true", "1:true"); // Existing rounds already hold a snapshot.
    assert_eq!(console.run(Source::Console, "restart long-track"), ["stopped long-track", "started long-track"]);
    select(&mut console, 4, "race-lua", "long-track");
    start(&mut console, 4, "redeployed", "started");
    tick(&mut w, &mut console, &mut s, 3.0);
    tick(&mut w, &mut console, &mut s, 0.0);
    check(&mut console, "score", 4, "redeployed", "", "", "0:false");
    tick(&mut w, &mut console, &mut s, 20.0);
    check(&mut console, "score", 4, "redeployed", "", "", "1:true");
    scores(&mut console, "2:true", "1:true");
    assert_eq!(console.run(Source::Console, "stop map-selection"), ["stopped map-selection"]);
    start(&mut console, 4, "", "selection_unavailable");
}


#[test]
fn shipped_js_race_starts_from_explicit_deployed_map_selection() {
    use sixm_lua::ScriptValue;

    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    let dir = Scratch(fixture_dir("selected-js-round"));
    let root = dir.0.join("resources");
    for name in ["race", "race-lua", "map-selection"] {
        std::fs::create_dir_all(root.join(name)).unwrap();
    }
    std::fs::write(root.join("race/server.js"), include_str!("../../../resources/race/server.js")).unwrap();
    std::fs::write(root.join("race/fxmanifest.lua"), format!("{}\nserver_script 'probe.js'\n",
        include_str!("../../../resources/race/fxmanifest.lua"))).unwrap();
    std::fs::write(root.join("race-lua/server.lua"), include_str!("../../../resources/race-lua/server.lua")).unwrap();
    std::fs::write(root.join("race-lua/fxmanifest.lua"), include_str!("../../../resources/race-lua/fxmanifest.lua")).unwrap();
    std::fs::write(root.join("map-selection/server.js"), include_str!("../../../resources/map-selection/server.js")).unwrap();
    std::fs::write(root.join("map-selection/fxmanifest.lua"), include_str!("../../../resources/map-selection/fxmanifest.lua")).unwrap();
    std::fs::write(root.join("race/probe.js"), r#"
        const fixtureRounds = new Map();
        on('fixtureJsSelectedMapRound', (action, bucket, label, game, map) => {
            if (action === 'select') {
                console.log(String(exports['map-selection'].select(bucket, game, map)));
            } else if (action === 'selected') {
                console.log(exports['map-selection'].getSelection(bucket)?.gameResource ?? 'none');
            } else if (action === 'start' || action === 'bad-capacity') {
                const { round, reason } = startSelectedObservedJsRound(bucket, action === 'start' ? 2 : 0);
                if (round) fixtureRounds.set(label, round);
                console.log(round ? 'started' : reason);
            } else if (action === 'tick') {
                for (const round of fixtureRounds.values()) round.tick();
            } else if (action === 'score') {
                const rows = fixtureRounds.get(label).standings();
                console.log(rows.map(row => [row.id, row.score, row.finished].join(':')).join(',') || 'empty');
            }
        });
    "#).unwrap();
    let track = |name: &str, rows: &[&str]| {
        let path = root.join(name);
        std::fs::create_dir_all(&path).unwrap();
        let mut manifest = "fx_version 'cerulean'\ngame 'gta6'\nsixm_map_for 'race'\n".to_owned();
        for raw in rows {
            manifest.push_str(&format!("sixm_race_checkpoint '{raw}'\n"));
        }
        std::fs::write(path.join("fxmanifest.lua"), manifest).unwrap();
    };
    track("long-track", &["[0,0,0,1]", "[5,0,0,1]"]);
    track("short-track", &["[10,0,0,1]"]);
    track("bad-shape", &[r#"{"0":0,"1":0,"2":0,"3":1}"#]);
    track("bad-number", &["[1e999,0,0,1]"]);
    track("overlarge", &[&format!("{}[0,0,0,1]", " ".repeat(129))]);
    track("bad-radius", &["[0,0,0,0.01]"]);

    let m = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let mut c = Console::new(Perms::new(RolesConfig::default()), Some(m), dir.0.clone());
    let mut w = World::new(Config::parse("bucket.4 = \"MapA\"\nbucket.7 = \"MapB\"").unwrap());
    let mut s = Scripting::attach(&mut w.server);
    let a = w.add(cfg("MapA", ""));
    let b = w.add(cfg("MapB", ""));
    run(&mut w, &mut c, &mut s, 10);
    let (a, b) = (id_of(&w.clients[a]), id_of(&w.clients[b]));
    assert_eq!((w.server.world_of(a), w.server.world_of(b)), (Some(4), Some(7)));
    for name in ["race", "race-lua", "map-selection", "long-track", "short-track", "bad-shape", "bad-number", "overlarge", "bad-radius"] {
        assert_eq!(c.run(Source::Console, &format!("ensure {name}")), [format!("started {name}")]);
    }
    let call = |c: &mut Console<LuaRuntime>, action: &str, bucket: i64, label: &str, game: &str, map: &str| {
        let rt = c.resources.as_mut().unwrap().runtime_mut();
        rt.trigger_event("fixtureJsSelectedMapRound", vec![ScriptValue::str(action), ScriptValue::Int(bucket),
            ScriptValue::str(label), ScriptValue::str(game), ScriptValue::str(map)]);
        assert!(rt.engine().net_events().is_empty());
        rt.take_log().iter().map(ToString::to_string).collect::<Vec<_>>()
    };
    let check = |c: &mut Console<LuaRuntime>, action: &str, bucket: i64, label: &str, game: &str, map: &str, expected: &str| {
        assert_eq!(call(c, action, bucket, label, game, map), [format!("[race] {expected}")]);
    };
    let start = |c: &mut Console<LuaRuntime>, bucket, label, expected| check(c, "start", bucket, label, "", "", expected);
    let pick = |c: &mut Console<LuaRuntime>, bucket, game, map, expected| check(c, "select", bucket, "", game, map, expected);
    let score = |c: &mut Console<LuaRuntime>, label, expected: &str| check(c, "score", 4, label, "", "", expected);
    let count = |c: &mut Console<LuaRuntime>, label, n, finished| score(c, label, &format!("{a}:{n}:{finished}"));
    let tick = |w: &mut World, c: &mut Console<LuaRuntime>, s: &mut Scripting, x| {
        w.step(|_, _| Some(PlayerState { pos: [x, 0.0, 0.0], ..Default::default() }));
        assert!(s.pump(c, &mut w.server, Some(w.now / 1000)).is_empty());
        assert!(call(c, "tick", 4, "", "", "").is_empty());
    };

    start(&mut c, 4, "", "no_selection");
    check(&mut c, "bad-capacity", 4, "", "", "", "invalid_round");
    pick(&mut c, 4, "race-lua", "long-track", "true");
    check(&mut c, "selected", 4, "", "", "", "race-lua");
    start(&mut c, 4, "", "incompatible_selection");
    for map in ["bad-shape", "bad-number", "overlarge", "bad-radius"] {
        pick(&mut c, 4, "race", map, "true");
        start(&mut c, 4, "", "invalid_checkpoints");
    }
    pick(&mut c, 4, "race", "long-track", "true");
    start(&mut c, 4, "original", "started");
    start(&mut c, 7, "", "no_selection");

    track("long-track", &["[20,0,0,1]"]);
    assert_eq!(c.run(Source::Console, "refresh"), ["refreshed: 0 added, 0 removed, 1 changed; changed long-track"]);
    pick(&mut c, 4, "race", "short-track", "true");
    start(&mut c, 4, "next", "started");
    assert_eq!(c.run(Source::Console, "stop long-track"), ["stopped long-track"]);
    pick(&mut c, 7, "race", "long-track", "false");
    start(&mut c, 7, "", "no_selection");

    tick(&mut w, &mut c, &mut s, 3.0);
    w.now += 300_000;
    assert!(s.pump(&mut c, &mut w.server, Some(w.now / 1000)).is_empty());
    assert!(call(&mut c, "tick", 4, "", "", "").is_empty());
    tick(&mut w, &mut c, &mut s, 0.0);
    assert!(call(&mut c, "tick", 4, "", "", "").is_empty()); // Same receipt.
    count(&mut c, "original", 0, false);
    tick(&mut w, &mut c, &mut s, 3.0);
    tick(&mut w, &mut c, &mut s, 0.0);
    count(&mut c, "original", 1, false);
    count(&mut c, "next", 0, false);
    tick(&mut w, &mut c, &mut s, 5.0);
    count(&mut c, "original", 2, true);
    count(&mut c, "next", 0, false);
    tick(&mut w, &mut c, &mut s, 10.0);
    count(&mut c, "original", 2, true);
    count(&mut c, "next", 1, true);

    assert!(w.server.set_player_bucket(a, 7, w.now));
    assert!(w.server.set_player_bucket(a, 4, w.now));
    tick(&mut w, &mut c, &mut s, 3.0);
    score(&mut c, "original", "empty");
    score(&mut c, "next", "empty");
    assert_eq!(w.server.world_of(b), Some(7));
    assert_eq!(c.run(Source::Console, "stop short-track"), ["stopped short-track"]);
    start(&mut c, 4, "", "no_selection");
    assert_eq!(c.run(Source::Console, "stop map-selection"), ["stopped map-selection"]);
    start(&mut c, 4, "", "selection_unavailable");
}

#[test]
fn selected_map_js_results_save_only_completed_original_entrants() {
    use sixm_lua::ScriptValue;
    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    let dir = Scratch(fixture_dir("selected-js-archive"));
    let root = dir.0.join("resources");
    for n in ["race", "map-selection", "course-a", "course-b"] {
        std::fs::create_dir_all(root.join(n)).unwrap();
    }
    std::fs::write(root.join("race/server.js"), include_str!("../../../resources/race/server.js")).unwrap();
    std::fs::write(root.join("race/fxmanifest.lua"), format!("{}\nserver_script 'probe.js'\n",
        include_str!("../../../resources/race/fxmanifest.lua"))).unwrap();
    std::fs::write(root.join("map-selection/server.js"), include_str!("../../../resources/map-selection/server.js")).unwrap();
    std::fs::write(root.join("map-selection/fxmanifest.lua"), include_str!("../../../resources/map-selection/fxmanifest.lua")).unwrap();
    for (n, x) in [("course-a", 0), ("course-b", 10)] {
        std::fs::write(root.join(n).join("fxmanifest.lua"), format!(
            "fx_version 'cerulean'\ngame 'gta6'\nsixm_map_for 'race'\nsixm_race_checkpoint '[{x},0,0,1]'\n"
        )).unwrap();
    }
    std::fs::write(root.join("race/probe.js"), r#"
        const rounds = new Map();
        on('fixtureJsArchive', (action, bucket, arg) => {
            const key = 'race-js:last:v1:' + String(bucket).padStart(3, '0');
            const round = rounds.get(bucket);
            if (action === 'select') {
                console.log(String(exports['map-selection'].select(bucket, 'race', arg)));
            } else if (action === 'begin') {
                const start = startSelectedObservedJsRound(bucket, 3);
                if (start.round) rounds.set(bucket, start.round);
                console.log(start.reason ?? 'started');
            } else if (action === 'tick') {
                for (const current of rounds.values()) current.tick();
            } else if (action === 'reset') {
                round.reset();
            } else if (action === 'save') {
                const before = JSON.stringify(round.standings());
                const saved = round.saveResult(arg);
                if (JSON.stringify(round.standings()) !== before) throw new Error('changed standings');
                console.log(saved.saved ? 'saved' : saved.reason);
            } else if (action === 'read') {
                const r = getObservedJsRaceResult(bucket);
                console.log(r.result ? JSON.stringify(r.result) : r.reason);
            } else if (action === 'neighbor') {
                SetResourceKvp(key + ':neighbor', 'neighbor');
            } else if (action === 'wrong-type') {
                SetResourceKvpInt(key, 17);
            } else if (action === 'wrong-type-readback') {
                console.log(String(GetResourceKvpInt(key)));
            } else if (action === 'malformed') {
                SetResourceKvp(key, '1|07|course-b|1|1|1');
            } else if (action === 'raw') {
                console.log(GetResourceKvpString(key));
            } else if (action === 'fixture-clear') {
                DeleteResourceKvp(key);
            } else if (action === 'setter-status') {
                try { SetResourceKvp(key, '1|7|course-b|1|1|1'); }
                catch (_) { console.log('setter-error'); return; }
                console.log('setter-returned');
            }
        });
    "#).unwrap();

    let kvp = dir.0.join("kvp");
    let open = |path: &std::path::Path, limit: Option<usize>| {
        let mut limits = Limits::default();
        if let Some(value) = limit { limits.kvp.value = value; }
        let mut rt = LuaRuntime::new(&root, limits);
        rt.set_kvp_dir(Some(path.to_owned()));
        let mut c = Console::new(Perms::new(RolesConfig::default()), Some(Manager::new(&root, rt)), dir.0.clone());
        for n in ["race", "map-selection", "course-a", "course-b"] {
            assert_eq!(c.run(Source::Console, &format!("ensure {n}")), [format!("started {n}")]);
        }
        c
    };
    let call = |c: &mut Console<LuaRuntime>, action: &str, bucket: i64, arg: &str| {
        let rt = c.resources.as_mut().unwrap().runtime_mut();
        rt.trigger_event("fixtureJsArchive", vec![ScriptValue::str(action), ScriptValue::Int(bucket), ScriptValue::str(arg)]);
        assert!(rt.engine().net_events().is_empty());
        rt.take_log().iter().map(ToString::to_string).collect::<Vec<_>>()
    };
    let check = |c: &mut Console<LuaRuntime>, action, bucket, arg, expected| {
        assert_eq!(call(c, action, bucket, arg), [format!("[race] {expected}")]);
    };
    let tick = |w: &mut World, c: &mut Console<LuaRuntime>, sr: &mut Scripting, x: [f64; 4]| {
        w.step(|i, _| Some(PlayerState { pos: [x[i], 0.0, 0.0], ..Default::default() }));
        assert!(sr.pump(c, &mut w.server, Some(w.now / 1000)).is_empty());
        assert!(call(c, "tick", 4, "").is_empty());
    };
    let mut c = open(&kvp, None);
    let mut w = World::new(Config::parse("bucket.4 = \"TrackA\"\nbucket.7 = \"TrackB\"").unwrap());
    let mut sr = Scripting::attach(&mut w.server);
    let a = w.add(cfg("TrackA", ""));
    let a2 = w.add(cfg("SecondA", ""));
    let b = w.add(cfg("TrackB", ""));
    run(&mut w, &mut c, &mut sr, 10);
    let a2_id = id_of(&w.clients[a2]);
    assert!(w.server.set_player_bucket(a2_id, 4, w.now));
    sr.pump(&mut c, &mut w.server, Some(w.now / 1000));
    assert_eq!((a, a2, b), (0, 1, 2));
    check(&mut c, "select", 4, "course-a", "true");
    check(&mut c, "select", 7, "course-b", "true");
    for bucket in [4, 7] { check(&mut c, "begin", bucket, "", "started"); }
    let late = w.add(cfg("Late", ""));
    run(&mut w, &mut c, &mut sr, 10);
    assert!(w.server.set_player_bucket(id_of(&w.clients[late]), 4, w.now));
    tick(&mut w, &mut c, &mut sr, [3., 3., 13., 3.]);
    tick(&mut w, &mut c, &mut sr, [0., 3., 10., 3.]);
    check(&mut c, "save", 4, "course-a", "not_complete");
    check(&mut c, "read", 4, "", "not_found");
    assert!(call(&mut c, "neighbor", 4, "").is_empty());
    check(&mut c, "read", 4, "", "not_found");
    tick(&mut w, &mut c, &mut sr, [0., 0., 10., 3.]);
    check(&mut c, "save", 4, "course-a\n", "invalid_label");
    check(&mut c, "read", 4, "", "not_found");
    check(&mut c, "save", 4, "course-a", "saved");
    check(&mut c, "save", 4, "course-a", "already_saved");
    assert!(call(&mut c, "wrong-type", 7, "").is_empty());
    check(&mut c, "save", 7, "course-b", "invalid_record");
    check(&mut c, "wrong-type-readback", 7, "", "17");
    assert!(call(&mut c, "malformed", 7, "").is_empty());
    check(&mut c, "read", 7, "", "invalid_record");
    check(&mut c, "save", 7, "course-b", "invalid_record");
    check(&mut c, "raw", 7, "", "1|07|course-b|1|1|1");
    assert!(call(&mut c, "fixture-clear", 7, "").is_empty());
    check(&mut c, "save", 7, "course-b", "saved");
    check(&mut c, "begin", 7, "", "started");
    tick(&mut w, &mut c, &mut sr, [3., 3., 13., 3.]);
    tick(&mut w, &mut c, &mut sr, [0., 0., 10., 3.]);
    check(&mut c, "save", 7, "course-b", "already_recorded");
    assert!(w.server.set_player_bucket(id_of(&w.clients[b]), 5, w.now));
    assert!(w.server.set_player_bucket(id_of(&w.clients[b]), 7, w.now));
    assert!(sr.pump(&mut c, &mut w.server, Some(w.now / 1000)).is_empty());
    check(&mut c, "save", 7, "changed", "invalidated");
    tick(&mut w, &mut c, &mut sr, [0., 0., 10., 3.]);
    check(&mut c, "save", 7, "changed", "not_complete");
    check(&mut c, "select", 7, "course-a", "true");
    check(&mut c, "begin", 7, "", "started");
    tick(&mut w, &mut c, &mut sr, [0., 0., 3., 3.]);
    tick(&mut w, &mut c, &mut sr, [0., 0., 0., 3.]);
    check(&mut c, "save", 7, "course-a", "saved");
    check(&mut c, "begin", 7, "", "started");
    assert!(call(&mut c, "reset", 7, "").is_empty());
    check(&mut c, "save", 7, "course-b", "not_complete");

    let a_result = r#"{"schema":1,"bucket":4,"routeLabel":"course-a","checkpoints":1,"entrants":2,"finishers":2}"#;
    let b_result = r#"{"schema":1,"bucket":7,"routeLabel":"course-a","checkpoints":1,"entrants":1,"finishers":1}"#;
    assert_eq!(c.run(Source::Console, "stop race"), ["stopped race"]);
    assert_eq!(c.run(Source::Console, "ensure race"), ["started race"]);
    check(&mut c, "read", 4, "", a_result);
    check(&mut c, "read", 7, "", b_result);
    drop(c);
    let mut c = open(&kvp, None);
    check(&mut c, "read", 4, "", a_result);
    check(&mut c, "read", 7, "", b_result);

    let limited = dir.0.join("limited");
    let mut c = open(&limited, Some(5));
    let mut w = World::new(Config::parse("bucket.7 = \"TrackB\"").unwrap());
    let mut sr = Scripting::attach(&mut w.server);
    w.add(cfg("TrackB", ""));
    run(&mut w, &mut c, &mut sr, 10);
    check(&mut c, "select", 7, "course-b", "true");
    check(&mut c, "begin", 7, "", "started");
    tick(&mut w, &mut c, &mut sr, [13., 3., 3., 3.]);
    tick(&mut w, &mut c, &mut sr, [10., 3., 3., 3.]);
    check(&mut c, "setter-status", 7, "", "setter-error");
    check(&mut c, "save", 7, "course-b", "storage_unavailable");
    check(&mut c, "read", 7, "", "not_found");
}

#[test]
fn depot_example_restores_an_accepted_entity_and_scalar_bag_only_on_request() {
    use revived_net::statebag::StateView;
    use sixm_lua::ScriptValue;
    use std::path::{Path, PathBuf};

    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    let dir = Scratch(fixture_dir("depot-display"));
    let root = dir.0.join("resources");
    let resource = root.join("depot-display");
    let kvp = dir.0.join("kvp");
    std::fs::create_dir_all(&resource).unwrap();
    std::fs::write(resource.join("fxmanifest.lua"), format!("{}\nserver_script 'probe.lua'\n",
        include_str!("../../../resources/depot-display/fxmanifest.lua"))).unwrap();
    std::fs::write(resource.join("server.lua"), include_str!("../../../resources/depot-display/server.lua")).unwrap();
    std::fs::write(resource.join("probe.lua"), r#"
        AddEventHandler('fixtureDepot', function(action)
            local key = 'depot-display:mode'
            if action == 'restore' then
                local status, why = RestoreDepotDisplay()
                print(status or why)
            elseif action == 'save' or action == 'bad-mode' then
                local ok, why = SaveDepotDisplayMode(action == 'save' and 'open' or 'private-fixture-value')
                print(ok and 'saved' or why)
            elseif action == 'status' then
                local status, handle, mode = GetDepotDisplayStatus()
                print(handle and (status .. ':' .. tostring(handle) .. ':' .. mode) or status)
            elseif action == 'wrong-type' then
                SetResourceKvpInt(key, 14)
            elseif action == 'check-wrong-type' then
                assert(GetResourceKvpInt(key) == 14)
            elseif action == 'malformed' then
                SetResourceKvp(key, '2:future')
            elseif action == 'check-malformed' then
                assert(GetResourceKvpString(key) == '2:future')
            elseif action == 'clear-fixture' then
                DeleteResourceKvp(key)
            elseif action == 'check-record' then
                assert(GetResourceKvpString(key) == '1:open')
            end
        end)
    "#).unwrap();

    let open = |path: Option<&Path>, limit: Option<usize>| {
        let mut limits = Limits::default();
        if let Some(limit) = limit { limits.kvp.value = limit; }
        let mut runtime = LuaRuntime::new(&root, limits);
        runtime.set_kvp_dir(path.map(Path::to_path_buf));
        let m = Manager::new(&root, runtime);
        Console::new(Perms::new(RolesConfig::default()), Some(m), dir.0.clone())
    };
    let call = |console: &mut Console<LuaRuntime>, action| {
        let rt = console.resources.as_mut().unwrap().runtime_mut();
        rt.trigger_event("fixtureDepot", vec![ScriptValue::str(action)]);
        assert!(rt.engine().net_events().is_empty());
        rt.take_log().iter().map(ToString::to_string).collect::<Vec<_>>()
    };
    let expect = |c: &mut Console<LuaRuntime>, action, line| {
        assert_eq!(call(c, action), [format!("[depot-display] {line}")]);
    };
    let accepted_handle = |c: &mut Console<LuaRuntime>| -> u32 {
        let lines = call(c, "status");
        assert_eq!(lines.len(), 1, "{lines:?}");
        lines[0].strip_prefix("[depot-display] ready:").unwrap().strip_suffix(":open").unwrap().parse().unwrap()
    };
    let state_handlers = |c: &mut Console<LuaRuntime>| {
        c.resources.as_mut().unwrap().runtime_mut().engine().stats("depot-display").unwrap().state_handlers
    };
    let state = |c: &Client| {
        let mut v = StateView::default();
        for e in &c.events {
            if let LinkEvent::Event(ev) = e { v.apply_event(ev); }
        }
        v
    };
    let model = sixm_lua::hash_key(b"prop_box") as u32;
    let has_display_events = |c: &Client, net| {
        assert!(c.events.iter().any(|e| matches!(e, LinkEvent::Event(Event::NetSpawn {
            net: id, kind: net_kind::OBJECT, model: m, .. }) if *id == net && *m == model)));
        assert!(c.events.iter().any(|e| matches!(e, LinkEvent::Event(Event::StateSet {
            bag: BagId::Entity(id), key, value: Some(Value::Str(mode)), .. })
            if *id == net && key == "depot_mode" && mode == "open")));
        assert_eq!(state(c).get(BagId::Entity(net), "depot_mode"), Some(&Value::Str("open".into())));
        assert_eq!(view(c).get(net).unwrap().model, model);
    };
    let isolated_has_no_display = |c: &Client| {
        assert!(!c.events.iter().any(|e| matches!(e, LinkEvent::Event(Event::NetSpawn {model: m, ..})
            if *m == model)));
        assert!(!c.events.iter().any(|e| matches!(e, LinkEvent::Event(Event::StateSet {
            bag: BagId::Entity(_), key, .. }) if key == "depot_mode")));
    };

    let mut c = open(Some(&kvp), None);
    let mut w = World::new(Config::parse("bucket.2 = \"OtherWorld\"").unwrap());
    let observer = w.add(cfg("DisplayWorld", ""));
    let isolated = w.add(cfg("OtherWorld", ""));
    let mut s = Scripting::attach(&mut w.server);
    run(&mut w, &mut c, &mut s, 10);
    assert_eq!(w.server.world_of(id_of(&w.clients[observer])), Some(0));
    assert_eq!(w.server.world_of(id_of(&w.clients[isolated])), Some(2));
    assert_eq!(c.run(Source::Console, "ensure depot-display"), ["started depot-display"]);
    expect(&mut c, "status", "idle");
    expect(&mut c, "restore", "not_saved");
    expect(&mut c, "bad-mode", "invalid_mode");
    for (set, readback) in [("wrong-type", "check-wrong-type"), ("malformed", "check-malformed")] {
        assert!(call(&mut c, set).is_empty());
        expect(&mut c, "restore", "invalid_record");
        expect(&mut c, "save", "invalid_record");
        assert!(call(&mut c, readback).is_empty());
        assert!(call(&mut c, "clear-fixture").is_empty());
    }
    assert!(w.server.net.is_empty());

    expect(&mut c, "save", "saved");
    assert!(call(&mut c, "check-record").is_empty());
    run(&mut w, &mut c, &mut s, 4);
    assert!(w.server.net.is_empty(), "save alone does not create an entity");
    // A caller can stop polling even after the entity and bag were accepted.
    // On the next trusted call the expired request must remove its own entity
    // and handler, not report ready or touch an unrelated entity.
    let unrelated = w.server.create_entity(net_kind::OBJECT, 1, [1.0; 3], w.now).unwrap();
    expect(&mut c, "restore", "pending");
    expect(&mut c, "status", "pending");
    expect(&mut c, "restore", "pending");
    run(&mut w, &mut c, &mut s, 4);
    expect(&mut c, "status", "pending"); // Registers the listener and queues the scalar write.
    assert_eq!(state_handlers(&mut c), 1);
    run(&mut w, &mut c, &mut s, 90);
    let abandoned = view(&w.clients[observer]).entities().find(|e| e.model == model).unwrap().id;
    has_display_events(&w.clients[observer], abandoned);
    assert!(w.server.net.get(abandoned).is_some(), "no unconditional background cleanup");
    expect(&mut c, "status", "failed");
    assert_eq!(state_handlers(&mut c), 0);
    run(&mut w, &mut c, &mut s, 6);
    assert!(w.server.net.get(abandoned).is_none());
    assert!(w.clients[observer].events.contains(&LinkEvent::Event(Event::NetDelete { net: abandoned })));
    assert!(w.server.net.get(unrelated).is_some());
    assert!(w.server.delete_entity(unrelated, w.now));

    expect(&mut c, "restore", "pending");
    run(&mut w, &mut c, &mut s, 4);
    expect(&mut c, "status", "pending");
    run(&mut w, &mut c, &mut s, 8);
    let old = accepted_handle(&mut c);
    assert_eq!(state_handlers(&mut c), 0);
    let (bucket, old_net) = s.world.entity(old).unwrap();
    assert_eq!(bucket, 0);
    has_display_events(&w.clients[observer], old_net);
    isolated_has_no_display(&w.clients[isolated]);
    assert_eq!(w.server.net.len(), 1);
    expect(&mut c, "restore", "already_present");

    assert_eq!(c.run(Source::Console, "stop depot-display"), ["stopped depot-display"]);
    run(&mut w, &mut c, &mut s, 8);
    assert!(w.server.net.is_empty());
    assert!(w.clients[observer].events.contains(&LinkEvent::Event(Event::NetDelete { net: old_net })));
    assert!(view(&w.clients[observer]).get(old_net).is_none());
    assert_eq!(state(&w.clients[observer]).get(BagId::Entity(old_net), "depot_mode"), None);
    assert_eq!(c.run(Source::Console, "ensure depot-display"), ["started depot-display"]);
    run(&mut w, &mut c, &mut s, 8);
    expect(&mut c, "status", "idle");
    assert!(w.server.net.is_empty(), "resource start itself does not restore");
    expect(&mut c, "restore", "pending");
    run(&mut w, &mut c, &mut s, 4);
    expect(&mut c, "status", "pending");
    run(&mut w, &mut c, &mut s, 8);
    let fresh = accepted_handle(&mut c);
    let (bucket, fresh_net) = s.world.entity(fresh).unwrap();
    assert_eq!(bucket, 0);
    assert_ne!(fresh, old);
    assert_ne!(fresh_net, old_net);
    has_display_events(&w.clients[observer], fresh_net);
    isolated_has_no_display(&w.clients[isolated]);
    assert_eq!(w.server.net.len(), 1);

    // A normal host capacity refusal must never become a successful readback.
    assert_eq!(c.run(Source::Console, "stop depot-display"), ["stopped depot-display"]);
    run(&mut w, &mut c, &mut s, 6);
    assert!(w.server.net.is_empty());
    // A separate empty registry has no temporarily retired IDs or per-player owner cap.
    let mut full = World::new(Config::default());
    full.now = w.now; // Keep the shared Lua runtime's clock monotonic.
    let mut full_scripts = Scripting::attach(&mut full.server);
    for _ in 0..revived_net::proto::MAX_NET_ENTITIES {
        assert!(full.server.create_entity(net_kind::OBJECT, 1, [0.0; 3], full.now).is_ok());
    }
    assert_eq!(c.run(Source::Console, "ensure depot-display"), ["started depot-display"]);
    let refused = full_scripts.world.refused;
    expect(&mut c, "restore", "pending");
    let log = run(&mut full, &mut c, &mut full_scripts, 90);
    assert!(log.iter().any(|line| line.contains("was not created: the routing bucket holds as many entities as it can")), "{log:?}");
    expect(&mut c, "status", "failed");
    assert_eq!(full_scripts.world.refused, refused + 1);
    assert_eq!(full.server.net.len(), revived_net::proto::MAX_NET_ENTITIES);
    assert!(full.server.net.entities().all(|e| e.model == 1));
    assert!(call(&mut c, "check-record").is_empty());
    drop(c);

    let capped = dir.0.join("small-kvp");
    for (path, limit) in [(None, None), (Some(capped.as_path()), Some(3))] {
        let mut c = open(path, limit);
        assert_eq!(c.run(Source::Console, "ensure depot-display"), ["started depot-display"]);
        expect(&mut c, "save", "storage_unavailable");
        expect(&mut c, "restore", if limit.is_some() { "not_saved" } else { "storage_unavailable" });
        expect(&mut c, "status", "idle");
    }
}

#[test]
fn repeated_mixed_resource_teardown_retires_timers_handlers_and_entities() {
    const CYCLES: usize = 16;
    const LATE_MS: u64 = 1_500;
    const ACTIVE_MODEL: u32 = 8_102;
    const ANCHOR_MODEL: u32 = 8_101;

    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let scratch = Scratch(fixture_dir("mixed-retirement"));
    let root = scratch.0.join("resources");
    let cycle = root.join("cycle");
    let anchor = root.join("anchor");
    std::fs::create_dir_all(&cycle).unwrap();
    std::fs::create_dir_all(&anchor).unwrap();
    std::fs::write(cycle.join("fxmanifest.lua"), concat!(
        "fx_version 'cerulean'\ngame 'gta6'\n",
        "server_scripts { 'server.lua', 'server.js' }\n",
    )).unwrap();
    std::fs::write(cycle.join("server.lua"), format!(r#"
        AddEventHandler('fixture:lifecycle-pulse', function()
            print('CYCLE_LUA_PULSE')
        end)
        RegisterCommand('fixture_cycle', function()
            CreateObject({ACTIVE_MODEL}, 2, 3, 4, true, false, false)
            SetTimeout(60, function() print('CYCLE_LUA_EARLY') end)
            SetTimeout({LATE_MS}, function() print('CYCLE_LUA_LATE') end)
            TriggerEvent('fixture:lifecycle-arm')
        end, true)
    "#)).unwrap();
    std::fs::write(cycle.join("server.js"), format!(r#"
        on('fixture:lifecycle-pulse', () => console.log('CYCLE_JS_PULSE'));
        on('fixture:lifecycle-arm', () => {{
            setTimeout(() => console.log('CYCLE_JS_EARLY'), 60);
            setTimeout(() => console.log('CYCLE_JS_LATE'), {LATE_MS});
        }});
    "#)).unwrap();
    std::fs::write(anchor.join("fxmanifest.lua"),
        "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n").unwrap();
    std::fs::write(anchor.join("server.lua"), format!(r#"
        CreateObject({ANCHOR_MODEL}, 1, 1, 1, true, false, false)
        AddEventHandler('fixture:lifecycle-pulse', function()
            print('ANCHOR_PULSE')
        end)
        RegisterCommand('fixture_probe', function()
            TriggerEvent('fixture:lifecycle-pulse')
        end, true)
    "#)).unwrap();

    let m = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), &scratch.0);
    let mut w = World::new(Config::parse("ambient = false").unwrap());
    let mut scripting = Scripting::attach(&mut w.server);
    assert_eq!(console.run(Source::Console, "ensure anchor"), ["started anchor"]);
    let observer = w.add(cfg("Observer", ""));
    assert!(run(&mut w, &mut console, &mut scripting, 10).is_empty());
    // Keep a real encoded observer connected through every cycle. This control
    // object and handler belong to a different running resource and must survive.
    let initial = view(&w.clients[observer]);
    assert_eq!(initial.len(), 1);
    let anchor_id = initial.entities().find(|entity| entity.model == ANCHOR_MODEL).unwrap().id;
    let count = |logs: &[String], marker: &str| logs.iter().filter(|line| line.ends_with(marker)).count();

    for generation in 0..=CYCLES {
        assert_eq!(console.run(Source::Console, "ensure cycle"), ["started cycle"]);
        let armed = w.now;
        let logs = cmd(&mut w, &mut console, &mut scripting, "fixture_cycle");
        assert_eq!(count(&logs, "CYCLE_LUA_EARLY"), 1, "{generation}: {logs:?}");
        assert_eq!(count(&logs, "CYCLE_JS_EARLY"), 1, "{generation}: {logs:?}");
        let live = view(&w.clients[observer]);
        assert_eq!(live.len(), 2, "{generation}");
        assert!(live.entities().any(|e| e.id == anchor_id && e.model == ANCHOR_MODEL));
        let retired = live.entities().find(|e| e.model == ACTIVE_MODEL).unwrap().id;
        assert_ne!(retired, anchor_id);
        assert_eq!(w.server.net.len(), 2, "{generation}");

        let active = cmd(&mut w, &mut console, &mut scripting, "fixture_probe");
        for marker in ["CYCLE_LUA_PULSE", "CYCLE_JS_PULSE", "ANCHOR_PULSE"] {
            assert_eq!(count(&active, marker), 1, "{generation}: {active:?}");
        }
        assert!(w.now - armed < LATE_MS * 1_000, "early checks must precede both delayed timers");
        assert!(!logs.iter().chain(&active).any(|line| line.ends_with("_LATE")));
        if generation == 0 {
            // A positive control: these same delayed timers really do fire when
            // the resource is kept alive, so their later absence isn't vacuous.
            let still_live = run(&mut w, &mut console, &mut scripting, 46);
            assert!(w.now - armed > LATE_MS * 1_000);
            assert_eq!(count(&still_live, "CYCLE_LUA_LATE"), 1, "{still_live:?}");
            assert_eq!(count(&still_live, "CYCLE_JS_LATE"), 1, "{still_live:?}");
        }
        let boundary = w.clients[observer].events.len();
        assert_eq!(console.run(Source::Console, "stop cycle"), ["stopped cycle"]);
        let retired_logs = run(&mut w, &mut console, &mut scripting, 46);
        assert!(w.now - armed > LATE_MS * 1_000, "idle window must outlast both due times");
        assert!(retired_logs.is_empty(), "{generation}: {retired_logs:?}");
        assert!(console.resources.as_ref().unwrap().runtime().stats("cycle").is_none());
        assert!(w.clients[observer].events[boundary..].contains(&LinkEvent::Event(Event::NetDelete { net: retired })));
        let idle = view(&w.clients[observer]);
        assert_eq!(idle.entities().map(|e| (e.id, e.model)).collect::<Vec<_>>(), [(anchor_id, ANCHOR_MODEL)], "{generation}");
        assert_eq!(w.server.net.len(), 1, "{generation}");

        let inactive = cmd(&mut w, &mut console, &mut scripting, "fixture_probe");
        assert_eq!(inactive.len(), 1, "{generation}: {inactive:?}");
        assert_eq!(count(&inactive, "ANCHOR_PULSE"), 1, "{generation}: {inactive:?}");
    }
}

#[test]
fn two_accepted_players_contest_one_server_owned_supply_prop() {
    const CLAIM: &str = "claim_supply";
    const CHAT: &str = "/claim_supply";
    const SCRIPT: &str = include_str!("../../../resources/supply-pickup/server.lua");

    struct Scratch(std::path::PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    let scratch = Scratch(fixture_dir("supply-claim"));
    let root = scratch.0.join("resources");
    let resource = root.join("supply-pickup");
    std::fs::create_dir_all(&resource).unwrap();
    std::fs::write(resource.join("fxmanifest.lua"),
        include_str!("../../../resources/supply-pickup/fxmanifest.lua")).unwrap();

    // Observe private round state from the same Lua chunk in this test only.
    // The deployed example does not expose a winner or add a client API.
    let audit = r#"
        RegisterCommand('fixture_supply_winner', function(source)
            if source == 0 then print('FIXTURE_WINNER', round.winner or 0) end
        end, true)
    "#;
    std::fs::write(resource.join("server.lua"), format!("{SCRIPT}\n{audit}")).unwrap();
    let m = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), &scratch.0);
    let mut w = World::new(Config::parse("ambient = false").unwrap());
    let mut scripting = Scripting::attach(&mut w.server);
    assert_eq!(console.run(Source::Console, "ensure supply-pickup"), ["started supply-pickup"]);
    assert_eq!(console.run(Source::Console, "add_ace builtin.everyone command.claim_supply allow"),
        ["Added builtin.everyone command.claim_supply allow."]);

    let a = w.add(cfg("Blue", ""));
    let b = w.add(cfg("Green", ""));
    assert!(run(&mut w, &mut console, &mut scripting, 10).is_empty());
    let (a_id, b_id) = (id_of(&w.clients[a]), id_of(&w.clients[b]));
    assert_ne!(a_id, b_id);

    let setup = cmd(&mut w, &mut console, &mut scripting, "supply_arm");
    assert!(setup.iter().any(|l| l.ends_with("Supply pickup requested; check supply_status for server acceptance")), "{setup:?}");
    let ready = cmd(&mut w, &mut console, &mut scripting, "supply_status");
    assert!(ready.iter().any(|l| l.ends_with("Supply pickup ready; tokens awarded: 0")), "{ready:?}");
    assert_eq!(w.server.net.len(), 1);
    let a_view = view(&w.clients[a]);
    let b_view = view(&w.clients[b]);
    assert_eq!((a_view.len(), b_view.len()), (1, 1));
    let prop = a_view.entities().next().unwrap().id;
    assert_eq!(b_view.entities().next().unwrap().id, prop);
    let (a_mark, b_mark) = (w.clients[a].events.len(), w.clients[b].events.len());

    // Collect two ordinary chat commands before this fixture's single dispatch
    // pass, following the production current-session guard, not fabricated events.
    for peer in [a, b] {
        w.clients[peer].link.send_event(Event::Chat { id: 0, text: CHAT.into() });
    }
    for _ in 0..12 {
        if w.server.commands.len() >= 2 { break; }
        assert!(run(&mut w, &mut console, &mut scripting, 1).is_empty());
    }
    let contenders = std::mem::take(&mut w.server.commands);
    assert_eq!(contenders.len(), 2);
    assert_ne!(contenders[0].id, contenders[1].id);
    let winner = contenders[0].id;
    let loser = contenders[1].id;
    assert!([a_id, b_id].contains(&winner) && [a_id, b_id].contains(&loser));
    for c in contenders {
        assert_eq!(c.line, CLAIM);
        assert!(w.server.chat_command_is_current(&c));
        assert!(console.run(Source::Player(c.id, &c.name), &c.line).is_empty());
    }

    let status = cmd(&mut w, &mut console, &mut scripting, "supply_status");
    assert!(status.iter().any(|l| l.ends_with("Supply pickup claimed; tokens awarded: 1")), "{status:?}");
    let audit = cmd(&mut w, &mut console, &mut scripting, "fixture_supply_winner");
    assert_eq!(audit, [format!("[supply-pickup] FIXTURE_WINNER\t{winner}")]);
    assert_eq!(w.server.net.len(), 0);
    for (peer, mark) in [(a, a_mark), (b, b_mark)] {
        assert!(w.clients[peer].events[mark..].contains(&LinkEvent::Event(Event::NetDelete { net: prop })));
        assert_eq!(view(&w.clients[peer]).len(), 0);
    }

    // A fresh normal command, not a retransmitted packet, cannot award again.
    assert!(run(&mut w, &mut console, &mut scripting, 30).is_empty());
    let retry_peer = if loser == a_id { a } else { b };
    w.clients[retry_peer].link.send_event(Event::Chat { id: 0, text: CHAT.into() });
    for _ in 0..12 {
        if !w.server.commands.is_empty() { break; }
        assert!(run(&mut w, &mut console, &mut scripting, 1).is_empty());
    }
    let second = std::mem::take(&mut w.server.commands);
    assert_eq!(second.len(), 1);
    assert_eq!((second[0].id, second[0].line.as_str()), (loser, CLAIM));
    assert!(w.server.chat_command_is_current(&second[0]));
    assert!(console.run(Source::Player(loser, &second[0].name), &second[0].line).is_empty());
    assert_eq!(cmd(&mut w, &mut console, &mut scripting, "fixture_supply_winner"),
        [format!("[supply-pickup] FIXTURE_WINNER\t{winner}")]);
    assert_eq!(cmd(&mut w, &mut console, &mut scripting, "supply_status"),
        ["[supply-pickup] Supply pickup claimed; tokens awarded: 1"]);
}

/// SixM v0.2 (protocol 11): `CreateVehicleServerSetter`'s type reaches the player that owns the vehicle, and the
/// owner's landing gear, rotors and train links come back to the script's readers.
#[test]
fn scripts_name_vehicle_classes_and_read_what_their_owners_report() {
    use revived_net::proto::{ext_bits, gear, veh_class, VehicleExt};
    const FLEET: &str = r#"
RegisterCommand('jet', function()
    local v = CreateVehicleServerSetter(GetHashKey('lazer'), 'plane', 1.0, 2.0, 300.0, 0.0)
    print('made', v)
    while not DoesEntityExist(v) do Wait(0) end
    print('jet', GetVehicleType(v), GetLandingGearState(v))
end)
RegisterCommand('vinfo', function(_, a)
    local v = tonumber(a[1])
    print('vinfo', GetVehicleType(v), GetLandingGearState(v), GetIsVehicleEngineRunning(v), GetHeliBladesSpeed(v),
        GetTrainCarriageIndex(v), GetTrainCarriageEngine(v) ~= 0, GetTrainTrackIndex(v), GetTrainDirection(v),
        GetTrainForwardCarriage(v) ~= 0, GetTrainBackwardCarriage(v) ~= 0, IsTrainCaboose(v))
end)
RegisterCommand('lights', function(_, a)
    local v = tonumber(a[1])
    local known, on, high = GetVehicleLightsState(v)
    print('lights', IsVehicleSirenOn(v), IsVehicleSirenAudioOn(v), known, on, high, GetVehicleIndicatorLights(v))
end)
RegisterCommand('back', function(_, a)
    local b = SixM.GetPlayerBackWeapons(a[1])
    print('back', #b, b[1], b[2], #SixM.GetPlayerBackWeapons(200))
end)
RegisterCommand('badtype', function()
    print('badtype', pcall(CreateVehicleServerSetter, 1, 'spaceship', 0.0, 0.0, 0.0, 0.0))
end)
"#;
    let (mut w, mut console, mut s) = setup_scripts("vehicle-classes", FLEET, None);
    let a = w.add(cfg("Pilot", ""));
    run(&mut w, &mut console, &mut s, 10);
    let log = cmd(&mut w, &mut console, &mut s, "jet");
    let h = handle(&log);
    assert!(log.contains(&"[garage] jet\tplane\t0".to_string()), "{log:?}");
    let (_, net) = s.world.entity(h.parse().unwrap()).unwrap();
    // The owning player hears the class from the server.
    let v = view(&w.clients[a]);
    let (class, ..) = v.get(net).unwrap().vehicle.expect("the class reached the owner");
    assert_eq!(class, veh_class::PLANE);
    let e = w.server.entity_in(0, net).unwrap();
    let epoch = e.epoch;
    // It takes off: gear up, engine on.
    let mut ext = VehicleExt { gear: gear::RETRACTED, ..Default::default() };
    ext.set(ext_bits::ENGINE_ON, true);
    ext.set_rotor_speed(1.0);
    w.clients[a].link.send_event(Event::NetVehicle { net, epoch, class: veh_class::PLANE, ext, engine: revived_net::proto::NetId::NONE });
    run(&mut w, &mut console, &mut s, 6);
    let log = cmd(&mut w, &mut console, &mut s, &format!("vinfo {h}"));
    assert_eq!(log, [format!("[garage] vinfo\tplane\t3\ttrue\t1.0\t-1\tfalse\t-1\tfalse\tfalse\tfalse\tfalse")]);
    // SixM v0.2 (protocol 25): its lights and a silent siren, and what a player carries on its back.
    let log = cmd(&mut w, &mut console, &mut s, &format!("lights {h}"));
    assert_eq!(log, ["[garage] lights\tfalse\tfalse\ttrue\t0\t0\t0"]);
    use revived_net::proto::light_bits as l;
    ext.lights = l::ON | l::FULLBEAM | l::LEFT | l::RIGHT | l::SIREN | l::SIREN_MUTED;
    w.clients[a].link.send_event(Event::NetVehicle { net, epoch, class: veh_class::PLANE, ext, engine: revived_net::proto::NetId::NONE });
    w.clients[a].link.send_event(Event::BackWeapons { id: 0, weapons: vec![0x11, 0x22] });
    run(&mut w, &mut console, &mut s, 6);
    let log = cmd(&mut w, &mut console, &mut s, &format!("lights {h}"));
    assert_eq!(log, ["[garage] lights\ttrue\tfalse\ttrue\t1\t1\t3"]);
    let id = w.clients[a].link.player_id().unwrap();
    let log = cmd(&mut w, &mut console, &mut s, &format!("back {id}"));
    assert_eq!(log, ["[garage] back\t2\t17\t34\t0"]);
    let log = cmd(&mut w, &mut console, &mut s, "badtype");
    assert!(log[0].starts_with("[garage] badtype\tfalse\t") && log[0].contains("unknown vehicle type"), "{log:?}");
}

/// SixM v0.2 (protocol 11): a train made by a script, linked by its owner's game, reads front to back.
#[test]
fn scripts_read_a_train_their_owner_linked() {
    use revived_net::proto::{ext_bits, veh_class, NetId, VehicleExt};
    const RAIL: &str = r#"
local cars = {}
RegisterCommand('train', function()
    for i = 1, 3 do cars[i] = CreateVehicleServerSetter(GetHashKey('freight'), 'train', i * 20.0, 0.0, 10.0, 0.0) end
    print('made', cars[1], cars[2], cars[3])
end)
RegisterCommand('tinfo', function()
    for i = 1, 3 do
        local v = cars[i]
        print('tinfo', i, GetVehicleType(v), GetTrainCarriageIndex(v), GetTrainCarriageEngine(v) == cars[1],
            GetTrainForwardCarriage(v) == (cars[i - 1] or 0), GetTrainBackwardCarriage(v) == (cars[i + 1] or 0),
            IsTrainCaboose(v), GetTrainTrackIndex(v), GetTrainCruiseSpeed(v), DoesTrainStopAtStations(v), GetTrainDirection(v))
    end
end)
"#;
    let (mut w, mut console, mut s) = setup_scripts("train", RAIL, None);
    let a = w.add(cfg("Driver", ""));
    run(&mut w, &mut console, &mut s, 10);
    let log = cmd(&mut w, &mut console, &mut s, "train");
    let made = log.iter().find(|l| l.starts_with("[garage] made")).unwrap();
    let handles: Vec<u32> = made.split('\t').skip(1).map(|h| h.parse().unwrap()).collect();
    let nets: Vec<NetId> = handles.iter().map(|h| s.world.entity(*h).unwrap().1).collect();
    for (i, net) in nets.iter().enumerate() {
        let epoch = w.server.entity_in(0, *net).unwrap().epoch;
        let mut ext = VehicleExt { track: 2, carriage: i as u8, cruise: 12.0, ..Default::default() };
        ext.set(ext_bits::TRAIN_FORWARD, true);
        let engine = if i == 0 { NetId::NONE } else { nets[0] };
        w.clients[a].link.send_event(Event::NetVehicle { net: *net, epoch, class: veh_class::TRAIN, ext, engine });
        run(&mut w, &mut console, &mut s, 3);
    }
    run(&mut w, &mut console, &mut s, 6);
    let log = cmd(&mut w, &mut console, &mut s, "tinfo");
    assert_eq!(
        log,
        [
            "[garage] tinfo\t1\ttrain\t0\ttrue\ttrue\ttrue\tfalse\t2\t12.0\tfalse\ttrue",
            "[garage] tinfo\t2\ttrain\t1\ttrue\ttrue\ttrue\tfalse\t2\t12.0\tfalse\ttrue",
            "[garage] tinfo\t3\ttrain\t2\ttrue\ttrue\ttrue\ttrue\t2\t12.0\tfalse\ttrue",
        ]
    );
}

/// SixM v0.2 (protocol 12): server scripts set a routing bucket's IPLs, entity sets and doors; its players and
/// late joiners get them, reads see them, and a JavaScript resource reaches the same natives.
#[test]
fn scripts_set_bucket_map_state_for_players_and_late_joiners() {
    use revived_net::proto::map::{door_state, map_state, MapView};
    const LUA: &str = r#"
        RegisterCommand('map', function()
            print('ipl', SetRoutingBucketIpl(0, 'Hei_Carrier', true), SetRoutingBucketIpl(3, 'hei_carrier', false))
            print('set', SetRoutingBucketInteriorEntitySet(0, 1100.0, 220.0, -50.0, 'set_office', true))
            print('door', AddRoutingBucketDoor(0, 'mrpd_front', 0x1234, 434.7, -980.6, 30.8),
                SetRoutingBucketDoorState(0, 'mrpd_front', 1), SetRoutingBucketDoorOpenRatio(0, 'mrpd_front', 0.5),
                SetRoutingBucketDoorState(0, 'no_such_door', 1))
            print('read', IsRoutingBucketIplActive(0, 'HEI_CARRIER'), IsRoutingBucketIplActive(3, 'hei_carrier'),
                IsRoutingBucketInteriorEntitySetActive(0, 1100.0, 220.0, -50.0, 'SET_OFFICE'),
                IsRoutingBucketDoorRegistered(0, 'mrpd_front'), GetRoutingBucketDoorState(0, 'mrpd_front'),
                GetRoutingBucketDoorOpenRatio(0, 'mrpd_front'), GetRoutingBucketDoorState(0, 'nope'),
                GetRoutingBucketIpls(3).hei_carrier)
            print('bad', (pcall(SetRoutingBucketIpl, 0, '', true)), (pcall(SetRoutingBucketDoorState, 0, 'mrpd_front', 9)),
                (pcall(SetRoutingBucketIpl, 0, 'x\n', true)))
        end)
        RegisterCommand('unmap', function()
            print('unmap', ClearRoutingBucketIpl(0, 'hei_carrier'), RemoveRoutingBucketDoor(0, 'mrpd_front'),
                RemoveRoutingBucketDoor(0, 'mrpd_front'), IsRoutingBucketDoorRegistered(0, 'mrpd_front'))
        end)
    "#;
    const JS: &str = r#"
        RegisterCommand('js-map', () => {
            console.log('js=' + SetRoutingBucketIpl(0, 'ch1_02_open', true) + ',' + IsRoutingBucketIplActive(0, 'ch1_02_open'));
        }, false);
    "#;
    let (mut w, mut console, mut s) = setup_scripts("map-state", LUA, Some(JS));
    let early = w.add(cfg("Early", ""));
    run(&mut w, &mut console, &mut s, 10);
    let log = cmd(&mut w, &mut console, &mut s, "map");
    assert_eq!(log, [
        "[garage] ipl\ttrue\ttrue",
        "[garage] set\ttrue",
        "[garage] door\ttrue\ttrue\ttrue\tfalse",
        "[garage] read\ttrue\tfalse\ttrue\ttrue\t1\t0.5\t-1\tfalse",
        "[garage] bad\tfalse\tfalse\tfalse",
    ], "{log:?}");
    assert_eq!(cmd(&mut w, &mut console, &mut s, "js-map"), ["[garage] js=true,true"]);
    let door = revived_server::map::Door { model: 0x1234, pos: [434.7, -980.6, 30.8], state: door_state::LOCKED, ratio: Some(0.5) };
    let hash = sixm_lua::hash_key(b"mrpd_front") as u32;
    assert_eq!(w.server.map_of(0).unwrap().doors[&hash], door);
    assert_eq!(w.server.map_of(3).unwrap().ipls["hei_carrier"], map_state::REMOVED);
    let late = w.add(cfg("Late", ""));
    run(&mut w, &mut console, &mut s, 20);
    let seen = |c: &Client| {
        let mut v = MapView::default();
        c.events.iter().for_each(|e| if let LinkEvent::Event(ev) = e { v.apply(ev); });
        v
    };
    let (a, b) = (seen(&w.clients[early]), seen(&w.clients[late]));
    assert_eq!(a, b);
    assert_eq!((a.ipls.len(), a.sets.len(), a.doors.len()), (2, 1, 1));
    assert_eq!(cmd(&mut w, &mut console, &mut s, "unmap"), ["[garage] unmap\ttrue\ttrue\tfalse\tfalse"]);
    let (a, b) = (seen(&w.clients[early]), seen(&w.clients[late]));
    assert_eq!(a, b);
    assert_eq!((a.ipls.len(), a.doors.len()), (1, 0));
}

const PICKUPS: &str = r#"
    local refuse, regen = false, nil
    AddEventHandler('sixm:pickupCollecting', function(sender, data)
        print('asking', source == sender, data.reward, data.amount)
        if refuse then CancelEvent() end
    end)
    AddEventHandler('sixm:pickupCollected', function(sender, data)
        print('collected', sender, data.pickupHash == GetHashKey('PICKUP_WEAPON_PISTOL'), data.weaponHash == GetHashKey('WEAPON_PISTOL'),
            HasPickupBeenCollected(data.pickup), DoesPickupExist(data.pickup))
    end)
    RegisterCommand('gun', function(_, args)
        refuse = args[2] == 'refuse'
        gun = CreatePickup(GetHashKey('PICKUP_WEAPON_PISTOL'), tonumber(args[1]), 0.0, 10.0, 0, 24, true, GetHashKey('prop_gun'))
        SetPickupCollectionRadius(gun, 20.0)
        SetPickupRegenerationTime(gun, 1000)
        print('gun', DoesPickupExist(gun), HasPickupBeenCollected(gun), GetPickupCoords(gun).x == tonumber(args[1]), GetPickupRoutingBucket(gun))
    end)
    RegisterCommand('move', function(_, args) print('move', SetPickupRoutingBucket(gun, tonumber(args[1]))) end)
    RegisterCommand('allow', function() refuse = false end)
    RegisterCommand('state', function() print('state', DoesPickupExist(gun), HasPickupBeenCollected(gun)) end)
    RegisterCommand('away', function() RemovePickup(gun) print('away', DoesPickupExist(gun), HasPickupBeenCollected(gun)) end)
    RegisterCommand('more', function()
        local a = CreatePickupRotate('PICKUP_HEALTH_STANDARD', 9000.0, 0.0, 0.0, 0.0, 0.0, -90.0, 512, 0, 0, false, 0)
        local b = CreateAmbientPickup('PICKUP_MONEY_CASE', 9000.0, 0.0, 0.0, 0, 5000, 0, false, true)
        print('more', SetPickupRoutingBucket(a, 4), GetPickupRoutingBucket(a), SetPickupReward(b, 'ammo', 5, 'WEAPON_SMG'),
            SetPickupReward(424242, 'custom'), GetWeaponTypeFromPickupType('PICKUP_WEAPON_SMG') == GetHashKey('WEAPON_SMG'),
            GetWeaponTypeFromPickupType(GetHashKey('PICKUP_AMMO_SMG')))
        print('bad', (pcall(SetPickupReward, b, 'money')), (pcall(SetPickupReward, b, 'weapon', 5)), (pcall(SetPickupCollectionRadius, b, 0)),
            (pcall(CreatePickup, 'X', 0 / 0, 0, 0, 0, 0, false, 0)), DoesPickupExist(0), DoesPickupExist(nil))
        CreatePickup('PICKUP_MONEY_CASE', 9000.0, 0.0, 0.0, 0, 0, false, 0)
        RemoveAllPickupsOfType('PICKUP_MONEY_CASE')
        print('typed', DoesPickupExist(a), DoesPickupExist(b))
    end)
    RegisterCommand('fill', function()
        local n = 0
        for i = 1, 600 do if CreatePickup('PICKUP_CUSTOM_SCRIPT', 9000.0 + i, 0.0, 0.0, 0, 0, false, 0) ~= 0 then n = n + 1 end end
        print('fill', n)
    end)
"#;

/// SixM v0.2 (protocol 26): a script makes a pickup, may refuse a player, hears who collected it, and reads its state;
/// the server gives the weapon.
#[test]
fn scripts_make_pickups_refuse_players_and_hear_who_collected_them() {
    const JS: &str = r#"
        RegisterCommand('js-pickup', () => {
            const p = CreatePickup('PICKUP_ARMOUR_STANDARD', 9000, 0, 0, 0, 50, false, 0);
            console.log('js=' + [DoesPickupExist(p), GetPickupCoords(p)[0], SetPickupReward(p, 'health', 10)].join());
            RemovePickup(p);
            console.log('js=' + DoesPickupExist(p));
        }, false);
        on('sixm:pickupCollected', (sender, data) => console.log('js-collected ' + data.reward + ' ' + data.amount));
    "#;
    let (mut w, mut console, mut s) = setup_scripts("pickups", PICKUPS, Some(JS));
    let a = w.add(cfg("Ann", ""));
    run(&mut w, &mut console, &mut s, 10);
    let id = id_of(&w.clients[a]);
    // Ann walks along x at 1 m/s from now's second.
    let line = format!("gun {} refuse", w.now as f64 / 1e6 + 5.0);
    let log = cmd(&mut w, &mut console, &mut s, &line);
    assert_eq!(log, ["[garage] gun\ttrue\tfalse\ttrue\t0", "[garage] asking\ttrue\tweapon\t24"], "{log:?}");
    // Refused: asked again a second later, not at every report.
    let log = run(&mut w, &mut console, &mut s, 20);
    assert_eq!(log, ["[garage] asking\ttrue\tweapon\t24"], "{log:?}");
    assert!(w.server.fighter(id).unwrap().loadout.is_none());
    console.run(Source::Console, "allow");
    let log = run(&mut w, &mut console, &mut s, 25);
    assert_eq!(
        log,
        [
            "[garage] asking\ttrue\tweapon\t24".to_string(),
            format!("[garage] collected\t{id}\ttrue\ttrue\ttrue\ttrue"),
            "[garage] js-collected weapon 24".to_string(),
        ],
        "{log:?}"
    );
    assert_eq!(cmd(&mut w, &mut console, &mut s, "state"), ["[garage] state\ttrue\ttrue"]);
    // It comes back after a second, and she walks into it again.
    let ammo = |w: &World| w.server.fighter(id).unwrap().loadout.iter().flat_map(|l| &l.weapons)
.map(|(_, ammo)| u32::from(*ammo)).collect::<Vec<_>>();
    assert_eq!(ammo(&w), [24]);
    let log = run(&mut w, &mut console, &mut s, 25);
    assert!(log.iter().any(|l| l.starts_with("[garage] collected")), "{log:?}");
    assert_eq!(ammo(&w), [48]);
    assert_eq!(cmd(&mut w, &mut console, &mut s, "away"), ["[garage] away\tfalse\tfalse"]);
    assert_eq!(w.server.all_pickups().count(), 0);
    let log = cmd(&mut w, &mut console, &mut s, "more");
    assert_eq!(
        log,
        [
            "[garage] more\ttrue\t4\ttrue\tfalse\ttrue\t0",
            "[garage] bad\tfalse\tfalse\tfalse\tfalse\tfalse\tfalse",
            "[garage] typed\ttrue\tfalse",
        ],
        "{log:?}"
    );
    let left: Vec<_> = w.server.all_pickups().map(|(b, _, p)| (b, p.spec.heading)).collect();
    assert_eq!(left, [(4, 270.0)]);
    let log = cmd(&mut w, &mut console, &mut s, "js-pickup");
    assert_eq!(log, ["[garage] js=true,9000,true", "[garage] js=false"], "{log:?}");
}

/// A stopped resource takes its pickups along, a routing bucket holds only so many, and scripts decide in buckets
/// they made themselves too.
#[test]
fn pickups_go_with_their_resource_stay_within_the_limit_and_ask_scripts_in_every_bucket() {
    let (mut w, mut console, mut s) = setup_scripts("pickup-limits", PICKUPS, None);
    let a = w.add(cfg("Ann", ""));
    run(&mut w, &mut console, &mut s, 10);
    // Bucket 7 is made now, long after the scripts were attached.
    assert!(w.server.set_player_bucket(id_of(&w.clients[a]), 7, w.now));
    let line = format!("gun {} refuse", w.now as f64 / 1e6 + 5.0);
    cmd(&mut w, &mut console, &mut s, &line);
    let log = cmd(&mut w, &mut console, &mut s, "move 7");
    assert_eq!(log, ["[garage] move\ttrue", "[garage] asking\ttrue\tweapon\t24"], "{log:?}");
    let log = cmd(&mut w, &mut console, &mut s, "fill");
    assert!(log.iter().any(|l| l == "[garage] fill\t512"), "{log:?}");
    assert!(log.iter().any(|l| l.contains("the routing bucket holds 512 pickups already")), "{log:?}");
    assert_eq!(w.server.all_pickups().count(), 513);
    console.run(Source::Console, "stop garage");
    run(&mut w, &mut console, &mut s, 5);
    assert_eq!(w.server.all_pickups().count(), 0);
}

/// `resources/pickup-example` runs as shipped: five pickups, and a money case only its script rewards, once a player.
#[test]
fn the_pickup_example_places_pickups_and_keeps_a_second_money_case_from_the_same_player() {
    let (mut w, mut console, mut s) = setup_scripts("pickup-example", include_str!("../../../resources/pickup-example/server.lua"), None);
    let a = w.add(cfg("Ann", ""));
    run(&mut w, &mut console, &mut s, 10);
    // The money case is the last of the row, 6 m along x: where she is in a second.
    let line = format!("pickups {} 0 10", w.now as f64 / 1e6 - 5.0);
    let log = cmd(&mut w, &mut console, &mut s, &line);
    assert!(log.contains(&"[garage] 5 pickups placed".to_owned()), "{log:?}");
    let log = [log, run(&mut w, &mut console, &mut s, 40)].concat();
    assert_eq!(log.iter().filter(|l| *l == "[garage] Ann collected custom 0").count(), 1, "{log:?}");
    assert_eq!(w.server.all_pickups().filter(|(_, _, p)| p.taken_us.is_some()).count(), 1);
    assert!(w.server.fighter(id_of(&w.clients[a])).unwrap().alive());
    assert_eq!(cmd(&mut w, &mut console, &mut s, "pickups"), ["[garage] pickups removed"]);
    assert_eq!(w.server.all_pickups().count(), 0);
}

/// What a script takes away while a player's claim waits isn't given too, and an ambient pickup is gone by the time
/// its handlers run.
#[test]
fn a_pickup_taken_away_while_scripts_are_asked_is_not_given() {
    const LUA: &str = r#"
        AddEventHandler('sixm:pickupCollecting', function(_, data)
            if data.reward == 'weapon' then RemovePickup(data.pickup) end
        end)
        AddEventHandler('sixm:pickupCollected', function(_, data) print('collected', data.reward, DoesPickupExist(data.pickup)) end)
        RegisterCommand('two', function(_, args)
            for _, name in ipairs({ 'PICKUP_WEAPON_PISTOL', 'PICKUP_MONEY_CASE' }) do
                SetPickupCollectionRadius(CreateAmbientPickup(name, tonumber(args[1]), 0.0, 10.0, 0, 0, 0, true, false), 20.0)
            end
        end)
    "#;
    let (mut w, mut console, mut s) = setup_scripts("pickup-withdrawn", LUA, None);
    let a = w.add(cfg("Ann", ""));
    run(&mut w, &mut console, &mut s, 10);
    let line = format!("two {}", w.now as f64 / 1e6);
    let log = [cmd(&mut w, &mut console, &mut s, &line), run(&mut w, &mut console, &mut s, 30)].concat();
    assert_eq!(log, ["[garage] collected\tcustom\tfalse"], "{log:?}");
    assert!(w.server.fighter(id_of(&w.clients[a])).unwrap().loadout.is_none());
    assert_eq!(w.server.all_pickups().count(), 0);
}

/// SixM v0.4 (protocol 31): what a Lua or JavaScript resource has a player's game do arrives there, in order, and reads
/// back at once; what makes no sense is said in the log. What the game does with it: orders.rs.
#[test]
fn scripts_order_players_games_in_lua_and_javascript() {
    use revived_net::proto::{order::refuse, PlayerOrder as O};
    const LUA: &str = r#"
        RegisterCommand('jail', function(_, a)
            local ped = GetPlayerPed(a[1])
            SetEntityCoords(ped, 1500.0, 2.0, 30.0, false, false, false, false)
            SetEntityHeading(ped, -90)
            FreezeEntityPosition(ped, true)
            SetPlayerControl(a[1], false, 0)
            SetPlayerModel(a[1], 'cop')
            local c = GetEntityCoords(ped)
            print('jailed', c.x, GetEntityHeading(ped), IsEntityPositionFrozen(ped), GetEntityModel(ped) == GetHashKey('cop'))
        end)
        RegisterCommand('seat', function(_, a)
            local ped, veh = GetPlayerPed(a[1]), tonumber(a[2])
            TaskWarpPedIntoVehicle(ped, veh, tonumber(a[3]))
            print('sits', GetVehiclePedIsIn(ped, false), GetVehiclePedIsIn(ped, true))
        end)
        RegisterCommand('wrong', function(_, a)
            local ped, veh = GetPlayerPed(a[1]), tonumber(a[2])
            SetPedIntoVehicle(ped, 999, -1)
            SetPedIntoVehicle(ped, veh, -2)
            TaskWarpPedIntoVehicle(veh, veh, -1)
            FreezeEntityPosition(veh, true)
            print(pcall(SetEntityVelocity, ped, 900.0, 0.0, 0.0))
            print(pcall(SetEntityCoords, ped, 1e9, 0.0, 0.0))
            print(pcall(SetEntityVelocity, ped, 0 / 0, 0.0, 0.0))
            SetPlayerModel(77, 'cop')
            print(IsEntityPositionFrozen(veh), GetVehiclePedIsIn(veh, false), GetVehiclePedIsIn(0))
        end)
    "#;
    const JS: &str = r#"
        RegisterCommand('js', (_, a) => {
            const ped = GetPlayerPed(a[0]);
            FreezeEntityPosition(ped, false);
            SetEntityVelocity(ped, 0, 0, 12.5);
            TaskLeaveVehicle(ped, 0, 16);
            SetPlayerControl(a[0], true, 0);
            console.log(`js ${IsEntityPositionFrozen(ped)} ${GetVehiclePedIsIn(ped, false)}`);
        });
    "#;
    let (mut w, mut console, mut s) = setup_scripts("orders", LUA, Some(JS));
    let a = w.add(cfg("Ann", ""));
    let b = w.add(cfg("Ben", ""));
    run(&mut w, &mut console, &mut s, 10);
    let id = id_of(&w.clients[a]);
    let got = |w: &World, ci: usize| -> Vec<(u16, O)> {
        w.clients[ci].events.iter().filter_map(|e| if let LinkEvent::Event(Event::PlayerOrder { rev, order }) = e { Some((*rev, *order)) } else { None }).collect()
    };
    let log = cmd(&mut w, &mut console, &mut s, &format!("jail {id}"));
    assert_eq!(log, ["[garage] jailed\t1500.0\t270.0\ttrue\ttrue"]);
    let cop = sixm_lua::hash_key(b"cop") as u32;
    assert_eq!(
        got(&w, a),
        [(1, O::Coords { pos: [1500.0, 2.0, 30.0] }), (2, O::Heading { degrees: 270.0 }), (3, O::Freeze { on: true }), (4, O::Control { on: false, flags: 0 }), (5, O::Model { model: cop })]
    );
    w.clients[a].link.orders_done(5);
    let log = cmd(&mut w, &mut console, &mut s, &format!("js {id}"));
    assert_eq!(log, ["[garage] js false 0"]);
    assert_eq!(got(&w, a)[5..], [(6, O::Freeze { on: false }), (7, O::Velocity { vel: [0.0, 0.0, 12.5] }), (8, O::Leave { flags: 16 }), (9, O::Control { on: true, flags: 0 })]);

    let h = handle(&cmd(&mut w, &mut console, &mut s, "spawn adder 5 0"));
    let (_, net) = s.world.entity(h.parse().unwrap()).unwrap();
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("seat {id} {h} -1")), ["[garage] sits\t0\t0"]);
    assert_eq!(got(&w, a)[9..], [(10, O::Warp { net, seat: -1 })]);
    // Its game can't: the script's own resource is named in the server's log.
    w.clients[a].link.send_event(Event::PlayerOrderRefused { rev: 10, why: refuse::OFF, text: "not in\nthis game".into() });
    w.clients[a].link.orders_done(10);
    let line = |l: &revived_server::LogLine| if let revived_server::LogLine::Order { text } = l { Some(text.clone()) } else { None };
    let mut said = None;
    for _ in 0..20 {
        w.run(1);
        said = said.or(w.server.log.iter().find_map(line));
    }
    assert_eq!(said.as_deref(), Some(format!("[garage] TaskWarpPedIntoVehicle for player #{id} (Ann) did nothing: not in this game").as_str()));

    // A vehicle of another routing bucket.
    let log = [cmd(&mut w, &mut console, &mut s, &format!("ebucket {h} 3")), cmd(&mut w, &mut console, &mut s, &format!("seat {id} {h} 0"))].concat();
    assert!(log.iter().any(|l| l.contains("the vehicle is in another routing bucket")), "{log:?}");
    let log = cmd(&mut w, &mut console, &mut s, &format!("wrong {id} {h}"));
    assert_eq!(log.len(), 8, "{log:#?}");
    for (l, want) in log.iter().zip(["isn't one a server script made", "the seat must be", "isn't a player's", "players' peds only", "at most 500 m/s", "within 1000 km", "finite number", "false\t0\t0"]) {
        assert!(l.contains(want), "{l} / {want}");
    }
    assert_eq!(got(&w, a).len(), 10);
    assert!(got(&w, b).is_empty(), "nobody else hears of any of it");
}

#[test]
fn scripts_hear_when_a_player_or_an_entity_changes_bucket() {
    let (mut w, mut console, mut s) = setup_scripts("bucket-events", r#"
AddEventHandler('onPlayerBucketChange', function(player, bucket, old) print('player', type(player), player, source, bucket, old, GetPlayerRoutingBucket(player)) end)
AddEventHandler('onEntityBucketChange', function(entity, bucket, old) print('entity', entity, bucket, old, GetEntityRoutingBucket(entity)) end)
RegisterCommand('car', function() print('made', CreateVehicle(1, 1.0, 2.0, 3.0, 0.0)) end)
"#, None);
    let a = w.add(cfg("Ari", ""));
    run(&mut w, &mut console, &mut s, 10);
    let id = w.clients[a].link.player_id().unwrap();
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("pbucket {id} 4")), [format!("[garage] player\tstring\t{id}\t{id}\t4\t0\t4")]);
    assert!(cmd(&mut w, &mut console, &mut s, &format!("pbucket {id} 4")).is_empty(), "nothing changed");
    let h = handle(&cmd(&mut w, &mut console, &mut s, "car"));
    assert_eq!(cmd(&mut w, &mut console, &mut s, &format!("ebucket {h} 2")), [format!("[garage] entity\t{h}\t2\t0\t2")]);
    assert!(cmd(&mut w, &mut console, &mut s, &format!("ebucket {h} 2")).is_empty(), "nothing changed");
}

/// SixM v0.2 (protocol 38): a script's changes to a car are there at once for it and reach its owner; what the owner
/// says is there for the script; and a table of a car's properties makes another car like it.
#[test]
fn scripts_change_read_and_copy_cars() {
    use revived_net::proto::car::{Change, Dents, Plate};
    const GARAGE: &str = r#"
RegisterCommand('make', function()
    local v = CreateVehicle(GetHashKey('coquette'), 1.0, 2.0, 30.0, 0.0, true, true)
    SetVehicleNumberPlateText(v, 'fresh')
    print('made', v, GetVehicleNumberPlateText(v), GetVehicleBodyHealth(v), GetVehicleFuelLevel(v))
end)
RegisterCommand('hit', function(_, a)
    local v = tonumber(a[1])
    SetVehicleDoorsLocked(v, 2) SetVehicleDoorBroken(v, 1, true) SetVehicleBodyHealth(v, 250.0)
    print('hit', GetVehicleDoorLockStatus(v), IsVehicleDoorDamaged(v, 1), GetVehicleBodyHealth(v), pcall(SetVehicleDoorsLocked, v, 1000))
end)
RegisterCommand('look', function(_, a)
    local v = tonumber(a[1])
    print('look', GetVehicleBodyHealth(v), IsVehicleTyreBurst(v, 2), GetVehicleFuelLevel(v), GetVehicleNumberPlateText(v), #(SixM.GetVehicleParts(v) or {}), GetVehicleDoorLockStatus(v))
end)
RegisterCommand('copy', function(_, a)
    local text = json.encode(SixM.GetVehicleProperties(tonumber(a[1])))
    local v = CreateVehicle(GetHashKey('coquette'), 9.0, 2.0, 30.0, 0.0, true, true)
    SixM.SetVehicleProperties(v, json.decode(text))
    print('made', v, json.encode(SixM.GetVehicleProperties(v)) == text)
    print('none', SixM.GetVehicleProperties(12345), GetVehicleBodyHealth(GetPlayerPed(1)))
end)
"#;
    let (mut w, mut console, mut s) = setup_scripts("garage", GARAGE, None);
    let a = w.add(cfg("Driver", ""));
    run(&mut w, &mut console, &mut s, 10);
    let log = cmd(&mut w, &mut console, &mut s, "make");
    let h = handle(&log);
    assert!(log.iter().any(|l| l.ends_with("FRESH   \t1000.0\t0.0")), "{log:?}");
    let net = s.world.entity(h.parse().unwrap()).unwrap().1;
    run(&mut w, &mut console, &mut s, 10);
    let mark = w.clients[a].events.len();
    let log = cmd(&mut w, &mut console, &mut s, &format!("hit {h}"));
    assert!(log.iter().any(|l| l.contains("hit\t2\ttrue\t250.0\tfalse")), "{log:?}");
    run(&mut w, &mut console, &mut s, 10);
    let told: Vec<Change> = w.clients[a].events[mark..].iter().filter_map(|e| match e {
        LinkEvent::Event(Event::CarSet { change, .. }) => Some(*change),
        _ => None,
    }).collect();
    assert_eq!(told, [Change::Lock(2), Change::DoorBroken(1), Change::Body(250)]);
    // The owner's game goes on from there.
    let e = view(&w.clients[a]).get(net).unwrap().clone();
    assert_eq!(e.sheet.plate, Some(Plate::new("FRESH")));
    let mut now = e.sheet.clone();
    let c = now.condition.as_mut().unwrap();
    (c.tyres, c.body, c.fuel, c.capacity) = (4, 100, 500, 600);
    now.parts = Some(vec![5, 9]);
    now.dents = Some(Dents { groups: vec![1], points: vec![[0.5, 0.0, 0.0]; 400] }.pack().unwrap().into());
    let car = revived_net::proto::car::CarRef::Net { net, epoch: e.epoch };
    now.events(car, e.rev).into_iter().for_each(|ev| w.clients[a].link.send_event(ev));
    run(&mut w, &mut console, &mut s, 20);
    let log = cmd(&mut w, &mut console, &mut s, &format!("look {h}"));
    assert!(log.iter().any(|l| l.ends_with("look\t100.0\ttrue\t30.0\tFRESH   \t2\t2")), "{log:?}");
    let log = cmd(&mut w, &mut console, &mut s, &format!("copy {h}"));
    assert!(log.iter().any(|l| l.ends_with("\ttrue")) && log.iter().any(|l| l.ends_with("none\tnil\t0.0")), "{log:?}");
    let twin = s.world.entity(handle(&log).parse().unwrap()).unwrap().1;
    run(&mut w, &mut console, &mut s, 30);
    assert_eq!(view(&w.clients[a]).get(twin).unwrap().sheet, now);
}
