//! SixM v0.3 (protocol 9): proximity voice between bots and the server over the encoded wire: who hears whom,
//! routing bucket isolation, voice targets, server channels and mute, and stale audio dropped on disconnect,
//! channel change and bucket change.

use super::*;
use revived_net::proto::voice::voice_mode::{DIRECT, PROXIMITY};
use revived_net::proto::{Message, PROTO};
use revived_server::voice::{ChannelMode, Rules};

/// Places, by client index: 0 and 1 stand 5 m apart, 2 is 60 m away, 3 is 2 km away.
const PLACES: [f64; 6] = [0.0, 5.0, 60.0, 2000.0, 8.0, 9.0];

fn place(ci: usize) -> PlayerState {
    PlayerState { pos: [PLACES[ci], 0.0, 10.0], ..Default::default() }
}

fn steps(w: &mut World, n: usize) {
    for _ in 0..n {
        w.step(|ci, _| Some(place(ci)));
    }
}

fn world(rules: Rules, n: usize) -> World {
    let mut w = World::new(Config { voice: rules, ..Config::default() });
    for ci in 0..n {
        w.add(cfg(&format!("v{ci}"), ""));
    }
    steps(&mut w, 10);
    w
}

/// Client `ci` speaks one frame to `target`; frames carry `seq` as their only byte so they can be told apart.
fn speak(w: &mut World, ci: usize, target: u8, seq: u16) {
    let p = w.clients[ci].link.send_voice(target, seq, vec![seq as u8, 0xA5]).expect("joined");
    let a = w.clients[ci].addr;
    w.put(None, a, p);
    w.deliver();
}

/// Voice frames client `ci` was handed: (speaker, mode, seq).
fn heard(c: &Client) -> Vec<(u8, u8, u16)> {
    c.events.iter().filter_map(|e| match e { LinkEvent::Voice { speaker, mode, seq, .. } => Some((*speaker, *mode, *seq)), _ => None }).collect()
}

fn ends(c: &Client) -> Vec<(u8, u8)> {
    c.events.iter().filter_map(|e| match e { LinkEvent::Event(Event::VoiceEnd { id, gen }) => Some((*id, *gen)), _ => None }).collect()
}

fn clear(w: &mut World) {
    for c in &mut w.clients {
        c.events.clear();
    }
}

fn setup(w: &mut World, ci: usize, range: f32, channel: u32, listen: Vec<u32>) {
    w.clients[ci].link.send_event(Event::VoiceSetup { range, channel, listen });
    steps(w, 4);
}

/// The recipient matrix over the wire: near players hear by proximity, far ones nothing, the speaker never
/// itself, and a radio target reaches its player at any distance, direct.
#[test]
fn proximity_and_targets_over_the_wire() {
    let mut w = world(Rules::default(), 4);
    let ids: Vec<u8> = w.clients.iter().map(id_of).collect();
    speak(&mut w, 0, 0, 1);
    assert_eq!(heard(&w.clients[1]), vec![(ids[0], PROXIMITY, 1)]);
    assert!(heard(&w.clients[0]).is_empty() && heard(&w.clients[2]).is_empty() && heard(&w.clients[3]).is_empty());
    // A wider range reaches 60 m (not 2 km).
    setup(&mut w, 0, 70.0, 0, vec![]);
    clear(&mut w);
    speak(&mut w, 0, 0, 2);
    assert_eq!((heard(&w.clients[1]).len(), heard(&w.clients[2]).len(), heard(&w.clients[3]).len()), (1, 1, 0));
    // Target 1 names the far player, and one who isn't on the server.
    w.clients[0].link.send_event(Event::VoiceTarget { target: 1, players: vec![ids[3], 200], channels: vec![] });
    steps(&mut w, 4);
    clear(&mut w);
    speak(&mut w, 0, 1, 3);
    assert_eq!(heard(&w.clients[3]), vec![(ids[0], DIRECT, 3)]);
    assert!(heard(&w.clients[1]).is_empty(), "target talk is not proximity talk");
    // An unset target is heard by nobody, and counted.
    let before = w.server.voice_stats().unheard;
    speak(&mut w, 0, 7, 4);
    assert!(w.clients.iter().all(|c| heard(c).is_empty() || heard(c).iter().all(|h| h.2 != 4)));
    assert_eq!(w.server.voice_stats().unheard, before + 1);
}

