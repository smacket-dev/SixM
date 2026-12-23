//! SixM's JavaScript runtime for resources: `server_scripts`, `client_scripts` and `shared_scripts` ending in
//! `.js`, beside Lua.
//!
//! [`JsRuntime`] plugs into the shared script engine ([`sixm_lua_core::Engine`]) as its
//! [`Foreign`] runtime, so JavaScript and Lua share one registry: an event triggered in either language
//! reaches handlers in both, exports call across languages, commands and state bag handlers work the same.
//! The script API follows FiveM's public
//! [JavaScript scripting manual](https://docs.fivem.net/docs/scripting-manual/runtimes/javascript/) and its
//! server and client function lists; it was written from those pages only. Natives are the resource's own
//! Lua-side natives, forwarded (see `prelude.js`), so both languages behave the same and a native added for
//! Lua reaches JavaScript too. See `docs/sixm/scripting.md#javascript`.
//!
//! The engine is QuickJS-ng through `rquickjs` (both MIT). Isolation matches Lua's:
//!
//! - Every resource gets its own QuickJS runtime and context: globals are shared by a resource's
//!   JavaScript files and by nothing else. Stopping the resource drops both, with every handler, timer
//!   and export it made.
//! - There is no `require`, module loader, file, process or network access: only the ECMAScript
//!   built-ins and the SixM API.
//! - Each resource's JavaScript heap may hold at most the resource's memory limit (apart from its Lua side).
//! - Each entry (a script file, a timer, a handler, an export call, the promise jobs it queues) may run
//!   for [`Limits::call`] ([`Limits::start`] for files). Past that QuickJS raises an error that
//!   `try`/`catch` cannot catch, so a runaway loop ends without stopping the host.
//! - Errors are logged with the resource's name and never reach other resources.
//! - Values passed to other resources, to Lua or to natives are copied ([`ScriptValue`]).

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::ptr::NonNull;
use std::rc::Rc;
use std::time::{Duration, Instant};

use rquickjs::allocator::{Allocator, RustAllocator};
use rquickjs::context::EvalOptions;
use rquickjs::function::{Opt, Rest};
use rquickjs::{qjs, Array, Context, Ctx, Function, Object, Persistent, Runtime, Value};
use sixm_lua_core::{ConnectingAction, ConnectingScope, Foreign, Host, Limits, ScriptValue, Side, Source, MAX_DEPTH, MAX_ENTRIES};

const PRELUDE: &str = include_str!("prelude.js");
const BUDGET_ERROR: &str = "script ran past its time budget and was stopped (await Wait in long loops)";
/// Most bytes of C stack one resource's JavaScript may use, nested calls included.
const STACK: usize = 512 * 1024;

/// The JavaScript heap's allocator: Rust's, counted, refusing past the resource's memory limit. Counting
/// here (rather than QuickJS's own limit) tells an out-of-memory error apart from a script throwing `null`.
struct Limited {
    used: Rc<Cell<usize>>,
    limit: Rc<Cell<usize>>,
    /// Set when an allocation was refused.
    oom: Rc<Cell<bool>>,
}

impl Limited {
    fn fits(&self, add: usize, free: usize) -> bool {
        let ok = self.used.get().saturating_sub(free).saturating_add(add) <= self.limit.get();
        if !ok {
            self.oom.set(true);
        }
        ok
    }
}

// SAFETY: every pointer comes from `RustAllocator`, which meets the trait's contract; this only refuses
// some requests (returning null, which the contract allows) and counts sizes.
unsafe impl Allocator for Limited {
    fn alloc(&mut self, size: usize) -> *mut u8 {
        if !self.fits(size, 0) {
            return std::ptr::null_mut();
        }
        let p = RustAllocator.alloc(size);
        if !p.is_null() {
            // SAFETY: `p` was just allocated by RustAllocator.
            self.used.set(self.used.get() + unsafe { RustAllocator::usable_size(p) });
        }
        p
    }

    fn calloc(&mut self, count: usize, size: usize) -> *mut u8 {
        let Some(total) = count.checked_mul(size) else { return std::ptr::null_mut() };
        if !self.fits(total, 0) {
            return std::ptr::null_mut();
        }
        let p = RustAllocator.calloc(count, size);
        if !p.is_null() {
            // SAFETY: `p` was just allocated by RustAllocator.
            self.used.set(self.used.get() + unsafe { RustAllocator::usable_size(p) });
        }
        p
    }

    unsafe fn dealloc(&mut self, ptr: *mut u8) {
        if ptr.is_null() {
            return;
        }
        // SAFETY: the caller passes a pointer this allocator (RustAllocator underneath) returned.
        unsafe {
            self.used.set(self.used.get().saturating_sub(RustAllocator::usable_size(ptr)));
            RustAllocator.dealloc(ptr);
        }
    }

    unsafe fn realloc(&mut self, ptr: *mut u8, new_size: usize) -> *mut u8 {
        if ptr.is_null() {
            return self.alloc(new_size);
        }
        // SAFETY: the caller passes a pointer this allocator (RustAllocator underneath) returned.
        unsafe {
            let old = RustAllocator::usable_size(ptr);
            if new_size > old && !self.fits(new_size, old) {
                return std::ptr::null_mut();
            }
            let p = RustAllocator.realloc(ptr, new_size);
            if !p.is_null() {
                self.used.set(self.used.get().saturating_sub(old) + RustAllocator::usable_size(p));
            }
            p
        }
    }

