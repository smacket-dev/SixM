//! Function references: a function given to another resource or another language, in an export's arguments or
//! results or a local event's arguments. The function itself stays with its owner; what crosses is a
//! [`FuncRef`], and calling it runs the function in its owner with copied values.
//!
//! References are counted. When the last copy of one is gone, whichever runtime held it, the owner lets the
//! function go at the engine's next tick (or when it gives out the next reference).

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex, PoisonError, Weak};

/// Most function references one resource keeps for others. Past it (and [`REFS_SLACK`]), those nobody holds are
/// collected, and if that isn't enough the oldest are let go.
pub const MAX_REFS: usize = 4096;
/// How far past [`MAX_REFS`] the table may grow before a collection, which is slow, makes room.
pub(crate) const REFS_SLACK: usize = 256;

/// References nobody holds any more: (owner, id).
#[derive(Clone, Default)]
pub(crate) struct Released(Arc<Mutex<Vec<(String, u64)>>>);

impl Released {
    pub(crate) fn take(&self) -> Vec<(String, u64)> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

struct Inner {
    owner: String,
    incarnation: u64,
    id: u64,
    released: Released,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // This can run inside a garbage collector, so it only leaves a note.
        self.released.0.lock().unwrap_or_else(PoisonError::into_inner).push((std::mem::take(&mut self.owner), self.id));
    }
}

/// A function of one resource, as others hold it. Only the engine makes these.
#[derive(Clone)]
pub struct FuncRef(Arc<Inner>);

impl FuncRef {
    pub(crate) fn new(owner: &str, incarnation: u64, id: u64, released: &Released) -> Self {
        Self(Arc::new(Inner { owner: owner.to_string(), incarnation, id, released: released.clone() }))
    }

    /// The resource whose function it is.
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

    pub(crate) fn len(&self) -> usize {
        self.kept.len()
    }

    /// Forgets `id`. Returns whether it was there.
    pub(crate) fn remove(&mut self, id: u64) -> bool {
        let Some(k) = self.kept.remove(&id) else { return false };
        if let Some(p) = k.ptr {
            if self.by_fn.get(&p) == Some(&id) {
                self.by_fn.remove(&p);
            }
        }
        true
    }

    pub(crate) fn oldest(&self) -> Option<u64> {
        self.kept.keys().next().copied()
    }
}
