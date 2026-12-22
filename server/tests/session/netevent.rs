//! SixM v0.4 (protocol 5): script network events between bots and server Lua over the encoded wire, with loss
//! and reordering, oversized and hostile payloads, unregistered events, rate limits and routing buckets.

use super::*;
use revived_net::netevent::{ClientEvents, Delivery};
use revived_net::proto::netevent::{pack, split, Arg, ChunkHead, SendError, EVENT_CHUNK, MAX_EVENT_PAYLOAD};
use revived_net::proto::{Message, PROTO};
use revived_server::config::perms::{Perms, RolesConfig};
use revived_server::console::{Console, Source};
use revived_server::netevent::{EventTarget, EVENT_BURST};
use revived_server::scripting::Scripting;
use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::Manager;

const SCRIPT: &str = r#"
RegisterNetEvent('echo', function(n, blob)
    TriggerClientEvent('echoed', source, n, #blob, blob)
end)
RegisterNetEvent('hello', function()
    print('hello from', source)
    TriggerClientEvent('welcome', source, source)
    TriggerClientEvent('everyone', -1, source)
end)
AddEventHandler('notnet', function() print('local only ran') end)
"#;

fn setup(c: Config) -> (World, Console<LuaRuntime>, Scripting) {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!("sixm-netevent-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    let res = dir.join("resources/net");
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(res.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n").unwrap();
    std::fs::write(res.join("server.lua"), SCRIPT).unwrap();
    let root = dir.join("resources");
    let m = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), dir);
    assert_eq!(console.run(Source::Console, "ensure net"), ["started net"]);
    let mut w = World::new(c);
    let s = Scripting::attach(&mut w.server);
    (w, console, s)
}

/// Steps the world and the scripts; returns the server log lines.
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

/// What client `ci`'s scripts got, through a dispatcher that registered `names`.
fn delivered(c: &Client, names: &[&str]) -> (Vec<Delivery>, ClientEvents) {
    let mut d = ClientEvents::default();
    for n in names {
        d.register(n);
    }
    let got = c.events.iter().filter_map(|e| d.on_link_event(e)).collect();
    (got, d)
}

fn blob(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i * 7 + n) as u8).collect()
}

#[test]
fn events_cross_both_ways_in_order_under_loss_and_reordering() {
    let (mut w, mut console, mut s) = setup(Config::default());
    let a = w.add(cfg("Ari", ""));
    run(&mut w, &mut console, &mut s, 10);
    w.loss = 0.2;
    w.reorder = true;
    // Sizes from empty to the largest payload, so single- and many-chunk events interleave.
    let sizes = [0usize, 10, EVENT_CHUNK, EVENT_CHUNK + 1, 3000, MAX_EVENT_PAYLOAD - 40, 1, 9000];
    for (n, size) in sizes.iter().enumerate() {
        w.clients[a].link.trigger_server_event("echo", &[Arg::Int(n as i64), Arg::Str(blob(*size))]).unwrap();
    }
    run(&mut w, &mut console, &mut s, 400);
    let (got, d) = delivered(&w.clients[a], &["echoed"]);
    assert_eq!(got.len(), sizes.len(), "every event once, despite 20% loss each way");
    for (n, (g, size)) in got.iter().zip(sizes).enumerate() {
        assert_eq!(g.name, "echoed");
        assert_eq!(g.args, [Arg::Int(n as i64), Arg::Int(size as i64), Arg::Str(blob(size))], "in order, intact");
    }
    assert_eq!((d.stats.unregistered, d.stats.malformed, d.broken_chunks()), (0, 0, 0));
    let st = w.server.script_event_stats();
    assert_eq!((st.received, st.sent, st.broken, st.rate_dropped), (sizes.len() as u64, sizes.len() as u64, 0, 0));
}

