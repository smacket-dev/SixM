//! SixM v0.3 (protocol 8): connection deferrals (FiveM's `playerConnecting`) and the join queue: progress text,
//! rejection, timeouts, script errors, handover, queue order and priority, cancellation, and older builds refused.

use super::*;
use revived_net::proto::{Message, PROTO};
use revived_server::config::perms::{Perms, RolesConfig};
use revived_server::connecting::{Stage, CONNECT_SILENT_US, FIRST_TEMP_ID};
use revived_server::console::{Console, Source};
use revived_server::scripting::Scripting;
use revived_server::LogLine;
use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::Manager;

#[test]
fn departure_counts_include_routed_bye_and_root_inactivity_once() {
    let mut w = World::new(Config::default());
    let clean = w.add(cfg("Clean", ""));
    let idle = w.add(cfg("Idle", ""));
    for _ in 0..10 {
        w.step(|_, _| Some(PlayerState::default()));
    }
    let clean_id = w.clients[clean].link.player_id().unwrap();
    assert!(w.clients[idle].link.player_id().is_some());
    assert!(w.server.set_player_bucket(clean_id, 4, w.now));
    assert_eq!(w.server.departure_counts(), (0, 0));
    let bye = w.clients[clean].link.bye();
    w.put(None, w.clients[clean].addr, bye);
    w.step(|_, _| Some(PlayerState::default()));
    assert_eq!(w.server.departure_counts(), (1, 0));
    let _ = w.server.tick(w.now + 60_000_000);
    assert_eq!(w.server.departure_counts(), (1, 1));
    let _ = w.server.tick(w.now + 61_000_000);
    assert_eq!(w.server.departure_counts(), (1, 1));
}

struct FixtureDir(std::path::PathBuf);

impl Drop for FixtureDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A server with one resource running `script`, scripts attached as main.rs does.
fn with_script(name: &str, script: &str, cfg: Config) -> (FixtureDir, World, Console<LuaRuntime>, Scripting) {
    with_scripts(name, &[("gate", "server.lua", script)], Limits::default(), cfg)
}

fn with_scripts(name: &str, scripts: &[(&str, &str, &str)], limits: Limits, cfg: Config)
    -> (FixtureDir, World, Console<LuaRuntime>, Scripting)
{
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);

    let dir = loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("sixm-joining-{name}-{}-{n}", std::process::id()));
        match std::fs::create_dir(&path) {
            Ok(()) => break FixtureDir(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("could not create joining fixture: {e}"),
        }
    };
    let root = dir.0.join("resources");
    for (resource, file, script) in scripts {
        let res = root.join(resource);
        std::fs::create_dir_all(&res).unwrap();
        std::fs::write(res.join("fxmanifest.lua"),
            format!("fx_version 'cerulean'\ngame 'gta6'\nserver_script '{file}'\n")).unwrap();
        std::fs::write(res.join(file), script).unwrap();
    }
    let m = Manager::new(&root, LuaRuntime::new(&root, limits));
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), &dir.0);
    for (resource, _, _) in scripts {
        assert_eq!(console.run(Source::Console, &format!("ensure {resource}")), [format!("started {resource}")]);
    }
    let mut w = World::new(cfg);
    let mut s = Scripting::attach(&mut w.server);
    s.pump(&mut console, &mut w.server, Some(w.now / 1000));
    (dir, w, console, s)
}

/// Steps the world as the server's main loop does; returns the log lines and the server's log.
fn run(w: &mut World, console: &mut Console<LuaRuntime>, s: &mut Scripting, steps: usize) -> (Vec<String>, Vec<LogLine>) {
    let (mut out, mut lines) = (Vec::new(), Vec::new());
    for _ in 0..steps {
        w.step(|_, _| Some(PlayerState::default()));
        for l in std::mem::take(&mut w.server.log) {
            s.player_event(console, &l);
            lines.push(l);
        }
        out.extend(s.pump(console, &mut w.server, Some(w.now / 1000)));
    }
    (out, lines)
}

fn progress(c: &Client) -> Vec<(String, u16, u16)> {
    c.events
        .iter()
        .filter_map(|e| match e {
            LinkEvent::Connecting { text, position, queued } => Some((text.clone(), *position, *queued)),
            _ => None,
        })
        .collect()
}

fn refusal(c: &Client) -> Option<(RefuseReason, String)> {
    match c.link.state() {
        LinkState::Refused { reason, text } => Some((*reason, text.clone())),
        _ => None,
    }
}

const DEFERRING: &str = r#"
AddEventHandler('playerConnecting', function(name, setKickReason, deferrals)
    local src = source
    deferrals.defer()
    Wait(0)
    deferrals.update('Hello ' .. name .. ', checking ' .. (GetPlayerIdentifierByType(src, 'sixm') or 'nothing'))
    Wait(300)
    deferrals.presentCard({ type = 'AdaptiveCard', body = { { type = 'TextBlock', text = 'Read the rules' } } })
    Wait(300)
    deferrals.handover({ rank = 'gold', visits = 3 })
    if name == 'Mallory' then
        deferrals.done('You are not on the list, ' .. name)
    else
        deferrals.done()
    end
end)
AddEventHandler('playerJoining', function(oldId)
    local data = GetPlayerHandoverData(source)
    print('joining', source, oldId, data.rank, data.visits)
end)
"#;

#[test]
fn deferrals_show_progress_then_admit_with_handover() {
    let (_dir, mut w, mut console, mut s) = with_script("admit", DEFERRING, Config::default());
    let a = w.add(cfg("Ari", ""));
    let (log, lines) = run(&mut w, &mut console, &mut s, 30);
    let id = w.clients[a].link.player_id().expect("admitted after done()");
    let texts: Vec<String> = progress(&w.clients[a]).into_iter().map(|p| p.0).collect();
    assert_eq!(texts[0], "Checking your connection...");
    assert!(texts[1].starts_with("Hello Ari, checking sixm:"), "{texts:?}");
    assert_eq!(texts[2], "Read the rules");
    let temp = lines
        .iter()
        .find_map(|l| match l {
            LogLine::Connecting { temp, .. } => Some(*temp),
            _ => None,
        })
        .unwrap();
    assert!(temp >= FIRST_TEMP_ID);
    assert!(lines.iter().any(|l| matches!(l, LogLine::Joined { temp: Some(t), .. } if *t == temp)));
    // The handover reached the server's scripts under the player's real id, and playerJoining got the old id.
    assert_eq!(log, [format!("[gate] joining\t{id}\t{temp}\tgold\t3")]);
    assert!(w.server.connecting().is_empty());
}

