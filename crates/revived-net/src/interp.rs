//! Interpolation buffer for one remote player (blueprint §6 "Smoothing").
//!
//! Remote players are drawn `delay` behind the server clock, between the two snapshots around that
//! time. Past the newest snapshot they extrapolate along their velocity for up to
//! `max_extrapolation`, then freeze.

use std::collections::VecDeque;

use revived_proto::{PlayerState, VehicleState};

pub const DEFAULT_DELAY_US: u64 = 100_000;
pub const DEFAULT_MAX_EXTRAPOLATION_US: u64 = 250_000;
const CAPACITY: usize = 32;
/// Samples whose spacing sets the delay of a sparsely sampled player.
const GAPS: usize = 8;
/// Up to here samples count as full rate (20 a second, unevenly).
const FULL_RATE_GAP_US: u64 = 75_000;
const SAMPLE_SLACK_US: u64 = 50_000;
const MAX_SPARSE_DELAY_US: u64 = 500_000;

/// Where a sample came from, for logs and for dimming a tag.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleKind {
    /// Between two snapshots.
    Interpolated,
    /// Before the oldest snapshot we hold (just joined): the oldest one as is.
    Oldest,
    /// Past the newest snapshot, moving along its velocity.
    Extrapolated,
    /// Past the newest snapshot by more than the extrapolation limit: held still.
    Frozen,
}

pub struct InterpBuffer {
    snaps: VecDeque<(u64, PlayerState)>,
    pub delay_us: u64,
    pub max_extrapolation_us: u64,
    /// SixM v0.3: time between the newest samples, a ring, and how many were ever added.
    gaps: [u64; GAPS],
    gaps_seen: usize,
    /// Delay in use beyond `delay_us`, and the clock it was last moved at.
    extra: (u64, u64),
}

impl Default for InterpBuffer {
    fn default() -> Self {
        Self::new()
    }
}

impl InterpBuffer {
    pub fn new() -> Self {
        Self {
            snaps: VecDeque::with_capacity(CAPACITY),
            delay_us: DEFAULT_DELAY_US,
            max_extrapolation_us: DEFAULT_MAX_EXTRAPOLATION_US,
            gaps: [0; GAPS],
            gaps_seen: 0,
            extra: (0, 0),
        }
    }

    /// SixM v0.3: a server short of bandwidth (`movement_rate`) samples some players less than 20 times a second. How
    /// far behind they need to be drawn so the next sample is normally there. 0 at full rate. The median, so a lost
    /// sample or two changes nothing.
    fn sparse_delay_us(&self) -> u64 {
        if self.gaps_seen < GAPS {
            return 0;
        }
        let mut gaps = self.gaps;
        gaps.sort_unstable();
        let gap = gaps[GAPS / 2];
        if gap <= FULL_RATE_GAP_US { 0 } else { (gap + SAMPLE_SLACK_US).min(MAX_SPARSE_DELAY_US) }
    }

    /// The delay in use: `delay_us`, and what sparse samples need beyond it, which moves slowly enough that nobody
    /// seems to jump or run backwards.
    fn delay_now(&mut self, now_us: u64) -> u64 {
        let want = self.sparse_delay_us().saturating_sub(self.delay_us);
        let (had, at) = self.extra;
        let step = now_us.saturating_sub(at) / 10;
        let extra = want.clamp(had.saturating_sub(step), had.saturating_add(step));
        self.extra = (extra, now_us);
        self.delay_us + extra
    }

    pub fn len(&self) -> usize {
        self.snaps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.snaps.is_empty()
    }

    /// Server time of the newest snapshot held.
    pub fn newest_time(&self) -> Option<u64> {
        self.snaps.back().map(|(t, _)| *t)
    }

