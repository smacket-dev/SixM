//! SixM v0.4: records what scripts do over some frames or seconds: every script file, thread, event handler, command,
//! export and timer that runs, in Lua, JavaScript and C#. `profiler view` sums it up; `profiler save` writes a file
//! that Chrome's trace viewers open (`chrome://tracing`, ui.perfetto.dev, speedscope).
//!
//! It costs one check per call into a script while it isn't recording. While it is, it measures its own time and leaves
//! that out of the scripts' figures.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use mlua::{ffi, Thread};

/// The most entries kept for the file. Later ones still count in the summary.
pub const MAX_ENTRIES: usize = 200_000;
/// The most frames and the longest time one recording takes.
pub const MAX_FRAMES: u32 = 36_000;
pub const MAX_SECONDS: u32 = 300;
/// The most different names; the rest share one.
const MAX_NAMES: usize = 5_000;
/// The longest name, in characters.
const MAX_NAME: usize = 96;
/// How deep a script's own scopes (`ProfilerEnterScope`) may nest.
const MAX_SCOPES: usize = 64;
/// The resource name of the profiler's own lines in the log.
pub const LOG_NAME: &str = "profiler";

/// What a recording stops at by itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Until {
    Frames(u32),
    Time(Duration),
}

struct Entry {
    resource: u32,
    name: u32,
    start_ns: u64,
    ns: u64,
}

struct Open {
    resource: u32,
    name: u32,
    start: Instant,
    /// Time in entries within this one, and in the profiler for them.
    inside_ns: u64,
    /// Made by `ProfilerEnterScope`.
    scope: bool,
}

/// What one name added up to.
#[derive(Clone, Copy, Default)]
struct Sum {
    calls: u64,
    ns: u64,
    own_ns: u64,
    max_ns: u64,
}

/// A recording, running or finished.
struct Profile {
    began: Instant,
    until: Until,
    names: Vec<String>,
    ids: HashMap<String, u32>,
    entries: Vec<Entry>,
    left_out: u64,
    open: Vec<Open>,
    sums: HashMap<(u32, u32), Sum>,
    /// When each frame began, in ns since `began`.
    frames: Vec<u64>,
    ns: u64,
    /// The profiler's own time.
    cost_ns: u64,
}

fn ns(d: Duration) -> u64 {
    u64::try_from(d.as_nanos()).unwrap_or(u64::MAX)
}

impl Profile {
    fn new(until: Until) -> Self {
        Self {
            began: Instant::now(),
            until,
            names: Vec::new(),
            ids: HashMap::new(),
            entries: Vec::new(),
            left_out: 0,
            open: Vec::new(),
            sums: HashMap::new(),
            frames: Vec::new(),
            ns: 0,
            cost_ns: 0,
        }
    }

    fn id(&mut self, name: &str) -> u32 {
        if let Some(id) = self.ids.get(name) {
            return *id;
        }
        let name = if self.names.len() >= MAX_NAMES { "(other)" } else { name };
        if let Some(id) = self.ids.get(name) {
            return *id;
        }
        let id = self.names.len() as u32;
        self.names.push(name.to_string());
        self.ids.insert(name.to_string(), id);
        id
    }

    /// `at` is when the hook was called: the time until the entry really starts is the profiler's.
    fn enter(&mut self, resource: &str, name: &str, scope: bool, at: Instant) {
        let (resource, name) = (self.id(resource), self.id(name));
        let start = Instant::now();
        self.cost_ns += ns(start - at);
        if let Some(outer) = self.open.last_mut() {
            outer.inside_ns += ns(start - at);
        }
        self.open.push(Open { resource, name, start, inside_ns: 0, scope });
    }

    fn leave(&mut self, at: Instant) {
        let Some(o) = self.open.pop() else { return };
        let took = ns(at - o.start);
        let sum = self.sums.entry((o.resource, o.name)).or_default();
        sum.calls += 1;
        sum.ns += took;
        sum.own_ns += took.saturating_sub(o.inside_ns);
        sum.max_ns = sum.max_ns.max(took);
        if self.entries.len() < MAX_ENTRIES {
            let start_ns = ns(o.start.saturating_duration_since(self.began));
            self.entries.push(Entry { resource: o.resource, name: o.name, start_ns, ns: took });
        } else {
            self.left_out += 1;
        }
        let cost = ns(at.elapsed());
        self.cost_ns += cost;
        if let Some(outer) = self.open.last_mut() {
            outer.inside_ns += took + cost;
        }
    }

