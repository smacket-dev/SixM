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
//! - A server script has `require`, for its resource's own CommonJS modules and SixM's versions of Node.js's
//!   built-in ones (`node.rs`, `node/`): files only through [`sixm_lua_core::files`], HTTP only through the guard
//!   `PerformHttpRequest` uses, and no processes, sockets or native add-ons. A client script has none of it: only
//!   the ECMAScript built-ins and the SixM API.
//! - Each resource's JavaScript heap may hold at most the resource's memory limit (apart from its Lua side).
//! - Each entry (a script file, a timer, a handler, an export call, the promise jobs it queues) may run
//!   for [`Limits::call`] ([`Limits::start`] for files). Past that QuickJS raises an error that
//!   `try`/`catch` cannot catch, so a runaway loop ends without stopping the host.
//! - Errors are logged with the resource's name and never reach other resources.
//! - Values passed to other resources, to Lua or to natives are copied ([`ScriptValue`]).

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::ptr::NonNull;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use rquickjs::allocator::{Allocator, RustAllocator};
use rquickjs::context::EvalOptions;
use rquickjs::function::{Opt, Rest};
use rquickjs::{qjs, Array, Context, Ctx, Exception, Function, Object, Persistent, Runtime, Value};
use sixm_lua_core::{Called, ConnectingAction, ConnectingScope, Foreign, FuncRef, Host, Limits, Reply, ScriptValue, Side, Source, Vector, MAX_DEPTH, MAX_ENTRIES};

mod node;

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

/// The prototypes of vectors and of quaternions (prelude.js).
#[derive(Clone)]
struct VectorProtos {
    vector: Persistent<Object<'static>>,
    quat: Persistent<Object<'static>>,
}

/// Promises that failed with nobody listening, and the text, by the promise's address. Somebody may listen before
/// the entry ends (`f().catch(...)` where `f` fails at once), so they are reported then.
type Rejected = Rc<RefCell<Vec<(usize, String)>>>;
/// At most this many wait; more are reported at once.
const MAX_REJECTED: usize = 100;