    unsafe fn usable_size(ptr: *mut u8) -> usize {
        // SAFETY: as for RustAllocator, whose allocations these are.
        unsafe { RustAllocator::usable_size(ptr) }
    }
}

/// A timer: `setTimeout`, `setInterval`, `setImmediate` or `setTick`.
struct Timer {
    wake: u64,
    /// Interval in milliseconds for repeating timers.
    every: Option<u64>,
}

/// One running resource's JavaScript.
struct JsRes {
    name: String,
    host: Host,
    limits: Limits,
    /// Handlers, exports, commands and state bag handlers, by the engine's ids.
    funcs: RefCell<HashMap<u64, Persistent<Function<'static>>>>,
    /// Timer callbacks, by timer id.
    timer_funcs: RefCell<HashMap<u64, Persistent<Function<'static>>>>,
    timers: RefCell<BTreeMap<u64, Timer>>,
    next_timer: Cell<u64>,
    deadline: Rc<Cell<Option<Instant>>>,
    tripped: Rc<Cell<bool>>,
    overruns: Rc<Cell<u64>>,
    /// Bytes the heap holds, and whether an allocation was refused since the outermost entry began.
    heap: Rc<Cell<usize>>,
    oom: Rc<Cell<bool>>,
    /// What the heap held after its last forced collection.
    after_gc: Cell<usize>,
    /// The most bytes the heap may hold.
    memory: Rc<Cell<usize>>,
    /// Connection callbacks may run synchronously or in existing timer bodies, not Promise jobs.
    draining_jobs: Rc<Cell<bool>>,
    /// The context while code of this resource runs, so calls that come back into it (an event it
    /// triggers and also handles, a Lua export that calls one of its exports) reuse the lock.
    active: Cell<Option<NonNull<qjs::JSContext>>>,
    // Last, in this order: everything above refers into them.
    context: Context,
    runtime: Runtime,
}

/// Clears [`JsRes::active`] when the outermost entry ends, even on a panic.
struct Inactive<'a>(&'a Cell<Option<NonNull<qjs::JSContext>>>);

impl Drop for Inactive<'_> {
    fn drop(&mut self) {
        self.0.set(None);
    }
}

struct RestoreJobPhase<'a>(&'a Cell<bool>, bool);

impl Drop for RestoreJobPhase<'_> {
    fn drop(&mut self) {
        self.0.set(self.1);
    }
}

impl JsRes {
    /// Runs `f` in this resource's context with `budget` if nothing of it runs yet, then the promise
    /// jobs it queued.
    fn run<R>(&self, budget: Duration, f: impl for<'js> FnOnce(&Ctx<'js>) -> R) -> Result<R, String> {
        let _entered = self.host.enter(&self.name, budget)?;
        let outer = self.deadline.get().is_none();
        if outer {
            self.deadline.set(Some(Instant::now() + budget));
            self.tripped.set(false);
            self.oom.set(false);
        }
        let out = match self.active.get() {
            Some(raw) => {
                // SAFETY: `active` is only set while an outer `Context::with` of this resource is on this
                // thread's stack (below this frame), which holds the runtime's lock for as long as this
                // `Ctx` lives; the `Ctx` does not escape `f`. The engine and its runtimes are `!Send`.
                let ctx = unsafe { Ctx::from_raw(raw) };
                f(&ctx)
            }
            None => self.context.with(|ctx| {
                self.active.set(Some(ctx.as_raw()));
                let _inactive = Inactive(&self.active);
                let r = f(&ctx);
                // Promise reactions queued by this entry run now, on the same budget.
                let _restore_jobs = RestoreJobPhase(&self.draining_jobs, self.draining_jobs.replace(true));
                self.host.run_post_callback_jobs(|| {
                    while let Err(e) = ctx.drain_jobs() {
                        let text = match e.into_value(&ctx) {
                            Ok(v) => self.describe_value(&v),
                            Err(e) => e.to_string(),
                        };
                        self.host.log(&self.name, true, format!("promise job: {text}"));
                    }
                });
                r
            }),
        };
        if outer {
            self.deadline.set(None);
            self.collect_when_nearly_full();
        }
        Ok(out)
    }

    /// QuickJS looks for cyclic garbage only once the heap is half again as large as after the last time. With
    /// much in use that is past the limit, and allocations would fail with garbage left to free.
    fn collect_when_nearly_full(&self) {
        let (held, limit) = (self.heap.get(), self.memory.get());
        if self.oom.get() || (held >= limit / 4 * 3 && held.saturating_sub(self.after_gc.get()) >= limit / 16) {
            self.runtime.run_gc();
            self.after_gc.set(self.heap.get());
        }
    }

    /// The text of a thrown value: an error's message and stack, or the value.
    fn describe_value(&self, v: &Value) -> String {
        if self.tripped.get() {
            return BUDGET_ERROR.to_string();
        }
        if self.oom.get() && ran_out(v) {
            // QuickJS doesn't let scripts catch this one, so it always gets here.
            self.host.memory_refused(&self.name);
            return format!("out of memory (a resource's JavaScript may hold {} MiB)", self.memory.get() / (1024 * 1024));
        }
        if let Some(o) = v.as_object() {
            let message: Option<String> = o.get("message").ok();
            let name: Option<String> = o.get("name").ok();
            let stack: Option<String> = o.get("stack").ok();
            if let Some(m) = message {
                let mut s = match name {
                    Some(n) if !n.is_empty() => format!("{n}: {m}"),
                    _ => m,
                };
                if let Some(st) = stack.filter(|s| !s.trim().is_empty()) {
                    s.push('\n');
                    s.push_str(st.trim_end());
                }
                return s;
            }
        }
        show(v)
    }

    fn describe(&self, ctx: &Ctx, e: rquickjs::Error) -> String {
        match e {
            rquickjs::Error::Exception => {
                let v = ctx.catch();
                self.describe_value(&v)
            }
            other if self.tripped.get() => format!("{BUDGET_ERROR} ({other})"),
            other => other.to_string(),
        }
    }

    /// Restores a stored function (and keeps it stored).
    fn func<'js>(map: &RefCell<HashMap<u64, Persistent<Function<'static>>>>, ctx: &Ctx<'js>, id: u64) -> Option<Function<'js>> {
        let p = map.borrow_mut().remove(&id)?;
        let f = p.restore(ctx).ok()?;
        map.borrow_mut().insert(id, Persistent::save(ctx, f.clone()));
        Some(f)
    }

    /// Calls a stored function with copied arguments; `source` is set for the call.
    fn call(&self, id: u64, args: Vec<ScriptValue>, source: Source, budget: Duration) -> Result<Vec<ScriptValue>, String> {
        self.run(budget, |ctx| {
            let f = Self::func(&self.funcs, ctx, id).ok_or("it was removed")?;
            let vals = args.iter().map(|a| to_js(ctx, a)).collect::<rquickjs::Result<Vec<_>>>().map_err(|e| self.describe(ctx, e))?;
            let g = ctx.globals();
            let before: Option<Value> = match source {
                Source::None => None,
                _ => g.get("source").ok(),
            };
            match source {
                Source::None => {}
                Source::Local => {
                    let _ = g.set("source", "");
                }
                Source::Remote(id) => {
                    let _ = g.set("source", id);
                }
            }
            let r: rquickjs::Result<Value> = f.call((Rest(vals),));
            if let Some(b) = before {
                // FiveM: `source` is only valid for the initial (synchronous) part of a handler.
                let _ = g.set("source", b);
            }
            let v = r.map_err(|e| self.describe(ctx, e))?;
            if v.is_promise() {
                return Err("it returned a Promise; exports and handlers called from other resources must return a value".into());
            }
            if v.is_undefined() {
                return Ok(Vec::new());
            }
            Ok(vec![from_js(&v)?])
        })?
    }
}

