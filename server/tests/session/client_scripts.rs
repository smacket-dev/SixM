//! SixM v0.4 (protocol 6): a resource's client and shared scripts go from the server's resources folder to a
//! player over the encoded wire (with loss and reordering), run in the client runtime against a mock game, and
//! talk to the server's scripts through network events and state bags. Restarts, stops, rejoins and the
//! digest cache are covered. Bot-free, one machine: not verified play.

use super::*;
use revived_net::proto::resource::DATA_CHUNK;
use revived_server::config::perms::{Perms, RolesConfig};
use revived_server::console::{Console, Source};
use revived_server::scripting::Scripting;
use sixm_lua::{Limits, LuaRuntime};
use sixm_lua_client::{ClientScripts, MockHost};
use sixm_resources::Manager;

const MANIFEST: &str = "fx_version 'cerulean'\ngame 'gta6'\nshared_script 'shared.lua'\nclient_script 'client.lua'\nserver_script 'server.lua'\n";

const SHARED: &str = "Greeting = 'hello from ' .. GetCurrentResourceName()\n";

const SERVER: &str = r#"
RegisterNetEvent('demo:ready', function(where)
    print(('player %d is at %.0f'):format(source, where.x))
    Player(source).state.seen = true
    TriggerClientEvent('demo:welcome', source, Greeting, GlobalState.motd)
end)
GlobalState.motd = 'be nice'
"#;

const CLIENT: &str = r#"
print(Greeting, 'on the client')
RegisterNetEvent('demo:welcome', function(text, motd)
    print('welcome:', text, motd, 'source', source)
    LocalPlayer.state:set('ready', true, true)
    SixM.ChatLine(motd)
    SetEntityCoords(PlayerPedId(), 10.0, 20.0, 30.0)
end)
AddStateBagChangeHandler('seen', nil, function(bag, key, value)
    print('state', bag, key, value)
end)
RegisterCommand('where', function(src)
    local p = GetEntityCoords(PlayerPedId())
    print(('where: %s %.0f %.0f %.0f by %d'):format(GetPlayerName(PlayerId()) ~= nil, p.x, p.y, p.z, src))
end, false)
AddEventHandler('onClientResourceStop', function(name) print('stopping', name) end)
CreateThread(function()
    while PlayerPedId() == 0 do Wait(0) end
    local x, y, z = table.unpack(GetEntityCoords(PlayerPedId()))
    TriggerServerEvent('demo:ready', vector3(x, y, z))
end)
"#;

pub(super) struct Setup {
    pub(super) w: World,
    pub(super) console: Console<LuaRuntime>,
    s: Scripting,
    res: std::path::PathBuf,
    /// Where the players stand.
    pub(super) at: PlayerState,
}

fn setup() -> Setup {
    setup_with(&[("fxmanifest.lua", MANIFEST), ("shared.lua", SHARED), ("server.lua", SERVER), ("client.lua", CLIENT)])
}

pub(super) fn setup_with<T: AsRef<[u8]>>(files: &[(&str, T)]) -> Setup {
    setup_as(files, Config::default())
}

pub(super) fn setup_as<T: AsRef<[u8]>>(files: &[(&str, T)], config: Config) -> Setup {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!("sixm-clientscripts-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    let res = dir.join("resources/demo");
    std::fs::create_dir_all(&res).unwrap();
    for (f, t) in files {
        let to = res.join(f);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, t).unwrap();
    }
    // A server-only resource is never sent.
    let only = dir.join("resources/serveronly");
    std::fs::create_dir_all(&only).unwrap();
    std::fs::write(only.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 's.lua'\n").unwrap();
    std::fs::write(only.join("s.lua"), "").unwrap();
    let root = dir.join("resources");
    // .NET compiles each C# method on its first call, which can outlast the default budget on a busy test machine.
    let limits = if files.iter().any(|(f, _)| f.ends_with(".net.dll")) {
        Limits { call: std::time::Duration::from_secs(2), ..Limits::default() }
    } else {
        Limits::default()
    };
    let m = Manager::new(&root, LuaRuntime::new(&root, limits));
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), dir);
    assert_eq!(console.run(Source::Console, "ensure demo"), ["started demo"]);
    assert_eq!(console.run(Source::Console, "ensure serveronly"), ["started serveronly"]);
    let mut w = World::new(config);
    let s = Scripting::attach(&mut w.server);
    Setup { w, console, s, res, at: here() }
}

