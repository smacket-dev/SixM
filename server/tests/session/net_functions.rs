//! SixM v0.4 (protocol 33): functions in the arguments of network events, callable on the other side, between the
//! server's scripts and the client runtime over the encoded wire at 20% loss with reordering. Answers, errors, reloads,
//! leaving, limits and forged calls. Bot-free, one machine: not verified play.

use super::client_scripts::{mock, run, setup_with, Setup};
use super::*;
use revived_net::proto::netevent::{pack, split, Arg, FUNC_CALL_EVENT, FUNC_DROP_EVENT, FUNC_REPLY_EVENT, FUNC_RESET_EVENT};
use revived_server::console::Source;
use sixm_lua::{Limits, ScriptValue};
use sixm_lua_client::ClientScripts;

#[path = "../../../crates/sixm-lua/tests/dotnet/build.rs"]
mod build;

type Players = Vec<(usize, usize, ClientScripts)>;

fn start(names: &[&str], server: (&str, &str), client: (&str, &str)) -> (Setup, Players) {
    let manifest = format!("fx_version 'cerulean'\ngame 'gta6'\nserver_script '{}'\nclient_script '{}'\n", server.0, client.0);
    let mut st = setup_with(&[("fxmanifest.lua", manifest.as_str()), server, client]);
    let mut players = Vec::new();
    for n in names {
        let ci = st.w.add(cfg(n, ""));
        players.push((ci, 0, ClientScripts::new(Limits::default(), Box::new(mock()), None)));
    }
    st.w.loss = 0.2;
    st.w.reorder = true;
    (st, players)
}

/// Runs for `steps` server ticks. Returns what the server's and each player's scripts printed.
fn play(st: &mut Setup, players: &mut Players, steps: usize) -> (Vec<String>, Vec<Vec<String>>) {
    let clean = |l: Vec<String>| l.into_iter().filter(|l| l != "started demo").map(|l| l.replace("[demo] ", "").replace('\t', " ")).collect::<Vec<_>>();
    let (s, c) = run(st, players, steps);
    (clean(s), c.into_iter().map(clean).collect())
}

fn fire(st: &mut Setup, event: &str, args: &[i64]) {
    st.console.resources.as_mut().unwrap().runtime_mut().trigger_event(event, args.iter().map(|a| ScriptValue::Int(*a)).collect());
}

fn counts(st: &Setup) -> (usize, usize, usize) {
    st.console.resources.as_ref().unwrap().runtime().net_counts()
}

/// What both sides hold once their garbage is collected and the news has crossed.
fn settle(st: &mut Setup, players: &mut Players) {
    fire(st, "gc", &[]);
    for p in players.iter_mut() {
        p.2.run_command("gc");
    }
    play(st, players, 120);
}

/// Makes enough garbage that Lua collects it all.
const LUA_GC: &str = "local function gc() for _ = 1, 40 do local t = {} for i = 1, 20000 do t[i] = {} end end end\n";

const LUA_SERVER: &str = r#"
AddEventHandler('gc', gc)
RegisterNetEvent('shop:price', function(item, cb)
    local who = source
    Wait(100)
    cb(item, 25, function(count)
        print('bought', count, 'by', source == who)
        Wait(50)
        return count * 25, 'second'
    end)
end)
AddEventHandler('ask', function(id)
    TriggerClientEvent('where', id, { reply = function(x) print('at', x, 'from', source) end })
end)
"#;

const LUA_CLIENT: &str = r#"
RegisterCommand('gc', gc)
RegisterCommand('price', function()
    local mine = 'local'
    TriggerServerEvent('shop:price', 'water', function(item, price, buy)
        print(item, price, type(buy), mine, source)
        CreateThread(function()
            local cost, more = Citizen.Await(buy(3))
            print('cost', cost, more)
        end)
    end)
end)
RegisterNetEvent('where', function(q) q.reply(GetEntityCoords(PlayerPedId()).x) end)
"#;