#[test]
fn oversized_hostile_and_unregistered_events_are_refused() {
    let (mut w, mut console, mut s) = setup(Config::default());
    let a = w.add(cfg("Ari", ""));
    run(&mut w, &mut console, &mut s, 10);
    let id = id_of(&w.clients[a]);

    // The client refuses an oversized payload itself; so does the server's own API.
    let big = [Arg::Str(vec![0; MAX_EVENT_PAYLOAD])];
    assert!(matches!(w.clients[a].link.trigger_server_event("echo", &big), Err(SendError::TooLarge(_))));
    assert!(matches!(w.server.trigger_client_event(EventTarget::All, "x", &pack(&big)), Err(SendError::TooLarge(_))));
    assert_eq!(w.server.trigger_client_event(EventTarget::Player(99), "x", &[]), Err(SendError::NoTarget));

    // A hostile client: chunks past their total, a chunk with no event open, then a payload that isn't
    // MessagePack. None reaches a script; a good event after them still does.
    let link = &mut w.clients[a].link;
    link.send_event(Event::ScriptEvent { head: ChunkHead::First { name: "echo".into(), total: 4 }, data: vec![1, 2] });
    link.send_event(Event::ScriptEvent { head: ChunkHead::More, data: vec![3, 4, 5] });
    link.send_event(Event::ScriptEvent { head: ChunkHead::More, data: vec![6] });
    for c in split("echo", &[0xc1, 0x00]).unwrap() {
        link.send_event(c);
    }
    // Registered by nobody (and a local-only event: AddEventHandler without RegisterNetEvent).
    link.trigger_server_event("nobody:listens", &[]).unwrap();
    link.trigger_server_event("notnet", &[]).unwrap();
    link.trigger_server_event("hello", &[]).unwrap();
    let log = run(&mut w, &mut console, &mut s, 20);
    assert_eq!(
        log,
        [
            format!("network event echo from player {id} was dropped: unsupported MessagePack type"),
            format!("network event nobody:listens from player {id} was dropped: no resource called RegisterNetEvent for it"),
            format!("network event notnet from player {id} was dropped: no resource called RegisterNetEvent for it"),
            format!("[net] hello from\t{id}"),
        ]
    );
    assert_eq!((s.unregistered_events, s.malformed_events), (2, 1));
    assert_eq!(w.server.script_event_stats().broken, 2);

    // On the client, an event no script registered is dropped too.
    let (got, d) = delivered(&w.clients[a], &["welcome"]);
    assert_eq!(got, [Delivery { name: "welcome".into(), args: vec![Arg::Int(id as i64)] }]);
    assert_eq!(d.stats.unregistered, 1, "`everyone` was not registered here");

}

#[test]
fn a_flooding_client_is_held_to_its_budget() {
    let (mut w, mut console, mut s) = setup(Config::default());
    let a = w.add(cfg("Ari", ""));
    run(&mut w, &mut console, &mut s, 10);
    // 200 small events at once: the burst gets through, the rest is dropped and counted.
    for n in 0..200 {
        w.clients[a].link.trigger_server_event("echo", &[Arg::Int(n), Arg::Str(vec![])]).unwrap();
    }
    // The client's own backlog limit stops a sender long before the server's memory is at stake.
    let refused = (0..400).filter(|_| w.clients[a].link.trigger_server_event("echo", &[]).is_err()).count();
    assert!(refused > 0);
    run(&mut w, &mut console, &mut s, 60);
    let st = w.server.script_event_stats();
    assert!(st.received >= EVENT_BURST as u64 && st.received < 200, "{st:?}");
    assert!(st.rate_dropped > 0);
    // Payload bytes count too: a few of the largest events exceed the byte budget.
    let before = w.server.script_event_stats();
    for _ in 0..4 {
        w.clients[a].link.trigger_server_event("echo", &[Arg::Int(0), Arg::Str(vec![1; MAX_EVENT_PAYLOAD - 20])]).unwrap();
    }
    run(&mut w, &mut console, &mut s, 400);
    let after = w.server.script_event_stats();
    assert!(after.rate_dropped > before.rate_dropped, "{after:?}");
    assert_eq!(after.broken, 0, "the rest of a refused event is skipped, not counted as broken");
}

