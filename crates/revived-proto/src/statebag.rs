//! SixM v0.2 (protocol 2): state bags (docs/protocol.md "State bags").
//!
//! Behaviour follows FiveM's public documentation of state bags (GlobalState, player state, entity state,
//! replicated or not, server-authoritative writes, `sv_stateBagStrictMode`), not its source. A bag is named by
//! a [`BagId`]: the world's global bag, a player's bag (by player id) or a network entity's bag (by its full
//! [`NetId`], so a bag never outlives its entity into the next occupant of the slot). Values are typed
//! ([`Value`]) and bounded in size. Tables, vectors and long strings travel as one packed value
//! ([`Value::Packed`], protocol 32), in several events if it is large.

use crate::codec::{Error, Reader, Result, Writer};
use crate::netevent::{pack, unpack, Arg};
use crate::NetId;

/// Longest key, in bytes. Keys are non-empty UTF-8 without control characters.
pub const MAX_STATE_KEY: usize = 64;
/// Longest string or byte value, in bytes. A whole event stays well inside one packet.
pub const MAX_STATE_VALUE: usize = 512;
/// SixM v0.4 (protocol 32): longest [`Value::Packed`], in bytes.
pub const MAX_STATE_PACKED: usize = 8 * 1024;
/// Most bytes of a [`Value::Packed`] one event carries. The connection sends the ones before its last piece in
/// `Event::StateChunk`s ahead of the event itself, and puts them back in front of it on arrival.
pub const STATE_CHUNK: usize = crate::netevent::EVENT_CHUNK;

/// Which bag a key belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BagId {
    /// FiveM's `GlobalState`: only the server writes it.
    Global,
    /// FiveM's `Player(id).state`: the server, and (unless strict) that player.
    Player(u8),
    /// FiveM's `Entity(e).state`: the server, and (unless strict) the entity's current owner.
    Entity(NetId),
}

impl BagId {
    pub(crate) fn encode(self, w: &mut Writer) {
        match self {
            BagId::Global => w.u8(0),
            BagId::Player(id) => {
                w.u8(1);
                w.u8(id);
            }
            BagId::Entity(net) => {
                w.u8(2);
                net.encode(w);
            }
        }
    }

    pub(crate) fn decode(r: &mut Reader) -> Result<Self> {
        Ok(match r.u8()? {
            0 => BagId::Global,
            1 => match r.u8()? {
                0 => return Err(Error::BadValue("player bag 0")),
                id => BagId::Player(id),
            },
            2 => BagId::Entity(NetId::decode(r)?),
            _ => return Err(Error::BadValue("bag kind")),
        })
    }
}

/// FiveM's bag names: `global`, `player:<id>`, `entity:<net index>`. The generation is not part of the name
/// (as in FiveM, where a network id is one number); [`BagId`] itself keeps it.
impl std::fmt::Display for BagId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BagId::Global => f.write_str("global"),
            BagId::Player(id) => write!(f, "player:{id}"),
            BagId::Entity(net) => write!(f, "entity:{}", net.index),
        }
    }
}

/// A state value. Floats and vectors must be finite.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Bytes(Vec<u8>),
    Vec3([f32; 3]),
    /// SixM v0.4 (protocol 32): one script value the others can't hold (a table, another vector, a longer string), as
    /// [`Value::packed`] makes it.
    Packed(Vec<u8>),
}

/// The entries of every map in order of their packed keys, so equal tables pack alike.
fn sort_maps(a: &mut Arg) {
    match a {
        Arg::Array(v) => v.iter_mut().for_each(sort_maps),
        Arg::Map(v) => {
            v.iter_mut().for_each(|(k, x)| {
                sort_maps(k);
                sort_maps(x);
            });
            v.sort_by_cached_key(|(k, _)| pack(std::slice::from_ref(k)));
        }
        _ => {}
    }
}

fn finite(a: &Arg) -> bool {
    match a {
        Arg::Float(f) => f.is_finite(),
        Arg::Vec(v) => v.is_finite(),
        Arg::Array(v) => v.iter().all(finite),
        Arg::Map(v) => v.iter().all(|(k, x)| finite(k) && finite(x)),
        Arg::Nil | Arg::Bool(_) | Arg::Int(_) | Arg::Str(_) | Arg::Func(_) => true,
    }
}

