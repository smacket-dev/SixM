//! One tick's movement for one receiver, in as few datagrams as its byte budget allows.
use revived_net::proto::{Message, Packet, SnapshotEntry};
use revived_net::Connection;

// A maximal road-vehicle state is 137 bytes (vehicle + colours + aim), and each
// whole entry also has a one-byte id, a one-byte baseline and an age that takes
// one byte below 128 ms. Keep the old seven-maximal-entry envelope: with the
// 29-byte base, at least 190 reliable event bytes still fit under MAX_PACKET
// after its one-byte reliable count. SixM v0.2 (protocol 18): most entries are
// deltas of 5 to 60 bytes, so one datagram usually holds everyone.
const MOVEMENT_BYTES: usize = 7 * (3 + 137);

/// The Snapshots that tell `conn`'s peer about `players`, in order: at least one, empty if there is nobody, so a
/// receiver always has a heartbeat to carry acknowledgements and events.
pub fn movement(conn: &mut Connection, now_us: u64, mut players: &[SnapshotEntry]) -> Vec<Packet> {
    let mut out = Vec::new();
    loop {
        let mut batch = Vec::new();
        let mut room = MOVEMENT_BYTES;
        while let Some((next, later)) = players.split_first() {
            // The first entry always goes, whatever its size: every state fits an empty datagram.
            let limit = if batch.is_empty() { usize::MAX } else { room };
            let Some(update) = conn.snapshot_update(next, limit) else { break };
            room = room.saturating_sub(update.encoded_len());
            batch.push(update);
            players = later;
        }
        out.push(conn.build(Message::Snapshot { server_time_us: now_us, players: batch }));
        if players.is_empty() {
            return out;
        }
    }
}
