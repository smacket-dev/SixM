//! The voice side of one connection, run on the net thread (the game client's and the bot's): frames from the
//! link into the mixer, captured audio through the gate and encoder to the link, and what scripts set in
//! [`Control`] to the server as `VoiceSetup` and `VoiceTarget` events.

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use revived_net::proto::Event;
use revived_net::LinkEvent;

use crate::codec::Encoder;
use crate::control::{Control, TargetSpec};
use crate::gate::{rms, Gate};
use crate::mixer::Mixer;
use crate::FRAME;

/// Captured audio waiting longer than this (the net thread stalled) is dropped, oldest first (200 ms).
pub const MAX_CAPTURE_BACKLOG: usize = FRAME * 10;

/// Captured 48 kHz mono samples, written by the microphone and read by the engine.
#[derive(Clone, Default)]
pub struct Capture(Arc<Mutex<VecDeque<f32>>>);

impl Capture {
    pub fn push(&self, samples: &[f32]) {
        let mut q = self.0.lock().unwrap_or_else(|e| e.into_inner());
        q.extend(samples.iter().copied());
        let over = q.len().saturating_sub(MAX_CAPTURE_BACKLOG);
        q.drain(..over);
    }

    fn take_frame(&self) -> Option<[f32; FRAME]> {
        let mut q = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if q.len() < FRAME {
            return None;
        }
        let mut f = [0f32; FRAME];
        for (o, s) in f.iter_mut().zip(q.drain(..FRAME)) {
            *o = s;
        }
        Some(f)
    }
}

/// The mixer, shared with the playback device.
#[derive(Clone, Default)]
pub struct SharedMixer(Arc<Mutex<Mixer>>);

impl SharedMixer {
    pub fn lock(&self) -> MutexGuard<'_, Mixer> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// What [`VoiceEngine::poll`] wants sent.
#[derive(Debug, Default, PartialEq)]
pub struct Outgoing {
    /// Reliable events for the server.
    pub events: Vec<Event>,
    /// Voice frames: (target, seq, Opus packet).
    pub frames: Vec<(u8, u16, Vec<u8>)>,
}

/// Counters for logs and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EngineStats {
    pub frames_sent: u64,
    pub frames_received: u64,
    pub ends: u64,
}

pub struct VoiceEngine {
    pub control: Control,
    pub mixer: SharedMixer,
    pub capture: Capture,
    encoder: Encoder,
    gate: Gate,
    seq: u16,
    sent_setup: Option<(f32, u32, Vec<u32>)>,
    sent_targets: BTreeMap<u8, TargetSpec>,
    pub stats: EngineStats,
}

impl Default for VoiceEngine {
    fn default() -> Self {
        Self::new(Control::default())
    }
}

impl VoiceEngine {
    pub fn new(control: Control) -> Self {
        let bitrate = control.lock().bitrate;
        Self {
            control,
            mixer: SharedMixer::default(),
            capture: Capture::default(),
            encoder: Encoder::new(bitrate),
            gate: Gate::default(),
            seq: 0,
            sent_setup: None,
            sent_targets: BTreeMap::new(),
            stats: EngineStats::default(),
        }
    }

    /// Feed it every [`LinkEvent`], in order.
    pub fn on_link_event(&mut self, ev: &LinkEvent) {
        match ev {
            LinkEvent::Joined { player_id, .. } => {
                let mut c = self.control.lock();
                c.new_session();
                c.me = Some(*player_id);
                c.connected = true;
                drop(c);
                // A new session: the server knows nothing of how we talk yet.
                self.sent_setup = None;
                self.sent_targets.clear();
                self.mixer.lock().flush_all();
            }
            LinkEvent::Closed(_) | LinkEvent::Refused { .. } => {
                let mut c = self.control.lock();
                c.connected = false;
                c.me = None;
                drop(c);
                self.mixer.lock().flush_all();
            }
            LinkEvent::Voice { speaker, mode, range_m, seq, frame } => {
                self.stats.frames_received += 1;
                self.mixer.lock().push(*speaker, *mode, *range_m, *seq, frame.clone());
            }
            LinkEvent::Snapshot { players, .. } => {
                let mut m = self.mixer.lock();
                for p in players {
                    m.set_place(p.id, p.state.pos);
                }
            }
            LinkEvent::Event(Event::VoiceEnd { id, .. }) => {
                self.stats.ends += 1;
                let me = self.control.lock().me;
                let mut m = self.mixer.lock();
                if me == Some(*id) {
                    m.flush_all();
                } else {
                    m.flush(*id);
                }
            }
            LinkEvent::Event(Event::Leave { id }) => {
                self.mixer.lock().forget(*id);
                let mut c = self.control.lock();
                c.last_heard.remove(id);
                c.submixes.player_left(*id);
            }
            LinkEvent::Event(Event::VoiceMuted { id, muted }) => {
                let mut c = self.control.lock();
                if c.me == Some(*id) {
                    c.server_muted = *muted != 0;
                }
            }
            _ => {}
        }
    }