fn holds_function(a: &Arg) -> bool {
    match a {
        Arg::Func(_) => true,
        Arg::Array(v) => v.iter().any(holds_function),
        Arg::Map(v) => v.iter().any(|(k, x)| holds_function(k) || holds_function(x)),
        _ => false,
    }
}

impl Value {
    /// `arg` as a [`Value::Packed`]: the MessagePack array [`pack`] makes of it alone. The error says why it can't
    /// be a state value.
    pub fn packed(mut arg: Arg) -> std::result::Result<Self, String> {
        if !finite(&arg) {
            return Err("state bag values can't hold infinite numbers or NaN".into());
        }
        if holds_function(&arg) {
            return Err("state bag values can't hold functions".into());
        }
        sort_maps(&mut arg);
        let bytes = pack(&[arg]);
        if bytes.len() > MAX_STATE_PACKED {
            return Err(format!("the value takes {} bytes; a state bag value may take {MAX_STATE_PACKED}", bytes.len()));
        }
        Ok(Value::Packed(bytes))
    }

    /// The whole value as bytes, for storing it ([`Value::from_bytes`]). On the wire a large one goes in pieces instead.
    pub fn to_bytes(&self) -> Vec<u8> {
        if let Value::Packed(b) = self {
            return [&[7], b.as_slice()].concat();
        }
        let mut w = Writer::default();
        encode_value(&mut w, &Some(self.clone()));
        w.buf
    }

    /// What [`Value::to_bytes`] made, or `None` if that isn't a valid value.
    pub fn from_bytes(b: &[u8]) -> Option<Self> {
        let v = match b.split_first()? {
            (7, packed) => Value::Packed(packed.to_vec()),
            _ => {
                let mut r = Reader::new(b);
                let v = decode_value(&mut r).ok()??;
                Some(v).filter(|_| r.remaining() == 0)?
            }
        };
        v.is_valid().then_some(v)
    }

    /// The value in [`Value::Packed`] bytes, or `None` if they aren't one.
    pub fn unpack(bytes: &[u8]) -> Option<Arg> {
        if bytes.len() > MAX_STATE_PACKED {
            return None;
        }
        let mut args = unpack(bytes).ok()?;
        (args.len() == 1).then(|| args.remove(0)).filter(finite)
    }

    /// Bytes the value takes on the wire (type tag included).
    pub fn wire_len(&self) -> usize {
        1 + match self {
            Value::Bool(_) => 1,
            Value::Int(_) | Value::Float(_) => 8,
            Value::Str(s) => 2 + s.len(),
            Value::Bytes(b) => 2 + b.len(),
            Value::Vec3(_) => 12,
            Value::Packed(b) => 2 + b.len(),
        }
    }

    /// Within the protocol's limits: finite numbers, strings and bytes up to [`MAX_STATE_VALUE`].
    pub fn is_valid(&self) -> bool {
        match self {
            Value::Float(f) => f.is_finite(),
            Value::Vec3(v) => v.iter().all(|c| c.is_finite()),
            Value::Str(s) => s.len() <= MAX_STATE_VALUE,
            Value::Bytes(b) => b.len() <= MAX_STATE_VALUE,
            Value::Packed(b) => Value::unpack(b).is_some(),
            Value::Bool(_) | Value::Int(_) => true,
        }
    }
}

