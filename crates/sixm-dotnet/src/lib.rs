//! SixM's C# runtime for resources: `server_scripts` (and server-side `shared_scripts`) ending in
//! `.net.dll`, beside Lua and JavaScript.
//!
//! [`DotNetRuntime`] plugs into the shared script engine ([`sixm_lua_core::Engine`]) as one more
//! [`Foreign`] runtime, so C# shares the registry with Lua and JavaScript: events reach handlers in
//! every language, exports call across languages, commands and state bag handlers work the same, and
//! natives are the resource's Lua-side natives, forwarded. The managed API (`dotnet/SixM.Core`,
//! namespaces `CitizenFX.Core` and `CitizenFX.Core.Native`) follows FiveM's public
//! [C# scripting manual](https://docs.fivem.net/docs/scripting-manual/runtimes/csharp/) and was
//! written from its documentation only. See `docs/sixm/scripting.md#c`.
//!
//! Isolation and budgets. .NET has no way to stop a runaway thread inside one process, so every C#
//! resource gets its own .NET process (`dotnet SixM.DotNetHost.dll`), talking to the server over its
//! standard input and output ([`wire`]):
//!
//! - Managed code runs only while the server waits for it (a file loading, a handler, an export, a
//!   tick), on the process's one script thread, so it never races the server.
//! - Each entry may run for [`Limits::call`] ([`Limits::start`] for loading an assembly), counted on
//!   the wall clock like Lua's budget. Past that the server ends the process: the resource's C# stops
//!   with a logged error (Lua and JavaScript in the same resource keep running) until it restarts.
//! - The process's managed heap is capped at the resource's memory limit (`DOTNET_GCHeapHardLimit`).
//! - Stopping the resource ends its process with every handler, timer and export it made.
//! - Values crossing to other resources, Lua or natives are copied ([`ScriptValue`]).
//!
//! Server C# is trusted code, as on FiveM: it may use the whole .NET library (files, sockets,
//! threads). Client C# is not offered: a server could send any code to players, and SixM has no
//! sandbox for .NET on the client yet. The server operator installs the .NET runtime; see [`Config`].

pub mod api;
pub mod wire;

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sixm_lua_core::{Called, ConnectingAction, ConnectingScope, Foreign, FuncRef, Host, Limits, Reply, ScriptValue, Side, Source, Waiting};
use wire::{from, op, to, In, Out};

/// The managed host the server starts for each C# resource.
pub const HOST_DLL: &str = "SixM.DotNetHost.dll";
/// The .NET major version SixM's managed side targets.
pub const DOTNET_MAJOR: u32 = 10;
const BUDGET_ERROR: &str = "C# ran past its time budget; SixM ended this resource's .NET process (restart the resource; await Delay in long loops)";
/// How long a process may take to answer that it collects garbage, which it does in the background.
const COLLECT_BUDGET: Duration = Duration::from_secs(2);
/// The least a first run gets ([`DnRes::budget`]).
const FIRST_CALL: Duration = Duration::from_secs(2);

/// Smallest managed heap a process gets, whatever the engine's memory limit (the runtime needs some).
const MIN_HEAP: usize = 16 * 1024 * 1024;
/// A process is ticked at least this often, so work it was handed from other threads runs.
const IDLE_TICK_MS: u64 = 100;
/// Most `playerConnecting` callbacks one resource may keep open.
const MAX_CONNECTING: usize = 1024;
/// Most standard error lines kept for a crash report.
const STDERR_LINES: usize = 40;

/// Where the .NET runtime and SixM's managed host are.
#[derive(Clone, Debug)]
pub struct Config {
    /// The `dotnet` executable. `None`: `SIXM_DOTNET`, then `DOTNET_ROOT/dotnet`, then `dotnet` on `PATH`.
    pub dotnet: Option<PathBuf>,
    /// `SixM.DotNetHost.dll`. `None`: `SIXM_DOTNET_HOST`, then `dotnet/` beside the server executable.
    pub host_dll: Option<PathBuf>,
    /// How long a process may take to start (not resource code: the runtime and SixM.Core).
    pub startup: Duration,
}

impl Default for Config {
    fn default() -> Self {
        Self { dotnet: None, host_dll: None, startup: Duration::from_secs(20) }
    }
}

impl Config {
    fn dotnet(&self) -> PathBuf {
        if let Some(p) = &self.dotnet {
            return p.clone();
        }
        if let Some(p) = std::env::var_os("SIXM_DOTNET").filter(|p| !p.is_empty()) {
            return PathBuf::from(p);
        }
        let exe = if cfg!(windows) { "dotnet.exe" } else { "dotnet" };
        if let Some(root) = std::env::var_os("DOTNET_ROOT").filter(|p| !p.is_empty()) {
            let p = PathBuf::from(root).join(exe);
            if p.is_file() {
                return p;
            }
        }
        PathBuf::from(exe)
    }

