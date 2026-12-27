//! SixM v0.2 (protocol 15): game sounds against the mock game: ids, frontend, coordinate and entity sounds, the
//! network flag (SoundPlay/SoundStop to the server), sounds finishing on their own, sounds other players play here,
//! cleanup when a resource stops, and a game that can't play sounds.

use std::cell::RefCell;
use std::rc::Rc;

use revived_net::proto::resource::{self, FileList};
use revived_net::proto::{Event, PlayerState, SoundAt};
use revived_net::LinkEvent;
use sixm_lua_client::{ClientScripts, Feature, Limits, MockHost, SoundSource, SoundSpec, LOCAL_PED};

fn deliver(c: &mut ClientScripts, name: &str, src: &str) {
    let files = vec![("c.lua".to_string(), src.as_bytes().to_vec())];
    let list = FileList::of(&files).encode();
    c.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: name.into(), list: resource::digest(&list), size: list.len() as u32, more: false }));
    for blob in [&list, &files[0].1] {
        for ev in resource::split(blob) {
            c.on_link_event(&LinkEvent::Event(ev));
        }
    }
}

fn setup() -> (ClientScripts, Rc<RefCell<MockHost>>) {
    let host = Rc::new(RefCell::new(MockHost { player: Some(PlayerState { pos: [100.0, 200.0, 30.0], health: 180, ..Default::default() }), ..Default::default() }));
    let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
    c.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![(2, "other".into())] });
    let _ = c.tick(0);
    (c, host)
}

fn sound_events(evs: Vec<Event>) -> Vec<Event> {
    evs.into_iter().filter(|e| matches!(e, Event::SoundPlay { .. } | Event::SoundStop { .. })).collect()
}

fn script_log(c: &mut ClientScripts) -> Vec<String> {
    c.take_log().into_iter().filter(|l| l.starts_with('[')).collect()
}

#[test]
fn ids_frontend_coordinate_and_entity_sounds() {
    let (mut c, host) = setup();
    deliver(&mut c, "snd", r#"
        local id = GetSoundId()
        print(id, HasSoundFinished(id))
        PlaySoundFrontend(id, 'SELECT', 'HUD_FRONTEND_DEFAULT_SOUNDSET', true)
        print(HasSoundFinished(id))
        SetVariableOnSound(id, 'Pitch', 0.5)
        StopSound(id)
        print(HasSoundFinished(id))
        PlaySoundFromCoord(id, 'Alarm', 1.0, 2.0, 3.0, 'ALARMS', false, 25.0, false)
        PlaySoundFromCoord(-1, 'Beep', vector3(4.0, 5.0, 6.0), 0, false, 0)
        PlaySoundFromEntity(-1, 'Engine', PlayerPedId(), 0, false, 0)
        PlaySoundFromEntity(-1, 'Engine', 999, 0, false, 0)
        PlaySoundFrontend(-1, '', 0, true)
        PlaySoundFrontend(4242, 'X', 0, true)
        ReleaseSoundId(id)
        print(HasSoundFinished(id))
    "#);
    let evs = sound_events(c.tick(10));
    assert!(evs.is_empty(), "nothing networked: {evs:?}");
    assert_eq!(script_log(&mut c), [
        "[snd] 1\ttrue",
        "[snd] false",
        "[snd] true",
        "[snd] PlaySoundFromEntity: no entity 999 (logged once)",
        "[snd] PlaySoundFrontend: a sound name is a string of 1 to 64 bytes (logged once)",
        "[snd] true",
    ]);
    let h = host.borrow();
    let played: Vec<(i32, SoundSpec)> = h.sounds_played.clone();
    let spec = |name: &str, set: &str, source, range| SoundSpec { name: name.into(), set: set.into(), source, range };
    assert_eq!(played, [
        (1, spec("SELECT", "HUD_FRONTEND_DEFAULT_SOUNDSET", SoundSource::Frontend, 0.0)),
        (1, spec("Alarm", "ALARMS", SoundSource::Coord([1.0, 2.0, 3.0]), 25.0)),
        (2, spec("Beep", "", SoundSource::Coord([4.0, 5.0, 6.0]), 0.0)),
        (3, spec("Engine", "", SoundSource::Entity(LOCAL_PED), 0.0)),
    ]);
    assert_eq!(h.sound_vars, [(1, "Pitch".to_string(), 0.5)]);
    // StopSound, then ReleaseSoundId stopped the alarm; the -1 sounds play on until they end.
    assert_eq!(h.sounds_stopped, [1, 1]);
    assert_eq!(h.sounds.keys().copied().collect::<Vec<_>>(), [2, 3]);
}

#[test]
fn networked_sounds_go_to_the_server_and_stop_with_the_script() {
    let (mut c, host) = setup();
    deliver(&mut c, "net", r#"
        alarm = GetSoundId()
        PlaySoundFromCoord(alarm, 'Alarm', 1.0, 2.0, 3.0, 'ALARMS', true, 40.0, false)
        PlaySoundFromEntity(-1, 'Horn', PlayerPedId(), 0, true, 0)
        PlaySoundFrontend(-1, 'Beep', 0, true) -- frontend sounds are never networked
        RegisterCommand('quiet', function() StopSound(alarm) end)
    "#);
    let evs = sound_events(c.tick(10));
    assert_eq!(evs, [
        Event::SoundPlay { id: 0, sound: 1, at: SoundAt::Coord([1.0, 2.0, 3.0]), name: "Alarm".into(), set: "ALARMS".into(), range: 40.0 },
        Event::SoundPlay { id: 0, sound: 2, at: SoundAt::Player { id: 4, pos: [100.0, 200.0, 30.0] }, name: "Horn".into(), set: String::new(), range: 0.0 },
    ]);
    // The horn ends on its own after 3 frames: its stop goes to the server and its id is freed.
    host.borrow_mut().sound_frames = 3;
    let mut evs = Vec::new();
    for t in 0..5 {
        evs.extend(sound_events(c.tick(20 + t)));
    }
    // The alarm started at the same frame, so it "ends" too in the mock; the held id stays the script's.
    assert!(evs.contains(&Event::SoundStop { id: 0, sound: 2 }), "{evs:?}");
    assert!(evs.contains(&Event::SoundStop { id: 0, sound: 1 }), "{evs:?}");
    host.borrow_mut().sound_frames = 0;
    // Playing the alarm again, then the resource stops: the server hears of it.
    assert!(c.run_command("quiet"));
    deliver(&mut c, "net2", r#"
        local id = GetSoundId()
        PlaySoundFromCoord(id, 'Siren', 7.0, 8.0, 9.0, 0, true, 0)
    "#);
    let evs = sound_events(c.tick(100));
    assert_eq!(evs.len(), 1);
    let Event::SoundPlay { sound, .. } = evs[0] else { panic!() };
    c.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: "net2".into() }));
    let evs = sound_events(c.tick(110));
    assert_eq!(evs, [Event::SoundStop { id: 0, sound }]);
    assert!(!host.borrow().sounds.values().any(|(s, _)| s.name == "Siren"));
}