/// Optional value on the wire: tag 0 = none (the key is removed), then 1 bool, 2 int, 3 float, 4 string,
/// 5 bytes, 6 vec3, 7 packed (its last [`STATE_CHUNK`] bytes at most; the connection checks the whole value).
pub(crate) fn encode_value(w: &mut Writer, v: &Option<Value>) {
    match v {
        None => w.u8(0),
        Some(Value::Bool(b)) => {
            w.u8(1);
            w.u8(*b as u8);
        }
        Some(Value::Int(i)) => {
            w.u8(2);
            w.u64(*i as u64);
        }
        Some(Value::Float(f)) => {
            w.u8(3);
            w.f64(*f);
        }
        Some(Value::Str(s)) => {
            w.u8(4);
            // Cut at a char boundary like every other string on the wire.
            let mut end = s.len().min(MAX_STATE_VALUE);
            while !s.is_char_boundary(end) {
                end -= 1;
            }
            w.u16(end as u16);
            w.bytes(&s.as_bytes()[..end]);
        }
        Some(Value::Bytes(b)) => {
            w.u8(5);
            let n = b.len().min(MAX_STATE_VALUE);
            w.u16(n as u16);
            w.bytes(&b[..n]);
        }
        Some(Value::Vec3(v)) => {
            w.u8(6);
            w.f32s(v);
        }
        Some(Value::Packed(b)) => {
            w.u8(7);
            let n = b.len().min(STATE_CHUNK);
            w.u16(n as u16);
            w.bytes(&b[..n]);
        }
    }
}

pub(crate) fn decode_value(r: &mut Reader) -> Result<Option<Value>> {
    let v = match r.u8()? {
        0 => return Ok(None),
        1 => match r.u8()? {
            0 => Value::Bool(false),
            1 => Value::Bool(true),
            _ => return Err(Error::BadValue("state bool")),
        },
        2 => Value::Int(r.u64()? as i64),
        3 => Value::Float(r.f64()?),
        4 => {
            let n = r.u16()? as usize;
            if n > MAX_STATE_VALUE {
                return Err(Error::BadValue("state value too long"));
            }
            Value::Str(String::from_utf8(r.take(n)?.to_vec()).map_err(|_| Error::BadValue("utf-8"))?)
        }
        5 => {
            let n = r.u16()? as usize;
            if n > MAX_STATE_VALUE {
                return Err(Error::BadValue("state value too long"));
            }
            Value::Bytes(r.take(n)?.to_vec())
        }
        6 => Value::Vec3(r.f32s()?),
        7 => return Ok(Some(Value::Packed(decode_piece(r)?))),
        _ => return Err(Error::BadValue("state value type")),
    };
    if !v.is_valid() {
        return Err(Error::BadValue("state value not finite"));
    }
    Ok(Some(v))
}

pub(crate) fn decode_piece(r: &mut Reader) -> Result<Vec<u8>> {
    let n = r.u16()? as usize;
    if n == 0 || n > STATE_CHUNK {
        return Err(Error::BadValue("state value piece size"));
    }
    Ok(r.take(n)?.to_vec())
}

/// A key a bag may hold: 1..=[`MAX_STATE_KEY`] bytes, no control characters.
pub fn valid_key(key: &str) -> bool {
    !key.is_empty() && key.len() <= MAX_STATE_KEY && !key.chars().any(char::is_control)
}

pub(crate) fn decode_key(r: &mut Reader) -> Result<String> {
    let k = r.str(MAX_STATE_KEY)?;
    if !valid_key(&k) {
        return Err(Error::BadValue("state key"));
    }
    Ok(k)
}

/// Why the server refused a client's `StateWrite` (`Event::StateRefused::why`).
pub mod state_refuse {
    /// Clients may not write this bag (the global bag, another player's bag, or any bag in strict mode).
    pub const READ_ONLY: u8 = 1;
    /// An entity bag, and the sender doesn't own the entity (or the entity is gone).
    pub const NOT_OWNER: u8 = 2;
    /// No such bag in the sender's world (a player who left, an entity id that is stale).
    pub const UNKNOWN_BAG: u8 = 3;
    /// The bag or the world holds as much state as it may.
    pub const FULL: u8 = 4;
    /// The sender writes faster than its rate limit.
    pub const RATE: u8 = 5;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round(v: Option<Value>) -> Option<Value> {
        let mut w = Writer::default();
        encode_value(&mut w, &v);
        let mut r = Reader::new(&w.buf);
        let out = decode_value(&mut r).unwrap();
        assert_eq!(r.remaining(), 0);
        out
    }

