//! The pipe protocol between the host and a resource's .NET process. Both ends are SixM's own code
//! (`dotnet/SixM.Core/Host/Wire.cs` is the other side); it never leaves the machine and is not part
//! of the network protocol.
//!
//! A frame is a little-endian `u32` body length and the body: one kind byte, then its fields.
//! Integers are little-endian. `text` is a `u32` byte length and UTF-8 bytes, `blob` the same with
//! any bytes. A value is a tag byte: 0 nil, 1 false, 2 true, 3 `i64`, 4 `f64`, 5 string (`blob`),
//! 6 table (`u32` pair count, then key and value of each pair). A value list is a `u32` count and
//! the values.

use std::io::{self, Read, Write};

use sixm_lua_core::{ScriptValue, MAX_DEPTH, MAX_ENTRIES};

/// Version both ends check in [`Msg::Init`]; bump it on any change to the frames below.
pub const VERSION: u32 = 3;
/// Largest frame either end accepts (assemblies are at most 16 MiB).
pub const MAX_FRAME: usize = 32 * 1024 * 1024;

/// Host to process.
pub mod to {
    pub const INIT: u8 = 1;
    pub const LOAD: u8 = 2;
    pub const CALL: u8 = 3;
    pub const TICK: u8 = 4;
    pub const REPLY: u8 = 5;
    pub const CONNECTING: u8 = 6;
    pub const STOP: u8 = 7;
    /// 1: start freeing garbage in the background. The answer, also to 0: whether that has finished.
    pub const COLLECT: u8 = 8;
}

/// Process to host.
pub mod from {
    pub const DONE: u8 = 20;
    pub const FAIL: u8 = 21;
    pub const REQUEST: u8 = 22;
    pub const LOG: u8 = 23;
}

/// What a script asks the host for ([`from::REQUEST`]).
pub mod op {
    pub const ON: u8 = 1;
    pub const OFF: u8 = 2;
    pub const REGISTER_NET: u8 = 3;
    pub const EMIT: u8 = 4;
    pub const EXPORT: u8 = 5;
    pub const CALL_EXPORT: u8 = 6;
    pub const REGISTER_COMMAND: u8 = 7;
    pub const STATE_GET: u8 = 8;
    pub const STATE_SET: u8 = 9;
    pub const ADD_STATE_HANDLER: u8 = 10;
    pub const NATIVES: u8 = 11;
    pub const NATIVE: u8 = 12;
    pub const ON_CONNECTING: u8 = 13;
    pub const CONNECTING_ACTION: u8 = 14;
    pub const LOAD_FILE: u8 = 15;
    pub const ADD_CONVAR_HANDLER: u8 = 16;
}

/// Writes frame bodies.
#[derive(Default)]
pub struct Out(pub Vec<u8>);

impl Out {
    pub fn new(kind: u8) -> Self {
        Out(vec![kind])
    }
    pub fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    pub fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    pub fn u64(&mut self, v: u64) -> &mut Self {
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }
    pub fn blob(&mut self, b: &[u8]) -> &mut Self {
        self.u32(u32::try_from(b.len()).unwrap_or(u32::MAX));
        self.0.extend_from_slice(b);
        self
    }
    pub fn text(&mut self, s: &str) -> &mut Self {
        self.blob(s.as_bytes())
    }
    pub fn value(&mut self, v: &ScriptValue) -> &mut Self {
        match v {
            ScriptValue::Nil => self.u8(0),
            ScriptValue::Bool(false) => self.u8(1),
            ScriptValue::Bool(true) => self.u8(2),
            ScriptValue::Int(i) => {
                self.u8(3);
                self.0.extend_from_slice(&i.to_le_bytes());
                self
            }
            ScriptValue::Num(n) => {
                self.u8(4);
                self.0.extend_from_slice(&n.to_le_bytes());
                self
            }
            ScriptValue::Str(s) => self.u8(5).blob(s),
            ScriptValue::Table(items) => {
                self.u8(6).u32(items.len() as u32);
                for (k, v) in items {
                    self.value(k).value(v);
                }
                self
            }
        }
    }
    pub fn values(&mut self, vs: &[ScriptValue]) -> &mut Self {
        self.u32(vs.len() as u32);
        for v in vs {
            self.value(v);
        }
        self
    }
    /// Writes the frame (length, then body) to `w`.
    pub fn send(&self, w: &mut impl Write) -> io::Result<()> {
        let mut frame = Vec::with_capacity(self.0.len() + 4);
        frame.extend_from_slice(&(self.0.len() as u32).to_le_bytes());
        frame.extend_from_slice(&self.0);
        w.write_all(&frame)?;
        w.flush()
    }
}

/// Reads one frame body; `Ok(None)` at a clean end of stream.
pub fn read_frame(r: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    let mut len = [0u8; 4];
    match r.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_le_bytes(len) as usize;
    if len == 0 || len > MAX_FRAME {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("a frame of {len} bytes")));
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body)?;
    Ok(Some(body))
}

