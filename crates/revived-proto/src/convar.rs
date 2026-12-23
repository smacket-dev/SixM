//! SixM v0.4 (protocol 28): replicated convars (`setr`), server to client (docs/protocol.md "Replicated convars").
//!
//! [`Event::Convars`] carries parts of values: a short value is one part, a long one several, in order. An event holds
//! as many parts as fit in [`EVENT_BYTES`], so a server's settings take few events. Every set convar goes to a new
//! session before the resources that read them; afterwards only what changed.

use std::collections::BTreeMap;

use crate::codec::{Error, Reader, Result, Writer};
use crate::Event;

/// Longest convar name, in bytes.
pub const MAX_CONVAR_NAME: usize = 64;
/// Longest convar value, in bytes.
pub const MAX_CONVAR_VALUE: usize = 4096;
/// Most convars a server has, and so a client keeps.
pub const MAX_CONVARS: usize = 1024;
/// Most bytes of parts one [`Event::Convars`] carries (as script events' chunks, so two fit in a packet).
pub const EVENT_BYTES: usize = 480;

/// `total` of a part that says the convar is no longer replicated.
const GONE: u16 = u16::MAX;
/// Bytes a part takes besides its name and data: name length, total, offset, data length.
const PART_OVERHEAD: usize = 7;
/// The least data worth starting in what is left of an event.
const MIN_DATA: usize = 32;

/// A name is letters, digits and `_ - . :`, at most [`MAX_CONVAR_NAME`] bytes.
pub fn valid_convar_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_CONVAR_NAME
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
}

/// One part of an [`Event::Convars`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConvarPart {
    pub name: String,
    /// `None`: clients may no longer read it.
    pub chunk: Option<ConvarChunk>,
}

/// `data` belongs at byte `at` of a value `total` bytes long.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConvarChunk {
    pub total: u16,
    pub at: u16,
    pub data: Vec<u8>,
}

pub(crate) fn encode(w: &mut Writer, parts: &[ConvarPart]) {
    w.u8(parts.len() as u8);
    for p in parts {
        w.str(&p.name, MAX_CONVAR_NAME);
        match &p.chunk {
            None => w.u16(GONE),
            Some(c) => {
                w.u16(c.total);
                w.u16(c.at);
                w.u16(c.data.len() as u16);
                w.bytes(&c.data);
            }
        }
    }
}

pub(crate) fn decode(r: &mut Reader) -> Result<Vec<ConvarPart>> {
    let n = r.u8()?;
    let mut parts = Vec::with_capacity(usize::from(n).min(EVENT_BYTES / 4));
    for _ in 0..n {
        let name = r.str(MAX_CONVAR_NAME)?;
        if !valid_convar_name(&name) {
            return Err(Error::BadValue("convar name"));
        }
        let total = r.u16()?;
        if total == GONE {
            parts.push(ConvarPart { name, chunk: None });
            continue;
        }
        let (at, len) = (r.u16()?, r.u16()?);
        let end = usize::from(at) + usize::from(len);
        if usize::from(total) > MAX_CONVAR_VALUE || end > usize::from(total) || (len == 0 && total != 0) {
            return Err(Error::BadValue("convar part"));
        }
        parts.push(ConvarPart { name, chunk: Some(ConvarChunk { total, at, data: r.take(usize::from(len))?.to_vec() }) });
    }
    Ok(parts)
}

/// The events that tell a client these convars' values (`None`: no longer replicated), in order.
pub fn convar_events<'a>(list: impl IntoIterator<Item = (&'a str, Option<&'a str>)>) -> Vec<Event> {
    let mut out = Vec::new();
    let mut parts = Vec::new();
    let mut used = 0;
    let mut close = |parts: &mut Vec<ConvarPart>, used: &mut usize| {
        if !parts.is_empty() {
            out.push(Event::Convars { parts: std::mem::take(parts) });
        }
        *used = 0;
    };
    for (name, value) in list {
        let head = PART_OVERHEAD + name.len();
        let bytes = value.map(str::as_bytes);
        let mut at = 0;
        loop {
            let left = bytes.map_or(0, |b| b.len() - at);
            if parts.len() == usize::from(u8::MAX) || used + head + left.min(MIN_DATA) > EVENT_BYTES {
                close(&mut parts, &mut used);
            }
            let n = left.min(EVENT_BYTES - used - head);
            let chunk = bytes.map(|b| ConvarChunk { total: b.len() as u16, at: at as u16, data: b[at..at + n].to_vec() });
            parts.push(ConvarPart { name: name.to_string(), chunk });
            used += head + n;
            at += n;
            if n == left {
                break;
            }
        }
    }
    close(&mut parts, &mut used);
    out
}

/// Convars as a client holds them.
#[derive(Clone, Debug, Default)]
pub struct ConvarView {
    /// By lower-case name: the name as the server wrote it, and the value.
    vars: BTreeMap<String, (String, String)>,
    /// A long value whose last part hasn't come: its lower-case name, its whole size, what came.
    partial: Option<(String, u16, Vec<u8>)>,
    /// Parts dropped: out of place, not text, or past [`MAX_CONVARS`].
    pub broken: u64,
}

impl ConvarView {
    /// A new session: nothing of the last one holds.
    pub fn clear(&mut self) {
        self.vars.clear();
        self.partial = None;
    }