    /// The resource and name of an entry or sum.
    fn names_of(&self, resource: u32, name: u32) -> (&str, &str) {
        (&self.names[resource as usize], &self.names[name as usize])
    }

    fn summary(&self, rows: usize) -> Vec<String> {
        let ms = |ns: u64| ns as f64 / 1e6;
        let frames = self.frames.len().max(1) as u64;
        let calls: u64 = self.sums.values().map(|s| s.calls).sum();
        let own: u64 = self.sums.values().map(|s| s.own_ns).sum();
        let mut out = vec![format!(
            "{} frames in {:.2} s: {calls} calls, {:.2} ms of script time ({:.3} ms a frame)",
            self.frames.len(), self.ns as f64 / 1e9, ms(own), ms(own / frames),
        )];
        let mut all: Vec<_> = self.sums.iter().collect();
        all.sort_by(|a, b| b.1.own_ns.cmp(&a.1.own_ns).then_with(|| self.names_of(a.0.0, a.0.1).cmp(&self.names_of(b.0.0, b.0.1))));
        if !all.is_empty() {
            out.push(format!("{:>9} {:>9} {:>8} {:>8}  what", "own ms", "total ms", "max ms", "calls"));
        }
        for ((resource, name), s) in all.iter().take(rows) {
            let (resource, name) = self.names_of(*resource, *name);
            out.push(format!("{:>9.3} {:>9.3} {:>8.3} {:>8}  [{resource}] {name}", ms(s.own_ns), ms(s.ns), ms(s.max_ns), s.calls));
        }
        if all.len() > rows {
            out.push(format!("and {} more; save the profile to see them", all.len() - rows));
        }
        if self.left_out > 0 {
            out.push(format!("{} calls past the first {MAX_ENTRIES} count here but aren't in the file", self.left_out));
        }
        out.push(format!("The profiler itself took {:.3} ms, not counted above ({:.3}% of the time recorded).", ms(self.cost_ns), 100.0 * self.cost_ns as f64 / self.ns.max(1) as f64));
        out
    }

    /// Writes the trace event format: complete events (`X`), one line for the frames and one for the scripts.
    fn write_json(&self, out: &mut impl Write, side: &str) -> std::io::Result<()> {
        write!(out, "{{\"displayTimeUnit\":\"ms\",\"otherData\":{{\"program\":\"SixM\",\"side\":\"{side}\",\"calls_left_out\":{},\"profiler_ms\":{:.3}}},\"traceEvents\":[", self.left_out, self.cost_ns as f64 / 1e6)?;
        write!(out, "{{\"name\":\"process_name\",\"ph\":\"M\",\"pid\":1,\"tid\":1,\"args\":{{\"name\":\"SixM {side}\"}}}}")?;
        for (tid, name) in [(1, "frames"), (2, "scripts")] {
            write!(out, ",\n{{\"name\":\"thread_name\",\"ph\":\"M\",\"pid\":1,\"tid\":{tid},\"args\":{{\"name\":\"{name}\"}}}}")?;
        }
        let us = |ns: u64| ns as f64 / 1e3;
        for (i, start) in self.frames.iter().enumerate() {
            let end = self.frames.get(i + 1).copied().unwrap_or(self.ns).max(*start);
            write!(out, ",\n{{\"name\":\"frame\",\"cat\":\"frame\",\"ph\":\"X\",\"pid\":1,\"tid\":1,\"ts\":{:.3},\"dur\":{:.3},\"args\":{{\"frame\":{}}}}}", us(*start), us(end - start), i + 1)?;
        }
        let mut order: Vec<&Entry> = self.entries.iter().collect();
        // Outer entries first where two start together, as the viewers want them.
        order.sort_by_key(|e| (e.start_ns, std::cmp::Reverse(e.ns)));
        let quoted: Vec<String> = self.names.iter().map(|n| quote(n)).collect();
        for e in order {
            let (resource, name) = (&quoted[e.resource as usize], &quoted[e.name as usize]);
            write!(out, ",\n{{\"name\":{name},\"cat\":{resource},\"ph\":\"X\",\"pid\":1,\"tid\":2,\"ts\":{:.3},\"dur\":{:.3},\"args\":{{\"resource\":{resource}}}}}", us(e.start_ns), us(e.ns))?;
        }
        out.write_all(b"\n]}\n")
    }
}

