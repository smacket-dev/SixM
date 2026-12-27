//! Lua string patterns that the time budget can interrupt.
//!
//! Lua's own `string.find`, `string.match`, `string.gmatch` and `string.gsub` run in C, where the
//! instruction hook never fires: a pattern with several repeats, such as
//! `string.rep('a*', 6) .. 'b'` against 3000 `a`s, can run for minutes. These replacements follow the
//! Lua 5.4 reference manual's description of patterns (§6.4.1) and of the four functions, with the
//! same error messages, and check the resource's deadline every few thousand steps.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Instant;

use mlua::{Function, Lua, MultiValue, Table, Value};

/// What a match that runs past the deadline raises.
const BUDGET_ERROR: &str = "script ran past its time budget and was stopped (Wait in long loops)";

/// Captures in one pattern, as in Lua.
const MAX_CAPTURES: usize = 32;
/// Nested matching calls, as in Lua ("pattern too complex").
const MAX_DEPTH: u32 = 200;
/// Matching steps between two deadline checks.
const CHECK_EVERY: u32 = 4096;

pub type Deadline = Rc<Cell<Option<Instant>>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Len {
    Unclosed,
    Position,
    Bytes(usize),
}

struct Matcher<'a> {
    src: &'a [u8],
    pat: &'a [u8],
    level: usize,
    capture: [(usize, Len); MAX_CAPTURES],
    depth: u32,
    steps: u32,
    deadline: &'a Deadline,
}

fn err(msg: impl Into<String>) -> mlua::Error {
    mlua::Error::runtime(msg.into())
}

