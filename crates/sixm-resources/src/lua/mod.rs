//! Manifests that need Lua: variables, conditions, loops and functions.
//!
//! [`run_manifest`] runs one manifest in a Lua 5.4 state of its own and records the directives it calls, as
//! [`crate::parser`] does for plain ones. The state has the language and its string, table, math and utf8 functions.
//! It has no files, network, environment, clock, randomness, other code or script functions, and nothing of it is
//! left when the manifest has run. A manifest that runs too long, holds too much or lists too much is refused.

pub mod pattern;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use mlua::{HookTriggers, Lua, LuaOptions, MultiValue, StdLib, Table as LuaTable, Value as LuaValue, VmState};

use crate::diag::Diagnostic;
use crate::manifest::is_directive;
use crate::parser::{Directive, Table, Value, MAX_TABLE_DEPTH};
use crate::MANIFEST_FILE;

/// Lua instructions a manifest may run. Counted, so the same manifest is accepted on any machine.
const MAX_INSTRUCTIONS: u32 = 5_000_000;
const HOOK_EVERY: u32 = 1000;
/// For the string functions, which run no Lua instructions. Far more than any manifest needs.
const MAX_TIME: Duration = Duration::from_millis(500);
/// The Lua state's memory.
const MAX_MEMORY: usize = 16 << 20;
/// Directive calls, values in their arguments, and bytes of text in those.
const MAX_DIRECTIVES: usize = 4096;
const MAX_VALUES: usize = 65_536;
const MAX_TEXT: usize = 4 << 20;
/// `print` lines shown, and the longest.
const MAX_PRINTS: usize = 16;
const MAX_PRINT: usize = 200;
/// The longest name of a directive, in bytes.
const MAX_NAME: usize = 128;

const TOO_LONG: &str = "the manifest runs too long";

/// Names a manifest may look for that aren't there. Without this they would read as directives.
const ABSENT: &[&str] = &[
    "require", "load", "loadstring", "loadfile", "dofile", "io", "os", "debug", "package", "coroutine", "collectgarbage",
    "pcall", "xpcall", "getmetatable", "setmetatable", "rawset", "Citizen", "CreateThread", "Wait", "exports", "json",
    "GetConvar", "GetConvarInt", "GetConvarBool", "GetConvarFloat", "GetCurrentResourceName", "GetResourceState",
    "GetResourceMetadata", "LoadResourceFile", "IsDuplicityVersion", "PerformHttpRequest", "ExecuteCommand", "TriggerEvent",
    "RegisterCommand", "RegisterNetEvent", "AddEventHandler",
];

/// `string.rep` in C goes through its count even when there is nothing to repeat, and `table.move`, `insert`, `remove` and
/// `sort` through a range of nothing: none can be interrupted. A table with a few well-placed keys has a length of 2^62
/// (`#t` may be any border), and one with a metatable may say anything, so long ranges are gone through in Lua.
pub const SAFE_LIBRARY: &str = r#"
local string, table, error, type, tonumber = string, table, error, type, tonumber
local rep, maxinteger = string.rep, math.maxinteger
local tointeger = math.tointeger
function string.rep(s, n, sep)
    if s == '' and (sep == nil or sep == '') then return '' end
    local count, size = tointeger(tonumber(n)), type(s) == 'string' and #s + (type(sep) == 'string' and #sep or 0)
    if count and size and count > 0x7fffffff // size then error('resulting string too large', 2) end
    return rep(s, n, sep)
end
local function whole(v, n)
    local i = type(v) ~= 'table' and tointeger(tonumber(v))
    if not i then error('bad argument #' .. n .. " to 'move' (number expected, got " .. type(v) .. ')', 3) end
    return i
