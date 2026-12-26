//! SixM v0.2 (protocol 2): state bags as a client holds them (docs/protocol.md "State bags").
//!
//! Feeds on the server's `StateSet` and `StateRefused` events, and on `NetSpawn`, `NetDelete` and `Leave` to know
//! which entity and player bags still exist. A set is applied only if its revision is not older than the one
//! held for that key, so a copy that arrives late (a join backlog overtaken by a live change) never rolls a key
//! back. An entity's bag is dropped with its id, and a set for an entity id this client does not hold live is
//! ignored, so state never leaks onto the next entity in the same slot.
//!
//! Local writes ([`StateView::set`]) show at once. A replicated one also returns the `StateWrite` to send and stays
//! "unconfirmed" until the server's `StateSet` agrees or its `StateRefused` takes it back. Change handlers
//! (FiveM's `AddStateBagChangeHandler`) run for every change a script could observe.

use std::collections::BTreeMap;

use revived_proto::{valid_key, BagId, Event, NetId, Value};

/// One change, as handlers see it.
#[derive(Clone, Debug, PartialEq)]
pub struct StateChange {
    pub bag: BagId,
    pub key: String,
    /// The new value; `None` when the key was removed.
    pub value: Option<Value>,
    /// False for a local-only write (never sent).
    pub replicated: bool,
    /// True when the server's `StateSet` made the change, false for this client's own write (or its refusal).
    pub from_server: bool,
}

/// Which bags a handler hears about (FiveM's bag-name filter).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BagFilter {
    Exactly(BagId),
    AnyPlayer,
    AnyEntity,
}

impl BagFilter {
    fn matches(&self, bag: BagId) -> bool {
        match (self, bag) {
            (BagFilter::Exactly(b), bag) => *b == bag,
            (BagFilter::AnyPlayer, BagId::Player(_)) => true,
            (BagFilter::AnyEntity, BagId::Entity(_)) => true,
            _ => false,
        }
    }
}

type Handler = Box<dyn FnMut(&StateChange) + Send>;

#[derive(Clone, Debug, Default, PartialEq)]
struct Entry {
    /// Newest revision the server sent for this key (0: never).
    rev: u64,
    /// The server's value at `rev`.
    server: Option<Value>,
    /// This client's own value, not yet confirmed (replicated) or never sent (local-only).
    local: Option<(Option<Value>, bool)>,
}

impl Entry {
    fn current(&self) -> Option<&Value> {
        match &self.local {
            Some((v, _)) => v.as_ref(),
            None => self.server.as_ref(),
        }
    }
}

/// Counters for tests and logs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StateViewStats {
    pub applied: u64,
    /// Sets older than the revision held (a late copy).
    pub stale: u64,
    /// Sets for an entity this client does not hold live, or a player bag after its Leave.
    pub unknown_bag: u64,
    pub refused: u64,
}

#[derive(Default)]
pub struct StateView {
    bags: BTreeMap<BagId, BTreeMap<String, Entry>>,
    /// Live network entities by slot (from NetSpawn and NetDelete), so stale entity bags are recognised.
    entities: BTreeMap<u16, NetId>,
    handlers: Vec<(u32, Option<String>, Option<BagFilter>, Handler)>,
    next_cookie: u32,
    /// This client's own player id, once joined (its own bag is writable).
    pub me: Option<u8>,
    pub stats: StateViewStats,
}

impl StateView {
    /// The value of `key` in `bag` as this client sees it (its own unconfirmed write wins).
    pub fn get(&self, bag: BagId, key: &str) -> Option<&Value> {
        self.bags.get(&bag)?.get(key)?.current()
    }

    /// Every key with a value in `bag`.
    pub fn keys(&self, bag: BagId) -> Vec<(&str, &Value)> {
        self.bags.get(&bag).map(|b| b.iter().filter_map(|(k, e)| e.current().map(|v| (k.as_str(), v))).collect()).unwrap_or_default()
    }

