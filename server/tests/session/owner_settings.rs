//! SixM: what an owner sets with FiveM's names (docs/sixm/console.md "Limits"): who may read a convar, how much players
//! may send, which game events they may cause, and how long a silent game stays.

use super::script_world::{run_with, setup_configured, setup_files};
use super::*;
use revived_net::proto::BagId;
use revived_server::console::{Console, Source};
use revived_server::scripting::Scripting;
use sixm_lua::LuaRuntime;

const READER: &str = r#"
RegisterCommand(GetCurrentResourceName() .. '-read', function(_, a)
    print('lua', GetConvar(a[1], 'nothing'), GetConvarInt(a[1], -1), GetConvarBool(a[1], true))
end)
AddConvarChangeListener(nil, function(name) print('changed', name) end)
"#;
const JS_READER: &str = "RegisterCommand(GetCurrentResourceName() + '-js', (src, a) => console.log('js', GetConvar(a[0], 'nothing')));";

fn pump(w: &mut World, console: &mut Console<LuaRuntime>, s: &mut Scripting, steps: usize) -> Vec<String> {
    run_with(w, console, s, steps, |ci, t| Some(walker(ci, t)))
}

#[test]
fn only_permitted_resources_read_a_restricted_convar() {
    let manifest = "fx_version 'cerulean'\ngame 'gta6'\nserver_scripts { 'a.lua', 'b.js' }\n";
    let mut files: Vec<(&str, &[u8])> = vec![("fxmanifest.lua", manifest.as_bytes()), ("a.lua", READER.as_bytes()), ("b.js", JS_READER.as_bytes())];
    files.extend([("../vault/fxmanifest.lua", manifest.as_bytes()), ("../vault/a.lua", READER.as_bytes()), ("../vault/b.js", JS_READER.as_bytes())]);
    let (mut w, mut console, mut s) = setup_files("convar-permission", &files, Config::default());
    let mut say = |w: &mut World, lines: &[&str]| {
        let mut out = Vec::new();
        for l in lines {
            out.extend(console.run(Source::Console, l));
        }
        out.extend(pump(w, &mut console, &mut s, 3));
        out
    };
    say(&mut w, &["refresh", "ensure vault", "set Shop_Key 77"]);
    assert_eq!(say(&mut w, &["garage-read shop_key", "garage-js shop_key"]), ["[garage] lua\t77\t77\ttrue", "[garage] js 77"], "anyone may read it");
    assert_eq!(say(&mut w, &["add_convar_permission vault read SHOP_KEY"]), Vec::<String>::new());
    // The log says it once, without the value.
    let denied = say(&mut w, &["garage-read shop_key", "garage-js Shop_Key"]);
    assert_eq!(denied.iter().filter(|l| l.contains("may not read the convar shop_key: add_convar_permission")).count(), 1, "{denied:?}");
    assert_eq!(denied.iter().filter(|l| l.ends_with("lua\tnothing\t-1\ttrue") || l.ends_with("js nothing")).count(), 2, "{denied:?}");
    assert!(!denied.concat().contains("77"));
    assert_eq!(say(&mut w, &["vault-read shop_key", "vault-js shop_key"]), ["[vault] lua\t77\t77\ttrue", "[vault] js 77"]);
    // Changes are told to those who may read, and what a resource wrote it doesn't read back either.
    assert_eq!(say(&mut w, &["set shop_key 78"]), ["[vault] changed\tshop_key"]);
    // A restart doesn't lift it, and a second permission adds to the first.
    let after = say(&mut w, &["restart garage", "garage-read shop_key"]);
    assert!(after.iter().any(|l| l.contains("lua\tnothing")), "{after:?}");
    assert_eq!(say(&mut w, &["add_convar_permission garage read shop_key", "garage-read shop_key"]), ["[garage] lua\t78\t78\ttrue"]);
    // What does nothing, or less than it seems to, says so.
    assert!(say(&mut w, &["add_convar_permission nobody read x"])[0].starts_with("Warning: there is no resource nobody"));
    assert!(say(&mut w, &["setr mode race", "add_convar_permission vault read mode"]).iter().any(|l| l.contains("mode is public")));
    assert!(say(&mut w, &["add_convar_permission vault write x"])[0].starts_with("Error: usage"));
}

