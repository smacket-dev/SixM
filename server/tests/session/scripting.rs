//! SixM v0.4: server-side Lua resources linked to a live server: state bag writes reach the server's bags,
//! accepted changes reach change handlers, joins and leaves become events, and players' chat reaches script
//! commands, with restricted ones checked against ACEs.

use super::*;
use revived_net::proto::{BagId, Value};
use revived_server::config::perms::{Perms, RolesConfig};
use revived_server::console::{Console, Source};
use revived_server::scripting::Scripting;
use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::Manager;

const SCRIPT: &str = r#"
GlobalState.motd = 'welcome'
AddEventHandler('playerJoining', function()
    local src = source
    print('joining', src, GetPlayerName(src))
end)
AddEventHandler('playerDropped', function(reason) print('dropped', source) end)
RegisterCommand('greet', function(src, args)
    Player(src).state.greeted = args[1] or 'yes'
end, false)
RegisterCommand('secret', function(src) print('secret ran', src) end, true)
AddStateBagChangeHandler('greeted', nil, function(bag, key, value)
    print('change', bag, key, value)
    ExecuteCommand('set last_greeted ' .. bag)
end)
"#;

struct FixtureDir(std::path::PathBuf);

impl Drop for FixtureDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn setup() -> (FixtureDir, World, Console<LuaRuntime>, Scripting) {
    setup_with_script(SCRIPT)
}

fn setup_with_script(script: &str) -> (FixtureDir, World, Console<LuaRuntime>, Scripting) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);

    let dir = loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("sixm-scripting-{}-{n}", std::process::id()));
        match std::fs::create_dir(&path) {
            Ok(()) => break FixtureDir(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("could not create scripting fixture: {e}"),
        }
    };
    let res = dir.0.join("resources/greet");
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(res.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n").unwrap();
    std::fs::write(res.join("server.lua"), script).unwrap();
    let root = dir.0.join("resources");
    let m = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), &dir.0);
    console.run(Source::Console, "add_ace resource.greet command.set allow");
    assert_eq!(console.run(Source::Console, "ensure greet"), ["started greet"]);
    let mut w = World::new(Config::default());
    let s = Scripting::attach(&mut w.server);
    (dir, w, console, s)
}

/// Runs the world, passes joins, leaves and chat commands to the console as the server's main loop does,
/// and returns the log.
fn run(w: &mut World, console: &mut Console<LuaRuntime>, s: &mut Scripting, steps: usize) -> Vec<String> {
    let mut out = Vec::new();
    for _ in 0..steps {
        w.step(|_, _| Some(PlayerState::default()));
        for l in std::mem::take(&mut w.server.log) {
            s.player_event(console, &l);
        }
        for c in std::mem::take(&mut w.server.commands) {
            for l in console.run(Source::Player(c.id, &c.name), &c.line) {
                w.server.tell(c.id, l.clone());
                out.push(l);
            }
        }
        out.extend(s.pump(console, &mut w.server, Some(w.now / 1000)));
    }
    out
}

