//! SixM v0.5 (protocol 19): the client mod policy at join: allowed, warned and refused mods, over the encoded wire.

use super::*;
use revived_net::proto::mods::ModEntry;
use revived_net::proto::{Message, PROTO};
use revived_server::connecting::Stage;
use revived_server::LogLine;

fn m(name: &str, h: u8) -> ModEntry {
    ModEntry { name: name.into(), sha256: [h; 32] }
}

fn world(conf: &str) -> World {
    World::new(Config::parse(conf).unwrap())
}

fn join(w: &mut World, name: &str, mods: Vec<ModEntry>) -> usize {
    let c = w.add(cfg(name, ""));
    assert!(w.clients[c].link.set_mods(mods).is_empty(), "nothing is sent before a server asks");
    c
}

fn run(w: &mut World, steps: usize) {
    for _ in 0..steps {
        w.step(|_, _| Some(PlayerState::default()));
    }
}

fn refusal(w: &World, c: usize) -> Option<(RefuseReason, String)> {
    match w.clients[c].link.state() {
        LinkState::Refused { reason, text } => Some((*reason, text.clone())),
        _ => None,
    }
}

fn joined(w: &World, c: usize) -> bool {
    w.clients[c].link.player_id().is_some()
}

fn warnings(w: &World, c: usize) -> Vec<String> {
    w.clients[c]
        .events
        .iter()
        .filter_map(|e| match e {
            LinkEvent::Event(Event::Chat { id: 0, text }) if text.starts_with("Warning:") => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn mod_lines(w: &World) -> Vec<String> {
    w.server.log.iter().filter_map(|l| if let LogLine::Mods { name, mods, .. } = l { Some(format!("{name}: {mods}")) } else { None }).collect()
}

const LEVELS: &str = "mods_allow = \"hud.dll\"\nmods_warn = \"shader*.dll\"\nmods_refuse = \"trainer*.asi\"\n";

#[test]
fn allowed_mods_join_warned_ones_hear_why_and_refused_ones_stay_out() {
    let mut w = world(LEVELS);
    let ok = join(&mut w, "Ok", vec![m("hud.dll", 1), m("unlisted.dll", 2)]);
    let none = join(&mut w, "None", vec![]);
    let warned = join(&mut w, "Warned", vec![m("ShaderPack.dll", 3)]);
    let refused = join(&mut w, "Refused", vec![m("hud.dll", 1), m("Trainer2.asi", 4), m("shader.dll", 3)]);
    run(&mut w, 40);
    assert!(joined(&w, ok) && joined(&w, none) && joined(&w, warned));
    assert_eq!((warnings(&w, ok).len(), warnings(&w, none).len()), (0, 0));
    assert_eq!(warnings(&w, warned), ["Warning: this server advises against your mod ShaderPack.dll."]);
    assert_eq!(
        refusal(&w, refused),
        Some((RefuseReason::Rejected, "This server doesn't allow your mod Trainer2.asi. Take it out of your game's mods folder and restart the game.".into()))
    );
    assert_eq!(w.server.player_count(), 3);
    assert!(w.server.connecting().is_empty());
    let log = mod_lines(&w);
    assert!(log.iter().any(|l| l.starts_with("Refused: refused Trainer2.asi sha256:0404")), "{log:?}");
    // The refused join never reached scripts.
    assert!(!w.server.log.iter().any(|l| matches!(l, LogLine::Connecting { name, .. } if name == "Refused")));
}

#[test]
fn a_default_of_refuse_lets_in_only_listed_files_by_checksum() {
    let mut w = world(&format!("mods_default = \"refuse\"\nmods_allow = \"sha256:{}\"\n", "07".repeat(32)));
    let good = join(&mut w, "Good", vec![m("renamed.dll", 7)]);
    let bad = join(&mut w, "Bad", vec![m("renamed.dll", 8)]);
    run(&mut w, 40);
    assert!(joined(&w, good));
    assert!(refusal(&w, bad).unwrap().1.contains("renamed.dll"));
}

#[test]
fn without_a_policy_nobody_is_asked() {
    let mut w = world("mods_allow = \"hud.dll\"\n");
    let c = w.add(cfg("Quiet", "")); // never says its mods
    run(&mut w, 20);
    assert!(joined(&w, c));
    assert!(!w.clients[c].events.contains(&LinkEvent::ModsWanted));
    assert!(mod_lines(&w).is_empty());
}

#[test]
fn a_long_report_survives_loss_and_reordering() {
    for seed in 1..=8 {
        let mut w = world(LEVELS);
        (w.loss, w.reorder, w.rng) = (0.3, true, seed * 7919);
        let many: Vec<_> = (0..50).map(|i| m(&format!("mod{i}.dll"), 1)).collect();
        let ok = join(&mut w, "Ok", many.clone());
        let bad = join(&mut w, "Bad", many.into_iter().chain([m("trainer.asi", 2)]).collect());
        run(&mut w, 400);
        assert!(joined(&w, ok), "seed {seed}");
        assert!(refusal(&w, bad).is_some_and(|r| r.1.contains("trainer.asi")), "seed {seed}: {:?}", w.clients[bad].link.state());
    }
}

#[test]
fn a_lost_refusal_is_said_again_with_routing_buckets() {
    let mut w = world(&format!("{LEVELS}bucket.2 = \"Bea\"\n"));
    let mut again = ClientLink::new(cfg("Bea", ""));
    again.set_mods(vec![m("trainer.asi", 4)]);
    // A client that heard everything but the refusal keeps resending its proof.
    let to = addr(50);
    let mut proof = None;
    let mut inbox = w.server.handle(again.poll(w.now).0.remove(0), to, w.now);
    while let Some((p, _)) = inbox.pop() {
        if matches!(p.msg, Message::Refuse { .. }) {
            break;
        }
        for q in again.receive(p, w.now).0 {
            if matches!(q.msg, Message::AuthProof { .. }) {
                proof = Some(q.clone());
            }
            inbox.extend(w.server.handle(q, to, w.now));
        }
    }
    let answer = w.server.handle(proof.expect("a proof was sent"), to, w.now);
    assert!(answer.iter().any(|(p, _)| matches!(&p.msg, Message::Refuse { text, .. } if text.contains("trainer.asi"))), "{answer:?}");
}

#[test]
fn a_game_that_never_answers_is_refused_in_time_and_a_slow_one_is_not() {
    let mut w = world(LEVELS);
    let silent = w.add(cfg("Silent", ""));
    let slow = w.add(cfg("Slow", ""));
    run(&mut w, 400); // 20 s
    assert!(w.clients[silent].events.contains(&LinkEvent::ModsWanted));
    let waiting = w.server.connecting();
    assert!(waiting.len() == 2 && waiting.iter().all(|p| matches!(p.stage, Stage::Mods { .. })));
    let from = w.clients[slow].addr;
    for p in w.clients[slow].link.set_mods(vec![m("hud.dll", 1)]) {
        w.put(None, from, p); // the request is waiting: answered at once
    }
    run(&mut w, 4);
    assert!(joined(&w, slow));
    run(&mut w, 240); // past 30 s
    let (reason, text) = refusal(&w, silent).expect("timed out");
    assert!(reason == RefuseReason::Rejected && text.contains("too long to report its mods"), "{text}");
}

#[test]
fn reports_nobody_asked_for_are_ignored() {
    let mut w = world(LEVELS);
    let c = w.add(cfg("Waiting", ""));
    run(&mut w, 10);
    let from = w.clients[c].addr;
    let forged = |nonce| revived_net::raw(Message::ModsReport { nonce, total: 0, part: 0, mods: vec![] });
    assert!(w.server.handle(forged([9; 32]), from, w.now).is_empty(), "another join's nonce");
    assert!(w.server.handle(forged([9; 32]), addr(77), w.now).is_empty(), "an address that isn't joining");
    assert!(!joined(&w, c) && w.server.connecting().len() == 1);
}

#[test]
fn a_restarted_game_at_the_same_address_is_checked_again() {
    let mut w = world(LEVELS);
    let c = join(&mut w, "Ari", vec![]);
    run(&mut w, 20);
    assert!(joined(&w, c));
    w.clients[c].link = ClientLink::new(cfg("Ari", ""));
    w.clients[c].link.set_mods(vec![m("trainer.asi", 4)]);
    run(&mut w, 40);
    assert!(refusal(&w, c).is_some_and(|r| r.1.contains("trainer.asi")), "{:?}", w.clients[c].link.state());
    assert_eq!(w.server.player_count(), 0);
}

#[test]
fn routing_buckets_and_the_queue_follow_the_check() {
    let mut w = world(&format!("{LEVELS}bucket.2 = \"Bea\"\nmax_players = 1\nqueue_size = 4\n"));
    let a = join(&mut w, "Ari", vec![]);
    run(&mut w, 20);
    let bad = join(&mut w, "Bea", vec![m("trainer.asi", 4)]);
    let cy = join(&mut w, "Cy", vec![m("shader.dll", 4)]);
    run(&mut w, 40);
    assert!(joined(&w, a));
    assert!(refusal(&w, bad).is_some(), "refused in its own bucket, not queued");
    assert_eq!(w.server.connecting().iter().map(|p| (p.name.as_str(), p.position)).collect::<Vec<_>>(), [("Cy", 1)]);
    let (addr, bye) = (w.clients[a].addr, w.clients[a].link.bye());
    w.put(None, addr, bye);
    run(&mut w, 40);
    assert!(joined(&w, cy));
    assert_eq!(warnings(&w, cy).len(), 1, "the warning waits for the join");
}

#[test]
fn config_errors_name_the_key() {
    let e = |t: &str| Config::parse(t).unwrap_err().to_string();
    assert!(e("mods_default = \"ban\"").contains("mods_default"));
    assert!(e("mods_refuse = \"sha256:zz\"").contains("mods_refuse"));
    assert!(e("mods_allow = \"a.dll\"\nmods_warn = \"A.DLL\"").contains("two lists"));
}

#[test]
fn builds_without_mod_reports_are_refused() {
    assert!(PROTO >= 19);
    let mut w = world(LEVELS);
    let answer = w.server.refuse_mismatched(addr(60), 18, [0, 0, 91]).unwrap();
    let Message::Refuse { reason, text } = Packet::decode_mismatched(&answer).unwrap().msg else { panic!() };
    assert!(reason == RefuseReason::WrongVersion && text.contains("protocol 18"), "{text}");
}

#[test]
fn a_name_cut_on_the_wire_still_matches_its_ending() {
    let mut w = world("mods_refuse = \"*.asi\"\n");
    let long = join(&mut w, "Long", vec![m(&("x".repeat(120) + ".asi"), 1)]);
    let fine = join(&mut w, "Fine", vec![m(&("x".repeat(120) + ".dll"), 1)]);
    run(&mut w, 40);
    assert!(refusal(&w, long).is_some_and(|r| r.1.contains("...") && r.1.contains(".asi")));
    assert!(joined(&w, fine));
}

#[test]
fn one_host_cannot_hold_every_place_while_its_mods_are_checked() {
    use revived_server::connecting::MAX_CHECKING_PER_HOST;
    let mut w = world(LEVELS);
    let silent: Vec<_> = (0..MAX_CHECKING_PER_HOST).map(|i| w.add(cfg(&format!("Silent{i}"), ""))).collect();
    run(&mut w, 10);
    assert_eq!(w.server.connecting().len(), silent.len());
    let over = join(&mut w, "Over", vec![]);
    let elsewhere = join(&mut w, "Elsewhere", vec![]);
    w.clients[elsewhere].addr = "127.0.0.2:40000".parse().unwrap();
    run(&mut w, 20);
    assert!(refusal(&w, over).is_some_and(|r| r.0 == RefuseReason::Full && r.1.contains("your network")));
    assert!(joined(&w, elsewhere), "another host isn't affected");
    // Once one of them answers there is room again.
    let from = w.clients[silent[0]].addr;
    for p in w.clients[silent[0]].link.set_mods(vec![]) {
        w.put(None, from, p);
    }
    let next = join(&mut w, "Next", vec![]);
    run(&mut w, 20);
    assert!(joined(&w, silent[0]) && joined(&w, next));
}
