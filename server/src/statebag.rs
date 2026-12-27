//! SixM v0.2 (protocol 2): one world's state bags (docs/protocol.md "State bags").
//!
//! Behaviour follows FiveM's public state bag documentation, not its source: the server is authoritative; state
//! the server sets replicates unless it says otherwise; a client may write its own player bag and the bags of
//! entities it owns (never the global bag), and nothing at all in strict mode (`state_bag_strict`, FiveM's
//! `sv_stateBagStrictMode`). Every accepted change gets a revision from the world's counter, so receivers can
//! tell a late copy from a newer value. Bags are bounded per bag and per world. An entity's bag is removed with
//! its network id; a player's with the player. Only the bags of
//! entities a script saved survive a restart ([`crate::saved_entities`]).

use std::collections::BTreeMap;

use revived_net::proto::{state_refuse, valid_key, BagId, Value, MAX_STATE_KEY};

/// Most keys in one bag.
pub const MAX_KEYS_PER_BAG: usize = 128;
/// Most bytes (keys plus values on the wire) in one bag.
pub const MAX_BAG_BYTES: usize = 64 * 1024;
/// Most of those that players' own writes may hold.
pub const MAX_CLIENT_BAG_BYTES: usize = 16 * 1024;
/// Most bytes of state one world holds (every bag, replicated or not).
pub const MAX_WORLD_BYTES: usize = 2 * 1024 * 1024;
/// Most state events a joiner's backlog gets (the newest changes win past this).
pub const MAX_REPLAY: usize = 4096;
/// Client writes: per player, on average per second and in a burst.
pub const WRITE_RATE: f64 = 30.0;
pub const WRITE_BURST: f64 = 60.0;
/// And bytes of them (keys plus values), as every other player gets each one.
pub const WRITE_BYTE_RATE: f64 = 8.0 * 1024.0;
pub const WRITE_BYTE_BURST: f64 = 32.0 * 1024.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub value: Value,
    pub rev: u64,
    pub replicated: bool,
    /// A player wrote it last.
    pub by_client: bool,
}

pub(crate) fn cost(key: &str, v: &Value) -> usize {
    key.len() + v.wire_len()
}

/// One accepted change, for change handlers (server side, FiveM's `AddStateBagChangeHandler`).
#[derive(Clone, Debug, PartialEq)]
pub struct StateChange {
    /// The routing bucket (world) the bag lives in. The global bag's changes are reported once, for bucket 0.
    pub bucket: u8,
    pub bag: BagId,
    pub key: String,
    pub value: Option<Value>,
    pub rev: u64,
    pub replicated: bool,
    /// The player who wrote it, or 0 for the server.
    pub source: u8,
    /// In-process player occupation or move-stable entity identity at acceptance; never on the wire.
    pub(crate) occupation: Option<u64>,
}

/// What [`StateBags::set`] did.
#[derive(Clone, Debug, PartialEq)]
pub struct Applied {
    pub rev: u64,
    /// The `StateSet` value to send to the world, when receivers must hear about it: `Some(Some(v))` a new
    /// replicated value, `Some(None)` removal (also when a replicated key becomes local-only). `None`: nothing to
    /// send (a local-only change, or no change at all).
    pub send: Option<Option<Value>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StateStats {
    pub sets: u64,
    pub client_writes: u64,
    pub refused: u64,
    pub bags_removed: u64,
}

#[derive(Default)]
pub struct StateBags {
    bags: BTreeMap<BagId, BTreeMap<String, Entry>>,
    bytes: BTreeMap<BagId, usize>,
    world_bytes: usize,
    next_rev: u64,
    /// Accepted changes not yet given to the handlers (drained by the root server).
    pub(crate) changes: Vec<StateChange>,
    pub stats: StateStats,
}

impl StateBags {
    pub fn get(&self, bag: BagId, key: &str) -> Option<&Entry> {
        self.bags.get(&bag)?.get(key)
    }

    pub fn keys(&self, bag: BagId) -> impl Iterator<Item = (&str, &Entry)> {
        self.bags.get(&bag).into_iter().flat_map(|b| b.iter().map(|(k, e)| (k.as_str(), e)))
    }

    pub fn bag_count(&self) -> usize {
        self.bags.len()
    }

    pub fn world_bytes(&self) -> usize {
        self.world_bytes
    }

    /// The next revision of this world's counter.
    pub(crate) fn next_rev(&mut self) -> u64 {
        self.next_rev += 1;
        self.next_rev
    }

    /// Says who wrote `key` last, for a value brought over from another world.
    pub(crate) fn keep_writer(&mut self, bag: BagId, key: &str, by_client: bool) {
        if let Some(e) = self.bags.get_mut(&bag).and_then(|b| b.get_mut(key)) {
            e.by_client = by_client;
        }
    }