/// `s` as a JSON string.
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A name with control characters out and no longer than [`MAX_NAME`].
fn tidy(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(MAX_NAME).collect()
}

/// The engine's profiler.
#[derive(Default)]
pub(crate) struct Profiler {
    on: Cell<bool>,
    running: RefCell<Option<Profile>>,
    done: RefCell<Option<Profile>>,
    /// What the next entry is, set just before it.
    label: RefCell<Option<String>>,
}

impl Profiler {
    pub fn is_recording(&self) -> bool {
        self.on.get()
    }

    /// Names the next entry. [`Self::unlabel`] must follow the call, in case it entered nothing.
    #[inline]
    pub fn label(&self, name: impl FnOnce() -> String) {
        if self.on.get() {
            let at = Instant::now();
            *self.label.borrow_mut() = Some(tidy(&name()));
            self.charge(at);
        }
    }

    #[inline]
    pub fn unlabel(&self) {
        if self.on.get() {
            self.label.borrow_mut().take();
        }
    }

    /// Counts the time since `at` as the profiler's.
    fn charge(&self, at: Instant) {
        if let Some(p) = self.running.borrow_mut().as_mut() {
            let cost = ns(at.elapsed());
            p.cost_ns += cost;
            if let Some(outer) = p.open.last_mut() {
                outer.inside_ns += cost;
            }
        }
    }

    /// Code of `resource` starts. `unnamed` is what it is without a label.
    #[inline]
    pub fn enter(&self, resource: &str, unnamed: &str) {
        if self.on.get() {
            let at = Instant::now();
            let label = self.label.borrow_mut().take();
            if let Some(p) = self.running.borrow_mut().as_mut() {
                p.enter(resource, label.as_deref().unwrap_or(unnamed), false, at);
            }
        }
    }

    /// What started last ends, with the scopes it left open.
    #[inline]
    pub fn leave(&self) {
        if self.on.get() {
            let at = Instant::now();
            if let Some(p) = self.running.borrow_mut().as_mut() {
                while p.open.last().is_some_and(|o| o.scope) {
                    p.leave(at);
                }
                p.leave(at);
            }
        }
    }

    /// `ProfilerEnterScope`.
    pub fn enter_scope(&self, resource: &str, name: &str) {
        if self.on.get() {
            let at = Instant::now();
            if let Some(p) = self.running.borrow_mut().as_mut() {
                // Past the limit the scope isn't recorded, and its end closes the one around it.
                if !p.open.is_empty() && p.open.iter().rev().take_while(|o| o.scope).count() < MAX_SCOPES {
                    p.enter(resource, &tidy(name), true, at);
                }
            }
        }
    }

    /// `ProfilerExitScope`. Never ends more than a script's own scope.
    pub fn exit_scope(&self) {
        if self.on.get() {
            let at = Instant::now();
            if let Some(p) = self.running.borrow_mut().as_mut() {
                if p.open.last().is_some_and(|o| o.scope) {
                    p.leave(at);
                }
            }
        }
    }

    /// A host tick begins. Returns what to log if that ends the recording.
    pub fn frame(&self) -> Option<String> {
        if !self.on.get() {
            return None;
        }
        let over = {
            let mut running = self.running.borrow_mut();
            let p = running.as_mut()?;
            let at = p.began.elapsed();
            let over = match p.until {
                Until::Frames(n) => p.frames.len() >= n as usize,
                Until::Time(t) => at >= t || p.frames.len() >= MAX_FRAMES as usize,
            } || at >= Duration::from_secs(MAX_SECONDS.into());
            if !over {
                p.frames.push(ns(at));
            }
            over
        };
        over.then(|| self.stop()).flatten()
    }

    fn start(&self, until: Until) {
        self.label.borrow_mut().take();
        *self.running.borrow_mut() = Some(Profile::new(until));
        self.on.set(true);
    }