    /// Our own place, from the state we send.
    pub fn set_own_position(&mut self, pos: [f64; 3]) {
        self.mixer.lock().set_me(pos);
    }

    /// Once a loop pass on the net thread: setup changes and captured frames to send. `now_ms` is the engine's
    /// clock (for who is talking).
    pub fn poll(&mut self, now_ms: u64) -> Outgoing {
        let mut out = Outgoing::default();
        let mut c = self.control.lock();
        c.now_ms = now_ms;
        if c.connected {
            let setup = (c.range, c.channel, c.listen.iter().copied().collect::<Vec<u32>>());
            if self.sent_setup.as_ref() != Some(&setup) {
                out.events.push(Event::VoiceSetup { range: setup.0, channel: setup.1, listen: setup.2.clone() });
                self.sent_setup = Some(setup);
            }
            for t in 1..=revived_net::proto::voice::MAX_VOICE_TARGET {
                let now = c.targets.get(&t).cloned().unwrap_or_default();
                let was = self.sent_targets.get(&t).cloned().unwrap_or_default();
                if now != was {
                    out.events.push(Event::VoiceTarget { target: t, players: now.players.iter().copied().collect(), channels: now.channels.iter().copied().collect() });
                    if now == TargetSpec::default() {
                        self.sent_targets.remove(&t);
                    } else {
                        self.sent_targets.insert(t, now);
                    }
                }
            }
        }
        if self.encoder.bitrate() != c.bitrate {
            self.encoder.set_bitrate(c.bitrate);
        }
        let (mode, ptt, threshold, gain, may_send, target) = (c.input_mode, c.ptt_down, c.vad_threshold, c.input_gain, c.may_send(), c.target);
        drop(c);
        while let Some(mut frame) = self.capture.take_frame() {
            if gain != 1.0 {
                frame.iter_mut().for_each(|s| *s = (*s * gain).clamp(-1.0, 1.0));
            }
            let level = rms(&frame);
            self.control.lock().input_level = level;
            if !may_send {
                self.gate.close();
                continue;
            }
            if !self.gate.open(mode, ptt, level, threshold) {
                continue;
            }
            if let Some(p) = self.encoder.encode(&frame) {
                out.frames.push((target, self.seq, p));
                self.seq = self.seq.wrapping_add(1);
                self.stats.frames_sent += 1;
                self.control.lock().last_sent = Some(now_ms);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::InputMode;
    use revived_net::proto::voice::voice_mode;

    fn joined(e: &mut VoiceEngine, id: u8) {
        e.on_link_event(&LinkEvent::Joined { player_id: id, players: vec![] });
    }

    #[test]
    fn setup_and_targets_are_sent_once_and_on_change() {
        let mut e = VoiceEngine::default();
        assert!(e.poll(0).events.is_empty(), "not connected yet");
        joined(&mut e, 1);
        let out = e.poll(0);
        assert_eq!(out.events, vec![Event::VoiceSetup { range: 15.0, channel: 0, listen: vec![] }]);
        assert!(e.poll(0).events.is_empty());
        {
            let mut c = e.control.lock();
            c.set_range(40.0);
            c.add_target_player(2, 7);
            c.add_target_channel(2, 99);
        }
        let out = e.poll(0);
        assert_eq!(out.events, vec![Event::VoiceSetup { range: 40.0, channel: 0, listen: vec![] }, Event::VoiceTarget { target: 2, players: vec![7], channels: vec![99] }]);
        e.control.lock().targets.remove(&2);
        assert_eq!(e.poll(0).events, vec![Event::VoiceTarget { target: 2, players: vec![], channels: vec![] }]);
        // A new session sends everything again.
        joined(&mut e, 4);
        assert_eq!(e.poll(0).events.len(), 1);
    }

    /// Back on a restarted server: ids are other players now, and its scripts set voice up again themselves.
    #[test]
    fn a_new_session_keeps_only_the_players_own_settings() {
        let mut e = VoiceEngine::default();
        joined(&mut e, 1);
        {
            let mut c = e.control.lock();
            (c.input_gain, c.output_gain, c.input_mode) = (0.5, 1.5, InputMode::VoiceActivity);
            (c.active, c.target, c.channel, c.output_distance) = (false, 1, 9, 5.0);
            c.set_range(40.0);
            c.listen.insert(8);
            c.add_target_player(1, 3);
            c.set_volume(3, 0.1);
            let radio = c.submixes.create("radio", "r").unwrap();
            c.submixes.set_everyone(radio, "r");
            c.muted.insert(3);
        }
        e.poll(0);
        e.on_link_event(&LinkEvent::Closed(revived_net::CloseReason::Shutdown));
        joined(&mut e, 2);
        assert_eq!(e.poll(0).events, vec![Event::VoiceSetup { range: 15.0, channel: 0, listen: vec![] }]);
        let c = e.control.lock();
        assert_eq!((c.active, c.target, c.output_distance, c.gain_for(3)), (true, 0, 0.0, 1.5));
        assert_eq!(c.submixes.of(3), None);
        assert_eq!((c.input_gain, c.input_mode), (0.5, InputMode::VoiceActivity));
        drop(c);
        // One who turned voice off stays off.
        e.control.lock().enabled = false;
        joined(&mut e, 2);
        assert!(!e.control.lock().active);
    }

    #[test]
    fn push_to_talk_and_mute_decide_what_is_sent() {
        let mut e = VoiceEngine::default();
        joined(&mut e, 1);
        let loud: Vec<f32> = (0..FRAME * 5).map(|i| 0.3 * (i as f32 * 0.06).sin()).collect();
        e.capture.push(&loud);
        assert!(e.poll(0).frames.is_empty(), "push-to-talk, key up");
        e.control.lock().ptt_down = true;
        e.control.lock().target = 3;
        e.capture.push(&loud);
        let out = e.poll(10);
        assert_eq!(out.frames.len(), 5);
        assert!(out.frames.iter().all(|f| f.0 == 3));
        assert_eq!(out.frames.iter().map(|f| f.1).collect::<Vec<_>>(), vec![0, 1, 2, 3, 4]);
        assert!(e.control.lock().talking(1));
        // The server muted us: nothing goes out.
        e.on_link_event(&LinkEvent::Event(Event::VoiceMuted { id: 1, muted: 1 }));
        e.capture.push(&loud);
        assert!(e.poll(20).frames.is_empty());
        // Voice activity: silence isn't sent.
        e.on_link_event(&LinkEvent::Event(Event::VoiceMuted { id: 1, muted: 0 }));
        e.control.lock().input_mode = InputMode::VoiceActivity;
        e.control.lock().ptt_down = false;
        e.capture.push(&vec![0.0; FRAME * 30]);
        assert!(e.poll(30).frames.is_empty());
    }

    /// Two engines through a fake link: what one says, the other plays.
    #[test]
    fn engine_to_engine() {
        let mut a = VoiceEngine::default();
        let mut b = VoiceEngine::default();
        joined(&mut a, 1);
        joined(&mut b, 2);
        a.control.lock().input_mode = InputMode::VoiceActivity;
        let tone: Vec<f32> = (0..FRAME * 40).map(|i| 0.3 * (i as f32 * 2.0 * std::f32::consts::PI * 440.0 / 48_000.0).sin()).collect();
        a.capture.push(&tone[..FRAME * 10]);
        let mut frames = a.poll(0).frames;
        a.capture.push(&tone[FRAME * 10..FRAME * 20]);
        frames.extend(a.poll(200).frames);
        assert_eq!(frames.len(), 20);
        for (_, seq, f) in frames {
            b.on_link_event(&LinkEvent::Voice { speaker: 1, mode: voice_mode::DIRECT, range_m: 0.0, seq, frame: f });
        }
        let mut out = vec![[0f32; 2]; FRAME * 15];
        let left = |o: &[[f32; 2]]| rms(&o.iter().map(|s| s[0]).collect::<Vec<_>>());
        let mut ctl = b.control.lock().clone();
        b.mixer.lock().render(&mut ctl, &mut out);
        assert!(left(&out[FRAME * 5..]) > 0.1, "{}", left(&out));
        // A VoiceEnd for the speaker silences what is still held.
        b.on_link_event(&LinkEvent::Event(Event::VoiceEnd { id: 1, gen: 1 }));
        b.mixer.lock().render(&mut ctl, &mut out);
        assert_eq!(left(&out), 0.0);
    }
}
