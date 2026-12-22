//! SixM v0.2 (protocol 20): the states both ends of a link agree on, for snapshot deltas
//! (docs/protocol.md "Snapshot deltas").
//!
//! The sender ([`SentStates`]) measures a player's next state from the newest one it knows the receiver has: one
//! in a packet the receiver acknowledged. Nothing is resent and a lost Snapshot delays nobody: the next one is
//! measured from the same baseline. Without a usable baseline (a new session, a player not sent before, no
//! acknowledgement for [`MAX_SAMPLES`] samples or 255 packets) the whole state goes out.
//!
//! The receiver ([`HeardStates`]) keeps what it decoded by packet. If it can't find a baseline, the caller treats
//! that packet as lost, so it is never acknowledged and the sender falls back to a whole state by itself.
//!
//! Baselines are named by packet, never by who held a player id at the time, so a reused id needs no special case.

use std::collections::{HashMap, VecDeque};

use revived_proto::{PlayerState, SnapshotEntry, SnapshotUpdate, StateDelta, UpdateBody};

/// Most samples of one player sent after its baseline. At 20 Hz a receiver whose acknowledgements stop gets whole
/// states again after 1 s.
pub const MAX_SAMPLES: usize = 20;
/// The receiver takes packets up to 32 behind the newest (`ackbits`), and each may refer [`MAX_SAMPLES`] back.
const KEEP: usize = MAX_SAMPLES + 32 + 1;

#[derive(Default)]
struct Track {
    /// The newest state known to have arrived, and the packet it was in.
    base: Option<(u64, PlayerState)>,
    /// Sent after `base` and not known to have arrived, oldest first.
    pending: VecDeque<(u64, PlayerState)>,
}

/// What a peer was sent, per player.
#[derive(Default)]
pub(crate) struct SentStates {
    players: HashMap<u8, Track>,
}

impl SentStates {
    /// The smallest update that takes the receiver to `e` in packet `seq`, and records it as sent there.
    /// Packets are counted without wrapping: a player can go unsent for longer than a u16 of them.
    /// `None`, with nothing recorded, if it takes more than `room` bytes. `e.state` must be
    /// [`PlayerState::as_received`]; `acked` says whether an earlier packet arrived.
    pub fn update(&mut self, index: u64, e: &SnapshotEntry, room: usize, acked: impl Fn(u64) -> bool) -> Option<SnapshotUpdate> {
        let t = self.players.entry(e.id).or_default();
        if let Some(i) = t.pending.iter().rposition(|(i, _)| acked(*i)) {
            t.base = t.pending.drain(..=i).next_back();
        }
        if t.pending.len() >= MAX_SAMPLES {
            t.pending.pop_front();
            t.base = None;
        }
        let whole = SnapshotUpdate::from(*e);
        let delta = t.base.as_ref().and_then(|(at, base)| {
            let back = u8::try_from(index - *at).ok().filter(|b| *b > 0)?;
            let delta = StateDelta::between(base, &e.state)?;
            let state = delta.apply(base)?;
            Some((SnapshotUpdate { id: e.id, age_ms: e.age_ms, body: UpdateBody::Delta { back, delta } }, state))
        });
        let (update, state) = match delta {
            Some((d, state)) if d.encoded_len() < whole.encoded_len() => (d, state),
            _ => (whole, e.state),
        };
        if update.encoded_len() > room {
            return None;
        }
        t.pending.push_back((index, state));
        Some(update)
    }

    pub fn forget(&mut self, id: u8) {
        self.players.remove(&id);
    }
}

/// What a peer was told, per player, oldest packet first.
#[derive(Default)]
pub(crate) struct HeardStates {
    players: HashMap<u8, VecDeque<(u64, PlayerState)>>,
}

impl HeardStates {
    /// The whole states in packet `index` (counted without wrapping), or `None` if a baseline is missing.
    pub fn resolve(&self, index: u64, updates: &[SnapshotUpdate]) -> Option<Vec<SnapshotEntry>> {
        updates
            .iter()
            .map(|u| {
                let state = match &u.body {
                    UpdateBody::Full(s) => *s,
                    UpdateBody::Delta { back, delta } => {
                        let at = index.checked_sub(u64::from(*back))?;
                        let held = self.players.get(&u.id)?;
                        let i = held.binary_search_by_key(&at, |(i, _)| *i).ok()?;
                        delta.apply(&held[i].1)?
                    }
                };
                Some(SnapshotEntry { id: u.id, age_ms: u.age_ms, state })
            })
            .collect()
    }

