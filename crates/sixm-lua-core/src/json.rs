//! Resource-local JSON for Lua (the `json` global). ScriptValue copies across runtimes and
//! cannot preserve JSON null or empty arrays, so convert inside this state.
//!
//! SixM v0.5: moved here from the server crate so client scripts get `json` too, and the browser UI
//! (`SendNUIMessage`, NUI callbacks) uses [`encode_with`] and [`decode_with`] with its own larger limits.
use crate::mlua::{Error, Lua, Result, Table, Value};
use crate::MAX_DEPTH;
use serde_json::Value as Json;
use std::collections::BTreeMap;

const BYTES: usize = 4 * 1024 * 1024;
const ENTRIES: usize = 262_144;
/// About what one entry takes while a value is being converted, outside the resource's Lua memory.
const ENTRY_COST: usize = 64;
/// Past this index an array with more holes than values is written as an object.
const SPARSE_FROM: i64 = 10;
/// Where the weak table of decoded empty arrays lives, so other JSON users in the state share it.
const ARRAYS_KEY: &str = "sixm.json.arrays";

/// Size limits of one conversion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct JsonLimits {
    pub bytes: usize,
    pub entries: usize,
}

/// The limits of the `json` global.
pub const SCRIPT_LIMITS: JsonLimits = JsonLimits { bytes: BYTES, entries: ENTRIES };

fn arrays(lua: &Lua) -> Result<Table> {
    if let Ok(t) = lua.named_registry_value::<Table>(ARRAYS_KEY) {
        return Ok(t);
    }
    // Private weak keys preserve empty array shape without retaining script tables.
    let arrays = lua.create_table()?;
    let mt = lua.create_table()?;
    mt.raw_set("__mode", "k")?;
    arrays.set_metatable(Some(mt))?;
    lua.set_named_registry_value(ARRAYS_KEY, arrays.clone())?;
    Ok(arrays)
}

/// Encodes a Lua value as JSON text within `limits`.
pub fn encode_with(lua: &Lua, value: Value, limits: JsonLimits) -> Result<Vec<u8>> {
    let arrays = arrays(lua)?;
    let json = encode(value, &arrays, &mut Budget::new(lua, limits), &mut Vec::new())?;
    write(&json, limits.bytes.min(memory_left(lua)), false)
}

/// Text of at most `most` bytes: escaping can make even a short string long.
struct Bounded {
    out: Vec<u8>,
    most: usize,
}

