use super::*;
use revived_net::proto::Message;
use std::collections::BTreeSet;

fn together(w: &mut World, steps: usize) {
    for _ in 0..steps {
        w.step(|_, _| Some(PlayerState::default()));
    }
}

#[test]
fn assignments_are_unambiguous() {
    let c = Config::parse(
        r#"bucket.1 = "Ari, Bea"
bucket.15 = "Cam""#,
    )
    .unwrap();
    assert_eq!(c.buckets.bucket_for(" arI "), 1);
    assert_eq!(c.buckets.bucket_for("BEA"), 1);
    assert_eq!(c.buckets.bucket_for("Cam"), 15);
    assert_eq!(c.buckets.bucket_for("visitor"), 0);
    for invalid in [
        r#"bucket.0 = "a""#,
        r#"bucket.16 = "a""#,
        r#"bucket.1 = "a, ""#,
        r#"bucket.1 = "a,A""#,
        r#"bucket.1 = "a"
bucket.1 = "b""#,
        r#"bucket.2 = "a"
bucket.3 = "A""#,
        r#"bucket.4 = "abcdefghijklmnopqrstuvwxyz""#,
    ] {
        assert!(Config::parse(invalid).is_err(), "{invalid}");
    }
}

#[test]
fn shared_coordinates_but_separate_rosters_snapshots_and_chat() {
    let mut w = World::new(
        Config::parse(
            r#"bucket.1 = "Ari,Bea"
bucket.2 = "Cam,Dee"
scoped_sync = true"#,
        )
        .unwrap(),
    );
    for name in ["Ari", "Cam", "Eli", "Bea", "Dee", "Fay"] {
        w.add(cfg(name, ""));
    }
    together(&mut w, 10);
    for c in &mut w.clients {
        c.link.send_event(Event::Chat {
            id: 0,
            text: "hello".into(),
        });
    }
    together(&mut w, 8);
    for (i, c) in w.clients.iter().enumerate() {
        let other = id_of(&w.clients[(i + 3) % 6]);
        let mut roster = BTreeSet::new();
        let mut seen = BTreeSet::new();
        for event in &c.events {
            match event {
                LinkEvent::Joined { players, .. } => roster.extend(players.iter().map(|p| p.0)),
                LinkEvent::Event(Event::Join { id, .. }) => {
                    roster.insert(*id);
                }
                LinkEvent::Snapshot { players, .. } => seen.extend(players.iter().map(|p| p.id)),
                _ => {}
            }
        }
        assert_eq!(roster, BTreeSet::from([other]));
        assert_eq!(seen, roster);
        assert_eq!(chat(c), vec![(other, "hello".into())]);
    }
    let info = w.server.info(w.now);
    assert_eq!(info.players, 6);
    assert!(info.player_names.is_empty());
    assert_eq!(
        w.server
            .states()
            .into_iter()
            .map(|s| s.0)
            .collect::<BTreeSet<_>>()
            .len(),
        6
    );
    assert_eq!(w.server.shutdown().len(), 6);
    assert_eq!(w.server.player_count(), 0);
}

#[test]
fn independent_population_hosts_weather_and_object_history() {
    let mut w = World::new(
        Config::parse(
            r#"bucket.1 = "Ari,Bea"
ambient = true"#,
        )
        .unwrap(),
    );
    for name in ["Ari", "Cam"] {
        w.add(cfg(name, ""));
    }
    together(&mut w, 6);
    for c in &mut w.clients {
        c.link.send_event(Event::AmbientOffer { on: true });
    }
    together(&mut w, 5);
    for (i, c) in w.clients.iter_mut().enumerate() {
        let n = i as u32 + 1;
        c.link.send_event(Event::WorldObject {
            id: 0,
            model: 77,
            pos: [0.0; 3],
            state: n as u8,
        });
        c.link.send_event(Event::WorldWeather {
            prev: n,
            next: n,
            blend: 0.5,
        });
    }
    together(&mut w, 6);
    host_report(&mut w, 0);
    w.add(cfg("Bea", ""));
    w.add(cfg("Dee", ""));
    together(&mut w, 8);
    for i in 0..2 {
        let viewer = &w.clients[i + 2];
        let n = i as u32 + 1;
        assert_eq!(ambient_host_seen(viewer), [id_of(&w.clients[i])]);
        assert_eq!(ambient_keys(viewer).is_empty(), i == 1);
        let mut objects = Vec::new();
        let mut weather = Vec::new();
        for event in &viewer.events {
            match event {
                LinkEvent::Event(Event::WorldObject { state, .. }) => objects.push(*state),
                LinkEvent::Event(Event::WorldWeather { next, .. }) => weather.push(*next),
                _ => {}
            }
        }
        assert_eq!(objects, [n as u8]);
        assert_eq!(weather, [n]);
    }
}