/// One running resource's JavaScript.
struct JsRes {
    /// Itself, for the functions it hands to scripts.
    me: Weak<JsRes>,
    name: String,
    host: Host,
    limits: Limits,
    /// Handlers, exports, commands and state bag handlers, by the engine's ids.
    funcs: RefCell<HashMap<u64, Persistent<Function<'static>>>>,
    /// Timer callbacks, by timer id.
    timer_funcs: RefCell<HashMap<u64, Persistent<Function<'static>>>>,
    /// What the prelude's vectors and quaternions inherit from.
    vectors: RefCell<Option<VectorProtos>>,
    /// The prelude's notes of which reference each function made by [`JsRes::function`] calls: (note, find).
    ref_callers: RefCell<Option<(Persistent<Function<'static>>, Persistent<Function<'static>>)>>,
    /// The prelude's helpers for functions of the other side of the network: (pending, answer).
    remote: RefCell<Option<(Persistent<Function<'static>>, Persistent<Function<'static>>)>>,
    timers: RefCell<BTreeMap<u64, Timer>>,
    next_timer: Cell<u64>,
    deadline: Rc<Cell<Option<Instant>>>,
    tripped: Rc<Cell<bool>>,
    overruns: Rc<Cell<u64>>,
    /// When the outermost entry that runs now began.
    entered: Cell<Option<Instant>>,
    /// The manifest's script that is starting.
    script: RefCell<Option<String>>,
    rejected: Rejected,
    open_files: node::Open,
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
            let now = Instant::now();
            self.entered.set(Some(now));
            self.deadline.set(Some(now + budget));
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
            self.entered.set(None);
            for (_, text) in self.rejected.take() {
                self.host.log(&self.name, true, format!("unhandled promise rejection: {text}"));
            }
            self.collect_when_nearly_full();
        }
        Ok(out)
    }

    /// Ends the script if its time is over. QuickJS looks at the clock only every few thousand steps of a script, and
    /// not at all in native functions, so those that can take long ask first.
    fn in_time(&self, ctx: &Ctx) -> rquickjs::Result<()> {
        if self.deadline.get().is_none_or(|at| Instant::now() <= at) {
            return Ok(());
        }
        if !self.tripped.replace(true) {
            self.overruns.set(self.overruns.get() + 1);
        }
        let e = Exception::from_message(ctx.clone(), BUDGET_ERROR)?;
        // SAFETY: the context is live, and the value is an error object this function holds. The call only marks it,
        // so that no `catch` gets it, as with QuickJS's own interruption.
        unsafe { qjs::JS_SetUncatchableError(ctx.as_raw().as_ptr(), e.as_value().as_raw()) };
        Err(e.throw())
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

    /// Calls a stored function with copied arguments; `source` is set for the call. An async one is an error, or
    /// with `may_wait` it goes on by itself and returns nothing.
    fn call(&self, id: u64, args: Vec<ScriptValue>, source: Source, budget: Duration, may_wait: bool) -> Result<Vec<ScriptValue>, String> {
        self.call_with(id, args, source, budget, |_, v| {
            if v.is_promise() && may_wait {
                return Ok(Vec::new());
            }
            if v.is_promise() {
                return Err("it returned a Promise; exports and handlers called from other resources must return a value".into());
            }
            self.returned(&v)
        })
    }

    /// What a function returned, copied: nothing for undefined.
    fn returned(&self, v: &Value) -> Result<Vec<ScriptValue>, String> {
        if v.is_undefined() {
            return Ok(Vec::new());
        }
        Ok(vec![self.copy_out(v, true)?])
    }

    /// SixM v0.4 (protocol 33): calls a stored function for the other side. A promise answers once it settles.
    fn call_net(&self, id: u64, args: Vec<ScriptValue>, source: Source, reply: Reply) {
        let reply = Rc::new(Cell::new(Some(reply)));
        let later = reply.clone();
        let out = self.call_with(id, args, source, self.limits.call, |ctx, v| {
            if !v.is_promise() {
                return self.returned(&v).map(Some);
            }
            let me = self.me.clone();
            let done = Function::new(ctx.clone(), move |ok: bool, v: Value| {
                if let (Some(reply), Some(r)) = (later.take(), me.upgrade()) {
                    reply.answer(if ok { r.returned(&v) } else { Err(r.describe_value(&v)) });
                }
            });
            let helpers = self.remote.borrow().clone();
            let answer = helpers.ok_or("it returned a Promise")?.1;
            done.and_then(|done| answer.restore(ctx)?.call::<_, ()>((v, done))).map_err(|e| self.describe(ctx, e))?;
            Ok(None)
        });
        let result = match out {
            Ok(None) => return,
            Ok(Some(values)) => Ok(values),
            Err(e) => Err(e),
        };
        if let Some(reply) = reply.take() {
            reply.answer(result);
        }
    }

    fn call_with<R>(&self, id: u64, args: Vec<ScriptValue>, source: Source, budget: Duration, then: impl for<'js> FnOnce(&Ctx<'js>, Value<'js>) -> Result<R, String>) -> Result<R, String> {
        self.run(budget, |ctx| {
            let f = Self::func(&self.funcs, ctx, id).ok_or("it was removed")?;
            let vals = args.iter().map(|a| self.to_js(ctx, a)).collect::<rquickjs::Result<Vec<_>>>().map_err(|e| self.describe(ctx, e))?;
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
            then(ctx, r.map_err(|e| self.describe(ctx, e))?)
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
        drop(self.vectors.take());
        drop(self.ref_callers.take());
        drop(self.remote.take());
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

impl JsRes {
    /// Makes a copied value in this resource's context. Tables keyed exactly 1..n (and empty tables) become
    /// arrays; other tables become objects with string keys. Vectors are arrays too, as FiveM's JavaScript has
    /// them, that also have x, y, z and w (prelude.js). nil is `null`.
    fn to_js<'js>(&self, ctx: &Ctx<'js>, v: &ScriptValue) -> rquickjs::Result<Value<'js>> {
        Ok(match v {
            ScriptValue::Nil => Value::new_null(ctx.clone()),
            ScriptValue::Bool(b) => Value::new_bool(ctx.clone(), *b),
            ScriptValue::Int(i) => match i32::try_from(*i) {
                Ok(i) => Value::new_int(ctx.clone(), i),
                Err(_) => Value::new_float(ctx.clone(), *i as f64),
            },
            ScriptValue::Num(n) => Value::new_float(ctx.clone(), *n),
            ScriptValue::Str(s) => rquickjs::String::from_str(ctx.clone(), &String::from_utf8_lossy(s))?.into_value(),
            ScriptValue::Vec(v) => {
                let a = Array::new(ctx.clone())?;
                for (i, c) in v.parts().iter().enumerate() {
                    a.set(i, *c)?;
                }
                let protos = self.vectors.borrow().clone();
                if let Some(p) = protos {
                    let p = if matches!(v, Vector::Quat(_)) { p.quat } else { p.vector };
                    a.as_object().set_prototype(Some(&p.restore(ctx)?))?;
                }
                a.into_value()
            }
            ScriptValue::Func(f) => self.function(ctx, f)?.into_value(),
            ScriptValue::Table(items) => {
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
                        a.set(i, self.to_js(ctx, s.expect("every slot filled"))?)?;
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
                            ScriptValue::Nil | ScriptValue::Table(_) | ScriptValue::Vec(_) | ScriptValue::Func(_) => continue,
                        };
                        o.set(key, self.to_js(ctx, val)?)?;
                    }
                    o.into_value()
                }
            }
        })
    }

    /// Another resource's function, as one that calls it with copied values. This resource's own function comes
    /// back as itself.
    fn function<'js>(&self, ctx: &Ctx<'js>, f: &FuncRef) -> rquickjs::Result<Function<'js>> {
        if let Some(own) = self.host.own_ref(&self.name, f).and_then(|id| Self::func(&self.funcs, ctx, id)) {
            return Ok(own);
        }
        let note = (f.id() as f64, f.owner().to_string());
        let (me, f) = (self.me.clone(), f.clone());
        let caller = Function::new(ctx.clone(), move |ctx: Ctx<'js>, args: Rest<Value<'js>>| -> rquickjs::Result<Value<'js>> {
            let r = me.upgrade().ok_or_else(|| err_js(&ctx, "this resource has stopped"))?;
            let copied = r.copy_args(&args.0, true).map_err(|e| err_js(&ctx, format!("function of {}: {e}", f.owner())))?;
            if f.is_remote() {
                return r.call_remote(&ctx, &f, &copied);
            }
            let called = r.host.start_ref(&f, copied).map_err(|e| err_js(&ctx, e))?;
            r.called(&ctx, called)
        })?;
        let callers = self.ref_callers.borrow().clone();
        if let Some((set, _)) = callers {
            set.restore(ctx)?.call::<_, ()>((caller.clone(), note.0, note.1))?;
        }
        Ok(caller)
    }

    /// SixM v0.4 (protocol 33): calls a function of the other side. Returns a promise of its answer.
    fn call_remote<'js>(&self, ctx: &Ctx<'js>, f: &FuncRef, args: &[ScriptValue]) -> rquickjs::Result<Value<'js>> {
        let (promise, settle) = self.pending(ctx, false)?;
        self.host.call_remote(&self.name, f, args, settle).map_err(|e| err_js(ctx, e))?;
        Ok(promise)
    }

    /// A promise, and the function that settles it: of `all` a call's results, or the first.
    fn pending<'js>(&self, ctx: &Ctx<'js>, all: bool) -> rquickjs::Result<(Value<'js>, FuncRef)> {
        let helpers = self.remote.borrow().clone();
        let (pending, _) = helpers.ok_or_else(|| err_js(ctx, "this resource has stopped"))?;
        let made: Array = pending.restore(ctx)?.call((all,))?;
        let settle = self.host.new_ref(&self.name).map_err(|e| err_js(ctx, e))?;
        let (promise, settles) = (made.get(0)?, made.get::<Function>(1)?);
        self.funcs.borrow_mut().insert(settle.id(), Persistent::save(ctx, settles));
        Ok((promise, settle))
    }

    /// What a call into another resource gives: undefined for no result, the value for one, an array for more, or a
    /// promise of that if the function waits.
    fn called<'js>(&self, ctx: &Ctx<'js>, called: Called) -> rquickjs::Result<Value<'js>> {
        match called {
            Called::Done(out) => match out.as_slice() {
                [] => Ok(Value::new_undefined(ctx.clone())),
                [v] => self.to_js(ctx, v),
                _ => Ok(self.results(ctx, &out)?.into_value()),
            },
            Called::Waits(w) => {
                let (promise, settle) = self.pending(ctx, true)?;
                w.settle(settle);
                Ok(promise)
            }
        }
    }

    /// The reference `f` calls, if [`Self::function`] made it, or the one it was given out as.
    fn reference_behind<'js>(&self, f: &Function<'js>) -> Option<FuncRef> {
        let (_, find) = self.ref_callers.borrow().clone()?;
        let noted: Array = find.restore(f.ctx()).ok()?.call::<_, Option<Array>>((f.clone(),)).ok()??;
        self.host.held_ref(&noted.get::<String>(1).ok()?, noted.get::<f64>(0).ok()? as u64)
    }

    /// Copies a JavaScript value out. `undefined` and `null` are nil; whole numbers that fit exactly are
    /// integers; vectors stay vectors; arrays become tables keyed 1..n (holes left by null and undefined); plain
    /// objects become tables with string keys. With `functions`, a function becomes a reference to it; without, it
    /// can't cross. Promises and symbols never can.
    fn copy_out(&self, v: &Value, functions: bool) -> Result<ScriptValue, String> {
        let protos = match self.vectors.borrow().clone() {
            Some(p) => Some((p.vector.restore(v.ctx()).map_err(|e| e.to_string())?, p.quat.restore(v.ctx()).map_err(|e| e.to_string())?)),
            None => None,
        };
        self.copy_value(v, 0, &mut Copying { budget: MAX_ENTRIES, functions, protos })
    }

    fn copy_value<'js>(&self, v: &Value<'js>, depth: usize, c: &mut Copying<'js>) -> Result<ScriptValue, String> {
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
        if let Some(f) = v.as_function().filter(|_| c.functions) {
            // Another resource's function goes on as that, not as one of this resource's that calls it. One of this
            // resource's that somebody still holds keeps its reference.
            if let Some(r) = self.reference_behind(f) {
                return Ok(ScriptValue::Func(r));
            }
            let r = self.host.new_ref(&self.name)?;
            self.funcs.borrow_mut().insert(r.id(), Persistent::save(v.ctx(), f.clone()));
            let callers = self.ref_callers.borrow().clone();
            if let Some((set, _)) = callers {
                let noted = set.restore(v.ctx()).and_then(|set| set.call::<_, ()>((f.clone(), r.id() as f64, self.name.as_str())));
                noted.map_err(|e| e.to_string())?;
            }
            return Ok(ScriptValue::Func(r));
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
        if let Some(a) = v.as_array() {
            if let Some(v) = c.vector(a) {
                return Ok(ScriptValue::Vec(v));
            }
            let mut items = Vec::new();
            for (i, x) in a.iter::<Value>().enumerate() {
                let x = x.map_err(|e| e.to_string())?;
                c.take()?;
                let x = self.copy_value(&x, depth + 1, c)?;
                if x != ScriptValue::Nil {
                    items.push((ScriptValue::Int(i as i64 + 1), x));
                }
            }
            return Ok(ScriptValue::Table(items));
        }
        // Bytes (a Buffer) are text to the other languages, as Lua has them.
        if let Some(b) = v.as_object().and_then(|o| o.as_typed_array::<u8>()) {
            return node::bytes(v.ctx(), b).map(ScriptValue::Str).map_err(|e| self.describe(v.ctx(), e));
        }
        if let Some(o) = v.as_object() {
            let mut items = Vec::new();
            for pair in o.props::<String, Value>() {
                let (k, x) = pair.map_err(|e| e.to_string())?;
                c.take()?;
                let x = self.copy_value(&x, depth + 1, c)?;
                if x != ScriptValue::Nil {
                    items.push((ScriptValue::str(&k), x));
                }
            }
            return Ok(ScriptValue::Table(items));
        }
        Err(format!("a {} can't be passed to another resource", v.type_name()))
    }

    fn copy_args(&self, args: &[Value], functions: bool) -> Result<Vec<ScriptValue>, String> {
        args.iter().enumerate().map(|(i, v)| self.copy_out(v, functions).map_err(|e| format!("argument {}: {e}", i + 1))).collect()
    }

    fn results<'js>(&self, ctx: &Ctx<'js>, vals: &[ScriptValue]) -> rquickjs::Result<Array<'js>> {
        let a = Array::new(ctx.clone())?;
        for (i, v) in vals.iter().enumerate() {
            a.set(i, self.to_js(ctx, v)?)?;
        }
        Ok(a)
    }
}

