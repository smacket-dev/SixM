//! Values that cross between resources, and between scripts and the host.
//!
//! Every resource has its own Lua state, so a value passed to another resource (an event
//! argument, an export's arguments and results) is copied: nil, booleans, numbers, strings and
//! tables of those. Functions passed to Lua exports become function references (lib.rs); coroutines and
//! userdata cannot cross.

use mlua::{Lua, Value};
use revived_proto::netevent::Arg;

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
    pub fn from_lua_within(v: &Value, budget: &mut CopyBudget) -> Result<Self, String> {
        budget.entry()?;
        copy_out(v, 0, budget, &mut |f| Err(format!("a {} can't be sent", Value::Function(f.clone()).type_name())))
    }

    /// Makes the value in a Lua state; `special` may make a table itself (SixM: function references).
    pub fn to_lua_with(&self, lua: &Lua, special: &dyn Fn(&ScriptValue) -> Option<mlua::Result<Value>>) -> mlua::Result<Value> {
        if let ScriptValue::Table(items) = self {
            if let Some(v) = special(self) {
                return v;
            }
            let t = lua.create_table_with_capacity(0, items.len())?;
            for (k, v) in items {
                t.raw_set(k.to_lua_with(lua, special)?, v.to_lua_with(lua, special)?)?;
            }
            return Ok(Value::Table(t));
        }
        self.to_lua(lua)
    }

    /// Makes the value in a Lua state.
    pub fn to_lua(&self, lua: &Lua) -> mlua::Result<Value> {
        Ok(match self {
            ScriptValue::Nil => Value::Nil,
            ScriptValue::Bool(b) => Value::Boolean(*b),
            ScriptValue::Int(i) => Value::Integer(*i),
            ScriptValue::Num(n) => Value::Number(*n),
            ScriptValue::Str(s) => Value::String(lua.create_string(s)?),
            ScriptValue::Table(items) => {
                let t = lua.create_table_with_capacity(0, items.len())?;
                for (k, v) in items {
                    t.raw_set(k.to_lua(lua)?, v.to_lua(lua)?)?;
                }
                Value::Table(t)
            }
        })
    }
}

/// What copying may still take.
#[derive(Debug)]
pub struct CopyBudget {
    entries: usize,
    bytes: usize,
    max_bytes: usize,
}

impl CopyBudget {
    /// [`MAX_ENTRIES`] entries and `max_bytes` bytes of strings.
    pub fn new(max_bytes: usize) -> Self {
        Self { entries: MAX_ENTRIES, bytes: max_bytes, max_bytes }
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
            if depth >= MAX_DEPTH {
                return Err(format!("tables nest deeper than {MAX_DEPTH} levels (or refer to themselves)"));
            }
            let mut items = Vec::new();
            for pair in t.pairs::<Value, Value>() {
                let (k, v) = pair.map_err(|e| e.to_string())?;
                budget.entry()?;
                items.push((copy_out(&k, depth + 1, budget, func)?, copy_out(&v, depth + 1, budget, func)?));
            }
            ScriptValue::Table(items)
        }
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
                    Arg::Array(slots.into_iter().map(|v| v.expect("every slot filled").to_arg()).collect())
                } else {
                    Arg::Map(items.iter().map(|(k, v)| (k.to_arg(), v.to_arg())).collect())
                }
            }
        }
    }

    /// A network event argument as a script value. Arrays become tables keyed 1..n; nil elements and nil
    /// map values leave holes, as in Lua.
    pub fn from_arg(a: &Arg) -> Self {
        match a {
            Arg::Nil => ScriptValue::Nil,
            Arg::Bool(b) => ScriptValue::Bool(*b),
            Arg::Int(i) => ScriptValue::Int(*i),
            Arg::Float(f) => ScriptValue::Num(*f),
            Arg::Str(s) => ScriptValue::Str(s.clone()),
            Arg::Array(v) => ScriptValue::Table(
                v.iter()
                    .enumerate()
                    .filter(|(_, x)| !matches!(x, Arg::Nil))
                    .map(|(i, x)| (ScriptValue::Int(i as i64 + 1), ScriptValue::from_arg(x)))
                    .collect(),
            ),
            Arg::Map(v) => ScriptValue::Table(
                v.iter()
                    .filter(|(k, x)| !matches!(x, Arg::Nil) && !matches!(k, Arg::Nil))
                    .map(|(k, x)| (ScriptValue::from_arg(k), ScriptValue::from_arg(x)))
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
        let map = ScriptValue::Table(vec![(ScriptValue::str("cash"), ScriptValue::Int(5))]);
        assert_eq!(ScriptValue::from_arg(&map.to_arg()), map);
        assert_eq!(ScriptValue::Table(Vec::new()).to_arg(), Arg::Map(Vec::new()));
        // Arrays come back keyed 1..n, nils as holes.
        let back = ScriptValue::from_arg(&Arg::Array(vec![Arg::Int(7), Arg::Nil, Arg::Int(9)]));
        assert_eq!(back, ScriptValue::Table(vec![(ScriptValue::Int(1), ScriptValue::Int(7)), (ScriptValue::Int(3), ScriptValue::Int(9))]));
    }
}
