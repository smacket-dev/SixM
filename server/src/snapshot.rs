//! One tick's movement for one receiver, in as few datagrams as its byte budget allows.
//!
//! SixM v0.3: each receiver gets at most `movement_rate` of it. Below that everyone due goes out every tick. Above it
//! the nearest [`FULL_RATE`] players still do, and the others take turns (at least [`TURNS`] of them a tick), the near ones more often, so a crowd costs a
//! host a known upload per player instead of growing with the square of the players. The ambient world of a player's host
//! has a budget of its own of the same size: past it, its updates come less often.
use revived_net::proto::{Message, Packet, SnapshotEntry};
use revived_net::Connection;

use crate::{TICK_RATE, TICK_US};

// A maximal road-vehicle state is 137 bytes (vehicle + colours + aim), and each
// whole entry also has a one-byte id, a one-byte baseline and an age that takes
// one byte below 128 ms. Keep the old seven-maximal-entry envelope: with the
// 29-byte base, at least 190 reliable event bytes still fit under MAX_PACKET
// after its one-byte reliable count. SixM v0.2 (protocol 18): most entries are
// deltas of 5 to 60 bytes, so one datagram usually holds everyone.
const MOVEMENT_BYTES: usize = 7 * (3 + 137);
/// What a datagram costs besides its entries: the 29-byte base and the encrypted channel's tag and counter.
const DATAGRAM_BYTES: i64 = 53;
/// The nearest this many players go out every tick, whatever the budget.
pub const FULL_RATE: usize = 12;
/// And this many of the others, so that nobody is left out for good when the nearest alone overdraw it.
const TURNS: usize = 2;

/// The movement bytes one receiver may still get.
#[derive(Default)]
pub struct Budget(i64);

impl Budget {
    /// One tick's worth more, at `rate` KiB a second. At most two ticks' worth is saved up or owed.
    pub fn refill(&mut self, rate: u16) {
        let tick = i64::from(rate) * 1024 / i64::from(TICK_RATE);
        self.0 = (self.0.max(-2 * tick) + tick).min(2 * tick);
    }

    /// Whether anything is left, for traffic that comes in whole messages: the last one may overdraw it.
    pub fn take(&mut self, bytes: impl FnOnce() -> usize) -> bool {
        let left = self.0 > 0;
        if left {
            self.0 -= bytes() as i64;
        }
        left
    }

    /// Whether `players` might not all fit, so that their order matters.
    pub fn tight(&self, players: usize) -> bool {
        (players * (3 + 137)) as i64 + DATAGRAM_BYTES * (players as i64 / 7 + 1) > self.0
    }
}

/// A player due for a receiver.
#[derive(Clone, Copy)]
pub struct Due {
    /// Its place in the tick's list of states.
    pub at: usize,
    /// Distance from the receiver, squared.
    pub far2: f64,
    /// Time since the receiver was last sent it; `None`: never.
    pub waited_us: Option<u64>,
}

impl Due {
    /// Sorts the nearest first.
    fn near(&self) -> u32 {
        self.far2 as u32 // saturates past 65 km, which is no matter
    }

    /// Sorts whoever is most overdue first, then the nearest. A player due every tick (within 50 m) is as overdue after
    /// one tick as one due every fourth (past 400 m) after four. It grows until they are sent, so nobody is left out for
    /// good. In 64ths of the time allowed, so equals tie.
    /// Fits 56 bits.
    fn turn(&self) -> u64 {
        let overdue = self.waited_us.map_or(u32::MAX, |waited| {
            let ticks = match self.far2 {
                d if d <= 50.0 * 50.0 => 1,
                d if d <= 150.0 * 150.0 => 2,
                d if d <= 400.0 * 400.0 => 3,
                _ => 4,
            };
            // Half a tick more, because real ticks start a little early or late.
            let waited_ticks = waited.saturating_add(TICK_US / 2) / TICK_US;
            u32::try_from(waited_ticks * 64 / ticks).unwrap_or(u32::MAX)
        });
        u64::from(u32::MAX - overdue) << 24 | u64::from(self.near() >> 8)
    }
}

