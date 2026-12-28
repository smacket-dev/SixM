//! SixM v0.6: a moderator's warning, which the player has to confirm (docs/sixm/player-records.md).
//!
//! The server sends one at a time ([`WARNING_EVENT`]) and again now and then until it hears that the player read it
//! ([`WARNING_READ_EVENT`]). The game client shows [`Warnings::shown`] and says each frame whether the key that confirms
//! it is held: that takes [`HOLD_US`], from a press that began after the warning was there. Scripts can't see, answer or
//! hide any of it: the events' names are the runtime's own.

use revived_net::proto::netevent::{Arg, WARNING_EVENT, WARNING_GONE_EVENT, WARNING_HOLD_S};

pub use revived_net::proto::netevent::WARNING_READ_EVENT;

/// How long the key is held.
pub const HOLD_US: u64 = WARNING_HOLD_S * 1_000_000;
/// Most characters shown of the name and the reason.
const MAX_BY: usize = 100;
const MAX_REASON: usize = 300;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warning {
    pub id: String,
    pub by: String,
    pub reason: String,
}

#[derive(Debug, Default)]
pub struct Warnings {
    shown: Option<Warning>,
    held_since: Option<u64>,
    key_was_up: bool,
    now_us: u64,
    /// The last one confirmed: the server asks again if it didn't hear so in time.
    confirmed: Option<String>,
}

fn text(a: &Arg, most: usize) -> Option<String> {
    let Arg::Str(b) = a else { return None };
    let s: String = String::from_utf8_lossy(b).chars().map(|c| if c.is_control() { ' ' } else { c }).take(most).collect();
    Some(s.trim().to_string())
}

impl Warnings {
    /// An event of the server's. `Some`: its id was confirmed before, so tell the server once more. `Err`: malformed.
    pub(crate) fn on_event(&mut self, name: &str, args: &[Arg]) -> Result<Option<String>, ()> {
        match (name, args) {
            (WARNING_EVENT, [id, by, reason]) => {
                let w = Warning { id: text(id, 16).filter(|i| !i.is_empty()).ok_or(())?, by: text(by, MAX_BY).ok_or(())?, reason: text(reason, MAX_REASON).ok_or(())? };
                if self.confirmed.as_ref() == Some(&w.id) {
                    return Ok(Some(w.id));
                }
                if self.shown.as_ref().is_none_or(|s| s.id != w.id) {
                    (self.shown, self.held_since, self.key_was_up) = (Some(w), None, false);
                }
                Ok(None)
            }
            (WARNING_GONE_EVENT, [id]) => {
                let id = text(id, 16).ok_or(())?;
                if self.shown.as_ref().is_some_and(|s| s.id == id) {
                    self.shown = None;
                }
                Ok(None)
            }
            _ => Err(()),
        }
    }

    pub(crate) fn reset(&mut self) {
        *self = Self::default();
    }

    /// What to show, and how long the key has been held, 0..1 of what it takes.
    pub fn shown(&self) -> Option<(&Warning, f32)> {
        let held = self.held_since.map_or(0, |t| self.now_us.saturating_sub(t));
        self.shown.as_ref().map(|w| (w, (held as f32 / HOLD_US as f32).min(1.0)))
    }

    /// The key is up or down this frame. `Some`: the player confirmed this one.
    pub(crate) fn hold(&mut self, down: bool, now_us: u64) -> Option<String> {
        self.now_us = now_us;
        self.shown.as_ref()?;
        if !down {
            (self.held_since, self.key_was_up) = (None, true);
            return None;
        }
        if !self.key_was_up || now_us.saturating_sub(*self.held_since.get_or_insert(now_us)) < HOLD_US {
            return None;
        }
        let id = self.shown.take()?.id;
        self.held_since = None;
        self.confirmed = Some(id.clone());
        Some(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<Arg> {
        v.iter().map(|s| Arg::Str(s.as_bytes().to_vec())).collect()
    }

    #[test]
    fn only_a_whole_hold_that_began_after_the_warning_confirms_it() {
        let mut w = Warnings::default();
        assert_eq!(w.hold(true, 0), None);
        w.on_event(WARNING_EVENT, &args(&["W-1", "Mo\n", "No\u{7} ramming"])).unwrap();
        assert_eq!(w.shown().unwrap().0, &Warning { id: "W-1".into(), by: "Mo".into(), reason: "No  ramming".into() });
        // The key was down already.
        assert_eq!(w.hold(true, 10 * HOLD_US), None);
        assert_eq!(w.shown().unwrap().1, 0.0);
        w.hold(false, 11 * HOLD_US);
        assert_eq!(w.hold(true, 12 * HOLD_US), None);
        assert_eq!(w.hold(true, 12 * HOLD_US + HOLD_US / 2), None);
        assert_eq!(w.shown().unwrap().1, 0.5);
        // A reminder doesn't start it over; letting go does.
        w.on_event(WARNING_EVENT, &args(&["W-1", "Mo", "No ramming"])).unwrap();
        w.hold(false, 12 * HOLD_US + HOLD_US / 2);
        assert_eq!(w.hold(true, 13 * HOLD_US), None);
        assert_eq!(w.hold(true, 14 * HOLD_US), Some("W-1".into()));
        assert_eq!(w.shown(), None);
        // Asked again, it is confirmed again without showing.
        assert_eq!(w.on_event(WARNING_EVENT, &args(&["W-1", "Mo", "No ramming"])), Ok(Some("W-1".into())));
        assert_eq!(w.shown(), None);
    }

    #[test]
    fn an_undone_warning_goes_and_nonsense_shows_nothing() {
        let mut w = Warnings::default();
        assert!(w.on_event(WARNING_EVENT, &args(&["W-1", "Mo"])).is_err());
        assert!(w.on_event(WARNING_EVENT, &[Arg::Int(1), Arg::Nil, Arg::Nil]).is_err());
        assert!(w.on_event(WARNING_EVENT, &args(&["", "Mo", "x"])).is_err());
        w.on_event(WARNING_EVENT, &args(&["W-1", "Mo", &"é".repeat(5000)])).unwrap();
        assert_eq!(w.shown().unwrap().0.reason.chars().count(), MAX_REASON);
        w.on_event(WARNING_GONE_EVENT, &args(&["W-2"])).unwrap();
        assert!(w.shown().is_some());
        w.on_event(WARNING_GONE_EVENT, &args(&["W-1"])).unwrap();
        assert!(w.shown().is_none());
    }
}