    pub fn bags(&self) -> impl Iterator<Item = BagId> + '_ {
        self.bags.keys().copied()
    }

    /// FiveM's `AddStateBagChangeHandler`: `key` and `bag` filter (None = any). Returns a cookie for
    /// [`StateView::remove_change_handler`].
    pub fn add_change_handler(&mut self, key: Option<&str>, bag: Option<BagFilter>, f: impl FnMut(&StateChange) + Send + 'static) -> u32 {
        self.next_cookie += 1;
        self.handlers.push((self.next_cookie, key.map(str::to_owned), bag, Box::new(f)));
        self.next_cookie
    }

    pub fn remove_change_handler(&mut self, cookie: u32) -> bool {
        let n = self.handlers.len();
        self.handlers.retain(|(c, ..)| *c != cookie);
        n != self.handlers.len()
    }

    fn fire(&mut self, change: StateChange) {
        for (_, key, bag, f) in &mut self.handlers {
            if key.as_deref().is_none_or(|k| k == change.key) && bag.is_none_or(|b| b.matches(change.bag)) {
                f(&change);
            }
        }
    }

    /// A new session: nothing from the old one is valid (handlers stay).
    pub fn clear(&mut self) {
        self.bags.clear();
        self.entities.clear();
    }

    fn bag_exists(&self, bag: BagId) -> bool {
        match bag {
            BagId::Global | BagId::Player(_) => true,
            BagId::Entity(net) => self.entities.get(&net.index) == Some(&net),
        }
    }

    /// This client writes `key` of `bag`. Shows at once and runs handlers. Returns the event to send when
    /// `replicated`, or `None` (a local-only write, an invalid key or value, or a bag clients cannot write:
    /// the global bag, another player's). Whether the client owns an entity is the server's call.
    pub fn set(&mut self, bag: BagId, key: &str, value: Option<Value>, replicated: bool) -> Option<Event> {
        if !valid_key(key) || value.as_ref().is_some_and(|v| !v.is_valid()) || !self.bag_exists(bag) {
            return None;
        }
        let writable = match bag {
            BagId::Global => false,
            BagId::Player(id) => self.me == Some(id),
            BagId::Entity(_) => true,
        };
        if replicated && !writable {
            return None;
        }
        let e = self.bags.entry(bag).or_default().entry(key.to_owned()).or_default();
        let changed = e.current() != value.as_ref();
        e.local = Some((value.clone(), replicated));
        if changed {
            self.fire(StateChange { bag, key: key.to_owned(), value: value.clone(), replicated, from_server: false });
        }
        replicated.then(|| Event::StateWrite { bag, key: key.to_owned(), value })
    }

    /// Applies one server event; others are ignored. Returns true if it was about state bags (or changed which
    /// bags exist).
    pub fn apply_event(&mut self, ev: &Event) -> bool {
        match ev {
            Event::StateSet { bag, key, rev, value } => {
                self.apply_set(*bag, key, *rev, value.clone());
                true
            }
            Event::StateRefused { bag, key, .. } => {
                self.stats.refused += 1;
                let Some(e) = self.bags.get_mut(bag).and_then(|b| b.get_mut(key)) else { return true };
                if matches!(e.local, Some((_, true))) {
                    let before = e.current().cloned();
                    e.local = None;
                    let after = e.server.clone();
                    if before != after {
                        self.fire(StateChange { bag: *bag, key: key.clone(), value: after, replicated: true, from_server: false });
                    }
                }
                true
            }
            Event::NetSpawn { net, .. } => {
                // A new occupant of the slot: the old entity's bag is gone (its delete may be in a skipped backlog).
                if let Some(old) = self.entities.insert(net.index, *net).filter(|old| old != net) {
                    self.bags.remove(&BagId::Entity(old));
                }
                true
            }
            Event::NetDelete { net } => {
                if self.entities.get(&net.index) == Some(net) {
                    self.entities.remove(&net.index);
                }
                self.bags.remove(&BagId::Entity(*net));
                true
            }
            Event::Leave { id } => {
                self.bags.remove(&BagId::Player(*id));
                true
            }
            _ => false,
        }
    }

    fn apply_set(&mut self, bag: BagId, key: &str, rev: u64, value: Option<Value>) {
        if !self.bag_exists(bag) {
            self.stats.unknown_bag += 1;
            return;
        }
        let e = self.bags.entry(bag).or_default().entry(key.to_owned()).or_default();
        if rev < e.rev {
            self.stats.stale += 1;
            return;
        }
        self.stats.applied += 1;
        let before = e.current().cloned();
        e.rev = rev;
        e.server = value.clone();
        // The server agrees with our own write (or overruled it with a newer one): confirmed either way.
        if matches!(e.local, Some((_, true))) {
            e.local = None;
        }
        let after = e.current().cloned();
        if before != after {
            let local_only = matches!(e.local, Some((_, false)));
            if !local_only {
                self.fire(StateChange { bag, key: key.to_owned(), value: after, replicated: true, from_server: true });
            }
        }
    }
}