    #[test]
    fn values_round_trip() {
        for v in [
            None,
            Some(Value::Bool(true)),
            Some(Value::Int(-7)),
            Some(Value::Int(i64::MAX)),
            Some(Value::Float(2.5)),
            Some(Value::Str("héllo".into())),
            Some(Value::Bytes(vec![0, 1, 255])),
            Some(Value::Vec3([1.0, -2.0, 3.5])),
        ] {
            assert_eq!(round(v.clone()), v);
            if let Some(v) = &v {
                let mut w = Writer::default();
                encode_value(&mut w, &Some(v.clone()));
                assert_eq!(w.buf.len(), v.wire_len());
            }
        }
    }

    #[test]
    fn equal_tables_pack_alike_and_bad_ones_are_refused() {
        let s = |t: &str| Arg::Str(t.as_bytes().to_vec());
        let a = Arg::Map(vec![(s("cash"), Arg::Int(5)), (s("at"), Arg::Array(vec![Arg::Bool(true), Arg::Map(vec![(Arg::Int(2), s("b")), (Arg::Int(9), s("a"))])]))]);
        let b = Arg::Map(vec![(s("at"), Arg::Array(vec![Arg::Bool(true), Arg::Map(vec![(Arg::Int(9), s("a")), (Arg::Int(2), s("b"))])])), (s("cash"), Arg::Int(5))]);
        let sorted = Arg::Map(vec![(s("at"), Arg::Array(vec![Arg::Bool(true), Arg::Map(vec![(Arg::Int(2), s("b")), (Arg::Int(9), s("a"))])])), (s("cash"), Arg::Int(5))]);
        let (pa, pb) = (Value::packed(a).unwrap(), Value::packed(b).unwrap());
        assert_eq!(pa, pb);
        assert!(pa.is_valid());
        assert_eq!(round(Some(pa.clone())), Some(pa.clone()));
        let Value::Packed(bytes) = &pa else { panic!() };
        assert_eq!(Value::unpack(bytes).unwrap(), sorted);
        for bad in [Arg::Array(vec![Arg::Float(f64::NAN)]), Arg::Array(vec![Arg::Func(1)]), s(&"x".repeat(MAX_STATE_PACKED)), Arg::Vec(crate::netevent::Vector::V2([1.0, f64::INFINITY]))] {
            assert!(Value::packed(bad).is_err());
        }
        assert!(!Value::Packed(pack(&[Arg::Int(1), Arg::Int(2)])).is_valid(), "two values");
        assert!(!Value::Packed(pack(&[Arg::Float(f64::INFINITY)])).is_valid());
        assert!(!Value::Packed(vec![0x91]).is_valid());
        assert!(decode_value(&mut Reader::new(&[7, 0, 0])).is_err(), "an empty piece");
    }

    #[test]
    fn bad_values_and_keys_are_refused() {
        for buf in [vec![3u8, 0, 0, 0, 0, 0, 0, 0xF8, 0x7F], vec![1, 2], vec![9], vec![4, 0x01, 0x02]] {
            assert!(decode_value(&mut Reader::new(&buf)).is_err(), "{buf:?}");
        }
        assert!(!valid_key(""));
        assert!(!valid_key("a\nb"));
        assert!(!valid_key(&"k".repeat(MAX_STATE_KEY + 1)));
        assert!(valid_key("job:grade"));
        // Over-long strings are cut on encode, never sent past the limit.
        assert_eq!(round(Some(Value::Str("é".repeat(MAX_STATE_VALUE)))), Some(Value::Str("é".repeat(MAX_STATE_VALUE / 2))));
    }

    #[test]
    fn bag_ids_round_trip_and_name_like_fivem() {
        for b in [BagId::Global, BagId::Player(3), BagId::Entity(NetId { index: 9, gen: 4 })] {
            let mut w = Writer::default();
            b.encode(&mut w);
            assert_eq!(BagId::decode(&mut Reader::new(&w.buf)).unwrap(), b);
        }
        assert_eq!(BagId::Entity(NetId { index: 9, gen: 4 }).to_string(), "entity:9");
        assert_eq!(BagId::Player(3).to_string(), "player:3");
        assert!(BagId::decode(&mut Reader::new(&[1, 0])).is_err());
        assert!(BagId::decode(&mut Reader::new(&[2, 0, 0, 1, 0])).is_err());
    }
}