    fn host_dll(&self) -> Result<PathBuf, String> {
        let p = self
            .host_dll
            .clone()
            .or_else(|| std::env::var_os("SIXM_DOTNET_HOST").filter(|p| !p.is_empty()).map(PathBuf::from))
            .or_else(|| std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("dotnet").join(HOST_DLL))))
            .ok_or("can't find SixM's .NET host")?;
        if p.is_file() {
            Ok(p)
        } else {
            Err(format!(
                "SixM's .NET host isn't at {} (release builds put it in dotnet/ beside the server; set SIXM_DOTNET_HOST to its path)",
                p.display()
            ))
        }
    }
}

/// A frame from a process.
enum Msg {
    Done { stats: Stats, values: Vec<ScriptValue> },
    Fail { stats: Stats, message: String },
    Request { op: u8, args: Vec<ScriptValue> },
    Log { error: bool, text: String },
}

struct Stats {
    memory: usize,
    timers: usize,
    next_wake: Option<u64>,
    /// The code ran out of memory since the last frame with statistics.
    out_of_memory: bool,
    /// Other resources' functions it let go of, by the engine's ids; one that came twice is let go twice.
    released: Vec<u64>,
}

fn decode(body: &[u8], funcs: &dyn Fn(u8, u64) -> Result<FuncRef, String>) -> Result<Msg, String> {
    let mut i = In::with_funcs(body, funcs);
    let kind = i.u8()?;
    let stats = |i: &mut In| -> Result<Stats, String> {
        let memory = i.u64()? as usize;
        let timers = i.u32()? as usize;
        let wake = i.i64()?;
        let out_of_memory = i.u8()? != 0;
        let released = (0..i.u32()?).map(|_| i.u64()).collect::<Result<_, _>>()?;
        Ok(Stats { memory, timers, next_wake: u64::try_from(wake).ok(), out_of_memory, released })
    };
    let m = match kind {
        from::DONE => {
            let s = stats(&mut i)?;
            Msg::Done { stats: s, values: i.values()? }
        }
        from::FAIL => {
            let s = stats(&mut i)?;
            Msg::Fail { stats: s, message: i.text()? }
        }
        from::REQUEST => Msg::Request { op: i.u8()?, args: i.values()? },
        from::LOG => Msg::Log { error: i.u8()? != 0, text: i.text()? },
        k => return Err(format!("unknown frame kind {k}")),
    };
    i.done()?;
    Ok(m)
}

/// One resource's .NET process.
struct Proc {
    stdin: RefCell<Option<ChildStdin>>,
    child: RefCell<Option<Child>>,
    rx: Receiver<Result<Vec<u8>, String>>,
    stderr: Arc<Mutex<VecDeque<String>>>,
    /// Lines of standard error not yet logged.
    stderr_new: Arc<Mutex<Vec<String>>>,
    /// When the outermost entry must end.
    deadline: Cell<Option<Instant>>,
    /// Why the process is gone; every later call fails with this.
    dead: RefCell<Option<String>>,
    memory: Cell<usize>,
    timers: Cell<usize>,
    next_wake: Cell<Option<u64>>,
    last_tick: Cell<u64>,
    overruns: Cell<u64>,
    connecting: RefCell<BTreeMap<u64, ConnectingScope>>,
    /// Calls from the other side of the network whose function hasn't finished.
    answers: RefCell<BTreeMap<u64, Reply>>,
    /// Its calls into other resources that wait, until it says what takes the answer.
    waiting: RefCell<BTreeMap<u64, Waiting>>,
    next_token: Cell<u64>,
    /// Other resources' functions the process holds, by the engine's id, and how often it was given each.
    held: RefCell<HashMap<u64, (FuncRef, u32)>>,
    /// The process's functions others hold: the engine's id to the process's number.
    given: RefCell<HashMap<u64, u64>>,
    /// And back: the newest engine's id of each number.
    given_as: RefCell<HashMap<u64, u64>>,
    /// Numbers of those nobody holds any more, for the next tick.
    forgotten: RefCell<Vec<u64>>,
    /// What has run once in this process ([`DnRes::budget`]).
    ran: RefCell<HashSet<Entry>>,
}

/// What the server has the process run.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Entry {
    /// A handler, command or export, by the engine's id.
    Function(u64),
    /// Any function given to another resource: each is new, but few are new code.
    Reference,
    Tick,
}