#[test]
fn sounds_from_other_players_play_and_stop_here() {
    let (mut c, host) = setup();
    let play = |sound, at| Event::SoundPlay { id: 2, sound, at, name: "Alarm".into(), set: "ALARMS".into(), range: 30.0 };
    c.on_link_event(&LinkEvent::Event(play(1, SoundAt::Coord([1.0, 2.0, 3.0]))));
    c.on_link_event(&LinkEvent::Event(play(2, SoundAt::Player { id: 2, pos: [5.0, 5.0, 5.0] })));
    {
        let h = host.borrow();
        let sources: Vec<SoundSource> = h.sounds.values().map(|(s, _)| s.source).collect();
        assert_eq!(sources, [SoundSource::Coord([1.0, 2.0, 3.0]), SoundSource::Player { id: 2, pos: [5.0, 5.0, 5.0] }]);
        assert!(h.sounds.keys().all(|k| *k >= 0x1_0000), "other players' sounds have handles of their own");
    }
    // The same sound again restarts it; a stop ends it; a leave ends the rest.
    c.on_link_event(&LinkEvent::Event(play(1, SoundAt::Coord([1.0, 2.0, 4.0]))));
    assert_eq!(host.borrow().sounds.len(), 2);
    c.on_link_event(&LinkEvent::Event(Event::SoundStop { id: 2, sound: 1 }));
    assert_eq!(host.borrow().sounds.len(), 1);
    c.on_link_event(&LinkEvent::Event(Event::Leave { id: 2 }));
    assert!(host.borrow().sounds.is_empty());
    // A session that ends stops them too.
    c.on_link_event(&LinkEvent::Event(play(3, SoundAt::Coord([0.0; 3]))));
    c.on_link_event(&LinkEvent::Closed(revived_net::CloseReason::Silent));
    assert!(host.borrow().sounds.is_empty());
    // Nothing goes back to the server for them.
    assert!(sound_events(c.tick(10)).is_empty());
}

#[test]
fn a_game_without_sounds_still_tells_others() {
    let (mut c, host) = setup();
    host.borrow_mut().off.insert(Feature::Sounds, "audio natives aren't named for this build".into());
    deliver(&mut c, "q", r#"
        local id = GetSoundId()
        PlaySoundFromCoord(id, 'Alarm', 1.0, 2.0, 3.0, 'ALARMS', true, 0)
        print(HasSoundFinished(id))
        PlaySoundFromCoord(-1, 'Beep', 1.0, 2.0, 3.0, 0, true, 0)
    "#);
    let evs = sound_events(c.tick(10));
    assert_eq!(evs.len(), 2, "{evs:?}");
    assert_eq!(script_log(&mut c), [
        "[q] PlaySoundFromCoord is turned off in this game (audio natives aren't named for this build); calls do nothing",
        "[q] false",
    ]);
    // The fire-and-forget beep is guessed over after 10 s; the held alarm plays on for others until stopped.
    let evs = sound_events(c.tick(10_020));
    assert_eq!(evs, [Event::SoundStop { id: 0, sound: 2 }]);
    // Other players' sounds can't play here: logged once.
    let play = Event::SoundPlay { id: 2, sound: 1, at: SoundAt::Coord([0.0; 3]), name: "A".into(), set: String::new(), range: 0.0 };
    c.on_link_event(&LinkEvent::Event(play.clone()));
    c.on_link_event(&LinkEvent::Event(play));
    let log: Vec<String> = c.take_log().into_iter().filter(|l| l.contains("other players")).collect();
    assert_eq!(log.len(), 1, "{log:?}");
}

#[test]
fn sound_ids_run_out_and_come_back() {
    let (mut c, _host) = setup();
    deliver(&mut c, "ids", r#"
        local ids = {}
        for i = 1, 100 do ids[i] = GetSoundId() end
        print(ids[100], GetSoundId())
        ReleaseSoundId(ids[50])
        print(GetSoundId() ~= -1)
    "#);
    let _ = c.tick(10);
    assert_eq!(script_log(&mut c), [
        "[ids] GetSoundId: all 100 sound ids are taken (ReleaseSoundId frees one) (logged once)",
        "[ids] 100\t-1",
        "[ids] true",
    ]);
}