    /// The value of `name`, ignoring case.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.vars.get(&name.to_ascii_lowercase()).map(|(_, v)| v.as_str())
    }

    /// Every convar's name and value.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &str)> {
        self.vars.values().map(|(n, v)| (n.as_str(), v.as_str()))
    }

    /// Takes in one event's parts. Returns what changed, in order: the name, and the new value or `None`.
    pub fn apply(&mut self, parts: &[ConvarPart]) -> Vec<(String, Option<String>)> {
        let mut out = Vec::new();
        for p in parts {
            let key = p.name.to_ascii_lowercase();
            let Some(c) = &p.chunk else {
                self.partial = None;
                if let Some((name, _)) = self.vars.remove(&key) {
                    out.push((name, None));
                }
                continue;
            };
            if c.at == 0 {
                self.partial = Some((key.clone(), c.total, Vec::new()));
            }
            let Some((name, total, buf)) = &mut self.partial else {
                self.broken += 1;
                continue;
            };
            if *name != key || *total != c.total || buf.len() != usize::from(c.at) {
                self.partial = None;
                self.broken += 1;
                continue;
            }
            buf.extend_from_slice(&c.data);
            if buf.len() < usize::from(c.total) {
                continue;
            }
            let (_, _, buf) = self.partial.take().expect("just filled");
            let value = String::from_utf8(buf).ok().filter(|v| !v.chars().any(char::is_control));
            let known = self.vars.contains_key(&key);
            let Some(value) = value.filter(|_| known || self.vars.len() < MAX_CONVARS) else {
                self.broken += 1;
                continue;
            };
            let slot = self.vars.entry(key).or_insert_with(|| (p.name.clone(), String::new()));
            if !known || slot.1 != value {
                slot.1.clone_from(&value);
                out.push((slot.0.clone(), Some(value)));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wire(ev: &Event) -> Event {
        let p = crate::Packet { header: Default::default(), events: vec![(1, ev.clone())], msg: crate::Message::Events };
        crate::Packet::decode(&p.encode().unwrap()).unwrap().events.remove(0).1
    }

    fn feed(v: &mut ConvarView, evs: &[Event]) -> Vec<(String, Option<String>)> {
        evs.iter()
            .flat_map(|e| {
                let Event::Convars { parts } = wire(e) else { panic!() };
                v.apply(&parts)
            })
            .collect()
    }

    #[test]
    fn values_of_every_size_arrive_whole_and_in_few_events() {
        let long = "é".repeat(MAX_CONVAR_VALUE / 2);
        let mut vars: Vec<(String, String)> = (0..100).map(|i| (format!("setting:{i}"), format!("value {i}"))).collect();
        vars.insert(50, ("Long".into(), long.clone()));
        vars.insert(3, ("empty".into(), String::new()));
        for n in (0..EVENT_BYTES + 40).step_by(7) {
            vars.push((format!("n{n}"), "x".repeat(n)));
        }
        let evs = convar_events(vars.iter().map(|(n, v)| (n.as_str(), Some(v.as_str()))));
        let bytes: usize = vars.iter().map(|(n, v)| n.len() + v.len() + PART_OVERHEAD).sum();
        assert!(evs.len() <= bytes / (EVENT_BYTES - 120) + 1, "{} events for {bytes} bytes", evs.len());
        for e in &evs {
            let mut w = Writer::default();
            e.encode(&mut w);
            assert!(w.buf.len() <= EVENT_BYTES + 2, "{}", w.buf.len());
        }
        let mut v = ConvarView::default();
        let got = feed(&mut v, &evs);
        assert_eq!(got, vars.iter().map(|(n, x)| (n.clone(), Some(x.clone()))).collect::<Vec<_>>());
        assert_eq!((v.get("LONG"), v.get("empty"), v.broken), (Some(long.as_str()), Some(""), 0));
        assert!(feed(&mut v, &evs).is_empty(), "the same values change nothing");
        assert_eq!(feed(&mut v, &convar_events([("long", None), ("never", None)])), [("Long".to_string(), None)]);
        assert_eq!(v.get("long"), None);
        assert!(convar_events([]).is_empty());
    }

    #[test]
    fn parts_that_make_no_sense_are_dropped() {
        let part = |name: &str, total, at, data: &[u8]| ConvarPart { name: name.into(), chunk: Some(ConvarChunk { total, at, data: data.to_vec() }) };
        let mut v = ConvarView::default();
        assert!(v.apply(&[part("a", 4, 2, b"xx")]).is_empty(), "no start");
        assert!(v.apply(&[part("a", 4, 0, b"xx"), part("b", 4, 2, b"xx"), part("a", 4, 2, b"xx")]).is_empty(), "another's part between");
        assert!(v.apply(&[part("a", 1, 0, b"\xff"), part("a", 1, 0, b"\n")]).is_empty(), "not text");
        assert_eq!(v.broken, 5);
        for i in 0..MAX_CONVARS + 5 {
            v.apply(&[part(&format!("v{i}"), 1, 0, b"1")]);
        }
        assert_eq!((v.iter().count(), v.broken), (MAX_CONVARS, 10));

        let refused = |p: ConvarPart| {
            let mut w = Writer::default();
            encode(&mut w, &[p]);
            decode(&mut Reader::new(&w.buf)).is_err()
        };
        assert!(refused(part("a b", 1, 0, b"1")) && refused(part("", 1, 0, b"1")));
        assert!(refused(part("a", 1, 0, b"12")) && refused(part("a", 5, 1, b"")));
        assert!(refused(part("a", MAX_CONVAR_VALUE as u16 + 1, 0, b"1")));
        assert!(!refused(part("a", 0, 0, b"")));
        assert!(decode(&mut Reader::new(&[200, 1, b'a'])).is_err());
    }
}