#[test]
fn events_respect_routing_buckets() {
    let (mut w, mut console, mut s) = setup(Config::parse("bucket.1 = \"Ari,Bea\"\nbucket.2 = \"Cam\"").unwrap());
    let ari = w.add(cfg("Ari", ""));
    let bea = w.add(cfg("Bea", ""));
    let cam = w.add(cfg("Cam", ""));
    let eli = w.add(cfg("Eli", ""));
    run(&mut w, &mut console, &mut s, 12);
    let names = ["welcome", "everyone", "bucket", "direct"];
    // One player's event: the reply goes to that player only, wherever it is; -1 reaches every bucket.
    w.clients[cam].link.trigger_server_event("hello", &[]).unwrap();
    run(&mut w, &mut console, &mut s, 10);
    let cam_id = id_of(&w.clients[cam]) as i64;
    for ci in [ari, bea, cam, eli] {
        let (got, _) = delivered(&w.clients[ci], &names);
        let mut want = vec![];
        if ci == cam {
            want.push(Delivery { name: "welcome".into(), args: vec![Arg::Int(cam_id)] });
        }
        want.push(Delivery { name: "everyone".into(), args: vec![Arg::Int(cam_id)] });
        assert_eq!(got, want, "client {ci}");
    }
    // The server API can address one bucket, or one player in another bucket.
    assert_eq!(w.server.trigger_client_event(EventTarget::Bucket(1), "bucket", &pack(&[Arg::Int(1)])), Ok(2));
    assert_eq!(w.server.trigger_client_event(EventTarget::Bucket(0), "bucket", &pack(&[Arg::Int(0)])), Ok(1));
    assert_eq!(w.server.trigger_client_event(EventTarget::Bucket(9), "bucket", &[0x90]), Ok(0));
    assert_eq!(w.server.trigger_client_event(EventTarget::Player(id_of(&w.clients[bea])), "direct", &[0x90]), Ok(1));
    run(&mut w, &mut console, &mut s, 10);
    let only = |ci: usize, name: &str| delivered(&w.clients[ci], &names).0.into_iter().filter(|d| d.name == name).map(|d| d.args).collect::<Vec<_>>();
    assert_eq!(only(ari, "bucket"), [vec![Arg::Int(1)]]);
    assert_eq!(only(bea, "bucket"), [vec![Arg::Int(1)]]);
    assert_eq!(only(cam, "bucket"), Vec::<Vec<Arg>>::new());
    assert_eq!(only(eli, "bucket"), [vec![Arg::Int(0)]]);
    assert_eq!([ari, bea, cam, eli].map(|ci| only(ci, "direct").len()), [0, 1, 0, 0]);
    // Events from players in different buckets carry their own `source` and bucket.
    w.clients[ari].link.trigger_server_event("unheard", &[]).unwrap();
    w.clients[eli].link.trigger_server_event("unheard", &[]).unwrap();
    w.run(5);
    let mut seen: Vec<(u8, u8)> = w.server.take_script_events().into_iter().map(|e| (e.source, e.bucket)).collect();
    seen.sort();
    let mut want = vec![(id_of(&w.clients[ari]), 1), (id_of(&w.clients[eli]), 0)];
    want.sort();
    assert_eq!(seen, want);
}

#[test]
fn a_restarted_session_drops_a_half_sent_event() {
    let (mut w, mut console, mut s) = setup(Config::default());
    let a = w.add(cfg("Ari", ""));
    run(&mut w, &mut console, &mut s, 10);
    // Half an event, then the game restarts (same identity, new link) and sends a whole one.
    let mut chunks = split("echo", &pack(&[Arg::Int(1), Arg::Str(blob(2000))])).unwrap();
    chunks.truncate(2);
    for c in chunks {
        w.clients[a].link.send_event(c);
    }
    run(&mut w, &mut console, &mut s, 5);
    w.clients[a].link = ClientLink::new(cfg("Ari", ""));
    w.clients[a].events.clear();
    run(&mut w, &mut console, &mut s, 10);
    w.clients[a].link.trigger_server_event("echo", &[Arg::Int(2), Arg::Str(blob(5))]).unwrap();
    run(&mut w, &mut console, &mut s, 10);
    let (got, _) = delivered(&w.clients[a], &["echoed"]);
    assert_eq!(got, [Delivery { name: "echoed".into(), args: vec![Arg::Int(2), Arg::Int(5), Arg::Str(blob(5))] }]);
    assert_eq!(w.server.script_event_stats().broken, 0);
}