/// A player's client that fills in cards: answers each one with what `answer` makes of it.
fn answer_cards(w: &mut World, client: usize, seen: &mut Vec<serde_json::Value>, answer: &dyn Fn(&serde_json::Value) -> Option<String>) {
    let events: Vec<_> = w.clients[client].events.drain(..).collect();
    for e in events {
        if let LinkEvent::Card(Some((id, json))) = &e {
            let card: serde_json::Value = serde_json::from_str(json).unwrap();
            if let Some(a) = answer(&card) {
                assert!(w.clients[client].link.answer_card(*id, &a));
            }
            seen.push(card);
        }
    }
}

const CARD_LUA: &str = r#"
    AddEventHandler('playerConnecting', function(name, _, d)
        d.defer()
        Wait(0)
        local function ask(note)
            d.presentCard({ type = 'AdaptiveCard', body = {
                { type = 'TextBlock', text = note },
                { type = 'Input.Text', id = 'code', label = 'Code' },
            }, actions = { { type = 'Action.Submit', title = 'Join', id = 'go' } } }, function(data, raw)
                print('lua', data.code, data.submitId, raw)
                if data.code ~= '42' then return ask('Try again') end
                d.update('Thanks')
                Wait(100)
                d.done()
            end)
        end
        ask('Your code')
    end)
"#;
const CARD_JS: &str = r#"
    on('playerConnecting', (name, _, d) => {
        d.defer();
        setTimeout(() => {
            const ask = note => d.presentCard(JSON.stringify({ type: 'AdaptiveCard', body: [{ type: 'TextBlock', text: note }, { type: 'Container', items: [] }] }), (data, raw) => {
                console.log(`js ${data.code} ${data.submitId} ${raw}`);
                if (data.code !== '42') return ask('Try again');
                d.done();
            });
            try { d.presentCard('no card'); } catch (e) { console.log(String(e)); }
            ask('Your code');
        }, 0);
    });
"#;