/// What copying one value out may still take, and what it recognizes.
struct Copying<'js> {
    budget: usize,
    functions: bool,
    protos: Option<(Object<'js>, Object<'js>)>,
}

impl<'js> Copying<'js> {
    fn take(&mut self) -> Result<(), String> {
        self.budget = self.budget.checked_sub(1).ok_or_else(|| format!("values hold more than {MAX_ENTRIES} entries in all"))?;
        Ok(())
    }

    /// The vector `a` is: one that came from the game or another script and still has its number of numbers.
    fn vector(&self, a: &Array<'js>) -> Option<Vector> {
        let (vector, quat) = self.protos.as_ref()?;
        let proto = a.as_object().get_prototype()?;
        let kind = match a.len() {
            n @ 2..=4 if proto == *vector => n as u8,
            4 if proto == *quat => 5,
            _ => return None,
        };
        let parts: Vec<f64> = (0..a.len()).map(|i| a.get::<Value>(i).ok().and_then(|v| v.as_number())).collect::<Option<_>>()?;
        Vector::new(kind, &parts)
    }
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

    let g = get.clone();
    n.set("vector_protos", Function::new(ctx.clone(), move |ctx: Ctx<'js>, vector: Object<'js>, quat: Object<'js>| -> rquickjs::Result<()> {
        let r = g(&ctx)?;
        *r.vectors.borrow_mut() = Some(VectorProtos { vector: Persistent::save(&ctx, vector), quat: Persistent::save(&ctx, quat) });
        Ok(())
    })?)?;

    let g = get.clone();
    n.set("remote", Function::new(ctx.clone(), move |ctx: Ctx<'js>, pending: Function<'js>, answer: Function<'js>| -> rquickjs::Result<()> {
        let r = g(&ctx)?;
        *r.remote.borrow_mut() = Some((Persistent::save(&ctx, pending), Persistent::save(&ctx, answer)));
        Ok(())
    })?)?;

    let g = get.clone();
    n.set("ref_callers", Function::new(ctx.clone(), move |ctx: Ctx<'js>, note: Function<'js>, find: Function<'js>| -> rquickjs::Result<()> {
        let r = g(&ctx)?;
        *r.ref_callers.borrow_mut() = Some((Persistent::save(&ctx, note), Persistent::save(&ctx, find)));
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
        let copied = r.copy_args(&args.0, true).map_err(|e| fail(&ctx, format!("emit {event}: {e}")))?;
        r.host.trigger(&event, copied).map_err(|e| fail(&ctx, format!("emit {event}: {e}")))
    })?)?;

    let g = get.clone();
    n.set("export", Function::new(ctx.clone(), move |ctx: Ctx<'js>, name: String, f: Function<'js>| -> rquickjs::Result<()> {
        let r = g(&ctx)?;
        keep(&ctx, &r, f, r.host.export(&r.name, &name)).map(|_| ())
    })?)?;

    let g = get.clone();
    n.set("call_export", Function::new(ctx.clone(), move |ctx: Ctx<'js>, target: String, name: String, args: Rest<Value<'js>>| -> rquickjs::Result<Value<'js>> {
        let r = g(&ctx)?;
        let copied = r.copy_args(&args.0, true).map_err(|e| fail(&ctx, format!("export {target}.{name}: {e}")))?;
        let called = r.host.start_export(&target, &name, copied).map_err(|e| fail(&ctx, e))?;
        r.called(&ctx, called)
    })?)?;

    let g = get.clone();
    n.set("register_command", Function::new(ctx.clone(), move |ctx: Ctx<'js>, name: String, f: Function<'js>, restricted: bool| -> rquickjs::Result<f64> {
        let r = g(&ctx)?;
        keep(&ctx, &r, f, r.host.register_command(&r.name, &name, restricted)).map(|id| id as f64)
    })?)?;

    let g = get.clone();
    n.set("state_get", Function::new(ctx.clone(), move |ctx: Ctx<'js>, bag: String, key: String| -> rquickjs::Result<Value<'js>> {
        let r = g(&ctx)?;
        match r.host.state_get(&bag, &key) {
            Some(v) => r.to_js(&ctx, &v),
            None => Ok(Value::new_undefined(ctx.clone())),
        }
    })?)?;

    let g = get.clone();
    n.set("state_set", Function::new(ctx.clone(), move |ctx: Ctx<'js>, bag: String, key: String, value: Value<'js>, replicated: bool| -> rquickjs::Result<()> {
        let r = g(&ctx)?;
        let v = r.copy_out(&value, false).map_err(|e| fail(&ctx, format!("state {key}: {e}")))?;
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
        let copied = r.copy_args(&args.0, true).map_err(|e| fail(&ctx, format!("{path}: {e}")))?;
        let out = r.host.call_native(&r.name, &path, copied).map_err(|e| fail(&ctx, e))?;
        r.results(&ctx, &out)
    })?)?;

    Ok(n)
}

