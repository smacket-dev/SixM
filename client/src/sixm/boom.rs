//! SixM v0.4: which of the game's explosions are ours to tell the others, and who is kept from one that is only shown.
//! No game here: `game::boom_game` asks and calls, this decides, and the tests run on every platform.
//!
//! Ported from VI:MP (https://github.com/VI-MP/VI-MP, commit 20f8e41), `client/boom.h` and `client/boomshield.h` with
//! `client/boomshield_test.cpp`, GPL-3.0-or-later, Copyright (c) the VI:MP contributors.
//! Changed: written in Rust, with the game's answers behind [`Ask`]; another player's explosion counts as theirs for as
//! long as it goes on (a molotov burns longer than VI:MP's 3 s, and would then be told as ours); a question about a place
//! where nothing explodes catches natives that always say yes; at most [`RATE`] a second are told; an explosion whose
//! type isn't found is told as [`UNKNOWN_KIND`] by its own game. VI:MP's "a vehicle blew up" and "may harm you" flags are
//! left out: the wire has no room for them.

/// `SET_ENTITY_PROOFS`: the one bit of eight that stops an explosion, for people and vehicles (VI:MP, measured).
pub const EXPLOSION_PROOF: u32 = 4;
/// Who is this near an explosion that is only shown is proof against it.
pub const SHIELD_M: f32 = 30.0;
/// For how long. VI:MP measured it in the game (2026-12-22, build 1.0.2.1, about 56 frames a second): the harm comes
/// 140 to 220 ms after the call, 200 ms of proof is too short and 300 ms is enough. A game that runs slowly needs longer,
/// so it is also as many frames as that was then.
pub const SHIELD_MS: u64 = 500;
pub const SHIELD_FRAMES: u32 = 28;

/// Who was made explosion proof for an explosion that is only shown, and until when.
///
/// The game draws `ADD_EXPLOSION` only as strongly as its damage: at scale 0 there is a faint smudge (VI:MP, seen in the
/// game). So it is made at its real scale while whoever is near is proof against it.
#[derive(Debug)]
pub struct Shield<E> {
    held: Vec<(E, u64, u32)>,
}

impl<E> Default for Shield<E> {
    fn default() -> Self {
        Self { held: Vec::new() }
    }
}

impl<E: Copy + PartialEq> Shield<E> {
    /// Held already: longer, from now. False: it isn't held.
    pub fn extend(&mut self, who: E, now: u64) -> bool {
        let Some(h) = self.held.iter_mut().find(|h| h.0 == who) else { return false };
        (h.1, h.2) = (now + SHIELD_MS, SHIELD_FRAMES);
        true
    }

    pub fn add(&mut self, who: E, now: u64) {
        if !self.extend(who, now) {
            self.held.push((who, now + SHIELD_MS, SHIELD_FRAMES));
        }
    }

    /// Every frame: those whose time is over, no longer held.
    pub fn over(&mut self, now: u64) -> Vec<E> {
        let mut out = Vec::new();
        self.held.retain_mut(|(who, until, frames)| {
            *frames = frames.saturating_sub(1);
            let stays = *frames > 0 || now < *until;
            if !stays {
                out.push(*who);
            }
            stays
        });
        out
    }

    /// Everyone at once: the shield doesn't work in this game.
    pub fn end(&mut self) -> Vec<E> {
        self.held.drain(..).map(|h| h.0).collect()
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }
}

/// How far around the player explosions are looked for, and how small a box says where one is.
pub const SCAN_M: f32 = 250.0;
pub const LEAF_M: f32 = 2.0;
/// One seen this near one seen before is the same one.
pub const SAME_M: f32 = 4.0;
/// One this near an explosion shown for someone else is that one.
pub const THEIRS_M: f32 = 8.0;
/// How long after it was last seen.
pub const SAME_MS: u64 = 1500;
pub const THEIRS_MS: u64 = 3000;
/// Questions about boxes in one frame at most.
pub const BUDGET: u32 = 256;
/// Places found in one frame at most.
const MAX_FOUND: usize = 8;
/// Explosion types asked for (0 is a grenade).
pub const KINDS: i32 = 83;
/// Told when the game names no type: a plain blast, a rocket's.
pub const UNKNOWN_KIND: u16 = 2;
/// Told a second, and at once. The server takes 10 a second and 30 at once from a player, client scripts' explosions
/// among them, and more than that is a finding of its cheat checks.
pub const RATE: f64 = 5.0;
pub const BURST: f64 = 15.0;
/// Frames in a row in which the two natives contradict each other before they are given up.
const MAX_ODD: u32 = 120;
/// Nothing explodes this far above the player.
const EMPTY_M: f32 = 5000.0;

