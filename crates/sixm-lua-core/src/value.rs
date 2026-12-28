//! Values that cross between resources, and between scripts and the host.
//!
//! Every resource has its own Lua state, so a value passed to another resource (an event
//! argument, an export's arguments and results) is copied: nil, booleans, numbers, strings, vectors and
//! tables of those. Functions become function references (refs.rs) where the receiver is on this side;
//! coroutines and userdata cannot cross.

use mlua::{Lua, Table, Value};
use revived_proto::netevent::{Arg, Vector};
use revived_proto::{Value as StateValue, MAX_STATE_VALUE};

use crate::refs::FuncRef;

/// Deepest table nesting that is copied.
pub const MAX_DEPTH: usize = 32;
/// Most table entries one copied value may hold, nested tables included.
pub const MAX_ENTRIES: usize = 65_536;

/// A copied script value.
#[derive(Debug, Clone, PartialEq)]
pub enum ScriptValue {
    Nil,
    Bool(bool),
    Int(i64),
    Num(f64),
    /// Lua strings are bytes; most are UTF-8.
    Str(Vec<u8>),
    /// Key/value pairs. Keys are never nil.
    Table(Vec<(ScriptValue, ScriptValue)>),
    /// A vector2, vector3, vector4 or quat.
    Vec(Vector),
    /// Another resource's function (or this one's, on its way back).
    Func(FuncRef),
}

/// What a vector's metatable has under this key says what it is: [`Vector::kind`] (prelude.lua).
const VECTOR_KEY: &str = "__sixm_vec";
/// The Lua registry's name for the vector metatables, by [`Vector::kind`].
pub(crate) const VECTOR_METAS: &str = "sixm.vector_metas";
/// The names of [`Vector::parts`].
pub const COMPONENTS: [&str; 4] = ["x", "y", "z", "w"];

/// The vector `t` is, if it is one.
fn vector_from_lua(t: &Table) -> Option<Vector> {
    let kind: u8 = match t.metatable()?.raw_get(VECTOR_KEY) {
        Ok(Value::Integer(k)) => k.try_into().ok()?,
        _ => return None,
    };
    let n = usize::from(kind.min(4));
    let mut parts = [0f64; 4];
    for (name, c) in COMPONENTS.iter().zip(&mut parts[..n]) {
        *c = match t.raw_get(*name).ok()? {
            Value::Number(v) => v,
            Value::Integer(v) => v as f64,
            _ => return None,
        };
    }
    Vector::new(kind, &parts[..n])
}

fn vector_to_lua(v: &Vector, lua: &Lua) -> mlua::Result<Value> {
    let t = lua.create_table_with_capacity(0, v.parts().len())?;
    for (name, c) in COMPONENTS.iter().zip(v.parts()) {
        t.raw_set(*name, *c)?;
    }
    if let Ok(metas) = lua.named_registry_value::<Table>(VECTOR_METAS) {
        t.set_metatable(Some(metas.raw_get::<Table>(v.kind())?))?;
    }
    Ok(Value::Table(t))
}

impl ScriptValue {
    pub fn str(s: &str) -> Self {
        ScriptValue::Str(s.as_bytes().to_vec())
    }

