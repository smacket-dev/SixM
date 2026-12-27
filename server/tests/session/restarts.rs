//! One resource restarted 500 times beside a connected player, in Lua and JavaScript on both sides, with everything
//! open that a resource can have: nothing of the old copies stays, on the server or in the game. In between, copies
//! that can't start. Bot-free, one machine: not verified play. The database's part is in
//! `crates/sixm-lua/tests/database.rs`.

use super::client_scripts::{mock, run, setup_with, Setup};
use super::*;
use revived_server::console::Source;
use sixm_lua_client::{sixm_nui, ClientScripts};
use sixm_resources::Event as ResEvent;

const RESTARTS: usize = 500;

const MANIFEST: &str = "fx_version 'cerulean'\ngame 'gta6'\nui_page 'ui/index.html'\nfile 'ui/index.html'
shared_script 'shared.lua'\nclient_scripts { 'client.lua', 'client.js' }\nserver_scripts { 'server.lua', 'server.js' }\n";

const SHARED: &str = "kept = {} for i = 1, 2000 do kept[i] = ('%d of a table'):format(i) end";

const SERVER: &str = r#"
AddEventHandler('soak:event', function() end)
RegisterNetEvent('soak:hello', function(name, answer)
    held = answer -- a function of the player's game
    answer('hi')
end)
exports('soak', function() return 1 end)
RegisterCommand('soak_lua', function() end, true)
AddStateBagChangeHandler('soak', nil, function() end)
AddConvarChangeListener('soak*', function() end)
CreateThread(function() while true do Wait(0) end end)
CreateThread(function() Wait(3600000) end)
SetTimeout(3600000, function() end)
car = CreateVehicle(1234, 10.0, 20.0, 5.0, 0.0, true, false)
Entity(car).state:set('soak', { a = 1 }, true)
CreatePickup(1, 15.0, 20.0, 5.0, 0, 5, false, 4321)
SetHttpHandler(function(_, res) res.send('soak') end)
SetResourceKvp('soak', tostring(GetGameTimer()))
handle = StartFindKvp('so')
PerformHttpRequest('http://127.0.0.1:9/', function() end)
TriggerLatentClientEvent('soak:big', -1, 1000, ('x'):rep(20000))
TriggerClientEvent('soak:call', -1, function() end)
Player(1).state:set('soak', true, true)
"#;

const SERVER_JS: &str = r#"
const kept = Array.from({ length: 2000 }, (_, i) => `${i} of an array`);
on('soak:event', () => {});
exports('soakJs', () => kept.length);
RegisterCommand('soak_js', () => {}, true);
setTick(() => {});
setInterval(() => {}, 1000);
setTimeout(() => {}, 3600000);
(async () => { await Wait(3600000); })();
new Promise(() => {});
"#;

const CLIENT: &str = r#"
AddEventHandler('soak:event', function() end)
RegisterNetEvent('soak:big', function() end)
RegisterNetEvent('soak:call', function(f) theirs = f end)
RegisterCommand('soak_client', function() end, false)
RegisterNUICallback('close', function(_, cb) cb('ok') end)
CreateThread(function() while true do Wait(0) DrawRect(0.5, 0.5, 0.1, 0.1, 255, 0, 0, 255) end end)
blip = AddBlipForCoord(1.0, 2.0, 3.0)
SendNUIMessage({ hello = true })
SetNuiFocus(true, true)
TriggerServerEvent('soak:hello', 'name', function() end)
"#;

const CLIENT_JS: &str = "on('soak:event', () => {}); setTick(() => {}); exports('soakClient', () => 1);";

/// Bytes of memory this process has in use, or 0 where the system doesn't say.
fn memory() -> usize {
    let Ok(text) = std::fs::read_to_string("/proc/self/statm") else { return 0 };
    text.split(' ').nth(1).and_then(|pages| pages.parse::<usize>().ok()).map_or(0, |pages| pages * 4096)
}

/// Everything countable that belongs to a resource, on both sides.
#[derive(Debug, PartialEq, Eq)]
struct Left {
    server: (usize, usize, usize, usize, usize),
    entities: usize,
    pickups: usize,
    bags: usize,
    server_functions: usize,
    client_functions: usize,
    pages: i64,
    blips: usize,
    delivered: usize,
}

fn count(st: &Setup, c: &ClientScripts, game: &std::rc::Rc<std::cell::RefCell<sixm_lua_client::MockHost>>, pages: i64) -> Left {
    let runtime = st.console.resources.as_ref().unwrap().runtime();
    let s = runtime.stats("demo").unwrap();
    Left {
        server: (s.handlers, s.exports, s.commands, s.state_handlers, s.threads),
        entities: st.w.server.net.len(),
        pickups: st.w.server.all_pickups().count(),
        bags: st.w.server.state.bag_count(),
        server_functions: runtime.net_counts().0 + runtime.net_counts().1,
        client_functions: c.function_counts().0 + c.function_counts().1,
        pages,
        blips: game.borrow().blips.len(),
        delivered: st.w.server.client_resources().names().len(),
    }
}

