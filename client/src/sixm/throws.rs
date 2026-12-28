//! SixM v0.4: grenades and rockets other players launch, seen flying. No game here: `game::boom_game` reads the launch
//! and moves the stand-in, this decides, and the tests run on every platform.
//!
//! Ported from VI:MP (https://github.com/VI-MP/VI-MP, commit 20f8e41), `client/throwsync.h` with
//! `client/throwsync_test.cpp`, GPL-3.0-or-later, Copyright (c) the VI:MP contributors.
//! Changed: written in Rust; SixM's `Event::Projectile` carries no fall, so the thrower's second look at the projectile
//! (`Measure`, `gravityFrom`) is left out and [`fall`] tells from the launch speed whether it falls; the waiting for the
//! copy's own throw (`throwHolds`, `release`) is left out, as SixM's bodies don't throw. [`Shots`] and [`Mine`] are SixM's.
//!
//! A stand-in is an object of the projectile's model with no collision and nothing in it that can go off. It flies from
//! the launch on the same curve, comes to rest on the ground, and goes when an explosion is shown near it. The blast
//! itself comes as `Event::Explosion`.

use std::collections::{BTreeMap, BTreeSet};

/// Faster is no projectile (m/s).
pub const MAX_SPEED: f32 = 250.0;
/// No map goes farther out.
const MAX_COORD: f64 = 1.0e5;
/// A stand-in still flying after this long goes.
pub const FLY_MAX_MS: u64 = 8000;
/// One that came to rest (a sticky bomb waits for its player) goes after this long.
pub const REST_MAX_MS: u64 = 15_000;
/// An explosion shown this near a stand-in ends it.
pub const BOOM_M: f32 = 6.0;
/// A stand-in at rest sits this far above the ground.
pub const REST_ABOVE_M: f32 = 0.05;
/// Stand-ins at once; more aren't shown.
pub const MAX_FLIGHTS: usize = 8;
/// Of one player at most.
pub const MAX_FLIGHTS_EACH: usize = 4;
/// What is thrown by hand leaves slower than this and falls; what is launched faster flies straight on. A guess: the
/// message doesn't say, and a slow rocket or a fast launched grenade is drawn on the wrong curve.
pub const THROWN_MPS: f32 = 40.0;
pub const GRAVITY: f32 = -9.8;

/// A projectile as its player's game saw it leave.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Launch {
    pub weapon: u32,
    pub model: u32,
    pub pos: [f64; 3],
    pub vel: [f32; 3],
}

impl Launch {
    pub fn speed(&self) -> f32 {
        self.vel.iter().map(|v| v * v).sum::<f32>().sqrt()
    }

    /// Whether this can be a projectile at all. Checked before sending and before showing.
    pub fn sane(&self) -> bool {
        self.model != 0 && self.pos.iter().all(|c| c.abs() <= MAX_COORD) && self.speed() <= MAX_SPEED
    }
}

/// How fast a projectile launched at this speed falls (m/s²).
pub fn fall(speed: f32) -> f32 {
    if speed < THROWN_MPS {
        GRAVITY
    } else {
        0.0
    }
}

/// Where a stand-in is, from its launch.
#[derive(Clone, Debug)]
pub struct Flight {
    pub launch: Launch,
    fall: f32,
    start: u64,
    rest: Option<(u64, [f32; 3])>,
    ended: bool,
}

impl Flight {
    pub fn new(launch: Launch, now: u64) -> Self {
        Self { launch, fall: fall(launch.speed()), start: now, rest: None, ended: false }
    }

    fn seconds(&self, now: u64) -> f32 {
        now.saturating_sub(self.start) as f32 / 1000.0
    }

    pub fn resting(&self) -> bool {
        self.rest.is_some()
    }

    pub fn place(&self, now: u64) -> [f32; 3] {
        if let Some((_, at)) = self.rest {
            return at;
        }
        let t = self.seconds(now);
        let mut p = std::array::from_fn(|i| self.launch.pos[i] as f32 + self.launch.vel[i] * t);
        p[2] += 0.5 * self.fall * t * t;
        p
    }