#[test]
fn lua_resources_drive_state_bags_events_and_chat_commands() {
    let (_dir, mut w, mut console, mut s) = setup();
    assert!(s.pump(&mut console, &mut w.server, Some(0)).is_empty());
    assert_eq!(w.server.state(0, BagId::Global, "motd").map(|e| e.value.clone()), Some(Value::Str("welcome".into())));

    let a = w.add(cfg("Ari", ""));
    let log = run(&mut w, &mut console, &mut s, 10);
    let id = w.clients[a].link.player_id().unwrap();
    assert_eq!(log, [format!("[greet] joining\t{id}\tAri")]);

    w.clients[a].link.send_event(Event::Chat { id: 0, text: "/greet hello".into() });
    let log = run(&mut w, &mut console, &mut s, 6);
    assert_eq!(log, [format!("[greet] change\tplayer:{id}\tgreeted\thello")]);
    let entry = w.server.state(0, BagId::Player(id), "greeted").unwrap();
    assert_eq!((entry.value.clone(), entry.replicated), (Value::Str("hello".into()), true));
    assert_eq!(console.convars.value("last_greeted"), Some(format!("player:{id}").as_str()));

    // A restricted script command needs command.<name>; the chat line never reaches the script without it.
    w.clients[a].link.send_event(Event::Chat { id: 0, text: "/SECRET".into() });
    let log = run(&mut w, &mut console, &mut s, 6);
    assert_eq!(log, ["Error: access denied for command `secret` (needs command.secret)."]);
    console.run(Source::Console, "add_ace builtin.everyone command.secret allow");
    w.clients[a].link.send_event(Event::Chat { id: 0, text: "/secret".into() });
    let log = run(&mut w, &mut console, &mut s, 6);
    assert_eq!(log, [format!("[greet] secret ran\t{id}")]);
    // The console may run any of them, as source 0.
    assert!(console.run(Source::Console, "secret").is_empty());
    assert_eq!(s.pump(&mut console, &mut w.server, None), ["[greet] secret ran\t0"]);

    // Stopping the resource takes its commands away: the chat line is no longer a command (a console
    // command would have answered "no such command").
    console.run(Source::Console, "stop greet");
    assert!(s.pump(&mut console, &mut w.server, None).is_empty());
    w.clients[a].link.send_event(Event::Chat { id: 0, text: "/greet".into() });
    assert!(run(&mut w, &mut console, &mut s, 6).is_empty());
    assert!(!chat(&w.clients[a]).iter().any(|(_, t)| t.contains("no such command")));
}

#[test]
fn player_joining_fires_once_per_connection_across_restarts() {
    // A fresh server and Lua runtime each time, with the same player identity.
    for _ in 0..2 {
        let (_dir, mut w, mut console, mut s) = setup();
        assert!(s.pump(&mut console, &mut w.server, Some(0)).is_empty());

        let a = w.add(cfg("Ari", ""));
        let log = run(&mut w, &mut console, &mut s, 10);
        let id = w.clients[a].link.player_id().unwrap();
        assert_eq!(log, [format!("[greet] joining\t{id}\tAri")]);

        // Reloading a running resource must neither replay the join nor stack handlers.
        assert_eq!(console.run(Source::Console, "restart greet"), ["stopped greet", "started greet"]);
        assert!(run(&mut w, &mut console, &mut s, 10).is_empty());

        let bye = w.clients[a].link.bye();
        w.put(None, w.clients[a].addr, bye);
        w.deliver();
        assert_eq!(run(&mut w, &mut console, &mut s, 10), [format!("[greet] dropped\t{id}")]);

        let b = w.add(cfg("Ari", ""));
        let log = run(&mut w, &mut console, &mut s, 10);
        assert_eq!(w.clients[b].link.player_id(), Some(id));
        assert_eq!(log, [format!("[greet] joining\t{id}\tAri")]);
    }
}

#[test]
fn retired_player_changes_are_not_delivered_to_a_reused_slot() {
    let (_dir, mut w, mut console, mut s) = setup();
    let a = w.add(cfg("Ari", ""));
    let b = w.add(cfg("Bea", ""));
    run(&mut w, &mut console, &mut s, 10);
    let old = w.clients[a].link.player_id().unwrap();
    let other = w.clients[b].link.player_id().unwrap();
    let write = |w: &mut World, bag, value: &str| {
        w.server.set_state(0, bag, "greeted", Some(Value::Str(value.into())), true).unwrap();
    };
    write(&mut w, BagId::Player(old), "retired");
    write(&mut w, BagId::Player(other), "other");
    write(&mut w, BagId::Global, "global");
    let bye = w.clients[a].link.bye();
    w.put(None, w.clients[a].addr, bye);
    w.deliver();
    w.clients[a].cut = true;
    // Admit the replacement without pumping the pending callbacks.
    w.server.set_deferrals(false);
    let c = w.add(cfg("Cal", ""));
    for _ in 0..15 { w.step(|_, _| None); }
    assert_eq!(w.clients[c].link.player_id(), Some(old));
    write(&mut w, BagId::Player(old), "fresh");
    let log = run(&mut w, &mut console, &mut s, 4);
    let changes: Vec<_> = log.iter().filter(|line| line.starts_with("[greet] change")).map(String::as_str).collect();
    let other = format!("[greet] change\tplayer:{other}\tgreeted\tother");
    let fresh = format!("[greet] change\tplayer:{old}\tgreeted\tfresh");
    assert_eq!(changes, [other.as_str(), "[greet] change\tglobal\tgreeted\tglobal", fresh.as_str()]);
}

