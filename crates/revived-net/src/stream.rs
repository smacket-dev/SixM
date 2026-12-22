//! SixM v0.2 (protocol 4): which players the server has streamed in or out for this client.
//!
//! A server running `scoped_sync` sends a `StreamPolicy` after the Welcome, then `StreamOut` when another
//! player leaves this client's interest radius and `StreamIn` when it comes back. A streamed-out player
//! is still in the session: it keeps its id, name and map position, only its body goes. `Leave` alone
//! means the player left the session. Reliable events arrive in order, so the view always ends in the
//! server's state, whatever was lost or reordered on the way.
//!
//! Streamed-out players are sampled only every `interval_ms`. [`StreamView::tune`] draws them that much
//! further in the past (two intervals) and lets them extrapolate up to 1 s, so one or two lost samples are
//! bridged instead of freezing the player after 250 ms.

use std::collections::BTreeSet;

use crate::focus::Interest;
use crate::interp::{InterpBuffer, DEFAULT_DELAY_US, DEFAULT_MAX_EXTRAPOLATION_US};
use revived_proto::Event;

/// How far past its newest sample a streamed-out player may move along its velocity before it holds still.
pub const DISTANT_MAX_EXTRAPOLATION_US: u64 = 1_000_000;

/// How far in the past a streamed-out player sampled every `interval_ms` is drawn: two intervals more than
/// a streamed-in one, so the next sample is normally there before it is needed even if one was lost.
pub fn distant_delay_us(interval_ms: u16) -> u64 {
    DEFAULT_DELAY_US + 2 * 1000 * u64::from(interval_ms)
}

/// A stream transition the client acts on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    In(u8),
    Out(u8),
}

#[derive(Default)]
pub struct StreamView {
    /// The server's policy, once it sent one (`None`: a server without explicit streaming).
    policy: Option<(Interest, u16)>,
    out: BTreeSet<u8>,
}

impl StreamView {
    /// A new session: nothing is known about the next server.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Takes in a reliable event. Returns the transition it caused, if any.
    pub fn apply(&mut self, ev: &Event) -> Option<Change> {
        match *ev {
            Event::StreamPolicy { enter_m, exit_m, interval_ms } => {
                let interest = Interest { enter_m: f64::from(enter_m), exit_m: f64::from(exit_m) };
                self.policy = Some((interest, interval_ms));
                None
            }
            Event::StreamOut { id } => self.out.insert(id).then_some(Change::Out(id)),
            Event::StreamIn { id } => self.out.remove(&id).then_some(Change::In(id)),
            // Leave ends the player's session; a Join for a reused slot starts streamed in.
            Event::Join { id, .. } | Event::Leave { id } => {
                self.out.remove(&id);
                None
            }
            _ => None,
        }
    }

    /// True once the server said it streams players itself (it sent a policy or a transition).
    pub fn server_driven(&self) -> bool {
        self.policy.is_some() || !self.out.is_empty()
    }

    /// The server's radii, once it sent them.
    pub fn interest(&self) -> Option<Interest> {
        self.policy.map(|(i, _)| i)
    }

    pub fn streamed_in(&self, id: u8) -> bool {
        !self.out.contains(&id)
    }

    /// Sets how `id`'s buffer draws it: further in the past while it is streamed out and sampled sparsely.
    pub fn tune(&self, id: u8, buf: &mut InterpBuffer) {
        let interval = self.policy.map_or(0, |(_, ms)| ms);
        if self.out.contains(&id) && interval > 0 {
            buf.delay_us = distant_delay_us(interval);
            buf.max_extrapolation_us = DISTANT_MAX_EXTRAPOLATION_US;
        } else {
            buf.delay_us = DEFAULT_DELAY_US;
            buf.max_extrapolation_us = DEFAULT_MAX_EXTRAPOLATION_US;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SampleKind;
    use revived_proto::PlayerState;

    fn policy(interval_ms: u16) -> Event {
        Event::StreamPolicy { enter_m: 300, exit_m: 330, interval_ms }
    }

    #[test]
    fn transitions_follow_the_server_and_leave_or_join_reset_them() {
        let mut v = StreamView::default();
        assert!(!v.server_driven() && v.streamed_in(2));
        assert_eq!(v.apply(&policy(200)), None);
        assert!(v.server_driven());
        assert_eq!(v.interest(), Some(Interest { enter_m: 300.0, exit_m: 330.0 }));
        assert_eq!(v.apply(&Event::StreamOut { id: 2 }), Some(Change::Out(2)));
        assert_eq!(v.apply(&Event::StreamOut { id: 2 }), None, "a repeat changes nothing");
        assert!(!v.streamed_in(2));
        assert_eq!(v.apply(&Event::StreamIn { id: 2 }), Some(Change::In(2)));
        assert_eq!(v.apply(&Event::StreamIn { id: 2 }), None);
        // Stream-out then leave: the player is gone, and its reused slot starts streamed in.
        v.apply(&Event::StreamOut { id: 2 });
        v.apply(&Event::Leave { id: 2 });
        assert!(v.streamed_in(2));
        v.apply(&Event::StreamOut { id: 3 });
        v.apply(&Event::Join { id: 3, name: "next".into() });
        assert!(v.streamed_in(3));
        v.clear();
        assert!(!v.server_driven());
    }

    #[test]
    fn a_transition_alone_marks_the_server_as_driving() {
        let mut v = StreamView::default();
        v.apply(&Event::StreamOut { id: 4 });
        assert!(v.server_driven() && !v.streamed_in(4));
    }

    /// A player walking at 5 m/s, sampled every 200 ms, with one sample in three lost.
    #[test]
    fn a_streamed_out_player_rides_over_lost_samples() {
        let walk = |t: u64| PlayerState { pos: [5.0 * t as f64 / 1e6, 0.0, 0.0], vel: [5.0, 0.0, 0.0], ..Default::default() };
        let frozen = |tuned: bool| {
            let mut v = StreamView::default();
            v.apply(&policy(200));
            v.apply(&Event::StreamOut { id: 2 });
            let mut buf = InterpBuffer::new();
            if tuned {
                v.tune(2, &mut buf);
            }
            let mut frozen = 0;
            for k in 0..100u64 {
                let t = k * 200_000;
                if k % 3 != 1 || k % 2 == 0 {
                    buf.push(t, walk(t));
                }
                for f in 0..10 {
                    let now = t + f * 20_000 + 20_000;
                    if k > 5 && buf.sample(now).is_some_and(|(_, kind)| kind == SampleKind::Frozen) {
                        frozen += 1;
                    }
                }
            }
            frozen
        };
        assert!(frozen(false) > 0, "the old settings freeze over a 400 ms gap");
        assert_eq!(frozen(true), 0);
        let mut buf = InterpBuffer::new();
        let mut v = StreamView::default();
        v.apply(&policy(200));
        v.apply(&Event::StreamOut { id: 2 });
        v.tune(2, &mut buf);
        assert_eq!(buf.delay_us, DEFAULT_DELAY_US + 400_000);
        v.apply(&Event::StreamIn { id: 2 });
        v.tune(2, &mut buf);
        assert_eq!((buf.delay_us, buf.max_extrapolation_us), (DEFAULT_DELAY_US, DEFAULT_MAX_EXTRAPOLATION_US));
    }
}