    fn stop(&self) -> Option<String> {
        self.on.set(false);
        let mut p = self.running.borrow_mut().take()?;
        p.ns = ns(p.began.elapsed());
        p.open.clear();
        let text = format!("recorded {} frames in {:.2} s; `profiler view` sums it up, `profiler save <file>` keeps it", p.frames.len(), p.ns as f64 / 1e9);
        *self.done.borrow_mut() = Some(p);
        Some(text)
    }

    /// The `profiler` console command. Files go into `dir`.
    pub fn command(&self, args: &[String], dir: &Path, side: &str) -> Result<Vec<String>, String> {
        let done = || self.done.borrow();
        let none = || "nothing recorded yet: `profiler record 500` records 500 frames".to_string();
        let word = args.first().map(|a| a.to_ascii_lowercase()).unwrap_or_default();
        match (word.as_str(), &args[args.len().min(1)..]) {
            ("" | "help", _) => Ok([
                "profiler record <frames>   record that many frames",
                "profiler record <n>s       record for n seconds",
                "profiler stop              end the recording now",
                "profiler status            what it is doing",
                "profiler view              sum up the last recording",
                "profiler save <file>       save it for chrome://tracing or ui.perfetto.dev (saveJSON is the same)",
            ].map(String::from).to_vec()),
            ("status", _) => Ok(vec![match (self.running.borrow().as_ref(), done().as_ref()) {
                (Some(p), _) => {
                    let of = match p.until {
                        Until::Frames(n) => format!(" of {n}"),
                        Until::Time(t) => format!(", until {} s", t.as_secs()),
                    };
                    format!("recording: {} frames{of}, {} calls", p.frames.len(), p.entries.len() as u64 + p.left_out)
                }
                (None, Some(p)) => format!("not recording; the last recording has {} frames and {} calls", p.frames.len(), p.entries.len() as u64 + p.left_out),
                (None, None) => "not recording".into(),
            }]),
            ("record", [amount]) => {
                if self.on.get() {
                    return Err("already recording: `profiler stop` ends it".into());
                }
                let until = parse_until(amount)?;
                self.start(until);
                Ok(vec![match until {
                    Until::Frames(n) => format!("recording {n} frames"),
                    Until::Time(t) => format!("recording for {} s", t.as_secs()),
                }])
            }
            ("record", _) => Err("usage: profiler record <frames> or profiler record <seconds>s".into()),
            ("stop", _) => self.stop().map(|t| vec![t]).ok_or_else(|| "not recording".into()),
            ("view", _) => done().as_ref().map(|p| p.summary(20)).ok_or_else(none),
            ("save" | "savejson", [name]) => {
                let done = done();
                let p = done.as_ref().ok_or_else(none)?;
                let name = file_name(name)?;
                let path = dir.join(&name);
                std::fs::create_dir_all(dir).map_err(|e| format!("can't make the folder {}: {e}", folder(dir)))?;
                let file = std::fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e| match e.kind() {
                    std::io::ErrorKind::AlreadyExists => format!("{name} exists already: pick another name"),
                    _ => format!("can't write {name}: {e}"),
                })?;
                let mut out = std::io::BufWriter::new(file);
                if let Err(e) = p.write_json(&mut out, side).and_then(|()| out.flush()) {
                    drop(out);
                    let _ = std::fs::remove_file(&path);
                    return Err(format!("can't write {name}: {e}"));
                }
                Ok(vec![format!("saved {name} in SixM's {} folder; open it with chrome://tracing or ui.perfetto.dev", folder(dir))])
            }
            ("save" | "savejson", _) => Err("usage: profiler save <file name>".into()),
            (other, _) => Err(format!("no profiler command `{}`: try `profiler help`", tidy(other))),
        }
    }
}

/// A folder's name without the way to it, which can hold the player's account name.
fn folder(dir: &Path) -> String {
    dir.file_name().map_or_else(|| "profiles".into(), |n| n.to_string_lossy().into_owned())
}

fn parse_until(text: &str) -> Result<Until, String> {
    let bad = || format!("record 1 to {MAX_FRAMES} frames, or 1s to {MAX_SECONDS}s");
    let (digits, time) = match text.strip_suffix(['s', 'S']) {
        Some(d) => (d, true),
        None => (text, false),
    };
    let n: u32 = digits.parse().map_err(|_| bad())?;
    match time {
        true if (1..=MAX_SECONDS).contains(&n) => Ok(Until::Time(Duration::from_secs(n.into()))),
        false if (1..=MAX_FRAMES).contains(&n) => Ok(Until::Frames(n)),
        _ => Err(bad()),
    }
}