end
function table.move(a1, f, e, t, a2)
    if type(a1) ~= 'table' then error("bad argument #1 to 'move' (table expected, got " .. type(a1) .. ')', 2) end
    if a2 == nil then a2 = a1 elseif type(a2) ~= 'table' then error("bad argument #5 to 'move' (table expected, got " .. type(a2) .. ')', 2) end
    f, e, t = whole(f, 2), whole(e, 3), whole(t, 4)
    if e < f then return a2 end
    if f <= 0 and e >= maxinteger + f then error("bad argument #3 to 'move' (too many elements to move)", 2) end
    if t > maxinteger - (e - f) then error("bad argument #4 to 'move' (destination wrap around)", 2) end
    if t > e or t <= f or a1 ~= a2 then
        for i = 0, e - f do a2[t + i] = a1[f + i] end
    else
        for i = e - f, 0, -1 do a2[t + i] = a1[f + i] end
    end
    return a2
end
local insert, remove, sort, getmetatable, select = table.insert, table.remove, table.sort, getmetatable, select
local LONG = 10000
function table.insert(t, ...)
    if select('#', ...) == 2 and type(t) == 'table' then
        local pos, e = tointeger(tonumber((...))), #t + 1
        if getmetatable(t) ~= nil or (pos and e - pos > LONG) then
            if not pos or pos < 1 or pos > e then error("bad argument #2 to 'insert' (position out of bounds)", 2) end
            for i = e, pos + 1, -1 do t[i] = t[i - 1] end
            t[pos] = select(2, ...)
            return
        end
    end
    return insert(t, ...)
end
function table.remove(t, ...)
    if select('#', ...) > 0 and type(t) == 'table' then
        local size, pos = #t, tointeger(tonumber((...)))
        if getmetatable(t) ~= nil or (pos and size - pos > LONG) then
            if not pos or (pos ~= size and (pos < 1 or pos > size + 1)) then error("bad argument #2 to 'remove' (position out of bounds)", 2) end
            local gone = t[pos]
            for i = pos, size - 1 do t[i] = t[i + 1] end
            t[pos > size and pos or size] = nil
            return gone
        end
    end
    return remove(t, ...)
end
function table.sort(t, f)
    if type(t) == 'table' then
        local n = #t
        if getmetatable(t) ~= nil then
            local copy = {}
            for i = 1, n do
                local v = t[i]
                if v == nil then error('attempt to compare nil with another value', 2) end
                copy[i] = v
            end
            sort(copy, f)
            for i = 1, n do t[i] = copy[i] end
            return
        end
        if n > LONG then
            for i = 1, n do
                if t[i] == nil then error('attempt to compare nil with another value', 2) end
            end
        end
    end
    return sort(t, f)
end
"#;

#[derive(Default)]
struct Run {
    directives: Vec<Directive>,
    values: usize,
    text: usize,
    prints: Vec<Diagnostic>,
    /// The first error of a directive, with its line: Lua's own message would have neither.
    failed: Option<Diagnostic>,
}

fn stop(message: impl Into<String>) -> mlua::Error {
    mlua::Error::runtime(message.into())
}

/// The line of the manifest that called the running function.
fn line(lua: &Lua) -> u32 {
    lua.inspect_stack(1, |d| d.current_line()).flatten().and_then(|l| u32::try_from(l).ok()).unwrap_or(1)
}

impl Run {
    fn refuse(&mut self, line: u32, message: String) -> mlua::Error {
        self.failed.get_or_insert_with(|| Diagnostic::error(message.clone()).at_line(line));
        stop(message)
    }

    fn text(&mut self, s: &mlua::LuaString) -> Result<String, String> {
        let s = s.to_str().map_err(|_| "a string is not valid UTF-8".to_string())?;
        self.text += s.len();
        if self.text > MAX_TEXT {
            return Err(format!("the manifest's values are over {} MiB", MAX_TEXT >> 20));
        }
        Ok(s.to_string())
    }

    fn value(&mut self, lua: &Lua, v: &LuaValue, depth: usize) -> Result<Value, String> {
        self.values += 1;
        if self.values > MAX_VALUES {
            return Err(format!("the manifest lists more than {MAX_VALUES} values"));
        }
        Ok(match v {
            LuaValue::Nil => Value::Nil,
            LuaValue::Boolean(b) => Value::Bool(*b),
            LuaValue::String(s) => Value::Str(self.text(s)?),
            LuaValue::Integer(_) | LuaValue::Number(_) => {
                let s = lua.coerce_string(v.clone()).ok().flatten().ok_or("a number can't be read")?;
                Value::Num(self.text(&s)?)
            }
            LuaValue::Table(t) => Value::Table(self.table(lua, t, depth)?),
            LuaValue::Function(_) => return Err("a value is a function; is a variable's name misspelled?".into()),
            _ => return Err(format!("a value is a {}", v.type_name())),
        })
    }