    /// Keeps the states of accepted packet `index`.
    pub fn keep(&mut self, index: u64, entries: &[SnapshotEntry]) {
        for e in entries {
            let held = self.players.entry(e.id).or_default();
            // Packets can arrive out of order. An id listed twice in one packet (never by our server) keeps the first.
            let Err(i) = held.binary_search_by_key(&index, |(i, _)| *i) else { continue };
            held.insert(i, (index, e.state));
            if held.len() > KEEP {
                held.pop_front();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROOM: usize = 1000;

    fn at(x: f64) -> SnapshotEntry {
        SnapshotEntry { id: 3, age_ms: 0, state: PlayerState { pos: [x, 0.0, 0.0], ..Default::default() } }
    }

    fn back(u: &SnapshotUpdate) -> u8 {
        match u.body {
            UpdateBody::Full(_) => 0,
            UpdateBody::Delta { back, .. } => back,
        }
    }

    #[test]
    fn measures_from_the_newest_acknowledged_packet_only() {
        let mut s = SentStates::default();
        let mut send = |seq: u64, arrived: &[u64]| back(&s.update(seq, &at(seq as f64), ROOM, |q| arrived.contains(&q)).unwrap());
        assert_eq!(send(10, &[]), 0, "nothing sent yet");
        assert_eq!(send(11, &[]), 0, "sent, but nobody said it arrived");
        assert_eq!(send(12, &[10]), 2);
        assert_eq!(send(13, &[10]), 3, "12 may be lost: still from 10");
        assert_eq!(send(14, &[10, 12]), 2);
        assert_eq!(send(15, &[10, 11, 12]), 3, "a late acknowledgement never moves the baseline back");
    }

    #[test]
    fn goes_back_to_whole_states_when_acknowledgements_stop_and_recovers() {
        let mut s = SentStates::default();
        let mut send = |seq: u64, arrived: &dyn Fn(u64) -> bool| back(&s.update(seq, &at(seq as f64), ROOM, arrived).unwrap());
        send(0, &|_| false);
        for seq in 1..=MAX_SAMPLES as u64 {
            assert_ne!(send(seq, &|q| q == 0), 0, "{seq}");
        }
        for seq in 21..60 {
            assert_eq!(send(seq, &|q| q == 0), 0, "{seq}");
        }
        assert_eq!(send(60, &|q| q == 59), 1);
    }

    #[test]
    fn a_baseline_too_many_packets_back_is_not_used() {
        for (gap, want) in [(255u64, 255u8), (256, 0), (300, 0), (65_536 + 10, 0)] {
            let mut s = SentStates::default();
            s.update(65_500, &at(0.0), ROOM, |_| false);
            assert_eq!(back(&s.update(65_500 + gap, &at(1.0), ROOM, |_| true).unwrap()), want);
        }
    }

    #[test]
    fn an_update_that_does_not_fit_is_not_recorded() {
        let mut s = SentStates::default();
        assert!(s.update(1, &at(0.0), 55, |_| false).is_none());
        assert!(s.update(1, &at(0.0), 56, |_| false).is_some());
        assert_eq!(s.players[&3].pending.len(), 1);
        // Tried for packet 2, moved to packet 3.
        assert!(s.update(2, &at(1.0), 3, |q| q == 1).is_none());
        assert_eq!(back(&s.update(3, &at(1.0), ROOM, |q| q == 1).unwrap()), 2);
    }

    #[test]
    fn the_receiver_keeps_what_any_acceptable_packet_can_refer_to() {
        let mut h = HeardStates::default();
        for i in (0..200u64).filter(|i| i % 3 != 0) {
            h.keep(i, &[at(i as f64)]);
        }
        h.keep(198, &[at(198.0)]); // late
        assert_eq!(h.players[&3].len(), KEEP);
        let still = StateDelta::between(&at(0.0).state, &at(0.0).state).unwrap();
        let ask = |index, back| h.resolve(index, &[SnapshotUpdate { id: 3, age_ms: 0, body: UpdateBody::Delta { back, delta: still.clone() } }]);
        assert_eq!(ask(200, 2).unwrap()[0].state.pos[0], 198.0);
        assert_eq!(ask(200, 5), None, "195 never arrived");
        assert_eq!(ask(200, 200), None, "long gone");
        assert_eq!(ask(3, 200), None, "before the session began");
    }
}
