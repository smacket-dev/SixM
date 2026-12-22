//! SixM v0.2 (protocol 15): networked script sounds between clients and the server over the encoded wire: who is
//! told to play a sound (range, routing bucket), hearers who walk into and out of range, sounds that follow a
//! player or a network entity, and the stops on stop, leave, bucket change, entity deletion and eviction.

use super::*;
use revived_net::proto::net_kind;
use revived_net::proto::sound::DEFAULT_SOUND_RANGE;
use revived_net::proto::SoundAt;
use revived_server::sound::{MAX_SOUNDS_PER_PLAYER, SOUND_BURST};

fn steps(w: &mut World, places: &[[f64; 3]], n: usize) {
    for _ in 0..n {
        w.step(|ci, _| places.get(ci).map(|p| PlayerState { pos: *p, ..Default::default() }));
    }
}

fn world(places: &[[f64; 3]]) -> World {
    let mut w = World::new(Config::default());
    for ci in 0..places.len() {
        w.add(cfg(&format!("s{ci}"), ""));
    }
    steps(&mut w, places, 10);
    w
}

/// Sound events client `ci` was handed: ("play"/"stop", player, sound).
fn sounds(c: &Client) -> Vec<(&'static str, u8, u16)> {
    c.events
        .iter()
        .filter_map(|e| match e {
            LinkEvent::Event(Event::SoundPlay { id, sound, .. }) => Some(("play", *id, *sound)),
            LinkEvent::Event(Event::SoundStop { id, sound }) => Some(("stop", *id, *sound)),
            _ => None,
        })
        .collect()
}

fn plays(c: &Client) -> Vec<(u8, u16, SoundAt, String, String, f32)> {
    c.events
        .iter()
        .filter_map(|e| match e {
            LinkEvent::Event(Event::SoundPlay { id, sound, at, name, set, range }) => Some((*id, *sound, *at, name.clone(), set.clone(), *range)),
            _ => None,
        })
        .collect()
}

fn clear(w: &mut World) {
    for c in &mut w.clients {
        c.events.clear();
    }
}

fn play(w: &mut World, ci: usize, sound: u16, at: SoundAt, range: f32) {
    w.clients[ci].link.send_event(Event::SoundPlay { id: 0, sound, at, name: "Beep".into(), set: "HUD_SOUNDS".into(), range });
}

fn stop(w: &mut World, ci: usize, sound: u16) {
    w.clients[ci].link.send_event(Event::SoundStop { id: 0, sound });
}

/// Only players within range of a coordinate sound are told, under the sender's id; the sender never is.
#[test]
fn coordinate_sounds_reach_players_in_range_only() {
    let places = [[0.0, 0.0, 10.0], [20.0, 0.0, 10.0], [55.0, 0.0, 10.0], [300.0, 0.0, 10.0]];
    let mut w = world(&places);
    let ids: Vec<u8> = w.clients.iter().map(id_of).collect();
    play(&mut w, 0, 7, SoundAt::Coord([0.0, 0.0, 10.0]), 30.0);
    steps(&mut w, &places, 3);
    assert_eq!(plays(&w.clients[1]), vec![(ids[0], 7, SoundAt::Coord([0.0, 0.0, 10.0]), "Beep".into(), "HUD_SOUNDS".into(), 30.0)]);
    assert!(sounds(&w.clients[0]).is_empty(), "the sender's own game plays it");
    assert!(sounds(&w.clients[2]).is_empty() && sounds(&w.clients[3]).is_empty());
    // Range 0 is the default range (60 m): the player at 55 m hears it, the one at 300 m doesn't.
    clear(&mut w);
    play(&mut w, 0, 8, SoundAt::Coord([0.0, 0.0, 10.0]), 0.0);
    steps(&mut w, &places, 3);
    assert!(DEFAULT_SOUND_RANGE > 55.0);
    assert_eq!(sounds(&w.clients[2]), vec![("play", ids[0], 8)]);
    assert!(sounds(&w.clients[3]).is_empty());
    // A stop reaches those who were told to play it, and nobody else.
    clear(&mut w);
    stop(&mut w, 0, 7);
    steps(&mut w, &places, 3);
    assert_eq!(sounds(&w.clients[1]), vec![("stop", ids[0], 7)]);
    assert!(sounds(&w.clients[2]).is_empty() && sounds(&w.clients[3]).is_empty());
    assert_eq!(w.server.sounds_playing(), 1);
    let s = w.server.sound_stats();
    assert_eq!((s.played, s.ended, s.starts_sent, s.stops_sent), (2, 1, 3, 1));
}