fn is_space(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// `%a`, `%d` and the other classes, as in the C locale.
fn match_class(c: u8, cl: u8) -> bool {
    let res = match cl.to_ascii_lowercase() {
        b'a' => c.is_ascii_alphabetic(),
        b'c' => c < 0x20 || c == 0x7f,
        b'd' => c.is_ascii_digit(),
        b'g' => (0x21..=0x7e).contains(&c),
        b'l' => c.is_ascii_lowercase(),
        b'p' => c.is_ascii_punctuation(),
        b's' => is_space(c),
        b'u' => c.is_ascii_uppercase(),
        b'w' => c.is_ascii_alphanumeric(),
        b'x' => c.is_ascii_hexdigit(),
        _ => return cl == c,
    };
    if cl.is_ascii_uppercase() {
        !res
    } else {
        res
    }
}

impl<'a> Matcher<'a> {
    fn new(src: &'a [u8], pat: &'a [u8], deadline: &'a Deadline) -> Self {
        Self { src, pat, level: 0, capture: [(0, Len::Unclosed); MAX_CAPTURES], depth: 0, steps: 0, deadline }
    }

    fn reset(&mut self) {
        self.level = 0;
        self.depth = 0;
    }

    fn tick(&mut self) -> mlua::Result<()> {
        self.steps = self.steps.wrapping_add(1);
        if self.steps.is_multiple_of(CHECK_EVERY) {
            if let Some(d) = self.deadline.get() {
                if Instant::now() > d {
                    return Err(err(BUDGET_ERROR));
                }
            }
        }
        Ok(())
    }

    /// Index just past the single-character class starting at `p`.
    fn class_end(&self, mut p: usize) -> mlua::Result<usize> {
        let pat = self.pat;
        let c = pat[p];
        p += 1;
        if c == b'%' {
            if p >= pat.len() {
                return Err(err("malformed pattern (ends with '%')"));
            }
            return Ok(p + 1);
        }
        if c == b'[' {
            if p < pat.len() && pat[p] == b'^' {
                p += 1;
            }
            // The first character after `[` (or `[^`) is always part of the set, even `]`.
            loop {
                if p >= pat.len() {
                    return Err(err("malformed pattern (missing ']')"));
                }
                let cc = pat[p];
                p += 1;
                if cc == b'%' && p < pat.len() {
                    p += 1;
                }
                if p >= pat.len() {
                    return Err(err("malformed pattern (missing ']')"));
                }
                if pat[p] == b']' {
                    return Ok(p + 1);
                }
            }
        }
        Ok(p)
    }

    /// `c` against the set `pat[p..=ec]`, where `pat[p]` is `[` and `pat[ec]` is `]`.
    fn match_bracket(&self, c: u8, mut p: usize, ec: usize) -> bool {
        let pat = self.pat;
        let mut sig = true;
        if pat[p + 1] == b'^' {
            sig = false;
            p += 1;
        }
        p += 1;
        while p < ec {
            if pat[p] == b'%' {
                p += 1;
                if match_class(c, pat[p]) {
                    return sig;
                }
            } else if pat[p + 1] == b'-' && p + 2 < ec {
                if pat[p] <= c && c <= pat[p + 2] {
                    return sig;
                }
                p += 2;
            } else if pat[p] == c {
                return sig;
            }
            p += 1;
        }
        !sig
    }

    fn single(&self, s: usize, p: usize, ep: usize) -> bool {
        let Some(&c) = self.src.get(s) else { return false };
        match self.pat[p] {
            b'.' => true,
            b'%' => match_class(c, self.pat[p + 1]),
            b'[' => self.match_bracket(c, p, ep - 1),
            x => x == c,
        }
    }

    fn do_match(&mut self, s: usize, p: usize) -> mlua::Result<Option<usize>> {
        if self.depth >= MAX_DEPTH {
            return Err(err("pattern too complex"));
        }
        self.depth += 1;
        let r = self.match_inner(s, p);
        self.depth -= 1;
        r
    }

    fn match_inner(&mut self, mut s: usize, mut p: usize) -> mlua::Result<Option<usize>> {
        let plen = self.pat.len();
        loop {
            self.tick()?;
            if p == plen {
                return Ok(Some(s));
            }
            match self.pat[p] {
                b'(' => {
                    return if p + 1 < plen && self.pat[p + 1] == b')' {
                        self.start_capture(s, p + 2, Len::Position)
                    } else {
                        self.start_capture(s, p + 1, Len::Unclosed)
                    };
                }
                b')' => return self.end_capture(s, p + 1),
                b'$' if p + 1 == plen => return Ok((s == self.src.len()).then_some(s)),
                b'%' if p + 1 < plen && self.pat[p + 1] == b'b' => match self.match_balance(s, p + 2)? {
                    Some(ns) => {
                        s = ns;
                        p += 4;
                        continue;
                    }
                    None => return Ok(None),
                },
                b'%' if p + 1 < plen && self.pat[p + 1] == b'f' => {
                    p += 2;
                    if p >= plen || self.pat[p] != b'[' {
                        return Err(err("missing '[' after '%f' in pattern"));
                    }
                    let ep = self.class_end(p)?;
                    let prev = if s == 0 { 0 } else { self.src[s - 1] };
                    let cur = self.src.get(s).copied().unwrap_or(0);
                    if !self.match_bracket(prev, p, ep - 1) && self.match_bracket(cur, p, ep - 1) {
                        p = ep;
                        continue;
                    }
                    return Ok(None);
                }
                b'%' if p + 1 < plen && self.pat[p + 1].is_ascii_digit() => match self.match_capture(s, self.pat[p + 1])? {
                    Some(ns) => {
                        s = ns;
                        p += 2;
                        continue;
                    }
                    None => return Ok(None),
                },
                _ => {}
            }
            let ep = self.class_end(p)?;
            let m = self.single(s, p, ep);
            match self.pat.get(ep) {
                Some(b'?') => {
                    if m {
                        if let Some(r) = self.do_match(s + 1, ep + 1)? {
                            return Ok(Some(r));
                        }
                    }
                    p = ep + 1;
                }
                Some(b'+') => return if m { self.max_expand(s + 1, p, ep) } else { Ok(None) },
                Some(b'*') => return self.max_expand(s, p, ep),
                Some(b'-') => return self.min_expand(s, p, ep),
                _ => {
                    if !m {
                        return Ok(None);
                    }
                    s += 1;
                    p = ep;
                }
            }
        }
    }

    fn max_expand(&mut self, s: usize, p: usize, ep: usize) -> mlua::Result<Option<usize>> {
        let mut i = 0;
        while self.single(s + i, p, ep) {
            self.tick()?;
            i += 1;
        }
        loop {
            if let Some(r) = self.do_match(s + i, ep + 1)? {
                return Ok(Some(r));
            }
            if i == 0 {
                return Ok(None);
            }
            i -= 1;
        }
    }

    fn min_expand(&mut self, mut s: usize, p: usize, ep: usize) -> mlua::Result<Option<usize>> {
        loop {
            if let Some(r) = self.do_match(s, ep + 1)? {
                return Ok(Some(r));
            }
            if self.single(s, p, ep) {
                s += 1;
            } else {
                return Ok(None);
            }
        }
    }

    fn start_capture(&mut self, s: usize, p: usize, what: Len) -> mlua::Result<Option<usize>> {
        if self.level >= MAX_CAPTURES {
            return Err(err("too many captures"));
        }
        self.capture[self.level] = (s, what);
        self.level += 1;
        let r = self.do_match(s, p)?;
        if r.is_none() {
            self.level -= 1;
        }
        Ok(r)
    }

    fn end_capture(&mut self, s: usize, p: usize) -> mlua::Result<Option<usize>> {
        let l = (0..self.level)
            .rev()
            .find(|&i| self.capture[i].1 == Len::Unclosed)
            .ok_or_else(|| err("invalid pattern capture"))?;
        self.capture[l].1 = Len::Bytes(s - self.capture[l].0);
        let r = self.do_match(s, p)?;
        if r.is_none() {
            self.capture[l].1 = Len::Unclosed;
        }
        Ok(r)
    }

    fn match_balance(&mut self, mut s: usize, p: usize) -> mlua::Result<Option<usize>> {
        if p + 1 >= self.pat.len() {
            return Err(err("malformed pattern (missing arguments to '%b')"));
        }
        if self.src.get(s) != Some(&self.pat[p]) {
            return Ok(None);
        }
        let (b, e) = (self.pat[p], self.pat[p + 1]);
        let mut cont = 1;
        s += 1;
        while s < self.src.len() {
            self.tick()?;
            let c = self.src[s];
            if c == e {
                cont -= 1;
                if cont == 0 {
                    return Ok(Some(s + 1));
                }
            } else if c == b {
                cont += 1;
            }
            s += 1;
        }
        Ok(None)
    }

    fn match_capture(&mut self, s: usize, digit: u8) -> mlua::Result<Option<usize>> {
        let l = usize::from(digit).wrapping_sub(usize::from(b'1'));
        let (start, len) = match self.capture.get(l).filter(|_| l < self.level) {
            Some(&(start, Len::Bytes(len))) => (start, len),
            // A position capture never matches as a back reference.
            Some(&(_, Len::Position)) => return Ok(None),
            _ => return Err(err(format!("invalid capture index %{}", l.wrapping_add(1)))),
        };
        if self.src.len() - s >= len && self.src[start..start + len] == self.src[s..s + len] {
            Ok(Some(s + len))
        } else {
            Ok(None)
        }
    }

    /// Capture `i` of a match from `s` to `e`. With no captures, capture 0 is the whole match.
    fn capture_value(&self, lua: &Lua, i: usize, s: usize, e: usize) -> mlua::Result<Value> {
        if i >= self.level {
            if i != 0 {
                return Err(err(format!("invalid capture index %{}", i + 1)));
            }
            return Ok(Value::String(lua.create_string(&self.src[s..e])?));
        }
        let (start, len) = self.capture[i];
        match len {
            Len::Unclosed => Err(err("unfinished capture")),
            Len::Position => Ok(Value::Integer(start as i64 + 1)),
            Len::Bytes(n) => Ok(Value::String(lua.create_string(&self.src[start..start + n])?)),
        }
    }

    fn captures(&self, lua: &Lua, s: usize, e: usize, whole_if_none: bool) -> mlua::Result<Vec<Value>> {
        let n = if self.level == 0 && whole_if_none { 1 } else { self.level };
        (0..n).map(|i| self.capture_value(lua, i, s, e)).collect()
    }
}

/// Lua's start index for `find`, `match` and `gmatch`, made 0-based. May be past the end.
fn start_index(init: Option<i64>, len: usize) -> usize {
    let len = len as i64;
    let pos = match init.unwrap_or(1) {
        p if p > 0 => p,
        0 => 1,
        p if p < -len => 1,
        p => len + p + 1,
    };
    (pos - 1) as usize
}

fn has_specials(pat: &[u8]) -> bool {
    pat.iter().any(|c| b"^$*+?.([%-".contains(c))
}

fn find_plain(hay: &[u8], needle: &[u8]) -> Option<usize> {
    memchr::memmem::find(hay, needle)
}

fn find_aux(lua: &Lua, deadline: &Deadline, args: (mlua::LuaString, mlua::LuaString, Option<i64>, Value), find: bool) -> mlua::Result<MultiValue> {
    let (s, p, init, plain) = args;
    let (src, pat) = (s.as_bytes(), p.as_bytes());
    let init = start_index(init, src.len());
    if init > src.len() {
        return Ok(MultiValue::from_iter([Value::Nil]));
    }
    let plain = !matches!(plain, Value::Nil | Value::Boolean(false));
    if find && (plain || !has_specials(&pat)) {
        return Ok(match find_plain(&src[init..], &pat) {
            Some(i) => {
                let start = (init + i) as i64;
                MultiValue::from_iter([Value::Integer(start + 1), Value::Integer(start + pat.len() as i64)])
            }
            None => MultiValue::from_iter([Value::Nil]),
        });
    }
    let (anchor, p0) = if pat.first() == Some(&b'^') { (true, 1) } else { (false, 0) };
    let mut m = Matcher::new(&src, &pat, deadline);
    let mut s1 = init;
    loop {
        m.reset();
        if let Some(e) = m.do_match(s1, p0)? {
            return Ok(if find {
                let mut out = vec![Value::Integer(s1 as i64 + 1), Value::Integer(e as i64)];
                out.extend(m.captures(lua, s1, e, false)?);
                MultiValue::from_iter(out)
            } else {
                MultiValue::from_iter(m.captures(lua, s1, e, true)?)
            });
        }
        if anchor || s1 >= src.len() {
            return Ok(MultiValue::from_iter([Value::Nil]));
        }
        s1 += 1;
    }
}

/// The result of `gsub` is built outside the Lua heap, so it is capped at what the resource's
/// memory limit still allows; otherwise one call could grow far past the limit before the final
/// string is created.
fn out_fits(lua: &Lua, max_memory: usize, out: &[u8]) -> mlua::Result<()> {
    if out.len() > max_memory.saturating_sub(lua.used_memory()) {
        return Err(mlua::Error::MemoryError("not enough memory".into()));
    }
    Ok(())
}

fn gsub(lua: &Lua, deadline: &Deadline, max_memory: usize, args: (mlua::LuaString, mlua::LuaString, Value, Option<i64>)) -> mlua::Result<MultiValue> {
    let (s, p, repl, max_n) = args;
    let (src, pat) = (s.as_bytes(), p.as_bytes());
    match &repl {
        Value::String(_) | Value::Integer(_) | Value::Number(_) | Value::Table(_) | Value::Function(_) => {}
        other => {
            return Err(err(format!(
                "bad argument #3 to 'gsub' (string/function/table expected, got {})",
                if other.is_nil() { "no value" } else { other.type_name() }
            )))
        }
    }
    let repl_bytes: Option<Vec<u8>> = match &repl {
        Value::String(r) => Some(r.as_bytes().to_vec()),
        Value::Integer(i) => Some(i.to_string().into_bytes()),
        Value::Number(_) => Some(lua.coerce_string(repl.clone())?.map(|s| s.as_bytes().to_vec()).unwrap_or_default()),
        _ => None,
    };
    let max_n = max_n.unwrap_or(src.len() as i64 + 1);
    let (anchor, p0) = if pat.first() == Some(&b'^') { (true, 1) } else { (false, 0) };
    let mut m = Matcher::new(&src, &pat, deadline);
    let mut out: Vec<u8> = Vec::new();
    let mut s1 = 0;
    let mut last: Option<usize> = None;
    let mut n: i64 = 0;
    while n < max_n {
        m.reset();
        match m.do_match(s1, p0)? {
            Some(e) if Some(e) != last => {
                n += 1;
                add_value(lua, &m, &mut out, s1, e, &repl, repl_bytes.as_deref())?;
                out_fits(lua, max_memory, &out)?;
                s1 = e;
                last = Some(e);
            }
            _ if s1 < src.len() => {
                out.push(src[s1]);
                s1 += 1;
            }
            _ => break,
        }
        if anchor {
            break;
        }
    }
    out.extend_from_slice(&src[s1.min(src.len())..]);
    out_fits(lua, max_memory, &out)?;
    Ok(MultiValue::from_iter([Value::String(lua.create_string(&out)?), Value::Integer(n)]))
}

fn add_value(lua: &Lua, m: &Matcher, out: &mut Vec<u8>, s: usize, e: usize, repl: &Value, text: Option<&[u8]>) -> mlua::Result<()> {
    if let Some(r) = text {
        let mut i = 0;
        while i < r.len() {
            let c = r[i];
            i += 1;
            if c != b'%' {
                out.push(c);
                continue;
            }
            match r.get(i) {
                Some(b'%') => out.push(b'%'),
                Some(b'0') => out.extend_from_slice(&m.src[s..e]),
                Some(d) if d.is_ascii_digit() => {
                    let v = m.capture_value(lua, usize::from(d - b'1'), s, e)?;
                    match v {
                        Value::Integer(i) => out.extend_from_slice(i.to_string().as_bytes()),
                        Value::String(st) => out.extend_from_slice(&st.as_bytes()),
                        _ => {}
                    }
                }
                _ => return Err(err("invalid use of '%' in replacement string")),
            }
            i += 1;
        }
        return Ok(());
    }
    let result: Value = match repl {
        Value::Table(t) => {
            let key = m.capture_value(lua, 0, s, e)?;
            Table::get(t, key)?
        }
        Value::Function(f) => {
            let caps = m.captures(lua, s, e, true)?;
            let r: MultiValue = Function::call(f, MultiValue::from_iter(caps))?;
            r.into_iter().next().unwrap_or(Value::Nil)
        }
        _ => unreachable!("checked by gsub"),
    };
    match result {
        Value::Nil | Value::Boolean(false) => out.extend_from_slice(&m.src[s..e]),
        Value::String(st) => out.extend_from_slice(&st.as_bytes()),
        v @ (Value::Integer(_) | Value::Number(_)) => {
            if let Some(st) = lua.coerce_string(v)? {
                out.extend_from_slice(&st.as_bytes());
            }
        }
        other => return Err(err(format!("invalid replacement value (a {})", other.type_name()))),
    }
    Ok(())
}

fn gmatch(lua: &Lua, deadline: &Deadline, args: (mlua::LuaString, mlua::LuaString, Option<i64>)) -> mlua::Result<Function> {
    let (s, p, init) = args;
    let src = s.as_bytes().to_vec();
    let pat = p.as_bytes().to_vec();
    let len = src.len();
    let start = start_index(init, len);
    let state = RefCell::new((if start > len { len + 1 } else { start }, None::<usize>));
    let deadline = deadline.clone();
    lua.create_function(move |lua, ()| {
        let mut st = state.borrow_mut();
        let mut m = Matcher::new(&src, &pat, &deadline);
        let mut s1 = st.0;
        while s1 <= len {
            m.reset();
            if let Some(e) = m.do_match(s1, 0)? {
                if Some(e) != st.1 {
                    *st = (e, Some(e));
                    return Ok(MultiValue::from_iter(m.captures(lua, s1, e, true)?));
                }
            }
            s1 += 1;
        }
        st.0 = len + 1;
        Ok(MultiValue::from_iter([Value::Nil]))
    })
}

/// Replaces `string.find`, `string.match`, `string.gmatch` and `string.gsub` in `string`.
pub fn install(lua: &Lua, string: &Table, deadline: Deadline, max_memory: Rc<Cell<usize>>) -> mlua::Result<()> {
    let d = deadline.clone();
    string.raw_set("find", lua.create_function(move |lua, a| find_aux(lua, &d, a, true))?)?;
    let d = deadline.clone();
    string.raw_set(
        "match",
        lua.create_function(move |lua, (s, p, init): (mlua::LuaString, mlua::LuaString, Option<i64>)| {
            find_aux(lua, &d, (s, p, init, Value::Nil), false)
        })?,
    )?;
    let d = deadline.clone();
    string.raw_set("gmatch", lua.create_function(move |lua, a| gmatch(lua, &d, a))?)?;
    let d = deadline;
    string.raw_set("gsub", lua.create_function(move |lua, a| gsub(lua, &d, max_memory.get(), a))?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs random patterns and subjects through Lua's own functions and these, and compares every
    /// result (or whether both fail).
    const DIFF: &str = r#"
        local seed = 12345
        local function rnd(n) seed = (seed * 1103515245 + 12345) % 2147483648; return seed % n + 1 end
        local pieces = { 'a', 'b', '.', '%a', '%d', '%s', '%W', '[ab]', '[^a]', '[a-c]', '[%a_]', '%%', '(', ')', '()',
            '*', '+', '-', '?', '^', '$', '%b()', '%f[%a]', '%1', '%2', '[%]]', 'x', '[]', '%', '[a' }
        local chars = { 'a', 'a', 'b', '(', ')', '1', ' ', 'x', '%', ']', '_' }
        local function ser(ok, ...)
            if not ok then return 'ERR' end
            local out = {}
            for i = 1, select('#', ...) do
                local v = select(i, ...)
                out[#out + 1] = type(v) .. ':' .. tostring(v)
            end
            return table.concat(out, ',')
        end
        local function collect(lib, s, p, init)
            local got = {}
            local ok, err = pcall(function()
                for a, b in lib.gmatch(s, p, init) do
                    got[#got + 1] = tostring(a) .. '|' .. tostring(b)
                    if #got > 20 then break end
                end
            end)
            return ok and table.concat(got, ';') or 'ERR'
        end
        local repls = { '<%0>', '%1-%%', '%2', 'z', '%x', function(a, b) if a == 'a' then return nil end return '[' .. tostring(a) .. ']' end,
            { a = 'A', b = false, ['('] = 3 } }
        local bad = {}
        local cases = 0
        for _ = 1, 6000 do
            local p = {}
            for i = 1, rnd(6) do p[i] = pieces[rnd(#pieces)] end
            p = table.concat(p)
            local s = {}
            for i = 1, rnd(13) - 1 do s[i] = chars[rnd(#chars)] end
            s = table.concat(s)
            local init = ({ nil, 1, 3, -2, 20, 0 })[rnd(6)]
            local repl = repls[rnd(#repls)]
            local maxn = ({ nil, 1, 2 })[rnd(3)]
            local checks = {
                { 'find', ser(pcall(orig.find, s, p, init)), ser(pcall(mine.find, s, p, init)) },
                { 'find plain', ser(pcall(orig.find, s, p, init, true)), ser(pcall(mine.find, s, p, init, true)) },
                { 'match', ser(pcall(orig.match, s, p, init)), ser(pcall(mine.match, s, p, init)) },
                { 'gsub', ser(pcall(orig.gsub, s, p, repl, maxn)), ser(pcall(mine.gsub, s, p, repl, maxn)) },
                { 'gmatch', collect(orig, s, p, init), collect(mine, s, p, init) },
            }
            for _, c in ipairs(checks) do
                cases = cases + 1
                if c[2] ~= c[3] and #bad < 10 then
                    bad[#bad + 1] = string.format('%s(%q, %q, %s): lua %s, sixm %s', c[1], s, p, tostring(init), c[2], c[3])
                end
            end
        end
        return cases, table.concat(bad, '\n')
    "#;

    #[test]
    fn matches_lua_own_pattern_functions() {
        let lua = Lua::new();
        let string: Table = lua.globals().get("string").unwrap();
        let orig = lua.create_table().unwrap();
        for f in ["find", "match", "gmatch", "gsub"] {
            orig.set(f, string.get::<Value>(f).unwrap()).unwrap();
        }
        let mine = lua.create_table().unwrap();
        install(&lua, &mine, Rc::new(Cell::new(None)), Rc::new(Cell::new(usize::MAX))).unwrap();
        lua.globals().set("orig", orig).unwrap();
        lua.globals().set("mine", mine).unwrap();
        let (cases, bad): (i64, String) = lua.load(DIFF).eval().unwrap();
        assert!(cases >= 30_000);
        assert!(bad.is_empty(), "differences:\n{bad}");
    }

    #[test]
    fn gsub_results_stay_within_the_memory_limit() {
        // The result is built outside the Lua heap, so the cap must stop it before it grows.
        let lua = Lua::new();
        let mine = lua.create_table().unwrap();
        let cap = lua.used_memory() + 64 * 1024;
        install(&lua, &mine, Rc::new(Cell::new(None)), Rc::new(Cell::new(cap))).unwrap();
        lua.globals().set("mine", mine).unwrap();
        let e = lua.load("mine.gsub(string.rep('a', 1000), '.', string.rep('x', 1000))").exec().unwrap_err();
        assert!(e.to_string().contains("not enough memory"), "{e}");
        let (s, n): (String, i64) = lua.load("return mine.gsub(string.rep('a', 100), '.', 'xx')").eval().unwrap();
        assert_eq!((s.len(), n), (200, 100));
    }

    #[test]
    fn errors_read_like_lua() {
        let lua = Lua::new();
        let mine = lua.create_table().unwrap();
        install(&lua, &mine, Rc::new(Cell::new(None)), Rc::new(Cell::new(usize::MAX))).unwrap();
        lua.globals().set("mine", mine).unwrap();
        for (code, want) in [
            ("mine.find('a', '%')", "malformed pattern (ends with '%')"),
            ("mine.find('a', '[a')", "malformed pattern (missing ']')"),
            ("mine.find('a', '(a')", "unfinished capture"),
            ("mine.find('a', '.)')", "invalid pattern capture"),
            ("mine.find('a', '%1')", "invalid capture index %1"),
            ("mine.find('a', '%fa')", "missing '[' after '%f' in pattern"),
            ("mine.find('a', '%b')", "missing arguments to '%b'"),
            ("mine.gsub('a', 'a', '%z')", "invalid use of '%' in replacement string"),
            ("mine.gsub('a', 'a', function() return {} end)", "invalid replacement value (a table)"),
            ("mine.find(string.rep('a', 300), string.rep('(a)', 33))", "too many captures"),
            ("mine.find(string.rep('a', 300), string.rep('a?', 250))", "pattern too complex"),
        ] {
            let e = match lua.load(code).exec() {
                Ok(()) => panic!("{code} worked"),
                Err(e) => e.to_string(),
            };
            assert!(e.contains(want), "{code}: {e}");
        }
    }
}