/// Zero cross-world delivery: a player in another routing bucket at the same spot, named by a target, in the
/// same server channel, hears nothing until it is moved into the speaker's bucket.
#[test]
fn routing_buckets_isolate_voice() {
    let mut w = world(Rules::default(), 2);
    let (a, b) = (id_of(&w.clients[0]), id_of(&w.clients[1]));
    w.clients[0].link.send_event(Event::VoiceTarget { target: 1, players: vec![b], channels: vec![] });
    let chans = w.server.voice_channels();
    let flat = chans.lock().unwrap().create(ChannelMode::NonSpatial, 0.0);
    chans.lock().unwrap().add(flat, a);
    chans.lock().unwrap().add(flat, b);
    assert!(w.server.set_player_bucket(b, 3, w.now));
    steps(&mut w, 6);
    clear(&mut w);
    for (seq, target) in [(1, 0), (2, 1)] {
        speak(&mut w, 0, target, seq);
    }
    assert!(heard(&w.clients[1]).is_empty(), "{:?}", heard(&w.clients[1]));
    // Back in the same world: the target and the channel work again.
    assert!(w.server.set_player_bucket(b, 0, w.now));
    steps(&mut w, 6);
    clear(&mut w);
    speak(&mut w, 0, 0, 3);
    speak(&mut w, 0, 1, 4);
    assert_eq!(heard(&w.clients[1]), vec![(a, DIRECT, 3), (a, DIRECT, 4)]);
}

/// A bucket change drains: frames sent before the move and delivered after it are dropped by the old world's
/// players, and the moved player drops what it held.
#[test]
fn bucket_change_drains_stale_audio() {
    let mut w = world(Rules::default(), 3);
    let a = id_of(&w.clients[0]);
    // A frame of player 0 for player 1, held on the wire.
    let p = w.clients[0].link.send_voice(0, 9, vec![9]).unwrap();
    let out = w.server.handle(p, w.clients[0].addr, w.now);
    let held: Vec<_> = out.into_iter().filter(|(_, to)| *to == w.clients[1].addr).collect();
    assert_eq!(held.len(), 1);
    assert!(w.server.set_player_bucket(a, 2, w.now));
    steps(&mut w, 6);
    assert!(ends(&w.clients[1]).iter().any(|(id, _)| *id == a), "the old world was told");
    assert!(ends(&w.clients[0]).iter().any(|(id, _)| *id == a), "the mover drops what it holds");
    clear(&mut w);
    let stale = w.clients[1].link.voice_stale;
    for (q, _) in held {
        w.put(Some(1), addr(999), q);
    }
    w.deliver();
    assert!(heard(&w.clients[1]).is_empty());
    assert_eq!(w.clients[1].link.voice_stale, stale + 1);
}

/// Disconnect: everyone is told, a frame still on the way is dropped, and the leaver leaves its server channels.
#[test]
fn disconnect_drains_and_leaves_channels() {
    let mut w = world(Rules::default(), 2);
    let a = id_of(&w.clients[0]);
    let chans = w.server.voice_channels();
    let flat = chans.lock().unwrap().create(ChannelMode::NonSpatial, 0.0);
    chans.lock().unwrap().add(flat, a);
    let p = w.clients[0].link.send_voice(0, 5, vec![5]).unwrap();
    let held: Vec<_> = w.server.handle(p, w.clients[0].addr, w.now).into_iter().filter(|(_, to)| *to == w.clients[1].addr).collect();
    steps(&mut w, 2);
    clear(&mut w);
    let bye = w.clients[0].link.bye();
    let from = w.clients[0].addr;
    w.put(None, from, bye);
    w.deliver();
    w.clients[0].cut = true;
    steps(&mut w, 6);
    assert!(w.clients[1].events.iter().any(|e| matches!(e, LinkEvent::Event(Event::Leave { id }) if *id == a)));
    assert!(ends(&w.clients[1]).iter().any(|(id, _)| *id == a), "told before the Leave");
    clear(&mut w);
    for (q, _) in held {
        w.put(Some(1), addr(999), q);
    }
    w.deliver();
    assert!(heard(&w.clients[1]).is_empty());
    assert!(chans.lock().unwrap().of(a).is_empty());
}