    /// The string, if this is valid UTF-8 text.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            ScriptValue::Str(b) => std::str::from_utf8(b).ok(),
            _ => None,
        }
    }

    /// Copies a value out of a Lua state.
    pub fn from_lua(v: &Value) -> Result<Self, String> {
        Self::from_lua_with(v, &mut |f| Err(format!(
            "a {} can't be passed to another resource (only nil, booleans, numbers, strings and tables can)",
            Value::Function(f.clone()).type_name()
        )))
    }

    /// Copies a value out of a Lua state, turning each function in it into what `func` makes of it
    /// (SixM: function references for exports).
    pub fn from_lua_with(v: &Value, func: &mut dyn FnMut(&mlua::Function) -> Result<Self, String>) -> Result<Self, String> {
        copy_out(v, 0, &mut CopyBudget::new(usize::MAX), func)
    }

    /// Copies plain data out of a Lua state, taking its entries and bytes from `budget` (shared by several
    /// values, so a string referred to many times can't be copied without end).
    /// Functions become what `func` makes of them.
    pub(crate) fn from_lua_within(v: &Value, budget: &mut CopyBudget, func: &mut dyn FnMut(&mlua::Function) -> Result<Self, String>) -> Result<Self, String> {
        budget.entry()?;
        copy_out(v, 0, budget, func)
    }

    /// Makes the value in a Lua state, with `func` making its function references.
    pub fn to_lua_with(&self, lua: &Lua, func: &dyn Fn(&FuncRef) -> mlua::Result<Value>) -> mlua::Result<Value> {
        Ok(match self {
            ScriptValue::Nil => Value::Nil,
            ScriptValue::Bool(b) => Value::Boolean(*b),
            ScriptValue::Int(i) => Value::Integer(*i),
            ScriptValue::Num(n) => Value::Number(*n),
            ScriptValue::Str(s) => Value::String(lua.create_string(s)?),
            ScriptValue::Table(items) => {
                let t = lua.create_table_with_capacity(0, items.len())?;
                for (k, v) in items {
                    t.raw_set(k.to_lua_with(lua, func)?, v.to_lua_with(lua, func)?)?;
                }
                Value::Table(t)
            }
            ScriptValue::Vec(v) => vector_to_lua(v, lua)?,
            ScriptValue::Func(f) => func(f)?,
        })
    }

    /// Makes the value in a Lua state. Function references can't go everywhere: here they are an error.
    pub fn to_lua(&self, lua: &Lua) -> mlua::Result<Value> {
        self.to_lua_with(lua, &|_| Err(mlua::Error::runtime("a function can't be passed here")))
    }

    /// The value as a state bag holds it, or why one can't.
    pub fn to_state(&self) -> Result<StateValue, String> {
        fn no_functions(v: &ScriptValue) -> bool {
            match v {
                ScriptValue::Func(_) => false,
                ScriptValue::Table(items) => items.iter().all(|(k, v)| no_functions(k) && no_functions(v)),
                _ => true,
            }
        }
        Ok(match self {
            ScriptValue::Nil => return Err("nil removes the key".into()),
            ScriptValue::Bool(b) => StateValue::Bool(*b),
            ScriptValue::Int(i) => StateValue::Int(*i),
            ScriptValue::Num(n) if n.is_finite() => StateValue::Float(*n),
            ScriptValue::Str(b) if b.len() <= MAX_STATE_VALUE => match std::str::from_utf8(b) {
                Ok(s) => StateValue::Str(s.to_string()),
                Err(_) => StateValue::Bytes(b.clone()),
            },
            v if no_functions(v) => StateValue::packed(v.to_arg())?,
            _ => return Err("state bag values can't hold functions".into()),
        })
    }

    /// A state bag's value as scripts see it.
    /// The value as JSON, for a page: lists become arrays, a vector an object with its parts, and what JSON has no form
    /// for (functions, infinities) null. Text that isn't UTF-8 is repaired.
    pub fn to_json(&self) -> serde_json::Value {
        use serde_json::Value as Json;
        match self {
            ScriptValue::Nil | ScriptValue::Func(_) => Json::Null,
            ScriptValue::Bool(b) => Json::Bool(*b),
            ScriptValue::Int(i) => (*i).into(),
            ScriptValue::Num(n) => (*n).into(),
            ScriptValue::Str(s) => String::from_utf8_lossy(s).into(),
            ScriptValue::Vec(v) => COMPONENTS.iter().zip(v.parts()).map(|(k, n)| (k.to_string(), Json::from(*n))).collect::<serde_json::Map<_, _>>().into(),
            ScriptValue::Table(items) => {
                let mut list: Vec<(i64, &ScriptValue)> = items.iter().filter_map(|(k, v)| if let ScriptValue::Int(i) = k { Some((*i, v)) } else { None }).collect();
                list.sort_by_key(|(i, _)| *i);
                if !items.is_empty() && list.len() == items.len() && list.iter().zip(1..).all(|((i, _), at)| *i == at) {
                    return Json::Array(list.into_iter().map(|(_, v)| v.to_json()).collect());
                }
                let name = |k: &ScriptValue| match k {
                    ScriptValue::Str(s) => Some(String::from_utf8_lossy(s).into_owned()),
                    ScriptValue::Int(i) => Some(i.to_string()),
                    ScriptValue::Num(n) => Some(n.to_string()),
                    _ => None,
                };
                Json::Object(items.iter().filter_map(|(k, v)| Some((name(k)?, v.to_json()))).collect())
            }
        }
    }

    /// A JSON value as scripts see it: arrays count from 1, as `json.decode` makes them. Depth is up to the parser.
    pub fn from_json(v: &serde_json::Value) -> Self {
        use serde_json::Value as Json;
        match v {
            Json::Null => ScriptValue::Nil,
            Json::Bool(b) => ScriptValue::Bool(*b),
            Json::Number(n) => n.as_i64().map(ScriptValue::Int).unwrap_or_else(|| ScriptValue::Num(n.as_f64().unwrap_or_default())),
            Json::String(s) => ScriptValue::str(s),
            Json::Array(a) => ScriptValue::Table(a.iter().zip(1..).map(|(v, i)| (ScriptValue::Int(i), Self::from_json(v))).collect()),
            Json::Object(o) => ScriptValue::Table(o.iter().map(|(k, v)| (ScriptValue::str(k), Self::from_json(v))).collect()),
        }
    }

    pub fn from_state(v: &StateValue) -> Self {
        match v {
            StateValue::Bool(b) => ScriptValue::Bool(*b),
            StateValue::Int(i) => ScriptValue::Int(*i),
            StateValue::Float(f) => ScriptValue::Num(*f),
            StateValue::Str(s) => ScriptValue::str(s),
            StateValue::Bytes(b) => ScriptValue::Str(b.clone()),
            StateValue::Vec3(p) => ScriptValue::Vec(Vector::V3(p.map(f64::from))),
            StateValue::Packed(b) => StateValue::unpack(b).map_or(ScriptValue::Nil, |a| Self::from_arg(&a)),
        }
    }
}