/// Protocol 5 and later refuse a protocol-4 build (no script events) by name; see also
/// `statebag::older_protocol_builds_are_refused_cleanly` for every older protocol.
#[test]
fn a_protocol_4_build_is_refused() {
    let mut w = World::new(Config::default());
    let hello = Packet {
        header: Default::default(),
        events: vec![],
        msg: Message::Hello { name: "old".into(), password_hash: [0; 32], version: [0, 0, 91], exe_sha256: [7; 32] },
    };
    let mut bytes = hello.encode().unwrap();
    bytes[4..6].copy_from_slice(&4u16.to_le_bytes());
    assert!(Packet::decode(&bytes).is_err());
    let m = Packet::decode_mismatched(&bytes).unwrap();
    let Message::Hello { version, .. } = m.msg else { unreachable!() };
    let answer = w.server.refuse_mismatched(addr(61), m.proto, version).unwrap();
    let Message::Refuse { reason, text } = Packet::decode_mismatched(&answer).unwrap().msg else { panic!() };
    assert_eq!(reason, RefuseReason::WrongVersion);
    assert!(text.contains(&format!("protocol {PROTO}")) && text.contains("protocol 4"), "{text}");
    assert!(PROTO >= 5);
}

#[test]
fn bucket_events_from_lua_and_javascript_use_dispatch_membership() {
    static SEQ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = loop {
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("sixm-bucket-event-{}-{seq}", std::process::id()));
        match std::fs::create_dir(&dir) {
            Ok(()) => break dir,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("could not create bucket event fixture: {e}"),
        }
    };
    let root = dir.join("resources");
    let res = root.join("broadcast");
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(res.join("fxmanifest.lua"),
        "fx_version 'cerulean'\ngame 'gta6'\nserver_scripts { 'server.lua', 'server.js' }\n").unwrap();
    std::fs::write(res.join("server.lua"), r#"
        AddEventHandler('local_lua_send', function(id)
            SixM.TriggerBucketClientEvent(1, 'lua_bucket', 12)
            SixM.TriggerBucketClientEvent(9, 'empty_bucket', 90)
            TriggerClientEvent('existing_all', -1, 30)
            TriggerClientEvent('existing_player', id, 40)
        end)
    "#).unwrap();
    std::fs::write(res.join("server.js"), r#"
        on('local_js_send', () => SixM.TriggerBucketClientEvent(1, 'js_bucket', 23));
    "#).unwrap();

    let m = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), dir.clone());
    assert_eq!(console.run(Source::Console, "ensure broadcast"), ["started broadcast"]);
    let mut w = World::new(Config::parse("bucket.1 = \"Ari,Bea\"").unwrap());
    let mut s = Scripting::attach(&mut w.server);
    let a = w.add(cfg("Ari", ""));
    let b = w.add(cfg("Bea", ""));
    let c = w.add(cfg("Cam", ""));
    assert!(run(&mut w, &mut console, &mut s, 12).is_empty());
    let (b_id, c_id) = (id_of(&w.clients[b]), id_of(&w.clients[c]));
    let rt = console.resources.as_mut().unwrap().runtime_mut();
    rt.trigger_event("local_lua_send", vec![sixm_lua::ScriptValue::Int(i64::from(c_id))]);
    assert!(rt.engine().net_events().is_empty());
    assert!(run(&mut w, &mut console, &mut s, 10).is_empty());

    console.resources.as_mut().unwrap().runtime_mut().trigger_event("local_js_send", vec![]);
    // The request was made before moving, but recipients are chosen at host dispatch.
    assert!(w.server.set_player_bucket(b_id, 0, w.now));
    assert!(w.server.set_player_bucket(c_id, 1, w.now));
    assert!(run(&mut w, &mut console, &mut s, 10).is_empty());

    let names = ["lua_bucket", "js_bucket", "empty_bucket", "existing_all", "existing_player"];
    let got = |ci| delivered(&w.clients[ci], &names).0.into_iter()
        .map(|d| (d.name, d.args)).collect::<Vec<_>>();
    let msg = |name: &str, i| (name.to_owned(), vec![Arg::Int(i)]);
    assert_eq!(got(a), [msg("lua_bucket", 12), msg("existing_all", 30), msg("js_bucket", 23)]);
    assert_eq!(got(b), [msg("lua_bucket", 12), msg("existing_all", 30)]);
    assert_eq!(got(c), [msg("existing_all", 30), msg("existing_player", 40), msg("js_bucket", 23)]);
    drop(console);
    std::fs::remove_dir_all(dir).unwrap();
}