    fn table(&mut self, lua: &Lua, t: &LuaTable, depth: usize) -> Result<Table, String> {
        if depth >= MAX_TABLE_DEPTH {
            return Err(format!("tables are nested more than {MAX_TABLE_DEPTH} deep"));
        }
        let broken = |e: mlua::Error| e.to_string();
        let mut out = Table::default();
        loop {
            let v: LuaValue = t.raw_get(out.items.len() + 1).map_err(broken)?;
            if v.is_nil() {
                break;
            }
            out.items.push(self.value(lua, &v, depth + 1)?);
        }
        for pair in t.pairs::<LuaValue, LuaValue>() {
            let (k, v) = pair.map_err(broken)?;
            if matches!(k, LuaValue::Integer(i) if usize::try_from(i).is_ok_and(|i| (1..=out.items.len()).contains(&i))) {
                continue;
            }
            if matches!(k, LuaValue::Table(_)) {
                return Err("a table's key is a table".into());
            }
            out.fields.push((self.value(lua, &k, depth + 1)?, self.value(lua, &v, depth + 1)?));
        }
        // Lua keeps no order, and the result may not differ from one run to the next.
        out.fields.sort_by_cached_key(|(k, _)| match k {
            Value::Num(n) => (0, n.parse::<f64>().map_or(0, |f| f.to_bits() as i64), n.clone()),
            other => (1, 0, other.metadata_text().unwrap_or_default()),
        });
        Ok(out)
    }

    fn arguments(&mut self, lua: &Lua, name: &str, args: &MultiValue, line: u32) -> mlua::Result<Vec<Value>> {
        let copied = args.iter().map(|v| self.value(lua, v, 0)).collect::<Result<Vec<_>, _>>();
        copied.map_err(|e| self.refuse(line, format!("`{name}`: {e}")))
    }
}

type SharedRun = Rc<RefCell<Run>>;

/// What a directive's call gives: a function that adds the next call's arguments (`my_data 'one' { two = 42 }`).
fn more(lua: &Lua, run: &SharedRun, at: usize) -> mlua::Result<mlua::Function> {
    let run = run.clone();
    lua.create_function(move |lua, args: MultiValue| {
        {
            let mut r = run.borrow_mut();
            let name = r.directives[at].name.clone();
            let args = r.arguments(lua, &name, &args, line(lua))?;
            r.directives[at].args.extend(args);
        }
        more(lua, &run, at)
    })
}

fn directive(lua: &Lua, run: &SharedRun, name: String) -> mlua::Result<mlua::Function> {
    let run = run.clone();
    lua.create_function(move |lua, args: MultiValue| {
        let at = {
            let mut r = run.borrow_mut();
            let line = line(lua);
            if r.directives.len() >= MAX_DIRECTIVES {
                return Err(r.refuse(line, format!("the manifest has more than {MAX_DIRECTIVES} directives")));
            }
            let args = r.arguments(lua, &name, &args, line)?;
            r.directives.push(Directive { name: name.clone(), args, line });
            r.directives.len() - 1
        };
        more(lua, &run, at)
    })
}