/// `name` as a file in the profiles folder: a plain name, `.json` added if it has no such ending.
fn file_name(name: &str) -> Result<String, String> {
    let ok = !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('.')
        && !name.ends_with('.')
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'));
    let stem = name.split('.').next().unwrap_or_default().to_ascii_lowercase();
    // Windows keeps these names for devices, whatever their ending.
    let device = matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || (stem.len() == 4 && (stem.starts_with("com") || stem.starts_with("lpt")) && stem.as_bytes()[3].is_ascii_digit());
    if !ok || device {
        return Err("use a plain file name of letters, digits, `-`, `_` and `.`, without a folder".into());
    }
    Ok(if name.to_ascii_lowercase().ends_with(".json") { name.to_string() } else { format!("{name}.json") })
}

/// What a Lua thread is: the file and line of the outermost function of a resource's own in it.
pub(crate) fn thread_name(thread: &Thread) -> String {
    let state = thread.state();
    // SAFETY: `thread` keeps its Lua state alive, and the engine runs on this OS thread only. The thread is not
    // running: it was just taken off the waiting list. `lua_getstack` and `lua_getinfo` with "S" only read it and
    // raise no Lua errors. For a thread that hasn't begun, its function is the first thing on its stack; it is
    // copied to the top (a new thread has LUA_MINSTACK free slots) and `lua_getinfo` with ">" takes it off again.
    // `source` points into a function's prototype, which the thread keeps alive while the text is copied here.
    unsafe {
        let mut ar: ffi::lua_Debug = std::mem::zeroed();
        let mut name = None;
        if ffi::lua_getstack(state, 0, &mut ar) == 0 {
            if ffi::lua_gettop(state) >= 1 && ffi::lua_isfunction(state, 1) != 0 && ffi::lua_checkstack(state, 1) != 0 {
                ffi::lua_pushvalue(state, 1);
                if ffi::lua_getinfo(state, c">S".as_ptr(), &mut ar) != 0 {
                    name = place(&ar);
                }
            }
        } else {
            // Deep stacks: the outermost 1 of at most 200 frames is good enough for a name.
            for level in 0..200 {
                if ffi::lua_getstack(state, level, &mut ar) == 0 {
                    break;
                }
                if ffi::lua_getinfo(state, c"S".as_ptr(), &mut ar) != 0 {
                    name = place(&ar).or(name);
                }
            }
        }
        name.unwrap_or_else(|| "thread".into())
    }
}