/// What copying may still take.
#[derive(Debug)]
pub struct CopyBudget {
    entries: usize,
    bytes: usize,
    max_bytes: usize,
    /// The tables around the value being copied.
    around: Vec<*const std::ffi::c_void>,
}

impl CopyBudget {
    /// [`MAX_ENTRIES`] entries and `max_bytes` bytes of strings.
    pub fn new(max_bytes: usize) -> Self {
        Self { entries: MAX_ENTRIES, bytes: max_bytes, max_bytes, around: Vec::new() }
    }

    fn entry(&mut self) -> Result<(), String> {
        self.entries = self.entries.checked_sub(1).ok_or_else(|| format!("tables hold more than {MAX_ENTRIES} entries in all"))?;
        Ok(())
    }

    fn string(&mut self, n: usize) -> Result<(), String> {
        self.bytes = self.bytes.checked_sub(n).ok_or_else(|| format!("strings take more than {} bytes in all", self.max_bytes))?;
        Ok(())
    }
}

fn copy_out(v: &Value, depth: usize, budget: &mut CopyBudget, func: &mut dyn FnMut(&mlua::Function) -> Result<ScriptValue, String>) -> Result<ScriptValue, String> {
    Ok(match v {
        Value::Nil => ScriptValue::Nil,
        Value::Boolean(b) => ScriptValue::Bool(*b),
        Value::Integer(i) => ScriptValue::Int(*i),
        Value::Number(n) => ScriptValue::Num(*n),
        Value::String(s) => {
            budget.string(s.as_bytes().len())?;
            ScriptValue::Str(s.as_bytes().to_vec())
        }
        Value::Table(t) => {
            if let Some(v) = vector_from_lua(t) {
                return Ok(ScriptValue::Vec(v));
            }
            if depth >= MAX_DEPTH {
                return Err(format!("tables nest deeper than {MAX_DEPTH} levels"));
            }
            budget.around.push(t.to_pointer());
            let mut items = Vec::new();
            for pair in t.pairs::<Value, Value>() {
                let (k, v) = pair.map_err(|e| e.to_string())?;
                budget.entry()?;
                // A table inside itself is left out: every class in Lua holds itself as `__index`, and FiveM's
                // scripts hand whole objects to each other.
                if [&k, &v].iter().any(|v| matches!(v, Value::Table(t) if budget.around.contains(&t.to_pointer()))) {
                    continue;
                }
                items.push((copy_out(&k, depth + 1, budget, func)?, copy_out(&v, depth + 1, budget, func)?));
            }
            budget.around.pop();
            ScriptValue::Table(items)
        }
        // What `json.decode` makes of null.
        v if v.is_null() => ScriptValue::Nil,
        Value::Function(f) => func(f)?,
        other => {
            return Err(format!(
                "a {} can't be passed to another resource (only nil, booleans, numbers, strings and tables can)",
                other.type_name()
            ))
        }
    })
}

impl ScriptValue {
    /// The value as a network event argument. A table whose keys are exactly 1..n becomes an array (in
    /// key order), any other table a map, as FiveM's MessagePack serialization of Lua tables does.
    pub fn to_arg(&self) -> Arg {
        // Whatever can't hold functions is copied without them first, so this is never one a script passed.
        self.to_arg_with(&mut |_| Arg::Nil)
    }