/// Whether a thrown value is QuickJS's out of memory error. It throws null when it can't even make that.
fn ran_out(v: &Value) -> bool {
    match v.as_object() {
        Some(o) => o.get::<_, String>("message").is_ok_and(|m| m.contains("out of memory")),
        None => v.is_null(),
    }
}

impl Drop for JsRes {
    fn drop(&mut self) {
        // Free every stored function before the context and runtime go.
        let funcs = std::mem::take(&mut *self.funcs.borrow_mut());
        let timers = std::mem::take(&mut *self.timer_funcs.borrow_mut());
        drop(funcs);
        drop(timers);
        self.runtime.run_gc();
    }
}

struct Inner {
    limits: Limits,
    side: Side,
    resources: RefCell<BTreeMap<String, Rc<JsRes>>>,
}

impl Inner {
    fn get(&self, name: &str) -> Option<Rc<JsRes>> {
        self.resources.borrow().get(name).cloned()
    }
}

/// SixM's JavaScript runtime, for [`sixm_lua_core::Engine::set_foreign`]. One per engine.
#[derive(Clone)]
pub struct JsRuntime {
    inner: Rc<Inner>,
}

impl JsRuntime {
    pub fn new(limits: Limits, side: Side) -> Self {
        Self { inner: Rc::new(Inner { limits, side, resources: RefCell::default() }) }
    }

    /// Makes a JavaScript runtime and installs it in `engine`.
    pub fn install(engine: &mut sixm_lua_core::Engine) -> Self {
        let rt = Self::new(engine.limits(), engine.side());
        engine.set_foreign(Rc::new(rt.clone()));
        rt
    }

    /// Resources with a JavaScript context.
    pub fn resources(&self) -> Vec<String> {
        self.inner.resources.borrow().keys().cloned().collect()
    }
}

/// The text of a value, as `String(v)`.
fn show(v: &Value) -> String {
    if let Some(s) = v.as_string() {
        return s.to_string().unwrap_or_default();
    }
    let ctx = v.ctx().clone();
    let f: rquickjs::Result<Function> = ctx.globals().get("String");
    f.and_then(|f| f.call::<_, String>((v.clone(),))).unwrap_or_else(|_| format!("<{}>", v.type_name()))
}

fn err_js(ctx: &Ctx, msg: impl AsRef<str>) -> rquickjs::Error {
    rquickjs::Exception::throw_message(ctx, msg.as_ref())
}

/// Makes a copied value in a JavaScript context. Tables keyed exactly 1..n (and empty tables) become
/// arrays; other tables become objects with string keys. nil is `null`.
fn to_js<'js>(ctx: &Ctx<'js>, v: &ScriptValue) -> rquickjs::Result<Value<'js>> {
    to_js_with(ctx, v, false)
}