/// What the game is asked. A type of -1 is any type.
pub trait Ask {
    /// `IS_EXPLOSION_IN_SPHERE`
    fn sphere(&mut self, kind: i32, at: [f32; 3], radius: f32) -> bool;
    /// `IS_EXPLOSION_IN_AREA`, of any type.
    fn area(&mut self, low: [f32; 3], high: [f32; 3]) -> bool;
}

/// An explosion of this game's own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Own {
    pub pos: [f32; 3],
    pub kind: u16,
    /// Whether the others are to hear of it (not past [`RATE`]).
    pub tell: bool,
}

#[derive(Debug)]
struct Seen {
    since: u64,
    at: u64,
    kind: u16,
    pos: [f32; 3],
    theirs: bool,
    /// Theirs, and seen here.
    met: bool,
}

/// The explosions in this game lately.
///
/// An explosion here that nothing made for someone else is ours to tell. The game doesn't say who caused one, so two games
/// that both had the same one (a car of the traffic they share) both tell it, and the server passes the first on
/// (`server/src/weapons.rs`).
#[derive(Debug)]
pub struct Blasts {
    seen: Vec<Seen>,
    allowance: f64,
    counted: u64,
    odd: u32,
    pub told: u64,
    pub shown: u64,
    /// Seen here and somebody else's.
    pub others: u64,
    /// Ours, not told: too many at once.
    pub kept_back: u64,
}

impl Default for Blasts {
    fn default() -> Self {
        Self { seen: Vec::new(), allowance: BURST, counted: 0, odd: 0, told: 0, shown: 0, others: 0, kept_back: 0 }
    }
}

fn near(a: [f32; 3], b: [f32; 3], m: f32) -> bool {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f32>() < m * m
}

impl Blasts {
    /// An explosion is about to be made here for another player, a script or the server: it isn't ours to tell (a
    /// script's own is told by the script side already).
    pub fn made(&mut self, pos: [f32; 3], kind: u16, now: u64) {
        self.shown += 1;
        if self.seen.len() >= 256 {
            self.seen.remove(0);
        }
        self.seen.push(Seen { since: now, at: now, kind, pos, theirs: true, met: false });
    }

    /// Whether this game had such an explosion by itself just now: then another player's is the same one, had by both.
    pub fn had(&self, pos: [f32; 3], kind: u16, now: u64) -> bool {
        self.seen.iter().any(|s| !s.theirs && s.kind == kind && now.saturating_sub(s.since) <= SAME_MS && near(s.pos, pos, SAME_M))
    }

    /// Every frame, with the player at `me`: the explosions that are new and this game's own. An error: the game's
    /// answers can't be right, so this has to stay off.
    pub fn step(&mut self, ask: &mut impl Ask, me: [f32; 3], now: u64) -> Result<Vec<Own>, &'static str> {
        self.allowance = (self.allowance + now.saturating_sub(self.counted) as f64 / 1000.0 * RATE).min(BURST);
        self.counted = now;
        self.seen.retain(|s| now.saturating_sub(s.at) <= if s.theirs { THEIRS_MS } else { SAME_MS });
        // One that still goes on stays known, however far off it is and however much else explodes.
        for s in &mut self.seen {
            if ask.sphere(-1, s.pos, if s.theirs { THEIRS_M } else { SAME_M }) {
                s.at = now;
            }
        }
        if !me.iter().all(|c| c.is_finite()) || !ask.sphere(-1, me, SCAN_M) {
            self.odd = 0;
            return Ok(Vec::new());
        }
        let around = |by: f32, up: f32| [me[0] + by, me[1] + by, me[2] + by + up];
        if ask.area(around(-LEAF_M, EMPTY_M), around(LEAF_M, EMPTY_M)) {
            return Err("IS_EXPLOSION_IN_AREA sees explosions where there are none");
        }
        let (mut found, mut budget) = (Vec::new(), BUDGET);
        find(ask, around(-SCAN_M, 0.0), around(SCAN_M, 0.0), &mut budget, &mut found);
        // (One at the rim may reach into the sphere from outside the box.)
        self.odd = if found.is_empty() && budget > 0 && ask.sphere(-1, me, SCAN_M * 0.8) { self.odd + 1 } else { 0 };
        if self.odd >= MAX_ODD {
            return Err("IS_EXPLOSION_IN_SPHERE and IS_EXPLOSION_IN_AREA contradict each other");
        }
        let mut out = Vec::new();
        for pos in found {
            let mut known = false;
            for s in self.seen.iter_mut().filter(|s| near(s.pos, pos, if s.theirs { THEIRS_M } else { SAME_M })) {
                known = true;
                s.at = now; // still going
                if s.theirs && !std::mem::replace(&mut s.met, true) {
                    self.others += 1;
                }
            }
            if known {
                continue;
            }
            let kind = kind_at(ask, pos);
            self.seen.push(Seen { since: now, at: now, kind, pos, theirs: false, met: false });
            let tell = self.allowance >= 1.0;
            if tell {
                self.allowance -= 1.0;
                self.told += 1;
            } else {
                self.kept_back += 1;
            }
            out.push(Own { pos, kind, tell });
        }
        Ok(out)
    }
}

