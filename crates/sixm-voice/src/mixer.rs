//! Mixes every speaker into one 48 kHz mono stream: jitter buffer, decoder, gain, local mute and distance
//! falloff per speaker. The playback device pulls from it at its own pace ([`Mixer::render`]).

use std::collections::{BTreeMap, VecDeque};

use revived_net::proto::voice::voice_mode;

use crate::codec::Decoder;
use crate::control::ControlState;
use crate::jitter::{Jitter, Pop};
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
    pending: VecDeque<f32>,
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
    pub fn mix_frame(&mut self, ctl: &mut ControlState, out: &mut [f32; FRAME]) {
        out.fill(0.0);
        self.frames += 1;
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
            for (o, b) in out.iter_mut().zip(buf.iter()) {
                *o += b * gain;
            }
        }
        // A gentle limiter instead of hard clipping when several talk at once.
        for o in out.iter_mut() {
            if o.abs() > 0.9 {
                *o = o.signum() * (0.9 + 0.1 * ((o.abs() - 0.9) * 10.0).tanh());
            }
        }
    }

    /// Fills `out` (48 kHz mono) from the mix, mixing whole frames as needed.
    pub fn render(&mut self, ctl: &mut ControlState, out: &mut [f32]) {
        let mut frame = [0f32; FRAME];
        for o in out.iter_mut() {
            if self.pending.is_empty() {
                self.mix_frame(ctl, &mut frame);
                self.pending.extend(frame.iter());
            }
            *o = self.pending.pop_front().unwrap_or(0.0);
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
        let mut out = [0f32; FRAME];
        let mut sum = 0.0;
        for _ in 0..frames {
            m.mix_frame(ctl, &mut out);
            sum += crate::gate::rms(&out);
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
        let mut out = [0f32; FRAME];
        let mut levels = Vec::new();
        for f in 0..n {
            m.push(id, mode, range, f as u16, e.encode(&tone(f)).unwrap());
            m.mix_frame(ctl, &mut out);
            levels.push(crate::gate::rms(&out));
        }
        m.flush(id);
        levels[n / 2..].iter().sum::<f32>() / (n - n / 2) as f32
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
        let mut out = vec![0f32; 441];
        for _ in 0..50 {
            m.render(&mut ctl, &mut out);
        }
        assert!(m.frames >= 22 && m.frames <= 24, "{}", m.frames);
    }
}
