//! The harmless part of Lua's `debug` library: `getinfo` and `traceback`, which FiveM's libraries use to find out which
//! file called them and to report errors. The rest (upvalues, registry, hooks, metatables of other values) could
//! reach SixM's own functions, or undo the time budget, so it isn't there; nor does `getinfo` give out functions.

use mlua::debug::DebugSource;
use mlua::{Function, Lua, MultiValue, Table, Value};

pub(crate) fn install(lua: &Lua) -> mlua::Result<()> {
    let t = lua.create_table()?;
    t.raw_set("getinfo", lua.create_function(getinfo)?)?;
    t.raw_set("traceback", lua.create_function(traceback)?)?;
    lua.globals().raw_set("debug", t)
}

/// FiveM names a resource's chunk `@@resource/file.lua`, so its `short_src` is `@resource/file.lua`; SixM's have one
/// `@` less, which its own error messages show.
fn as_fivem(chunk: &str, short: &str) -> (String, String) {
    match chunk.strip_prefix('@') {
        Some(rest) if !rest.starts_with('@') => (format!("@{chunk}"), format!("@{short}")),
        _ => (chunk.to_string(), short.to_string()),
    }
}

fn set_source(t: &Table, s: &DebugSource<'_>) -> mlua::Result<()> {
    let (source, short) = as_fivem(s.source.as_deref().unwrap_or("=?"), s.short_src.as_deref().unwrap_or("?"));
    t.raw_set("source", source)?;
    t.raw_set("short_src", short)?;
    t.raw_set("what", s.what)?;
    t.raw_set("linedefined", line(s.line_defined))?;
    t.raw_set("lastlinedefined", line(s.last_line_defined))
}

fn line(n: Option<usize>) -> i64 {
    n.and_then(|n| i64::try_from(n).ok()).unwrap_or(-1)
}

/// `debug.getinfo(level or function, what)`. Another thread's stack isn't looked at (nil).
fn getinfo(lua: &Lua, (of, what): (Value, Option<String>)) -> mlua::Result<Option<Table>> {
    let what = what.unwrap_or_else(|| "Slnut".into());
    let level = match of {
        Value::Function(f) => return about(lua, &f, &what).map(Some),
        Value::Thread(_) => return Ok(None),
        Value::Integer(n) => n,
        Value::Number(n) if n.fract() == 0.0 => n as i64,
        _ => return Err(crate::lua_err("bad argument #1 to 'getinfo' (a function or a level expected)")),
    };
    let Ok(level) = usize::try_from(level) else { return Ok(None) };
    // Everything is read while the stack is looked at; the table is made after.
    let read = lua.inspect_stack(level, |d| {
        let s = d.source();
        let s = DebugSource {
            source: s.source.map(|x| x.into_owned().into()),
            short_src: s.short_src.map(|x| x.into_owned().into()),
            line_defined: s.line_defined,
            last_line_defined: s.last_line_defined,
            what: s.what,
        };
        let n = d.names();
        (s, d.current_line(), n.name.map(|x| x.into_owned()), n.name_what, d.stack(), d.is_tail_call())
    });
    let Some((source, at, name, name_what, stack, tail)) = read else { return Ok(None) };
    let t = lua.create_table()?;
    if what.contains('S') {
        set_source(&t, &source)?;
    }
    if what.contains('l') {
        t.raw_set("currentline", line(at))?;
    }
    if what.contains('n') {
        t.raw_set("name", name)?;
        t.raw_set("namewhat", name_what.unwrap_or(""))?;
    }
    if what.contains('u') {
        t.raw_set("nups", stack.num_upvalues)?;
        t.raw_set("nparams", stack.num_params)?;
        t.raw_set("isvararg", stack.is_vararg)?;
    }
    if what.contains('t') {
        t.raw_set("istailcall", tail)?;
    }
    Ok(Some(t))
}

fn about(lua: &Lua, f: &Function, what: &str) -> mlua::Result<Table> {
    let i = f.info();
    let t = lua.create_table()?;
    if what.contains('S') {
        set_source(&t, &DebugSource {
            source: i.source.map(Into::into),
            short_src: i.short_src.map(Into::into),
            line_defined: i.line_defined,
            last_line_defined: i.last_line_defined,
            what: i.what,
        })?;
    }
    if what.contains('l') {
        t.raw_set("currentline", -1)?;
    }
    if what.contains('n') {
        t.raw_set("namewhat", "")?;
    }
    if what.contains('u') {
        t.raw_set("nups", i.num_upvalues)?;
        t.raw_set("nparams", i.num_params)?;
        t.raw_set("isvararg", i.is_vararg)?;
    }
    Ok(t)
}

/// `debug.traceback(message, level)`. A message that isn't text comes back as it is, as in Lua.
fn traceback(lua: &Lua, mut args: MultiValue) -> mlua::Result<Value> {
    if matches!(args.front(), Some(Value::Thread(_))) {
        args.pop_front();
        return Ok(args.pop_front().unwrap_or(Value::Nil)); // another thread's stack isn't looked at
    }
    let msg = match args.pop_front() {
        None | Some(Value::Nil) => None,
        Some(v @ (Value::String(_) | Value::Integer(_) | Value::Number(_))) => Some(v.to_string()?),
        Some(other) => return Ok(other),
    };
    let level = match args.pop_front() {
        Some(Value::Integer(n)) => usize::try_from(n).unwrap_or(usize::MAX),
        _ => 1,
    };
    lua.traceback(msg.as_deref(), level).map(Value::String)
}