/// Reads frame bodies. Every read checks bounds; a malformed frame is an error, never a panic.
pub struct In<'a> {
    b: &'a [u8],
    at: usize,
    entries: usize,
}

impl<'a> In<'a> {
    pub fn new(b: &'a [u8]) -> Self {
        In { b, at: 0, entries: MAX_ENTRIES }
    }
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(n).filter(|e| *e <= self.b.len()).ok_or("a frame ended early")?;
        let s = &self.b[self.at..end];
        self.at = end;
        Ok(s)
    }
    pub fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    pub fn u32(&mut self) -> Result<u32, String> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().expect("4 bytes")))
    }
    pub fn u64(&mut self) -> Result<u64, String> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().expect("8 bytes")))
    }
    pub fn i64(&mut self) -> Result<i64, String> {
        Ok(i64::from_le_bytes(self.take(8)?.try_into().expect("8 bytes")))
    }
    pub fn blob(&mut self) -> Result<Vec<u8>, String> {
        let n = self.u32()? as usize;
        Ok(self.take(n)?.to_vec())
    }
    pub fn text(&mut self) -> Result<String, String> {
        String::from_utf8(self.blob()?).map_err(|_| "a text field isn't UTF-8".to_string())
    }
    pub fn value(&mut self) -> Result<ScriptValue, String> {
        self.value_at(0)
    }
    fn value_at(&mut self, depth: usize) -> Result<ScriptValue, String> {
        Ok(match self.u8()? {
            0 => ScriptValue::Nil,
            1 => ScriptValue::Bool(false),
            2 => ScriptValue::Bool(true),
            3 => ScriptValue::Int(self.i64()?),
            4 => ScriptValue::Num(f64::from_le_bytes(self.take(8)?.try_into().expect("8 bytes"))),
            5 => ScriptValue::Str(self.blob()?),
            6 => {
                if depth >= MAX_DEPTH {
                    return Err(format!("values nest deeper than {MAX_DEPTH} levels"));
                }
                let n = self.u32()? as usize;
                if n > self.entries {
                    return Err(format!("values hold more than {MAX_ENTRIES} entries in all"));
                }
                self.entries -= n;
                // Each pair takes at least two bytes, so a bogus count can't reserve much.
                let mut items = Vec::with_capacity(n.min(self.b.len().saturating_sub(self.at) / 2));
                for _ in 0..n {
                    let k = self.value_at(depth + 1)?;
                    let v = self.value_at(depth + 1)?;
                    if k == ScriptValue::Nil {
                        return Err("a table key is nil".into());
                    }
                    if v != ScriptValue::Nil {
                        items.push((k, v));
                    }
                }
                ScriptValue::Table(items)
            }
            t => return Err(format!("unknown value tag {t}")),
        })
    }
    pub fn values(&mut self) -> Result<Vec<ScriptValue>, String> {
        let n = self.u32()? as usize;
        if n > self.entries {
            return Err(format!("more than {MAX_ENTRIES} values"));
        }
        let mut out = Vec::with_capacity(n.min(self.b.len().saturating_sub(self.at)));
        for _ in 0..n {
            out.push(self.value()?);
        }
        Ok(out)
    }
    pub fn done(&self) -> Result<(), String> {
        if self.at == self.b.len() { Ok(()) } else { Err("a frame has bytes left over".into()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_round_trip() {
        let v = ScriptValue::Table(vec![
            (ScriptValue::Int(1), ScriptValue::str("a")),
            (ScriptValue::str("k"), ScriptValue::Num(1.5)),
            (ScriptValue::str("t"), ScriptValue::Table(vec![(ScriptValue::Bool(true), ScriptValue::Int(-7))])),
        ]);
        let mut o = Out::new(9);
        o.value(&v).values(&[ScriptValue::Nil, ScriptValue::Bool(false)]).text("hé");
        let mut i = In::new(&o.0[1..]);
        assert_eq!(i.value().unwrap(), v);
        assert_eq!(i.values().unwrap(), vec![ScriptValue::Nil, ScriptValue::Bool(false)]);
        assert_eq!(i.text().unwrap(), "hé");
        i.done().unwrap();
    }

    #[test]
    fn malformed_frames_are_errors() {
        // Deep nesting, huge counts, truncation and unknown tags.
        let mut deep = Vec::new();
        for _ in 0..100 {
            deep.extend_from_slice(&[6, 1, 0, 0, 0, 3, 1, 0, 0, 0, 0, 0, 0, 0]);
        }
        assert!(In::new(&deep).value().unwrap_err().contains("nest"));
        assert!(In::new(&[6, 255, 255, 255, 255]).value().is_err());
        assert!(In::new(&[5, 10, 0, 0, 0, 1]).value().is_err());
        assert!(In::new(&[42]).value().is_err());
        assert!(In::new(&[6, 1, 0, 0, 0, 0, 2]).value().unwrap_err().contains("nil"));
        let mut r: &[u8] = &[0, 0, 0, 0];
        assert!(read_frame(&mut r).is_err());
        let mut r: &[u8] = &[];
        assert!(read_frame(&mut r).unwrap().is_none());
    }
}