#[test]
fn only_the_operator_gives_convars_to_resources() {
    let (mut w, mut console, mut s) = setup_configured("convar-permission-acl", "ExecuteCommand('add_convar_permission garage read rcon')", None, Config::default());
    console.run(Source::Console, "add_ace resource.garage command allow");
    console.run(Source::Console, "restart garage");
    let log = pump(&mut w, &mut console, &mut s, 3).concat() + &console.run(Source::Script("garage"), "add_convar_permission garage read rcon").concat();
    assert!(log.contains("only the operator can give convars"), "{log}");
}

#[test]
fn owners_set_how_much_players_may_send() {
    let lua = "RegisterNetEvent('ping', function() end) RegisterCommand('hello', function(src) print('hello', src) end)";
    let (mut w, mut console, mut s) = setup_configured("owner-limits", lua, None, Config::default());
    let a = w.add(cfg("Ari", ""));
    let b = w.add(cfg("Bea", ""));
    pump(&mut w, &mut console, &mut s, 12);
    let id = id_of(&w.clients[a]);
    // Bea is in a bucket that is made before the limits change.
    let now = w.now;
    w.server.set_player_bucket(id_of(&w.clients[b]), 3, now);
    let received = |w: &World| w.server.script_event_stats().received;
    let mut flood = |w: &mut World, console: &mut Console<LuaRuntime>, ci: usize, n: usize| {
        pump(w, console, &mut s, 250); // budgets are full again
        let (events, dropped) = (received(w), w.server.script_event_stats().rate_dropped);
        for _ in 0..n {
            w.clients[ci].link.trigger_server_event("ping", &[]).unwrap();
        }
        pump(w, console, &mut s, 30);
        (received(w) - events, w.server.script_event_stats().rate_dropped - dropped)
    };
    let (got, lost) = flood(&mut w, &mut console, a, 150);
    assert!((50..100).contains(&got) && got + lost == 150, "{got} {lost}");
    for l in ["set rateLimiter_netEvent_rate 1000", "rateLimiter_netEvent_burst 1000"] {
        assert_eq!(console.run(Source::Console, l), Vec::<String>::new());
    }
    assert_eq!(flood(&mut w, &mut console, a, 150), (150, 0));
    assert_eq!(flood(&mut w, &mut console, b, 150), (150, 0), "in every bucket");
    console.run(Source::Console, "set rateLimiter_netEvent_rate 0.1");
    console.run(Source::Console, "set rateLimiter_netEvent_burst 3");
    let (got, lost) = flood(&mut w, &mut console, a, 20);
    assert!((1..=4).contains(&got) && got + lost == 20, "{got} {lost}");
    let found = w.server.take_cheats();
    assert!(found.iter().any(|f| f.detail.contains("over budget (0.1/s")), "the finding names the owner's limit: {found:?}");

    // Commands: 14 at once, or what the owner says.
    let commands = |w: &mut World, n: usize| {
        w.run(60);
        w.server.commands.clear();
        for _ in 0..n {
            w.clients[a].link.send_event(Event::Chat { id: 0, text: "/status".into() });
        }
        w.run(10);
        w.server.commands.iter().filter(|c| c.id == id).count()
    };
    let n = commands(&mut w, 40);
    assert!((14..=18).contains(&n), "{n}");
    console.run(Source::Console, "set rateLimiter_netCommand_burst 60");
    pump(&mut w, &mut console, &mut s, 1);
    w.run(200);
    assert_eq!(commands(&mut w, 40), 40);

    // State bags.
    let writes = |w: &mut World, n: i64| {
        w.run(80);
        for i in 0..n {
            w.clients[a].link.send_event(Event::StateWrite { bag: BagId::Player(id), key: "n".into(), value: Some(revived_net::proto::Value::Int(i)) });
        }
        w.run(20);
        w.server.state(0, BagId::Player(id), "n").map(|e| e.value.clone())
    };
    console.run(Source::Console, "set rateLimiter_stateBag_burst 5");
    console.run(Source::Console, "set rateLimiter_stateBag_rate 0.1");
    pump(&mut w, &mut console, &mut s, 1);
    let last = writes(&mut w, 30);
    assert!(matches!(last, Some(revived_net::proto::Value::Int(i)) if i < 8), "{last:?}");

    // Values that can't work are refused, and names without a use say so.
    for (line, says) in [
        ("set rateLimiter_netEvent_rate 0", "Error: rateLimiter_netEvent_rate must be a number from 0.1"),
        ("set rateLimiter_netEvent_rate fast", "Error: "),
        ("set rateLimiter_netEvent_rate NaN", "Error: "),
        ("set rateLimiter_netEventSize_burst 100", "Error: rateLimiter_netEventSize_burst must be a number from 16384"),
        ("set rateLimiter_netEventFlood_rate 5", "Note: "),
        ("set rateLimiter_stateBag 5", "Note: "),
        ("set rateLimiter_mystery_rate 5", "Note: "),
        ("set sv_clientConnectedTimeoutMilliseconds 100", "Error: "),
        ("set sv_clientConnectingTimeoutMilliseconds 100", "Note: "),
    ] {
        let said = console.run(Source::Console, line).concat();
        assert!(said.starts_with(says), "{line}: {said}");
    }
}