/// Like [`to_js`]; with `vectors`, a table holding only numbers `x`, `y` (and `z`, `w`) becomes an
/// array, as FiveM's JavaScript natives return vectors.
fn to_js_with<'js>(ctx: &Ctx<'js>, v: &ScriptValue, vectors: bool) -> rquickjs::Result<Value<'js>> {
    Ok(match v {
        ScriptValue::Nil => Value::new_null(ctx.clone()),
        ScriptValue::Bool(b) => Value::new_bool(ctx.clone(), *b),
        ScriptValue::Int(i) => match i32::try_from(*i) {
            Ok(i) => Value::new_int(ctx.clone(), i),
            Err(_) => Value::new_float(ctx.clone(), *i as f64),
        },
        ScriptValue::Num(n) => Value::new_float(ctx.clone(), *n),
        ScriptValue::Str(s) => rquickjs::String::from_str(ctx.clone(), &String::from_utf8_lossy(s))?.into_value(),
        ScriptValue::Table(items) => {
            if vectors {
                if let Some(v) = vector(items) {
                    let a = Array::new(ctx.clone())?;
                    for (i, c) in v.into_iter().enumerate() {
                        a.set(i, c)?;
                    }
                    return Ok(a.into_value());
                }
            }
            let n = items.len();
            let mut slots: Vec<Option<&ScriptValue>> = vec![None; n];
            let is_array = items.iter().all(|(k, val)| match k {
                ScriptValue::Int(i) if *i >= 1 && (*i as usize) <= n && slots[*i as usize - 1].is_none() => {
                    slots[*i as usize - 1] = Some(val);
                    true
                }
                _ => false,
            });
            if is_array {
                let a = Array::new(ctx.clone())?;
                for (i, s) in slots.into_iter().enumerate() {
                    a.set(i, to_js_with(ctx, s.expect("every slot filled"), vectors)?)?;
                }
                a.into_value()
            } else {
                let o = Object::new(ctx.clone())?;
                for (k, val) in items {
                    let key = match k {
                        ScriptValue::Str(s) => String::from_utf8_lossy(s).into_owned(),
                        ScriptValue::Int(i) => i.to_string(),
                        ScriptValue::Num(f) => f.to_string(),
                        ScriptValue::Bool(b) => b.to_string(),
                        ScriptValue::Nil | ScriptValue::Table(_) => continue,
                    };
                    o.set(key, to_js_with(ctx, val, vectors)?)?;
                }
                o.into_value()
            }
        }
    })
}

/// The components of a Lua vector copied as a table: only number keys `x`, `y`, optionally `z`, `w`.
fn vector(items: &[(ScriptValue, ScriptValue)]) -> Option<Vec<f64>> {
    const NAMES: [&str; 4] = ["x", "y", "z", "w"];
    let n = items.len();
    if !(2..=4).contains(&n) {
        return None;
    }
    let mut out = vec![None; n];
    for (k, v) in items {
        let i = NAMES[..n].iter().position(|name| k.as_str() == Some(name))?;
        out[i] = Some(match v {
            ScriptValue::Num(f) => *f,
            ScriptValue::Int(i) => *i as f64,
            _ => return None,
        });
    }
    out.into_iter().collect()
}

/// Copies a JavaScript value out. `undefined` and `null` are nil; whole numbers that fit exactly are
/// integers; arrays become tables keyed 1..n (holes left by null and undefined); plain objects become
/// tables with string keys. Functions, promises and symbols can't cross.
fn from_js(v: &Value) -> Result<ScriptValue, String> {
    let mut budget = MAX_ENTRIES;
    copy_out(v, 0, &mut budget)
}

fn copy_out(v: &Value, depth: usize, budget: &mut usize) -> Result<ScriptValue, String> {
    if v.is_undefined() || v.is_null() {
        return Ok(ScriptValue::Nil);
    }
    if let Some(b) = v.as_bool() {
        return Ok(ScriptValue::Bool(b));
    }
    if let Some(i) = v.as_int() {
        return Ok(ScriptValue::Int(i64::from(i)));
    }
    if let Some(f) = v.as_float() {
        // 2^53: past it, not every whole number is exact.
        return Ok(if f.fract() == 0.0 && f.abs() < 9_007_199_254_740_992.0 { ScriptValue::Int(f as i64) } else { ScriptValue::Num(f) });
    }
    if let Some(s) = v.as_string() {
        return Ok(ScriptValue::Str(s.to_string().map_err(|e| e.to_string())?.into_bytes()));
    }
    if v.is_function() || v.is_promise() || v.is_symbol() || v.is_big_int() {
        let what = if v.is_promise() { "a Promise (await it first)" } else { v.type_name() };
        return Err(format!(
            "{what} can't be passed to another resource (only null, booleans, numbers, strings, arrays and objects can)"
        ));
    }
    if depth >= MAX_DEPTH {
        return Err(format!("values nest deeper than {MAX_DEPTH} levels (or refer to themselves)"));
    }
    fn take(budget: &mut usize) -> Result<(), String> {
        if *budget == 0 {
            return Err(format!("values hold more than {MAX_ENTRIES} entries in all"));
        }
        *budget -= 1;
        Ok(())
    }
    if let Some(a) = v.as_array() {
        let mut items = Vec::new();
        for (i, x) in a.iter::<Value>().enumerate() {
            let x = x.map_err(|e| e.to_string())?;
            take(budget)?;
            let c = copy_out(&x, depth + 1, budget)?;
            if c != ScriptValue::Nil {
                items.push((ScriptValue::Int(i as i64 + 1), c));
            }
        }
        return Ok(ScriptValue::Table(items));
    }
    if let Some(o) = v.as_object() {
        let mut items = Vec::new();
        for pair in o.props::<String, Value>() {
            let (k, x) = pair.map_err(|e| e.to_string())?;
            take(budget)?;
            let c = copy_out(&x, depth + 1, budget)?;
            if c != ScriptValue::Nil {
                items.push((ScriptValue::str(&k), c));
            }
        }
        return Ok(ScriptValue::Table(items));
    }
    Err(format!("a {} can't be passed to another resource", v.type_name()))
}