const JS_SERVER: &str = r#"
onNet('shop:price', async (item, cb) => {
    const who = source;
    await Wait(100);
    cb(item, 25, async (count) => {
        console.log('bought', count, 'by', source === who);
        await Wait(50);
        return count * 25;
    });
});
on('ask', (id) => { emitNet('where', id, { reply: (x) => { console.log('at', x, 'from', source); } }); });
"#;

const JS_CLIENT: &str = r#"
RegisterCommand('price', () => {
    const mine = 'local';
    emitNet('shop:price', 'water', async (item, price, buy) => {
        console.log(item, price, typeof buy, mine, source);
        console.log('cost', await buy(3), null);
    });
});
RegisterCommand('gc', () => {});
onNet('where', (q) => { q.reply(GetEntityCoords(PlayerPedId())[0]); });
"#;

fn exchange(server: (&str, &str), client: (&str, &str)) {
    let (mut st, mut p) = start(&["Ari", "Bea"], server, client);
    play(&mut st, &mut p, 80);
    let id = id_of(&st.w.clients[p[1].0]);
    assert!(p[1].2.run_command("price"));
    fire(&mut st, "ask", &[id.into()]);
    let (s, c) = play(&mut st, &mut p, 160);
    let mut s: Vec<String> = s.into_iter().map(|l| l.to_lowercase()).collect();
    s.sort();
    assert_eq!(s, [format!("at 100{} from {id}", if server.0.ends_with(".lua") && client.0.ends_with(".lua") { ".0" } else { "" }), "bought 3 by true".into()], "{c:?}");
    assert_eq!(c[0], Vec::<String>::new());
    let empty = if client.0.ends_with(".js") { "null" } else { "nil" };
    assert_eq!(c[1], ["water 25 function local 65535".to_string(), format!("cost 75 {empty}")]);
    assert_eq!(counts(&st).2, 0);
    assert_eq!(p[1].2.function_counts().2, 0);
}

#[test]
fn functions_are_called_and_answered_across_the_network() {
    exchange(("server.lua", &format!("{LUA_GC}{LUA_SERVER}")), ("client.lua", &format!("{LUA_GC}{LUA_CLIENT}")));
    exchange(("server.js", JS_SERVER), ("client.js", JS_CLIENT));
    exchange(("server.lua", &format!("{LUA_GC}{LUA_SERVER}")), ("client.js", JS_CLIENT));
    exchange(("server.js", JS_SERVER), ("client.lua", &format!("{LUA_GC}{LUA_CLIENT}")));
}

#[test]
fn both_sides_let_functions_go_once_nobody_holds_them() {
    let (mut st, mut p) = start(&["Ari"], ("server.lua", &format!("{LUA_GC}{LUA_SERVER}")), ("client.lua", &format!("{LUA_GC}{LUA_CLIENT}")));
    play(&mut st, &mut p, 80);
    for _ in 0..5 {
        assert!(p[0].2.run_command("price"));
        play(&mut st, &mut p, 120);
    }
    let (given, held, _) = counts(&st);
    assert!(given >= 1 && held >= 1, "{given} {held}: nothing was collected yet");
    settle(&mut st, &mut p);
    settle(&mut st, &mut p);
    assert_eq!((counts(&st), p[0].2.function_counts()), ((0, 0, 0), (0, 0, 0)));
}