impl Setup {
    /// The server's scripts, after a step of the world.
    pub(super) fn pump(&mut self) -> Vec<String> {
        for l in std::mem::take(&mut self.w.server.log) {
            self.s.player_event(&mut self.console, &l);
        }
        self.s.pump(&mut self.console, &mut self.w.server, Some(self.w.now / 1000))
    }
}

fn here() -> PlayerState {
    PlayerState { pos: [100.0, 200.0, 5.0], health: 200, ..Default::default() }
}

/// Steps the world, the server's scripts and each player's client scripts. Returns (server log, client logs).
pub(super) fn run(st: &mut Setup, clients: &mut [(usize, usize, ClientScripts)], steps: usize) -> (Vec<String>, Vec<Vec<String>>) {
    let mut server_log = Vec::new();
    let mut client_logs = vec![Vec::new(); clients.len()];
    for _ in 0..steps {
        let at = st.at;
        st.w.step(|_, _| Some(at));
        for l in std::mem::take(&mut st.w.server.log) {
            st.s.player_event(&mut st.console, &l);
        }
        server_log.extend(st.s.pump(&mut st.console, &mut st.w.server, Some(st.w.now / 1000)));
        for (i, (ci, seen, scripts)) in clients.iter_mut().enumerate() {
            let evs: Vec<LinkEvent> = st.w.clients[*ci].events[*seen..].to_vec();
            *seen = st.w.clients[*ci].events.len();
            for e in &evs {
                scripts.on_link_event(e);
            }
            scripts.set_latent_room(st.w.clients[*ci].link.bulk_room(st.w.now));
            for e in scripts.tick(st.w.now / 1000) {
                st.w.clients[*ci].link.send_event(e);
            }
            client_logs[i].extend(scripts.take_log());
        }
    }
    (server_log, client_logs)
}

pub(super) fn mock() -> MockHost {
    MockHost { player: Some(here()), ..Default::default() }
}

#[test]
fn client_scripts_download_run_and_talk_to_the_server() {
    let mut st = setup();
    let a = st.w.add(cfg("Ari", ""));
    let mut clients = vec![(a, 0, ClientScripts::new(Limits::default(), Box::new(mock()), None))];
    st.w.loss = 0.2;
    st.w.reorder = true;
    let (slog, clog) = run(&mut st, &mut clients, 200);
    let id = id_of(&st.w.clients[a]);
    let c = &mut clients[0].2;
    assert_eq!(c.resources(), ["demo"], "{clog:?}");
    assert_eq!(
        clog[0],
        [
            "started demo".to_string(),
            "[demo] hello from demo\ton the client".into(),
            // The server set `seen` before sending the event, so its change arrives first.
            format!("[demo] state\tplayer:{id}\tseen\ttrue"),
            "[demo] welcome:\thello from demo\tbe nice\tsource\t65535".into(),
        ]
    );
    assert_eq!(slog, [format!("[demo] player {id} is at 100")]);
    // The client's state bag write reached the server; `where` below shows the teleport happened.
    let ready = st.w.server.state(0, revived_net::proto::BagId::Player(id), "ready").map(|e| e.value.clone());
    assert_eq!(ready, Some(revived_net::proto::Value::Bool(true)));
    // A client command runs locally; an unknown one goes on to the server.
    assert!(c.run_command("/where"));
    assert!(!c.run_command("/nosuch"));
    assert_eq!(c.take_log(), [format!("[demo] where: true 10 20 30 by {id}")]);
    let ds = st.w.server.delivery_stats();
    assert_eq!(ds.blobs, 3, "the list, shared.lua and client.lua (never server.lua), once each despite loss");
    assert_eq!(ds.refused_wants, 0);
    assert_eq!(st.w.server.client_resources().names(), ["demo"], "server-only resources aren't sent");
}

