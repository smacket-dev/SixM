//! A streaming linear resampler, enough for speech between a device's rate and 48 kHz.

pub struct Resampler {
    /// Input samples per output sample.
    step: f64,
    pos: f64,
    last: f32,
}

impl Resampler {
    pub fn new(from_hz: u32, to_hz: u32) -> Self {
        Self { step: f64::from(from_hz.max(1)) / f64::from(to_hz.max(1)), pos: 0.0, last: 0.0 }
    }

    /// Resamples `input` (continuing from the previous call) and appends to `out`.
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        if (self.step - 1.0).abs() < 1e-9 {
            out.extend_from_slice(input);
            return;
        }
        // Positions are in input samples, -1 being the last sample of the previous call.
        while self.pos < input.len() as f64 - 1.0 + 1.0 {
            let i = self.pos.floor();
            let frac = (self.pos - i) as f32;
            let i = i as isize;
            let a = if i < 0 { self.last } else { input[i as usize] };
            let b = if i + 1 < 0 { self.last } else if ((i + 1) as usize) < input.len() { input[(i + 1) as usize] } else { break };
            out.push(a + (b - a) * frac);
            self.pos += self.step;
        }
        self.pos -= input.len() as f64;
        if let Some(&l) = input.last() {
            self.last = l;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates_come_out_right() {
        for (from, to) in [(44_100, 48_000), (48_000, 44_100), (16_000, 48_000), (48_000, 48_000), (96_000, 48_000)] {
            let mut r = Resampler::new(from, to);
            let mut out = Vec::new();
            for _ in 0..100 {
                let chunk: Vec<f32> = (0..(from / 100) as usize).map(|i| (i as f32 * 0.01).sin()).collect();
                r.process(&chunk, &mut out);
            }
            let want = to as i64;
            assert!((out.len() as i64 - want).abs() <= 4, "{from}->{to}: {}", out.len());
            assert!(out.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
        }
    }
}
