//! Decides which captured frames are sent: push-to-talk or voice activity, with a hang after the key is let go
//! or the voice drops, so the end of a word isn't clipped.

use crate::control::InputMode;

/// Frames kept open after the key is released or the level drops (200 ms).
pub const HANG_FRAMES: u32 = 10;

#[derive(Default)]
pub struct Gate {
    hang: u32,
}

impl Gate {
    /// Whether to send a frame of level `rms`.
    pub fn open(&mut self, mode: InputMode, ptt_down: bool, rms: f32, threshold: f32) -> bool {
        let wants = match mode {
            InputMode::PushToTalk => ptt_down,
            InputMode::VoiceActivity => rms >= threshold,
        };
        if wants {
            self.hang = HANG_FRAMES;
            return true;
        }
        if self.hang > 0 {
            self.hang -= 1;
            return true;
        }
        false
    }

    pub fn close(&mut self) {
        self.hang = 0;
    }
}

pub fn rms(pcm: &[f32]) -> f32 {
    if pcm.is_empty() {
        return 0.0;
    }
    (pcm.iter().map(|s| s * s).sum::<f32>() / pcm.len() as f32).sqrt()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_to_talk_hangs_on_briefly() {
        let mut g = Gate::default();
        assert!(!g.open(InputMode::PushToTalk, false, 1.0, 0.02), "loud but no key");
        assert!(g.open(InputMode::PushToTalk, true, 0.0, 0.02));
        let after = (0..20).filter(|_| g.open(InputMode::PushToTalk, false, 0.0, 0.02)).count();
        assert_eq!(after, HANG_FRAMES as usize);
    }

    #[test]
    fn voice_activity_follows_the_level() {
        let mut g = Gate::default();
        assert!(!g.open(InputMode::VoiceActivity, false, 0.001, 0.02));
        assert!(g.open(InputMode::VoiceActivity, false, 0.1, 0.02));
        g.close();
        assert!(!g.open(InputMode::VoiceActivity, false, 0.0, 0.02));
    }
}