#[test]
fn restarts_stops_rejoins_and_the_cache() {
    let mut st = setup();
    let cache = std::env::temp_dir().join(format!("sixm-clientscripts-cache-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&cache);
    let a = st.w.add(cfg("Ari", ""));
    let mut clients = vec![(a, 0, ClientScripts::new(Limits::default(), Box::new(mock()), Some(cache.clone())))];
    run(&mut st, &mut clients, 60);
    assert_eq!(clients[0].2.resources(), ["demo"]);

    // A restart with a changed client file: the old copy stops and only the changed file downloads.
    std::fs::write(st.res.join("client.lua"), "print('second copy', Greeting)").unwrap();
    let before = st.w.server.delivery_stats().blobs;
    assert_eq!(st.console.run(Source::Console, "restart demo"), ["stopped demo", "started demo"]);
    let (_, clog) = run(&mut st, &mut clients, 60);
    assert_eq!(clog[0], ["[demo] stopping\tdemo", "stopped demo", "started demo", "[demo] second copy\thello from demo"]);
    assert_eq!(st.w.server.delivery_stats().blobs - before, 2, "the new list and the changed file");

    // A stop reaches the client.
    assert_eq!(st.console.run(Source::Console, "stop demo"), ["stopped demo"]);
    let (_, clog) = run(&mut st, &mut clients, 20);
    assert_eq!(clog[0], ["stopped demo"]);
    assert!(clients[0].2.resources().is_empty());
    assert!(st.w.server.client_resources().names().is_empty());

    // A new game (new client runtime, same cache folder) joining downloads nothing it already has.
    assert_eq!(st.console.run(Source::Console, "start demo"), ["started demo"]);
    let b = st.w.add(cfg("Bea", ""));
    clients.push((b, 0, ClientScripts::new(Limits::default(), Box::new(mock()), Some(cache.clone()))));
    let before = st.w.server.delivery_stats().blobs;
    run(&mut st, &mut clients, 60);
    assert_eq!(clients[1].2.resources(), ["demo"]);
    assert_eq!(clients[0].2.resources(), ["demo"]);
    assert_eq!(st.w.server.delivery_stats().blobs, before, "both players found every file in the cache folder");
    assert!(clients[1].2.download_stats().from_cache >= 2);
    let _ = std::fs::remove_dir_all(&cache);
}

#[test]
fn bad_wants_are_refused_and_big_files_arrive_whole() {
    let mut st = setup();
    // A 300 KiB client file (many chunks), delivered while chat still gets through.
    let big: String = (0..300 * 1024 / 16).map(|i| format!("-- {i:012}\n")).collect();
    std::fs::write(st.res.join("client.lua"), format!("{big}print('big ok', #Greeting)")).unwrap();
    assert_eq!(st.console.run(Source::Console, "restart demo"), ["stopped demo", "started demo"]);
    let a = st.w.add(cfg("Ari", ""));
    let mut clients = vec![(a, 0, ClientScripts::new(Limits::default(), Box::new(mock()), None))];
    // A want for a digest the server doesn't offer is refused.
    run(&mut st, &mut clients, 3);
    st.w.clients[a].link.send_event(Event::ResourceWant { digests: vec![[9; 32]] });
    let mut steps = 0;
    while clients[0].2.resources().is_empty() && steps < 2000 {
        run(&mut st, &mut clients, 10);
        steps += 10;
    }
    assert_eq!(clients[0].2.resources(), ["demo"]);
    assert!(big.len() / DATA_CHUNK > 250);
    assert_eq!(st.w.server.delivery_stats().refused_wants, 1);
}

/// Protocol 6 refuses a protocol-5 build (it can't download or run client scripts) by name, so a player
/// never joins without the server's client scripts.
#[test]
fn a_protocol_5_build_is_refused() {
    use revived_net::proto::{Message, RefuseReason, PROTO};
    let mut w = World::new(Config::default());
    let hello = Packet {
        header: Default::default(),
        events: vec![],
        msg: Message::Hello { name: "old".into(), password_hash: [0; 32], version: [0, 0, 91], exe_sha256: [7; 32] },
    };
    let mut bytes = hello.encode().unwrap();
    bytes[4..6].copy_from_slice(&5u16.to_le_bytes());
    assert!(Packet::decode(&bytes).is_err());
    let m = Packet::decode_mismatched(&bytes).unwrap();
    let Message::Hello { version, .. } = m.msg else { unreachable!() };
    let answer = w.server.refuse_mismatched(addr(62), m.proto, version).unwrap();
    let Message::Refuse { reason, text } = Packet::decode_mismatched(&answer).unwrap().msg else { panic!() };
    assert_eq!(reason, RefuseReason::WrongVersion);
    assert!(text.contains(&format!("protocol {PROTO}")) && text.contains("protocol 5"), "{text}");
    assert!(PROTO >= 6, "client scripts arrived in protocol 6");
}

const JS_MANIFEST: &str = "fx_version 'cerulean'\ngame 'gta6'\nshared_script 'shared.js'\nclient_script 'client.js'\nserver_script 'server.js'\n";

const JS_SHARED: &str = "globalThis.Greeting = `hello from ${GetCurrentResourceName()}`;\n";

const JS_SERVER: &str = r#"
onNet('demo:ready', (where) => {
    console.log(`player ${source} is at ${Math.round(where[0])}`);
    Player(source).state.seen = true;
    emitNet('demo:welcome', source, Greeting, GlobalState.motd);
});
GlobalState.motd = 'be nice';
"#;

const JS_CLIENT: &str = r#"
console.log(Greeting, 'on the client');
onNet('demo:welcome', (text, motd) => {
    console.log('welcome:', text, motd, 'source', source);
    LocalPlayer.state.set('ready', true, true);
    SixM.ChatLine(motd);
});
const t = setTick(async () => {
    if (PlayerPedId() === 0) return;
    clearTick(t);
    await Wait(10);
    emitNet('demo:ready', GetEntityCoords(PlayerPedId()));
});
"#;

#[test]
fn javascript_client_and_server_scripts_talk_over_the_wire() {
    let mut st = setup_with(&[("fxmanifest.lua", JS_MANIFEST), ("shared.js", JS_SHARED), ("server.js", JS_SERVER), ("client.js", JS_CLIENT)]);
    let a = st.w.add(cfg("Ari", ""));
    let mut clients = vec![(a, 0, ClientScripts::new(Limits::default(), Box::new(mock()), None))];
    st.w.loss = 0.2;
    st.w.reorder = true;
    let (slog, clog) = run(&mut st, &mut clients, 200);
    let id = id_of(&st.w.clients[a]);
    assert_eq!(clients[0].2.resources(), ["demo"], "{clog:?}");
    assert_eq!(
        clog[0],
        [
            "started demo".to_string(),
            "[demo] hello from demo on the client".into(),
            "[demo] welcome: hello from demo be nice source 65535".into(),
        ]
    );
    assert_eq!(slog, [format!("[demo] player {id} is at 100")]);
    let ready = st.w.server.state(0, revived_net::proto::BagId::Player(id), "ready").map(|e| e.value.clone());
    assert_eq!(ready, Some(revived_net::proto::Value::Bool(true)));
}