impl std::io::Write for Bounded {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        if b.len() > self.most - self.out.len() {
            return Err(std::io::ErrorKind::StorageFull.into());
        }
        self.out.extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn write(json: &Json, most: usize, indent: bool) -> Result<Vec<u8>> {
    let mut w = Bounded { out: Vec::new(), most };
    let done = if indent { serde_json::to_writer_pretty(&mut w, json) } else { serde_json::to_writer(&mut w, json) };
    done.map_err(|_| Error::runtime("JSON output too long"))?;
    Ok(w.out)
}

/// The resource's memory limit, for values built outside its Lua state.
pub(crate) struct MemoryLimit(pub(crate) std::rc::Rc<std::cell::Cell<usize>>);

/// Bytes the resource's Lua may still take.
pub(crate) fn memory_left(lua: &Lua) -> usize {
    lua.app_data_ref::<MemoryLimit>().map_or(usize::MAX, |m| m.0.get().saturating_sub(lua.used_memory()))
}

/// Decodes JSON text into a Lua value within `limits`.
pub fn decode_with(lua: &Lua, bytes: &[u8], limits: JsonLimits) -> Result<Value> {
    if bytes.len() > limits.bytes {
        return Err(Error::runtime("JSON input too long"));
    }
    let entries = check_tokens(bytes, limits)?;
    if entries * ENTRY_COST + bytes.len() > memory_left(lua) {
        return Err(Error::MemoryError("not enough memory".into()));
    }
    let value = serde_json::from_slice(bytes).map_err(|_| Error::runtime("invalid JSON"))?;
    decode(lua, &arrays(lua)?, value, &mut Budget::new(lua, limits))
}

/// Installs the `json` global (`json.encode`, `json.decode`, `json.null`).
pub fn install(lua: &Lua) -> Result<()> {
    let api = lua.create_table()?;
    api.raw_set("null", Value::NULL)?;
    api.raw_set(
        "decode",
        lua.create_function(|lua, input: Value| {
            let Value::String(s) = input else {
                return Err(Error::runtime("expected JSON text"));
            };
            decode_with(lua, &s.as_bytes(), SCRIPT_LIMITS)
        })?,
    )?;
    api.raw_set(
        "encode",
        // `json.encode(value, { indent = true })` spreads the text over lines, as in FiveM.
        lua.create_function(|lua, (value, options): (Value, Option<Value>)| {
            let indent = match options {
                Some(Value::Table(t)) => t.raw_get::<bool>("indent")?,
                _ => false,
            };
            let json = encode(value, &arrays(lua)?, &mut Budget::new(lua, SCRIPT_LIMITS), &mut Vec::new())?;
            lua.create_string(write(&json, SCRIPT_LIMITS.bytes.min(memory_left(lua)), indent)?)
        })?,
    )?;
    lua.globals().raw_set("json", api)
}

// Bound work before constructing a DOM. serde_json checks grammar and escapes,
// but would silently convert oversized integer literals to approximated floats.
/// How many entries there are at most.
fn check_tokens(bytes: &[u8], limits: JsonLimits) -> Result<usize> {
    let (mut i, mut depth, mut entries) = (0, 0usize, 0);
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
            }
            b'[' | b'{' => {
                // Each nonempty container starts one entry. Commas start the rest,
                // including duplicate names that the parser will collapse.
                if !matches!(
                    bytes[i + 1..].iter().find(|c| !c.is_ascii_whitespace()),
                    Some(b']' | b'}')
                ) {
                    entries += 1;
                }
                depth += 1;
                if depth > MAX_DEPTH {
                    return Err(Error::runtime("JSON nesting too deep"));
                }
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            b',' => entries += 1,
            b'-' | b'0'..=b'9' => {
                let start = i;
                while i < bytes.len()
                    && matches!(bytes[i], b'0'..=b'9' | b'-' | b'+' | b'.' | b'e' | b'E')
                {
                    i += 1;
                }
                let token = &bytes[start..i];
                if !token.iter().any(|c| matches!(c, b'.' | b'e' | b'E'))
                    && std::str::from_utf8(token)
                        .ok()
                        .and_then(|s| s.parse::<i64>().ok())
                        .is_none()
                {
                    return Err(Error::runtime("expected signed 64-bit JSON integer"));
                }
                continue;
            }
            _ => {}
        }
        if entries > limits.entries {
            return Err(Error::runtime("too many JSON entries"));
        }
        i += 1;
    }
    Ok(entries)
}

struct Budget {
    entries: usize,
    bytes: usize,
    /// What the resource's memory limit still allows.
    room: usize,
    limits: JsonLimits,
}

impl Budget {
    fn new(lua: &Lua, limits: JsonLimits) -> Self {
        Self { entries: 0, bytes: 0, room: memory_left(lua), limits }
    }
    fn take(&mut self, bytes: usize) -> Result<()> {
        self.room = self.room.checked_sub(bytes).ok_or_else(|| Error::MemoryError("not enough memory".into()))?;
        Ok(())
    }
    fn charge(&mut self, count: usize) -> Result<()> {
        if count > self.limits.entries - self.entries {
            return Err(Error::runtime("too many JSON entries"));
        }
        self.entries += count;
        self.take(count.saturating_mul(ENTRY_COST))
    }
    fn string(&mut self, s: crate::mlua::LuaString) -> Result<String> {
        let len = s.as_bytes().len();
        if len > self.limits.bytes - self.bytes {
            return Err(Error::runtime("JSON output too long"));
        }
        self.bytes += len;
        self.take(len)?;
        Ok(s.to_str()?.to_string())
    }
}