    /// Adds a snapshot taken at server time `t_us` (Snapshot time − age). Out-of-order snapshots
    /// are slotted in; a duplicate time, or one older than everything held when full, is dropped.
    pub fn push(&mut self, t_us: u64, state: PlayerState) {
        if let Some(gap) = self.newest_time().and_then(|n| t_us.checked_sub(n)).filter(|g| *g > 0) {
            self.gaps[self.gaps_seen % GAPS] = gap;
            self.gaps_seen += 1;
        }
        let i = self.snaps.partition_point(|(t, _)| *t < t_us);
        if self.snaps.get(i).is_some_and(|(t, _)| *t == t_us) {
            return;
        }
        if self.snaps.len() == CAPACITY {
            if i == 0 {
                return;
            }
            self.snaps.pop_front();
            self.snaps.insert(i - 1, (t_us, state));
        } else {
            self.snaps.insert(i, (t_us, state));
        }
    }

    /// The state to draw at `server_now_us` (the synced server clock now).
    /// Also drops snapshots no longer needed.
    pub fn sample(&mut self, server_now_us: u64) -> Option<(PlayerState, SampleKind)> {
        let t = server_now_us.saturating_sub(self.delay_now(server_now_us));
        // Keep exactly one snapshot at or before t.
        while self.snaps.len() >= 2 && self.snaps[1].0 <= t {
            self.snaps.pop_front();
        }
        let (t0, s0) = *self.snaps.front()?;
        if t < t0 {
            return Some((s0, SampleKind::Oldest));
        }
        if let Some(&(t1, s1)) = self.snaps.get(1) {
            let a = (t - t0) as f64 / (t1 - t0) as f64;
            return Some((lerp_state(&s0, &s1, a), SampleKind::Interpolated));
        }
        let dt = t - t0;
        if dt > self.max_extrapolation_us {
            return Some((extrapolate(&s0, self.max_extrapolation_us), SampleKind::Frozen));
        }
        Some((extrapolate(&s0, dt), SampleKind::Extrapolated))
    }
}

fn lerp(a: f64, b: f64, t: f64) -> f64 {
    a + (b - a) * t
}

fn lerp3_f64(a: [f64; 3], b: [f64; 3], t: f64) -> [f64; 3] {
    [lerp(a[0], b[0], t), lerp(a[1], b[1], t), lerp(a[2], b[2], t)]
}

fn lerp3_f32(a: [f32; 3], b: [f32; 3], t: f64) -> [f32; 3] {
    let t = t as f32;
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, a[2] + (b[2] - a[2]) * t]
}

/// Heading the short way round, result in (-π, π].
fn lerp_angle(a: f32, b: f32, t: f64) -> f32 {
    use std::f32::consts::{PI, TAU};
    let mut d = (b - a) % TAU;
    if d > PI {
        d -= TAU;
    } else if d < -PI {
        d += TAU;
    }
    let mut r = (a + d * t as f32) % TAU;
    if r > PI {
        r -= TAU;
    } else if r <= -PI {
        r += TAU;
    }
    r
}

/// Normalised lerp, flipping `b` onto `a`'s hemisphere.
fn nlerp_quat(a: [f32; 4], b: [f32; 4], t: f64) -> [f32; 4] {
    let dot: f32 = (0..4).map(|i| a[i] * b[i]).sum();
    let sign = if dot < 0.0 { -1.0 } else { 1.0 };
    let t = t as f32;
    let mut q = [0.0f32; 4];
    for i in 0..4 {
        q[i] = a[i] + (b[i] * sign - a[i]) * t;
    }
    let n = q.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n < 1e-6 {
        return a;
    }
    q.map(|x| x / n)
}

/// Continuous fields blend; discrete ones (flags, model, move mode, ...) come from the older
/// snapshot until the newer one is reached. A vehicle part blends only if both sides have one.
fn lerp_state(a: &PlayerState, b: &PlayerState, t: f64) -> PlayerState {
    // A respawn starts a new trajectory. Keep the last corpse state until its
    // replacement reaches the render clock, even if the spawn is across town.
    if a.has(revived_proto::flags::DEAD) && !b.has(revived_proto::flags::DEAD) {
        return *a;
    }
    let mut s = *a;
    s.pos = lerp3_f64(a.pos, b.pos, t);
    s.heading = lerp_angle(a.heading, b.heading, t);
    s.vel = lerp3_f32(a.vel, b.vel, t);
    // B117: the aim direction blends only if both sides have one (yaw the short way).
    if let (Some([ya, pa]), Some([yb, pb])) = (a.aim, b.aim) {
        s.aim = Some([lerp_angle(ya, yb, t), pa + (pb - pa) * t as f32]);
    }
    if let (Some(va), Some(vb)) = (&a.vehicle, &b.vehicle) {
        s.vehicle = Some(VehicleState {
            pos: lerp3_f64(va.pos, vb.pos, t),
            rot: nlerp_quat(va.rot, vb.rot, t),
            vel: lerp3_f32(va.vel, vb.vel, t),
            angvel: lerp3_f32(va.angvel, vb.angvel, t),
            steer: va.steer + (vb.steer - va.steer) * t as f32,
            ..*va
        });
    }
    s
}