/// Halves a box down to [`LEAF_M`] wherever the game says that something explodes in it. The middles go to `out`.
fn find(ask: &mut impl Ask, low: [f32; 3], high: [f32; 3], budget: &mut u32, out: &mut Vec<[f32; 3]>) {
    if *budget == 0 || out.len() >= MAX_FOUND {
        return;
    }
    *budget -= 1;
    if !ask.area(low, high) {
        return;
    }
    let mid: [f32; 3] = std::array::from_fn(|i| (low[i] + high[i]) / 2.0);
    if high[0] - low[0] <= LEAF_M {
        out.push(mid);
        return;
    }
    for part in 0..8 {
        let upper = |i: usize| part >> i & 1 == 1;
        let a = std::array::from_fn(|i| if upper(i) { mid[i] } else { low[i] });
        let b = std::array::from_fn(|i| if upper(i) { high[i] } else { mid[i] });
        find(ask, a, b, budget, out);
    }
}

fn kind_at(ask: &mut impl Ask, pos: [f32; 3]) -> u16 {
    (0..KINDS).find(|k| ask.sphere(*k, pos, LEAF_M * 1.5)).map_or(UNKNOWN_KIND, |k| k as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- boomshield_test.cpp ----

    #[test]
    fn at_60_frames_a_second_the_time_decides() {
        let mut s = Shield::default();
        s.add(1, 1000);
        let (mut t, mut freed) = (1000, 0);
        for _ in 0..100 {
            t += 16;
            for who in s.over(t) {
                assert_eq!((who, freed), (1, 0), "let go once");
                freed = t;
            }
        }
        assert!((1500..1520).contains(&freed), "{freed}");
        assert!(s.is_empty());
    }

    #[test]
    fn in_a_slow_game_the_frames_decide() {
        let mut s = Shield::default();
        s.add(1, 0);
        let mut frames = 0;
        while !s.is_empty() && frames < 1000 {
            frames += 1;
            s.over(u64::from(frames) * 100);
        }
        assert_eq!(frames, SHIELD_FRAMES);
    }

    #[test]
    fn a_second_blast_holds_for_longer() {
        let mut s = Shield::default();
        s.add(1, 0);
        s.add(3, 0);
        assert!(s.extend(1, 400) && !s.extend(9, 400));
        s.add(1, 400);
        assert_eq!(s.held.len(), 2, "nobody twice");
        for _ in 0..40 {
            assert!(s.over(450).is_empty());
        }
        assert_eq!(s.over(600), [3]);
        assert_eq!(s.over(900), [1]);
        s.add(5, 1000);
        assert_eq!((s.end(), s.is_empty()), (vec![5], true));
    }

    // ---- SixM's own: VI:MP has no test of boom.h ----

    /// A game with these explosions in it.
    #[derive(Default)]
    struct Game {
        on: Vec<([f32; 3], i32)>,
        areas: u32,
        always: bool,
        blind: bool,
    }

    impl Ask for Game {
        fn sphere(&mut self, kind: i32, at: [f32; 3], radius: f32) -> bool {
            self.always || self.on.iter().any(|(p, k)| (kind == -1 || kind == *k) && near(*p, at, radius))
        }
        fn area(&mut self, low: [f32; 3], high: [f32; 3]) -> bool {
            self.areas += 1;
            self.always || !self.blind && self.on.iter().any(|(p, _)| (0..3).all(|i| (low[i]..=high[i]).contains(&p[i])))
        }
    }

    const ME: [f32; 3] = [1000.0, -2000.0, 30.0];

    fn at(dx: f32) -> [f32; 3] {
        [ME[0] + dx, ME[1] + 7.3, ME[2] - 1.0]
    }

    #[test]
    fn our_own_explosion_is_found_and_told_once() {
        let (mut b, mut g) = (Blasts::default(), Game::default());
        assert_eq!(b.step(&mut g, ME, 0), Ok(vec![]));
        assert_eq!(g.areas, 0, "with nothing near, one question");
        g.on.push((at(41.7), 7));
        let own = b.step(&mut g, ME, 16).unwrap();
        assert_eq!(own.len(), 1);
        assert!(near(own[0].pos, at(41.7), LEAF_M), "{own:?}");
        assert_eq!((own[0].kind, own[0].tell), (7, true));
        // It goes on for 10 s: still the same one.
        for t in (32..10_000).step_by(16) {
            assert_eq!(b.step(&mut g, ME, t), Ok(vec![]));
        }
        g.on.clear();
        b.step(&mut g, ME, 10_000).unwrap();
        // Another one there later is another.
        g.on.push((at(41.7), 2));
        assert_eq!(b.step(&mut g, ME, 12_000).unwrap().len(), 1);
        assert_eq!((b.told, b.others), (2, 0));
    }

    #[test]
    fn one_shown_for_someone_else_is_never_told_however_long_it_burns() {
        let (mut b, mut g) = (Blasts::default(), Game::default());
        b.made(at(10.0), 3, 1000);
        g.on.push((at(12.0), 3)); // the game puts it a little beside
        for t in (1016..30_000).step_by(16) {
            assert_eq!(b.step(&mut g, ME, t), Ok(vec![]), "at {t}");
        }
        assert_eq!((b.told, b.shown, b.others), (0, 1, 1));
        // Ours elsewhere at the same time is ours.
        g.on.push((at(60.0), 0));
        assert_eq!(b.step(&mut g, ME, 30_000).unwrap().len(), 1);
    }

    #[test]
    fn one_shown_far_off_is_still_theirs_when_the_player_comes_near() {
        let (mut b, mut g) = (Blasts::default(), Game::default());
        b.made(at(300.0), 3, 0);
        g.on.push((at(300.0), 3));
        for t in (16..10_000).step_by(16) {
            assert_eq!(b.step(&mut g, ME, t), Ok(vec![]));
        }
        assert_eq!(b.step(&mut g, at(250.0), 10_000), Ok(vec![]));
    }

    #[test]
    fn one_both_games_had_is_known() {
        let (mut b, mut g) = (Blasts::default(), Game::default());
        g.on.push((at(10.0), 7));
        b.step(&mut g, ME, 0).unwrap();
        assert!(b.had(at(11.0), 7, 500));
        assert!(!b.had(at(11.0), 2, 500) && !b.had(at(20.0), 7, 500) && !b.had(at(11.0), 7, 3000));
        b.made(at(50.0), 7, 0);
        assert!(!b.had(at(50.0), 7, 0), "one shown for somebody isn't ours");
    }

    #[test]
    fn two_games_tell_each_other_nothing_back() {
        // Each game shows what the other tells. One explosion in the first must not echo.
        let (mut b, mut g) = ([Blasts::default(), Blasts::default()], [Game::default(), Game::default()]);
        g[0].on.push((at(5.0), 1));
        let mut told = 0;
        for t in (0..20_000).step_by(16) {
            for i in 0..2 {
                for o in b[i].step(&mut g[i], ME, t).unwrap() {
                    told += 1;
                    b[1 - i].made(o.pos, o.kind, t);
                    g[1 - i].on.push((o.pos, i32::from(o.kind)));
                }
            }
        }
        assert_eq!(told, 1);
    }

    #[test]
    fn an_unknown_type_is_told_as_a_plain_blast() {
        let mut g = Game { on: vec![(at(3.0), 200)], ..Game::default() };
        assert_eq!(Blasts::default().step(&mut g, ME, 0).unwrap()[0].kind, UNKNOWN_KIND);
    }

    #[test]
    fn a_chain_stays_under_the_servers_limit() {
        let (mut b, mut g) = (Blasts::default(), Game::default());
        let (mut told, mut all) = (0, 0);
        // Ten new ones a second for 20 s, each gone in the next frame.
        for i in 0..200u64 {
            g.on = vec![(at((i % 40) as f32 * 6.0 - 120.0), 2)];
            let own = b.step(&mut g, ME, i * 100).unwrap();
            all += own.len();
            told += own.iter().filter(|o| o.tell).count();
        }
        assert_eq!(all, 200);
        assert!(told as f64 <= BURST + RATE * 20.0 && told >= 100, "{told}");
        assert_eq!(b.kept_back, (all - told) as u64);
    }

    #[test]
    fn the_questions_a_frame_are_limited() {
        let mut g = Game::default();
        for i in 0..100 {
            g.on.push((at(i as f32 * 2.3 - 110.0), 0));
        }
        let own = Blasts::default().step(&mut g, ME, 0).unwrap();
        assert!(own.len() <= MAX_FOUND && g.areas <= BUDGET + 1, "{} {}", own.len(), g.areas);
    }

    #[test]
    fn natives_that_make_no_sense_turn_it_off() {
        let mut g = Game { always: true, ..Game::default() };
        assert!(Blasts::default().step(&mut g, ME, 0).is_err(), "always yes");
        let mut g = Game { on: vec![(at(1.0), 0)], blind: true, ..Game::default() };
        let mut b = Blasts::default();
        let n = (0..1000u64).take_while(|t| b.step(&mut g, ME, t * 16).is_ok()).count();
        assert_eq!(n as u32, MAX_ODD - 1, "one says yes, the other no");
        let mut g = Game::default();
        assert_eq!(Blasts::default().step(&mut g, [f32::NAN; 3], 0), Ok(vec![]));
    }
}