/// A hearer who walks into range gets a sound that is already playing; one who walks out is told to stop, past
/// some slack so the edge doesn't flap.
#[test]
fn hearers_come_and_go_with_range() {
    let mut places = vec![[0.0, 0.0, 10.0], [100.0, 0.0, 10.0]];
    let mut w = world(&places);
    let a = id_of(&w.clients[0]);
    play(&mut w, 0, 1, SoundAt::Coord([0.0, 0.0, 10.0]), 40.0);
    steps(&mut w, &places, 4);
    assert!(sounds(&w.clients[1]).is_empty());
    places[1] = [35.0, 0.0, 10.0];
    steps(&mut w, &places, 4);
    assert_eq!(sounds(&w.clients[1]), vec![("play", a, 1)]);
    // 45 m is past the range but inside the slack (40 x 1.1 + 5 = 49 m): still heard, not restarted.
    places[1] = [45.0, 0.0, 10.0];
    steps(&mut w, &places, 4);
    places[1] = [38.0, 0.0, 10.0];
    steps(&mut w, &places, 4);
    assert_eq!(sounds(&w.clients[1]), vec![("play", a, 1)]);
    places[1] = [60.0, 0.0, 10.0];
    steps(&mut w, &places, 4);
    assert_eq!(sounds(&w.clients[1]), vec![("play", a, 1), ("stop", a, 1)]);
    places[1] = [10.0, 0.0, 10.0];
    steps(&mut w, &places, 4);
    assert_eq!(sounds(&w.clients[1]), vec![("play", a, 1), ("stop", a, 1), ("play", a, 1)]);
}

/// A sound on a player's ped is measured from where that player is now, and is sent with that place.
#[test]
fn player_sounds_follow_the_player() {
    let mut places = vec![[0.0, 0.0, 10.0], [200.0, 0.0, 10.0]];
    let mut w = world(&places);
    let a = id_of(&w.clients[0]);
    play(&mut w, 0, 3, SoundAt::Player { id: a, pos: [0.0, 0.0, 10.0] }, 20.0);
    steps(&mut w, &places, 4);
    assert!(sounds(&w.clients[1]).is_empty());
    // The player carrying the sound walks up to the other.
    places[0] = [190.0, 0.0, 10.0];
    steps(&mut w, &places, 4);
    let p = plays(&w.clients[1]);
    assert_eq!(p.len(), 1);
    assert_eq!((p[0].0, p[0].1), (a, 3));
    let SoundAt::Player { id, pos } = p[0].2 else { panic!("{:?}", p[0].2) };
    assert_eq!((id, pos), (a, [190.0, 0.0, 10.0]));
    // When it leaves the server its sound goes with it (the Leave also tells the client).
    clear(&mut w);
    let bye = w.clients[0].link.bye();
    let from = w.clients[0].addr;
    w.put(None, from, bye);
    w.deliver();
    steps(&mut w, &places[1..], 2);
    assert_eq!(w.server.sounds_playing(), 0);
    assert!(w.clients[1].events.contains(&LinkEvent::Event(Event::Leave { id: a })));
}

/// A sound on a network entity follows it and ends when the entity is deleted. An entity this world doesn't hold
/// becomes a coordinate sound.
#[test]
fn entity_sounds_follow_and_end_with_the_entity() {
    let places = [[0.0, 0.0, 10.0], [10.0, 0.0, 10.0]];
    let mut w = world(&places);
    let a = id_of(&w.clients[0]);
    let net = w.server.create_entity_in(0, net_kind::VEHICLE, 1, [500.0, 0.0, 10.0], 0.0, w.now).unwrap();
    steps(&mut w, &places, 2);
    // The sender sees it close by, but the server knows it at 500 m.
    play(&mut w, 0, 4, SoundAt::Entity { net, pos: [5.0, 0.0, 10.0] }, 30.0);
    steps(&mut w, &places, 4);
    assert!(sounds(&w.clients[1]).is_empty());
    assert!(w.server.move_entity_in(0, net, Some([12.0, 0.0, 10.0]), None, w.now));
    steps(&mut w, &places, 4);
    let p = plays(&w.clients[1]);
    assert_eq!(p.len(), 1, "{p:?}");
    assert_eq!(p[0].2, SoundAt::Entity { net, pos: [12.0, 0.0, 10.0] });
    clear(&mut w);
    assert!(w.server.delete_entity_in(0, net, w.now));
    steps(&mut w, &places, 4);
    assert!(sounds(&w.clients[1]).contains(&("stop", a, 4)));
    assert_eq!(w.server.sounds_playing(), 0);
    // A stale or unknown entity: played at the place the sender gave.
    clear(&mut w);
    play(&mut w, 0, 5, SoundAt::Entity { net, pos: [8.0, 0.0, 10.0] }, 30.0);
    steps(&mut w, &places, 4);
    assert_eq!(plays(&w.clients[1])[0].2, SoundAt::Coord([8.0, 0.0, 10.0]));
}

