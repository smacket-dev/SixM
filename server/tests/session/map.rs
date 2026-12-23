//! SixM v0.2 (protocol 12): interiors and map state per routing bucket over the encoded wire: players of a
//! bucket, late joiners and players who move in all end with the bucket's state, and nothing of another's.

use super::*;
use revived_net::proto::map::{door_state, map_state, MapView};

fn view(c: &Client) -> MapView {
    let mut v = MapView::default();
    for e in &c.events {
        if let LinkEvent::Event(ev) = e {
            v.apply(ev);
        }
    }
    v
}

fn still(w: &mut World, steps: usize) {
    for _ in 0..steps {
        w.step(|_, _| Some(PlayerState::default()));
    }
}

/// Bucket 0: two IPLs, an entity set and a locked door. Bucket 2: a different variant of the same place.
fn set_up(w: &mut World) {
    let s = &mut w.server;
    assert_eq!(s.set_map_ipl(0, "Hei_Carrier", map_state::ACTIVE), Ok(true));
    assert_eq!(s.set_map_ipl(0, "trevorstrailertidy", map_state::REMOVED), Ok(true));
    assert_eq!(s.set_map_entity_set(0, [1100.0, 220.0, -50.0], "Set_Office_Modern", map_state::ACTIVE), Ok(true));
    assert_eq!(s.add_map_door(0, 0xD00D, 0x1234, [434.7, -980.6, 30.8]), Ok(true));
    assert_eq!(s.set_map_door_state(0, 0xD00D, door_state::LOCKED), Ok(true));
    assert_eq!(s.set_map_ipl(2, "hei_carrier", map_state::REMOVED), Ok(true));
    assert_eq!(s.set_map_entity_set(2, [1100.0, 220.0, -50.0], "set_office_old", map_state::ACTIVE), Ok(true));
}

fn bucket_view(w: &World, bucket: u8) -> MapView {
    let mut v = MapView::default();
    for ev in w.server.map_of(bucket).map(|m| m.events()).unwrap_or_default() {
        v.apply(&ev);
    }
    v
}

#[test]
fn players_and_late_joiners_get_the_same_map_state() {
    let mut w = World::new(Config::default());
    set_up(&mut w);
    let early = w.add(cfg("Early", ""));
    still(&mut w, 10);
    assert_eq!(view(&w.clients[early]), bucket_view(&w, 0));
    // A change while both are in.
    assert_eq!(w.server.set_map_door_ratio(0, 0xD00D, Some(0.25)), Ok(true));
    assert_eq!(w.server.set_map_ipl(0, "trevorstrailertidy", map_state::CLEAR), Ok(true));
    let late = w.add(cfg("Late", ""));
    still(&mut w, 20);
    let want = bucket_view(&w, 0);
    assert_eq!(want.ipls.len(), 1);
    assert_eq!(want.doors[&0xD00D].ratio, Some(0.25));
    assert_eq!(view(&w.clients[early]), want);
    assert_eq!(view(&w.clients[late]), want);
    // The late joiner got held state only, not the cleared IPL's history.
    let ipl_events = w.clients[late].events.iter().filter(|e| matches!(e, LinkEvent::Event(Event::MapIpl { .. }))).count();
    assert_eq!(ipl_events, 1);
    assert_eq!(view(&w.clients[early]).summary(), view(&w.clients[late]).summary());
}

#[test]
fn a_bucket_move_resets_then_applies_the_new_buckets_state() {
    let mut w = World::new(Config::default());
    set_up(&mut w);
    let mover = w.add(cfg("Mover", ""));
    let stay = w.add(cfg("Stay", ""));
    still(&mut w, 10);
    let id = id_of(&w.clients[mover]);
    assert!(w.server.set_player_bucket(id, 2, w.now));
    still(&mut w, 10);
    assert_eq!(view(&w.clients[mover]), bucket_view(&w, 2));
    assert!(w.clients[mover].events.iter().any(|e| matches!(e, LinkEvent::Event(Event::MapReset))));
    // A change in bucket 0 doesn't reach bucket 2.
    assert_eq!(w.server.set_map_door_state(0, 0xD00D, door_state::UNLOCKED), Ok(true));
    still(&mut w, 5);
    assert_eq!(view(&w.clients[mover]), bucket_view(&w, 2));
    assert_eq!(view(&w.clients[stay]), bucket_view(&w, 0));
    // Back again: bucket 0's state as it is now.
    assert!(w.server.set_player_bucket(id, 0, w.now));
    still(&mut w, 10);
    assert_eq!(view(&w.clients[mover]), bucket_view(&w, 0));
    assert_eq!(w.server.map_stats.resets, 1); // the root counts its own leavers
}