impl Proc {
    fn spawn(cfg: &Config, memory: usize) -> Result<Proc, String> {
        let dll = cfg.host_dll()?;
        let dotnet = cfg.dotnet();
        let mut cmd = Command::new(&dotnet);
        cmd.arg(&dll)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("DOTNET_GCHeapHardLimit", format!("{:x}", memory.max(MIN_HEAP)))
            .env("DOTNET_gcServer", "0")
            .env("DOTNET_GCHeapAffinitizeMask", "1")
            // No diagnostics IPC endpoint: nothing else on the machine attaches to the process.
            .env("DOTNET_EnableDiagnostics", "0")
            .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
            .env("DOTNET_NOLOGO", "1");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn().map_err(|e| {
            format!(
                "can't start {} ({e}); C# resources need the .NET {DOTNET_MAJOR} runtime (https://dotnet.microsoft.com/download), or set SIXM_DOTNET to the dotnet executable",
                dotnet.display()
            )
        })?;
        let stdin = child.stdin.take().expect("piped");
        let mut stdout = child.stdout.take().expect("piped");
        let stderr = child.stderr.take().expect("piped");
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("sixm-dotnet-out".into())
            .spawn(move || loop {
                match wire::read_frame(&mut stdout) {
                    Ok(Some(body)) => {
                        if tx.send(Ok(body)).is_err() {
                            return;
                        }
                    }
                    Ok(None) => return,
                    Err(e) => {
                        let _ = tx.send(Err(format!("bad frame from the .NET process: {e}")));
                        return;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let tail = Arc::new(Mutex::new(VecDeque::new()));
        let fresh = Arc::new(Mutex::new(Vec::new()));
        let (t, f) = (tail.clone(), fresh.clone());
        std::thread::Builder::new()
            .name("sixm-dotnet-err".into())
            .spawn(move || {
                for line in BufReader::new(stderr).lines() {
                    let Ok(line) = line else { return };
                    let line: String = line.chars().take(2000).collect();
                    if let Ok(mut t) = t.lock() {
                        if t.len() >= STDERR_LINES {
                            t.pop_front();
                        }
                        t.push_back(line.clone());
                    }
                    if let Ok(mut f) = f.lock() {
                        if f.len() < 1000 {
                            f.push(line);
                        }
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Proc {
            stdin: RefCell::new(Some(stdin)),
            child: RefCell::new(Some(child)),
            rx,
            stderr: tail,
            stderr_new: fresh,
            deadline: Cell::new(None),
            dead: RefCell::new(None),
            memory: Cell::new(0),
            timers: Cell::new(0),
            next_wake: Cell::new(None),
            last_tick: Cell::new(0),
            overruns: Cell::new(0),
            connecting: RefCell::default(),
            answers: RefCell::default(),
            waiting: RefCell::default(),
            next_token: Cell::new(0),
            held: RefCell::default(),
            given: RefCell::default(),
            given_as: RefCell::default(),
            forgotten: RefCell::default(),
            ran: RefCell::default(),
        })
    }

    fn send(&self, out: &Out) -> Result<(), String> {
        let mut stdin = self.stdin.borrow_mut();
        let Some(w) = stdin.as_mut() else { return Err("the .NET process is gone".into()) };
        out.send(w).map_err(|e| format!("can't write to the .NET process ({e})"))
    }

    fn stats(&self, s: Stats) {
        let mut gone = Vec::new();
        {
            let mut held = self.held.borrow_mut();
            for id in s.released {
                if let Some((_, n)) = held.get_mut(&id) {
                    *n -= 1;
                    if *n == 0 {
                        gone.extend(held.remove(&id));
                    }
                }
            }
        }
        drop(gone);
        self.memory.set(s.memory);
        self.timers.set(s.timers);
        self.next_wake.set(s.next_wake);
    }

    /// Ends the process (on a reaper thread, so the server never waits for it) and remembers why.
    fn kill(&self, why: String) {
        if self.dead.borrow().is_none() {
            *self.dead.borrow_mut() = Some(why);
        }
        self.stdin.borrow_mut().take();
        // Nothing of it is left to count against the resource.
        self.memory.set(0);
        self.timers.set(0);
        self.next_wake.set(None);
        if let Some(mut child) = self.child.borrow_mut().take() {
            let _ = child.kill();
            let _ = std::thread::Builder::new().name("sixm-dotnet-reap".into()).spawn(move || {
                let _ = child.wait();
            });
        }
        self.connecting.borrow_mut().clear();
        let answers = self.answers.take();
        drop(answers);
        let held = self.held.take();
        drop(held);
        self.given.borrow_mut().clear();
        self.given_as.borrow_mut().clear();
        self.forgotten.borrow_mut().clear();
    }

    /// Asks the process to exit and reaps it, ending it if it doesn't go within a moment.
    fn close(&self) {
        if let Some(w) = self.stdin.borrow_mut().as_mut() {
            let _ = Out::new(to::STOP).send(w);
        }
        self.stdin.borrow_mut().take();
        if let Some(mut child) = self.child.borrow_mut().take() {
            let _ = std::thread::Builder::new().name("sixm-dotnet-reap".into()).spawn(move || {
                let until = Instant::now() + Duration::from_secs(2);
                while Instant::now() < until {
                    if let Ok(Some(_)) = child.try_wait() {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
                let _ = child.kill();
                let _ = child.wait();
            });
        }
        if self.dead.borrow().is_none() {
            *self.dead.borrow_mut() = Some("the resource stopped".into());
        }
    }

    fn exit_reason(&self) -> String {
        let status = self.child.borrow_mut().as_mut().and_then(|c| {
            // The pipes closed, so the process is exiting; give it a moment to report its status.
            for _ in 0..25 {
                if let Ok(Some(s)) = c.try_wait() {
                    return Some(s);
                }
                std::thread::sleep(Duration::from_millis(4));
            }
            None
        });
        let tail: Vec<String> = self.stderr.lock().map(|t| t.iter().cloned().collect()).unwrap_or_default();
        let mut s = match status {
            Some(s) => format!("its .NET process exited ({s})"),
            None => "its .NET process closed its output".to_string(),
        };
        if !tail.is_empty() {
            s.push_str(":\n");
            s.push_str(&tail.join("\n"));
        }
        s
    }
}

impl Drop for Proc {
    fn drop(&mut self) {
        if self.child.borrow().is_some() {
            self.close();
        }
    }
}

/// One running resource's C#.
struct DnRes {
    name: String,
    host: Host,
    proc: Proc,
}

/// Clears the deadline when the outermost entry ends, even on a panic.
struct Outer<'a>(&'a Cell<Option<Instant>>, bool);

impl Drop for Outer<'_> {
    fn drop(&mut self) {
        if self.1 {
            self.0.set(None);
        }
    }
}

fn as_text(v: Option<&ScriptValue>, what: &str) -> Result<String, String> {
    match v {
        Some(ScriptValue::Str(b)) => String::from_utf8(b.clone()).map_err(|_| format!("{what} isn't UTF-8 text")),
        _ => Err(format!("{what} must be a string")),
    }
}

fn as_id(v: Option<&ScriptValue>) -> Result<u64, String> {
    match v {
        Some(ScriptValue::Int(i)) if *i >= 0 => Ok(*i as u64),
        _ => Err("expected an id".into()),
    }
}

fn opt_text(v: Option<&ScriptValue>) -> Option<String> {
    v.and_then(|v| v.as_str()).map(str::to_string)
}

fn source_fields(out: &mut Out, source: Source) {
    match source {
        Source::None => out.u8(0).u32(0),
        Source::Local => out.u8(1).u32(0),
        Source::Remote(id) => out.u8(2).u32(id),
    };
}

impl DnRes {
    /// How long `entry` may run. .NET compiles code when it first runs, which takes a few hundred milliseconds on a busy
    /// PC, and running out of time ends the process. So the first time gets longer.
    fn budget(&self, entry: Entry, call: Duration) -> Duration {
        if self.proc.ran.borrow_mut().insert(entry) { call.max(FIRST_CALL) } else { call }
    }

    /// Sends `out` and serves the process's requests until it answers, within `budget` if nothing of
    /// this resource's C# runs yet.
    fn exchange(&self, out: Out, budget: Duration) -> Result<Vec<ScriptValue>, String> {
        if let Some(why) = self.proc.dead.borrow().clone() {
            return Err(format!("its C# isn't running: {why}"));
        }
        let _entered = self.host.enter(&self.name, budget)?;
        let p = &self.proc;
        let outer = p.deadline.get().is_none();
        if outer {
            p.deadline.set(Some(Instant::now() + budget));
        }
        let _outer = Outer(&p.deadline, outer);
        let result = self.serve(out);
        self.flush_stderr();
        result
    }

    fn serve(&self, out: Out) -> Result<Vec<ScriptValue>, String> {
        let p = &self.proc;
        if let Err(e) = p.send(&out) {
            let why = p.exit_reason();
            p.kill(why.clone());
            return Err(format!("{e}: {why}"));
        }
        loop {
            let deadline = p.deadline.get().expect("set by exchange");
            let left = deadline.saturating_duration_since(Instant::now());
            let got = if left.is_zero() {
                p.rx.try_recv().map_err(|e| match e {
                    mpsc::TryRecvError::Empty => RecvTimeoutError::Timeout,
                    mpsc::TryRecvError::Disconnected => RecvTimeoutError::Disconnected,
                })
            } else {
                p.rx.recv_timeout(left)
            };
            let got = match got {
                Err(RecvTimeoutError::Timeout) => {
                    p.overruns.set(p.overruns.get() + 1);
                    p.kill(BUDGET_ERROR.into());
                    return Err(BUDGET_ERROR.into());
                }
                Err(RecvTimeoutError::Disconnected) => {
                    let why = p.exit_reason();
                    p.kill(why.clone());
                    return Err(why);
                }
                Ok(Err(e)) => {
                    p.kill(e.clone());
                    return Err(e);
                }
                Ok(Ok(body)) => body,
            };
            match decode(&got, &|whose, id| self.func(whose, id)) {
                Err(e) => {
                    p.kill(e.clone());
                    return Err(e);
                }
                Ok(Msg::Log { error, text }) => self.host.log(&self.name, error, text.trim_end_matches('\n')),
                Ok(Msg::Request { op, args }) => {
                    let mut reply = Out::new(to::REPLY);
                    match self.request(op, args) {
                        Ok(vals) => self.put(reply.u8(1), &vals),
                        Err(e) => reply.u8(0).text(&e),
                    };
                    // A nested call may have ended the process.
                    if p.dead.borrow().is_some() {
                        return Err(format!("its C# isn't running: {}", p.dead.borrow().clone().unwrap_or_default()));
                    }
                    if let Err(e) = p.send(&reply) {
                        let why = p.exit_reason();
                        p.kill(why.clone());
                        return Err(format!("{e}: {why}"));
                    }
                }
                Ok(Msg::Done { stats, values }) => {
                    if stats.out_of_memory {
                        self.host.memory_refused(&self.name);
                    }
                    p.stats(stats);
                    return Ok(values);
                }
                Ok(Msg::Fail { stats, message }) => {
                    if stats.out_of_memory {
                        self.host.memory_refused(&self.name);
                    }
                    p.stats(stats);

                    return Err(message);
                }
            }
        }
    }

    /// Writes values for the process, noting the functions it holds from now on.
    fn put<'o>(&self, out: &'o mut Out, vals: &[ScriptValue]) -> &'o mut Out {
        out.values_with(vals, &mut |f| {
            if let Some(n) = self.host.own_ref(&self.name, f).and_then(|id| self.proc.given.borrow().get(&id).copied()) {
                return Some((wire::func::PROCESS, n));
            }
            self.proc.held.borrow_mut().entry(f.id()).or_insert_with(|| (f.clone(), 0)).1 += 1;
            Some((if f.is_remote() { wire::func::REMOTE } else { wire::func::HOST }, f.id()))
        })
    }

    /// The function the process named in a value.
    fn func(&self, whose: u8, id: u64) -> Result<FuncRef, String> {
        match whose {
            wire::func::PROCESS => {
                // A delegate keeps its number, and its reference while somebody holds it.
                let known = self.proc.given_as.borrow().get(&id).copied();
                if let Some(f) = known.and_then(|k| self.host.held_ref(&self.name, k)) {
                    return Ok(f);
                }
                let f = self.host.new_ref(&self.name)?;
                self.proc.given.borrow_mut().insert(f.id(), id);
                self.proc.given_as.borrow_mut().insert(id, f.id());
                // The process may not have heard yet that its last reference went.
                self.proc.forgotten.borrow_mut().retain(|n| *n != id);
                Ok(f)
            }
            wire::func::HOST => self.proc.held.borrow().get(&id).map(|(f, _)| f.clone()).ok_or_else(|| "a function it doesn't hold".into()),
            _ => Err("unknown function kind".into()),
        }
    }

    fn flush_stderr(&self) {
        let lines = self.proc.stderr_new.lock().map(|mut l| std::mem::take(&mut *l)).unwrap_or_default();
        for l in lines {
            self.host.log(&self.name, true, format!(".NET: {l}"));
        }
    }

    /// How a call into another resource stands: `true` and its results, or `false` and the number to wait under
    /// ([`op::AWAIT`]).
    fn called(&self, called: Called) -> Vec<ScriptValue> {
        match called {
            Called::Done(results) => std::iter::once(ScriptValue::Bool(true)).chain(results).collect(),
            Called::Waits(w) => {
                let token = self.proc.next_token.get() + 1;
                self.proc.next_token.set(token);
                self.proc.waiting.borrow_mut().insert(token, w);
                vec![ScriptValue::Bool(false), ScriptValue::Int(token as i64)]
            }
        }
    }

    /// Serves one request of the resource's C#.
    fn request(&self, code: u8, args: Vec<ScriptValue>) -> Result<Vec<ScriptValue>, String> {
        let h = &self.host;
        let me = self.name.as_str();
        let id = |v: Result<u64, String>| v.map(|i| vec![ScriptValue::Int(i as i64)]);
        let mut it = args.into_iter();
        let mut next = || it.next();
        match code {
            op::ON => id(h.add_handler(me, &as_text(next().as_ref(), "the event name")?)),
            op::ON_CONNECTING => id(h.add_connecting_handler(me)),
            op::OFF => {
                h.remove(me, as_id(next().as_ref())?);
                Ok(vec![])
            }
            op::REGISTER_NET => h.register_net(me, &as_text(next().as_ref(), "the event name")?).map(|_| vec![]),
            op::EMIT => {
                let event = as_text(next().as_ref(), "the event name")?;
                let rest: Vec<ScriptValue> = std::iter::from_fn(&mut next).collect();
                h.trigger(&event, rest).map(|_| vec![]).map_err(|e| format!("TriggerEvent {event}: {e}"))
            }
            op::EXPORT => id(h.export(me, &as_text(next().as_ref(), "the export name")?)),
            op::CALL_EXPORT => {
                let target = as_text(next().as_ref(), "the resource name")?;
                let name = as_text(next().as_ref(), "the export name")?;
                let rest: Vec<ScriptValue> = std::iter::from_fn(&mut next).collect();
                Ok(self.called(h.start_export(&target, &name, rest)?))
            }
            op::CALL_REF => {
                let Some(ScriptValue::Func(f)) = next() else { return Err("expected a function".into()) };
                let rest: Vec<ScriptValue> = std::iter::from_fn(&mut next).collect();
                Ok(self.called(h.start_ref(&f, rest)?))
            }
            op::AWAIT => {
                let token = as_id(next().as_ref())?;
                let Some(ScriptValue::Func(settle)) = next() else { return Err("expected a function".into()) };
                let waiting = self.proc.waiting.borrow_mut().remove(&token).ok_or("nothing waits under that number")?;
                waiting.settle(settle);
                Ok(vec![])
            }
            op::CALL_REMOTE => {
                let (Some(ScriptValue::Func(f)), Some(ScriptValue::Func(settle))) = (next(), next()) else { return Err("expected two functions".into()) };
                let rest: Vec<ScriptValue> = std::iter::from_fn(&mut next).collect();
                h.call_remote(me, &f, &rest, settle).map(|_| vec![])
            }
            op::ANSWER => {
                let token = as_id(next().as_ref())?;
                let worked = matches!(next(), Some(ScriptValue::Bool(true)));
                let value = next().filter(|v| *v != ScriptValue::Nil);
                let reply = self.proc.answers.borrow_mut().remove(&token);
                if let Some(reply) = reply {
                    reply.answer(if worked { Ok(value.into_iter().collect()) } else { Err(opt_text(value.as_ref()).unwrap_or_default()) });
                }
                Ok(vec![])
            }
            op::REGISTER_COMMAND => {
                let name = as_text(next().as_ref(), "the command name")?;
                let restricted = matches!(next(), Some(ScriptValue::Bool(true)));
                id(h.register_command(me, &name, restricted))
            }
            op::STATE_GET => {
                let bag = as_text(next().as_ref(), "the bag name")?;
                let key = as_text(next().as_ref(), "the key")?;
                Ok(h.state_get(&bag, &key).into_iter().collect())
            }
            op::STATE_SET => {
                let bag = as_text(next().as_ref(), "the bag name")?;
                let key = as_text(next().as_ref(), "the key")?;
                let value = next().filter(|v| *v != ScriptValue::Nil);
                let replicated = !matches!(next(), Some(ScriptValue::Bool(false)));
                h.state_set(me, &bag, &key, value, replicated).map(|_| vec![])
            }
            op::ADD_STATE_HANDLER => {
                let key = opt_text(next().as_ref());
                let bag = opt_text(next().as_ref());
                id(h.add_state_handler(me, key, bag))
            }
            op::ADD_CONVAR_HANDLER => id(h.add_convar_handler(me, opt_text(next().as_ref()))),
            op::NATIVES => Ok(h.natives(me).iter().map(|n| ScriptValue::str(n)).collect()),
            op::NATIVE => {
                let path = as_text(next().as_ref(), "the native name")?;
                let top = path.split('.').next().unwrap_or_default();
                // These take Lua callbacks or coroutines; C# has its own forms (BaseScript, Delay).
                if matches!(top, "Citizen" | "CreateThread" | "SetTimeout" | "ClearTimeout" | "Wait") {
                    return Err(format!("{path} takes Lua functions; C# scripts use BaseScript's Tick and Delay instead"));
                }
                let rest: Vec<ScriptValue> = std::iter::from_fn(&mut next).collect();
                h.call_native(me, &path, rest)
            }
            op::CONNECTING_ACTION => {
                let token = as_id(next().as_ref())?;
                let kind = as_id(next().as_ref())?;
                let arg = next();
                let scope = self.proc.connecting.borrow().get(&token).cloned().ok_or("this connection is no longer pending")?;
                let action = match kind {
                    0 => ConnectingAction::Defer,
                    1 => ConnectingAction::Update(as_text(arg.as_ref(), "the message")?),
                    2 => ConnectingAction::Done(opt_text(arg.as_ref())),
                    3 => ConnectingAction::KickReason(as_text(arg.as_ref(), "the reason")?),
                    4 => match arg {
                        Some(ScriptValue::Table(t)) => ConnectingAction::Handover(t),
                        _ => return Err("handover takes a table".into()),
                    },
                    5 => ConnectingAction::PresentCard {
                        card: arg.ok_or("presentCard needs a card")?,
                        cb: match next() {
                            None | Some(ScriptValue::Nil) => None,
                            Some(ScriptValue::Func(f)) => Some(f),
                            Some(_) => return Err("presentCard's callback isn't a function".into()),
                        },
                    },
                    _ => return Err("unknown connection action".into()),
                };
                if kind == 2 {
                    self.proc.connecting.borrow_mut().remove(&token);
                }
                scope.apply(action).map(|_| vec![])
            }
            op::LOAD_FILE => {
                let path = as_text(next().as_ref(), "the file name")?;
                h.call_native(me, "LoadResourceFile", vec![ScriptValue::str(me), ScriptValue::str(&path)])
            }
            other => Err(format!("unknown request {other}")),
        }
    }
}

struct Inner {
    cfg: Config,
    limits: Limits,
    side: Side,
    resources: RefCell<BTreeMap<String, Rc<DnRes>>>,
}

impl Inner {
    fn get(&self, name: &str) -> Option<Rc<DnRes>> {
        self.resources.borrow().get(name).cloned()
    }
}

/// SixM's C# runtime, for [`sixm_lua_core::Engine::add_foreign`]. One per engine.
#[derive(Clone)]
pub struct DotNetRuntime {
    inner: Rc<Inner>,
}

impl DotNetRuntime {
    pub fn new(limits: Limits, side: Side, cfg: Config) -> Self {
        Self { inner: Rc::new(Inner { cfg, limits, side, resources: RefCell::default() }) }
    }

    /// Makes a C# runtime and adds it to `engine`, beside the runtimes already there.
    pub fn install(engine: &mut sixm_lua_core::Engine, cfg: Config) -> Self {
        let rt = Self::new(engine.limits(), engine.side(), cfg);
        engine.add_foreign(Rc::new(rt.clone()));
        rt
    }

    /// Resources with a running .NET process.
    pub fn resources(&self) -> Vec<String> {
        self.inner.resources.borrow().iter().filter(|(_, r)| r.proc.dead.borrow().is_none()).map(|(n, _)| n.clone()).collect()
    }

    /// Why `res`'s C# stopped running while the resource stayed started, if it did.
    pub fn failure(&self, res: &str) -> Option<String> {
        self.inner.get(res).and_then(|r| r.proc.dead.borrow().clone())
    }
}

impl Foreign for DotNetRuntime {
    fn handles(&self, file: &str) -> bool {
        self.inner.side == Side::Server && file.to_ascii_lowercase().ends_with(".net.dll")
    }

    fn language(&self) -> &'static str {
        "C#"
    }

    fn context_name(&self) -> &'static str {
        ".NET process"
    }

    fn create(&self, host: Host, res: &str) -> Result<(), String> {
        let memory = host.memory_limit(res).unwrap_or(self.inner.limits.memory);
        let proc = Proc::spawn(&self.inner.cfg, memory)?;
        let r = Rc::new(DnRes { name: res.to_string(), host, proc });
        let mut init = Out::new(to::INIT);
        init.u32(wire::VERSION)
            .text(res)
            .text(match self.inner.side {
                Side::Server => "server",
                Side::Client => "client",
            })
            .u64(r.host.now())
            .u64(memory.max(MIN_HEAP) as u64)
            .u32(self.inner.limits.threads.min(u32::MAX as usize) as u32);
        match r.exchange(init, self.inner.cfg.startup) {
            Ok(_) => {
                self.inner.resources.borrow_mut().insert(res.to_string(), r);
                Ok(())
            }
            Err(e) => {
                r.proc.kill(e.clone());
                Err(e)
            }
        }
    }

    fn run_file(&self, res: &str, file: &str, text: &[u8]) {
        let Some(r) = self.inner.get(res) else { return };
        let mut out = Out::new(to::LOAD);
        out.u64(r.host.now()).text(file).blob(text);
        if let Err(e) = r.exchange(out, self.inner.limits.start) {
            r.host.log(res, true, format!("{file}: {e}"));
        }
    }

    fn call(&self, res: &str, func: u64, args: Vec<ScriptValue>, source: Source, what: &str) {
        let Some(r) = self.inner.get(res) else { return };
        let mut out = Out::new(to::CALL);
        out.u64(r.host.now()).u64(func);
        source_fields(&mut out, source);
        r.put(&mut out, &args);
        if let Err(e) = r.exchange(out, r.budget(Entry::Function(func), self.inner.limits.call)) {
            r.host.log(res, true, format!("{what}: {e}"));
        }
    }

    fn call_connecting(&self, res: &str, func: u64, temp: u32, name: &str, scope: sixm_lua_core::ConnectingScope) -> Result<(), String> {
        if self.inner.side != Side::Server {
            return Err("playerConnecting is server-only".into());
        }
        let r = self.inner.get(res).ok_or("its resource stopped")?;
        let token = r.proc.next_token.get() + 1;
        r.proc.next_token.set(token);
        {
            let mut open = r.proc.connecting.borrow_mut();
            while open.len() >= MAX_CONNECTING {
                open.pop_first();
            }
            open.insert(token, scope);
        }
        let mut out = Out::new(to::CONNECTING);
        out.u64(r.host.now()).u64(func).u32(temp).text(name).u64(token);
        r.exchange(out, r.budget(Entry::Function(func), self.inner.limits.call)).map(|_| ())
    }

    fn call_export(&self, res: &str, func: u64, args: Vec<ScriptValue>) -> Result<Vec<ScriptValue>, String> {
        let r = self.inner.get(res).ok_or("its resource stopped")?;
        let mut out = Out::new(to::CALL);
        out.u64(r.host.now()).u64(func);
        source_fields(&mut out, Source::None);
        r.put(&mut out, &args);
        r.exchange(out, r.budget(Entry::Function(func), self.inner.limits.call))
    }

    fn call_ref(&self, res: &str, func: u64, args: Vec<ScriptValue>) -> Result<Vec<ScriptValue>, String> {
        let r = self.inner.get(res).ok_or("its resource stopped")?;
        let n = r.proc.given.borrow().get(&func).copied().ok_or("it was let go")?;
        let mut out = Out::new(to::CALL_REF);
        out.u64(r.host.now()).u64(n);
        r.put(&mut out, &args);
        r.exchange(out, r.budget(Entry::Reference, self.inner.limits.call))
    }

    fn call_net(&self, res: &str, func: u64, args: Vec<ScriptValue>, source: Source, reply: Reply) {
        let Some(r) = self.inner.get(res) else { return reply.answer(Err("its resource stopped".into())) };
        let Some(n) = r.proc.given.borrow().get(&func).copied() else { return reply.answer(Err("it was let go".into())) };
        let token = r.proc.next_token.get() + 1;
        r.proc.next_token.set(token);
        r.proc.answers.borrow_mut().insert(token, reply);
        let mut out = Out::new(to::CALL_NET);
        out.u64(r.host.now()).u64(n);
        source_fields(&mut out, source);
        out.u64(token);
        r.put(&mut out, &args);
        let result = match r.exchange(out, r.budget(Entry::Reference, self.inner.limits.call)) {
            Ok(v) if v.first() == Some(&ScriptValue::Bool(false)) => return, // op::ANSWER follows
            Ok(v) => Ok(v.into_iter().skip(1).filter(|v| *v != ScriptValue::Nil).collect()),
            Err(e) => Err(e),
        };
        let reply = r.proc.answers.borrow_mut().remove(&token);
        if let Some(reply) = reply {
            reply.answer(result);
        } else if let Err(e) = result {
            r.host.log(res, true, format!("function called from elsewhere: {e}"));
        }
    }

    fn call_waiting(&self, res: &str, func: u64, args: Vec<ScriptValue>, export: bool, reply: Reply) {
        if export {
            // An export's Task isn't awaited: Calls.cs says so.
            reply.answer(self.call_export(res, func, args));
        } else {
            self.call_net(res, func, args, Source::None, reply);
        }
    }

    fn forget_ref(&self, res: &str, func: u64) {
        if let Some(r) = self.inner.get(res) {
            if let Some(n) = r.proc.given.borrow_mut().remove(&func) {
                // Unless the number has a newer reference.
                let mut newest = r.proc.given_as.borrow_mut();
                if newest.get(&n) == Some(&func) {
                    newest.remove(&n);
                    r.proc.forgotten.borrow_mut().push(n);
                }
            }
        }
    }

    fn tick(&self, now: u64) {
        let all: Vec<Rc<DnRes>> = self.inner.resources.borrow().values().cloned().collect();
        for r in all {
            if r.proc.dead.borrow().is_some() || self.inner.get(&r.name).is_none_or(|x| !Rc::ptr_eq(&x, &r)) {
                continue;
            }
            let due = !r.proc.forgotten.borrow().is_empty() || r.proc.next_wake.get().is_some_and(|w| w <= now) || now.saturating_sub(r.proc.last_tick.get()) >= IDLE_TICK_MS;
            if !due {
                continue;
            }
            r.proc.last_tick.set(now);
            let mut out = Out::new(to::TICK);
            let forgotten = r.proc.forgotten.take();
            out.u64(now).u32(forgotten.len() as u32);
            for n in forgotten {
                out.u64(n);
            }
            if let Err(e) = r.exchange(out, r.budget(Entry::Tick, self.inner.limits.call)) {
                r.host.log(&r.name, true, format!("tick: {e}"));
            }
        }
    }

    fn stop(&self, res: &str) {
        // If code of the resource is running (it is stopping itself), the process ends when it returns.
        if let Some(r) = self.inner.resources.borrow_mut().remove(res) {
            if r.proc.deadline.get().is_none() {
                r.proc.close();
            }
        }
    }

    fn collect(&self, res: &str, start: bool) -> bool {
        let Some(r) = self.inner.get(res).filter(|r| r.proc.dead.borrow().is_none()) else { return true };
        let mut out = Out::new(to::COLLECT);
        out.u8(start.into());
        // Its pauses are short, but the resource didn't ask for this one, so it isn't ended for a slow one.
        match r.exchange(out, self.inner.limits.call.max(COLLECT_BUDGET)) {
            Ok(done) => done != [ScriptValue::Bool(false)],
            Err(e) => {
                r.host.log(res, true, format!("garbage collection: {e}"));
                true
            }
        }
    }

    fn stats(&self, res: &str) -> Option<(usize, usize, u64)> {
        let r = self.inner.get(res)?;
        Some((r.proc.memory.get(), r.proc.timers.get(), r.proc.overruns.get()))
    }
}

/// The managed host's files, for release packaging and tests: `dotnet/` in the repository.
pub fn managed_source_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../dotnet")
}