fn build(lua: &Lua, run: &SharedRun) -> mlua::Result<LuaTable> {
    lua.set_memory_limit(MAX_MEMORY)?;
    let deadline = Rc::new(Cell::new(Some(Instant::now() + MAX_TIME)));
    let left = Cell::new(MAX_INSTRUCTIONS / HOOK_EVERY);
    let until = deadline.clone();
    lua.set_hook(HookTriggers::new().every_nth_instruction(HOOK_EVERY), move |_, _| {
        left.set(left.get().saturating_sub(1));
        if left.get() == 0 || until.get().is_some_and(|d| Instant::now() > d) {
            return Err(stop(TOO_LONG));
        }
        Ok(VmState::Continue)
    })?;
    lua.load(SAFE_LIBRARY).set_name("=sixm-sandbox").exec()?;
    let g = lua.globals();
    let string: LuaTable = g.raw_get("string")?;
    string.raw_set("dump", LuaValue::Nil)?;
    pattern::install(lua, &string, deadline, Rc::new(Cell::new(MAX_MEMORY)))?;
    let math: LuaTable = g.raw_get("math")?;
    for f in ["random", "randomseed"] {
        math.raw_set(f, LuaValue::Nil)?;
    }

    let env = lua.create_table()?;
    for name in ["string", "table", "math", "utf8", "assert", "error", "ipairs", "next", "pairs", "rawequal", "rawget", "rawlen", "select", "tonumber", "tostring", "type", "_VERSION"] {
        env.raw_set(name, g.raw_get::<LuaValue>(name)?)?;
    }
    env.raw_set("_G", &env)?;
    let printed = run.clone();
    env.raw_set("print", lua.create_function(move |lua, args: MultiValue| {
        let mut r = printed.borrow_mut();
        if r.prints.len() < MAX_PRINTS {
            // Copied only as far as it is shown: the state's memory limit doesn't cover what is copied out of it.
            let mut words = String::new();
            for v in args.iter() {
                match v {
                    LuaValue::Nil => words.push_str("nil"),
                    LuaValue::Boolean(b) => words.push_str(&b.to_string()),
                    LuaValue::String(s) => {
                        let bytes = s.as_bytes();
                        words.push_str(&String::from_utf8_lossy(&bytes[..bytes.len().min(4 * MAX_PRINT)]));
                    }
                    _ => words.push_str(&lua.coerce_string(v.clone()).ok().flatten().map_or_else(|| v.type_name().to_string(), |s| s.to_string_lossy())),
                }
                words.push(' ');
                if words.len() > 4 * MAX_PRINT {
                    break;
                }
            }
            let text: String = words.trim_end().chars().map(|c| if c.is_control() { ' ' } else { c }).take(MAX_PRINT).collect();
            let at = line(lua);
            r.prints.push(Diagnostic::warning(format!("the manifest prints: {text}")).at_line(at));
        }
        Ok(())
    })?)?;
    let meta = lua.create_table()?;
    let called = run.clone();
    meta.raw_set("__index", lua.create_function(move |lua, (_, key): (LuaValue, LuaValue)| {
        let LuaValue::String(key) = key else { return Ok(LuaValue::Nil) };
        if key.as_bytes().len() > MAX_NAME {
            return Err(called.borrow_mut().refuse(line(lua), format!("a directive's name takes at most {MAX_NAME} bytes")));
        }
        let name = key.to_string_lossy();
        if ABSENT.contains(&name.as_str()) {
            return Err(called.borrow_mut().refuse(line(lua), format!("`{name}` is not available in a manifest")));
        }
        directive(lua, &called, name).map(LuaValue::Function)
    })?)?;
    let assigned = run.clone();
    meta.raw_set("__newindex", lua.create_function(move |lua, (t, key, value): (LuaTable, LuaValue, LuaValue)| {
        if let Some(k) = key.as_string().filter(|k| k.as_bytes().len() <= MAX_NAME) {
            let name = k.to_string_lossy();
            if is_directive(&name) {
                return Err(assigned.borrow_mut().refuse(line(lua), format!("`{name}` is a directive, not a variable: write `{name} 'value'` without `=`")));
            }
        }
        t.raw_set(key, value)
    })?)?;
    env.set_metatable(Some(meta))?;
    Ok(env)
}

/// Lua's message as a diagnostic, with the line it names.
fn told(e: &mlua::Error) -> Diagnostic {
    let mut e = e;
    while let mlua::Error::CallbackError { cause, .. } = e {
        e = cause;
    }
    let text = match e {
        mlua::Error::RuntimeError(m) => m.clone(),
        mlua::Error::SyntaxError { message, .. } => message.clone(),
        mlua::Error::MemoryError(_) => format!("the manifest needs more than {} MiB of memory", MAX_MEMORY >> 20),
        other => other.to_string(),
    };
    let first = text.lines().next().unwrap_or_default();
    let place = first.strip_prefix(MANIFEST_FILE).and_then(|r| r.strip_prefix(':')).and_then(|r| r.split_once(':'));
    match place.and_then(|(n, rest)| Some((n.parse().ok()?, rest.trim()))) {
        Some((line, rest)) => Diagnostic::error(rest).at_line(line),
        None => Diagnostic::error(first),
    }
}