#[test]
fn a_silent_game_stays_as_long_as_the_owner_says() {
    let (mut w, mut console, mut s) = setup_configured("owner-timeout", "", None, Config::default());
    w.add(cfg("Ari", ""));
    w.add(cfg("Bea", ""));
    console.run(Source::Console, "set sv_clientConnectedTimeoutMilliseconds 5000");
    pump(&mut w, &mut console, &mut s, 12);
    w.clients[0].cut = true;
    pump(&mut w, &mut console, &mut s, 90);
    assert_eq!(w.server.player_count(), 2);
    pump(&mut w, &mut console, &mut s, 20);
    assert_eq!(w.server.player_count(), 1);
    console.run(Source::Console, "set sv_clientConnectedTimeoutMilliseconds 30000");
    pump(&mut w, &mut console, &mut s, 1);
    w.clients[1].cut = true;
    pump(&mut w, &mut console, &mut s, 580);
    assert_eq!(w.server.player_count(), 1);
    pump(&mut w, &mut console, &mut s, 40);
    assert_eq!(w.server.player_count(), 0);
}

#[test]
fn blocked_game_events_reach_nobody() {
    let lua = "for _, e in ipairs({ 'fireEvent', 'explosionEvent', 'startProjectileEvent', 'ptFxEvent', 'weaponDamageEvent' }) do AddEventHandler(e, function(s) print(e, s) end) end";
    let (mut w, mut console, mut s) = setup_configured("owner-blocked", lua, None, Config::default());
    w.loss = 0.2;
    w.reorder = true;
    let a = w.add(cfg("Ari", ""));
    let b = w.add(cfg("Bea", ""));
    pump(&mut w, &mut console, &mut s, 40);
    let target = id_of(&w.clients[b]);
    let cause = |w: &mut World, console: &mut Console<LuaRuntime>, s: &mut Scripting| {
        let pos = walker(a, w.now).pos;
        w.clients[b].events.clear();
        for ev in [
            Event::Fire { id: 0, fire: 0, handle: 5, pos, children: 1, gas: false },
            Event::Explosion { id: 0, kind: 2, pos, scale: 1.0, shake: 0.0, flags: 0, owner: 0 },
            Event::Projectile { id: 0, weapon: 7, model: 8, origin: pos, vel: [1.0, 0.0, 0.0] },
            Event::Ptfx { id: 0, handle: 3, asset: 1, effect: 2, pos, rot: [0.0; 3], scale: 1.0, entity: 0, axis: 0, flags: 0 },
            Event::SoundPlay { id: 0, sound: 9, at: revived_net::proto::SoundAt::Coord(pos.map(|c| c as f32)), name: "BEEP".into(), set: "SET".into(), range: 300.0 },
            Event::Hit { id: 0, target, damage: 10, weapon: 7, component: 0, flags: 0, time_ms: 0 },
        ] {
            w.clients[a].link.send_event(ev);
        }
        let log = pump(w, console, s, 60);
        let seen: Vec<&str> = w.clients[b].events.iter().filter_map(|e| match e {
            LinkEvent::Event(Event::Fire { .. }) => Some("fire"),
            LinkEvent::Event(Event::Explosion { .. }) => Some("explosion"),
            LinkEvent::Event(Event::Projectile { .. }) => Some("projectile"),
            LinkEvent::Event(Event::Ptfx { .. }) => Some("ptfx"),
            LinkEvent::Event(Event::SoundPlay { .. }) => Some("sound"),
            _ => None,
        }).collect();
        let hurt = w.server.combat.hits_delivered;
        w.clients[a].link.send_event(Event::FireOut { id: 0, fire: 0, handle: 5 });
        (seen.into_iter().map(str::to_string).collect::<std::collections::BTreeSet<_>>(), log.iter().filter(|l| l.contains("Event")).count(), hurt)
    };
    let (seen, scripts, hurt) = cause(&mut w, &mut console, &mut s);
    assert_eq!((seen.len(), scripts, hurt), (5, 5, 1), "{seen:?}");
    for e in ["FIRE_EVENT", "explosion_event", "START_PROJECTILE_EVENT", "NETWORK_PTFX_EVENT", "NETWORK_PLAY_SOUND_EVENT", "WEAPON_DAMAGE_EVENT"] {
        assert_eq!(console.run(Source::Console, &format!("block_net_game_event {e}")), Vec::<String>::new());
    }
    pump(&mut w, &mut console, &mut s, 1);
    let (seen, scripts, hurt) = cause(&mut w, &mut console, &mut s);
    assert_eq!((seen.len(), scripts, hurt), (0, 0, 1), "{seen:?}");
    assert_eq!(w.server.fires(0).len(), 0);
    // The server's own still burn.
    let now = w.now;
    assert!(w.server.start_fire(0, walker(a, now).pos, 0, false, now).is_some());
    console.run(Source::Console, "unblock_net_game_event EXPLOSION_EVENT");
    pump(&mut w, &mut console, &mut s, 1);
    let (seen, scripts, _) = cause(&mut w, &mut console, &mut s);
    assert_eq!(scripts, 1);
    assert!(seen.contains("explosion") && !seen.contains("projectile"), "{seen:?}");
    let said = console.run(Source::Console, "block_net_game_event GIVE_CONTROL_EVENT").concat();
    assert!(said.starts_with("Error: SixM can't block \"GIVE_CONTROL_EVENT\", only WEAPON_DAMAGE_EVENT"), "{said}");
}

