//! Function references: a function given to another resource or another language, in an export's arguments or
//! results or a local event's arguments. The function itself stays with its owner; what crosses is a
//! [`FuncRef`], and calling it runs the function in its owner with copied values.
//!
//! References are counted. When the last copy of one is gone, whichever runtime held it, the owner lets the
//! function go at the engine's next tick (or when it gives out the next reference).

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};

/// Most function references one resource keeps for others here (players' come on top,
/// [`MAX_GIVEN_RESOURCE`](crate::netref::MAX_GIVEN_RESOURCE)). Past it (and [`REFS_SLACK`]), those nobody holds are
/// collected, and if that isn't enough the oldest are let go.
pub const MAX_REFS: usize = 4096;
/// How far past [`MAX_REFS`] the table may grow before a collection, which is slow, makes room.
pub(crate) const REFS_SLACK: usize = 256;

/// References nobody holds any more.
#[derive(Clone, Default)]
pub(crate) struct Released(Arc<Mutex<Notes>>);

#[derive(Default)]
pub(crate) struct Notes {
    /// Functions of this side: (owner, id).
    pub local: Vec<(String, u64)>,
    /// Functions of the other side.
    pub remote: Vec<RemoteNote>,
}

/// Protocol 33: a function of the other side nobody here holds any more.
pub(crate) struct RemoteNote {
    pub peer: u8,
    pub session: u64,
    pub token: u64,
    /// This side's id for the reference.
    pub id: u64,
    /// How often it came.
    pub count: u32,
}

impl Released {
    pub(crate) fn take(&self) -> Notes {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

struct Inner {
    owner: String,
    incarnation: u64,
    id: u64,
    released: Released,
    remote: Option<Remote>,
}

/// Where a function of the other side is.
struct Remote {
    peer: u8,
    session: u64,
    token: u64,
    count: AtomicU32,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // This can run inside a garbage collector, so it only leaves a note.
        let mut notes = self.released.0.lock().unwrap_or_else(PoisonError::into_inner);
        match &self.remote {
            None => notes.local.push((std::mem::take(&mut self.owner), self.id)),
            Some(r) => notes.remote.push(RemoteNote { peer: r.peer, session: r.session, token: r.token, id: self.id, count: r.count.load(Ordering::Relaxed) }),
        }
    }
}

/// A [`FuncRef`] that doesn't keep the function.
pub(crate) struct WeakRef(Weak<Inner>);

impl WeakRef {
    pub(crate) fn upgrade(&self) -> Option<FuncRef> {
        self.0.upgrade().map(FuncRef)
    }
}

/// A function of one resource, as others hold it. Only the engine makes these.
#[derive(Clone)]
pub struct FuncRef(Arc<Inner>);

impl FuncRef {
    pub(crate) fn new(owner: &str, incarnation: u64, id: u64, released: &Released) -> Self {
        Self(Arc::new(Inner { owner: owner.to_string(), incarnation, id, released: released.clone(), remote: None }))
    }

    /// Protocol 33: a function `peer` sent and calls `token`. `owner` names the peer, for messages.
    pub(crate) fn remote(owner: &str, id: u64, released: &Released, peer: u8, session: u64, token: u64) -> Self {
        let remote = Some(Remote { peer, session, token, count: AtomicU32::new(1) });
        Self(Arc::new(Inner { owner: owner.to_string(), incarnation: 0, id, released: released.clone(), remote }))
    }

    /// Whether it is a function of the other side: calling it sends the call and answers later.
    pub fn is_remote(&self) -> bool {
        self.0.remote.is_some()
    }

    /// (peer, session, the peer's number for it) of a function of the other side.
    pub(crate) fn origin(&self) -> Option<(u8, u64, u64)> {
        self.0.remote.as_ref().map(|r| (r.peer, r.session, r.token))
    }

    /// The other side sent it once more.
    pub(crate) fn came_again(&self) {
        if let Some(r) = &self.0.remote {
            r.count.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Whether this is the only copy.
    pub(crate) fn is_sole(&self) -> bool {
        Arc::strong_count(&self.0) == 1
    }

    pub(crate) fn downgrade(&self) -> WeakRef {
        WeakRef(Arc::downgrade(&self.0))
    }

    /// The resource whose function it is, or the player (or "the server") for one of the other side.
    pub fn owner(&self) -> &str {
        &self.0.owner
    }

    pub fn id(&self) -> u64 {
        self.0.id
    }

    pub(crate) fn incarnation(&self) -> u64 {
        self.0.incarnation
    }
}

impl PartialEq for FuncRef {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for FuncRef {}

impl fmt::Debug for FuncRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "FuncRef({}, {})", self.0.owner, self.0.id)
    }
}

struct Kept {
    /// Where the function is in Lua's memory, for a Lua one.
    ptr: Option<usize>,
    held: Weak<Inner>,
}

/// The references one resource gave out.
#[derive(Default)]
pub(crate) struct RefTable {
    /// The same Lua function keeps one reference while somebody holds it.
    by_fn: HashMap<usize, u64>,
    /// By id, so oldest first.
    kept: BTreeMap<u64, Kept>,
    /// Fewest there were since [`Self::grown`] last said yes.
    low: usize,
}

impl RefTable {
    pub(crate) fn of_function(&self, ptr: usize) -> Option<FuncRef> {
        self.kept.get(self.by_fn.get(&ptr)?)?.held.upgrade().map(FuncRef)
    }

    pub(crate) fn insert(&mut self, r: &FuncRef, ptr: Option<usize>) {
        if let Some(p) = ptr {
            self.by_fn.insert(p, r.id());
        }
        self.kept.insert(r.id(), Kept { ptr, held: Arc::downgrade(&r.0) });
    }

    pub(crate) fn get(&self, id: u64) -> Option<FuncRef> {
        self.kept.get(&id)?.held.upgrade().map(FuncRef)
    }

    pub(crate) fn holds(&self, id: u64) -> bool {
        self.kept.contains_key(&id)
    }

    /// The oldest `n` that aren't in `but`.
    pub(crate) fn oldest(&self, n: usize, but: &std::collections::BTreeSet<u64>) -> Vec<u64> {
        self.kept.keys().filter(|id| !but.contains(id)).take(n).copied().collect()
    }

    pub(crate) fn len(&self) -> usize {
        self.kept.len()
    }

    /// Whether the table is past its size and grew by [`REFS_SLACK`] since this was last true: looking who holds what is slow.
    pub(crate) fn grown(&mut self) -> bool {
        let n = self.kept.len();
        let yes = n > MAX_REFS + REFS_SLACK && n > self.low + REFS_SLACK;
        if yes {
            self.low = n;
        }
        yes
    }

    /// Forgets `id`. Returns whether it was there.
    pub(crate) fn remove(&mut self, id: u64) -> bool {
        let Some(k) = self.kept.remove(&id) else { return false };
        self.low = self.low.min(self.kept.len());
        if let Some(p) = k.ptr {
            if self.by_fn.get(&p) == Some(&id) {
                self.by_fn.remove(&p);
            }
        }
        true
    }
}
