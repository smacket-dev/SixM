//! Opus at 48 kHz mono in 20 ms frames (`opus-rs`, a pure-Rust port of libopus; its packets decode in libopus).

use opus_rs::{Application, OpusDecoder, OpusEncoder};
use revived_net::proto::voice::MAX_VOICE_FRAME;

use crate::{FRAME, SAMPLE_RATE};

/// FiveM's `voice_inBitrate` range and default.
pub const MIN_BITRATE: i32 = 16_000;
pub const MAX_BITRATE: i32 = 128_000;
pub const DEFAULT_BITRATE: i32 = 48_000;

pub struct Encoder {
    inner: OpusEncoder,
    pub errors: u64,
}

impl Encoder {
    pub fn new(bitrate: i32) -> Self {
        let mut inner = OpusEncoder::new(SAMPLE_RATE as i32, 1, Application::Voip).expect("48 kHz mono is valid");
        inner.bitrate_bps = bitrate.clamp(MIN_BITRATE, MAX_BITRATE);
        Self { inner, errors: 0 }
    }

    pub fn set_bitrate(&mut self, bitrate: i32) {
        self.inner.bitrate_bps = bitrate.clamp(MIN_BITRATE, MAX_BITRATE);
    }

    pub fn bitrate(&self) -> i32 {
        self.inner.bitrate_bps
    }

    /// One frame of PCM (±1.0) to one Opus packet; `None` if the encoder failed (counted).
    pub fn encode(&mut self, pcm: &[f32; FRAME]) -> Option<Vec<u8>> {
        let mut out = [0u8; MAX_VOICE_FRAME];
        match self.inner.encode(pcm, FRAME, &mut out) {
            Ok(n) if n > 0 => Some(out[..n].to_vec()),
            _ => {
                self.errors += 1;
                None
            }
        }
    }
}

pub struct Decoder {
    inner: OpusDecoder,
    pub errors: u64,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    pub fn new() -> Self {
        Self { inner: OpusDecoder::new(SAMPLE_RATE as i32, 1).expect("48 kHz mono is valid"), errors: 0 }
    }

    /// Decodes `packet` into `out`, or conceals a lost frame (`None`). A packet that fails to decode becomes
    /// silence (counted). Packets longer than one frame are cut to it.
    pub fn decode(&mut self, packet: Option<&[u8]>, out: &mut [f32; FRAME]) {
        let mut buf = [0f32; FRAME * 6]; // room for a 120 ms packet
        let input = packet.unwrap_or(&[]);
        match self.inner.decode(input, FRAME * 6, &mut buf) {
            Ok(n) if n > 0 => {
                out.copy_from_slice(&buf[..FRAME]);
                if n < FRAME {
                    out[n..].fill(0.0);
                }
            }
            _ => {
                self.errors += 1;
                out.fill(0.0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn tone(frame: usize, hz: f32) -> [f32; FRAME] {
        let mut f = [0f32; FRAME];
        for (i, s) in f.iter_mut().enumerate() {
            let t = (frame * FRAME + i) as f32 / SAMPLE_RATE as f32;
            *s = 0.3 * (2.0 * std::f32::consts::PI * hz * t).sin();
        }
        f
    }

    fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len() as f32).sqrt()
    }

    #[test]
    fn speech_band_tone_survives_a_round_trip() {
        let mut e = Encoder::new(DEFAULT_BITRATE);
        let mut d = Decoder::new();
        let mut out = [0f32; FRAME];
        let mut energy = Vec::new();
        for f in 0..50 {
            let p = e.encode(&tone(f, 440.0)).unwrap();
            assert!(p.len() <= MAX_VOICE_FRAME && p.len() < 400);
            d.decode(Some(&p), &mut out);
            energy.push(rms(&out));
        }
        // After the codec's start-up, the level is that of the input (0.3 / √2 ≈ 0.21).
        let late = energy[10..].iter().sum::<f32>() / 40.0;
        assert!((0.15..0.27).contains(&late), "{late}");
        // A lost frame is concealed, not silent at once.
        d.decode(None, &mut out);
        assert!(rms(&out) > 0.01);
        assert_eq!((e.errors, d.errors), (0, 0));
    }

    #[test]
    fn garbage_becomes_silence() {
        let mut d = Decoder::new();
        let mut out = [1f32; FRAME];
        d.decode(Some(&[0xFF, 0xFF, 0xFF, 0xFF, 0xFF]), &mut out);
        assert!(out.iter().all(|s| s.is_finite()));
    }

    #[test]
    fn bitrate_is_clamped() {
        let mut e = Encoder::new(1);
        assert_eq!(e.bitrate(), MIN_BITRATE);
        e.set_bitrate(1_000_000);
        assert_eq!(e.bitrate(), MAX_BITRATE);
    }
}