fn copy_args(args: &[Value]) -> Result<Vec<ScriptValue>, String> {
    args.iter().enumerate().map(|(i, v)| from_js(v).map_err(|e| format!("argument {}: {e}", i + 1))).collect()
}

fn results<'js>(ctx: &Ctx<'js>, vals: Vec<ScriptValue>, vectors: bool) -> rquickjs::Result<Array<'js>> {
    let a = Array::new(ctx.clone())?;
    for (i, v) in vals.iter().enumerate() {
        a.set(i, to_js_with(ctx, v, vectors)?)?;
    }
    Ok(a)
}

/// The prelude's native functions for one resource. They hold the resource weakly: a function kept past
/// a stop fails with an error.
fn natives<'js>(ctx: &Ctx<'js>, me: &Rc<JsRes>, side: Side) -> rquickjs::Result<Object<'js>> {
    let n = Object::new(ctx.clone())?;
    n.set("side", match side {
        Side::Server => "server",
        Side::Client => "client",
    })?;
    let weak = Rc::downgrade(me);
    let get = move |ctx: &Ctx| -> rquickjs::Result<Rc<JsRes>> { weak.upgrade().ok_or_else(|| err_js(ctx, "this resource has stopped")) };
    let fail = |ctx: &Ctx, e: String| err_js(ctx, e);

    let g = get.clone();
    n.set("log", Function::new(ctx.clone(), move |ctx: Ctx<'js>, text: String, error: Option<bool>| -> rquickjs::Result<()> {
        let r = g(&ctx)?;
        r.host.log(&r.name, error.unwrap_or(false), text.trim_end_matches('\n'));
        Ok(())
    })?)?;

    let g = get.clone();
    n.set("schedule", Function::new(ctx.clone(), move |ctx: Ctx<'js>, f: Function<'js>, ms: f64, repeat: bool| -> rquickjs::Result<u64> {
        let r = g(&ctx)?;
        if r.timers.borrow().len() >= r.limits.threads {
            return Err(fail(&ctx, format!("more than {} timers are waiting", r.limits.threads)));
        }
        let ms = if ms.is_finite() && ms > 0.0 { ms as u64 } else { 0 };
        let id = r.next_timer.get() + 1;
        r.next_timer.set(id);
        r.timer_funcs.borrow_mut().insert(id, Persistent::save(&ctx, f));
        r.timers.borrow_mut().insert(id, Timer { wake: r.host.now().saturating_add(ms), every: repeat.then_some(ms) });
        Ok(id)
    })?)?;

    let g = get.clone();
    n.set("unschedule", Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: f64| -> rquickjs::Result<()> {
        let r = g(&ctx)?;
        if id.is_finite() && id >= 0.0 {
            let id = id as u64;
            r.timers.borrow_mut().remove(&id);
            r.timer_funcs.borrow_mut().remove(&id);
        }
        Ok(())
    })?)?;

    // Stores `f` under a new engine id from `register`.
    fn keep<'js>(ctx: &Ctx<'js>, r: &JsRes, f: Function<'js>, id: Result<u64, String>) -> rquickjs::Result<u64> {
        let id = id.map_err(|e| err_js(ctx, e))?;
        r.funcs.borrow_mut().insert(id, Persistent::save(ctx, f));
        Ok(id)
    }

    let g = get.clone();
    n.set("on", Function::new(ctx.clone(), move |ctx: Ctx<'js>, event: String, f: Function<'js>| -> rquickjs::Result<u64> {
        let r = g(&ctx)?;
        keep(&ctx, &r, f, r.host.add_handler(&r.name, &event))
    })?)?;

    if side == Side::Server {
        let g = get.clone();
        n.set("on_connecting", Function::new(ctx.clone(), move |ctx: Ctx<'js>, f: Function<'js>| -> rquickjs::Result<u64> {
            let r = g(&ctx)?;
            keep(&ctx, &r, f, r.host.add_connecting_handler(&r.name))
        })?)?;
    }

    let g = get.clone();
    n.set("off", Function::new(ctx.clone(), move |ctx: Ctx<'js>, id: f64| -> rquickjs::Result<()> {
        let r = g(&ctx)?;
        if id.is_finite() && id >= 0.0 {
            r.host.remove(&r.name, id as u64);
            r.funcs.borrow_mut().remove(&(id as u64));
        }
        Ok(())
    })?)?;

    let g = get.clone();
    n.set("register_net", Function::new(ctx.clone(), move |ctx: Ctx<'js>, event: String| -> rquickjs::Result<()> {
        let r = g(&ctx)?;
        r.host.register_net(&r.name, &event).map_err(|e| fail(&ctx, e))
    })?)?;

    let g = get.clone();
    n.set("emit", Function::new(ctx.clone(), move |ctx: Ctx<'js>, event: String, args: Rest<Value<'js>>| -> rquickjs::Result<()> {
        let r = g(&ctx)?;
        let copied = copy_args(&args.0).map_err(|e| fail(&ctx, format!("emit {event}: {e}")))?;
        r.host.trigger(&event, copied).map_err(|e| fail(&ctx, format!("emit {event}: {e}")))
    })?)?;

    let g = get.clone();
    n.set("export", Function::new(ctx.clone(), move |ctx: Ctx<'js>, name: String, f: Function<'js>| -> rquickjs::Result<()> {
        let r = g(&ctx)?;
        keep(&ctx, &r, f, r.host.export(&r.name, &name)).map(|_| ())
    })?)?;

    let g = get.clone();
    n.set("call_export", Function::new(ctx.clone(), move |ctx: Ctx<'js>, target: String, name: String, args: Rest<Value<'js>>| -> rquickjs::Result<Array<'js>> {
        let r = g(&ctx)?;
        let copied = copy_args(&args.0).map_err(|e| fail(&ctx, format!("export {target}.{name}: {e}")))?;
        let out = r.host.call_export(&target, &name, copied).map_err(|e| fail(&ctx, e))?;
        results(&ctx, out, false)
    })?)?;

    let g = get.clone();
    n.set("register_command", Function::new(ctx.clone(), move |ctx: Ctx<'js>, name: String, f: Function<'js>, restricted: bool| -> rquickjs::Result<()> {
        let r = g(&ctx)?;
        keep(&ctx, &r, f, r.host.register_command(&r.name, &name, restricted)).map(|_| ())
    })?)?;

    let g = get.clone();
    n.set("state_get", Function::new(ctx.clone(), move |ctx: Ctx<'js>, bag: String, key: String| -> rquickjs::Result<Value<'js>> {
        let r = g(&ctx)?;
        match r.host.state_get(&bag, &key) {
            Some(v) => to_js(&ctx, &v),
            None => Ok(Value::new_undefined(ctx.clone())),
        }
    })?)?;

    let g = get.clone();
    n.set("state_set", Function::new(ctx.clone(), move |ctx: Ctx<'js>, bag: String, key: String, value: Value<'js>, replicated: bool| -> rquickjs::Result<()> {
        let r = g(&ctx)?;
        if value.is_object() || value.is_function() {
            return Err(fail(&ctx, format!("state bag values are null, booleans, numbers or strings in SixM, not a {}", value.type_name())));
        }
        let v = from_js(&value).map_err(|e| fail(&ctx, e))?;
        let v = (v != ScriptValue::Nil).then_some(v);
        r.host.state_set(&r.name, &bag, &key, v, replicated).map_err(|e| fail(&ctx, e))
    })?)?;

    if let Some(writer) = me.host.owned_entity_state_writer(&me.name) {
        n.set("queue_owned_entity_state", Function::new(ctx.clone(), move |handle: u32, key: String, value: Value<'js>, replicated: bool| -> bool {
            // This native is private to the prelude, which also bounds the input strings
            // before their conversion/copy from QuickJS. Never traverse a caller object.
            let scalar = if value.is_null() {
                None
            } else if let Some(b) = value.as_bool() {
                Some(ScriptValue::Bool(b))
            } else if let Some(i) = value.as_int() {
                Some(ScriptValue::Int(i64::from(i)))
            } else if let Some(f) = value.as_float() {
                if f.fract() == 0.0 && f.abs() < 9_007_199_254_740_992.0 {
                    Some(ScriptValue::Int(f as i64))
                } else {
                    Some(ScriptValue::Num(f))
                }
            } else if let Some(s) = value.as_string() {
                let Ok(text) = s.to_string() else { return false };
                Some(ScriptValue::Str(text.into_bytes()))
            } else {
                return false;
            };
            writer.queue(handle, key, scalar, replicated)
        })?)?;
    }

    let g = get.clone();
    n.set("add_state_handler", Function::new(ctx.clone(), move |ctx: Ctx<'js>, key: Option<String>, bag: Option<String>, f: Function<'js>| -> rquickjs::Result<u64> {
        let r = g(&ctx)?;
        keep(&ctx, &r, f, r.host.add_state_handler(&r.name, key, bag))
    })?)?;

    let g = get.clone();
    n.set("add_convar_handler", Function::new(ctx.clone(), move |ctx: Ctx<'js>, filter: Option<String>, f: Function<'js>| -> rquickjs::Result<u64> {
        let r = g(&ctx)?;
        keep(&ctx, &r, f, r.host.add_convar_handler(&r.name, filter))
    })?)?;

    let g = get.clone();
    n.set("natives", Function::new(ctx.clone(), move |ctx: Ctx<'js>| -> rquickjs::Result<Vec<String>> {
        let r = g(&ctx)?;
        Ok(r.host.natives(&r.name))
    })?)?;

    let g = get;
    n.set("native", Function::new(ctx.clone(), move |ctx: Ctx<'js>, path: String, args: Rest<Value<'js>>| -> rquickjs::Result<Array<'js>> {
        let r = g(&ctx)?;
        let copied = copy_args(&args.0).map_err(|e| fail(&ctx, format!("{path}: {e}")))?;
        let out = r.host.call_native(&r.name, &path, copied).map_err(|e| fail(&ctx, e))?;
        results(&ctx, out, true)
    })?)?;

    Ok(n)
}

