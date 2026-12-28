//! SixM v0.4: `resources/radio-example` as shipped, over the encoded wire: who each player's voice goes to and what it
//! sounds like there. The sound itself is tested in `crates/sixm-voice`.

use super::client_scripts::{mock, run, setup_with, Setup};
use super::*;
use revived_server::console::Source;
use sixm_lua_client::ClientScripts;

type Player = (usize, usize, ClientScripts);

fn say(st: &mut Setup, who: &Player, line: &str) {
    let id = id_of(&st.w.clients[who.0]);
    let out = st.console.run(Source::Player(id, "someone"), line);
    assert!(out.is_empty(), "{out:?}");
}

/// (the target in use, the players in the radio's and the phone's, the name of `of`'s submix) in `p`'s game.
fn voice(p: &Player, of: u8) -> (u8, Vec<u8>, Vec<u8>, String) {
    let v = p.2.voice();
    let v = v.lock();
    let players = |t: u8| v.targets.get(&t).map(|t| t.players.iter().copied().collect()).unwrap_or_default();
    let submix = v.submixes.of(of).and_then(|id| v.submixes.get(id)).map(|s| s.name.trim_start_matches("radio-example:").to_string());
    (v.target, players(1), players(2), submix.unwrap_or_default())
}

#[test]
fn a_radio_and_a_phone_choose_who_hears_and_how_it_sounds() {
    let mut st = setup_with(&[
        ("fxmanifest.lua", include_str!("../../../resources/radio-example/fxmanifest.lua")),
        ("server.lua", include_str!("../../../resources/radio-example/server.lua")),
        ("client.lua", include_str!("../../../resources/radio-example/client.lua")),
    ]);
    let mut p: Vec<Player> = ["Ari", "Bea", "Cy"].iter().map(|n| (st.w.add(cfg(n, "")), 0, ClientScripts::new(Default::default(), Box::new(mock()), None))).collect();
    let (_, logs) = run(&mut st, &mut p, 60);
    assert!(logs.iter().all(|l| *l == ["started demo"]), "{logs:?}");
    let id: Vec<u8> = p.iter().map(|p| id_of(&st.w.clients[p.0])).collect();
    let [ari, bea, cy] = id[..] else { panic!() };

    say(&mut st, &p[0], "radio 5");
    say(&mut st, &p[1], "radio 5");
    say(&mut st, &p[2], "radio 6");
    run(&mut st, &mut p, 30);
    assert_eq!(voice(&p[0], bea), (0, vec![bea], vec![], String::new()), "on the frequency, still talking to who is near");
    assert_eq!(voice(&p[2], ari), (0, vec![], vec![], String::new()));
    assert!(p[0].2.run_command("radiotalk"));
    run(&mut st, &mut p, 30);
    assert_eq!(voice(&p[0], bea), (1, vec![bea], vec![], String::new()));
    assert_eq!(voice(&p[1], ari), (0, vec![ari], vec![], "radio".into()), "Bea hears Ari through the radio");
    assert_eq!(voice(&p[2], ari).3, "", "the other frequency doesn't");

    // A call between Bea and Cy: both hear a phone. Ari's radio goes on.
    let line = format!("call {cy}");
    say(&mut st, &p[1], &line);
    run(&mut st, &mut p, 30);
    say(&mut st, &p[2], "answer");
    run(&mut st, &mut p, 30);
    assert_eq!(voice(&p[1], cy), (2, vec![ari], vec![cy], "phone".into()));
    assert_eq!(voice(&p[2], bea), (2, vec![], vec![bea], "phone".into()));
    assert_eq!(voice(&p[1], ari).3, "radio");
    say(&mut st, &p[0], &line);
    run(&mut st, &mut p, 30);
    assert_eq!(voice(&p[0], cy).2, Vec::<u8>::new(), "the line is busy");

    say(&mut st, &p[2], "hangup");
    assert!(p[0].2.run_command("radiotalk"));
    run(&mut st, &mut p, 30);
    assert_eq!(voice(&p[1], cy), (0, vec![ari], vec![], String::new()));
    assert_eq!((voice(&p[0], bea).0, voice(&p[1], ari).3), (0, String::new()));

    // Someone who leaves takes their call and their place on the frequency along.
    say(&mut st, &p[2], &format!("call {bea}"));
    run(&mut st, &mut p, 30);
    say(&mut st, &p[1], "answer");
    run(&mut st, &mut p, 30);
    assert_eq!(voice(&p[2], bea).0, 2);
    let bye = st.w.clients[p[1].0].link.bye();
    let from = st.w.clients[p[1].0].addr;
    st.w.put(None, from, bye);
    let (log, logs) = run(&mut st, &mut p, 60);
    assert_eq!(voice(&p[2], bea), (0, vec![], vec![], String::new()));
    assert_eq!(voice(&p[0], bea).1, Vec::<u8>::new());
    assert!(log.iter().chain(logs.iter().flatten()).all(|l| !l.contains("rror")), "{log:?} {logs:?}");

    st.console.run(Source::Console, "stop demo");
    run(&mut st, &mut p, 30);
    assert_eq!(voice(&p[0], cy).0, 0);
}