    pub fn velocity(&self, now: u64) -> [f32; 3] {
        if self.resting() {
            return [0.0; 3];
        }
        let [x, y, z] = self.launch.vel;
        [x, y, z + self.fall * self.seconds(now)]
    }

    /// `ground`: the ground's height under where it is now, if the game knows it. Falling to it, it rests there.
    pub fn land(&mut self, ground: Option<f32>, now: u64) {
        let Some(ground) = ground.filter(|_| !self.resting()) else { return };
        let at = self.place(now);
        if self.velocity(now)[2] < 0.0 && at[2] <= ground + REST_ABOVE_M {
            self.rest = Some((now, [at[0], at[1], ground + REST_ABOVE_M]));
        }
    }

    /// The blast it stood for is here.
    pub fn end(&mut self) {
        self.ended = true;
    }

    pub fn over(&self, now: u64) -> bool {
        if self.ended {
            return true;
        }
        match self.rest {
            Some((since, _)) => now.saturating_sub(since) >= REST_MAX_MS,
            None => now.saturating_sub(self.start) >= FLY_MAX_MS,
        }
    }

    pub fn near_boom(&self, boom: [f32; 3], now: u64) -> bool {
        near(self.place(now), boom, BOOM_M)
    }
}

fn near(a: [f32; 3], b: [f32; 3], m: f32) -> bool {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>() <= m * m
}

/// Pitch and heading (radians) along its way: a rocket points where it flies. Heading as the game's: 0 along +y, growing
/// to the left.
pub fn facing(v: [f32; 3]) -> (f32, f32) {
    (v[2].atan2(v[0].hypot(v[1])), (-v[0]).atan2(v[1]))
}

/// How long the first shot of a weapon waits for word that it was a projectile.
pub const SHOT_WAIT_MS: u64 = 250;

/// A player and a weapon. What one player's game says of a weapon counts for that player's shots alone.
type Arm = (u8, u32);
/// This many shots in a row without a projectile, and the weapon is one that fires bullets after all: the hand had changed
/// weapons when the projectile was told.
const LONE_SHOTS: u8 = 5;
/// Kept at most.
const MAX_ARMS: usize = 1024;

/// Other players' shots, without those that were throws.
///
/// A thrown grenade costs its player a round, so it also arrives as a shot, and a body's shot is played with a real
/// bullet of that weapon: with a grenade or launcher in hand that could make a live projectile that nobody owns. A weapon
/// that launched a projectile is never played as a shot; one not known yet waits [`SHOT_WAIT_MS`], once.
#[derive(Debug)]
pub struct Shots<S> {
    /// With the shots since its last projectile.
    throws: BTreeMap<Arm, u8>,
    bullets: BTreeSet<Arm>,
    waiting: Vec<(Arm, u64, S)>,
}

impl<S> Default for Shots<S> {
    fn default() -> Self {
        Self { throws: BTreeMap::new(), bullets: BTreeSet::new(), waiting: Vec::new() }
    }
}

impl<S> Shots<S> {
    /// This player's weapon launched a projectile.
    pub fn threw(&mut self, player: u8, weapon: u32) {
        if weapon == 0 {
            return;
        }
        if self.throws.len() + self.bullets.len() >= MAX_ARMS {
            self.throws.clear();
            self.bullets.clear();
        }
        self.throws.insert((player, weapon), 0);
        self.bullets.remove(&(player, weapon));
        self.waiting.retain(|w| w.0 != (player, weapon));
    }

    /// A shot arrived.
    pub fn arrived(&mut self, player: u8, weapon: u32, shot: S, now: u64) {
        let arm = (player, weapon);
        if let Some(n) = self.throws.get_mut(&arm) {
            *n += 1;
            if *n <= LONE_SHOTS {
                return;
            }
            self.throws.remove(&arm);
        }
        if self.waiting.len() < 256 {
            self.waiting.push((arm, now, shot));
        }
    }

    /// The shots to play now, in the order they came.
    pub fn due(&mut self, now: u64) -> Vec<S> {
        let bullets = &mut self.bullets;
        bullets.extend(self.waiting.iter().filter(|w| w.0 .1 != 0 && now.saturating_sub(w.1) >= SHOT_WAIT_MS).map(|w| w.0));
        let (go, wait) = std::mem::take(&mut self.waiting).into_iter().partition(|w| w.0 .1 == 0 || bullets.contains(&w.0));
        self.waiting = wait;
        let go: Vec<(Arm, u64, S)> = go;
        go.into_iter().map(|w| w.2).collect()
    }
}