/// `thread main.lua:12`, or `None` for C and SixM's own Lua code.
///
/// # Safety
/// `ar` was filled in by `lua_getinfo` with "S" and its function is still alive.
unsafe fn place(ar: &ffi::lua_Debug) -> Option<String> {
    if ar.source.is_null() {
        return None;
    }
    let source = std::ffi::CStr::from_ptr(ar.source).to_string_lossy();
    let file = source.strip_prefix('@')?;
    let file = file.split_once('/').map_or(file, |(_, f)| f);
    Some(format!("thread {file}:{}", ar.linedefined))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Folder(std::path::PathBuf);

    impl Folder {
        fn new() -> Self {
            static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Self(std::env::temp_dir().join(format!("sixm-profiler-{}-{n}", std::process::id())))
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn args(line: &str) -> Vec<String> {
        line.split_whitespace().map(String::from).collect()
    }

    fn run(p: &Profiler, line: &str, dir: &Path) -> Result<Vec<String>, String> {
        p.command(&args(line), dir, "server")
    }

    #[test]
    fn records_frames_and_nested_calls() {
        let dir = Folder::new();
        let p = Profiler::default();
        p.enter("a", "x"); // before the recording: ignored
        assert!(run(&p, "view", &dir.0).is_err());
        run(&p, "record 2", &dir.0).unwrap();
        p.leave();
        assert!(run(&p, "record 2", &dir.0).is_err());
        for _ in 0..2 {
            assert!(p.frame().is_none());
            p.label(|| "event \"hi\"\n".into());
            p.enter("a", "x");
            std::thread::sleep(Duration::from_millis(2));
            p.enter("b", "timers");
            p.enter_scope("b", "mine");
            std::thread::sleep(Duration::from_millis(2));
            p.leave(); // ends the scope too
            p.exit_scope(); // `a` isn't a scope: ignored
            p.leave();
        }
        assert!(p.frame().unwrap().contains("recorded 2 frames"));
        assert!(!p.is_recording());
        p.enter("a", "late");
        p.leave();
        let done = p.done.borrow();
        let d = done.as_ref().unwrap();
        assert_eq!(d.entries.len(), 6);
        let of = |r: &str, n: &str| d.sums[&(d.ids[r], d.ids[n])];
        let (outer, inner, scope) = (of("a", "event \"hi\""), of("b", "timers"), of("b", "mine"));
        assert_eq!((outer.calls, inner.calls, scope.calls), (2, 2, 2));
        assert!(outer.ns >= inner.ns + outer.own_ns && inner.ns >= scope.ns);
        assert!(outer.own_ns >= 4_000_000 && scope.own_ns >= 4_000_000 && inner.own_ns < 1_000_000, "{}", inner.own_ns);
        assert!(d.cost_ns > 0);
        drop(done);

        let said = run(&p, "save one", &dir.0).unwrap();
        assert!(!said[0].contains(std::env::temp_dir().to_str().unwrap()), "{said:?}");
        assert!(run(&p, "saveJSON one.json", &dir.0).unwrap_err().contains("exists"));
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&dir.0.join("one.json")).unwrap()).unwrap();
        let events = v["traceEvents"].as_array().unwrap();
        let scripts: Vec<_> = events.iter().filter(|e| e["ph"] == "X" && e["tid"] == 2).collect();
        assert_eq!(scripts.len(), 6);
        assert_eq!(scripts[0]["name"], "event \"hi\"");
        assert_eq!(scripts[0]["cat"], "a");
        // Inner calls lie within outer ones, which is how the viewers nest them.
        let span = |e: &serde_json::Value| (e["ts"].as_f64().unwrap(), e["ts"].as_f64().unwrap() + e["dur"].as_f64().unwrap());
        for w in [0, 1, 3, 4] {
            let (o, i) = (span(scripts[w]), span(scripts[w + 1]));
            assert!(o.0 <= i.0 && i.1 <= o.1 + 0.002, "{o:?} {i:?}");
        }
        assert_eq!(events.iter().filter(|e| e["ph"] == "X" && e["tid"] == 1).count(), 2);
    }

    #[test]
    fn stays_within_its_limits() {
        let dir = Folder::new();
        let p = Profiler::default();
        run(&p, "record 300s", &dir.0).unwrap();
        p.enter("a", "x");
        for i in 0..MAX_NAMES + 50 {
            p.enter_scope("a", &format!("{i}{}", "é".repeat(500)));
            p.exit_scope();
        }
        for _ in 0..1000 {
            p.enter_scope("a", "deep");
        }
        p.leave();
        for _ in 0..MAX_ENTRIES {
            p.enter("a", "x");
            p.leave();
        }
        p.stop();
        let d = p.done.borrow();
        let d = d.as_ref().unwrap();
        assert!(d.names.len() <= MAX_NAMES + 1 && d.names.iter().all(|n| n.chars().count() <= MAX_NAME));
        assert_eq!(d.entries.len(), MAX_ENTRIES);
        assert_eq!(d.left_out, (MAX_NAMES + 50 + MAX_SCOPES + 1) as u64);
        assert!(d.summary(20).len() <= 26);
    }

    #[test]
    fn refuses_bad_amounts_and_file_names() {
        let dir = Folder::new();
        let p = Profiler::default();
        for bad in ["record", "record 0", "record -1", "record 0s", "record 301s", "record 36001", "record x", "nope", "stop", "save x"] {
            assert!(run(&p, bad, &dir.0).is_err(), "{bad}");
        }
        for bad in ["", "..", "../x", "a/b", "a\\b", "C:x", ".x", "x.", "con", "NUL.json", "com1.json", "a b"] {
            assert!(file_name(bad).is_err(), "{bad}");
        }
        assert_eq!(file_name("lag.JSON").unwrap(), "lag.JSON");
        assert_eq!(file_name("lag-1").unwrap(), "lag-1.json");
    }
}