/// Sounds stay in their routing bucket: a player moved out stops hearing them and its own sounds end there.
#[test]
fn sounds_stay_in_their_routing_bucket() {
    let places = [[0.0, 0.0, 10.0], [5.0, 0.0, 10.0], [8.0, 0.0, 10.0]];
    let mut w = world(&places);
    let ids: Vec<u8> = w.clients.iter().map(id_of).collect();
    play(&mut w, 0, 1, SoundAt::Coord([0.0, 0.0, 10.0]), 30.0);
    play(&mut w, 1, 2, SoundAt::Coord([5.0, 0.0, 10.0]), 30.0);
    steps(&mut w, &places, 4);
    assert_eq!(sounds(&w.clients[2]), vec![("play", ids[0], 1), ("play", ids[1], 2)]);
    clear(&mut w);
    assert!(w.server.set_player_bucket(ids[1], 4, w.now));
    steps(&mut w, &places, 4);
    // Client 1 stops hearing sound 1 there; its own sound 2 ends for client 2.
    assert!(sounds(&w.clients[1]).contains(&("stop", ids[0], 1)));
    assert!(sounds(&w.clients[2]).contains(&("stop", ids[1], 2)));
    // A sound in bucket 4 is not heard in bucket 0, however close.
    clear(&mut w);
    play(&mut w, 1, 3, SoundAt::Coord([5.0, 0.0, 10.0]), 30.0);
    steps(&mut w, &places, 4);
    assert!(sounds(&w.clients[0]).is_empty() && sounds(&w.clients[2]).is_empty());
    // And back: it hears sound 1 again.
    assert!(w.server.set_player_bucket(ids[1], 0, w.now));
    steps(&mut w, &places, 4);
    assert!(sounds(&w.clients[1]).contains(&("play", ids[0], 1)));
}

/// Abuse limits: a burst over the budget is dropped, more than the per-player limit stops the oldest, a sound on
/// a player who isn't here or far from its sender is refused, and the same number again replaces the sound.
#[test]
fn limits_and_replacement() {
    let places = [[0.0, 0.0, 10.0], [5.0, 0.0, 10.0]];
    let mut w = world(&places);
    let a = id_of(&w.clients[0]);
    // Replacement: the same number again stops the old one first.
    play(&mut w, 0, 9, SoundAt::Coord([0.0, 0.0, 10.0]), 30.0);
    steps(&mut w, &places, 2);
    play(&mut w, 0, 9, SoundAt::Coord([1.0, 0.0, 10.0]), 30.0);
    steps(&mut w, &places, 2);
    assert_eq!(sounds(&w.clients[1]), vec![("play", a, 9), ("stop", a, 9), ("play", a, 9)]);
    // Refused: on a player who isn't here, or 2 km from the sender.
    let before = w.server.sound_stats().refused;
    play(&mut w, 0, 10, SoundAt::Player { id: 200, pos: [0.0; 3] }, 0.0);
    play(&mut w, 0, 11, SoundAt::Coord([2000.0, 0.0, 10.0]), 0.0);
    steps(&mut w, &places, 2);
    assert_eq!(w.server.sound_stats().refused, before + 2);
    // Eviction: sound 9 plus as many again as the limit stops the oldest (sound 9), spread over time for the rate.
    clear(&mut w);
    for n in 0..MAX_SOUNDS_PER_PLAYER as u16 {
        play(&mut w, 0, 100 + n, SoundAt::Coord([0.0, 0.0, 10.0]), 30.0);
        steps(&mut w, &places, 3);
    }
    assert_eq!(w.server.sounds_playing(), MAX_SOUNDS_PER_PLAYER);
    assert!(sounds(&w.clients[1]).contains(&("stop", a, 9)), "the oldest went");
    assert_eq!(w.server.sound_stats().evicted, 1);
    // Rate: a burst far over the budget is cut.
    for n in 0..(SOUND_BURST as u16 * 3) {
        play(&mut w, 0, 1000 + n, SoundAt::Coord([0.0, 0.0, 10.0]), 30.0);
    }
    steps(&mut w, &places, 20);
    let s = w.server.sound_stats();
    assert!(s.rate_dropped > 0, "{s:?}");
    assert!(w.server.sounds_playing() <= MAX_SOUNDS_PER_PLAYER);
}
