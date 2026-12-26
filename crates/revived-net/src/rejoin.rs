//! SixM: when a player goes back to a server that restarted or went silent (docs/sixm/monitoring.md, "Players come
//! back by themselves"). Only the decisions: no I/O and no clock, so the game client, bots and tests share them.
//!
//! Feed it what happens to the connection ([`Rejoin::joined`], [`Rejoin::answered`], [`Rejoin::ended`]); `ended` says
//! whether to try again and when. Every try is a new connection through all of a join's checks.

use crate::CloseReason;

/// Tries end this long after the session was lost.
pub const GIVE_UP_US: u64 = 600_000_000;
/// A session or a wait in the server's queue this long counts as back: a later loss starts over with short waits. A server
/// that takes players in and dies again sooner doesn't, so its players stop in the end too.
pub const STEADY_US: u64 = 60_000_000;
/// A try whose server doesn't even answer the first datagram ends after this. Short, because everyone still asking when
/// the server comes back gets in at that moment, whatever the random spread of the waits.
pub const ANSWER_US: u64 = 3_000_000;
/// The same with a relay: the direct path gets its time first ([`crate::route::DIRECT_TRY_US`]).
pub const ANSWER_RELAY_US: u64 = crate::route::DIRECT_TRY_US + ANSWER_US;

/// Before each try, the shortest wait and how much a random part adds, in seconds. The last one repeats. The first is
/// longer than the server needs to let a player's new connection replace its silent old one (1 s).
const WAITS_S: [(u64, u64); 5] = [(2, 8), (4, 8), (8, 12), (15, 15), (20, 20)];

/// How a connection ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Closed(CloseReason),
    /// The server said no: password, ban, full, version, a script's reason, or its key changed.
    Refused,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Join again at `at_us`. `attempt` counts from 1.
    Retry { attempt: u32, at_us: u64 },
    Stop(Stop),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// Not an end to come back from: never in, removed, refused.
    Final,
    /// [`GIVE_UP_US`] is over.
    GaveUp,
}

#[derive(Clone, Debug)]
pub struct Rejoin {
    rng: u64,
    /// Since when the current connection is held: joined, or waiting its turn.
    held_since: Option<u64>,
    /// Joined at least once.
    was_in: bool,
    lost_us: Option<u64>,
    attempts: u32,
}

impl Rejoin {
    /// `seed` spreads the players of one server: random for each.
    pub fn new(seed: u64) -> Self {
        Self { rng: seed, held_since: None, was_in: false, lost_us: None, attempts: 0 }
    }

    /// The server let us in.
    pub fn joined(&mut self, now_us: u64) {
        self.was_in = true;
        self.held_since.get_or_insert(now_us);
    }

    /// The server is deciding or has us in its queue.
    pub fn answered(&mut self, now_us: u64) {
        self.held_since.get_or_insert(now_us);
    }

    /// The connection is over.
    pub fn ended(&mut self, end: End, now_us: u64) -> Next {
        let held = self.held_since.take().map_or(0, |t| now_us.saturating_sub(t));
        if !self.was_in || !matches!(end, End::Closed(CloseReason::Shutdown | CloseReason::Silent)) {
            return Next::Stop(Stop::Final);
        }
        if held >= STEADY_US {
            (self.lost_us, self.attempts) = (None, 0);
        }
        let lost = *self.lost_us.get_or_insert(now_us);
        let (least, spread) = WAITS_S[(self.attempts as usize).min(WAITS_S.len() - 1)];
        let at_us = now_us + least * 1_000_000 + self.random() % (spread * 1_000_000);
        if at_us >= lost + GIVE_UP_US {
            return Next::Stop(Stop::GaveUp);
        }
        self.attempts += 1;
        Next::Retry { attempt: self.attempts, at_us }
    }

