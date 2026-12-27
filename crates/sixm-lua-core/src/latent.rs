//! SixM v0.4 (protocol 21): latent events as scripts see them, on either side: ids, progress and cancelling.
//!
//! `TriggerLatentClientEvent` and `TriggerLatentServerEvent` return the event's id (FiveM's return nothing).
//! `SixM.GetLatentEventProgress(id)` answers from this [`Book`], which the host brings up to date every tick, and
//! `SixM.CancelLatentEvent(id)` leaves a note in it for the host. The book also bounds the memory events still
//! being sent take, which lives outside the scripts' own heaps.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use mlua::{Lua, Table, Value};

use crate::ResHandle;

#[derive(Debug)]
struct Live {
    resource: String,
    total: usize,
    sent: usize,
    receivers: usize,
    /// The host took it, so it is over once the host no longer reports it.
    taken: bool,
    /// Over for scripts; its bytes count until the host hears of it, as the payload may still wait there.
    cancelled: bool,
}

/// How far the host is with one event: the receiver that has the least, and how many still get it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    pub sent: usize,
    pub receivers: usize,
}

/// The latent events a side's scripts are sending.
#[derive(Debug)]
pub struct Book {
    live: BTreeMap<u32, Live>,
    cancels: Vec<u32>,
    last_id: u32,
    max_events: usize,
    max_bytes: usize,
}

impl Book {
    /// At most `max_events` events with `max_bytes` of payload may be on their way at once.
    pub fn new(max_events: usize, max_bytes: usize) -> Self {
        Self { live: BTreeMap::new(), cancels: Vec::new(), last_id: 0, max_events, max_bytes }
    }

    /// Room for an event of `total` bytes: its id, or why not.
    pub fn start(&mut self, resource: &str, total: usize) -> Result<u32, String> {
        let bytes: usize = self.live.values().map(|l| l.total).sum();
        if self.live.len() >= self.max_events || bytes + total > self.max_bytes {
            return Err(format!(
                "too many latent events are still being sent (at most {} with {} MiB in all)",
                self.max_events,
                self.max_bytes >> 20
            ));
        }
        loop {
            self.last_id = self.last_id.wrapping_add(1).max(1);
            if !self.live.contains_key(&self.last_id) {
                break;
            }
        }
        self.live.insert(self.last_id, Live { resource: resource.to_string(), total, sent: 0, receivers: 0, taken: false, cancelled: false });
        Ok(self.last_id)
    }

    /// The host has event `id` now.
    pub fn taken(&mut self, id: u32) {
        if let Some(l) = self.live.get_mut(&id) {
            l.taken = true;
        }
    }

    /// Whether the host has anything to report.
    pub fn is_empty(&self) -> bool {
        self.live.is_empty()
    }

    /// Where the host is with every event it still sends. Those it took and no longer names are over.
    pub fn sync(&mut self, now: &BTreeMap<u32, Progress>) {
        self.live.retain(|id, l| match now.get(id) {
            _ if l.cancelled => true, // until take_cancels
            Some(p) => {
                (l.sent, l.receivers) = (p.sent, p.receivers);
                true
            }
            None => !l.taken,
        });
    }

    /// Events scripts cancelled since the last call.
    pub fn take_cancels(&mut self) -> Vec<u32> {
        for id in &self.cancels {
            self.live.remove(id);
        }
        std::mem::take(&mut self.cancels)
    }

    /// The session ended: nothing is on its way any more.
    pub fn clear(&mut self) {
        self.live.clear();
        self.cancels.clear();
    }

    fn cancel(&mut self, resource: &str, id: u32) -> bool {
        // Ids are easy to guess, so a resource can only cancel its own.
        let Some(l) = self.live.get_mut(&id).filter(|l| l.resource == resource && !l.cancelled) else { return false };
        l.cancelled = true;
        self.cancels.push(id);
        true
    }
}

/// What a rate of 0 or less means, as in FiveM: this many bytes a second.
pub const DEFAULT_RATE: u32 = 25_000;

/// The byte rate argument: bytes a second, 0 or less for [`DEFAULT_RATE`].
pub fn rate_arg(v: &Value) -> Result<u32, String> {
    let n = match v {
        Value::Integer(i) => *i as f64,
        Value::Number(n) => *n,
        Value::String(s) => s.to_str().ok().and_then(|s| s.trim().parse().ok()).unwrap_or(f64::NAN),
        _ => f64::NAN,
    };
    if n.is_nan() {
        return Err("the bytes per second must be a number".into());
    }
    // The cast saturates.
    Ok(if n <= 0.0 { DEFAULT_RATE } else { n.ceil() as u32 })
}

fn id_arg(v: &Value) -> Option<u32> {
    match v {
        Value::Integer(i) => u32::try_from(*i).ok(),
        Value::Number(n) if n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(n) => Some(*n as u32),
        _ => None,
    }
}

/// `N.latent_progress(id)` and `N.latent_cancel(id)`.
pub fn install(n: &Table, lua: &Lua, book: &Rc<RefCell<Book>>, res: &ResHandle) -> mlua::Result<()> {
    let (b, r) = (book.clone(), res.clone());
    n.set("latent_progress", lua.create_function(move |lua, id: Value| {
        r.check()?;
        let b = b.borrow();
        let Some(l) = id_arg(&id).and_then(|id| b.live.get(&id)).filter(|l| !l.cancelled) else { return Ok(Value::Nil) };
        let t = lua.create_table()?;
        t.set("sent", l.sent)?;
        t.set("total", l.total)?;
        t.set("players", l.receivers)?;
        Ok(Value::Table(t))
    })?)?;
    let (b, r) = (book.clone(), res.clone());
    n.set("latent_cancel", lua.create_function(move |_, id: Value| {
        r.check()?;
        Ok(id_arg(&id).is_some_and(|id| b.borrow_mut().cancel(r.name(), id)))
    })?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_book_bounds_and_forgets() {
        let mut b = Book::new(2, 100);
        let one = b.start("a", 60).unwrap();
        assert!(b.start("a", 41).is_err(), "bytes");
        let two = b.start("a", 40).unwrap();
        assert!(b.start("a", 0).is_err(), "events");
        b.taken(one);
        b.sync(&BTreeMap::new());
        assert!(!b.is_empty(), "the host hasn't taken the second yet");
        assert!(!b.cancel("a", one), "over");
        assert!(!b.cancel("b", two), "another resource's");
        assert!(b.cancel("a", two) && !b.cancel("a", two));
        b.sync(&BTreeMap::new());
        assert!(b.start("a", 61).is_err(), "its payload may still wait for the host");
        assert_eq!(b.take_cancels(), [two]);
        assert!(b.is_empty());
    }

    #[test]
    fn rates_from_scripts() {
        assert_eq!(rate_arg(&Value::Integer(50_000)), Ok(50_000));
        assert_eq!((rate_arg(&Value::Integer(-1)), rate_arg(&Value::Integer(0))), (Ok(25_000), Ok(25_000)));
        assert_eq!(rate_arg(&Value::Number(0.5)), Ok(1));
        assert_eq!(rate_arg(&Value::Number(1e300)), Ok(u32::MAX));
        assert!(rate_arg(&Value::Nil).is_err() && rate_arg(&Value::Number(f64::NAN)).is_err());
    }
}