#[test]
fn failures_reach_the_caller_without_the_servers_details() {
    let (mut st, mut p) = start(
        &["Ari"],
        ("server.lua", r#"
        RegisterNetEvent('give', function(cb) cb({
            fails = function() error('secret path') end,
            late = function() Wait(100) error('late secret') end,
            huge = function() return ('x'):rep(20000) end,
            thread = function() return coroutine.create(print) end,
            endless = function() while true do end end,
        }) end)
        AddEventHandler('ask', function(id) TriggerClientEvent('do', id, function(f)
            local ok, why = pcall(Citizen.Await, f())
            print(ok, why)
        end) end)
        "#),
        ("client.lua", r#"
        RegisterCommand('go', function() TriggerServerEvent('give', function(f)
            CreateThread(function()
                for _, n in ipairs({ 'fails', 'late', 'huge', 'thread', 'endless' }) do print(n, pcall(Citizen.Await, f[n]())) end
                print(pcall(f.fails, coroutine.create(print)))
                print(pcall(f.fails, f.late))
                print(pcall(f.fails, ('x'):rep(20000)))
            end)
        end) end)
        RegisterNetEvent('do', function(cb) cb(function() error('client side') end) end)
        "#),
    );
    play(&mut st, &mut p, 80);
    p[0].2.run_command("go");
    let (s, c) = play(&mut st, &mut p, 400);
    let c = &c[0];
    for (i, n) in ["fails", "late", "huge", "thread"].iter().enumerate() {
        assert_eq!(c[i], format!("{n} false the function failed on the server"));
    }
    // The thread is over; its answer comes when Lua finds that out.
    assert!(!c.iter().any(|l| l.contains("secret")), "{c:?}");
    for part in ["secret path", "late secret", "its results", "result: a thread", "time budget"] {
        assert!(s.iter().any(|l| l.contains(part)), "{part}: {s:?}");
    }
    let id = id_of(&st.w.clients[p[0].0]);
    fire(&mut st, "ask", &[id.into()]);
    let (s, c) = play(&mut st, &mut p, 80);
    assert!(s.iter().any(|l| l.starts_with("false") && l.contains("client side")), "{s:?}");
    assert!(c[0].iter().any(|l| l.contains("client side")), "{c:?}");
}

#[test]
fn a_function_cant_be_passed_on_or_sent_too_large() {
    let (mut st, mut p) = start(
        &["Ari"],
        ("server.lua", r#"
        RegisterNetEvent('take', function(cb)
            print(pcall(TriggerClientEvent, 'x', source, cb))
            print(pcall(TriggerClientEvent, 'x', source, function() return cb() end))
            print(pcall(cb, cb))
            print(pcall(cb, ('x'):rep(20000)))
            local many = {}
            for i = 1, 257 do many[i] = function() return i end end
            print(pcall(TriggerClientEvent, 'x', source, many))
            print(pcall(function() Player(source).state.f = cb end))
        end)
        "#),
        ("client.lua", "RegisterCommand('go', function() TriggerServerEvent('take', print) end)"),
    );
    play(&mut st, &mut p, 80);
    p[0].2.run_command("go");
    let (s, _) = play(&mut st, &mut p, 60);
    let expect = ["came over the network", "true", "came over the network", "more than 16384 bytes", "at most 256", "can't hold functions"];
    assert_eq!(s.len(), expect.len(), "{s:?}");
    for (l, part) in s.iter().zip(expect) {
        assert!(l.contains(part) && l.starts_with("false") == (part != "true"), "{l}");
    }
}

#[test]
fn stopping_restarting_and_leaving_end_functions() {
    let server = r#"
        RegisterNetEvent('keep', function(cb) kept = cb print('kept') end)
        RegisterNetEvent('get', function(cb) cb(function() return 'server ' .. 1 end) end)
        AddEventHandler('call', function()
            CreateThread(function() print('call', pcall(Citizen.Await, kept())) end)
        end)
        AddEventHandler('hang', function()
            CreateThread(function() print('hang', pcall(Citizen.Await, kept('hang'))) end)
        end)
    "#;
    let client = r#"
        RegisterCommand('keep', function() TriggerServerEvent('keep', function(how)
            if how == 'hang' then Wait(3600000) end
            return 'client'
        end) end)
        RegisterCommand('get', function() TriggerServerEvent('get', function(f) fn = f print('got') end) end)
        RegisterCommand('call', function() CreateThread(function() print('call', pcall(Citizen.Await, fn())) end) end)
    "#;
    let (mut st, mut p) = start(&["Ari"], ("server.lua", server), ("client.lua", client));
    play(&mut st, &mut p, 80);
    p[0].2.run_command("keep");
    p[0].2.run_command("get");
    play(&mut st, &mut p, 60);
    fire(&mut st, "call", &[]);
    p[0].2.run_command("call");
    let (s, c) = play(&mut st, &mut p, 60);
    assert_eq!((s, c[0].clone()), (vec!["call true client".to_string()], vec!["call true server 1".to_string()]));

    // The client's game restarts: its old functions are gone, and calls waiting for it fail.
    fire(&mut st, "hang", &[]);
    play(&mut st, &mut p, 20);
    assert_eq!(counts(&st).2, 1);
    st.w.clients[p[0].0].link = ClientLink::new(cfg("Ari", ""));
    let (s, _) = play(&mut st, &mut p, 100);
    assert!(s.len() == 1 && s[0].starts_with("hang false player") && s[0].ends_with("has left"), "{s:?}");
    fire(&mut st, "call", &[]);
    let (s, _) = play(&mut st, &mut p, 20);
    assert!(s.len() == 1 && s[0].ends_with("has left"), "{s:?}");
    assert_eq!((counts(&st), p[0].2.function_counts()), ((0, 0, 0), (0, 0, 0)));

    // The server's resource restarts while another resource on the client still holds its function.
    p[0].2.run_command("keep");
    p[0].2.run_command("get");
    play(&mut st, &mut p, 60);
    assert!(counts(&st).0 == 1 && counts(&st).1 >= 1);
    assert_eq!(st.console.run(Source::Console, "restart demo"), ["stopped demo", "started demo"]);
    assert_eq!(counts(&st).0, 0);
    // Asked before the client hears of the restart: an honest answer, and no evidence of cheating.
    p[0].2.run_command("call");
    play(&mut st, &mut p, 60);
    assert!(st.w.server.take_cheats().is_empty());

    // Leaving.
    p[0].2.run_command("keep");
    play(&mut st, &mut p, 40);
    fire(&mut st, "hang", &[]);
    play(&mut st, &mut p, 10);
    assert_eq!(counts(&st).2, 1);
    let (id, now) = (id_of(&st.w.clients[p[0].0]), st.w.now);
    st.w.server.drop_player(id, "bye", "test", now);
    let (s, _) = play(&mut st, &mut p, 40);
    assert!(s.iter().any(|l| l == &format!("hang false player {id} has left")), "{s:?}");
    assert_eq!(counts(&st).0, 0);
}

#[test]
fn forged_calls_and_answers_are_refused_and_reported() {
    let (mut st, mut p) = start(
        &["Ari", "Mallory"],
        ("server.lua", r#"
        AddEventHandler('give', function(id) TriggerClientEvent('take', id, function(x) print('called with', x) return 1 end) end)
        AddEventHandler('ask', function(id) TriggerClientEvent('answer', id, print) end)
        RegisterNetEvent('fn', function(f) CreateThread(function() print('answer', Citizen.Await(f())) end) end)
        "#),
        ("client.lua", r#"
        RegisterNetEvent('take', function(f) fn = f end)
        RegisterCommand('fn', function() TriggerServerEvent('fn', function() Wait(1000) return 'honest' end) end)
        "#),
    );
    play(&mut st, &mut p, 80);
    let (ari, mallory) = (id_of(&st.w.clients[p[0].0]), id_of(&st.w.clients[p[1].0]));
    let link = p[1].0;
    fire(&mut st, "give", &[ari.into()]);
    play(&mut st, &mut p, 40);
    assert_eq!(counts(&st).0, 1);
    assert!(st.w.server.take_cheats().is_empty());
    let send = |st: &mut Setup, p: &mut Players, name: &str, args: &[Arg]| {
        for e in split(name, &pack(args)).unwrap() {
            st.w.clients[link].link.send_event(e);
        }
        let (s, _) = play(st, p, 40);
        assert!(!s.iter().any(|l| l.starts_with("called") || l.starts_with("answer")), "{s:?}");
        st.w.server.take_cheats()
    };
    // Ari's function, whatever its number is: none of them answers Mallory. Those that exist are evidence.
    let mut found = 0;
    for token in 1..60 {
        let cheats = send(&mut st, &mut p, FUNC_CALL_EVENT, &[Arg::Int(token), Arg::Int(1), Arg::Array(vec![Arg::Int(666)])]);
        assert!(cheats.iter().all(|c| c.id == mallory && c.detail.contains("never sent")), "{cheats:?}");
        found += cheats.len();
    }
    assert!(found >= 1);
    // One nobody has yet, nonsense, and the server's own mark.
    for (name, args) in [
        (FUNC_CALL_EVENT, vec![Arg::Int(1 << 40), Arg::Int(1), Arg::Array(vec![])]),
        (FUNC_CALL_EVENT, vec![Arg::Int(-1), Arg::Int(1), Arg::Array(vec![])]),
        (FUNC_CALL_EVENT, vec![Arg::Int(1)]),
        (FUNC_REPLY_EVENT, vec![Arg::Int(1 << 40), Arg::Bool(true), Arg::Array(vec![])]),
        (FUNC_REPLY_EVENT, vec![Arg::Int(1), Arg::Bool(true), Arg::Int(2)]),
        (FUNC_DROP_EVENT, vec![Arg::Int(1)]),
        (FUNC_RESET_EVENT, vec![]),
    ] {
        // One report a second for each player.
        play(&mut st, &mut p, 60);
        assert_eq!(send(&mut st, &mut p, name, &args).len(), 1, "{name} {args:?}");
    }
    // Mallory drops what it doesn't have: Ari keeps the function.
    let all: Vec<Arg> = (1..200).flat_map(|t| [Arg::Int(t), Arg::Int(9)]).collect();
    send(&mut st, &mut p, FUNC_DROP_EVENT, &all);
    assert_eq!(counts(&st).0, 1);
    // Mallory answers a call made to Ari.
    p[0].2.run_command("fn");
    play(&mut st, &mut p, 15);
    assert_eq!(counts(&st).2, 1);
    let (mut evidence, mut printed) = (0, Vec::new());
    for call in 1..200 {
        for e in split(FUNC_REPLY_EVENT, &pack(&[Arg::Int(call), Arg::Bool(true), Arg::Array(vec![Arg::Str(b"forged".to_vec())])])).unwrap() {
            st.w.clients[link].link.send_event(e);
        }
        if call % 10 == 0 {
            printed.extend(play(&mut st, &mut p, 1).0);
            evidence += st.w.server.take_cheats().iter().filter(|c| c.id == mallory).count();
        }
    }
    assert!(evidence >= 1);
    printed.extend(play(&mut st, &mut p, 200).0);
    let answers: Vec<_> = printed.iter().filter(|l| l.starts_with("answer ") && !l.starts_with("answer to")).collect();
    assert_eq!(answers, ["answer honest"], "{printed:?}");
}

#[test]
fn a_flood_of_functions_is_held_to_its_limit() {
    let (mut st, mut p) = start(
        &["Ari"],
        ("server.lua", "kept = {}\nRegisterNetEvent('keep', function(fs) kept[#kept + 1] = fs end)\nAddEventHandler('drop', function() kept = {} end)"),
        ("client.lua", r#"
        RegisterCommand('flood', function() for _ = 1, 5 do
            local fs = {}
            for i = 1, 250 do fs[i] = function() return i end end
            TriggerServerEvent('keep', fs)
        end end)
        "#),
    );
    play(&mut st, &mut p, 80);
    p[0].2.run_command("flood");
    let (s, _) = play(&mut st, &mut p, 100);
    assert_eq!(counts(&st).1, 1000);
    assert!(s.iter().any(|l| l.contains("already hold 1024 functions")), "{s:?}");
    // The client was told that the last event's went unheld.
    assert_eq!(p[0].2.function_counts().0, 1000);
    // Once let go, there is room again.
    fire(&mut st, "drop", &[]);
    p[0].2.run_command("flood");
    play(&mut st, &mut p, 160);
    assert_eq!(counts(&st).1, 1000);
}

#[test]
fn csharp_functions_cross_the_network() {
    let Some((_, out)) = build::build(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".."), "server/tests/session/net_functions/Shop", "sixm-dotnet-net-functions") else { return };
    let dll = std::fs::read(out.join("Shop.net.dll")).unwrap();
    let lua = format!("{LUA_GC}{LUA_CLIENT}RegisterNetEvent('hold', function(take) take(function() error('no') end) end)");
    let js = format!("{JS_CLIENT}onNet('hold', (take) => {{ take(async () => {{ throw new Error('no'); }}); }});");
    for client in [("client.lua", lua), ("client.js", js)] {
        let manifest = format!("fx_version 'cerulean'\ngame 'gta6'\nserver_script 'Shop.net.dll'\nclient_script '{}'\n", client.0);
        let mut st = setup_with(&[("fxmanifest.lua", manifest.as_bytes()), ("Shop.net.dll", &dll), (client.0, client.1.as_bytes())]);
        let a = st.w.add(cfg("Ari", ""));
        let mut p: Players = vec![(a, 0, ClientScripts::new(Limits::default(), Box::new(mock()), None))];
        st.w.loss = 0.2;
        st.w.reorder = true;
        play(&mut st, &mut p, 80);
        let id = id_of(&st.w.clients[a]);
        p[0].2.run_command("price");
        fire(&mut st, "ask", &[id.into()]);
        let (mut s, c) = play(&mut st, &mut p, 200);
        s.sort();
        assert_eq!(s, [format!("at 100 from {id}"), "bought 3 by True".into(), "callback gave True".into()], "{c:?}");
        let empty = if client.0.ends_with(".js") { "null" } else { "nil" };
        assert_eq!(c[0], ["water 25 function local 65535".to_string(), format!("cost 75 {empty}")]);
        // A failure on the client reaches the C# that awaits it.
        fire(&mut st, "fail", &[id.into()]);
        let (s, _) = play(&mut st, &mut p, 60);
        assert!(s.len() == 1 && s[0].starts_with("failed: ") && s[0].contains("no"), "{s:?}");
    }
}

#[test]
fn a_manifests_client_exports_reach_players() {
    let manifest = "fx_version 'cerulean'\ngame 'gta6'\nclient_scripts { '@lib/shared.lua', 'a.lua', 'b.js' }\nexports { 'speed', 'horn' }\nserver_export 'secret'\n";
    let mut st = setup_with(&[
        ("fxmanifest.lua", manifest),
        ("../lib/fxmanifest.lua", "fx_version 'cerulean'\ngame 'gta6'\n"),
        ("../lib/shared.lua", "Factor = 2"),
        ("a.lua", "function speed(n) return n * Factor end\nfunction secret() end\nRegisterCommand('try', function()\n\
            print(exports.demo:speed(4), exports.demo:horn('beep'), (pcall(function() exports.demo:secret() end)))\nend)"),
        ("b.js", "function horn(s) { return s + '!'; }"),
    ]);
    st.w.loss = 0.2;
    st.w.reorder = true;
    let ci = st.w.add(cfg("Ari", ""));
    let mut p = vec![(ci, 0, ClientScripts::new(Limits::default(), Box::new(mock()), None))];
    play(&mut st, &mut p, 80);
    p[0].2.run_command("try");
    assert_eq!(play(&mut st, &mut p, 2).1[0], ["8 beep! false"]);
}