    /// splitmix64.
    fn random(&mut self) -> u64 {
        self.rng = self.rng.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.rng;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: u64 = 1_000_000;
    const SHUTDOWN: End = End::Closed(CloseReason::Shutdown);
    const SILENT: End = End::Closed(CloseReason::Silent);

    fn in_session(seed: u64) -> Rejoin {
        let mut r = Rejoin::new(seed);
        r.joined(0);
        r
    }

    fn wait(n: Next, now: u64) -> u64 {
        match n {
            Next::Retry { at_us, .. } => at_us - now,
            n => panic!("{n:?}"),
        }
    }

    #[test]
    fn only_a_shutdown_or_silence_is_worth_a_return() {
        for end in [SHUTDOWN, SILENT] {
            assert!(matches!(in_session(1).ended(end, 100 * S), Next::Retry { attempt: 1, .. }), "{end:?}");
        }
        for end in [End::Refused, End::Closed(CloseReason::Removed), End::Closed(CloseReason::Ended { reason: 9 })] {
            assert_eq!(in_session(1).ended(end, 100 * S), Next::Stop(Stop::Final), "{end:?}");
        }
    }

    #[test]
    fn a_first_join_that_fails_is_not_retried() {
        let mut r = Rejoin::new(1);
        r.answered(0);
        assert_eq!(r.ended(SILENT, 10 * S), Next::Stop(Stop::Final));
    }

    #[test]
    fn a_no_while_coming_back_ends_it() {
        for end in [End::Refused, End::Closed(CloseReason::Removed)] {
            let mut r = in_session(1);
            assert!(matches!(r.ended(SHUTDOWN, 0), Next::Retry { .. }));
            assert_eq!(r.ended(end, 5 * S), Next::Stop(Stop::Final));
        }
    }

    #[test]
    fn waits_grow_and_end_within_ten_minutes() {
        let mut r = in_session(7);
        let (mut now, mut waits) = (100 * S, Vec::new());
        let lost = now;
        loop {
            match r.ended(SILENT, now) {
                Next::Retry { attempt, at_us } => {
                    waits.push(at_us - now);
                    assert_eq!(attempt as usize, waits.len());
                    now = at_us + ANSWER_US;
                }
                n => break assert_eq!(n, Next::Stop(Stop::GaveUp)),
            }
        }
        assert!(waits[0] >= 2 * S && waits[0] < 10 * S);
        assert!(waits[4..].iter().all(|w| (20 * S..40 * S).contains(w)), "{waits:?}");
        assert!(now <= lost + GIVE_UP_US + ANSWER_US && now > lost + GIVE_UP_US - 60 * S, "{}", (now - lost) / S);
    }

    #[test]
    fn a_full_server_comes_back_spread_out() {
        let mut waits: Vec<u64> = (0..128).map(|seed| wait(in_session(seed).ended(SHUTDOWN, 0), 0)).collect();
        waits.sort();
        let busiest = (0..128).map(|i| waits.iter().filter(|w| (waits[i]..waits[i] + S).contains(*w)).count()).max().unwrap();
        assert!(busiest < 40, "{busiest} in one second: {waits:?}");
        assert!(waits[127] - waits[0] > 6 * S);
    }

    #[test]
    fn a_server_that_keeps_dying_is_given_up_and_a_steady_one_starts_over() {
        // In for 10 s each time, then down again.
        let (mut r, mut now, mut tries) = (in_session(3), 100 * S, 0);
        while let Next::Retry { at_us, .. } = r.ended(SHUTDOWN, now) {
            tries += 1;
            assert!(tries < 100, "never ends");
            r.joined(at_us);
            now = at_us + 10 * S;
        }
        let mut r = in_session(3);
        for _ in 0..4 {
            r.ended(SHUTDOWN, 0);
        }
        r.joined(30 * S);
        assert!(matches!(r.ended(SHUTDOWN, 30 * S + STEADY_US), Next::Retry { attempt: 1, .. }));
    }

    #[test]
    fn a_long_wait_in_the_queue_is_not_time_lost() {
        let mut r = in_session(3);
        r.ended(SHUTDOWN, 0);
        r.answered(5 * S);
        r.answered(1000 * S);
        assert!(matches!(r.ended(SILENT, 2000 * S), Next::Retry { attempt: 1, .. }));
    }
}
