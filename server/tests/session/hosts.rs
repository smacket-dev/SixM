//! SixM (protocol 29): VODKA and larp players in one session over the encoded wire, and `sixm_allowedHosts`.

use super::*;
use revived_net::proto::host::{host_features, HostInfo};
use revived_net::proto::{hit_flags, Message, VehicleState, PROTO};
use revived_server::config::perms::{Perms, RolesConfig};
use revived_server::console::{Console, Source};
use revived_server::LogLine;

fn vodka() -> HostInfo {
    HostInfo::new("vodka", "0.8.1", "1.0.2.1", host_features::ADDONS)
}

fn larp() -> HostInfo {
    HostInfo::new("larp", "1.3.1", "1.0.2.1", 0)
}

fn on(name: &str, game_host: HostInfo) -> ClientConfig {
    ClientConfig { game_host, ..cfg(name, "") }
}

fn console(w: &mut World) -> Console<sixm_resources::NoRuntime> {
    let c = Console::new(Perms::new(RolesConfig::default()), None, ".");
    w.server.set_access(c.access.clone());
    c
}

fn refusal(w: &World, c: usize) -> Option<(RefuseReason, String)> {
    match w.clients[c].link.state() {
        LinkState::Refused { reason, text } => Some((*reason, text.clone())),
        _ => None,
    }
}

/// Passes joins and leaves to the console, as the server program does.
fn follow(w: &mut World, console: &mut Console<sixm_resources::NoRuntime>) {
    for l in w.server.log.drain(..) {
        match l {
            LogLine::Joined { id, name, addr, identifiers, game_host, .. } => console.joined(id, &name, &addr.to_string(), &identifiers, &game_host),
            LogLine::Left { id, name, .. } => console.left(id, &name),
            _ => {}
        }
    }
}

const ADDON_CAR: u32 = 0xADD0_0CA5;

/// Players 10 m apart; the first drives a car that came with the server's add-ons.
fn street(ci: usize, t: u64) -> PlayerState {
    let pos = [t as f64 / 1e6 + ci as f64 * 10.0, 0.0, 10.0];
    let mut s = PlayerState { pos, health: 200, ..Default::default() };
    if ci == 0 {
        s.set_vehicle(Some(VehicleState { model: ADDON_CAR, pos, vel: [1.0, 0.0, 0.0], rot: [0.0, 0.0, 0.0, 1.0], ..Default::default() }));
    }
    s
}

fn go(w: &mut World, steps: usize) {
    for _ in 0..steps {
        w.step(|ci, t| Some(street(ci, t)));
    }
}

fn seen(w: &World, by: usize, id: u8) -> Option<PlayerState> {
    w.clients[by].events.iter().rev().find_map(|e| match e {
        LinkEvent::Snapshot { players, .. } => players.iter().find(|p| p.id == id).map(|p| p.state),
        _ => None,
    })
}

#[test]
fn both_hosts_play_together() {
    let mut w = World::new(Config::default());
    w.loss = 0.1;
    w.reorder = true;
    let mut c = console(&mut w);
    let (v, l) = (w.add(on("vic", vodka())), w.add(on("lara", larp())));
    go(&mut w, 60);
    let late = w.add(on("lou", larp())); // joins an ongoing session
    go(&mut w, 60);
    let id = |w: &World, ci: usize| w.clients[ci].link.player_id().expect("joined");
    let (vi, li, oi) = (id(&w, v), id(&w, l), id(&w, late));

    // Everyone sees everyone. The add-on car reaches games on a host that can't load it as well.
    for (by, others) in [(v, [li, oi]), (l, [vi, oi]), (late, [vi, li])] {
        for o in others {
            assert!(seen(&w, by, o).is_some(), "{by} sees #{o}");
        }
    }
    for by in [l, late] {
        assert_eq!(seen(&w, by, vi).unwrap().vehicle.map(|x| x.model), Some(ADDON_CAR));
    }

    // Damage counts once, both ways.
    let hit = |target, damage| Event::Hit { id: 0, target, damage, weapon: 0xABCD, component: 0, flags: hit_flags::SILENCED, time_ms: 0 };
    w.clients[l].link.send_event(hit(oi, 30));
    w.clients[v].link.send_event(hit(li, 45));
    go(&mut w, 40);
    let lost = |w: &World, id| revived_server::weapons::MAX_HEALTH - w.server.fighter(id).unwrap().health;
    assert_eq!((lost(&w, oi), lost(&w, li), lost(&w, vi)), (30, 45, 0));

    // The owner sees who runs on what and who can load add-ons.
    follow(&mut w, &mut c);
    let status = c.run(Source::Console, "status");
    assert!(status.iter().any(|s| s.contains("\"vic\"") && s.ends_with("on vodka 0.8.1, game 1.0.2.1, add-ons")), "{status:?}");
    assert_eq!(status.iter().filter(|s| s.ends_with("on larp 1.3.1, game 1.0.2.1")).count(), 2, "{status:?}");
}