/// Runs manifest `src` and returns the directives it called, in order, and warnings with what it printed.
pub fn run_manifest(src: &str) -> Result<(Vec<Directive>, Vec<Diagnostic>), Diagnostic> {
    let src = src.trim_start_matches('\u{feff}');
    let run = SharedRun::default();
    let done = (|| {
        let lua = Lua::new_with(StdLib::STRING | StdLib::TABLE | StdLib::MATH | StdLib::UTF8, LuaOptions::new())?;
        let env = build(&lua, &run)?;
        lua.load(src).set_name(format!("={MANIFEST_FILE}")).set_mode(mlua::chunk::ChunkMode::Text).set_environment(env).exec()
    })();
    let mut run = run.take();
    match done {
        Ok(()) => Ok((run.directives, run.prints)),
        Err(e) => Err(run.failed.take().unwrap_or_else(|| told(&e))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::parse_directives;

    fn refused(src: &str) -> Diagnostic {
        match run_manifest(src) {
            Ok((d, _)) => panic!("{src}: ran, {} directives", d.len()),
            Err(e) => e,
        }
    }

    /// A plain manifest means the same in both readers.
    #[test]
    fn plain_manifests_read_the_same() {
        let src = "fx_version 'cerulean'\ngames { 'gta6', 'common' }\nauthor('x', 'y');\n\nmy_data 'one' { two = 42, ['three'] = { true, false } }\nn(1, -2.5, 1e3)\nfoo()\nx { 'a', [3] = 'c' }";
        let (ran, said) = run_manifest(src).unwrap();
        let plain = parse_directives(src).unwrap();
        assert!(said.is_empty());
        assert_eq!(ran.len(), plain.len());
        for (a, b) in ran.iter().zip(&plain) {
            assert_eq!((&a.name, a.line), (&b.name, b.line));
        }
        assert_eq!(ran[..3], plain[..3]);
        assert_eq!(ran[3].args[1].to_json(), r#"{"three":[true,false],"two":42}"#);
        assert_eq!(ran[4].args, [Value::Num("1".into()), Value::Num("-2.5".into()), Value::Num("1000.0".into())]);
        assert_eq!(ran[6].args[0].to_json(), r#"{"1":"a","3":"c"}"#);
    }

    #[test]
    fn conditions_loops_variables_and_functions() {
        let (d, said) = run_manifest(
            "local name, on = 'drift', true\nlist = {}\nfor i = 1, 3 do list[#list + 1] = ('client/%d.lua'):format(i) end\n\
             local function add(f) server_script(f .. '.lua') end\nif on then\n  client_scripts(list)\nelse\n  client_script 'off.lua'\nend\nadd 'main'\n\
             description(name:upper() .. ' ' .. #list)\nprint('made', #list)",
        )
        .unwrap();
        let got: Vec<(&str, u32, String)> = d.iter().map(|d| (d.name.as_str(), d.line, d.args[0].to_json())).collect();
        assert_eq!(got, [
            ("client_scripts", 6, r#"["client/1.lua","client/2.lua","client/3.lua"]"#.into()),
            ("server_script", 4, r#""main.lua""#.into()),
            ("description", 11, r#""DRIFT 3""#.into()),
        ]);
        assert_eq!(said[0].to_string(), "warning line 12: the manifest prints: made 3");
    }

    #[test]
    fn nothing_outside_the_language_is_there() {
        for name in ABSENT {
            let e = refused(&format!("local a = 1\nlocal x = {name}('x')"));
            assert_eq!((e.message.as_str(), e.line), (format!("`{name}` is not available in a manifest").as_str(), Some(2)));
        }
        for src in ["local f = string.dump(function() end)", "local r = math.random()", "('x'):dump()"] {
            assert!(refused(src).message.contains("nil value"), "{src}");
        }
        // Compiled Lua is refused, as it can break the interpreter.
        assert!(run_manifest("\u{1b}Lua").is_err());
        // One manifest leaves nothing for the next.
        run_manifest("string.format = nil shared = 1").unwrap();
        run_manifest("assert(string.format and type(shared) == 'function')").unwrap();
    }

    #[test]
    fn hostile_manifests_are_stopped() {
        let at = Instant::now();
        for (src, says) in [
            ("while true do end", TOO_LONG),
            ("local function f() return f() end f()", TOO_LONG),
            ("local function f() return 1 + f() end f()", "memory"),
            ("string.rep('a', 100000):find(('a*'):rep(20) .. 'b')", "budget"),
            ("local s = ('x'):rep(1 << 30)", "memory"),
            ("local s = ('xy'):rep(1 << 62)", "too large"),
            ("local t = {} for i = 1, 1e9 do t[i] = ('x'):rep(1000) .. i end", "memory"),
            ("local s = ('x'):rep(1000000):gsub('.', ('y'):rep(1000))", "memory"),
            ("table.move({}, 1, 1 << 60, 2)", TOO_LONG),
            ("while true do a 'b' end", "more than 4096 directives"),
            ("local t = {} t.t = t a(t)", "nested more than 32"),
            ("local t = {1} for i = 1, 30 do t = { t, t } end a(t)", "more than 65536 values"),
            ("local s = ('x'):rep(1 << 20) for i = 1, 9 do a(s) end", "over 4 MiB"),
            ("a '\\255'", "UTF-8"),
            ("client_script(nmae)", "misspelled"),
            ("a(string)", "function"),
            ("fx_version = 'cerulean'", "without `=`"),
            ("error('no')", "no"),
            ("error({})", ""),
            ("local x = = 1", "unexpected symbol"),
            ("a { 'b'", "expected"),
        ] {
            let e = refused(src);
            assert!(e.message.contains(says), "{src}: {e}");
        }
        assert_eq!(run_manifest("local s = (''):rep(1 << 60) a(s)").unwrap().0.len(), 1);
        assert!(refused(&format!("x {}", "{".repeat(500_000))).message.len() < 200);
        assert!(at.elapsed() < Duration::from_secs(30), "{:?}", at.elapsed());
    }

    #[test]
    fn errors_name_their_line() {
        assert_eq!(refused("a 'b'\n\nlocal x = nil .. 'c'").line, Some(3));
        assert_eq!(refused("a 'b'\nif x then").line, Some(2));
        assert_eq!(refused("a 'b'\nerror('stop here')").to_string(), "error line 2: stop here");
    }

    #[test]
    fn what_is_copied_out_of_the_state_is_bounded() {
        let at = std::time::Instant::now();
        let prints = "local s = ('x'):rep(4 << 20) local t = {} for i = 1, 50000 do t[i] = s end print(table.unpack(t)) a 'b'";
        let (_, said) = run_manifest(prints).unwrap();
        assert!(said[0].message.len() < 2 * MAX_PRINT, "{}", said[0].message.len());
        let name = refused("local d = _G[('x'):rep(4 << 20)] for i = 1, 4000 do d() end");
        assert!(name.message.contains("at most 128 bytes"), "{name}");
        run_manifest("_G[('x'):rep(4 << 20)] = 1 a 'b'").unwrap();
        assert!(at.elapsed() < Duration::from_secs(10), "{:?}", at.elapsed());
    }

    #[test]
    fn a_made_up_length_cannot_hold_the_server() {
        let fake = "local t, n = {}, 1 while n > 0 do t[n] = 1 n = n << 1 end assert(#t > 1 << 40)";
        for call in ["table.insert(t, 1, 0)", "table.remove(t, 1)", "table.sort(t, rawequal)", "table.sort(t)", "table.move(t, 1, #t, 2)"] {
            let at = std::time::Instant::now();
            refused(&format!("{fake} {call}"));
            assert!(at.elapsed() < Duration::from_secs(5), "{call}: {:?}", at.elapsed());
        }
    }

    #[test]
    fn insert_remove_and_sort_work_as_luas() {
        let lua = Lua::new();
        lua.load("theirs = { insert = table.insert, remove = table.remove, sort = table.sort }").exec().unwrap();
        lua.load(SAFE_LIBRARY).exec().unwrap();
        let bad: String = lua.load(r#"
            local bad = {}
            local function plain(n) local t = {} for i = 1, n do t[i] = (i * 7919) % 10007 end return t end
            local function proxy(n) return setmetatable({}, { __index = plain(n), __len = function() return n end }) end
            local function same(what, n, a, b, ok1, r1, ok2, r2)
                local good = ok1 == ok2 and (not ok1 or r1 == r2)
                for i = -1, n + 3 do good = good and a[i] == b[i] end
                if not good then bad[#bad + 1] = what end
            end
            for _, n in ipairs({ 0, 1, 5, 20000 }) do
                for _, make in ipairs({ plain, proxy }) do
                    for _, pos in ipairs({ -1, 0, 1, 2, n - 1, n, n + 1, n + 2, '1', 1.5, 'x' }) do
                        local a, b = make(n), make(n)
                        local ok1, r1 = pcall(table.insert, a, pos, 'new')
                        local ok2, r2 = pcall(theirs.insert, b, pos, 'new')
                        same('insert ' .. n .. ' ' .. pos, n, a, b, ok1, r1, ok2, r2)
                        a, b = make(n), make(n)
                        ok1, r1 = pcall(table.remove, a, pos)
                        ok2, r2 = pcall(theirs.remove, b, pos)
                        same('remove ' .. n .. ' ' .. pos, n, a, b, ok1, r1, ok2, r2)
                    end
                    local a, b = make(n), make(n)
                    same('sort ' .. n, n, a, b, (pcall(table.sort, a)), nil, (pcall(theirs.sort, b)), nil)
                    a, b = plain(n), plain(n)
                    table.insert(a, 'end') theirs.insert(b, 'end')
                    if table.remove(a) ~= theirs.remove(b) then bad[#bad + 1] = 'last' end
                end
            end
            if pcall(table.insert, {}, 1, 2, 3) or pcall(table.insert, {}) or pcall(table.insert, nil, 1) then bad[#bad + 1] = 'accepted' end
            return table.concat(bad, '; ')
        "#).eval().unwrap();
        assert_eq!(bad, "");
    }

    #[test]
    fn move_works_as_luas() {
        let lua = Lua::new();
        let table: LuaTable = lua.globals().get("table").unwrap();
        let theirs: LuaValue = table.get("move").unwrap();
        lua.globals().set("theirs", theirs).unwrap();
        lua.load(SAFE_LIBRARY).exec().unwrap();
        let bad: String = lua.load(r#"
            local bad = {}
            local function show(ok, t, src)
                if not ok then return 'error' end
                local s = {}
                for i = -3, 12 do s[#s + 1] = tostring(t[i]) .. '/' .. tostring(src[i]) end
                return table.concat(s, ',')
            end
            for f = -2, 6 do for e = -2, 6 do for t = -2, 6 do for _, other in ipairs({ false, true }) do
                local one, two = { 1, 2, 3, 4, 5 }, { 1, 2, 3, 4, 5 }
                local ok1, r1 = pcall(table.move, one, f, e, t, other and { 9 } or nil)
                local ok2, r2 = pcall(theirs, two, f, e, t, other and { 9 } or nil)
                if show(ok1, r1, one) ~= show(ok2, r2, two) then bad[#bad + 1] = f .. ' ' .. e .. ' ' .. t end
            end end end end
            for _, args in ipairs({ { nil, 1, 2, 3 }, { {}, 'x', 2, 3 }, { {}, 1.5, 2, 3 }, { {}, 1, 2 }, { {}, 1, math.maxinteger, 2 }, { {}, 1, 2, 3, 4 } }) do
                if pcall(table.move, table.unpack(args, 1, 5)) then bad[#bad + 1] = 'accepted' end
            end
            return table.concat(bad, '; ')
        "#).eval().unwrap();
        assert_eq!(bad, "");
    }
}