/// Compiles `text` the way a resource's script is run, without running any of it, in a runtime of its own that may
/// hold `memory` bytes. The error is the syntax error, with its place.
pub fn check_syntax(text: &[u8], chunk: &str, memory: usize) -> Result<(), String> {
    let oom = Rc::new(Cell::new(false));
    let limited = Limited { used: Rc::default(), limit: Rc::new(Cell::new(memory)), oom: oom.clone() };
    let runtime = Runtime::new_with_alloc(limited).map_err(|e| e.to_string())?;
    runtime.set_max_stack_size(STACK);
    let context = Context::full(&runtime).map_err(|e| e.to_string())?;
    let chunk = std::ffi::CString::new(chunk).map_err(|e| e.to_string())?;
    let mut source = Vec::with_capacity(text.len() + 1);
    source.extend_from_slice(text);
    source.push(0);
    context.with(|ctx| {
        let flags = qjs::JS_EVAL_TYPE_GLOBAL | qjs::JS_EVAL_FLAG_COMPILE_ONLY;
        // SAFETY: `ctx` is live and used by this thread only; `source` holds `text.len()` bytes and the NUL that
        // JS_Eval wants after them, and both strings outlive the call. With COMPILE_ONLY nothing of the script runs.
        // What comes back is a value this function owns (a function's bytecode, or the exception mark, which
        // freeing ignores), freed once and never used after.
        let failed = unsafe {
            let value = qjs::JS_Eval(ctx.as_raw().as_ptr(), source.as_ptr().cast(), text.len() as _, chunk.as_ptr(), flags as i32);
            let failed = qjs::JS_IsException(value);
            qjs::JS_FreeValue(ctx.as_raw().as_ptr(), value);
            failed
        };
        if !failed {
            return Ok(());
        }
        let error = ctx.catch();
        if oom.get() && ran_out(&error) {
            return Err(format!("out of memory while compiling it (at most {} MiB)", memory / (1024 * 1024)));
        }
        let part = |name| error.as_object().and_then(|o| o.get::<_, String>(name).ok()).filter(|s| !s.trim().is_empty());
        let message = part("message").unwrap_or_else(|| show(&error));
        Err(match part("stack") {
            Some(at) => format!("{message} ({})", at.trim().trim_start_matches("at ")),
            None => message,
        })
    })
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
        let rejected = Rejected::default();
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
            let (h, name, rejected) = (host.clone(), res.to_string(), rejected.clone());
            runtime.set_host_promise_rejection_tracker(Some(Box::new(move |_ctx, promise, reason, handled| {
                // SAFETY: a promise is an object, whose value holds a pointer. It only tells promises apart here.
                let at = unsafe { qjs::JS_VALUE_GET_PTR(promise.as_raw()) } as usize;
                if handled {
                    let mut all = rejected.borrow_mut();
                    if let Some(i) = all.iter().rposition(|(p, _)| *p == at) {
                        all.remove(i);
                    }
                } else {
                    let text = match reason.as_object().and_then(|o| o.get::<_, String>("message").ok()) {
                        Some(m) => m,
                        None => show(&reason),
                    };
                    // Borrowed only now: `message` and `toString` may be the script's own code, which rejects more.
                    let mut all = rejected.borrow_mut();
                    if all.len() < MAX_REJECTED {
                        all.push((at, text));
                    } else {
                        drop(all);
                        h.log(&name, true, format!("unhandled promise rejection: {text}"));
                    }
                }
            })));
        }
        let context = Context::full(&runtime).map_err(|e| e.to_string())?;
        let r = Rc::new_cyclic(|me| JsRes {
            me: me.clone(),
            vectors: RefCell::default(),
            ref_callers: RefCell::default(),
            remote: RefCell::default(),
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
            entered: Cell::new(None),
            script: RefCell::default(),
            rejected: rejected.clone(),
            open_files: RefCell::default(),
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
            if side == Side::Server {
                node::natives(ctx, &r).and_then(|f| n.set("node", f)).map_err(|e| r.describe(ctx, e))?;
            }
            let mut opts = EvalOptions::default();
            opts.strict = false;
            opts.filename = Some("sixm-prelude.js".into());
            let f: Function = ctx.eval_with_options(PRELUDE, opts).map_err(|e| r.describe(ctx, e))?;
            let shared: Value = f.call((n.clone(),)).map_err(|e| r.describe(ctx, e))?;
            if side == Side::Server {
                let mut opts = EvalOptions::default();
                opts.filename = Some("sixm-require.js".into());
                let f: Function = ctx.eval_with_options(node::LOADER, opts).map_err(|e| r.describe(ctx, e))?;
                f.call::<_, ()>((n, shared)).map_err(|e| r.describe(ctx, e))?;
            }
            Ok(())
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
        let before = r.script.replace(Some(file.to_string()));
        let out = r.run(self.inner.limits.start, |ctx| {
            let mut opts = EvalOptions::default();
            opts.strict = false;
            opts.filename = Some(sixm_lua_core::chunk_name(res, file));
            ctx.eval_with_options::<(), _>(text.to_vec(), opts).map_err(|e| r.describe(ctx, e))
        });
        r.script.replace(before);
        if let Err(e) | Ok(Err(e)) = out {
            r.host.log(res, true, format!("{file}: {e}"));
        }
    }

    fn call(&self, res: &str, func: u64, args: Vec<ScriptValue>, source: Source, what: &str) {
        let Some(r) = self.inner.get(res) else { return };
        if let Err(e) = r.call(func, args, source, self.inner.limits.call, false) {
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
                let me = r.clone();
                let present = Function::new(ctx.clone(), move |card: Value, cb: Opt<Value>| {
                    let ctx = card.ctx().clone();
                    let bad = |e: String| err_js(&ctx, format!("deferrals.presentCard: {e}"));
                    // As JSON.stringify writes it, so empty arrays stay arrays.
                    let card = match card.as_string() {
                        Some(s) => s.to_string()?,
                        None => match ctx.json_stringify(card.clone())? {
                            Some(s) => s.to_string()?,
                            None => return Err(bad("it needs an Adaptive Card".into())),
                        },
                    };
                    let cb = match cb.0.map(|cb| me.copy_out(&cb, true)).transpose().map_err(bad)? {
                        None | Some(ScriptValue::Nil) => None,
                        Some(ScriptValue::Func(f)) => Some(f),
                        Some(_) => return Err(bad("the callback isn't a function".into())),
                    };
                    apply(&ctx, ConnectingAction::PresentCard { card: ScriptValue::str(&card), cb })
                }).map_err(|e| r.describe(ctx, e))?;
                deferrals.set("presentCard", present).map_err(|e| r.describe(ctx, e))?;
                let apply = act.clone();
                let me = r.clone();
                let handover = Function::new(ctx.clone(), move |ctx: Ctx, data: Value| {
                    let copied = me.copy_out(&data, false).map_err(|e| err_js(&ctx, format!("deferrals.handover: {e}")))?;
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
        r.call(func, args, Source::None, self.inner.limits.call, false)
    }

    fn call_ref(&self, res: &str, func: u64, args: Vec<ScriptValue>) -> Result<Vec<ScriptValue>, String> {
        let r = self.inner.get(res).ok_or("its resource stopped")?;
        r.call(func, args, Source::None, self.inner.limits.call, true)
    }

    fn call_net(&self, res: &str, func: u64, args: Vec<ScriptValue>, source: Source, reply: Reply) {
        match self.inner.get(res) {
            Some(r) => r.call_net(func, args, source, reply),
            None => reply.answer(Err("its resource stopped".into())),
        }
    }

    fn call_waiting(&self, res: &str, func: u64, args: Vec<ScriptValue>, _export: bool, reply: Reply) {
        self.call_net(res, func, args, Source::None, reply);
    }

    fn forget_ref(&self, res: &str, func: u64) {
        if let Some(r) = self.inner.get(res) {
            let f = r.funcs.borrow_mut().remove(&func);
            drop(f);
        }
    }

    fn offer_global(&self, res: &str, name: &str) -> bool {
        const OFFER: &str = "(function (name, exports) {
            if (typeof globalThis[name] !== 'function') return false;
            exports(name, (...args) => {
                const f = globalThis[name];
                if (typeof f !== 'function') throw new Error('there is no global function ' + name);
                return f(...args);
            });
            return true;
        })";
        let Some(r) = self.inner.get(res) else { return false };
        let out = r.run(self.inner.limits.call, |ctx| -> Result<bool, String> {
            let mut opts = EvalOptions::default();
            opts.filename = Some("sixm-exports.js".into());
            let f: Function = ctx.eval_with_options(OFFER, opts).map_err(|e| r.describe(ctx, e))?;
            let exports: Value = ctx.globals().get("exports").map_err(|e| r.describe(ctx, e))?;
            f.call((name, exports)).map_err(|e| r.describe(ctx, e))
        });
        match out {
            Ok(Ok(found)) => found,
            Err(e) | Ok(Err(e)) => {
                r.host.log(res, true, format!("export {name}: {e}"));
                false
            }
        }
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