impl Foreign for JsRuntime {
    fn handles(&self, file: &str) -> bool {
        file.to_ascii_lowercase().ends_with(".js")
    }

    fn create(&self, host: Host, res: &str) -> Result<(), String> {
        let limits = self.inner.limits;
        let heap = Rc::new(Cell::new(0));
        let oom = Rc::new(Cell::new(false));
        let memory = Rc::new(Cell::new(host.memory_limit(res).unwrap_or(limits.memory)));
        let runtime = Runtime::new_with_alloc(Limited { used: heap.clone(), limit: memory.clone(), oom: oom.clone() }).map_err(|e| e.to_string())?;
        runtime.set_max_stack_size(STACK);
        let deadline: Rc<Cell<Option<Instant>>> = Rc::new(Cell::new(None));
        let tripped = Rc::new(Cell::new(false));
        let overruns = Rc::new(Cell::new(0u64));
        {
            let (d, t, o) = (deadline.clone(), tripped.clone(), overruns.clone());
            // The time budget. QuickJS asks every few thousand operations (also inside regular
            // expressions); `true` raises an error that try/catch can't catch.
            runtime.set_interrupt_handler(Some(Box::new(move || match d.get() {
                Some(at) if Instant::now() > at => {
                    if !t.get() {
                        t.set(true);
                        o.set(o.get() + 1);
                    }
                    true
                }
                _ => false,
            })));
        }
        {
            let (h, name) = (host.clone(), res.to_string());
            runtime.set_host_promise_rejection_tracker(Some(Box::new(move |_ctx, _promise, reason, handled| {
                if !handled {
                    let text = match reason.as_object().and_then(|o| o.get::<_, String>("message").ok()) {
                        Some(m) => m,
                        None => show(&reason),
                    };
                    h.log(&name, true, format!("unhandled promise rejection: {text}"));
                }
            })));
        }
        let context = Context::full(&runtime).map_err(|e| e.to_string())?;
        let r = Rc::new(JsRes {
            name: res.to_string(),
            host,
            limits,
            funcs: RefCell::default(),
            timer_funcs: RefCell::default(),
            timers: RefCell::default(),
            next_timer: Cell::new(0),
            deadline,
            tripped,
            overruns,
            heap,
            oom,
            after_gc: Cell::new(0),
            memory,
            draining_jobs: Rc::new(Cell::new(false)),
            active: Cell::new(None),
            context,
            runtime,
        });
        self.inner.resources.borrow_mut().insert(res.to_string(), r.clone());
        let side = self.inner.side;
        let setup = r.run(limits.start, |ctx| -> Result<(), String> {
            let n = natives(ctx, &r, side).map_err(|e| r.describe(ctx, e))?;
            let mut opts = EvalOptions::default();
            opts.strict = false;
            opts.filename = Some("sixm-prelude.js".into());
            let f: Function = ctx.eval_with_options(PRELUDE, opts).map_err(|e| r.describe(ctx, e))?;
            f.call::<_, ()>((n,)).map_err(|e| r.describe(ctx, e))
        });
        match setup {
            Ok(Ok(())) => Ok(()),
            Ok(Err(e)) | Err(e) => {
                self.inner.resources.borrow_mut().remove(res);
                Err(e)
            }
        }
    }

