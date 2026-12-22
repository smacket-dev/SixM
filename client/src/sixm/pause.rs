//! Brief pause-flag blips don't take the player out of the world.
//!
//! Under VODKA, when a player stands still for about 13 s the game switches to its idle camera, and on
//! that frame the system pause flag (`SYS_PAUSE`, game/real.rs) reads 2 for well under half a second
//! (second test, 2026-12-13). Upstream's `in_world` treats any set pause flag as "paused": it returned
//! false and forgot that the gameplay camera had been seen (A96), so the idle camera then kept the
//! client out of the world until the player moved again. Meanwhile it sent no position, and the other
//! players' bodies were removed.
//!
//! [`Grace`] lets a pause flag count only once it has stayed set for [`GRACE`]. Real pauses, menus and
//! loads last far longer and still count, just [`GRACE`] later; a missing player still counts at once.

use std::time::{Duration, Instant};

/// How long a pause flag must stay set before it counts.
pub const GRACE: Duration = Duration::from_millis(500);

#[derive(Debug, Default)]
pub struct Grace {
    /// When the flags were first seen set in the current run of set frames.
    since: Option<Instant>,
    /// Blips that cleared within the grace (for the log).
    pub ignored: u64,
}

impl Grace {
    /// `flags_set`: any pause/frontend flag is set this frame. Returns true if the pause counts.
    pub fn counts(&mut self, flags_set: bool, now: Instant) -> bool {
        if !flags_set {
            if self.since.take().is_some_and(|s| now.duration_since(s) < GRACE) {
                self.ignored += 1;
            }
            return false;
        }
        let since = *self.since.get_or_insert(now);
        now.duration_since(since) >= GRACE
    }
}

/// The one used by `in_world` (game/real.rs).
pub static IN_WORLD: std::sync::Mutex<Grace> = std::sync::Mutex::new(Grace { since: None, ignored: 0 });

static LOGGED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Writes a line when another blip has been ignored since the last call.
pub fn log_ignored(mut line: impl FnMut(&str)) {
    let n = IN_WORLD.lock().map(|g| g.ignored).unwrap_or(0);
    if n > LOGGED.swap(n, std::sync::atomic::Ordering::Relaxed) {
        line(&format!("sixm: pause flag blip ignored, still in the world ({n} so far)"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blip_is_ignored() {
        let t0 = Instant::now();
        let mut g = Grace::default();
        assert!(!g.counts(true, t0));
        assert!(!g.counts(true, t0 + Duration::from_millis(200)));
        assert!(!g.counts(false, t0 + Duration::from_millis(250)));
        assert_eq!(g.ignored, 1);
    }

    #[test]
    fn a_real_pause_counts_after_the_grace() {
        let t0 = Instant::now();
        let mut g = Grace::default();
        assert!(!g.counts(true, t0));
        assert!(!g.counts(true, t0 + Duration::from_millis(499)));
        assert!(g.counts(true, t0 + Duration::from_millis(500)));
        assert!(g.counts(true, t0 + Duration::from_secs(30)));
        assert!(!g.counts(false, t0 + Duration::from_secs(31)));
        assert_eq!(g.ignored, 0);
    }

    #[test]
    fn each_run_starts_its_own_clock() {
        let t0 = Instant::now();
        let mut g = Grace::default();
        g.counts(true, t0);
        g.counts(false, t0 + Duration::from_millis(100));
        // A second blip 2 s later is timed from its own start, not the first one's.
        assert!(!g.counts(true, t0 + Duration::from_secs(2)));
        assert!(!g.counts(true, t0 + Duration::from_millis(2_400)));
        assert_eq!(g.ignored, 1);
    }
}
