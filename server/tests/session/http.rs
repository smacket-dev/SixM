//! SixM v0.4: the whole HTTP path on a live server: a request to the local listener reaches a resource's
//! `SetHttpHandler` through `Scripting::pump`, and a resource's `PerformHttpRequest` to that same listener
//! comes back to its callback (with private addresses allowed by the operator's convar, refused without).

use super::*;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use revived_server::config::perms::{Perms, RolesConfig};
use revived_server::console::{Console, Source};
use revived_server::scripting::Scripting;
use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::Manager;

const API: &str = r#"
SetHttpHandler(function(req, res)
    res.writeHead(200, { ['Content-Type'] = 'application/json' })
    res.send('{"players":' .. #GetPlayers() .. ',"path":"' .. req.path .. '"}')
end)
RegisterCommand('selfcall', function(_, args)
    PerformHttpRequest(args[1], function(status, body, headers, err)
        print('selfcall', status, tostring(body), tostring(err))
    end)
end, true)
RegisterCommand('loosen', function() ExecuteCommand('set sixm_httpAllowPrivate true') end, true)
"#;

fn fetch(addr: std::net::SocketAddr, req: String) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    })
}

#[test]
fn handlers_and_requests_work_through_the_server() {
    let dir = std::env::temp_dir().join(format!("sixm-http-session-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let res = dir.join("resources/api");
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(res.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n").unwrap();
    std::fs::write(res.join("server.lua"), API).unwrap();
    let root = dir.join("resources");
    let m = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), dir);
    assert_eq!(console.run(Source::Console, "ensure api"), ["started api"]);

    let mut w = World::new(Config::default());
    let mut s = Scripting::attach(&mut w.server);
    let (tx, rx) = std::sync::mpsc::channel();
    s.set_http(rx);
    let (addr, _) = revived_server::health::serve(0, Some(tx)).unwrap();
    let host = format!("Host: 127.0.0.1:{}", addr.port());

    let pump_until = |w: &mut World, console: &mut Console<LuaRuntime>, s: &mut Scripting, done: &dyn Fn(&[String]) -> bool| {
        let start = Instant::now();
        let mut log = Vec::new();
        while start.elapsed() < Duration::from_secs(10) {
            w.step(|_, _| Some(PlayerState::default()));
            log.extend(s.pump(console, &mut w.server, Some(w.now / 1000)));
            if done(&log) {
                return log;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("timed out; log {log:#?}");
    };

    // Incoming: the listener hands the request to the main loop, the handler answers.
    let got = fetch(addr, format!("GET /api/status HTTP/1.1\r\n{host}\r\n\r\n"));
    pump_until(&mut w, &mut console, &mut s, &|_| got.is_finished());
    let got = got.join().unwrap();
    assert!(got.starts_with("HTTP/1.1 200 OK\r\n") && got.contains("Content-Type: application/json\r\n"), "{got}");
    assert!(got.ends_with("{\"players\":0,\"path\":\"/status\"}"), "{got}");
    // An unknown resource: 404 from the runtime.
    let got = fetch(addr, format!("GET /nope/ HTTP/1.1\r\n{host}\r\n\r\n"));
    pump_until(&mut w, &mut console, &mut s, &|_| got.is_finished());
    assert!(got.join().unwrap().starts_with("HTTP/1.1 404"));

    // Outgoing: loopback refused by default...
    let url = format!("http://127.0.0.1:{}/api/self", addr.port());
    assert!(console.run(Source::Console, &format!("selfcall {url}")).is_empty());
    let log = pump_until(&mut w, &mut console, &mut s, &|l| l.iter().any(|l| l.contains("selfcall")));
    assert!(log.iter().any(|l| l.contains("selfcall\t0\tnil\trefused: 127.0.0.1 is a loopback address")), "{log:#?}");
    // A script can't allow them itself.
    assert!(console.run(Source::Console, "loosen").is_empty());
    let log = pump_until(&mut w, &mut console, &mut s, &|l| l.iter().any(|l| l.contains("ExecuteCommand")));
    assert!(log.iter().any(|l| l.contains("can only be set by the operator")), "{log:#?}");
    // ...allowed with the operator's convar; the request goes out and comes back to this same resource.
    assert!(console.run(Source::Console, "set sixm_httpAllowPrivate true").is_empty());
    assert!(console.run(Source::Console, &format!("selfcall {url}")).is_empty());
    let log = pump_until(&mut w, &mut console, &mut s, &|l| l.iter().any(|l| l.contains("selfcall\t200")));
    assert!(log.iter().any(|l| l.contains("selfcall\t200\t{\"players\":0,\"path\":\"/self\"}\tnil")), "{log:#?}");

    // Stopping the resource removes its handler.
    console.run(Source::Console, "stop api");
    let got = fetch(addr, format!("GET /api/status HTTP/1.1\r\n{host}\r\n\r\n"));
    pump_until(&mut w, &mut console, &mut s, &|_| got.is_finished());
    assert!(got.join().unwrap().starts_with("HTTP/1.1 404"));
}

#[test]
fn completed_synthetic_race_posts_one_local_http_result() {
    const RACE: &str = include_str!("../../../resources/race/server.js");
    const SENDER: &str = r#"
        const round = startObservedBucketRound([
            { center: [0, 0, 0], radius: 1 },
            { center: [10, 0, 0], radius: 1 },
        ], 1, 0);
        let attempts = 0;
        let reply = 'pending';
        on('fixtureRaceResultPoll', () => {
            round.tick();
            const row = round.standings()[0];
            if (row?.finished && attempts === 0) {
                attempts++;
                PerformHttpRequest('FIXTURE_URL', (status, body) => {
                    reply = status + ':' + body;
                }, 'POST', { checkpoints: row.score, finished: row.finished },
                    { 'Content-Type': 'application/json' }, { followLocation: false, timeout: 3000 });
            }
            console.log('score=' + row?.score + ' attempts=' + attempts + ' reply=' + reply);
        });
    "#;
    const RECEIVER: &str = r#"
        local receipts, valid = 0, 0
        SetHttpHandler(function(req, res)
            receipts = receipts + 1
            local contentType
            for name, value in pairs(req.headers) do
                if name:lower() == 'content-type' then contentType = value end
            end
            if req.method == 'POST' and req.path == '/result'
                and contentType == 'application/json'
                and req.body == '{"checkpoints":2,"finished":true}' then
                valid = valid + 1
                res.writeHead(201)
                res.send('accepted')
            else
                res.writeHead(400)
                res.send('unexpected fixture request')
            end
        end)
        AddEventHandler('fixtureRaceResultReceipts', function()
            print('receipts=' .. receipts .. ' valid=' .. valid)
        end)
    "#;

    let dir = std::env::temp_dir().join(format!("sixm-race-http-{}-{}",
        std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    std::fs::create_dir(&dir).unwrap();
    let root = dir.join("resources");
    let (tx, rx) = std::sync::mpsc::channel();
    let (addr, _) = revived_server::health::serve(0, Some(tx)).unwrap();
    assert_eq!(addr.ip(), std::net::Ipv4Addr::LOCALHOST);

    let sender = root.join("race_sender");
    let receiver = root.join("race_sink");
    std::fs::create_dir_all(&sender).unwrap();
    std::fs::write(sender.join("fxmanifest.lua"),
        "fx_version 'cerulean'\ngame 'gta6'\nserver_scripts { 'race.js', 'sender.js' }\n").unwrap();
    std::fs::write(sender.join("race.js"), RACE).unwrap();
    std::fs::write(sender.join("sender.js"), SENDER.replace("FIXTURE_URL", &format!("http://{addr}/race_sink/result"))).unwrap();
    std::fs::create_dir_all(&receiver).unwrap();
    std::fs::write(receiver.join("fxmanifest.lua"),
        "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'sink.lua'\n").unwrap();
    std::fs::write(receiver.join("sink.lua"), RECEIVER).unwrap();

    let manager = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(manager), dir.clone());
    assert!(console.run(Source::Console, "set sixm_httpAllowedHosts 127.0.0.1").is_empty());
    assert!(console.run(Source::Console, "set sixm_httpAllowPrivate true").is_empty());
    assert_eq!(console.run(Source::Console, "ensure race_sink"), ["started race_sink"]);

    let mut w = World::new(Config::default());
    let mut s = Scripting::attach(&mut w.server);
    s.set_http(rx);
    let client = w.add(cfg("Synthetic racer", ""));
    for _ in 0..10 {
        w.step(|_, _| Some(PlayerState { pos: [3.0, 0.0, 0.0], ..Default::default() }));
        for line in std::mem::take(&mut w.server.log) {
            s.player_event(&mut console, &line);
        }
        assert!(s.pump(&mut console, &mut w.server, Some(w.now / 1000)).is_empty());
    }
    assert!(w.clients[client].link.player_id().is_some());
    assert_eq!(console.run(Source::Console, "ensure race_sender"), ["started race_sender"]);

    let mut poll = |x| {
        w.step(|_, _| Some(PlayerState { pos: [x, 0.0, 0.0], ..Default::default() }));
        let mut log = s.pump(&mut console, &mut w.server, Some(w.now / 1000));
        let rt = console.resources.as_mut().unwrap().runtime_mut();
        rt.trigger_event("fixtureRaceResultPoll", vec![]);
        rt.trigger_event("fixtureRaceResultReceipts", vec![]);
        assert!(rt.engine().net_events().is_empty());
        log.extend(rt.take_log().iter().map(ToString::to_string));
        log
    };

    assert_eq!(poll(3.0), ["[race_sender] score=0 attempts=0 reply=pending", "[race_sink] receipts=0 valid=0"]);
    assert_eq!(poll(0.0), ["[race_sender] score=1 attempts=0 reply=pending", "[race_sink] receipts=0 valid=0"]);
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(poll(0.0), ["[race_sender] score=1 attempts=0 reply=pending", "[race_sink] receipts=0 valid=0"]);
    }
    assert_eq!(poll(10.0), ["[race_sender] score=2 attempts=1 reply=pending", "[race_sink] receipts=0 valid=0"]);

    let complete = ["[race_sender] score=2 attempts=1 reply=201:accepted", "[race_sink] receipts=1 valid=1"];
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let log = poll(10.0);
        if log == complete {
            break;
        }
        assert!(Instant::now() < deadline, "result delivery timed out: {log:?}");
        std::thread::sleep(Duration::from_millis(5));
    }
    for _ in 0..20 {
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(poll(10.0), complete);
    }
    drop(console);
    std::fs::remove_dir_all(dir).unwrap();
}
