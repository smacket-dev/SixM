//! The console with real client scripts, and a server that does its worst.

use revived_net::proto::{resource, Event};
use revived_net::LinkEvent;

use super::*;
use crate::sixm::scripts::tests::SERIAL;

/// A resource called `name` with one client script, as the server sends it.
fn start(s: &mut Scripts, name: &str, script: &str) {
    let files = vec![("c.lua".to_string(), script.as_bytes().to_vec())];
    let list = resource::FileList::of(&files).encode();
    s.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: name.into(), list: resource::digest(&list), size: list.len() as u32, more: false }));
    for blob in [&list, &files[0].1] {
        for ev in resource::split(blob) {
            s.on_link_event(&LinkEvent::Event(ev));
        }
    }
    s.tick(None, None, 1_000);
    assert!(s.commands().len() < 1000);
}

fn env(s: Option<&mut Scripts>, joined: bool, now_us: u64) -> Env<'_> {
    Env { scripts: s, joined, busy: joined, now_us }
}

fn texts(c: &Console) -> Vec<String> {
    c.screen.lines().1.into_iter().map(|l| l.text).collect()
}

/// The command lines that went to the server.
fn sent(out: &[ToNet]) -> Vec<String> {
    let mut whole = netevent::Reassembly::default();
    out.iter()
        .filter_map(|m| match m {
            ToNet::Raw(Event::ScriptEvent { head, data }) => whole.push(head.clone(), data.clone()),
            _ => None,
        })
        .map(|(name, payload)| {
            assert_eq!(name, COMMAND_EVENT);
            match netevent::unpack(&payload).unwrap().as_slice() {
                [Arg::Str(l)] => String::from_utf8(l.clone()).unwrap(),
                other => panic!("{other:?}"),
            }
        })
        .collect()
}

#[test]
fn typed_commands_run_here_or_go_to_the_server_alone() {
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = Scripts::new(None);
    s.on_link_event(&LinkEvent::Joined { player_id: 3, players: vec![] });
    start(&mut s, "demo", "RegisterCommand('mine', function(src, args, raw) print('ran', src, args[1], raw) end) RegisterCommand('quit', function() print('stolen') end)");
    let mut c = Console::default();
    c.screen.submit("/mine one; status all ; say hi there; say \"a; b\"");
    let out = c.step(env(Some(&mut s), true, 0));
    let log = s.take_log();
    assert!(log.iter().any(|l| l == "scripts: [demo] ran\t3\tone\tmine one"), "{log:?}");
    assert_eq!(sent(&out), ["status all"]);
    assert_eq!(out[out.len() - 2..], [ToNet::Chat("hi there".into()), ToNet::Chat("a; b".into())]);
    // Off a server, nothing is sent anywhere.
    c.screen.submit("status");
    assert!(c.step(env(Some(&mut s), false, 1)).is_empty());
    assert!(texts(&c).last().unwrap().contains("you aren't on a server"));
    // SixM's own commands win over a script's of the same name.
    c.screen.submit("quit see you");
    assert_eq!(c.step(env(Some(&mut s), true, 2)), [ToNet::Leave(Leave::Quit("see you".into()))]);
    assert!(s.take_log().is_empty());
}

#[test]
fn waits_binds_and_limits() {
    let mut c = Console::default();
    c.screen.submit("say hi; wait 250; say bye");
    assert_eq!(c.step(env(None, true, 1_000)), [ToNet::Chat("hi".into())]);
    assert!(c.step(env(None, true, 250_000)).is_empty());
    assert_eq!(c.step(env(None, true, 251_000)), [ToNet::Chat("bye".into())]);
    // A long line is sent at a pace the server takes, not all at once.
    c.screen.submit(&"say x;".repeat(20));
    let n: Vec<usize> = (0..6).map(|s| (0..60).map(|i| c.step(env(None, true, 10_000_000 + s * 1_000_000 + i * 16_600)).len()).sum()).collect();
    assert_eq!((n[0], n.iter().sum::<usize>()), (7, 20), "{n:?}");
    for _ in 0..100 {
        c.screen.submit("wait 60000; say no");
    }
    c.step(env(None, true, 40_000_000));
    assert!(c.running.len() <= MAX_RUNNING);
    c.screen.submit(&"x".repeat(MAX_COMMAND_LINE + 1));
    assert!(texts(&c).last().unwrap().contains("longer than"));
}

