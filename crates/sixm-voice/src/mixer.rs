//! Mixes every speaker into one 48 kHz stream for two ears: jitter buffer, decoder, gain, local mute and distance
//! falloff per speaker, then the submix scripts gave it, if any. The playback device pulls from it at its own pace
//! ([`Mixer::render`]).

use std::collections::{BTreeMap, VecDeque};

use revived_net::proto::voice::voice_mode;

use crate::codec::Decoder;
use crate::control::{Control, ControlState};
use crate::engine::SharedMixer;
use crate::jitter::{Jitter, Pop};
use crate::submix::Buses;
use crate::FRAME;

/// Full volume within this share of the fade-out distance.
pub const NEAR_SHARE: f32 = 0.15;

/// The volume of a proximity voice `distance` metres away that fades out at `max` metres: full up close, then
/// falling smoothly (quadratically, roughly what the ear expects of distance) to nothing at `max`.
pub fn falloff(distance: f32, max: f32) -> f32 {
    if !(max > 0.0) || !distance.is_finite() {
        return 1.0;
    }
    let near = max * NEAR_SHARE;
    if distance <= near {
        return 1.0;
    }
    let t = ((distance - near) / (max - near)).clamp(0.0, 1.0);
    (1.0 - t) * (1.0 - t)
}

/// What a device's channel `i` of `channels` plays: left and right in turn, and both on the middle speaker and the
/// subwoofer of a surround set, and on a single speaker.
pub fn channel(i: usize, channels: usize, [left, right]: [f32; 2]) -> f32 {
    let both = match channels {
        1 => true,
        3 | 5 => i == 2,
        7 => (2..=4).contains(&i),
        6.. => i == 2 || i == 3,
        _ => false,
    };
    if both {
        (left + right) / 2.0
    // With an odd number of speakers, those behind the middle one count from it.
    } else if (i % 2 == 0) == (channels % 2 == 0 || i < 2) {
        left
    } else {
        right
    }
}

struct Speaker {
    jitter: Jitter,
    decoder: Decoder,
    /// How the newest frame is to be played, and where proximity fades out.
    mode: u8,
    range_m: f32,
}

#[derive(Default)]
pub struct Mixer {
    speakers: BTreeMap<u8, Speaker>,
    me: Option<[f64; 3]>,
    places: BTreeMap<u8, [f64; 3]>,
    pending: VecDeque<[f32; 2]>,
    buses: Buses,
    /// Frames mixed so far (the mixer's clock, 20 ms each).
    pub frames: u64,
}

impl Mixer {
    /// A frame from the link.
    pub fn push(&mut self, speaker: u8, mode: u8, range_m: f32, seq: u16, frame: Vec<u8>) {
        let s = self.speakers.entry(speaker).or_insert_with(|| Speaker { jitter: Jitter::default(), decoder: Decoder::new(), mode, range_m });
        s.mode = mode;
        s.range_m = range_m;
        s.jitter.push(seq, frame);
    }

    /// Drops what is held of `speaker` (a `VoiceEnd`, or it left).
    pub fn flush(&mut self, speaker: u8) {
        self.speakers.remove(&speaker);
    }

    /// Drops everything held (our own `VoiceEnd`, a new session).
    pub fn flush_all(&mut self) {
        self.speakers.clear();
        self.pending.clear();
        self.buses.clear();
    }

    pub fn set_me(&mut self, pos: [f64; 3]) {
        self.me = Some(pos);
    }

    pub fn set_place(&mut self, id: u8, pos: [f64; 3]) {
        self.places.insert(id, pos);
    }

    pub fn forget(&mut self, id: u8) {
        self.places.remove(&id);
        self.flush(id);
    }

    pub fn speakers(&self) -> usize {
        self.speakers.len()
    }