#[test]
fn map_state_survives_packet_loss_and_reordering() {
    let mut w = World::new(Config::default());
    w.loss = 0.2;
    w.reorder = true;
    for i in 0..300u32 {
        w.server.set_map_ipl(0, &format!("ipl_{i}"), if i % 3 == 0 { map_state::REMOVED } else { map_state::ACTIVE }).unwrap();
    }
    for i in 0..200u32 {
        w.server.add_map_door(0, i, 0x55, [i as f32, 0.0, 0.0]).unwrap();
    }
    let a = w.add(cfg("A", ""));
    still(&mut w, 40);
    // Changes during the joiner's backlog replace what it still has queued.
    for i in 0..300u32 {
        w.server.set_map_ipl(0, &format!("ipl_{i}"), map_state::CLEAR).unwrap();
    }
    w.server.set_map_door_state(0, 199, door_state::LOCKED).unwrap();
    let b = w.add(cfg("B", ""));
    still(&mut w, 400);
    let want = bucket_view(&w, 0);
    assert!(want.ipls.is_empty());
    assert_eq!(want.doors.len(), 200);
    assert_eq!(view(&w.clients[a]), want);
    assert_eq!(view(&w.clients[b]), want);
}

#[test]
fn clients_cannot_write_map_state_and_bad_values_are_refused() {
    let mut w = World::new(Config::default());
    let a = w.add(cfg("A", ""));
    let b = w.add(cfg("B", ""));
    still(&mut w, 10);
    let dropped = w.server.dropped_events;
    w.clients[a].link.send_event(Event::MapIpl { name: "evil".into(), state: map_state::REMOVED });
    w.clients[a].link.send_event(Event::MapReset);
    still(&mut w, 5);
    assert!(w.server.map_of(0).unwrap().is_empty());
    assert!(view(&w.clients[b]).is_empty());
    assert!(w.server.dropped_events >= dropped + 2);
    use revived_server::map::MapError;
    assert_eq!(w.server.set_map_ipl(0, "", map_state::ACTIVE), Err(MapError::BadName));
    assert_eq!(w.server.set_map_ipl(0, "a", 7), Err(MapError::BadValue));
    assert_eq!(w.server.set_map_door_state(0, 1, door_state::LOCKED), Err(MapError::NoDoor));
    assert!(!w.server.remove_map_door(0, 1));
}

/// No player owns a door: lock state and open ratio outlive whoever was there when a script set them, and a player
/// who joins later, over a bad link, gets both.
#[test]
fn door_lock_and_open_state_outlive_the_players_who_saw_them_set() {
    let mut w = World::new(Config::default());
    w.loss = 0.2;
    w.reorder = true;
    let (first, second) = (w.add(cfg("First", "")), w.add(cfg("Second", "")));
    still(&mut w, 40);
    let s = &mut w.server;
    s.add_map_door(0, 1, 0x11, [1.0, 0.0, 0.0]).unwrap();
    s.add_map_door(0, 2, 0x22, [2.0, 0.0, 0.0]).unwrap();
    s.set_map_door_state(0, 1, door_state::LOCKED).unwrap();
    s.set_map_door_ratio(0, 2, Some(0.75)).unwrap();
    still(&mut w, 40);
    assert_eq!(view(&w.clients[first]), bucket_view(&w, 0));
    // The first player goes, and is silent long enough to be removed; the second still has both doors.
    let gone = id_of(&w.clients[first]);
    w.clients[first].cut = true;
    still(&mut w, 400);
    assert!(w.server.player_names().iter().all(|(id, _)| *id != gone));
    assert_eq!(view(&w.clients[second]), bucket_view(&w, 0));
    let late = w.add(cfg("Late", ""));
    still(&mut w, 60);
    // Then nobody is left who saw them set.
    w.clients[second].cut = true;
    still(&mut w, 400);
    let last = w.add(cfg("Last", ""));
    still(&mut w, 60);
    for c in [late, last] {
        let doors = view(&w.clients[c]).doors;
        assert_eq!((doors[&1].state, doors[&1].ratio), (door_state::LOCKED, None));
        assert_eq!((doors[&2].state, doors[&2].ratio), (door_state::UNLOCKED, Some(0.75)));
    }
    // And changes reach those who are there now.
    w.server.set_map_door_state(0, 1, door_state::UNLOCKED).unwrap();
    w.server.set_map_door_ratio(0, 2, None).unwrap();
    still(&mut w, 40);
    assert_eq!(view(&w.clients[late]), bucket_view(&w, 0));
    assert_eq!(view(&w.clients[last]), bucket_view(&w, 0));
}