/// Puts the nearest [`FULL_RATE`] first, then the others by [`Due::turn`]. A full server does this for every player on
/// every tick, so it sorts plain numbers: the key, and the place in the list (there are at most 255 players) in the low
/// byte.
pub fn order(due: &mut Vec<Due>) {
    if due.len() <= FULL_RATE {
        return;
    }
    let mut keys: Vec<u64> = due.iter().zip(0u8..).map(|(d, i)| u64::from(d.near()) << 8 | u64::from(i)).collect();
    keys.select_nth_unstable(FULL_RATE);
    let at = |key: &u64| due[usize::from(*key as u8)];
    for k in &mut keys[FULL_RATE..] {
        *k = at(k).turn() << 8 | (*k & 0xFF);
    }
    keys[FULL_RATE..].sort_unstable();
    *due = keys.iter().map(at).collect();
}

/// The Snapshots that tell `conn`'s peer about `players`, in order, and how many of them fit the budget: at least one
/// Snapshot, empty if there is nobody, so a receiver always has a heartbeat to carry acknowledgements and events.
pub fn movement(conn: &mut Connection, now_us: u64, budget: &mut Budget, players: impl Iterator<Item = SnapshotEntry>) -> (Vec<Packet>, usize) {
    let mut out = Vec::new();
    let mut sent = 0;
    let mut players = players.peekable();
    loop {
        let mut batch = Vec::new();
        let mut room = MOVEMENT_BYTES;
        let mut full = false;
        budget.0 -= DATAGRAM_BYTES;
        while let Some(next) = players.peek().filter(|_| sent < FULL_RATE + TURNS || budget.0 > 0) {
            // The first entry always goes, whatever its size: every state fits an empty datagram.
            let limit = if batch.is_empty() { usize::MAX } else { room };
            let Some(update) = conn.snapshot_update(next, limit) else {
                full = true;
                break;
            };
            let bytes = update.encoded_len();
            room = room.saturating_sub(bytes);
            budget.0 -= bytes as i64;
            batch.push(update);
            sent += 1;
            players.next();
        }
        out.push(conn.build(Message::Snapshot { server_time_us: now_us, players: batch }));
        if !full {
            return (out, sent);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn due(at: usize, far: f64, waited_ticks: Option<u64>) -> Due {
        Due { at, far2: far * far, waited_us: waited_ticks.map(|t| t * TICK_US) }
    }

    #[test]
    fn the_nearest_go_first_then_whoever_waited_longest_for_their_distance() {
        let mut v: Vec<Due> = (0..FULL_RATE).map(|i| due(i, i as f64, Some(1))).collect();
        v.extend([due(20, 1000.0, Some(5)), due(21, 40.0, Some(1)), due(22, 100.0, Some(4)), due(23, 900.0, None), due(24, 30.0, Some(1))]);
        v.reverse();
        order(&mut v);
        let mut near: Vec<_> = v[..FULL_RATE].iter().map(|d| d.at).collect();
        near.sort_unstable();
        assert_eq!(near, (0..FULL_RATE).collect::<Vec<_>>());
        assert_eq!(v[FULL_RATE..].iter().map(|d| d.at).collect::<Vec<_>>(), [23, 22, 20, 24, 21]);
    }

    #[test]
    fn a_budget_is_neither_hoarded_nor_owed_for_long() {
        let mut b = Budget::default();
        (0..100).for_each(|_| b.refill(20));
        assert_eq!(b.0, 2048);
        b.0 = -100_000;
        b.refill(20);
        assert_eq!(b.0, -1024);
        assert!(b.tight(1));
        (0..10).for_each(|_| b.refill(20));
        assert!(!b.tight(10) && b.tight(16));
    }
}