    fn run_file(&self, res: &str, file: &str, text: &[u8]) {
        let Some(r) = self.inner.get(res) else { return };
        let out = r.run(self.inner.limits.start, |ctx| {
            let mut opts = EvalOptions::default();
            opts.strict = false;
            opts.filename = Some(format!("@{res}/{file}"));
            ctx.eval_with_options::<(), _>(text.to_vec(), opts).map_err(|e| r.describe(ctx, e))
        });
        if let Err(e) | Ok(Err(e)) = out {
            r.host.log(res, true, format!("{file}: {e}"));
        }
    }

    fn call(&self, res: &str, func: u64, args: Vec<ScriptValue>, source: Source, what: &str) {
        let Some(r) = self.inner.get(res) else { return };
        if let Err(e) = r.call(func, args, source, self.inner.limits.call) {
            // A handler that returns a promise is fine; only callers that need a value care.
            if !e.starts_with("it returned a Promise") {
                r.host.log(res, true, format!("{what}: {e}"));
            }
        }
    }

    fn call_connecting(&self, res: &str, func: u64, temp: u32, name: &str, scope: ConnectingScope) -> Result<(), String> {
        if self.inner.side != Side::Server { return Err("playerConnecting is server-only".into()); }
        let r = self.inner.get(res).ok_or("its resource stopped")?;
        r.run(r.limits.call, |ctx| {
            let result = (|| {
                let f = JsRes::func(&r.funcs, ctx, func).ok_or("it was removed")?;
                let jobs = r.draining_jobs.clone();
                let bound = scope.clone();
                let act = move |ctx: &Ctx, action| {
                    if jobs.get() { return Ok(()); }
                    bound.apply(action).map_err(|e| err_js(ctx, e))
                };
                let deferrals = Object::new(ctx.clone()).map_err(|e| r.describe(ctx, e))?;
                let apply = act.clone();
                let defer = Function::new(ctx.clone(), move |ctx: Ctx| apply(&ctx, ConnectingAction::Defer))
                    .map_err(|e| r.describe(ctx, e))?;
                deferrals.set("defer", defer).map_err(|e| r.describe(ctx, e))?;
                let apply = act.clone();
                let update = Function::new(ctx.clone(), move |ctx: Ctx, text: String| apply(&ctx, ConnectingAction::Update(text)))
                    .map_err(|e| r.describe(ctx, e))?;
                deferrals.set("update", update).map_err(|e| r.describe(ctx, e))?;
                let apply = act.clone();
                let done = Function::new(ctx.clone(), move |ctx: Ctx, reason: Opt<Option<String>>| apply(&ctx, ConnectingAction::Done(reason.0.flatten())))
                    .map_err(|e| r.describe(ctx, e))?;
                deferrals.set("done", done).map_err(|e| r.describe(ctx, e))?;
                let apply = act.clone();
                let handover = Function::new(ctx.clone(), move |ctx: Ctx, data: Value| {
                    let copied = from_js(&data).map_err(|e| err_js(&ctx, format!("deferrals.handover: {e}")))?;
                    let ScriptValue::Table(pairs) = copied else {
                        return Err(err_js(&ctx, "deferrals.handover needs an object or array"));
                    };
                    apply(&ctx, ConnectingAction::Handover(pairs))
                }).map_err(|e| r.describe(ctx, e))?;
                deferrals.set("handover", handover).map_err(|e| r.describe(ctx, e))?;
                let kick = Function::new(ctx.clone(), move |ctx: Ctx, text: String| act(&ctx, ConnectingAction::KickReason(text)))
                    .map_err(|e| r.describe(ctx, e))?;
                let globals = ctx.globals();
                let before: Value = globals.get("source").map_err(|e| r.describe(ctx, e))?;
                globals.set("source", temp).map_err(|e| r.describe(ctx, e))?;
                let result = f.call::<_, Value>((name, kick, deferrals));
                let _ = globals.set("source", before);
                let value = result.map_err(|e| r.describe(ctx, e))?;
                if r.tripped.get() { return Err(BUDGET_ERROR.to_owned()); }
                if value.is_promise() {
                    return Err("playerConnecting callbacks must return synchronously; use an ordinary timer after defer()".into());
                }
                Ok(())
            })();
            // A returned Promise may already have jobs queued. Revoke before run() drains them.
            if result.is_err() { scope.revoke(); }
            result
        })?
    }