/// Legacy channels (with `voice_client_channels`): joining one leaves proximity and drains; listeners hear it;
/// without the switch a client's channel choice changes nothing.
#[test]
fn legacy_channels_and_channel_change_drain() {
    let mut w = world(Rules { client_channels: true, ..Rules::default() }, 4);
    let a = id_of(&w.clients[0]);
    let p = w.clients[0].link.send_voice(0, 1, vec![1]).unwrap();
    let held: Vec<_> = w.server.handle(p, w.clients[0].addr, w.now).into_iter().filter(|(_, to)| *to == w.clients[1].addr).collect();
    assert_eq!(held.len(), 1);
    setup(&mut w, 0, 15.0, 42, vec![]);
    setup(&mut w, 3, 15.0, 0, vec![42]); // 2 km away, listening
    clear(&mut w);
    for (q, _) in held {
        w.put(Some(1), addr(999), q);
    }
    w.deliver();
    assert!(heard(&w.clients[1]).is_empty(), "the frame from before the channel change is stale");
    speak(&mut w, 0, 0, 2);
    assert!(heard(&w.clients[1]).is_empty(), "in a channel, out of proximity");
    assert_eq!(heard(&w.clients[3]), vec![(a, DIRECT, 2)]);
    // The same choices with client channels off: plain proximity, no listening.
    let mut w = world(Rules::default(), 4);
    setup(&mut w, 0, 15.0, 42, vec![]);
    setup(&mut w, 3, 15.0, 0, vec![42]);
    clear(&mut w);
    speak(&mut w, 0, 0, 3);
    assert_eq!(heard(&w.clients[1]).len(), 1);
    assert!(heard(&w.clients[3]).is_empty());
}

/// The server mutes a player: it is told, nobody hears it, and unmuting brings it back.
#[test]
fn server_mute() {
    let mut w = world(Rules::default(), 2);
    let a = id_of(&w.clients[0]);
    assert!(w.server.set_voice_muted(a, true));
    assert_eq!(w.server.voice_muted(a), Some(true));
    steps(&mut w, 4);
    assert!(w.clients[0].events.iter().any(|e| matches!(e, LinkEvent::Event(Event::VoiceMuted { id, muted: 1 }) if *id == a)));
    clear(&mut w);
    speak(&mut w, 0, 0, 1);
    assert!(heard(&w.clients[1]).is_empty());
    assert!(w.server.set_voice_muted(a, false));
    steps(&mut w, 4);
    speak(&mut w, 0, 0, 2);
    assert_eq!(heard(&w.clients[1]), vec![(a, PROXIMITY, 2)]);
    assert!(!w.server.set_voice_muted(250, true));
}

/// A spatial server channel reaches as far as its distance; membership changes drain both ways.
#[test]
fn server_channels_over_the_wire() {
    let mut w = world(Rules { proximity: false, ..Rules::default() }, 4);
    let ids: Vec<u8> = w.clients.iter().map(id_of).collect();
    let chans = w.server.voice_channels();
    let wide = chans.lock().unwrap().create(ChannelMode::Spatial, 100.0);
    for id in &ids {
        chans.lock().unwrap().add(wide, *id);
    }
    steps(&mut w, 4);
    assert!(ends(&w.clients[1]).iter().any(|(id, _)| *id == ids[0]), "joining a channel drains");
    clear(&mut w);
    speak(&mut w, 0, 0, 1);
    assert_eq!(heard(&w.clients[1]), vec![(ids[0], PROXIMITY, 1)]);
    assert_eq!(heard(&w.clients[2]), vec![(ids[0], PROXIMITY, 1)]);
    assert!(heard(&w.clients[3]).is_empty(), "2 km is beyond 100 m");
    chans.lock().unwrap().set_member(wide, ids[1], None, Some(true));
    steps(&mut w, 2);
    clear(&mut w);
    speak(&mut w, 0, 0, 2);
    assert!(heard(&w.clients[1]).is_empty(), "deaf");
}

/// Frames past a speaker's budget are dropped; the rest go on.
#[test]
fn voice_is_rate_limited() {
    let mut w = world(Rules::default(), 2);
    for seq in 0..300 {
        speak(&mut w, 0, 0, seq);
    }
    let got = heard(&w.clients[1]).len();
    assert!(got >= 100 && got < 300, "{got}");
    assert!(w.server.voice_stats().rate_dropped > 0);
}

