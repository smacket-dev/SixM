//! SixM v0.4: latent script events (`TriggerLatentClientEvent`, `TriggerLatentServerEvent`) between server Lua and
//! client Lua over the encoded wire: large payloads under loss, the byte rate, ordinary events overtaking them,
//! progress, cancelling, leaving, restarted sessions, routing buckets and hostile senders.

use super::client_scripts::{mock, run, setup_as, setup_with, Setup};
use super::*;
use revived_net::proto::netevent::{LatentPart, EVENT_CHUNK, MAX_LATENT_PAYLOAD};
use sixm_lua::ScriptValue;
use sixm_lua_client::{ClientScripts, Limits};

const MANIFEST: &str = "fx_version 'cerulean'\ngame 'gta6'\nclient_script 'client.lua'\nserver_script 'server.lua'\n";

/// In these scripts a rate of 0 stands for full speed (a rate no connection reaches), which 0 itself no longer means.
const SERVER: &str = r#"
local FULL, last = 1000000000
AddEventHandler('t:send', function(target, bytes, bps)
    last = TriggerLatentClientEvent('t:big', target, bps == 0 and FULL or bps, bytes, string.rep('s', bytes))
end)
AddEventHandler('t:small', function() TriggerClientEvent('t:small', -1) end)
AddEventHandler('t:both', function(target)
    TriggerLatentClientEvent('t:big', target, FULL, 500, string.rep('s', 500))
    TriggerClientEvent('t:small', target)
end)
AddEventHandler('t:cancel', function() print('cancel', SixM.CancelLatentEvent(last), SixM.CancelLatentEvent(last)) end)
AddEventHandler('t:progress', function()
    local p = SixM.GetLatentEventProgress(last)
    print('progress', p and p.sent, p and p.total, p and p.players)
end)
RegisterNetEvent('t:up', function(bytes, blob) print('up', source, bytes, #blob, blob == string.rep('c', bytes)) end)
"#;

const CLIENT: &str = r#"
RegisterNetEvent('t:big', function(bytes, blob) print('big', bytes, #blob, blob == string.rep('s', bytes)) end)
RegisterNetEvent('t:small', function() print('small') end)
RegisterCommand('up', function(_, args)
    local n = tonumber(args[1])
    local bps = tonumber(args[2])
    last = TriggerLatentServerEvent('t:up', bps == 0 and 1000000000 or bps, n, string.rep('c', n))
end)
RegisterCommand('cancel', function() print('cancel', SixM.CancelLatentEvent(last)) end)
RegisterCommand('progress', function()
    local p = SixM.GetLatentEventProgress(last)
    print('progress', p and p.sent, p and p.total)
end)
"#;

type Players = Vec<(usize, usize, ClientScripts)>;

fn start(names: &[&str]) -> (Setup, Players) {
    let mut st = setup_with(&[("fxmanifest.lua", MANIFEST), ("server.lua", SERVER), ("client.lua", CLIENT)]);
    let mut players: Players = names
        .iter()
        .map(|n| (st.w.add(cfg(n, "")), 0, ClientScripts::new(Limits::default(), Box::new(mock()), None)))
        .collect();
    let (_, logs) = run(&mut st, &mut players, 60);
    assert!(logs.iter().all(|l| l == &["started demo"]), "{logs:?}");
    (st, players)
}

fn fire(st: &mut Setup, name: &str, args: &[i64]) {
    let args = args.iter().map(|i| ScriptValue::Int(*i)).collect();
    st.console.resources.as_mut().unwrap().runtime_mut().trigger_event(name, args);
}

/// Runs until client `i` or the server logs a line containing `what`; returns the simulated seconds it took.
fn until(st: &mut Setup, players: &mut Players, what: &str, max_s: f64) -> (f64, Vec<String>) {
    let t0 = st.w.now;
    let mut seen = Vec::new();
    loop {
        let (s, c) = run(st, players, 1);
        seen.extend(s);
        seen.extend(c.into_iter().flatten());
        let took = (st.w.now - t0) as f64 / 1e6;
        if seen.iter().any(|l| l.contains(what)) {
            return (took, seen);
        }
        assert!(took < max_s, "no {what:?} in {max_s} s: {seen:?}");
    }
}

#[test]
fn large_events_cross_both_ways_intact_under_loss() {
    let (mut st, mut p) = start(&["Ari"]);
    st.w.loss = 0.2;
    st.w.reorder = true;
    fire(&mut st, "t:send", &[-1, 100_000, 0]);
    assert!(p[0].2.run_command("up 60000 0"));
    let (_, seen) = until(&mut st, &mut p, "big\t100000", 120.0);
    assert!(seen.iter().any(|l| l == "[demo] big\t100000\t100000\ttrue"), "{seen:?}");
    if !seen.iter().any(|l| l.contains("up\t")) {
        until(&mut st, &mut p, "up\t", 120.0);
    }
    assert_eq!(st.w.server.script_event_stats().broken, 0);
    assert_eq!(st.w.server.script_event_stats().rate_dropped, 0);
}

#[test]
fn the_rate_is_kept_and_ordinary_events_overtake() {
    let (mut st, mut p) = start(&["Ari"]);
    fire(&mut st, "t:send", &[-1, 20_000, 4_000]);
    run(&mut st, &mut p, 10);
    fire(&mut st, "t:small", &[]);
    let (small, seen) = until(&mut st, &mut p, "small", 2.0);
    assert!(small < 0.5, "an ordinary event waits for a few chunks at most: {small}");
    assert!(!seen.iter().any(|l| l.contains("big")));
    let (rest, _) = until(&mut st, &mut p, "big\t20000\t20000\ttrue", 20.0);
    assert!((4.0..7.0).contains(&(rest + small)), "20,000 bytes at 4,000 a second: {rest}");

    assert!(p[0].2.run_command("up 20000 4000"));
    let (up, _) = until(&mut st, &mut p, "up\t", 20.0);
    assert!((4.0..7.0).contains(&up), "{up}");
}

#[test]
fn progress_counts_up_and_ends_as_nil() {
    let (mut st, mut p) = start(&["Ari", "Bea"]);
    fire(&mut st, "t:send", &[-1, 20_000, 10_000]);
    assert!(p[0].2.run_command("up 20000 10000"));
    let (mut server, mut client) = (Vec::new(), Vec::new());
    let mut players_said = Vec::new();
    for _ in 0..12 {
        fire(&mut st, "t:progress", &[]);
        p[0].2.run_command("progress");
        let (s, c) = run(&mut st, &mut p, 8);
        for (lines, to) in [(&s, &mut server), (&c[0], &mut client)] {
            for l in lines.iter().filter(|l| l.contains("progress")) {
                let f: Vec<&str> = l.split('\t').collect();
                to.push(f[1].parse::<u64>().ok());
                if f.len() > 3 {
                    players_said.push(f[3].to_string());
                }
                assert!(f[1] == "nil" || f[2].parse::<u64>().unwrap() > 20_000, "{l}");
            }
        }
    }
    for seen in [server, client] {
        let n: Vec<u64> = seen.iter().flatten().copied().collect();
        assert!(n.windows(2).all(|w| w[0] <= w[1]) && n.iter().any(|v| *v > 5_000), "{seen:?}");
        assert_eq!(*seen.last().unwrap(), None, "{seen:?}");
    }
    assert!(players_said.contains(&"2".to_string()), "both players were being sent it: {players_said:?}");
}

#[test]
fn a_cancelled_event_never_arrives_and_the_next_one_does() {
    let (mut st, mut p) = start(&["Ari"]);
    fire(&mut st, "t:send", &[1, 50_000, 5_000]);
    assert!(p[0].2.run_command("up 50000 5000"));
    run(&mut st, &mut p, 40);
    fire(&mut st, "t:cancel", &[]);
    p[0].2.run_command("cancel");
    let (s, c) = run(&mut st, &mut p, 40);
    assert!(s.contains(&"[demo] cancel\ttrue\tfalse".to_string()), "{s:?}");
    assert!(c[0].contains(&"[demo] cancel\ttrue".to_string()), "{c:?}");
    fire(&mut st, "t:send", &[1, 3_000, 0]);
    p[0].2.run_command("up 3000 0");
    let (s, c) = run(&mut st, &mut p, 500);
    assert!(c[0].iter().filter(|l| l.contains("big")).eq(["[demo] big\t3000\t3000\ttrue"]), "{c:?}");
    assert_eq!(s.iter().filter(|l| l.contains("up\t")).count(), 1, "{s:?}");
    assert_eq!(st.w.server.script_event_stats().broken, 0);
}

#[test]
fn leaving_ends_what_was_being_sent() {
    let (mut st, mut p) = start(&["Ari"]);
    fire(&mut st, "t:send", &[-1, 50_000, 2_000]);
    run(&mut st, &mut p, 20);
    assert_eq!(st.w.server.latent_progress().len(), 1);
    // The game restarts under the same identity: the new session gets none of the old event.
    st.w.clients[p[0].0].link = ClientLink::new(cfg("Ari", ""));
    run(&mut st, &mut p, 20);
    assert!(st.w.server.latent_progress().is_empty(), "a new session drops it");
    fire(&mut st, "t:progress", &[]);
    let (s, _) = run(&mut st, &mut p, 1);
    assert!(s.contains(&"[demo] progress\tnil\tnil\tnil".to_string()), "{s:?}");

    fire(&mut st, "t:send", &[-1, 50_000, 2_000]);
    run(&mut st, &mut p, 20);
    let id = id_of(&st.w.clients[p[0].0]);
    let now = st.w.now;
    st.w.server.drop_player(id, "bye", "test", now);
    assert!(st.w.server.latent_progress().is_empty(), "leaving drops it");
}

#[test]
fn a_latent_event_follows_its_player_to_another_bucket() {
    let (mut st, mut p) = start(&["Ari"]);
    fire(&mut st, "t:send", &[1, 20_000, 10_000]);
    run(&mut st, &mut p, 10);
    let now = st.w.now;
    assert!(st.w.server.set_player_bucket(id_of(&st.w.clients[p[0].0]), 3, now));
    until(&mut st, &mut p, "big\t20000\t20000\ttrue", 10.0);
}

#[test]
fn a_hostile_sender_is_held_to_its_budget_and_memory() {
    let (mut st, mut p) = start(&["Ari"]);
    let ci = p[0].0;
    let first = |id, total| Event::Latent { id, part: LatentPart::First { name: "t:up".into(), total }, data: vec![1; EVENT_CHUNK] };
    let link = &mut st.w.clients[ci].link;
    // Parts of nothing, and more open events than the server keeps.
    link.send_event(Event::Latent { id: 77, part: LatentPart::More, data: vec![1; 9] });
    for id in 0..5 {
        link.send_event(first(id, MAX_LATENT_PAYLOAD as u32));
    }
    run(&mut st, &mut p, 60);
    let s = st.w.server.script_event_stats();
    assert_eq!((s.received, s.broken), (0, 4), "four events past the memory limit; a stray part is only ignored");
    // An ordinary event still gets through.
    assert!(p[0].2.run_command("up 10 0"));
    st.w.clients[ci].link.trigger_server_event("t:up", &[revived_net::proto::netevent::Arg::Int(0), revived_net::proto::netevent::Arg::Str(vec![])]).unwrap();
    until(&mut st, &mut p, "up\t", 5.0);
}

#[test]
fn many_small_latent_events_stay_inside_the_senders_event_budget() {
    let (mut st, mut p) = start(&["Ari"]);
    let n = sixm_lua_client::MAX_LATENT_EVENTS;
    for _ in 0..n {
        assert!(p[0].2.run_command("up 10 0"));
    }
    let (s, _) = run(&mut st, &mut p, 400);
    assert_eq!(s.iter().filter(|l| l.contains("up\t")).count(), n);
    assert_eq!(st.w.server.script_event_stats().rate_dropped, 0, "an honest client is never flagged");
    assert!(st.w.server.take_cheats().is_empty());
}

/// Part of a latent event of `total` bytes, handed straight to client `ci`'s connection.
fn open_latent(st: &mut Setup, ci: usize, id: u32, parts: usize, total: usize) {
    for i in 0..parts {
        let part = if i == 0 { LatentPart::First { name: "t:up".into(), total: total as u32 } } else { LatentPart::More };
        st.w.clients[ci].link.send_event(Event::Latent { id, part, data: vec![1; EVENT_CHUNK] });
    }
}

#[test]
fn an_event_that_stops_coming_is_forgotten_without_a_flag() {
    let (mut st, mut p) = start(&["Ari"]);
    open_latent(&mut st, p[0].0, 7, 3, 100_000);
    run(&mut st, &mut p, 40);
    assert!(st.w.server.latent_held() >= 3 * EVENT_CHUNK);
    run(&mut st, &mut p, 50 * 20);
    assert!(st.w.server.latent_held() > 0, "50 s may be a bad connection");
    run(&mut st, &mut p, 12 * 20);
    assert_eq!(st.w.server.latent_held(), 0);
    assert_eq!(st.w.server.script_event_stats().broken, 1);
    assert!(st.w.server.take_cheats().is_empty(), "a stalled game is no cheat");
}

#[test]
fn all_players_together_are_held_to_a_memory_limit() {
    let (mut st, mut p) = start(&["Ari", "Bea"]);
    let (ari, bea) = (p[0].0, p[1].0);
    let now = st.w.now;
    assert!(st.w.server.set_player_bucket(id_of(&st.w.clients[bea]), 3, now));
    run(&mut st, &mut p, 20);
    st.w.server.latent_memory = 20_000;
    open_latent(&mut st, ari, 1, 4, 100_000);
    open_latent(&mut st, bea, 1, 20, 100_000);
    run(&mut st, &mut p, 40);
    let held = st.w.server.latent_held();
    assert!((20 * EVENT_CHUNK..=20_000).contains(&held), "both fit: {held}");
    // Bea, in another routing bucket, holds the most and loses it. Ari's event goes on.
    open_latent(&mut st, ari, 2, 20, 100_000);
    run(&mut st, &mut p, 60);
    let held = st.w.server.latent_held();
    assert!((4 * EVENT_CHUNK..=20_000).contains(&held), "{held}");
    let s = st.w.server.script_event_stats();
    assert!(s.rate_dropped >= 1 && s.broken == 0, "{s:?}");
    assert!(st.w.server.take_cheats().is_empty(), "the server's limit is not the player's fault");
}

#[test]
fn small_events_pass_slow_large_ones_on_the_wire() {
    let (mut st, mut p) = start(&["Ari"]);
    for _ in 0..3 {
        assert!(p[0].2.run_command("up 4000000 1000"));
        fire(&mut st, "t:send", &[-1, 4_000_000, 1_000]);
    }
    run(&mut st, &mut p, 40);
    assert!(p[0].2.run_command("up 3000 0"));
    fire(&mut st, "t:send", &[-1, 3_000, 0]);
    let (s, c) = run(&mut st, &mut p, 60);
    assert!(s.iter().any(|l| l.contains("up\t")), "{s:?}");
    assert!(c[0].iter().any(|l| l.contains("big\t3000")), "{c:?}");
    assert_eq!(st.w.server.script_event_stats().broken, 0);
}

/// Joining and moving buckets queue a backlog of world state; latent events wait behind it.
#[test]
fn a_latent_event_does_not_hold_up_a_joining_or_moving_player() {
    let (mut st, mut p) = start(&["Ari"]);
    // A latent event sent the moment a player joins: its client scripts still come first and get it.
    let bea = st.w.add(cfg("Bea", ""));
    p.push((bea, 0, ClientScripts::new(Limits::default(), Box::new(mock()), None)));
    while st.w.clients[bea].link.player_id().is_none() {
        run(&mut st, &mut p, 1);
    }
    let id = i64::from(id_of(&st.w.clients[bea]));
    fire(&mut st, "t:send", &[id, 100_000, 0]);
    let (_, seen) = until(&mut st, &mut p, "big\t100000", 30.0);
    let at = |what: &str| seen.iter().position(|l| l.contains(what)).unwrap();
    assert!(at("started demo") < at("big\t"), "{seen:?}");

    // A bucket with much state: the mover has it long before the latent event ends.
    for i in 0..60 {
        st.w.server.set_state(3, revived_net::proto::BagId::Global, &format!("k{i}"), Some(revived_net::proto::Value::Int(i)), true).unwrap();
    }
    let ari = p[0].0;
    run(&mut st, &mut p, 60);
    let ari_id = id_of(&st.w.clients[ari]);
    fire(&mut st, "t:send", &[i64::from(ari_id), 2_000_000, 0]);
    run(&mut st, &mut p, 5);
    let (now, before) = (st.w.now, st.w.clients[ari].events.len());
    assert!(st.w.server.set_player_bucket(ari_id, 3, now));
    run(&mut st, &mut p, 40);
    let got = |st: &Setup| st.w.clients[ari].events[before..].iter().filter(|e| matches!(e, LinkEvent::Event(Event::StateSet { key, .. }) if key == "k59")).count();
    assert!(got(&st) > 0, "the new bucket's state came within 2 s");
    assert_eq!(st.w.server.latent_progress().len(), 1, "and the latent event is still going");
}

/// What client `ci` got since its event `from`: the places of the events `what` picks.
fn places(st: &Setup, ci: usize, from: usize, what: impl Fn(&Event) -> bool) -> Vec<usize> {
    st.w.clients[ci].events[from..].iter().enumerate().filter(|(_, e)| matches!(e, LinkEvent::Event(ev) if what(ev))).map(|(i, _)| i).collect()
}

/// A latent event may name an entity or state of the world a player just entered, so that comes first.
#[test]
fn after_a_move_a_latent_event_waits_for_the_new_world() {
    for loss in [0.0, 0.3] {
        let (mut st, mut p) = start(&["Ari"]);
        for i in 0..60 {
            st.w.server.set_state(3, revived_net::proto::BagId::Global, &format!("k{i}"), Some(revived_net::proto::Value::Int(i)), true).unwrap();
        }
        run(&mut st, &mut p, 40);
        let ci = p[0].0;
        let id = id_of(&st.w.clients[ci]);
        st.w.loss = loss;
        let (now, from) = (st.w.now, st.w.clients[ci].events.len());
        assert!(st.w.server.set_player_bucket(id, 3, now));
        fire(&mut st, "t:send", &[i64::from(id), 500, 0]);
        until(&mut st, &mut p, "big\t500", 60.0);
        let state = places(&st, ci, from, |e| matches!(e, Event::StateSet { key, .. } if key.starts_with('k')));
        let latent = places(&st, ci, from, |e| matches!(e, Event::Latent { .. }));
        assert_eq!((state.len(), latent.len()), (60, 1));
        assert!(state.last() < latent.first(), "loss {loss}: {state:?} {latent:?}");
    }
}

/// Documented in docs/sixm/scripting.md: the two kinds of event keep no order between them.
#[test]
fn an_ordinary_event_does_not_wait_for_a_latent_one_sent_before_it() {
    let (mut st, mut p) = start(&["Ari"]);
    fire(&mut st, "t:both", &[-1]);
    let (_, seen) = until(&mut st, &mut p, "big\t500", 5.0);
    let at = |what: &str| seen.iter().position(|l| l.contains(what)).unwrap();
    assert!(at("small") < at("big\t"), "{seen:?}");
}

#[test]
fn a_download_and_latent_events_share_the_slowest_line() {
    // 16 KiB/s: not one packet a tick, so every one is the odd one.
    let client = format!("{CLIENT}\n--{}", "x".repeat(400_000));
    let files = [("fxmanifest.lua", MANIFEST), ("server.lua", SERVER), ("client.lua", client.as_str())];
    let mut st = setup_as(&files, Config { download_rate: 16, ..Config::default() });
    let ci = st.w.add(cfg("Ari", ""));
    let mut p: Players = vec![(ci, 0, ClientScripts::new(Limits::default(), Box::new(mock()), None))];
    run(&mut st, &mut p, 40);
    fire(&mut st, "t:send", &[-1, 1_000_000, 0]);
    let from = st.w.clients[ci].events.len();
    run(&mut st, &mut p, 200);
    let latent = places(&st, ci, from, |e| matches!(e, Event::Latent { .. })).len();
    let download = places(&st, ci, from, |e| matches!(e, Event::ResourceData { .. })).len();
    assert!(latent > 40 && download > 40 && latent.abs_diff(download) < 15, "{latent} latent parts, {download} of the download");
}

#[test]
fn leaving_or_cancelling_at_full_speed_leaves_nothing_behind() {
    let (mut st, mut p) = start(&["Ari", "Bea"]);
    let ari = p[0].0;
    let id = id_of(&st.w.clients[ari]);
    // Cancelled with parts on their way.
    fire(&mut st, "t:send", &[-1, 1_000_000, 0]);
    run(&mut st, &mut p, 20);
    fire(&mut st, "t:cancel", &[]);
    let (_, c) = run(&mut st, &mut p, 100);
    assert!(c.iter().flatten().all(|l| !l.contains("big")), "{c:?}");
    // One leaves in the middle; the other gets it all.
    fire(&mut st, "t:send", &[-1, 1_000_000, 0]);
    run(&mut st, &mut p, 20);
    let now = st.w.now;
    st.w.server.drop_player(id, "bye", "test", now);
    st.w.clients[ari].cut = true;
    until(&mut st, &mut p, "big\t1000000\t1000000\ttrue", 30.0);
    assert!(st.w.server.latent_progress().is_empty());
    // It comes back in a new session, which starts from nothing.
    st.w.clients[ari].cut = false;
    st.w.clients[ari].link = ClientLink::new(cfg("Ari", ""));
    p[0].2 = ClientScripts::new(Limits::default(), Box::new(mock()), None);
    run(&mut st, &mut p, 60);
    let id = i64::from(id_of(&st.w.clients[ari]));
    fire(&mut st, "t:send", &[id, 100_000, 0]);
    until(&mut st, &mut p, "big\t100000\t100000\ttrue", 10.0);
    assert_eq!(st.w.server.script_event_stats().broken, 0);
}

/// The session client `ci` is in, as its packets say.
fn session_of(st: &mut Setup, ci: usize) -> u32 {
    let now = st.w.now;
    st.w.clients[ci].link.send_state(PlayerState::default(), now).unwrap().header.session
}

/// Packets of a session that is over may still arrive after the player reconnected.
#[test]
fn bulk_packets_of_an_old_session_are_ignored() {
    use revived_net::proto::{Header, Message};
    let (mut st, mut p) = start(&["Ari"]);
    let ci = p[0].0;
    let old = session_of(&mut st, ci);
    st.w.clients[ci].link = ClientLink::new(cfg("Ari", ""));
    p[0].2 = ClientScripts::new(Limits::default(), Box::new(mock()), None);
    run(&mut st, &mut p, 60);
    let new = session_of(&mut st, ci);
    assert_ne!(old, new);
    let id = i64::from(id_of(&st.w.clients[ci]));
    fire(&mut st, "t:send", &[id, 1_000_000, 0]);
    assert!(p[0].2.run_command("up 100000 0"));
    let (at, server) = (st.w.clients[ci].addr, addr(999));
    let (mut up, mut big) = (false, false);
    for _ in 0..400 {
        // Garbage for whatever segment comes next, and acks of everything.
        for seq in 0..64 {
            let raw = |msg| Packet { header: Header { session: old, ..Default::default() }, events: vec![], msg };
            for msg in [Message::Bulk { seq: seq * 16, data: vec![0xff; 40] }, Message::BulkAck { next: seq * 16, sack: [0xff; 64] }] {
                st.w.wire.push((None, at, raw(msg.clone())));
                st.w.wire.push((Some(ci), server, raw(msg)));
            }
        }
        let (s, c) = run(&mut st, &mut p, 1);
        up |= s.iter().any(|l| l.contains("up\t") && l.ends_with("100000\ttrue"));
        big |= c[0].iter().any(|l| l.contains("big\t1000000\t1000000\ttrue"));
    }
    assert!(up && big, "up {up}, down {big}");
    assert!(st.w.server.take_cheats().is_empty());
}

#[test]
fn bulk_data_that_makes_no_sense_is_flagged_once_a_tick() {
    use revived_net::proto::{Header, Message};
    let (mut st, mut p) = start(&["Ari"]);
    let ci = p[0].0;
    let session = session_of(&mut st, ci);
    for seq in 0..20 {
        let p = Packet { header: Header { session, ..Default::default() }, events: vec![], msg: Message::Bulk { seq, data: vec![0xff; 40] } };
        st.w.wire.push((None, st.w.clients[ci].addr, p));
    }
    run(&mut st, &mut p, 1);
    let found = st.w.server.take_cheats();
    assert_eq!(found.len(), 1, "{found:?}");
    run(&mut st, &mut p, 20);
    assert!(st.w.server.take_cheats().is_empty());
}