    /// [`Self::to_arg`], with `func` for each function reference.
    pub(crate) fn to_arg_with(&self, func: &mut dyn FnMut(&FuncRef) -> Arg) -> Arg {
        match self {
            ScriptValue::Nil => Arg::Nil,
            ScriptValue::Bool(b) => Arg::Bool(*b),
            ScriptValue::Int(i) => Arg::Int(*i),
            ScriptValue::Num(n) => Arg::Float(*n),
            ScriptValue::Str(s) => Arg::Str(s.clone()),
            ScriptValue::Table(items) => {
                let n = items.len();
                let mut slots: Vec<Option<&ScriptValue>> = vec![None; n];
                let is_array = n > 0
                    && items.iter().all(|(k, v)| match k {
                        ScriptValue::Int(i) if *i >= 1 && (*i as usize) <= n && slots[*i as usize - 1].is_none() => {
                            slots[*i as usize - 1] = Some(v);
                            true
                        }
                        _ => false,
                    });
                if is_array {
                    Arg::Array(slots.into_iter().map(|v| v.expect("every slot filled").to_arg_with(func)).collect())
                } else {
                    Arg::Map(items.iter().map(|(k, v)| (k.to_arg_with(func), v.to_arg_with(func))).collect())
                }
            }
            ScriptValue::Vec(v) => Arg::Vec(*v),
            ScriptValue::Func(f) => func(f),
        }
    }

    /// A network event argument as a script value. Arrays become tables keyed 1..n; nil elements and nil
    /// map values leave holes, as in Lua.
    pub fn from_arg(a: &Arg) -> Self {
        Self::from_arg_with(a, &mut |_| ScriptValue::Nil)
    }

    /// [`Self::from_arg`], with `func` for each function of the other side.
    pub(crate) fn from_arg_with(a: &Arg, func: &mut dyn FnMut(u64) -> ScriptValue) -> Self {
        match a {
            Arg::Nil => ScriptValue::Nil,
            Arg::Bool(b) => ScriptValue::Bool(*b),
            Arg::Int(i) => ScriptValue::Int(*i),
            Arg::Float(f) => ScriptValue::Num(*f),
            Arg::Str(s) => ScriptValue::Str(s.clone()),
            Arg::Vec(v) => ScriptValue::Vec(*v),
            Arg::Func(token) => func(*token),
            Arg::Array(v) => ScriptValue::Table(
                v.iter()
                    .enumerate()
                    .filter(|(_, x)| !matches!(x, Arg::Nil))
                    .map(|(i, x)| (ScriptValue::Int(i as i64 + 1), ScriptValue::from_arg_with(x, func)))
                    .collect(),
            ),
            Arg::Map(v) => ScriptValue::Table(
                v.iter()
                    .filter(|(k, x)| !matches!(x, Arg::Nil) && !matches!(k, Arg::Nil))
                    .map(|(k, x)| (ScriptValue::from_arg_with(k, func), ScriptValue::from_arg_with(x, func)))
                    .collect(),
            ),
        }
    }
}

#[cfg(test)]
mod arg_tests {
    use super::*;

    #[test]
    fn tables_become_arrays_or_maps() {
        let arr = ScriptValue::Table(vec![(ScriptValue::Int(2), ScriptValue::str("b")), (ScriptValue::Int(1), ScriptValue::str("a"))]);
        assert_eq!(arr.to_arg(), Arg::Array(vec![Arg::Str(b"a".to_vec()), Arg::Str(b"b".to_vec())]));
        let holey = ScriptValue::Table(vec![(ScriptValue::Int(1), ScriptValue::Int(1)), (ScriptValue::Int(3), ScriptValue::Int(3))]);
        assert!(matches!(holey.to_arg(), Arg::Map(_)));
        assert_eq!(arr.to_json(), serde_json::json!(["a", "b"]));
        assert_eq!(holey.to_json(), serde_json::json!({ "1": 1, "3": 3 }));
        assert_eq!(ScriptValue::Table(Vec::new()).to_json(), serde_json::json!({}));
        assert_eq!(ScriptValue::Vec(Vector::V3([1.0, 2.0, 3.5])).to_json(), serde_json::json!({ "x": 1.0, "y": 2.0, "z": 3.5 }));
        assert_eq!(ScriptValue::Num(f64::INFINITY).to_json(), serde_json::Value::Null);
        assert_eq!(ScriptValue::Str(vec![b'a', 0xff]).to_json(), serde_json::json!("a\u{fffd}"));
        let map = ScriptValue::Table(vec![(ScriptValue::str("cash"), ScriptValue::Int(5))]);
        assert_eq!(ScriptValue::from_arg(&map.to_arg()), map);
        assert_eq!(ScriptValue::Table(Vec::new()).to_arg(), Arg::Map(Vec::new()));
        // Arrays come back keyed 1..n, nils as holes.
        let back = ScriptValue::from_arg(&Arg::Array(vec![Arg::Int(7), Arg::Nil, Arg::Int(9)]));
        assert_eq!(back, ScriptValue::Table(vec![(ScriptValue::Int(1), ScriptValue::Int(7)), (ScriptValue::Int(3), ScriptValue::Int(9))]));
    }
}