/// A protocol 8 build (before voice) is refused in its own version, naming both protocols.
#[test]
fn a_protocol_8_build_is_refused() {
    assert!(PROTO >= 9, "voice came with protocol 9");
    let mut w = World::new(Config::default());
    let hello = Packet {
        header: Default::default(),
        events: vec![],
        msg: Message::Hello { name: "old".into(), password_hash: [0; 32], version: [0, 0, 91], exe_sha256: [7; 32] },
    };
    let mut bytes = hello.encode().unwrap();
    bytes[4..6].copy_from_slice(&8u16.to_le_bytes());
    assert!(Packet::decode(&bytes).is_err(), "a protocol 8 packet is never read as a current one");
    let m = Packet::decode_mismatched(&bytes).unwrap();
    let Message::Hello { version, .. } = m.msg else { unreachable!() };
    let answer = w.server.refuse_mismatched(addr(80), m.proto, version).unwrap();
    assert_eq!(Packet::peek_proto(&answer), Ok(8), "answered in the sender's own version");
    let Message::Refuse { reason, text } = Packet::decode_mismatched(&answer).unwrap().msg else { panic!() };
    assert_eq!(reason, RefuseReason::WrongVersion);
    assert!(text.contains(&format!("protocol {PROTO}")) && text.contains("protocol 8"), "{text}");
    assert_eq!(w.server.player_count(), 0);
}

/// Server scripts run voice: a resource puts every joining player in a non-spatial channel and mutes one by
/// command, through FiveM's documented natives.
#[test]
fn server_scripts_drive_channels_and_mute() {
    use revived_server::config::perms::{Perms, RolesConfig};
    use revived_server::console::{Console, Source};
    use revived_server::scripting::Scripting;
    use sixm_lua::{Limits, LuaRuntime};
    use sixm_resources::Manager;

    const SCRIPT: &str = r#"
local radio = CreateVoiceChannel(0, 0.0)
print('radio channel', radio, CreateVoiceChannel(9, 0.0) == nil)
AddEventHandler('playerJoining', function() print('joined radio', AddPlayerToVoiceChannel(radio, source)) end)
RegisterCommand('vmute', function(_, args)
    local id = tonumber(args[1])
    MumbleSetPlayerMuted(id, true)
    print('muted', id, MumbleIsPlayerMuted(id), MumbleIsPlayerMuted(250))
end, true)
"#;
    let dir = std::env::temp_dir().join(format!("sixm-voice-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let res = dir.join("resources/radio");
    std::fs::create_dir_all(&res).unwrap();
    std::fs::write(res.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n").unwrap();
    std::fs::write(res.join("server.lua"), SCRIPT.replace("CreateVoiceChannel(9, 0.0) == nil", "pcall(CreateVoiceChannel, 9, 0.0) == false")).unwrap();
    let root = dir.join("resources");
    let m = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), dir.clone());
    let mut w = World::new(Config { voice: Rules { proximity: false, ..Rules::default() }, ..Config::default() });
    let mut s = Scripting::attach(&mut w.server);
    let mut log = Vec::new();
    let mut run = |w: &mut World, console: &mut Console<LuaRuntime>, n: usize, log: &mut Vec<String>| {
        for _ in 0..n {
            w.step(|ci, _| Some(place(ci)));
            for l in std::mem::take(&mut w.server.log) {
                s.player_event(console, &l);
            }
            log.extend(s.pump(console, &mut w.server, Some(w.now / 1000)));
        }
    };
    run(&mut w, &mut console, 1, &mut log); // the voice host is set before the resource starts
    assert_eq!(console.run(Source::Console, "ensure radio"), ["started radio"]);
    w.add(cfg("near", ""));
    w.add(cfg("far", ""));
    w.add(cfg("x", ""));
    w.add(cfg("y2km", ""));
    run(&mut w, &mut console, 12, &mut log);
    let text = log.join("\n").replace('\t', " ");
    assert!(text.contains("radio channel 0 true"), "{text}");
    assert_eq!(text.matches("joined radio true").count(), 4, "{text}");
    let (a, far) = (id_of(&w.clients[0]), id_of(&w.clients[3]));
    clear(&mut w);
    speak(&mut w, 0, 0, 1);
    assert_eq!(heard(&w.clients[3]), vec![(a, DIRECT, 1)], "2 km away, on the radio channel");
    let out = console.run(Source::Console, &format!("vmute {a}"));
    run(&mut w, &mut console, 4, &mut log);
    let text = format!("{out:?}\n{}", log.join("\n")).replace('\t', " ");
    assert!(text.contains(&format!("muted {a} true false")), "{text}");
    clear(&mut w);
    speak(&mut w, 0, 0, 2);
    assert!(heard(&w.clients[3]).is_empty() && heard(&w.clients[1]).is_empty());
    let _ = far;
    let _ = std::fs::remove_dir_all(&dir);
}