#[test]
fn state_and_events_survive_loss_late_join_and_resource_reload() {
    use revived_net::netevent::ClientEvents;
    use revived_net::proto::netevent::Arg;
    use revived_net::statebag::StateView;

    const TICKS: usize = 160;
    const KEY: &str = "reload_generation";
    const REQUEST: &str = "reload_probe";
    const REPLY: &str = "reload_reply";
    const SCRIPT: &str = r#"
local generation = 1
GlobalState.reload_generation = generation
RegisterNetEvent('reload_probe', function(token)
    TriggerClientEvent('reload_reply', -1, generation, token)
end)
"#;
    let summarize = |client: &Client| {
        let mut view = StateView::default();
        let mut generations = Vec::new();
        let mut replies = Vec::new();
        let mut joins = 0;
        let mut events = ClientEvents::default();
        events.register(REPLY);
        for event in &client.events {
            match event {
                LinkEvent::Joined { player_id, .. } => {
                    joins += 1;
                    view.clear();
                    view.me = Some(*player_id);
                }
                LinkEvent::Event(event) => {
                    view.apply_event(event);
                    if let Some(Value::Int(n)) = view.get(BagId::Global, KEY) {
                        if generations.last() != Some(n) {
                            generations.push(*n);
                        }
                    }
                }
                _ => {}
            }
            if let Some(reply) = events.on_link_event(event) {
                let [Arg::Int(generation), Arg::Int(token)] = reply.args.as_slice() else {
                    panic!("unexpected probe reply {:?}", reply.args);
                };
                replies.push((*generation, *token));
            }
        }
        (joins, generations, replies)
    };

    let (dir, mut w, mut console, mut scripting) = setup_with_script(SCRIPT);
    w.loss = 0.2;
    w.reorder = true;
    let first = w.add(cfg("early", ""));
    run(&mut w, &mut console, &mut scripting, TICKS);
    w.clients[first].link.trigger_server_event(REQUEST, &[Arg::Int(1)]).unwrap();
    run(&mut w, &mut console, &mut scripting, TICKS);
    assert_eq!(summarize(&w.clients[first]), (1, vec![1], vec![(1, 1)]));

    let late = w.add(cfg("late", ""));
    run(&mut w, &mut console, &mut scripting, TICKS);
    // Replicated state is replayed to the late joiner; the prior transient broadcast is not.
    assert_eq!(summarize(&w.clients[late]), (1, vec![1], vec![]));

    let second = SCRIPT.replace("local generation = 1", "local generation = 2");
    std::fs::write(dir.0.join("resources/greet/server.lua"), second).unwrap();
    assert_eq!(console.run(Source::Console, "ensure greet"), ["stopped greet", "started greet"]);
    run(&mut w, &mut console, &mut scripting, TICKS);

    for (client, token) in [(first, 2), (late, 3)] {
        w.clients[client].link.trigger_server_event(REQUEST, &[Arg::Int(token)]).unwrap();
    }
    run(&mut w, &mut console, &mut scripting, TICKS);

    for (client, mut expected) in [(first, vec![(1, 1)]), (late, vec![])] {
        expected.extend([(2, 2), (2, 3)]);
        let (joins, generations, mut replies) = summarize(&w.clients[client]);
        // The requests originate from different clients; their relative arrival order is not part of this test.
        replies.sort_unstable();
        assert_eq!((joins, generations, replies), (1, vec![1, 2], expected));
    }
    assert_eq!(w.server.player_count(), 2);
    assert_eq!(
        w.server.state(0, BagId::Global, KEY).map(|entry| (&entry.value, entry.replicated)),
        Some((&Value::Int(2), true)),
    );
}