#[test]
fn no_command_takes_the_name_of_a_kept_convar() {
    let lua = "RegisterCommand('shop_api_key', function(_, args) print('got ' .. tostring(args[1])) end)";
    let (mut w, mut console, mut s) = setup_configured("owner-kept", lua, None, Config::default());
    assert!(console.run(Source::Console, "set shop_api_key old").is_empty());
    console.run(Source::Console, "add_convar_permission shop read shop_api_key");
    assert_eq!(console.shown("shop_api_key new"), "shop_api_key <value hidden>");
    let mut said = console.run(Source::Console, "shop_api_key new");
    said.extend(pump(&mut w, &mut console, &mut s, 3));
    assert!(said.is_empty(), "{said:?}");
    assert_eq!(console.convars.get("shop_api_key").unwrap().value, "new");
}

#[test]
fn settings_of_a_web_port_that_is_off_say_so() {
    let (_w, mut console, _s) = setup_configured("owner-web", "", None, Config::default());
    let mut set = |web, line: &str| {
        console.web = web;
        console.run(Source::Console, line).concat()
    };
    let web = |assets, info_pages| revived_server::console::Web { assets, info_pages };
    assert_eq!(set(web(true, true), "set rateLimiter_http_info_rate 5") + &set(web(true, false), "set sv_requestParanoia 1"), "");
    assert!(set(web(true, false), "set rateLimiter_http_info_rate 5").contains("does nothing here: info_pages = false"));
    assert!(set(web(false, true), "set sv_requestParanoia 1").contains("does nothing here: assets = false"));
}