    fn call_export(&self, res: &str, func: u64, args: Vec<ScriptValue>) -> Result<Vec<ScriptValue>, String> {
        let r = self.inner.get(res).ok_or("its resource stopped")?;
        r.call(func, args, Source::None, self.inner.limits.call)
    }

    fn tick(&self, now: u64) {
        let all: Vec<Rc<JsRes>> = self.inner.resources.borrow().values().cloned().collect();
        for r in all {
            let mut due: Vec<(u64, u64)> = r.timers.borrow().iter().filter(|(_, t)| t.wake <= now).map(|(id, t)| (t.wake, *id)).collect();
            due.sort_unstable();
            for (i, (_, id)) in due.into_iter().enumerate() {
                if self.inner.get(&r.name).is_none_or(|x| !Rc::ptr_eq(&x, &r)) {
                    break;
                }
                // The rest stay due and run next tick, the longest waiting first. One always runs, so
                // the resource's Lua can't use up every tick.
                if i > 0 && r.host.tick_spent(&r.name) {
                    break;
                }
                // Cleared by an earlier timer of this pass?
                let every = match r.timers.borrow_mut().get_mut(&id) {
                    Some(t) => {
                        if let Some(ms) = t.every {
                            // Runs again on a later tick, never twice in one.
                            t.wake = now.saturating_add(ms.max(1));
                        }
                        t.every
                    }
                    None => continue,
                };
                if every.is_none() {
                    r.timers.borrow_mut().remove(&id);
                }
                let out = r.run(self.inner.limits.call, |ctx| {
                    let f = JsRes::func(&r.timer_funcs, ctx, id);
                    if every.is_none() {
                        r.timer_funcs.borrow_mut().remove(&id);
                    }
                    let Some(f) = f else { return Ok(()) };
                    f.call::<_, Value>(()).map(|_| ()).map_err(|e| r.describe(ctx, e))
                });
                if let Err(e) | Ok(Err(e)) = out {
                    r.host.log(&r.name, true, format!("timer: {e}"));
                }
            }
        }
    }

    fn stop(&self, res: &str) {
        // If code of the resource is running (it is stopping itself), the last reference goes when it returns.
        self.inner.resources.borrow_mut().remove(res);
    }

    fn collect(&self, res: &str, start: bool) -> bool {
        if let Some(r) = self.inner.get(res).filter(|r| start && r.active.get().is_none()) {
            r.runtime.run_gc();
        }
        true
    }

    fn set_memory_limit(&self, res: &str, bytes: usize) {
        if let Some(r) = self.inner.get(res) {
            r.memory.set(bytes);
        }
    }

    fn stats(&self, res: &str) -> Option<(usize, usize, u64)> {
        let r = self.inner.get(res)?;
        let mem = r.heap.get();
        let timers = r.timers.borrow().len();
        Some((mem, timers, r.overruns.get()))
    }
}

/// The prelude's text, for tools (typings checks).
pub fn prelude() -> &'static str {
    PRELUDE
}