#[test]
fn password_shared_capacity_disconnect_and_slot_reuse() {
    let mut w = World::new(
        Config::parse(
            r#"bucket.1 = "Ari,Bea"
max_players = 2
password = "test""#,
        )
        .unwrap(),
    );
    let a = w.add(cfg("Ari", "test"));
    let b = w.add(cfg("Cam", "test"));
    let bad = w.add(cfg("Bea", "wrong"));
    w.run(8);
    assert!(matches!(
        w.clients[bad].link.state(),
        LinkState::Refused {
            reason: RefuseReason::Password,
            ..
        }
    ));
    let full = w.add(cfg("Bea", "test"));
    w.run(8);
    assert!(matches!(
        w.clients[full].link.state(),
        LinkState::Refused {
            reason: RefuseReason::Full,
            ..
        }
    ));
    let old_id = id_of(&w.clients[a]);
    let old_session = w.clients[a].link.conn().session;
    let hello = revived_net::raw(Message::Hello {
        name: "Visitor".into(),
        password_hash: [0; 32],
        version: V,
        exe_sha256: [7; 32],
    });
    let from = w.clients[a].addr;
    let out = w.server.handle(hello, from, w.now);
    assert!(matches!(out[0].0.msg, Message::Refuse { .. }));
    assert_eq!(w.clients[a].link.conn().session, old_session);
    let bye = w.clients[a].link.bye();
    w.put(None, from, bye);
    w.deliver();
    assert_eq!(w.server.player_count(), 1);
    w.clients[a].link = ClientLink::new(cfg("Visitor", "test"));
    w.clients[a].events.clear();
    w.run(8);
    assert_eq!(id_of(&w.clients[a]), old_id);
    assert_ne!(w.clients[a].link.conn().session, old_session);
    assert!(w.clients[b]
        .events
        .iter()
        .any(|e| matches!(e, LinkEvent::Event(Event::Join {name,..}) if name=="Visitor")));
    assert!(!w.clients[b]
        .events
        .iter()
        .any(|e| matches!(e, LinkEvent::Event(Event::Leave { .. }))));
}

#[test]
fn timeout_only_announces_inside_bucket_and_frees_global_capacity() {
    let mut w = World::new(
        Config::parse(
            r#"bucket.1 = "Ari,Bea"
max_players = 3"#,
        )
        .unwrap(),
    );
    let a = w.add(cfg("Ari", ""));
    let b = w.add(cfg("Bea", ""));
    let c = w.add(cfg("Cam", ""));
    w.run(6);
    let id = id_of(&w.clients[a]);
    w.clients[a].cut = true;
    w.run((revived_server::PLAYER_TIMEOUT_US / TICK_US) as usize + 6);
    let left = LinkEvent::Event(Event::Leave { id });
    assert!(w.clients[b].events.contains(&left));
    assert!(!w.clients[c].events.contains(&left));
    let d = w.add(cfg("Dee", ""));
    w.run(5);
    assert_eq!(id_of(&w.clients[d]), id);
    let counts: Vec<_> = w
        .server
        .bucket_rosters()
        .map(|(bucket, players)| (bucket, players.len()))
        .collect();
    assert_eq!(counts, [(0, 2), (1, 1)]);
}

/// SixM v0.4: a console command typed in another world reaches the root's queue, and the answer reaches that
/// world's player.
#[test]
fn chat_commands_from_any_world_reach_the_console() {
    let mut w = World::new(Config::parse(r#"bucket.1 = "Ari""#).unwrap());
    for name in ["Ari", "Eli"] {
        w.add(cfg(name, ""));
    }
    together(&mut w, 10);
    w.clients[0].link.send_event(Event::Chat { id: 0, text: "/cmdlist".into() });
    together(&mut w, 4);
    let cmds = std::mem::take(&mut w.server.commands);
    assert_eq!(cmds.len(), 1);
    assert_eq!((cmds[0].name.as_str(), cmds[0].line.as_str()), ("Ari", "cmdlist"));
    assert!(w.server.tell(cmds[0].id, "answer".into()));
    together(&mut w, 4);
    let got = |c: &Client| c.events.iter().any(|e| matches!(e, LinkEvent::Event(Event::Chat { id: 0, text }) if text == "answer"));
    assert!(got(&w.clients[0]));
    assert!(!got(&w.clients[1]));
}
