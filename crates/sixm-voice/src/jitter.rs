//! One speaker's jitter buffer: frames by sequence number, played at the audio device's pace.

use std::collections::BTreeMap;

/// Frames held before playback starts (60 ms).
pub const START_DEPTH: usize = 3;
/// More than this many held and the oldest are skipped, so latency can't grow without bound (200 ms).
pub const MAX_DEPTH: usize = 10;
/// Missing frames concealed in a row before the speaker is taken as silent.
pub const MAX_CONCEALED: u32 = 5;

#[derive(Debug, PartialEq, Eq)]
pub enum Pop {
    /// Play this frame.
    Frame(Vec<u8>),
    /// A frame is missing: conceal it.
    Lost,
    /// Nothing to play.
    Idle,
}

#[derive(Default)]
pub struct Jitter {
    frames: BTreeMap<u64, Vec<u8>>,
    /// Extended number of the newest frame seen.
    newest: Option<u64>,
    /// Extended number of the next frame to play, once playing.
    next: Option<u64>,
    concealed: u32,
    /// Frames that came after their turn (dropped).
    pub late: u64,
    /// Frames skipped to keep latency down.
    pub skipped: u64,
}

impl Jitter {
    fn extend(&mut self, seq: u16) -> u64 {
        match self.newest {
            None => (1 << 32) + u64::from(seq), // room below for reordered early frames
            Some(n) => {
                let d = seq.wrapping_sub(n as u16) as i16;
                (n as i64 + i64::from(d)).max(0) as u64
            }
        }
    }

    pub fn push(&mut self, seq: u16, frame: Vec<u8>) {
        let x = self.extend(seq);
        if self.next.is_some_and(|n| x < n) || self.frames.contains_key(&x) {
            self.late += 1;
            return;
        }
        self.newest = Some(self.newest.map_or(x, |n| n.max(x)));
        self.frames.insert(x, frame);
        while self.frames.len() > MAX_DEPTH {
            let (&k, _) = self.frames.iter().next().expect("not empty");
            self.frames.remove(&k);
            self.skipped += 1;
            if let Some(n) = &mut self.next {
                *n = (*n).max(k + 1);
            }
        }
    }

    /// The next 20 ms of this speaker.
    pub fn pop(&mut self) -> Pop {
        let next = match self.next {
            Some(n) => n,
            None => {
                if self.frames.len() < START_DEPTH {
                    return Pop::Idle;
                }
                *self.frames.keys().next().expect("not empty")
            }
        };
        if let Some(f) = self.frames.remove(&next) {
            self.next = Some(next + 1);
            self.concealed = 0;
            return Pop::Frame(f);
        }
        self.concealed += 1;
        if self.frames.is_empty() && self.concealed > MAX_CONCEALED {
            // The speaker stopped: wait to fill up again when it talks next.
            self.next = None;
            self.concealed = 0;
            return Pop::Idle;
        }
        self.next = Some(next + 1);
        Pop::Lost
    }

    /// Drops everything held (a `VoiceEnd`).
    pub fn clear(&mut self) {
        self.frames.clear();
        self.newest = None;
        self.next = None;
        self.concealed = 0;
    }

    pub fn held(&self) -> usize {
        self.frames.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(n: u8) -> Vec<u8> {
        vec![n]
    }

    #[test]
    fn waits_reorders_and_conceals() {
        let mut j = Jitter::default();
        j.push(10, f(10));
        j.push(12, f(12));
        assert_eq!(j.pop(), Pop::Idle, "fills to 3 first");
        j.push(11, f(11));
        assert_eq!(j.pop(), Pop::Frame(f(10)));
        assert_eq!(j.pop(), Pop::Frame(f(11)));
        assert_eq!(j.pop(), Pop::Frame(f(12)));
        j.push(14, f(14));
        assert_eq!(j.pop(), Pop::Lost, "13 never came");
        assert_eq!(j.pop(), Pop::Frame(f(14)));
        j.push(13, f(13));
        assert_eq!(j.late, 1, "13 came after its turn");
        for _ in 0..MAX_CONCEALED {
            assert_eq!(j.pop(), Pop::Lost);
        }
        assert_eq!(j.pop(), Pop::Idle, "a speaker that stopped goes idle");
    }

    #[test]
    fn wraps_and_bounds_latency() {
        let mut j = Jitter::default();
        for s in 65530u16..65535 {
            j.push(s, f(s as u8));
        }
        assert_eq!(j.pop(), Pop::Frame(f(250)));
        for s in 65535u16..=65535 {
            j.push(s, f(0xFF));
        }
        for s in 0u16..20 {
            j.push(s, f(s as u8));
        }
        assert!(j.held() <= MAX_DEPTH);
        assert!(j.skipped > 0);
        // Playback goes on from the oldest frame still held, across the wrap.
        let Pop::Frame(first) = j.pop() else { panic!() };
        assert_eq!(first, f(10));
        j.clear();
        assert_eq!(j.pop(), Pop::Idle);
    }
}