/// An explosion this near where one of our projectiles was last is that projectile's.
pub const CAUSED_M: f32 = 8.0;
/// And this soon after it was last there.
pub const CAUSED_MS: u64 = 1000;

/// The projectiles we launched, to know their explosions as ours: a grenade goes off seconds after the shot, when harm to
/// another player's body no longer counts as done by us.
#[derive(Debug)]
pub struct Mine<E> {
    flying: Vec<(E, u32, [f32; 3], u64)>,
}

impl<E> Default for Mine<E> {
    fn default() -> Self {
        Self { flying: Vec::new() }
    }
}

impl<E> Mine<E> {
    pub fn launched(&mut self, what: E, weapon: u32, pos: [f32; 3], now: u64) {
        if self.flying.len() >= 16 {
            self.flying.remove(0);
        }
        self.flying.push((what, weapon, pos, now));
    }

    /// Every frame. `read`: where it is, `None` once it is gone.
    pub fn follow(&mut self, now: u64, mut read: impl FnMut(&E) -> Option<[f32; 3]>) {
        for (what, _, pos, last) in &mut self.flying {
            if let Some(at) = read(what) {
                (*pos, *last) = (at, now);
            }
        }
        self.flying.retain(|f| now.saturating_sub(f.3) <= CAUSED_MS);
    }

    /// The weapon that caused an explosion here, if it was one of ours.
    pub fn caused(&self, boom: [f32; 3]) -> Option<u32> {
        self.flying.iter().filter(|f| near(f.2, boom, CAUSED_M)).map(|f| f.1).next_back()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn launch(pos: [f64; 3], vel: [f32; 3]) -> Launch {
        Launch { weapon: 9, model: 10, pos, vel }
    }

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        near(a, b, 0.02)
    }

    // ---- throwsync_test.cpp ----

    #[test]
    fn only_what_can_be_a_projectile_is_shown() {
        let l = launch([10.0, -20.0, 5.0], [8.0, 2.0, 6.0]);
        assert!(l.sane());
        assert!(!Launch { model: 0, ..l }.sane(), "no model");
        assert!(!Launch { vel: [1000.0, 0.0, 0.0], ..l }.sane(), "too fast");
        assert!(!Launch { vel: [f32::NAN, 0.0, 0.0], ..l }.sane());
        assert!(!Launch { pos: [0.0, 0.0, f64::NAN], ..l }.sane());
        assert!(!Launch { pos: [f64::INFINITY, 0.0, 0.0], ..l }.sane());
    }

    #[test]
    fn it_flies_its_curve_and_rests_on_the_ground() {
        let mut f = Flight::new(launch([0.0, 0.0, 10.0], [10.0, 0.0, 4.9]), 1000);
        assert!(close(f.place(1000), [0.0, 0.0, 10.0]));
        assert!(close(f.place(2000), [10.0, 0.0, 10.0]), "one second in: 10 m along, back at its height");
        assert!(close(f.place(1500), [5.0, 0.0, 11.225]), "half a second in: at the top of its curve");
        f.land(Some(10.0), 1400);
        f.land(Some(20.0), 1400);
        assert!(!f.resting(), "rising: not landed");
        f.land(Some(0.0), 2000);
        assert!(!f.resting(), "falling, still high");
        f.land(Some(0.0), 3012);
        assert!(f.resting());
        assert!(near(f.place(3012), [20.12, 0.0, REST_ABOVE_M], 0.05), "{:?}", f.place(3012));
        assert_eq!(f.place(5000), f.place(3012), "at rest it stays");
        assert_eq!(f.velocity(5000), [0.0; 3]);
        assert!(!f.over(3012 + REST_MAX_MS - 1) && f.over(3012 + REST_MAX_MS));
        assert!(f.near_boom([22.0, 0.0, 0.0], 5000) && !f.near_boom([40.0, 0.0, 0.0], 5000));
        f.end();
        assert!(f.over(5000));
    }