#[test]
fn a_card_asks_until_the_answer_is_right_over_a_bad_line() {
    for (what, file, script) in [("lua", "server.lua", CARD_LUA), ("js", "server.js", CARD_JS)] {
        let (_dir, mut w, mut console, mut s) = with_scripts(&format!("card-{what}"), &[("gate", file, script)], Limits::default(), Config::default());
        w.loss = 0.2;
        let a = w.add(cfg("Ari", ""));
        let (mut cards, mut log) = (Vec::new(), Vec::new());
        for _ in 0..200 {
            let (l, _) = run(&mut w, &mut console, &mut s, 1);
            log.extend(l);
            answer_cards(&mut w, a, &mut cards, &|card| {
                let code = if card["body"][0]["text"] == "Try again" { "42" } else { "7" };
                Some(format!(r#"{{"code":"{code}","submitId":"go"}}"#))
            });
        }
        assert!(w.clients[a].link.player_id().is_some(), "{what}: {log:?}");
        assert_eq!(cards.len(), 2, "{what}: {cards:?}");
        assert_eq!(cards[0]["body"][0]["text"], "Your code");
        let log: Vec<&String> = log.iter().filter(|l| l.contains(r#"{"code""#)).collect();
        assert_eq!(log.len(), 2, "{what}: each answer arrives once: {log:?}");
        assert!(log[0].contains('7') && log[1].contains("42") && log[1].contains("go"), "{log:?}");
    }
}

#[test]
fn hostile_answers_reach_no_script_and_end_nothing() {
    use revived_net::proto::card::CardMsg;
    let (_dir, mut w, mut console, mut s) = with_script("card-hostile", CARD_LUA, Config { deferral_timeout_s: 10, ..Config::default() });
    let a = w.add(cfg("Mallory", ""));
    let mut cards = Vec::new();
    for _ in 0..10 {
        run(&mut w, &mut console, &mut s, 1);
        answer_cards(&mut w, a, &mut cards, &|_| None);
    }
    assert_eq!(cards.len(), 1);
    let addr = w.clients[a].addr;
    let mut n = 0u16;
    let mut send = |w: &mut World, card: u32, data: Vec<u8>| {
        n += 1;
        let p = revived_net::raw(Message::Card(CardMsg::Answer { card, n, piece: 0, pieces: 1, data }));
        w.put(None, addr, p);
    };
    for bad in [&b"not json"[..], b"[1,2]", b"7", b"\"x\"", b"{\"a\":", b"\xff\xfe", "[".repeat(900).as_bytes(), format!("{{\"a\":{}1{}}}", "[".repeat(40), "]".repeat(40)).as_bytes()] {
        send(&mut w, 1, bad.to_vec());
        let (log, _) = run(&mut w, &mut console, &mut s, 12);
        assert!(!log.iter().any(|l| l.contains("[gate] lua")), "{log:?}");
    }
    // An answer to a card that never was, and then a flood of good ones: a few reach the script, the rest are dropped.
    send(&mut w, 9, br#"{"code":"42"}"#.to_vec());
    let mut got = 0;
    for _ in 0..200 {
        send(&mut w, 1, br#"{"code":"7"}"#.to_vec());
    }
    for _ in 0..5 {
        let (log, _) = run(&mut w, &mut console, &mut s, 1);
        got += log.iter().filter(|l| l.contains("[gate] lua")).count();
    }
    assert!((1..=6).contains(&got), "{got}");
    assert!(w.clients[a].link.player_id().is_none());
    // Asking for the card again and again keeps the join alive, but not for ever.
    let start = w.now;
    while w.server.connecting().iter().any(|c| matches!(c.stage, Stage::Deferring { .. })) {
        let p = revived_net::raw(Message::Card(CardMsg::Get { card: 1, from: 0, count: 16 }));
        w.put(None, addr, p);
        run(&mut w, &mut console, &mut s, 40);
        assert!(w.now - start < 1_000_000_000, "still waiting");
    }
}

#[test]
fn a_card_too_large_or_not_a_card_is_a_script_error() {
    const SCRIPT: &str = r#"
        AddEventHandler('playerConnecting', function(name, _, d)
            d.defer()
            Wait(0)
            for _, card in ipairs({ 'x', '[]', 5, { type = 'AdaptiveCard', body = { { type = 'TextBlock', text = ('x'):rep(300000) } } } }) do
                print(pcall(d.presentCard, card))
            end
            d.presentCard({ type = 'AdaptiveCard', body = { { type = 'TextBlock', text = ('ab '):rep(50000) } } })
            Wait(3000)
            d.done('That is all')
        end)
    "#;
    let (_dir, mut w, mut console, mut s) = with_script("card-size", SCRIPT, Config::default());
    let a = w.add(cfg("Ari", ""));
    let (log, _) = run(&mut w, &mut console, &mut s, 40);
    assert_eq!(log.iter().filter(|l| l.contains("[gate] false") && l.contains("presentCard")).count(), 4, "{log:?}");
    let shown: Vec<usize> = w.clients[a].events.iter().filter_map(|e| if let LinkEvent::Card(Some((_, json))) = e { Some(json.len()) } else { None }).collect();
    assert!(shown.len() == 1 && shown[0] > 150_000, "{shown:?}");
    run(&mut w, &mut console, &mut s, 60);
    assert_eq!(refusal(&w.clients[a]), Some((RefuseReason::Rejected, "That is all".into())));
}

#[test]
fn documented_connecting_handlers_keep_order_and_removal_after_restart() {
    const SCRIPT: &str = r#"
AddEventHandler('playerConnecting', function(name) print('first', name, source) end)
local removed = AddEventHandler('playerConnecting', function() print('removed handler ran') end)
assert(removed.name == 'playerConnecting')
RegisterCommand('remove-connect-test-handler', function() RemoveEventHandler(removed) end)
AddEventHandler('playerConnecting', function(name) print('last', name, source) end)
AddEventHandler('fixtureOrdinaryEvent', function() end)
"#;

    let (_dir, mut w, mut console, mut s) = with_script("handler-order", SCRIPT, Config::default());
    let stats = |c: &Console<LuaRuntime>| c.resources.as_ref().unwrap().runtime().stats("gate").map(|s| s.handlers);
    for (index, name) in ["Ari", "Bea"].into_iter().enumerate() {
        if index == 1 {
            assert_eq!(console.run(Source::Console, "stop gate"), ["stopped gate"]);
            assert_eq!(stats(&console), None);
            assert_eq!(console.run(Source::Console, "ensure gate"), ["started gate"]);
        }
        assert_eq!(stats(&console), Some(4));
        assert!(console.run(Source::Console, "remove-connect-test-handler").is_empty());
        assert_eq!(stats(&console), Some(3));
        let client = w.add(cfg(name, ""));
        let (log, lines) = run(&mut w, &mut console, &mut s, 15);
        let temp = lines.iter().find_map(|line| match line {
            LogLine::Connecting { temp, name: joined_name, .. } if joined_name == name => Some(*temp),
            _ => None,
        }).expect("the ordinary connection check started");
        assert!(temp >= FIRST_TEMP_ID);
        assert_eq!(log, [
            format!("[gate] first\t{name}\t{temp}"),
            format!("[gate] last\t{name}\t{temp}"),
        ]);
        assert!(w.clients[client].link.player_id().is_some());
    }
}

#[test]
fn mixed_lua_and_javascript_deferrals_hold_independently() {
    const LUA: &str = r#"
        AddEventHandler('playerConnecting', function(name, _, d)
            if name ~= 'Ari' then return end
            print('lua source', source)
            d.defer()
            Wait(900)
            d.done()
        end)
    "#;
    const JS: &str = r#"
        const removed = on('playerConnecting', () => console.log('removed callback ran'));
        removeEventListener('playerConnecting', removed);
        AddEventHandler('playerConnecting', (name, _, d) => {
            if (name === 'Bea') {
                d.done('JS fixture refusal');
                return;
            }
            if (name !== 'Ari') return;
            console.log('js source ' + source);
            d.defer();
            setTimeout(() => {
                d.update('JS checked');
                d.done();
            }, 100);
        });
    "#;
    let (_dir, mut w, mut console, mut s) = with_scripts("mixed-js-lua",
        &[("gate", "server.lua", LUA), ("gate_js", "server.js", JS)], Limits::default(),
        Config { max_players: 1, queue_size: 2, ..Config::default() });
    let first = w.add(cfg("Incumbent", ""));
    run(&mut w, &mut console, &mut s, 10);
    assert!(w.clients[first].link.player_id().is_some());
    let a = w.add(cfg("Ari", ""));
    let (log, lines) = run(&mut w, &mut console, &mut s, 10);
    let temp = lines.iter().find_map(|line| match line {
        LogLine::Connecting { temp, name, .. } if name == "Ari" => Some(*temp),
        _ => None,
    }).unwrap();
    assert_eq!(log, [format!("[gate] lua source\t{temp}"), format!("[gate_js] js source {temp}")]);
    assert!(progress(&w.clients[a]).iter().any(|(text, _, _)| text == "JS checked"));
    assert!(w.server.connecting().iter().any(|p| p.temp == temp && matches!(p.stage, Stage::Deferring { .. })));
    assert_eq!(w.server.queue_depth().admissions_waiting, 0, "script checks are not waiters");
    assert!(w.clients[a].link.player_id().is_none());
    run(&mut w, &mut console, &mut s, 16);
    assert_eq!(progress(&w.clients[a]).last().map(|p| (p.1, p.2)), Some((1, 1)));
    let b = w.add(cfg("Bea", ""));
    run(&mut w, &mut console, &mut s, 10);
    assert_eq!(refusal(&w.clients[b]), Some((RefuseReason::Rejected, "JS fixture refusal".into())));
    let bye = w.clients[first].link.bye();
    w.put(None, w.clients[first].addr, bye);
    run(&mut w, &mut console, &mut s, 10);
    assert!(w.clients[a].link.player_id().is_some());
}

#[test]
fn javascript_and_lua_handover_share_one_join_and_clear_on_departure() {
    const LUA: &str = r#"
        AddEventHandler('playerConnecting', function(name, _, d)
            if name == 'With data' then
                d.handover({ shared = 'lua', luaOnly = 'kept', details = { laps = 2 } })
            end
        end)
    "#;
    const JS: &str = r#"
        on('playerConnecting', (name, _, d) => {
            if (name !== 'With data') return;
            d.defer();
            d.handover({ shared: 'first JS', jsOnly: ['ready', 7] });
            d.handover({ shared: 'final JS' });
            console.log('before admission=' + GetPlayerHandoverData(source).shared);
            setTimeout(() => d.done(), 100);
        });
        on('playerJoining', () => {
            const data = GetPlayerHandoverData(source);
            console.log('joined data=' + [data.shared, data.luaOnly, data.details?.laps,
                data.jsOnly?.[0], data.jsOnly?.[1]].map(String).join('/'));
        });
        RegisterCommand('fixture-read-handover', (_, args) => {
            console.log('previous data=' + GetPlayerHandoverData(Number(args[0])).shared);
        }, false);
    "#;
    let (_dir, mut w, mut console, mut s) = with_scripts("mixed-handover",
        &[("gate", "server.lua", LUA), ("gate_js", "server.js", JS)], Limits::default(),
        Config { max_players: 1, ..Config::default() });
    let a = w.add(cfg("With data", ""));
    let (log, _) = run(&mut w, &mut console, &mut s, 15);
    assert_eq!(log, ["[gate_js] before admission=undefined", "[gate_js] joined data=final JS/kept/2/ready/7"]);
    let id = w.clients[a].link.player_id().expect("a joined player has the admitted data");
    let bye = w.clients[a].link.bye();
    w.put(None, w.clients[a].addr, bye);
    w.deliver();
    w.clients[a].cut = true;
    run(&mut w, &mut console, &mut s, 3);
    assert_eq!(w.server.player_count(), 0);
    assert!(console.run(Source::Console, &format!("fixture-read-handover {id}")).is_empty());
    assert_eq!(run(&mut w, &mut console, &mut s, 1).0, ["[gate_js] previous data=undefined"]);
    let fresh = w.add(cfg("No data", ""));
    let (log, _) = run(&mut w, &mut console, &mut s, 12);
    assert!(w.clients[fresh].link.player_id().is_some());
    assert_eq!(log, ["[gate_js] joined data=undefined/undefined/undefined/undefined/undefined"]);
}

#[test]
fn javascript_handover_uses_the_existing_size_limit_and_error_rules() {
    const JS: &str = r#"
        on('playerConnecting', (name, _, d) => {
            d.defer();
            d.handover({ prior: 'staged' });
            const putLarge = () => d.handover({ note: 'x'.repeat(16384) });
            if (name === 'Uncaught') return putLarge();
            try { putLarge(); } catch (e) { console.log(String(e.message)); }
            d.done();
        });
        on('playerJoining', () => {
            const data = GetPlayerHandoverData(source);
            console.log('joined after limit=' + data.prior + '/' + data.note);
        });
    "#;
    let (_dir, mut w, mut console, mut s) = with_scripts("js-handover-limit", &[("gate", "server.js", JS)],
        Limits::default(), Config::default());
    let caught = w.add(cfg("Caught", ""));
    let (log, _) = run(&mut w, &mut console, &mut s, 12);
    assert!(w.clients[caught].link.player_id().is_some());
    assert_eq!(log, [
        "[gate] deferrals.handover: more than 16384 bytes of data; all of it was dropped",
        "[gate] joined after limit=undefined/undefined",
    ]);
    let uncaught = w.add(cfg("Uncaught", ""));
    let (log, _) = run(&mut w, &mut console, &mut s, 12);
    assert_eq!(refusal(&w.clients[uncaught]), Some((RefuseReason::Rejected,
        "a server script (gate) failed while checking your connection".into())));
    assert!(log.iter().any(|line| line.contains("more than 16384 bytes of data")), "{log:?}");
    assert_eq!(w.server.player_count(), 1);
}

#[test]
fn javascript_deferral_errors_and_unawaited_promises_follow_existing_refusal_rules() {
    const JS: &str = r#"
        on('fixtureOrdinaryNestedEvent', () => {
            CancelEvent();
            console.log('ordinary nested event canceled=' + WasEventCanceled());
        });
        on('playerConnecting', (name, kick, d) => {
            if (name === 'Cancel') {
                kick('JS cancel text');
                CancelEvent();
                return;
            }
            if (name === 'No hold') return Promise.resolve().then(() => emit('fixtureOrdinaryNestedEvent'));
            d.defer();
            if (name === 'Promise') return Promise.resolve().then(() => d.done());
            if (name === 'Error') throw new Error('private fixture log detail');
            if (name === 'Budget') {
                let sum = 0;
                for (let i = 0; i < 50000000; i++) sum += i;
                console.log(sum);
            }
        });
    "#;
    let limits = Limits { call: std::time::Duration::from_millis(10), ..Limits::default() };
    let (_dir, mut w, mut console, mut s) = with_scripts("js-errors", &[("gate", "server.js", JS)], limits, Config::default());
    let no_hold = w.add(cfg("No hold", ""));
    let promise = w.add(cfg("Promise", ""));
    let error = w.add(cfg("Error", ""));
    let budget = w.add(cfg("Budget", ""));
    let cancel = w.add(cfg("Cancel", ""));
    let (log, _) = run(&mut w, &mut console, &mut s, 15);
    assert!(w.clients[no_hold].link.player_id().is_some());
    for client in [promise, error, budget] {
        assert_eq!(refusal(&w.clients[client]), Some((RefuseReason::Rejected,
            "a server script (gate) failed while checking your connection".into())));
    }
    assert_eq!(refusal(&w.clients[cancel]), Some((RefuseReason::Rejected, "JS cancel text".into())));
    assert!(log.iter().any(|line| line.contains("must return synchronously")), "{log:?}");
    assert!(log.iter().any(|line| line.contains("ordinary nested event canceled=true")), "{log:?}");
    assert!(log.iter().any(|line| line.contains("private fixture log detail")), "{log:?}");
    assert!(log.iter().any(|line| line.contains("ran past its time budget")), "{log:?}");
}

#[test]
fn javascript_deferral_timers_do_not_outlive_their_join_or_resource() {
    const JS: &str = r#"
        let checks = 0;
        on('playerConnecting', (name, _, d) => {
            d.defer();
            if (name === 'Stopped') return;
            const n = ++checks;
            setTimeout(() => {
                console.log('timer ' + n);
                d.update('checked ' + n);
                d.done();
            }, n === 1 ? 700 : 1300);
        });
    "#;
    let (_dir, mut w, mut console, mut s) = with_scripts("js-end", &[("gate", "server.js", JS)], Limits::default(), Config::default());
    let old = w.add(cfg("Ari", ""));
    run(&mut w, &mut console, &mut s, 5);
    assert_eq!(w.server.connecting().len(), 1);
    let bye = w.clients[old].link.bye();
    w.put(None, w.clients[old].addr, bye);
    w.deliver(); // Deliver the ordinary Bye before suppressing later packets from the closed client.
    w.clients[old].cut = true;
    run(&mut w, &mut console, &mut s, 3);
    assert!(w.server.connecting().is_empty());
    let next = w.add(cfg("Ari", ""));
    let (log, _) = run(&mut w, &mut console, &mut s, 15);
    assert!(log.iter().any(|l| l == "[gate] timer 1"), "{log:?}");
    assert!(w.clients[next].link.player_id().is_none());
    assert!(!progress(&w.clients[next]).iter().any(|(text, _, _)| text == "checked 1"));
    let (log, _) = run(&mut w, &mut console, &mut s, 18);
    assert!(log.iter().any(|l| l == "[gate] timer 2"), "{log:?}");
    assert!(w.clients[next].link.player_id().is_some());

    let stopped = w.add(cfg("Stopped", ""));
    run(&mut w, &mut console, &mut s, 5);
    assert_eq!(w.server.connecting().len(), 1);
    assert_eq!(console.run(Source::Console, "stop gate"), ["stopped gate"]);
    run(&mut w, &mut console, &mut s, 5);
    assert_eq!(refusal(&w.clients[stopped]), Some((RefuseReason::Rejected,
        "a server script (gate) stopped while checking your connection".into())));
}

#[test]
fn a_deferral_reason_refuses_the_join() {
    let (_dir, mut w, mut console, mut s) = with_script("reject", DEFERRING, Config::default());
    let m = w.add(cfg("Mallory", ""));
    let ok = w.add(cfg("Bea", ""));
    let (log, _) = run(&mut w, &mut console, &mut s, 30);
    assert_eq!(refusal(&w.clients[m]), Some((RefuseReason::Rejected, "You are not on the list, Mallory".into())));
    assert!(w.clients[ok].link.player_id().is_some());
    assert_eq!(w.server.player_count(), 1);
    assert!(log.iter().any(|l| l.contains("refused by scripts: You are not on the list")), "{log:?}");
}

#[test]
fn cancel_event_refuses_with_the_kick_reason_and_without_one() {
    const SCRIPT: &str = r#"
AddEventHandler('playerConnecting', function(name, setKickReason)
    if name == 'Kicked' then
        setKickReason('Banned from this server')
        CancelEvent()
    elseif name == 'Bare' then
        CancelEvent()
    end
end)
"#;
    let (_dir, mut w, mut console, mut s) = with_script("cancel", SCRIPT, Config::default());
    let k = w.add(cfg("Kicked", ""));
    let b = w.add(cfg("Bare", ""));
    let ok = w.add(cfg("Fine", ""));
    run(&mut w, &mut console, &mut s, 20);
    assert_eq!(refusal(&w.clients[k]), Some((RefuseReason::Rejected, "Banned from this server".into())));
    assert_eq!(refusal(&w.clients[b]).map(|r| r.0), Some(RefuseReason::Rejected));
    // A handler that neither defers nor cancels lets the player in at once.
    assert!(w.clients[ok].link.player_id().is_some());
}

#[test]
fn a_deferral_that_never_finishes_times_out() {
    const SCRIPT: &str = r#"
AddEventHandler('playerConnecting', function(name, setKickReason, deferrals)
    deferrals.defer()
    Wait(0)
    deferrals.update('Thinking forever')
end)
"#;
    let (_dir, mut w, mut console, mut s) = with_script("timeout", SCRIPT, Config { deferral_timeout_s: 5, ..Config::default() });
    let a = w.add(cfg("Ari", ""));
    run(&mut w, &mut console, &mut s, 60);
    assert_eq!(w.server.connecting().len(), 1, "still waiting at 3 s");
    assert!(matches!(w.clients[a].link.state(), LinkState::Connecting), "the client keeps waiting while it hears progress");
    run(&mut w, &mut console, &mut s, 50);
    let (reason, text) = refusal(&w.clients[a]).expect("refused at the deadline, before the client's own 10 s timeout");
    assert_eq!(reason, RefuseReason::Rejected);
    assert!(text.contains("too long"), "{text}");
    assert!(w.server.connecting().is_empty());
    assert_eq!(w.server.player_count(), 0);
}

#[test]
fn a_script_error_during_a_deferral_refuses_at_once() {
    const SCRIPT: &str = r#"
AddEventHandler('playerConnecting', function(name, setKickReason, deferrals)
    deferrals.defer()
    Wait(100)
    local broken = nil
    broken.field = 1
end)
AddEventHandler('playerConnecting', function(name)
    -- A handler that fails without deferring only logs its error.
    if name == 'Bea' then error('not deferred, just broken') end
end)
"#;
    let (_dir, mut w, mut console, mut s) = with_script("error", SCRIPT, Config::default());
    let a = w.add(cfg("Ari", ""));
    let (log, _) = run(&mut w, &mut console, &mut s, 20);
    let (reason, text) = refusal(&w.clients[a]).expect("refused well before the deferral timeout");
    assert_eq!(reason, RefuseReason::Rejected);
    assert!(text.contains("failed while checking"), "{text}");
    assert!(log.iter().any(|l| l.contains("script error") && l.contains("attempt to index")), "{log:?}");
}

#[test]
fn a_stopped_resource_cannot_leave_a_join_waiting() {
    const SCRIPT: &str = r#"
AddEventHandler('playerConnecting', function(name, setKickReason, deferrals)
    deferrals.defer()
end)
"#;
    let (_dir, mut w, mut console, mut s) = with_script("stop", SCRIPT, Config::default());
    let a = w.add(cfg("Ari", ""));
    run(&mut w, &mut console, &mut s, 10);
    assert_eq!(w.server.connecting().len(), 1);
    console.run(Source::Console, "stop gate");
    run(&mut w, &mut console, &mut s, 5);
    assert!(refusal(&w.clients[a]).is_some_and(|r| r.1.contains("stopped")));
}

#[test]
fn the_queue_admits_in_arrival_order_and_shows_places() {
    let mut w = World::new(Config { max_players: 1, queue_size: 5, ..Config::default() });
    let first = w.add(cfg("first", ""));
    w.run(5);
    let b = w.add(cfg("b", ""));
    w.run(3);
    let c = w.add(cfg("c", ""));
    w.run(3);
    let d = w.add(cfg("d", ""));
    w.run(5);
    assert_eq!(w.server.player_count(), 1);
    assert_eq!(progress(&w.clients[b]).last().map(|p| (p.1, p.2)), Some((1, 3)));
    assert_eq!(progress(&w.clients[c]).last().map(|p| (p.1, p.2)), Some((2, 3)));
    assert_eq!(progress(&w.clients[d]).last().map(|p| (p.1, p.2)), Some((3, 3)));
    // The player in leaves: the head of the queue takes the slot and everyone moves up.
    let bye = w.clients[first].link.bye();
    let a = w.clients[first].addr;
    w.put(None, a, bye);
    w.run(3);
    assert!(w.clients[b].link.player_id().is_some());
    assert!(w.clients[c].link.player_id().is_none() && w.clients[d].link.player_id().is_none());
    assert_eq!(progress(&w.clients[c]).last().map(|p| (p.1, p.2)), Some((1, 2)));
    assert_eq!(progress(&w.clients[d]).last().map(|p| (p.1, p.2)), Some((2, 2)));
    // Queued players stay connected far past the client's 10 s silence timeout.
    w.run(300);
    assert!(matches!(w.clients[c].link.state(), LinkState::Connecting));
    assert_eq!(w.server.connecting().len(), 2);
}

#[test]
fn drain_predicate_waits_for_grandfathered_deferral_in_routed_world() {
    let cfgv = Config::parse("bucket.8 = \"Waiting\"\ndeferral_timeout = 5\n").unwrap();
    let script = "AddEventHandler('playerConnecting', function(_, _, d) d.defer() end)";
    let (_dir, mut w, mut c, mut s) = with_script("drain", script, cfgv);
    let _waiting = w.add(cfg("Waiting", ""));
    run(&mut w, &mut c, &mut s, 5);
    assert_eq!(w.server.player_count(), 0);
    assert!(w.server.connecting().iter().any(|p| matches!(p.stage, Stage::Deferring { .. })));
    assert!(!w.server.admissions_drained());
    w.server.set_admissions_paused(true);
    assert!(!w.server.admissions_drained());
    run(&mut w, &mut c, &mut s, 110);
    assert!(w.server.connecting().is_empty());
    assert_eq!(w.server.player_count(), 0);
    assert!(w.server.admissions_drained());
    w.server.set_admissions_paused(false);
    assert!(!w.server.admissions_drained());
}

#[test]
fn maintenance_pause_preserves_live_refresh_and_grandfathers_existing_waits() {
    const PAUSED: &str = "Server maintenance: new joins are paused. Try again later.";
    const SCRIPT: &str = r#"
AddEventHandler('playerConnecting', function(name, _, deferrals)
    if name == 'Waiting' then
        deferrals.defer()
        Wait(1000)
        deferrals.done()
    elseif name == 'Timeout' then
        deferrals.defer()
        Wait(0)
        deferrals.update('Waiting for operator')
    end
end)
"#;
    let mut cfgv = Config::parse("bucket.8 = \"Queued,Overflow,Waiting,Timeout,Fresh\"\n").unwrap();
    cfgv.max_players = 1;
    cfgv.queue_size = 1;
    cfgv.deferral_timeout_s = 5;
    let (_dir, mut w, mut c, mut s) = with_script("maintenance", SCRIPT, cfgv);
    let live = w.add(cfg("Live", ""));
    run(&mut w, &mut c, &mut s, 5);
    let live_id = id_of(&w.clients[live]);
    let queued = w.add(cfg("Queued", ""));
    run(&mut w, &mut c, &mut s, 5);
    assert_eq!(progress(&w.clients[queued]).last().map(|r| (r.1, r.2)), Some((1, 1)));
    let queued_temp = w.server.connecting().iter().find(|p| p.name == "Queued").unwrap().temp;
    let overflow = w.add(cfg("Overflow", ""));
    run(&mut w, &mut c, &mut s, 5);
    assert_eq!(refusal(&w.clients[overflow]).map(|r| r.0), Some(RefuseReason::Full));
    let waiting = w.add(cfg("Waiting", ""));
    let timeout = w.add(cfg("Timeout", ""));
    run(&mut w, &mut c, &mut s, 5);
    let waiting_temp = w.server.connecting().iter().find(|p| p.name == "Waiting" &&
        matches!(p.stage, Stage::Deferring { .. })).unwrap().temp;

    // A normal encoded challenge alone is not a queue place: its valid proof
    // goes in only after the pause toggles.
    let fresh = w.add(cfg("Fresh", ""));
    let addr = w.clients[fresh].addr;
    let hello = w.clients[fresh].link.poll(w.now).0.pop().unwrap();
    let encoded = |p: Packet| Packet::decode(&p.encode().unwrap()).unwrap();
    let challenge = w.server.handle(encoded(hello), addr, w.now).into_iter()
        .find(|(p, to)| *to == addr && matches!(p.msg, Message::AuthChallenge { .. })).unwrap().0;
    let proof = w.clients[fresh].link.receive(encoded(challenge), w.now).0.pop().unwrap();
    w.server.set_admissions_paused(true);
    w.put(None, addr, proof);
    w.deliver();
    assert_eq!(refusal(&w.clients[fresh]), Some((RefuseReason::Rejected, PAUSED.into())));
    assert!(!w.server.connecting().iter().any(|p| p.name == "Fresh"));
    assert!(w.server.connecting().iter().any(|p| p.temp == queued_temp && p.stage == Stage::Queued));

    let changed_port = w.add(cfg("Live", ""));
    let fresh_root = w.add(cfg("RootArrival", ""));
    let mut changed_name = cfg("Renamed", "");
    changed_name.identity = Identity::for_bot("Live");
    w.clients[live].link = ClientLink::new(changed_name);
    run(&mut w, &mut c, &mut s, 5);
    for i in [changed_port, fresh_root, live] {
        assert_eq!(refusal(&w.clients[i]), Some((RefuseReason::Rejected, PAUSED.into())));
    }
    assert!(w.server.player_names().contains(&(live_id, "Live".into())));
    assert_eq!(w.server.player_count(), 1);

    // New bucket created during the pause retains the real live socket and
    // therefore permits the normal exact authenticated refresh in that bucket.
    assert!(w.server.set_player_bucket(live_id, 71, w.now));
    w.clients[live].link = ClientLink::new(cfg("Live", ""));
    w.clients[live].events.clear();
    run(&mut w, &mut c, &mut s, 6);
    assert_eq!(w.clients[live].link.player_id(), Some(live_id));
    assert_eq!(w.server.world_of(live_id), Some(71));
    assert!(!snapshots(&w.clients[live]).is_empty());

    let bye = w.clients[live].link.bye();
    w.put(None, w.clients[live].addr, bye);
    run(&mut w, &mut c, &mut s, 30);
    assert_eq!(w.server.world_of(id_of(&w.clients[queued])), Some(8));
    assert!(w.server.connecting().iter().any(|p| p.temp == waiting_temp && p.stage == Stage::Queued));
    assert!(w.server.admissions_paused());
    run(&mut w, &mut c, &mut s, 90);
    assert!(refusal(&w.clients[timeout]).is_some_and(|(reason, text)|
        reason == RefuseReason::Rejected && text.contains("too long")));
    let bye = w.clients[queued].link.bye();
    w.put(None, w.clients[queued].addr, bye);
    run(&mut w, &mut c, &mut s, 5);
    assert_eq!(w.server.world_of(id_of(&w.clients[waiting])), Some(8));
    assert!(w.server.connecting().is_empty());

    // Using the shared console does not reach the host's private stdin command.
    assert!(c.run(Source::Console, "admissions resume").iter().any(|line| line.contains("no such command")));
    assert!(w.server.admissions_paused());
    w.server.set_admissions_paused(false);
    w.clients[fresh].link = ClientLink::new(cfg("Fresh", ""));
    run(&mut w, &mut c, &mut s, 5);
    assert_eq!(progress(&w.clients[fresh]).last().map(|r| (r.1, r.2)), Some((1, 1)));
}

#[test]
fn priority_goes_first_and_ties_keep_arrival_order() {
    let mut w = World::new(Config { max_players: 1, queue_size: 5, ..Config::default() });
    let first = w.add(cfg("first", ""));
    w.run(5);
    let mut temps = Vec::new();
    for name in ["low1", "vip1", "low2", "vip2"] {
        w.add(cfg(name, ""));
        w.run(3);
        temps.push(w.server.connecting().iter().find(|c| c.name == name).unwrap().temp);
    }
    w.server.set_connect_priority(temps[1], 10);
    w.server.set_connect_priority(temps[3], 10);
    w.run(2);
    let order: Vec<String> = w.server.connecting().into_iter().map(|c| c.name).collect();
    assert_eq!(order, ["vip1", "vip2", "low1", "low2"]);
    assert!(w.server.connecting().iter().all(|c| c.stage == Stage::Queued));
    let bye = w.clients[first].link.bye();
    let a = w.clients[first].addr;
    w.put(None, a, bye);
    w.run(3);
    assert_eq!(w.server.player_names().into_iter().map(|p| p.1).collect::<Vec<_>>(), ["vip1"]);
}

#[test]
fn priority_comes_from_ace_principals() {
    let mut perms = Perms::new(RolesConfig::default());
    perms.console("add_principal identifier.sixm:00aa group.vip");
    perms.console("add_principal group.staff group.vip");
    perms.console("add_principal name.boss group.staff");
    let table = revived_server::config::parse_priorities("group.vip = 10, group.staff = 50").unwrap();
    assert_eq!(perms.queue_priority("guest", &["sixm:00aa".into()], &table), 10);
    assert_eq!(perms.queue_priority("boss", &["sixm:0bbb".into()], &table), 50, "the highest that applies");
    assert_eq!(perms.queue_priority("nobody", &["sixm:0ccc".into()], &table), 0);
    assert!(revived_server::config::parse_priorities("vip = ten").is_err());
    let cfg = Config::parse("queue_size = 8\nqueue_priority = \"group.admin = 100\"\ndeferral_timeout = 30").unwrap();
    assert_eq!((cfg.queue_size, cfg.queue_priority.clone(), cfg.deferral_timeout_s), (8, vec![("group.admin".to_string(), 100)], 30));
    assert!(Config::parse("deferral_timeout = 1").is_err());
}

#[test]
fn leaving_the_queue_frees_the_place() {
    let mut w = World::new(Config { max_players: 1, queue_size: 5, ..Config::default() });
    w.add(cfg("first", ""));
    w.run(5);
    let gone = w.add(cfg("gone", ""));
    w.run(3);
    let quit = w.add(cfg("quit", ""));
    w.run(3);
    let stay = w.add(cfg("stay", ""));
    w.run(3);
    assert_eq!(progress(&w.clients[stay]).last().map(|p| (p.1, p.2)), Some((3, 3)));
    // One goes silent (game closed); one says Bye before it got in.
    w.clients[gone].cut = true;
    let bye = w.clients[quit].link.bye();
    let a = w.clients[quit].addr;
    w.put(None, a, bye);
    w.run(2);
    assert_eq!(progress(&w.clients[stay]).last().map(|p| (p.1, p.2)), Some((2, 2)));
    w.run((CONNECT_SILENT_US / TICK_US) as usize + 2);
    assert_eq!(progress(&w.clients[stay]).last().map(|p| (p.1, p.2)), Some((1, 1)));
    assert_eq!(w.server.connecting().len(), 1);
}

#[test]
fn a_full_queue_refuses_and_no_queue_refuses_as_before() {
    let mut w = World::new(Config { max_players: 1, queue_size: 1, ..Config::default() });
    w.add(cfg("first", ""));
    w.run(5);
    let waits = w.add(cfg("waits", ""));
    w.run(3);
    let late = w.add(cfg("late", ""));
    w.run(3);
    assert!(matches!(w.clients[waits].link.state(), LinkState::Connecting));
    let (reason, text) = refusal(&w.clients[late]).unwrap();
    assert_eq!(reason, RefuseReason::Full);
    assert!(text.contains("queue"), "{text}");

    let mut w = World::new(Config { max_players: 1, ..Config::default() });
    w.add(cfg("first", ""));
    w.run(5);
    let late = w.add(cfg("late", ""));
    w.run(3);
    assert_eq!(refusal(&w.clients[late]), Some((RefuseReason::Full, "server is full (1 players)".into())));
}

#[test]
fn the_queue_spans_routing_buckets() {
    let mut w = World::new(Config { max_players: 1, queue_size: 4, ..Config::parse("bucket.1 = \"Bea\"").unwrap() });
    w.add(cfg("Ari", ""));
    w.run(5);
    let bea = w.add(cfg("Bea", ""));
    let cy = w.add(cfg("Cy", ""));
    w.run(5);
    assert_eq!(progress(&w.clients[bea]).last().map(|p| (p.1, p.2)), Some((1, 2)));
    assert_eq!(progress(&w.clients[cy]).last().map(|p| (p.1, p.2)), Some((2, 2)));
    w.clients[0].cut = true;
    w.run((revived_server::PLAYER_TIMEOUT_US / TICK_US) as usize + 4);
    let id = w.clients[bea].link.player_id().expect("Bea, first in the queue, got the slot");
    assert_eq!(w.server.world_of(id), Some(1));
    assert!(w.clients[cy].link.player_id().is_none());
}

#[test]
fn queue_depth_counts_distinct_live_work_across_worlds_and_drains() {
    use revived_net::proto::{BagId, Value};
    use revived_server::perf::QueueDepth;

    let cfg_base = Config::parse("bucket.1 = \"Bea\"\nbucket.2 = \"Cy\"").unwrap();
    let mut w = World::new(Config { max_players: 2, queue_size: 2, ..cfg_base });
    assert_eq!(w.server.queue_depth(), QueueDepth::default());

    // Ordinary in-memory global state seeds staged replay for two new clients.
    for i in 0..32 {
        w.server.set_state(0, BagId::Global, &format!("fixture_{i}"), Some(Value::Int(i)), true).unwrap();
    }
    let ari = w.add(cfg("Ari", ""));
    let bea = w.add(cfg("Bea", ""));
    for _ in 0..12 {
        w.run(1);
        if w.clients[ari].link.player_id().is_some() && w.clients[bea].link.player_id().is_some() { break; }
    }
    let ari_id = w.clients[ari].link.player_id().expect("ordinary root admission");
    let bea_id = w.clients[bea].link.player_id().expect("ordinary routed admission");
    assert_eq!((w.server.world_of(ari_id), w.server.world_of(bea_id)), (Some(0), Some(1)));
    let busy = w.server.queue_depth();
    assert!(busy.replay_total > busy.replay_max_one && busy.replay_max_one > 0, "{busy:?}");
    assert!(busy.reliable_total > busy.reliable_max_one && busy.reliable_max_one > 0, "{busy:?}");
    assert_eq!(busy.admissions_waiting, 0);
    w.run(40);
    assert_eq!(w.server.queue_depth(), QueueDepth::default());

    assert!(w.server.tell(ari_id, "root notice".into()));
    assert!(w.server.tell(bea_id, "routed notice".into()));
    assert_eq!(w.server.queue_depth(), QueueDepth { reliable_total: 2, reliable_max_one: 1, ..Default::default() });
    w.run(8);

    let cy = w.add(cfg("Cy", ""));
    let dee = w.add(cfg("Dee", ""));
    let eli = w.add(cfg("Eli", ""));
    w.run(8);
    assert_eq!(progress(&w.clients[cy]).last().map(|p| (p.1, p.2)), Some((1, 2)));
    assert_eq!(progress(&w.clients[dee]).last().map(|p| (p.1, p.2)), Some((2, 2)));
    assert_eq!(refusal(&w.clients[eli]).map(|v| v.0), Some(RefuseReason::Full));
    assert_eq!(w.server.queue_depth().admissions_waiting, 2);

    for ci in [cy, dee] {
        let packet = w.clients[ci].link.bye();
        w.put(None, w.clients[ci].addr, packet);
        // Normal Bye still goes through encoded packet handling; this link stops afterward.
        w.deliver();
        w.clients[ci].cut = true;
    }
    w.run(8);
    assert_eq!(w.server.queue_depth(), QueueDepth::default());
}

#[test]
fn a_protocol_7_build_is_refused() {
    let mut w = World::new(Config::default());
    let hello = Packet {
        header: Default::default(),
        events: vec![],
        msg: Message::Hello { name: "old".into(), password_hash: [0; 32], version: [0, 0, 91], exe_sha256: [7; 32] },
    };
    let mut bytes = hello.encode().unwrap();
    bytes[4..6].copy_from_slice(&7u16.to_le_bytes());
    assert!(Packet::decode(&bytes).is_err(), "a protocol 7 packet is never read as a current one");
    let m = Packet::decode_mismatched(&bytes).unwrap();
    let Message::Hello { version, .. } = m.msg else { unreachable!() };
    let answer = w.server.refuse_mismatched(addr(70), m.proto, version).unwrap();
    assert_eq!(Packet::peek_proto(&answer), Ok(7), "answered in the sender's own version");
    let Message::Refuse { reason, text } = Packet::decode_mismatched(&answer).unwrap().msg else { panic!() };
    assert_eq!(reason, RefuseReason::WrongVersion);
    assert!(text.contains(&format!("protocol {PROTO}")) && text.contains("protocol 7"), "{text}");
    assert!(PROTO > 7);
}

#[test]
fn a_late_verdict_cannot_admit_before_the_next_tick() {
    let mut w = World::new(Config { deferral_timeout_s: 5, ..Config::default() });
    w.server.set_deferrals(true);
    w.add(cfg("late", ""));
    w.run(12);
    let p = w.server.connecting().pop().unwrap();
    let Stage::Deferring { deadline_us } = p.stage else { panic!("not deferring") };
    assert!(!w.server.connect_done(p.temp, Ok(()), deadline_us));
    assert_eq!(w.server.player_count(), 0);
    assert!(w.server.connecting().is_empty());
}

#[test]
fn a_slot_freed_between_ticks_skips_a_silent_waiter() {
    let mut w = World::new(Config { max_players: 1, queue_size: 2, ..Config::default() });
    let first = w.add(cfg("first", ""));
    w.run(5);
    w.add(cfg("silent", ""));
    w.run(4);
    assert_eq!(w.server.connecting().len(), 1);
    let bye = w.clients[first].link.bye();
    w.server.handle(bye, w.clients[first].addr, w.now + CONNECT_SILENT_US + 1);
    assert_eq!(w.server.player_count(), 0);
    assert!(w.server.connecting().is_empty());
}

#[test]
fn restarting_a_queued_link_keeps_one_place_and_clears_progress_on_join() {
    let mut w = World::new(Config { max_players: 1, queue_size: 2, ..Config::default() });
    let first = w.add(cfg("first", ""));
    w.run(5);
    let b = w.add(cfg("second", ""));
    w.run(5);
    w.add(cfg("third", ""));
    w.run(5);
    w.clients[b].link = ClientLink::new(cfg("second", ""));
    w.run(5);
    assert_eq!(w.server.connecting().len(), 2);
    assert_eq!(w.clients[b].link.progress().map(|p| (p.1, p.2)), Some((1, 2)));
    let bye = w.clients[first].link.bye();
    w.put(None, w.clients[first].addr, bye);
    w.run(5);
    assert!(w.clients[b].link.player_id().is_some());
    assert!(w.clients[b].link.progress().is_none());
    assert_eq!(w.server.connecting().len(), 1);
}

#[test]
fn scripted_reconnect_keeps_one_place_ahead_of_an_equal_priority_waiter() {
    let config = Config { max_players: 1, queue_size: 2, ..Config::default() };
    let (_dir, mut w, mut console, mut s) = with_script("fifo", DEFERRING, config);
    let first = w.add(cfg("first", ""));
    run(&mut w, &mut console, &mut s, 30);
    let b = w.add(cfg("second", ""));
    run(&mut w, &mut console, &mut s, 30);
    let c = w.add(cfg("third", ""));
    run(&mut w, &mut console, &mut s, 30);
    let before = w.server.connecting();
    assert_eq!(before.len(), 2);
    assert_eq!(before[0].priority, before[1].priority);
    assert_eq!((before[0].name.as_str(), before[0].position, before[1].position), ("second", 1, 2));

    w.clients[b].link = ClientLink::new(cfg("second", ""));
    run(&mut w, &mut console, &mut s, 5);
    let checking = w.server.connecting();
    assert_eq!(checking.len(), 2);
    let renewed = checking.iter().find(|p| p.name == "second").unwrap();
    assert_ne!(renewed.temp, before[0].temp);
    assert_eq!(renewed.identifiers, before[0].identifiers);
    assert!(matches!(renewed.stage, Stage::Deferring { .. }));
    assert!(checking.iter().any(|p| p.temp == before[1].temp));

    run(&mut w, &mut console, &mut s, 25);
    let after = w.server.connecting();
    assert_eq!(after.len(), 2);
    assert_eq!(after.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["second", "third"]);
    assert_eq!(after[0].temp, renewed.temp);
    assert_eq!((after[0].position, after[1].position), (1, 2));
    let bye = w.clients[first].link.bye();
    w.put(None, w.clients[first].addr, bye);
    run(&mut w, &mut console, &mut s, 5);
    assert!(w.clients[b].link.player_id().is_some());
    assert!(w.clients[c].link.player_id().is_none());
    assert_eq!(w.server.connecting().len(), 1);
}

#[test]
fn first_deferrals_enter_the_queue_in_verdict_order() {
    let mut w = World::new(Config { max_players: 1, queue_size: 2, ..Config::default() });
    w.add(cfg("first", ""));
    w.run(5);
    w.server.set_deferrals(true);
    for name in ["slow", "fast"] {
        w.add(cfg(name, ""));
        w.run(5);
    }
    let pending = w.server.connecting();
    for name in ["fast", "slow"] {
        let temp = pending.iter().find(|p| p.name == name).unwrap().temp;
        assert!(w.server.connect_done(temp, Ok(()), w.now));
    }
    let order: Vec<_> = w.server.connecting().into_iter().map(|p| p.name).collect();
    assert_eq!(order, ["fast", "slow"]);
}