    /// Sets (or with `None` removes) `key` of `bag` at revision `rev` (from [`StateBags::next_rev`], or the root
    /// world's for the global bag). The caller checks that the bag exists and that `source` may write it. Errors
    /// with a [`state_refuse`] code.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn set_at(&mut self, bag: BagId, key: &str, value: Option<Value>, replicated: bool, rev: u64, source: u8, bucket: u8, occupation: Option<u64>) -> Result<Applied, u8> {
        if !valid_key(key) || key.len() > MAX_STATE_KEY || value.as_ref().is_some_and(|v| !v.is_valid()) {
            self.stats.refused += 1;
            return Err(state_refuse::READ_ONLY);
        }
        let old = self.bags.get(&bag).and_then(|b| b.get(key));
        let unchanged = match (&old, &value) {
            (Some(e), Some(v)) => e.value == *v && e.replicated == replicated,
            (None, None) => true,
            _ => false,
        };
        if unchanged {
            return Ok(Applied { rev: old.map_or(0, |e| e.rev), send: None });
        }
        let was_replicated = old.is_some_and(|e| e.replicated);
        let old_cost = old.map_or(0, |e| cost(key, &e.value));
        let new_cost = value.as_ref().map_or(0, |v| cost(key, v));
        let bag_bytes = self.bytes.get(&bag).copied().unwrap_or(0);
        let keys = self.bags.get(&bag).map_or(0, |b| b.len());
        if new_cost > old_cost {
            let grow = new_cost - old_cost;
            let client_full = source != 0 && {
                let others = self.keys(bag).filter(|(k, e)| e.by_client && *k != key).map(|(k, e)| cost(k, &e.value)).sum::<usize>();
                others + new_cost > MAX_CLIENT_BAG_BYTES
            };
            if client_full || bag_bytes + grow > MAX_BAG_BYTES || self.world_bytes + grow > MAX_WORLD_BYTES || (old.is_none() && keys >= MAX_KEYS_PER_BAG) {
                self.stats.refused += 1;
                return Err(state_refuse::FULL);
            }
        }
        let b = self.bags.entry(bag).or_default();
        match &value {
            Some(v) => {
                b.insert(key.to_owned(), Entry { value: v.clone(), rev, replicated, by_client: source != 0 });
            }
            None => {
                b.remove(key);
            }
        }
        if b.is_empty() {
            self.bags.remove(&bag);
        }
        let bytes = bag_bytes + new_cost - old_cost;
        if bytes == 0 {
            self.bytes.remove(&bag);
        } else {
            self.bytes.insert(bag, bytes);
        }
        self.world_bytes = self.world_bytes + new_cost - old_cost;
        self.stats.sets += 1;
        if source != 0 {
            self.stats.client_writes += 1;
        }
        let send = match (&value, replicated) {
            (Some(v), true) => Some(Some(v.clone())),
            _ if was_replicated => Some(None),
            _ => None,
        };
        self.changes.push(StateChange { bucket, bag, key: key.to_owned(), value, rev, replicated, source, occupation });
        Ok(Applied { rev, send })
    }

    /// The bag is gone with its subject (an entity deleted, a player left). Receivers drop it on their own
    /// (they see the NetDelete or Leave), so nothing is sent and handlers are not called.
    pub(crate) fn remove_bag(&mut self, bag: BagId) {
        if self.bags.remove(&bag).is_some() {
            self.stats.bags_removed += 1;
        }
        self.world_bytes -= self.bytes.remove(&bag).unwrap_or(0);
    }

