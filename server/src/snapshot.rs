//! Byte-aware packing within the old movement-only ceiling.
use revived_net::proto::SnapshotEntry;

// A maximal current state is 137 bytes (vehicle + colours + aim), and each
// entry also has a one-byte id and a two-byte age. Keep the old seven-maximal-
// entry envelope: with the 29-byte base, at least 190 reliable event bytes
// still fit under MAX_PACKET after its one-byte reliable count.
const MOVEMENT_BYTES: usize = 7 * (3 + 137);

pub fn movement_batches(mut remaining: &[SnapshotEntry]) -> impl Iterator<Item = &[SnapshotEntry]> {
    std::iter::from_fn(move || {
        let first = remaining.first()?;
        let mut used = 3 + first.state.encoded_len();
        let mut n = 1;
        for entry in &remaining[1..] {
            let len = 3 + entry.state.encoded_len();
            if used + len > MOVEMENT_BYTES {
                break;
            }
            used += len;
            n += 1;
        }
        let (batch, later) = remaining.split_at(n);
        remaining = later;
        Some(batch)
    })
}