#[test]
fn five_hundred_restarts_leave_nothing_behind() {
    let files: Vec<(&str, &str)> = vec![
        ("fxmanifest.lua", MANIFEST), ("shared.lua", SHARED), ("server.lua", SERVER), ("server.js", SERVER_JS),
        ("client.lua", CLIENT), ("client.js", CLIENT_JS), ("ui/index.html", "<p>soak</p>"),
    ];
    let mut st = setup_with(&files);
    st.console.run(Source::Console, "set sixm_httpAllowPrivate true");
    let game = std::rc::Rc::new(std::cell::RefCell::new(mock()));
    let mut scripts = ClientScripts::new(Default::default(), Box::new(game.clone()), None);
    let mut page = sixm_nui::Snapshot::default();
    page.files.entry("demo".into()).or_default().insert("ui/index.html".into(), "/cache/demo".into());
    page.ui.entries.push(sixm_assets::UiEntry {
        resource: "demo".into(),
        source: sixm_assets::PageSource::File("ui/index.html".into()),
        loadscreen: false,
        manual_shutdown: false,
    });
    scripts.nui_snapshot(page);
    scripts.set_assets_ready(true);
    let mut players = vec![(st.w.add(cfg("Ari", "")), 0, scripts)];
    let mut pages = 0i64;
    let mut step = |st: &mut Setup, players: &mut Vec<(usize, usize, ClientScripts)>, steps: usize| {
        let logs = run(st, players, steps);
        for c in players[0].2.nui_commands() {
            match c {
                sixm_nui::Command::Open { .. } => pages += 1,
                sixm_nui::Command::Close { .. } => pages -= 1,
                _ => {}
            }
        }
        // The harness keeps every event a client ever got; they aren't the resource's.
        players[0].1 = 0;
        st.w.clients[players[0].0].events.clear();
        (logs, pages)
    };
    step(&mut st, &mut players, 60);
    // Until two restarts have passed, it isn't a copy among copies yet.
    for _ in 0..2 {
        assert_eq!(st.console.run(Source::Console, "restart demo"), ["stopped demo", "started demo"]);
        step(&mut st, &mut players, 12);
    }
    let (_, pages) = step(&mut st, &mut players, 20);
    let first = count(&st, &players[0].2, &game, pages);
    assert_eq!((first.entities, first.pickups, first.pages, first.blips), (1, 1, 1, 1), "{first:?}");
    assert!(first.server_functions >= 1 && first.client_functions >= 1, "{first:?}");

    let good = std::fs::read(st.res.join("server.js")).unwrap();
    let mut seen = Vec::new();
    for n in 1..=RESTARTS {
        if n % 25 == 0 {
            // A copy that doesn't compile is refused, and the running one isn't touched.
            std::fs::write(st.res.join("server.js"), "let = = 1;").unwrap();
            let told = st.console.run(Source::Console, "restart demo");
            assert!(told[0].starts_with("Error: didn't restart demo, the running copy is unchanged"), "{told:?}");
            std::fs::write(st.res.join("server.js"), &good).unwrap();
        }
        let told = st.console.resources.as_mut().unwrap().run_line("restart demo").unwrap().unwrap();
        assert_eq!(told.events, [ResEvent::Stopped("demo".into()), ResEvent::Started("demo".into())]);
        let ((server, client), _) = step(&mut st, &mut players, 4);
        assert!(server.iter().chain(&client[0]).all(|l| !l.contains("ERROR")), "restart {n}: {server:?} {client:?}");
        if n % 50 == 0 {
            seen.push((n, memory()));
        }
    }
    let (_, pages) = step(&mut st, &mut players, 60);
    let mut last = count(&st, &players[0].2, &game, pages);
    // A function of the player's copy before may still wait for this copy's garbage collector.
    assert!(last.server_functions <= first.server_functions + 1, "{last:?}");
    last.server_functions = first.server_functions;
    assert_eq!(last, first, "what the last copy has is what the first had");
    let http = st.console.resources.as_ref().unwrap().runtime().http_pending();
    assert!(http <= 1, "{http} requests of stopped copies are still waiting");
    let mib = |b: usize| b as f64 / (1024.0 * 1024.0);
    for (n, bytes) in &seen {
        println!("after {n} restarts: {:.1} MiB", mib(*bytes));
    }
    // Copies of the scripts alone are more than 300 KiB each in Lua and JavaScript: 400 of them would be over 100 MiB.
    let (early, late) = (seen[1].1, seen[seen.len() - 1].1);
    assert!(late < early + 24 * 1024 * 1024, "{:.1} MiB after 100 restarts, {:.1} MiB after {RESTARTS}", mib(early), mib(late));

    // And once it stops, all of it is gone.
    st.console.run(Source::Console, "stop demo");
    let (_, pages) = step(&mut st, &mut players, 60);
    let runtime = st.console.resources.as_ref().unwrap().runtime();
    assert!(runtime.stats("demo").is_none() && !runtime.has_handler("soak:event"));
    assert_eq!((st.w.server.net.len(), st.w.server.all_pickups().count(), pages), (0, 0, 0));
    assert_eq!((runtime.net_counts().0, runtime.net_counts().1), (0, 0));
    assert_eq!((players[0].2.function_counts().0, players[0].2.function_counts().1), (0, 0));
    assert!(game.borrow().blips.is_empty() && players[0].2.resources().is_empty());
}