    #[test]
    fn with_no_ground_read_it_flies_on_until_its_time_is_over() {
        let mut f = Flight::new(launch([0.0; 3], [0.0, 10.0, 0.0]), 0);
        f.land(None, 100);
        assert!(!f.resting());
        assert!(!f.over(FLY_MAX_MS - 1) && f.over(FLY_MAX_MS));
    }

    #[test]
    fn it_points_where_it_flies() {
        assert_eq!(facing([0.0, 40.0, 0.0]), (0.0, 0.0));
        let (pitch, heading) = facing([-10.0, 0.0, 10.0]);
        assert!((heading - std::f32::consts::FRAC_PI_2).abs() < 0.001 && (pitch - std::f32::consts::FRAC_PI_4).abs() < 0.001, "to -x and up");
    }

    // ---- SixM's own ----

    #[test]
    fn what_is_thrown_falls_and_what_is_fired_does_not() {
        assert_eq!(fall(18.0), GRAVITY);
        assert_eq!(fall(0.0), GRAVITY, "let go of");
        assert_eq!(fall(90.0), 0.0);
        let rocket = Flight::new(launch([0.0; 3], [0.0, 90.0, 0.0]), 0);
        assert!(close(rocket.place(2000), [0.0, 180.0, 0.0]));
    }

    #[test]
    fn a_throw_is_not_played_as_a_shot() {
        let mut s = Shots::default();
        // The shot of a grenade never seen before, and its projectile a moment later.
        s.arrived(1, 7, "grenade", 0);
        assert!(s.due(100).is_empty());
        s.threw(1, 7);
        assert!(s.due(1000).is_empty(), "it was a throw");
        s.arrived(1, 7, "grenade", 2000);
        assert!(s.due(9000).is_empty());
        // Nobody else's shots go with it.
        s.arrived(2, 7, "rifle", 9000);
        assert_eq!(s.due(9000 + SHOT_WAIT_MS), ["rifle"]);
    }

    #[test]
    fn a_gun_taken_for_a_launcher_is_heard_again() {
        let mut s = Shots::default();
        s.threw(1, 5);
        for i in 0..20 {
            s.arrived(1, 5, i, 1000);
        }
        assert_eq!(s.due(1000 + SHOT_WAIT_MS), (i32::from(LONE_SHOTS)..20).collect::<Vec<_>>());
        for i in 0..20 {
            s.threw(1, 6);
            s.arrived(1, 6, i, 2000 + i as u64);
        }
        assert!(s.due(9000).is_empty(), "a launcher's stay out");
    }

    #[test]
    fn a_gun_waits_once() {
        let mut s = Shots::default();
        s.arrived(1, 5, 1, 0);
        s.arrived(1, 5, 2, 100);
        s.arrived(1, 0, 9, 100);
        assert_eq!(s.due(100), [9], "no weapon named: played at once");
        assert_eq!(s.due(SHOT_WAIT_MS), [1, 2]);
        s.arrived(1, 5, 3, 300);
        assert_eq!(s.due(300), [3], "known now");
        // Word that came too late (a script held the event back) counts from then on.
        s.threw(1, 5);
        s.arrived(1, 5, 4, 400);
        assert!(s.due(5000).is_empty());
    }

    #[test]
    fn our_grenade_s_explosion_is_known_as_ours() {
        let mut m = Mine::default();
        m.launched("a", 7, [0.0; 3], 0);
        for t in (0..4000).step_by(16) {
            m.follow(t, |_| Some([20.0, 0.0, 0.0]));
        }
        assert_eq!(m.caused([22.0, 1.0, 0.0]), Some(7), "seconds later, where it lay");
        assert_eq!(m.caused([60.0, 0.0, 0.0]), None);
        m.follow(4500, |_| None);
        assert_eq!(m.caused([22.0, 1.0, 0.0]), Some(7), "gone in the frame it went off");
        m.follow(5100, |_| None);
        assert_eq!(m.caused([22.0, 1.0, 0.0]), None);
        for i in 0..100 {
            m.launched("b", 8, [0.0; 3], 6000 + i);
        }
        assert_eq!(m.flying.len(), 16);
    }
}