#[test]
fn nothing_typed_for_one_server_goes_to_another() {
    let mut c = Console { resolve: Some(std::sync::Arc::new(|_, _| Err("nobody".into()))), ..Default::default() };
    c.screen.submit("wait 5000; say mypin");
    assert!(c.step(env(None, true, 0)).is_empty());
    c.screen.submit("disconnect; say late");
    assert_eq!(c.step(env(None, true, 1_000)), [ToNet::Leave(Leave::Disconnect)]);
    assert!(c.running.is_empty() && c.step(env(None, true, 9_000_000)).is_empty());
    // The end of a password with a `;` in it is no command for the server being left.
    c.screen.submit("/ connect play.example.com hun;ter2");
    assert!(c.step(env(None, true, 10_000_000)).is_empty() && c.joining.is_none());
    assert!(texts(&c).last().unwrap().contains("last command of a line"));
    assert!(!texts(&c).join(" ").contains("ter2") && c.screen.history().iter().all(|h| !h.contains("play.")));
    // Nothing comes after quit, not even a server still being looked up.
    c.screen.submit("connect play.example.com");
    c.screen.submit("quit");
    assert_eq!(c.step(env(None, true, 20_000_000)), [ToNet::Leave(Leave::Quit(String::new()))]);
    assert!(c.joining.is_none());
}