fn extrapolate(s: &PlayerState, dt_us: u64) -> PlayerState {
    let dt = dt_us as f64 / 1e6;
    let mut out = *s;
    for i in 0..3 {
        out.pos[i] += s.vel[i] as f64 * dt;
    }
    if let Some(v) = out.vehicle.as_mut() {
        for i in 0..3 {
            v.pos[i] += v.vel[i] as f64 * dt;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SixM v0.3: samples come every 150 ms in a crowd, for a player who runs in a circle and so can't be guessed.
    #[test]
    fn a_sparsely_sampled_player_is_drawn_further_back_without_jumping() {
        let on = |t: u64| {
            let a = t as f64 / 1e6 * 2.0;
            PlayerState { pos: [5.0 * a.cos(), 5.0 * a.sin(), 0.0], vel: [(-10.0 * a.sin()) as f32, (10.0 * a.cos()) as f32, 0.0], ..Default::default() }
        };
        for (gap, delay) in [(50_000u64, 100_000u64), (150_000, 200_000), (50_000, 100_000)] {
            let mut b = InterpBuffer::new();
            let (mut next, mut last, mut late) = (0, None::<[f64; 3]>, 0);
            for now in (0..10_000_000u64).step_by(16_000) {
                // Each sample takes 40 ms to arrive; now and then one is lost.
                while next + 40_000 <= now {
                    if next / gap % 11 != 5 {
                        b.push(next, on(next));
                    }
                    next += gap;
                }
                let Some((s, kind)) = b.sample(now) else { continue };
                if let Some(l) = last.replace(s.pos).filter(|_| now > 1_000_000) {
                    let step = ((s.pos[0] - l[0]).powi(2) + (s.pos[1] - l[1]).powi(2)).sqrt();
                    assert!(step < 0.5, "jumped {step} m in 16 ms at {now} (every {gap} us)");
                }
                late += usize::from(now > 5_000_000 && kind == SampleKind::Extrapolated);
            }
            assert_eq!(b.delay_us + b.extra.0, delay, "every {gap} us");
            assert!(late < 40, "{late} of 312 draws had no newer sample (every {gap} us)");
        }
    }

    fn at(x: f64, vx: f32) -> PlayerState {
        PlayerState { pos: [x, 0.0, 0.0], vel: [vx, 0.0, 0.0], ..Default::default() }
    }

    #[test]
    fn interpolates_between_snapshots_100ms_behind() {
        let mut b = InterpBuffer::new();
        b.push(1_000_000, at(0.0, 10.0));
        b.push(1_050_000, at(0.5, 10.0));
        b.push(1_100_000, at(1.0, 10.0));
        let (s, k) = b.sample(1_125_000).unwrap(); // render time 1.025 s
        assert_eq!(k, SampleKind::Interpolated);
        assert!((s.pos[0] - 0.25).abs() < 1e-9);
        let (s, _) = b.sample(1_175_000).unwrap();
        assert!((s.pos[0] - 0.75).abs() < 1e-9);
        assert_eq!(b.len(), 2, "the oldest is dropped once passed");
    }

    #[test]
    fn extrapolates_then_freezes() {
        let mut b = InterpBuffer::new();
        b.push(1_000_000, at(0.0, 10.0));
        let (s, k) = b.sample(1_200_000).unwrap(); // 100 ms past the only snapshot
        assert_eq!(k, SampleKind::Extrapolated);
        assert!((s.pos[0] - 1.0).abs() < 1e-9);
        let (s, k) = b.sample(2_000_000).unwrap();
        assert_eq!(k, SampleKind::Frozen);
        assert!((s.pos[0] - 2.5).abs() < 1e-9, "capped at 250 ms of motion");
        let (_, k) = b.sample(900_000).unwrap();
        assert_eq!(k, SampleKind::Oldest);
    }

    #[test]
    fn out_of_order_and_duplicates() {
        let mut b = InterpBuffer::new();
        b.push(1_100_000, at(1.0, 0.0));
        b.push(1_000_000, at(0.0, 0.0));
        b.push(1_050_000, at(0.5, 0.0));
        b.push(1_050_000, at(99.0, 0.0));
        assert_eq!(b.len(), 3);
        let (s, _) = b.sample(1_175_000).unwrap();
        assert!((s.pos[0] - 0.75).abs() < 1e-9);
    }

    #[test]
    fn capacity_keeps_the_newest() {
        let mut b = InterpBuffer::new();
        for i in 0..100u64 {
            b.push(i * 1000, at(i as f64, 0.0));
        }
        assert_eq!(b.len(), CAPACITY);
        b.push(0, at(-1.0, 0.0)); // older than all held: dropped
        assert_eq!(b.newest_time(), Some(99_000));
        assert_eq!(b.len(), CAPACITY);
    }

    #[test]
    fn heading_takes_the_short_way() {
        let a = 3.0f32;
        let b = -3.0f32; // 0.28 rad apart across ±π
        let mid = lerp_angle(a, b, 0.5);
        assert!((mid.abs() - std::f32::consts::PI).abs() < 1e-5, "mid = {mid}");
        assert!((lerp_angle(0.1, 0.3, 0.5) - 0.2).abs() < 1e-6);
    }

    #[test]
    fn distant_respawn_starts_at_the_first_live_snapshot() {
        let mut buffer = InterpBuffer::new();
        let mut corpse = at(0.0, 0.0);
        corpse.set(revived_proto::flags::DEAD, true);
        let respawn = at(1000.0, 0.0);
        buffer.push(1_000_000, corpse);
        buffer.push(1_050_000, respawn);
        let delay = buffer.delay_us;
        let (before, _) = buffer.sample(1_025_000 + delay).unwrap();
        assert!(before.has(revived_proto::flags::DEAD));
        assert_eq!(before.pos, corpse.pos);
        let (after, _) = buffer.sample(1_050_000 + delay).unwrap();
        assert!(!after.has(revived_proto::flags::DEAD));
        assert_eq!(after.pos, respawn.pos);
    }

    #[test]
    fn vehicle_rotation_stays_unit_length() {
        let va = VehicleState { rot: [0.0, 0.0, 0.0, 1.0], ..Default::default() };
        let vb = VehicleState { rot: [0.0, 0.0, -std::f32::consts::FRAC_1_SQRT_2, -std::f32::consts::FRAC_1_SQRT_2], ..Default::default() };
        let mut a = PlayerState::default();
        a.set_vehicle(Some(va));
        let mut b2 = PlayerState::default();
        b2.set_vehicle(Some(vb));
        let s = lerp_state(&a, &b2, 0.5);
        let q = s.vehicle.unwrap().rot;
        let n: f32 = q.iter().map(|x| x * x).sum();
        assert!((n - 1.0).abs() < 1e-5);
        assert!(q[3] > 0.0, "took the short way (hemisphere flip)");
    }

    #[test]
    fn aim_blends_the_short_way_only_when_both_have_it() {
        let a = PlayerState { aim: Some([3.0, 0.0]), ..Default::default() };
        let b = PlayerState { aim: Some([-3.0, 0.4]), ..Default::default() };
        let m = lerp_state(&a, &b, 0.5).aim.unwrap();
        assert!((m[0].abs() - std::f32::consts::PI).abs() < 0.01, "through ±π, not 0: {m:?}");
        assert!((m[1] - 0.2).abs() < 1e-6);
        let none = PlayerState::default();
        assert_eq!(lerp_state(&a, &none, 0.5).aim, a.aim, "from the older one");
    }
}