/// The game client's view of state bags, for its log (SixM v0.3 in-game check): the game has no scripts yet,
/// so this is how a player sees that server state reached them. The first [`StateLog::FULL`] changes get a line
/// each, then every [`StateLog::EVERY`]th, so a busy key cannot flood `sixm.log`.
#[derive(Default)]
pub struct StateLog {
    pub view: StateView,
    changes: u64,
}

impl StateLog {
    pub const FULL: u64 = 64;
    pub const EVERY: u64 = 100;

    /// A new session as player `me`: bags from an old one are dropped.
    pub fn joined(&mut self, me: u8) {
        self.view.clear();
        self.view.me = Some(me);
    }

    /// Feeds one server event. Returns the log line for a change a script would see, if it is one to show.
    pub fn event(&mut self, ev: &Event) -> Option<String> {
        let Event::StateSet { bag, key, rev, .. } = ev else {
            self.view.apply_event(ev);
            return None;
        };
        let before = self.view.get(*bag, key).cloned();
        self.view.apply_event(ev);
        let after = self.view.get(*bag, key).cloned();
        if before == after {
            return None;
        }
        self.changes += 1;
        if self.changes > Self::FULL && self.changes % Self::EVERY != 0 {
            return None;
        }
        let s = self.view.stats;
        let value = after.map_or_else(|| "nil".to_owned(), |v| match v {
            Value::Packed(b) => format!("a packed value of {} bytes", b.len()),
            v => format!("{v:?}"),
        });
        Some(format!(
            "net: state {bag} {key} = {value} (rev {rev}; change {}, applied {}, stale {}, unknown bag {})",
            self.changes, s.applied, s.stale, s.unknown_bag
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    const A: NetId = NetId { index: 1, gen: 1 };
    const B: NetId = NetId { index: 1, gen: 2 };

    fn spawn(net: NetId) -> Event {
        Event::NetSpawn { net, owner: 1, epoch: 1, req: 0, kind: 1, model: 7, pos: [0.0; 3] }
    }

    fn set(bag: BagId, key: &str, rev: u64, v: i64) -> Event {
        Event::StateSet { bag, key: key.into(), rev, value: Some(Value::Int(v)) }
    }

    #[test]
    fn older_revisions_never_roll_a_key_back() {
        let mut v = StateView::default();
        v.apply_event(&set(BagId::Global, "k", 5, 50));
        v.apply_event(&set(BagId::Global, "k", 3, 30));
        assert_eq!(v.get(BagId::Global, "k"), Some(&Value::Int(50)));
        v.apply_event(&Event::StateSet { bag: BagId::Global, key: "k".into(), rev: 6, value: None });
        v.apply_event(&set(BagId::Global, "k", 4, 40));
        assert_eq!(v.get(BagId::Global, "k"), None, "a removal is a revision too");
        assert_eq!(v.stats.stale, 2);
    }

    #[test]
    fn entity_bags_die_with_their_id_and_never_reach_the_next_occupant() {
        let mut v = StateView::default();
        v.apply_event(&set(BagId::Entity(A), "fuel", 1, 9));
        assert_eq!(v.stats.unknown_bag, 1, "no spawn yet");
        v.apply_event(&spawn(A));
        v.apply_event(&set(BagId::Entity(A), "fuel", 2, 9));
        assert_eq!(v.get(BagId::Entity(A), "fuel"), Some(&Value::Int(9)));
        v.apply_event(&Event::NetDelete { net: A });
        assert!(v.keys(BagId::Entity(A)).is_empty());
        v.apply_event(&spawn(B));
        v.apply_event(&set(BagId::Entity(A), "fuel", 3, 1));
        assert!(v.keys(BagId::Entity(B)).is_empty() && v.keys(BagId::Entity(A)).is_empty());
        // A spawn that replaces a slot whose delete we never saw drops the old bag too.
        v.apply_event(&set(BagId::Entity(B), "x", 4, 1));
        v.apply_event(&spawn(NetId { index: 1, gen: 3 }));
        assert!(v.keys(BagId::Entity(B)).is_empty());
    }

    #[test]
    fn own_writes_show_at_once_and_a_refusal_takes_them_back() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mut v = StateView { me: Some(2), ..Default::default() };
        let s = seen.clone();
        v.add_change_handler(Some("job"), Some(BagFilter::AnyPlayer), move |c| s.lock().unwrap().push((c.value.clone(), c.from_server)));
        v.apply_event(&set(BagId::Player(2), "job", 1, 1));
        let ev = v.set(BagId::Player(2), "job", Some(Value::Int(2)), true);
        assert_eq!(ev, Some(Event::StateWrite { bag: BagId::Player(2), key: "job".into(), value: Some(Value::Int(2)) }));
        assert_eq!(v.get(BagId::Player(2), "job"), Some(&Value::Int(2)));
        v.apply_event(&Event::StateRefused { bag: BagId::Player(2), key: "job".into(), why: 1 });
        assert_eq!(v.get(BagId::Player(2), "job"), Some(&Value::Int(1)));
        // Accepted: the echo confirms it without a second change.
        v.set(BagId::Player(2), "job", Some(Value::Int(3)), true);
        v.apply_event(&set(BagId::Player(2), "job", 2, 3));
        let i = |n| (Some(Value::Int(n)), true);
        assert_eq!(*seen.lock().unwrap(), vec![i(1), (Some(Value::Int(2)), false), (Some(Value::Int(1)), false), (Some(Value::Int(3)), false)]);
        // Clients can't write the global bag or someone else's.
        assert_eq!(v.set(BagId::Global, "x", Some(Value::Bool(true)), true), None);
        assert_eq!(v.set(BagId::Player(3), "x", Some(Value::Bool(true)), true), None);
        // A local-only write is never sent and a server change for that key does not override it.
        assert_eq!(v.set(BagId::Player(3), "x", Some(Value::Bool(true)), false), None);
        v.apply_event(&Event::StateSet { bag: BagId::Player(3), key: "x".into(), rev: 5, value: Some(Value::Bool(false)) });
        assert_eq!(v.get(BagId::Player(3), "x"), Some(&Value::Bool(true)));
    }

    #[test]
    fn handlers_filter_by_key_and_bag_and_can_be_removed() {
        let n = Arc::new(Mutex::new(0));
        let mut v = StateView::default();
        let c = n.clone();
        let cookie = v.add_change_handler(None, Some(BagFilter::Exactly(BagId::Global)), move |_| *c.lock().unwrap() += 1);
        v.apply_event(&set(BagId::Global, "a", 1, 1));
        v.apply_event(&set(BagId::Player(4), "a", 2, 1));
        v.apply_event(&set(BagId::Global, "a", 3, 1)); // same value: no change
        assert_eq!(*n.lock().unwrap(), 1);
        assert!(v.remove_change_handler(cookie));
        v.apply_event(&set(BagId::Global, "a", 4, 2));
        assert_eq!(*n.lock().unwrap(), 1);
        // A player's bag goes with its Leave.
        v.apply_event(&Event::Leave { id: 4 });
        assert!(v.keys(BagId::Player(4)).is_empty());
    }

    #[test]
    fn state_log_shows_changes_and_thins_out_a_busy_key() {
        let mut log = StateLog::default();
        log.joined(2);
        let line = log.event(&set(BagId::Global, "uptime", 1, 5)).expect("first change is logged");
        assert!(line.contains("state global uptime = Int(5)"), "{line}");
        assert_eq!(log.event(&set(BagId::Global, "uptime", 2, 5)), None, "same value: not a change");
        assert_eq!(log.event(&set(BagId::Global, "uptime", 1, 9)), None, "stale copy: not a change");
        let gone = log.event(&Event::StateSet { bag: BagId::Player(2), key: "score".into(), rev: 3, value: None });
        assert_eq!(gone, None, "removing a key nobody set changes nothing");
        let mut shown = 1;
        for rev in 3..=300 {
            if log.event(&set(BagId::Global, "uptime", rev, rev as i64)).is_some() {
                shown += 1;
            }
        }
        // 299 changes: the first 64 have lines, then changes 100, 200 and 300.
        assert_eq!(shown, StateLog::FULL as usize + 2);
        assert_eq!(log.view.stats.stale, 1);
        log.joined(3);
        assert_eq!(log.view.get(BagId::Global, "uptime"), None, "a new session starts empty");
        assert!(log.event(&set(BagId::Player(3), "score", 1, 7)).unwrap().contains("player:3 score = Int(7)"));
    }
}