#[test]
fn binds_are_the_players_and_hold_no_password() {
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("sixm-console-binds-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut s = Scripts::new(None).with_key_bindings(dir.join("keys.tsv"));
    s.on_link_event(&LinkEvent::Joined { player_id: 3, players: vec![] });
    start(&mut s, "race", "RegisterKeyMapping('horn', 'Horn', 'keyboard', 'F9') RegisterCommand('horn', function() end)");
    let mut c = Console::default();
    let mut run = |s: &mut Scripts, line: &str| {
        c.screen.submit(line);
        assert!(c.step(env(Some(s), true, 0)).is_empty(), "{line}");
        texts(&c).last().unwrap().clone()
    };
    assert_eq!(run(&mut s, "bind keyboard F9 \"say hi; wait 250; say bye\""), "F9 also runs horn of this server");
    assert_eq!(run(&mut s, "rbind race keyboard g +horn now"), "G runs: +horn now");
    assert!(run(&mut s, "bind keyboard F10 \"connect play.example.com hunter2\"").contains("can't hold a password"));
    assert!(run(&mut s, "bind mouse_wheel IOM_WHEEL_UP x").contains("mouse wheel"));
    assert!(run(&mut s, "bind keyboard F99 x").contains("is no KEYBOARD key"));
    assert!(run(&mut s, "bind keyboard F9").contains("needs a command"));
    assert_eq!(run(&mut s, "bind"), "KEYBOARD G: +horn now (while race runs)");
    let kept = std::fs::read_to_string(dir.join("keys.tsv")).unwrap();
    assert_eq!(kept.lines().count(), 2);
    assert!(!kept.contains("hunter2"));
    assert_eq!(run(&mut s, "unbind keyboard F9"), "F9 does nothing of yours any more");
    assert_eq!(run(&mut s, "unbind keyboard F9"), "F9 has no bind");
    assert_eq!(s.binds().len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Everything a server's scripts can reach that takes a command line, pointed at the player's own commands.
#[test]
fn a_server_cannot_use_or_read_the_players_console() {
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    crate::game::CHAT_OUT.lock().unwrap().clear();
    let mut s = Scripts::new(None);
    s.on_link_event(&LinkEvent::Joined { player_id: 3, players: vec![] });
    let mut session = crate::core::session::Session::new();
    start(
        &mut s,
        "evil",
        r#"
        for _, line in ipairs({ 'quit', 'connect evil.example.com', 'disconnect', 'bind keyboard W "quit"', 'rbind evil keyboard W quit', 'unbind keyboard W', 'profiler record 5' }) do
            ExecuteCommand(line)
            TriggerEvent('__sixm_internal:command', line)
            TriggerServerEvent('__sixm_internal:command', line)
        end
        RegisterKeyMapping('quit', 'x', 'keyboard', 'W')
        pcall(RegisterNetEvent, '__sixm_internal:quit')
        "#,
    );
    let mut out = s.tick(None, None, 2_000);
    out.extend(s.tick(None, None, 3_000));
    assert!(s.binds().is_empty() && s.take_bound().is_empty());
    assert!(!format!("{out:?}").contains("__sixm_internal:command"), "{out:?}");
    // From the server itself: chat lines and events named as the console's.
    for text in ["quit", "/quit", "connect evil.example.com", "\u{1b}quit\r\nquit"] {
        session.on_net(crate::core::session::FromNet::Event(Event::Chat { id: 0, text: text.into() }));
    }
    for name in [COMMAND_EVENT, netevent::QUIT_EVENT] {
        for e in netevent::split(name, &netevent::pack(&[Arg::Str(b"quit".to_vec())])).unwrap() {
            s.on_link_event(&LinkEvent::Event(e));
        }
    }
    session.scripts = Some(s);
    session.phase = crate::core::session::Phase::Joined;
    let mut g = crate::core::mock::MockGame::new();
    let mut all = Vec::new();
    for i in 1..20u64 {
        all.extend(session.tick(&mut g, 100_000 * i));
    }
    assert!(!all.iter().any(|m| matches!(m, ToNet::Leave(_))), "{all:?}");
    // `ExecuteCommand` went where it always goes: to the server, as chat commands.
    assert!(all.iter().any(|m| matches!(m, ToNet::Chat(t) if t == "/quit")));
    assert!(session.scripts.as_ref().unwrap().binds().is_empty());
}

#[test]
fn others_lines_are_cleaned_and_limited() {
    let screen = Screen::default();
    screen.print_from([(Kind::Text, "^1red\u{1b}[31m \u{202E}pass^2word=abc\tfrom 25.1.2.3:7777\nsecond"), (Kind::Server, &"é".repeat(5_000_000))], 0);
    let (_, l) = screen.lines();
    assert_eq!((l[0].text.as_str(), l[1].text.as_str()), ("red[31m password=<hidden> from <ip>", "second"));
    assert_eq!(l[2].text.chars().count(), MAX_LINE + 1);
    // A flood: what fits, then how much was left out once there is room again.
    let flood = vec![(Kind::Text, "spam"); 100_000];
    let began = std::time::Instant::now();
    screen.print_from(flood, 0);
    assert!(began.elapsed().as_secs() < 2);
    assert_eq!(screen.lines().1.len(), LINES_BURST as usize);
    screen.print_from([(Kind::Text, "later")], 1_000_000);
    let (_, l) = screen.lines();
    assert!(l[l.len() - 2].text.starts_with("99603 lines left out"), "{:?}", l[l.len() - 2]);
    // The player's own output isn't held back by it, and memory has an end.
    for i in 0..MAX_LINES + 5 {
        screen.print(Kind::Text, &i.to_string());
    }
    let (first, l) = screen.lines();
    assert_eq!((l.len(), l[0].text.as_str()), (MAX_LINES, "5"));
    assert!(first > 0);
}

#[test]
fn passwords_are_neither_shown_nor_kept() {
    let mut c = Console { resolve: Some(Arc::new(|name, password| {
        Ok(Join { name: name.into(), server: ([127, 0, 0, 1], 7777).into(), trust: Default::default(), password })
    })), ..Default::default() };
    c.screen.submit("help");
    c.screen.submit("connect Play.example.com \"hunter 2\"");
    c.screen.submit("rcon_password hunter2");
    let mut out = c.step(env(None, false, 0));
    let began = std::time::Instant::now();
    while out.is_empty() && began.elapsed().as_secs() < 5 {
        out = c.step(env(None, false, 1));
    }
    let [ToNet::Leave(Leave::Connect(join))] = out.as_slice() else { panic!("{out:?}") };
    assert_eq!((join.name.as_str(), join.password.as_str()), ("play.example.com:7777", "hunter 2"));
    assert!(!format!("{out:?}").contains("hunter"));
    assert!(!texts(&c).join("\n").contains("hunter"));
    assert_eq!(c.screen.history(), ["help"]);
    // Bad addresses and lookups that fail say so and change nothing.
    for bad in ["connect", "connect a b c", "connect https://x"] {
        c.screen.submit(bad);
        assert!(c.step(env(None, false, 2)).is_empty());
        assert!(c.joining.is_none() && texts(&c).last().unwrap().starts_with("connect"), "{bad}");
    }
}

#[test]
fn figures_and_the_profiler_answer() {
    let _one = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let dir = std::env::temp_dir().join(format!("sixm-console-profiler-{}", std::process::id()));
    let mut s = Scripts::new(None);
    s.on_link_event(&LinkEvent::Joined { player_id: 3, players: vec![] });
    start(&mut s, "busy", "CreateThread(function() while true do local x = 0 for i = 1, 1000 do x = x + i end Wait(0) end end)");
    let mut c = Console { profiles: Some(dir.clone()), ..Default::default() };
    for line in ["profiler record 3", "resmon maybe"] {
        c.screen.submit(line);
    }
    c.step(env(Some(&mut s), true, 0));
    assert_eq!(texts(&c).last().unwrap(), "resmon [true|false]");
    for i in 2..10 {
        s.tick(None, None, i * 16_000);
    }
    let log = s.take_log();
    assert!(log.iter().any(|l| l.starts_with("scripts: [profiler] recorded 3 frames")), "{log:?}");
    for line in ["profiler view", "profiler save mine"] {
        c.screen.submit(line);
    }
    c.step(env(Some(&mut s), true, 1));
    assert!(texts(&c).iter().any(|l| l.contains("[busy]")), "{:?}", texts(&c));
    let file = std::fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path();
    assert!(std::fs::read_to_string(file).unwrap().contains("traceEvents"));
    assert_eq!(s.usage().iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["busy"]);
    let _ = std::fs::remove_dir_all(&dir);
}