#[test]
fn larp_more_better_is_a_distinct_host_in_a_mixed_session() {
    let mut w = World::new(Config::default());
    let mut c = console(&mut w);
    let lmb = || HostInfo::new("larp-more-better", "0.8.1", "1.0.2.1", 0);
    let v = w.add(on("vic", vodka()));
    let l = w.add(on("lara", larp()));
    go(&mut w, 20);
    assert!(c.run(Source::Console, "set sixm_allowedHosts larp-more-better@1.0.2.1").is_empty());
    let m = w.add(on("morgan", lmb()));
    let rejected = w.add(on("other", larp()));
    go(&mut w, 60);
    assert_eq!(refusal(&w, rejected).unwrap().0, RefuseReason::WrongBuild);
    let mid = w.clients[m].link.player_id().unwrap();
    for peer in [v, l] {
        assert!(seen(&w, peer, mid).is_some());
        assert!(seen(&w, m, w.clients[peer].link.player_id().unwrap()).is_some());
    }
    follow(&mut w, &mut c);
    let status = c.run(Source::Console, "status");
    assert!(status.iter().any(|s| s.ends_with("on larp-more-better 0.8.1, game 1.0.2.1")), "{status:?}");
}

#[test]
fn owners_choose_the_hosts_while_the_server_runs() {
    let mut w = World::new(Config::default());
    let mut c = console(&mut w);
    let v = w.add(on("vic", vodka()));
    let l = w.add(on("lara", larp()));
    go(&mut w, 10);
    assert!(c.run(Source::Console, "set sixm_allowedHosts \"vodka@1.0.2.1\"").is_empty());
    let (l2, v2) = (w.add(on("lou", larp())), w.add(on("val", vodka())));
    let newer = w.add(on("ned", HostInfo::new("vodka", "0.9", "1.0.3.0", 0)));
    let silent = w.add(cfg("sly", ""));
    go(&mut w, 20);
    assert_eq!(
        refusal(&w, l2),
        Some((RefuseReason::WrongBuild, "This server only allows games running on vodka@1.0.2.1. Yours runs on larp 1.3.1, game 1.0.2.1.".into()))
    );
    assert!(refusal(&w, newer).unwrap().1.ends_with("Yours runs on vodka 0.9, game 1.0.3.0."));
    assert!(refusal(&w, silent).unwrap().1.ends_with("Yours runs on unknown, game unknown."));
    // Those already playing stay.
    assert!([v, l, v2].iter().all(|&i| w.clients[i].link.player_id().is_some()));

    // A mistake changes nothing; an empty value lets everyone in again.
    assert!(c.run(Source::Console, "set sixm_allowedHosts \"vodka or larp\"")[0].starts_with("Error: sixm_allowedHosts:"));
    let still = w.add(on("liv", larp()));
    go(&mut w, 10);
    assert!(refusal(&w, still).is_some());
    c.run(Source::Console, "set sixm_allowedHosts \"\"");
    let back = w.add(on("lin", larp()));
    go(&mut w, 10);
    assert!(w.clients[back].link.player_id().is_some());
}

#[test]
fn the_rule_holds_in_every_world() {
    let conf = "bucket.1 = \"riley\"\n";
    let mut w = World::new(Config::parse(conf).unwrap());
    let mut c = console(&mut w);
    c.run(Source::Console, "set sixm_allowedHosts vodka");
    let (riley, other) = (w.add(on("riley", larp())), w.add(on("vic", vodka())));
    go(&mut w, 20);
    assert_eq!(refusal(&w, riley).unwrap().0, RefuseReason::WrongBuild);
    assert!(w.clients[other].link.player_id().is_some());
}

#[test]
fn a_player_back_on_another_host_joins_afresh() {
    let mut w = World::new(Config::default());
    let mut c = console(&mut w);
    let p = w.add(on("pat", vodka()));
    go(&mut w, 20);
    w.clients[p].link = ClientLink::new(on("pat", larp()));
    go(&mut w, 40);
    assert!(w.clients[p].link.player_id().is_some());
    follow(&mut w, &mut c);
    let status = c.run(Source::Console, "status");
    assert!(status.len() == 2 && status[1].ends_with("on larp 1.3.1, game 1.0.2.1"), "{status:?}");
}

/// A build of the protocol before still hears why it can't join.
#[test]
fn the_protocol_before_is_refused_in_its_own_version() {
    let old = PROTO - 1;
    let mut bytes = revived_net::raw(Message::Hello { name: "old".into(), password_hash: [0; 32], version: [0, 0, 92], exe_sha256: [7; 32] }).encode().unwrap();
    bytes[4..6].copy_from_slice(&old.to_le_bytes());
    let m = Packet::decode_mismatched(&bytes).unwrap();
    assert_eq!(m.proto, old);
    let mut w = World::new(Config::default());
    let answer = w.server.refuse_mismatched(addr(1), old, [0, 0, 92]).unwrap();
    assert_eq!(answer[4..6], old.to_le_bytes());
}