    /// Replicated state a joiner should learn: global first, then players, then entities, as `StateSet` events
    /// (bag, key, rev, value). Past [`MAX_REPLAY`] the newest revisions win; within a bag kind, oldest first.
    /// Without `entities`, their bags are left out (`scoped_sync`: they come with the entities).
    pub(crate) fn replay(&self, entities: bool) -> Vec<(BagId, String, u64, Value)> {
        let mut all: Vec<(BagId, String, u64, Value)> = self
            .bags
            .iter()
            .filter(|(bag, _)| entities || !matches!(bag, BagId::Entity(_)))
            .flat_map(|(bag, keys)| keys.iter().filter(|(_, e)| e.replicated).map(|(k, e)| (*bag, k.clone(), e.rev, e.value.clone())))
            .collect();
        if all.len() > MAX_REPLAY {
            all.sort_by_key(|(_, _, rev, _)| std::cmp::Reverse(*rev));
            all.truncate(MAX_REPLAY);
        }
        let rank = |b: &BagId| match b {
            BagId::Global => 0,
            BagId::Player(_) => 1,
            BagId::Entity(_) => 2,
        };
        all.sort_by(|a, b| rank(&a.0).cmp(&rank(&b.0)).then(a.2.cmp(&b.2)));
        all
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use revived_net::proto::NetId;

    fn set(s: &mut StateBags, bag: BagId, key: &str, v: Option<Value>, replicated: bool) -> Result<Applied, u8> {
        let rev = s.next_rev();
        s.set_at(bag, key, v, replicated, rev, 0, 0, None)
    }

    #[test]
    fn revisions_rise_and_unchanged_values_send_nothing() {
        let mut s = StateBags::default();
        let a = set(&mut s, BagId::Global, "k", Some(Value::Int(1)), true).unwrap();
        let b = set(&mut s, BagId::Global, "k", Some(Value::Int(2)), true).unwrap();
        assert!(b.rev > a.rev);
        assert_eq!(b.send, Some(Some(Value::Int(2))));
        assert_eq!(set(&mut s, BagId::Global, "k", Some(Value::Int(2)), true).unwrap().send, None);
        // Becoming local-only removes it from receivers; a local-only change sends nothing.
        assert_eq!(set(&mut s, BagId::Global, "k", Some(Value::Int(3)), false).unwrap().send, Some(None));
        assert_eq!(set(&mut s, BagId::Global, "k", Some(Value::Int(4)), false).unwrap().send, None);
        assert_eq!(s.get(BagId::Global, "k").unwrap().value, Value::Int(4));
        assert!(s.replay(true).is_empty(), "local-only state is never replayed");
        assert_eq!(s.changes.len(), 4);
    }

    #[test]
    fn limits_per_bag_and_byte_accounting() {
        let mut s = StateBags::default();
        let bag = BagId::Player(1);
        for i in 0..MAX_KEYS_PER_BAG {
            set(&mut s, bag, &format!("k{i}"), Some(Value::Bool(true)), true).unwrap();
        }
        assert_eq!(set(&mut s, bag, "one-more", Some(Value::Bool(true)), true), Err(state_refuse::FULL));
        // Changing an existing key is still fine.
        set(&mut s, bag, "k0", Some(Value::Int(1)), true).unwrap();
        let big = Value::Bytes(vec![0; 500]);
        let mut n = 0;
        let ebag = BagId::Entity(NetId { index: 1, gen: 1 });
        while set(&mut s, ebag, &format!("b{n}"), Some(big.clone()), true).is_ok() {
            n += 1;
        }
        assert!(n * 500 <= MAX_BAG_BYTES && (n + 1) * 510 > MAX_BAG_BYTES, "{n}");
        // Players may fill less of a bag, whatever the server keeps in it.
        let pbag = BagId::Player(2);
        for i in 0..60 {
            set(&mut s, pbag, &format!("server{i}"), Some(Value::Bytes(vec![0; 500])), true).unwrap();
        }
        let mut client = |key: &str, len: usize| {
            let rev = s.next_rev();
            s.set_at(pbag, key, Some(Value::Bytes(vec![1; len])), true, rev, 2, 0, None)
        };
        let n = (0..100).take_while(|i| client(&format!("c{i}"), 500).is_ok()).count();
        assert!(n * 500 <= MAX_CLIENT_BAG_BYTES && (n + 1) * 510 > MAX_CLIENT_BAG_BYTES, "{n}");
        assert_eq!(client("server0", 512).unwrap_err(), state_refuse::FULL);
        assert!(client("c0", 500).is_ok());
        s.remove_bag(pbag);
        let total = s.world_bytes();
        s.remove_bag(ebag);
        assert!(s.world_bytes() < total);
        for i in 0..MAX_KEYS_PER_BAG {
            set(&mut s, bag, &format!("k{i}"), None, true).unwrap();
        }
        assert_eq!(s.world_bytes(), 0);
        assert_eq!(s.bag_count(), 0);
        assert_eq!(set(&mut s, bag, "", Some(Value::Bool(true)), true), Err(state_refuse::READ_ONLY));
        assert_eq!(set(&mut s, bag, "nan", Some(Value::Float(f64::NAN)), true), Err(state_refuse::READ_ONLY));
    }

    #[test]
    fn replay_is_bounded_newest_first_and_ordered_by_kind() {
        let mut s = StateBags::default();
        for p in 1..=40u8 {
            for i in 0..110 {
                set(&mut s, BagId::Player(p), &format!("k{i}"), Some(Value::Int(i)), true).unwrap();
            }
        }
        set(&mut s, BagId::Global, "g", Some(Value::Int(0)), true).unwrap();
        let r = s.replay(true);
        assert_eq!(r.len(), MAX_REPLAY);
        assert_eq!(r[0].0, BagId::Global);
        assert!(r[1..].windows(2).all(|w| w[0].2 < w[1].2));
        // The oldest changes are the ones left out.
        assert!(!r.iter().any(|(b, k, _, _)| *b == BagId::Player(1) && k == "k0"));
        assert!(r.iter().any(|(b, k, _, _)| *b == BagId::Player(40) && k == "k109"));
    }
}
