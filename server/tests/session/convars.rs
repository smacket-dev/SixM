//! SixM v0.4 (protocol 28): replicated convars from the console and server scripts to clients' scripts, over the
//! encoded wire at 20% loss with reordering: on a join, on changes, for late joiners and restarted games, within the
//! limits. Bot-free, one machine: not verified play.

use super::client_scripts::{mock, run, setup_with, Setup};
use super::*;
use revived_net::proto::info::ServerInfo;
use revived_server::console::Source;
use revived_server::convar::{MAX_REPLICATED_BYTES, MAX_VALUE};
use revived_server::convar_sync::{CHANGE_BURST, CHANGE_RATE};
use sixm_lua_client::ClientScripts;

const MANIFEST: &str = "fx_version 'cerulean'\ngame 'gta6'\nclient_scripts { 'client.lua', 'client.js' }\nserver_script 'server.lua'\n";

const CLIENT_LUA: &str = r#"
print('lua', GetConvar('game_mode', '-'), GetConvarInt('max_laps', -1), GetConvarBool('night', false), GetConvarFloat('grip', 0.0),
    GetConvar('sv_token', 'hidden'), GetConvar('plain', 'hidden'), GetConvar('tags', 'hidden'), #GetConvar('long', ''))
AddConvarChangeListener('game_*', function(name, reserved)
    print('lua change', name, GetConvar(name, 'gone'), reserved)
end)
RegisterCommand('read', function(_, args) print(args[1], GetConvar(args[1], 'gone')) end, false)
print('no setter', SetConvar == nil and SetConvarReplicated == nil)
"#;

const CLIENT_JS: &str = r#"
console.log('js', GetConvar('GAME_MODE', '-'), GetConvarInt('max_laps', -1), GetConvarBool('night', false), GetConvarFloat('grip', 0));
AddConvarChangeListener(null, (name) => console.log('js change', name, GetConvar(name, 'gone')));
"#;

const SERVER: &str = r#"
RegisterCommand('mode', function(_, args)
    SetConvarReplicated('game_mode', args[1])
    print('reads back', GetConvar('game_mode', '-'))
end, true)
RegisterCommand('hide', function() SetConvar('game_mode', 's3cret') end, true)
RegisterCommand('info', function() SetConvarServerInfo('sv_projectName', 'Drift night') end, true)
RegisterCommand('lift', function()
    SetConvar('sixm_httpAllowPrivate', 'true')
    SetConvarReplicated('sixm_httpAllowPrivate', 'true')
    print('while asked', GetConvar('sixm_httpAllowPrivate', 'unset'))
    SetTimeout(200, function() print('after', GetConvar('sixm_httpAllowPrivate', 'unset')) end)
end, true)
RegisterCommand('flood', function()
    for i = 1, 200 do SetConvarReplicated('spin', ('%d '):format(i):rep(300)) end
end, true)
RegisterCommand('order', function()
    AddConvarChangeListener('o', function(name) print('heard', GetConvar(name, '-')) end)
    SetConvar('o', '1')
    ExecuteCommand('set o 2')
    SetConvar('o', '3')
    ExecuteCommand('"SETR" sv_licenseKey hunter2')
end, true)
RegisterCommand('endless', function() for i = 1, 2000 do SetConvar('x', i) end end, true)
"#;

fn setup() -> Setup {
    let mut st = setup_with(&[("fxmanifest.lua", MANIFEST), ("client.lua", CLIENT_LUA), ("client.js", CLIENT_JS), ("server.lua", SERVER)]);
    st.w.loss = 0.2;
    st.w.reorder = true;
    let long = "x".repeat(MAX_VALUE);
    for line in ["setr game_mode race", "setr max_laps 7", "setr night TRUE", "setr grip 0.5", "set plain s3cret", "set sv_token s3cret", "sets tags drift", &format!("setr long {long}")] {
        assert!(set(&mut st, line).is_empty(), "{line}");
    }
    st
}

fn set(st: &mut Setup, line: &str) -> Vec<String> {
    st.console.run(Source::Console, line)
}

type Player = (usize, usize, ClientScripts);

fn player(st: &mut Setup, name: &str) -> Player {
    (st.w.add(cfg(name, "")), 0, ClientScripts::new(Default::default(), Box::new(mock()), None))
}

/// Nothing the wire gave client `i` holds the value of a server-only convar, as text or as bytes.
fn no_secrets(st: &Setup, i: usize) {
    let all = format!("{:?}", st.w.clients[i].events);
    let bytes = format!("{:?}", b"s3cret");
    assert!(!all.contains("s3cret") && !all.contains(bytes.trim_matches(['[', ']'])), "a secret was sent");
}

#[test]
fn client_scripts_read_replicated_convars_from_their_first_line_and_hear_changes() {
    let mut st = setup();
    let mut c = vec![player(&mut st, "Ari")];
    let (_, clog) = run(&mut st, &mut c, 150);
    let first = [
        "[demo] lua\trace\t7\ttrue\t0.5\thidden\thidden\thidden\t4096",
        "[demo] no setter\ttrue",
        "[demo] js race 7 true 0.5",
        "started demo",
    ];
    let mut got = clog[0].clone();
    let mut want = first.map(String::from).to_vec();
    (got.sort(), want.sort());
    assert_eq!(got, want);

    // From the console, and from a server script, which reads back what it wrote at once.
    set(&mut st, "setr game_mode drift");
    let (_, clog) = run(&mut st, &mut c, 30);
    assert_eq!(clog[0], ["[demo] lua change\tgame_mode\tdrift\tnil", "[demo] js change game_mode drift"]);
    set(&mut st, "mode heist");
    let (slog, clog) = run(&mut st, &mut c, 30);
    assert_eq!(slog, ["[demo] reads back\theist"]);
    assert_eq!(clog[0], ["[demo] lua change\tgame_mode\theist\tnil", "[demo] js change game_mode heist"]);
    // The same value is no change.
    set(&mut st, "setr game_mode heist");
    assert!(run(&mut st, &mut c, 30).1[0].is_empty());

    // A change of kind takes it away from clients, without its new value.
    set(&mut st, "hide");
    let (_, clog) = run(&mut st, &mut c, 30);
    assert_eq!(clog[0], ["[demo] lua change\tgame_mode\tgone\tnil", "[demo] js change game_mode gone"]);
    set(&mut st, "sets game_mode public");
    assert!(run(&mut st, &mut c, 30).1[0].is_empty());
    // And one gives it back; a kind change of a secret-looking setting doesn't.
    set(&mut st, "setr game_mode race");
    assert!(set(&mut st, "setr sv_token s3cret")[0].starts_with("Warning: sv_token is not sent to players"));
    assert!(set(&mut st, "setr sv_token s3cret").is_empty(), "said once");
    let (_, clog) = run(&mut st, &mut c, 30);
    assert_eq!(clog[0], ["[demo] lua change\tgame_mode\trace\tnil", "[demo] js change game_mode race"]);
    no_secrets(&st, 0);
    assert_eq!(c[0].2.broken_events(), 0);
}

#[test]
fn late_joiners_restarted_games_and_script_buckets_get_the_newest_values() {
    let mut st = setup();
    let mut c = vec![player(&mut st, "Ari")];
    run(&mut st, &mut c, 100);
    set(&mut st, "setr game_mode drift");
    set(&mut st, "setr max_laps 9");
    set(&mut st, "set night false");
    // Joins while the change is on its way to the others.
    c.push(player(&mut st, "Bea"));
    let (_, clog) = run(&mut st, &mut c, 150);
    assert!(clog[1].contains(&"[demo] lua\tdrift\t9\tfalse\t0.5\thidden\thidden\thidden\t4096".to_string()), "{:?}", clog[1]);
    assert!(clog[1].iter().all(|l| !l.contains("change")), "the values it joined with are no change: {:?}", clog[1]);

    // Into a routing bucket scripts made, where changes arrive too.
    let id = id_of(&st.w.clients[0]);
    let now = st.w.now;
    assert!(st.w.server.set_player_bucket(id, 7, now));
    set(&mut st, "setr game_mode heist");
    let (_, clog) = run(&mut st, &mut c, 40);
    for l in &clog {
        assert!(l.contains(&"[demo] js change game_mode heist".to_string()), "{l:?}");
    }
    // The same player's game restarts there: a new session, the scripts and the settings once more.
    st.w.clients[0].link = ClientLink::new(cfg("Ari", ""));
    c[0].2.on_link_event(&LinkEvent::Closed(CloseReason::Silent));
    assert_eq!(c[0].2.convars().iter().count(), 0, "a session's settings end with it");
    c[0].2.take_log();
    let (_, clog) = run(&mut st, &mut c, 150);
    assert_eq!((st.w.clients[0].link.player_id(), st.w.server.world_of(id)), (Some(id), Some(7)));
    assert!(clog[0].contains(&"[demo] lua\theist\t9\tfalse\t0.5\thidden\thidden\thidden\t4096".to_string()), "{:?}", clog[0]);
    assert!(clog[0].iter().all(|l| !l.contains("change")), "{:?}", clog[0]);
    (0..2).for_each(|i| no_secrets(&st, i));
}

#[test]
fn changes_are_paced_and_the_last_value_always_arrives() {
    let mut st = setup();
    let mut c = vec![player(&mut st, "Ari")];
    run(&mut st, &mut c, 100);
    let sent = |st: &Setup| -> usize {
        let parts = st.w.clients[0].events.iter().filter_map(|e| match e {
            LinkEvent::Event(Event::Convars { parts }) => Some(parts),
            _ => None,
        });
        parts.flatten().map(|p| p.name.len() + p.chunk.as_ref().map_or(0, |c| c.data.len())).sum()
    };
    let before = sent(&st);
    let steps = 200;
    for i in 0..steps {
        for k in 0..6 {
            set(&mut st, &format!("setr f{k} \"{}\"", format!("{i} ").repeat(400)));
        }
        run(&mut st, &mut c, 1);
    }
    let bytes = sent(&st) - before;
    let seconds = steps * TICK_US as usize / 1_000_000;
    assert!(bytes <= CHANGE_BURST + CHANGE_RATE * seconds + MAX_VALUE, "{bytes} bytes in {seconds} s");
    assert!(bytes > CHANGE_RATE * seconds / 2, "and they do go out: {bytes}");
    run(&mut st, &mut c, 100);
    for k in 0..6 {
        assert_eq!(c[0].2.convars().get(&format!("f{k}")), Some("199 ".repeat(400).as_str()));
    }
    // One script's burst of writes to one convar is one change on the wire.
    let before = sent(&st);
    set(&mut st, "flood");
    run(&mut st, &mut c, 60);
    assert_eq!(c[0].2.convars().get("spin"), Some("200 ".repeat(300).as_str()));
    assert_eq!(sent(&st) - before, 3 * "spin".len() + 1200);
}

#[test]
fn limits_and_operator_settings_hold_for_scripts() {
    let mut st = setup();
    let mut c = vec![player(&mut st, "Ari")];
    let big = "y".repeat(MAX_VALUE - 10);
    let full = (0..).find(|i| !set(&mut st, &format!("setr big{i} {big}")).is_empty()).unwrap();
    assert_eq!(full, MAX_REPLICATED_BYTES / MAX_VALUE - 1, "`long` takes the last place");
    // A joiner still gets the most a server may replicate, and before its scripts start.
    let (_, clog) = run(&mut st, &mut c, 300);
    assert!(clog[0].contains(&"[demo] lua\trace\t7\ttrue\t0.5\thidden\thidden\thidden\t4096".to_string()), "{:?}", clog[0]);
    assert_eq!(c[0].2.convars().get("big0"), Some(big.as_str()));

    // Scripts can't change what guards them.
    set(&mut st, "lift");
    let (slog, _) = run(&mut st, &mut c, 10);
    let refused = "Error: sixm_http* convars can only be set by the operator (server.cfg or the console)";
    assert_eq!(slog[..2], [
        format!("[demo] SetConvar \"sixm_httpAllowPrivate\": {refused}"),
        format!("[demo] SetConvarReplicated \"sixm_httpAllowPrivate\": {refused}"),
    ]);
    assert_eq!(slog[2..], ["[demo] while asked\ttrue", "[demo] after\tunset"], "a refused write reads as before");
    assert_eq!(st.console.convars.get("sixm_httpAllowPrivate"), None);
    // A listener reads the value it hears of, and a warning in the log doesn't repeat a secret.
    assert_eq!(set(&mut st, "add_ace resource.demo command allow").len(), 1);
    set(&mut st, "order");
    let (slog, _) = run(&mut st, &mut c, 3);
    assert!(!slog.join("").contains("hunter2") && slog.iter().any(|l| l.contains("sv_licenseKey is not sent")), "{slog:?}");
    let heard: Vec<_> = slog.iter().filter(|l| l.contains("heard")).collect();
    assert_eq!(heard, ["[demo] heard\t1", "[demo] heard\t2", "[demo] heard\t3"]);
    set(&mut st, "endless");
    let (slog, _) = run(&mut st, &mut c, 2);
    assert!(slog.iter().any(|l| l.contains("1024 convar writes are already waiting")), "{slog:?}");
    assert_eq!(st.console.convars.value("x"), Some("1024"));
}

#[test]
fn the_status_answer_shows_server_info_convars_only() {
    let mut st = setup();
    set(&mut st, "info");
    assert!(set(&mut st, "sets sv_licenseKey s3cret")[0].starts_with("Warning: sv_licenseKey is not shown"));
    assert!(set(&mut st, &format!("sets story {}", "z".repeat(200)))[0].contains("too long"));
    assert!(set(&mut st, "sets story short").is_empty());
    assert!(set(&mut st, &format!("sets story {}", "z".repeat(200)))[0].contains("too long"), "said again once it no longer fits");
    run(&mut st, &mut [], 2);
    let now = st.w.now;
    let answer = st.w.server.info(now).answer(5);
    assert!(!answer.windows(6).any(|w| w == b"s3cret"));
    let (_, info) = ServerInfo::parse(&answer).unwrap();
    assert_eq!(info.vars, [("sv_projectName".to_string(), "Drift night".to_string()), ("tags".into(), "drift".into())]);
    set(&mut st, "set tags drift");
    run(&mut st, &mut [], 1);
    let (_, info) = ServerInfo::parse(&st.w.server.info(now).answer(6)).unwrap();
    assert_eq!(info.vars.len(), 1);
}