fn decode(lua: &Lua, arrays: &Table, v: Json, budget: &mut Budget) -> Result<Value> {
    Ok(match v {
        Json::Null => Value::NULL,
        Json::Bool(b) => Value::Boolean(b),
        Json::String(s) => Value::String(lua.create_string(s)?),
        Json::Number(n) => match n.as_i64() {
            Some(i) => Value::Integer(i),
            None => Value::Number(n.as_f64().ok_or_else(|| Error::runtime("invalid number"))?),
        },
        Json::Array(items) => {
            budget.charge(items.len())?;
            let t = lua.create_table_with_capacity(items.len(), 0)?;
            arrays.raw_set(t.clone(), true)?;
            for (i, v) in items.into_iter().enumerate() {
                t.raw_set(i + 1, decode(lua, arrays, v, budget)?)?;
            }
            Value::Table(t)
        }
        Json::Object(items) => {
            budget.charge(items.len())?;
            let t = lua.create_table_with_capacity(0, items.len())?;
            for (k, v) in items {
                t.raw_set(k, decode(lua, arrays, v, budget)?)?;
            }
            Value::Table(t)
        }
    })
}

fn encode(v: Value, arrays: &Table, b: &mut Budget, stack: &mut Vec<Table>) -> Result<Json> {
    Ok(match v {
        Value::Nil => Json::Null,
        v if v.is_null() => Json::Null,
        Value::Boolean(v) => v.into(),
        Value::Integer(v) => v.into(),
        Value::Number(v) if v.is_finite() => v.into(),
        Value::String(s) => Json::String(b.string(s)?),
        Value::Table(t) => {
            if stack.len() >= MAX_DEPTH || stack.contains(&t) {
                return Err(Error::runtime("cyclic or deeply nested JSON table"));
            }
            stack.push(t.clone());
            let mut object = serde_json::Map::new();
            let mut array = BTreeMap::new();
            // Raw iteration never calls __pairs, __index, __len or __tostring.
            for pair in t.pairs::<Value, Value>() {
                b.charge(1)?;
                let (k, v) = pair?;
                match k {
                    Value::Integer(i) if i >= 1 => {
                        array.insert(i, encode(v, arrays, b, stack)?);
                    }
                    Value::Integer(i) => {
                        object.insert(i.to_string(), encode(v, arrays, b, stack)?);
                    }
                    Value::Number(n) if n.is_finite() => {
                        object.insert(n.to_string(), encode(v, arrays, b, stack)?);
                    }
                    Value::String(s) => {
                        object.insert(b.string(s)?, encode(v, arrays, b, stack)?);
                    }
                    _ => return Err(Error::runtime("expected string or number keys")),
                }
            }
            stack.pop();
            if array.is_empty() && (!object.is_empty() || !arrays.raw_get::<bool>(t)?) {
                Json::Object(object)
            } else {
                // A few holes become null. A list with other keys too, or mostly holes, is an object with its numbers
                // as text: `{[250] = x}` isn't worth 249 nulls.
                let last = array.last_key_value().map_or(0, |(i, _)| *i);
                if !object.is_empty() || (last > SPARSE_FROM && last / 2 > array.len() as i64) {
                    for (i, v) in array {
                        object.entry(i.to_string()).or_insert(v);
                    }
                    return Ok(Json::Object(object));
                }
                b.charge(last as usize - array.len())?;
                let mut out = vec![Json::Null; last as usize];
                for (i, v) in array {
                    out[i as usize - 1] = v;
                }
                Json::Array(out)
            }
        }
        _ => return Err(Error::runtime("unsupported JSON value")),
    })
}