    fn distance(&self, id: u8) -> Option<f32> {
        let (a, b) = (self.me?, self.places.get(&id)?);
        Some(((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt() as f32)
    }

    /// Mixes the next 20 ms into `out` and marks who talked in `ctl`.
    pub fn mix_frame(&mut self, ctl: &mut ControlState, out: &mut [[f32; 2]; FRAME]) {
        self.gather(ctl, out);
        self.finish(out);
    }

    /// The first half: decodes the voices, into `out` or their submix.
    fn gather(&mut self, ctl: &mut ControlState, out: &mut [[f32; 2]; FRAME]) {
        out.fill([0.0; 2]);
        self.frames += 1;
        self.buses.update(&ctl.submixes);
        let mut buf = [0f32; FRAME];
        let ids: Vec<u8> = self.speakers.keys().copied().collect();
        for id in ids {
            let dist = self.distance(id);
            let s = self.speakers.get_mut(&id).expect("listed");
            let packet = match s.jitter.pop() {
                Pop::Idle => continue,
                Pop::Lost => None,
                Pop::Frame(f) => Some(f),
            };
            s.decoder.decode(packet.as_deref(), &mut buf);
            if packet.is_some() {
                ctl.last_heard.insert(id, ctl.now_ms);
            }
            let mut gain = ctl.gain_for(id);
            if s.mode == voice_mode::PROXIMITY {
                let max = if ctl.output_distance > 0.0 { ctl.output_distance } else { s.range_m };
                gain *= dist.map_or(1.0, |d| falloff(d, max));
            }
            if gain <= 0.0 {
                continue;
            }
            if let Some(submix) = ctl.submixes.of(id) {
                self.buses.feed(submix, &buf, gain);
                continue;
            }
            for (o, b) in out.iter_mut().zip(buf.iter()) {
                *o = o.map(|o| o + b * gain);
            }
        }
    }

    /// The second: the submixes' effects, and the limiter.
    fn finish(&mut self, out: &mut [[f32; 2]; FRAME]) {
        self.buses.run(out);
        // A gentle limiter instead of hard clipping when several talk at once.
        for o in out.iter_mut().flatten() {
            if o.abs() > 0.9 {
                *o = o.signum() * (0.9 + 0.1 * ((o.abs() - 0.9) * 10.0).tanh());
            }
        }
    }

    /// Fills `out` (48 kHz, left and right) from the mix, mixing whole frames as needed.
    pub fn render(&mut self, ctl: &mut ControlState, out: &mut [[f32; 2]]) {
        let mut frame = [[0f32; 2]; FRAME];
        for o in out.iter_mut() {
            if self.pending.is_empty() {
                self.mix_frame(ctl, &mut frame);
                self.pending.extend(frame.iter());
            }
            *o = self.pending.pop_front().unwrap_or_default();
        }
    }
}

/// [`Mixer::render`] for the sound device: scripts and the net thread get the controls back before the effects run.
pub fn render_shared(control: &Control, mixer: &SharedMixer, out: &mut [[f32; 2]]) {
    let mut frame = [[0f32; 2]; FRAME];
    let mut at = 0;
    while at < out.len() {
        // The controls first, as in `engine.rs`.
        let mut ctl = control.lock();
        let mut m = mixer.lock();
        if m.pending.is_empty() {
            m.gather(&mut ctl, &mut frame);
            drop(ctl);
            m.finish(&mut frame);
            m.pending.extend(frame.iter());
        }
        while let Some(v) = (at < out.len()).then(|| m.pending.pop_front()).flatten() {
            out[at] = v;
            at += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::Encoder;
    use voice_mode::{DIRECT, PROXIMITY};

    fn tone(frame: usize) -> [f32; FRAME] {
        let mut f = [0f32; FRAME];
        for (i, s) in f.iter_mut().enumerate() {
            let t = (frame * FRAME + i) as f32 / 48_000.0;
            *s = 0.3 * (2.0 * std::f32::consts::PI * 440.0 * t).sin();
        }
        f
    }

    fn level(m: &mut Mixer, ctl: &mut ControlState, frames: usize) -> f32 {
        let mut out = [[0f32; 2]; FRAME];
        let mut sum = 0.0;
        for _ in 0..frames {
            m.mix_frame(ctl, &mut out);
            sum += crate::gate::rms(&out.map(|o| o[0]));
        }
        sum / frames as f32
    }

    fn feed(m: &mut Mixer, id: u8, mode: u8, range: f32, n: usize) {
        let mut e = Encoder::new(48_000);
        for f in 0..n {
            m.push(id, mode, range, f as u16, e.encode(&tone(f)).unwrap());
        }
    }

    #[test]
    fn falloff_curve() {
        assert_eq!(falloff(0.0, 15.0), 1.0);
        assert_eq!(falloff(2.0, 15.0), 1.0);
        assert!(falloff(7.5, 15.0) > 0.2 && falloff(7.5, 15.0) < 0.5);
        assert_eq!(falloff(15.0, 15.0), 0.0);
        assert_eq!(falloff(99.0, 15.0), 0.0);
        assert_eq!(falloff(5.0, 0.0), 1.0);
        let mut last = 1.0;
        for d in 0..30 {
            let g = falloff(d as f32 * 0.5, 15.0);
            assert!(g <= last);
            last = g;
        }
    }

    /// Speaker `id` talks for `n` frames, one arriving per frame mixed (as on a live link); the mean level of the
    /// second half of what is heard.
    fn play(m: &mut Mixer, ctl: &mut ControlState, id: u8, mode: u8, range: f32, n: usize) -> f32 {
        let mut e = Encoder::new(48_000);
        let mut out = [[0f32; 2]; FRAME];
        let mut levels = Vec::new();
        for f in 0..n {
            m.push(id, mode, range, f as u16, e.encode(&tone(f)).unwrap());
            m.mix_frame(ctl, &mut out);
            levels.push(crate::gate::rms(&out.map(|o| o[0])));
        }
        m.flush(id);
        levels[n / 2..].iter().sum::<f32>() / (n - n / 2) as f32
    }

    /// What the device plays is what `render` gives, however the frames are cut.
    #[test]
    fn the_device_gets_the_same_sound() {
        let mut ctl = ControlState::default();
        let (control, shared, mut m) = (Control::default(), SharedMixer::default(), Mixer::default());
        for c in [&mut ctl, &mut *control.lock()] {
            let id = c.submixes.create("radio", "a").unwrap();
            c.submixes.radio(id, 0).unwrap();
            c.submixes.param(id, 0, crate::submix::Param::Default, 1.0).unwrap();
            c.submixes.connect(id, 0).unwrap();
            assert!(c.submixes.set_player(2, id, "a"));
        }
        feed(&mut m, 2, DIRECT, 0.0, 8);
        feed(&mut shared.lock(), 2, DIRECT, 0.0, 8);
        let (mut a, mut b) = (vec![[0f32; 2]; 6000], vec![[0f32; 2]; 6000]);
        m.render(&mut ctl, &mut a);
        for part in b.chunks_mut(441) {
            render_shared(&control, &shared, part);
        }
        assert!(a == b && a.iter().any(|s| s[0].abs() > 0.05));
        assert!(control.lock().talking(2));
    }

    #[test]
    fn surround_speakers_keep_their_side() {
        let on = |n: usize| (0..n).map(|i| channel(i, n, [1.0, 0.0])).collect::<Vec<_>>();
        assert_eq!(on(2), [1.0, 0.0]);
        assert_eq!(on(4), [1.0, 0.0, 1.0, 0.0]);
        assert_eq!(on(5), [1.0, 0.0, 0.5, 1.0, 0.0]);
        assert_eq!(on(6), [1.0, 0.0, 0.5, 0.5, 1.0, 0.0]);
        assert_eq!(on(7), [1.0, 0.0, 0.5, 0.5, 0.5, 1.0, 0.0]);
        assert_eq!(on(8), [1.0, 0.0, 0.5, 0.5, 1.0, 0.0, 1.0, 0.0]);
    }

    /// Distance, direct mode, local mute, volume override and the output distance all change what is heard.
    #[test]
    fn gains_and_distance() {
        let mut ctl = ControlState::default();
        let mut m = Mixer::default();
        m.set_me([0.0, 0.0, 0.0]);
        m.set_place(2, [1.0, 0.0, 0.0]);
        m.set_place(3, [12.0, 0.0, 0.0]);
        m.set_place(4, [200.0, 0.0, 0.0]);
        let near = play(&mut m, &mut ctl, 2, PROXIMITY, 15.0, 40);
        assert!(near > 0.15, "{near}");
        assert!(ctl.talking(2));
        let far = play(&mut m, &mut ctl, 3, PROXIMITY, 15.0, 40);
        assert!(far > 0.0 && far < near * 0.2, "{far} vs {near}");
        // A radio voice 200 m away plays at full volume.
        let radio = play(&mut m, &mut ctl, 4, DIRECT, 0.0, 40);
        assert!(radio > near * 0.8, "{radio}");
        // Muted locally: silent. A volume override halves it.
        ctl.muted.insert(4);
        assert_eq!(play(&mut m, &mut ctl, 4, DIRECT, 0.0, 40), 0.0);
        ctl.muted.clear();
        ctl.set_volume(4, 0.5);
        let half = play(&mut m, &mut ctl, 4, DIRECT, 0.0, 40);
        assert!((half - radio * 0.5).abs() < radio * 0.15, "{half} vs {radio}");
        // The receiver's output distance overrides the speaker's range: 12 m away fades out at 10 m.
        ctl.output_distance = 10.0;
        assert_eq!(play(&mut m, &mut ctl, 3, PROXIMITY, 100.0, 40), 0.0);
    }

    #[test]
    fn flush_stops_a_voice_at_once() {
        let mut ctl = ControlState::default();
        let mut m = Mixer::default();
        feed(&mut m, 2, DIRECT, 0.0, 40);
        assert!(level(&mut m, &mut ctl, 5) > 0.0);
        m.flush(2);
        assert_eq!(level(&mut m, &mut ctl, 5), 0.0);
        feed(&mut m, 2, DIRECT, 0.0, 10);
        m.flush_all();
        assert_eq!(m.speakers(), 0);
    }

    #[test]
    fn render_pulls_any_length() {
        let mut ctl = ControlState::default();
        let mut m = Mixer::default();
        feed(&mut m, 2, DIRECT, 0.0, 40);
        let mut out = vec![[0f32; 2]; 441];
        for _ in 0..50 {
            m.render(&mut ctl, &mut out);
        }
        assert!(m.frames >= 22 && m.frames <= 24, "{}", m.frames);
    }

    /// How strongly each of `hz` comes through for each ear, when player 2 says all of them at once: 1.0 is unchanged.
    fn heard(ctl: &mut ControlState, hz: &[f32]) -> Vec<[f32; 2]> {
        let mut m = Mixer::default();
        let mut e = Encoder::new(96_000);
        let mut out = [[0f32; 2]; FRAME];
        let share = 0.5 / hz.len() as f32;
        let mut said = Vec::new();
        for f in 0..50 {
            let voice: [f32; FRAME] = std::array::from_fn(|i| hz.iter().map(|h| share * (std::f32::consts::TAU * h * (f * FRAME + i) as f32 / 48_000.0).sin()).sum());
            m.push(2, DIRECT, 0.0, f as u16, e.encode(&voice).unwrap());
            m.mix_frame(ctl, &mut out);
            if f >= 25 {
                said.extend(out);
            }
        }
        // Goertzel's sum over half a second: a whole number of turns of every even frequency.
        let part = |ear: usize, h: f32| {
            let (mut re, mut im) = (0f64, 0f64);
            for (i, s) in said.iter().enumerate() {
                let a = std::f64::consts::TAU * f64::from(h) * i as f64 / 48_000.0;
                re += f64::from(s[ear]) * a.cos();
                im += f64::from(s[ear]) * a.sin();
            }
            (2.0 * re.hypot(im) / said.len() as f64) as f32 / share
        };
        hz.iter().map(|h| [part(0, *h), part(1, *h)]).collect()
    }

    fn submix(ctl: &mut ControlState, name: &str, to: i32) -> i32 {
        let id = ctl.submixes.create(name, "test").unwrap();
        ctl.submixes.connect(id, to).unwrap();
        id
    }

    /// The radio keeps a voice's middle and takes its bottom and top; other players are heard as they are.
    #[test]
    fn a_radio_effect_cuts_the_voice_to_its_band() {
        use crate::submix::Param;
        let tones = [100.0, 1000.0, 8000.0];
        let mut ctl = ControlState::default();
        let plain = heard(&mut ctl, &tones);
        assert!(plain.iter().all(|p| p[0] > 0.7 && p[0] < 1.3), "{plain:?}");
        let radio = submix(&mut ctl, "radio", 1);
        ctl.submixes.radio(radio, 1).unwrap();
        ctl.submixes.set_player(3, radio, "test");
        assert_eq!(heard(&mut ctl, &tones), plain, "3 has it, not 2");
        ctl.submixes.set_player(2, radio, "test");
        let off = heard(&mut ctl, &tones);
        assert!(off.iter().zip(&plain).all(|(a, b)| (a[0] - b[0]).abs() < 0.01), "not enabled yet: {off:?}");
        ctl.submixes.param(radio, 1, Param::Default, 1.0).unwrap();
        ctl.submixes.param(radio, 1, Param::Fudge, 0.0).unwrap();
        let on = heard(&mut ctl, &tones);
        assert!(on[0][0] < 0.02 && on[2][0] < 0.05, "30 dB down: {on:?}");
        assert!((on[1][0] / plain[1][0] - 1.0).abs() < 0.1 && on[1][0] == on[1][1], "{on:?}");
        // A wider band lets the top through again.
        ctl.submixes.param(radio, 1, Param::High, 12_000.0).unwrap();
        ctl.submixes.param(radio, 1, Param::OutHigh, 20_000.0).unwrap();
        assert!(heard(&mut ctl, &tones)[2][0] > 0.6);
        ctl.submixes.set_player(2, -1, "test");
        assert_eq!(heard(&mut ctl, &tones), plain);
    }

    #[test]
    fn ring_modulation_moves_a_tone_to_both_sides() {
        use crate::submix::Param;
        let mut ctl = ControlState::default();
        let id = submix(&mut ctl, "robot", 0);
        ctl.submixes.radio(id, 0).unwrap();
        for (p, v) in [(Param::Enabled, 1.0), (Param::Fudge, 0.0), (Param::ModFreq, 200.0), (Param::ModMix, 1.0)] {
            ctl.submixes.param(id, 0, p, v).unwrap();
        }
        ctl.submixes.set_everyone(id, "test");
        // 1000 Hz alone, looked for at 800 and 1200.
        let mut m = Mixer::default();
        let mut e = Encoder::new(96_000);
        let mut out = [[0f32; 2]; FRAME];
        let mut said = Vec::new();
        for f in 0..50 {
            m.push(2, DIRECT, 0.0, f as u16, e.encode(&std::array::from_fn(|i| 0.3 * (std::f32::consts::TAU * 1000.0 * (f * FRAME + i) as f32 / 48_000.0).sin())).unwrap());
            m.mix_frame(&mut ctl, &mut out);
            if f >= 25 {
                said.extend(out.map(|o| f64::from(o[0])));
            }
        }
        let at = |h: f64| {
            let (re, im) = said.iter().enumerate().fold((0.0, 0.0), |(re, im), (i, s)| {
                let a = std::f64::consts::TAU * h * i as f64 / 48_000.0;
                (re + s * a.cos(), im + s * a.sin())
            });
            2.0 * f64::hypot(re, im) / said.len() as f64
        };
        assert!(at(800.0) > 0.1 && at(1200.0) > 0.1 && at(1000.0) < 0.01, "{} {} {}", at(800.0), at(1000.0), at(1200.0));
    }

    /// One ear, a submix that leads into another, and one that leads nowhere.
    #[test]
    fn ears_and_connections() {
        let mut ctl = ControlState::default();
        let ear = submix(&mut ctl, "ear", 0);
        ctl.submixes.volumes(ear, 0, [1.0, 0.0]).unwrap();
        ctl.submixes.set_player(2, ear, "test");
        let h = heard(&mut ctl, &[1000.0])[0];
        assert!(h[0] > 0.7 && h[1] == 0.0, "{h:?}");
        let first = submix(&mut ctl, "first", ear);
        ctl.submixes.volumes(first, 0, [0.5, 1.0]).unwrap();
        ctl.submixes.set_player(2, first, "test");
        let through = heard(&mut ctl, &[1000.0])[0];
        assert!((through[0] / h[0] - 0.5).abs() < 0.02 && through[1] == 0.0, "{through:?}");
        let nowhere = ctl.submixes.create("nowhere", "test").unwrap();
        ctl.submixes.set_player(2, nowhere, "test");
        assert_eq!(heard(&mut ctl, &[1000.0]), [[0.0; 2]]);
        // Its maker stops: the voice is as it was before.
        ctl.submixes.forget("test");
        let h = heard(&mut ctl, &[1000.0])[0];
        assert!(h[0] > 0.7 && h[0] == h[1], "{h:?}");
    }

    #[test]
    fn mutes_and_volumes_count_before_the_submix() {
        let mut ctl = ControlState::default();
        let id = submix(&mut ctl, "a", 0);
        ctl.submixes.set_everyone(id, "test");
        let full = heard(&mut ctl, &[1000.0])[0][0];
        ctl.set_volume(2, 0.5);
        assert!((heard(&mut ctl, &[1000.0])[0][0] / full - 0.5).abs() < 0.02);
        ctl.muted.insert(2);
        assert_eq!(heard(&mut ctl, &[1000.0]), [[0.0; 2]]);
    }

    #[test]
    fn device_channels() {
        let play = |n: usize| (0..n).map(|i| channel(i, n, [1.0, 0.0])).collect::<Vec<_>>();
        assert_eq!(play(1), [0.5]);
        assert_eq!(play(2), [1.0, 0.0]);
        assert_eq!(play(4), [1.0, 0.0, 1.0, 0.0]);
        assert_eq!(play(6), [1.0, 0.0, 0.5, 0.5, 1.0, 0.0]);
        assert!((0..8).all(|i| channel(i, 8, [0.3, 0.3]) == 0.3));
    }

    /// 16 players talk at once, each through a submix of its own with every effect slot in use.
    #[test]
    fn sixteen_speakers_with_effects_keep_up() {
        use crate::submix::{Param, MAX_SLOTS};
        const FRAMES: usize = 100;
        let mut e = Encoder::new(48_000);
        let voice: Vec<Vec<u8>> = (0..FRAMES).map(|f| e.encode(&tone(f)).unwrap()).collect();
        let took = |ctl: &mut ControlState| {
            let mut m = Mixer::default();
            let mut out = [[0f32; 2]; FRAME];
            let t = std::time::Instant::now();
            for (f, v) in voice.iter().enumerate() {
                for id in 0..16 {
                    m.push(id, DIRECT, 0.0, f as u16, v.clone());
                }
                m.mix_frame(ctl, &mut out);
            }
            assert!(crate::gate::rms(&out.map(|o| o[0])) > 0.1);
            t.elapsed().as_secs_f64() * 1000.0 / FRAMES as f64
        };
        let mut ctl = ControlState::default();
        let plain = took(&mut ctl);
        for id in 0..16u8 {
            let s = submix(&mut ctl, &format!("s{id}"), 0);
            for slot in 0..MAX_SLOTS {
                ctl.submixes.radio(s, slot).unwrap();
                ctl.submixes.param(s, slot, Param::Default, 1.0).unwrap();
                ctl.submixes.param(s, slot, Param::ModMix, 0.1).unwrap();
            }
            ctl.submixes.set_player(id, s, "test");
        }
        let with = took(&mut ctl);
        println!("16 speakers, one 20 ms frame: {plain:.3} ms, with 64 radio effects {with:.3} ms");
        // Far from tight even for a debug build on a busy machine: this catches something that doesn't scale.
        assert!(with - plain < 200.0, "{plain} {with}");
    }
}