const FILES: &str = r#"
RegisterCommand(GetCurrentResourceName() .. '-read', function(_, a)
    local f, why, code = io.open(a[1])
    print('lua', f and f:read('a') or code)
end)
RegisterCommand(GetCurrentResourceName() .. '-write', function(_, a)
    local f, why, code = io.open(a[1], 'w')
    print('wrote', f and f:write('new') and f:close() or code)
end)
"#;
const JS_FILES: &str = "RegisterCommand(GetCurrentResourceName() + '-js', (src, a) => { try { console.log('js', require('fs').readFileSync(a[0], 'utf8')); } catch (e) { console.log('js', e.code); } });";

#[test]
fn owners_open_a_resources_files_to_another() {
    let manifest = "fx_version 'cerulean'\ngame 'gta6'\nserver_scripts { 'a.lua', 'b.js' }\n";
    let mut files: Vec<(&str, &[u8])> = vec![("fxmanifest.lua", manifest.as_bytes()), ("a.lua", FILES.as_bytes()), ("b.js", JS_FILES.as_bytes())];
    files.extend([("../vault/fxmanifest.lua", manifest.as_bytes()), ("../vault/a.lua", FILES.as_bytes()), ("../vault/b.js", JS_FILES.as_bytes()), ("../vault/data.txt", b"gold")]);
    let (mut w, mut console, mut s) = setup_files("file-permission", &files, Config::default());
    let mut say = |w: &mut World, source: Source, lines: &[&str]| {
        let mut out = Vec::new();
        for l in lines {
            out.extend(console.run(source, l));
        }
        out.extend(pump(w, &mut console, &mut s, 3));
        out
    };
    say(&mut w, Source::Console, &["refresh", "ensure vault"]);
    let read = ["garage-read @vault/data.txt", "garage-js @vault/data.txt"];
    assert_eq!(say(&mut w, Source::Console, &read), ["[garage] lua\t13", "[garage] js EACCES"]);
    assert_eq!(say(&mut w, Source::Console, &["vault-read @vault/data.txt"]), ["[vault] lua\tgold"]);
    // A script can't give itself the right, with any permission.
    let refused = say(&mut w, Source::Script("garage"), &["add_filesystem_permission garage read vault"]).concat();
    assert!(refused.contains("only the operator"), "{refused}");
    say(&mut w, Source::Console, &["add_ace resource.garage command allow"]);
    say(&mut w, Source::Script("garage"), &["add_filesystem_permission garage write vault"]);
    assert_eq!(say(&mut w, Source::Console, &read), ["[garage] lua\t13", "[garage] js EACCES"]);
    // Reading doesn't include writing, writing includes reading, and neither goes the other way.
    assert_eq!(say(&mut w, Source::Console, &["add_filesystem_permission garage read vault"]), Vec::<String>::new());
    assert_eq!(say(&mut w, Source::Console, &read), ["[garage] lua\tgold", "[garage] js gold"]);
    assert_eq!(say(&mut w, Source::Console, &["garage-write @vault/data.txt"]), ["[garage] wrote\t13"]);
    assert_eq!(say(&mut w, Source::Console, &["add_filesystem_permission garage WRITE vault", "garage-write @vault/data.txt", "vault-read data.txt"]), ["[garage] wrote\ttrue", "[vault] lua\tnew"]);
    assert_eq!(say(&mut w, Source::Console, &["vault-read @garage/a.lua"]), ["[vault] lua\t13"]);
    // A restart doesn't lift it.
    let after = say(&mut w, Source::Console, &["restart garage", "garage-js @vault/data.txt"]);
    assert!(after.iter().any(|l| l == "[garage] js new"), "{after:?}");
    assert!(say(&mut w, Source::Console, &["add_filesystem_permission nobody read vault"])[0].starts_with("Warning: there is no resource nobody"));
    for wrong in ["add_filesystem_permission garage all vault", "add_filesystem_permission garage read"] {
        assert!(say(&mut w, Source::Console, &[wrong])[0].starts_with("Error: usage"));
    }
}
