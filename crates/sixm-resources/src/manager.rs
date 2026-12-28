//! Starting, stopping, restarting and refreshing resources.
//!
//! The commands follow FiveM's public
//! [server commands](https://docs.fivem.net/docs/server-manual/server-commands/) page:
//!
//! - `start <name>` starts a resource if it is stopped.
//! - `stop <name>` stops a resource if it is started.
//! - `restart <name>` restarts a resource if it is started.
//! - `ensure <name>` restarts a resource if it is started and starts it if not.
//! - `refresh` rescans the resources folder so new and changed resources can be started.
//!
//! Each of the first four also accepts a category such as `[cars]`, meaning every resource
//! in that category folder, at any depth.
//!
//! SixM rules on top of that page, which says nothing about dependencies:
//!
//! - Starting a resource starts its dependencies first, in the activation plan's order.
//! - Stopping a resource first stops everything that depends on it, newest first.
//!   Restarting a resource does the same, then starts those dependents again.
//! - Starting uses the latest scan. A running resource keeps the copy it was started
//!   with (its deployment) until it is started again, so `refresh` never changes or stops
//!   anything that runs.
//! - A start either fully succeeds or is rolled back: when a resource or one of the
//!   dependencies started for it fails, every resource that command started is stopped
//!   again, newest first.
//! - A restart only stops anything once the new copies have passed their checks, with every script
//!   of what will start read into memory. If a new copy fails while starting, the last good deployment
//!   is started again from the scripts it was started with, whatever the disk holds by then, and so are
//!   the resources that depend on it.
//!
//! [`Runtime`] is the hook a script runtime implements to load a resource and to release its
//! timers, handlers, exports, entities and permissions on teardown. The server uses the Lua
//! runtime in the `sixm-lua` crate. [`NoRuntime`] accepts every start and runs nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::discover::{discover, Discovery, Resource};

/// A script a manifest names, and its bytes. Shared, as a running resource keeps what it was started with.
pub type Source = (String, Arc<[u8]>);

/// Ordered script entry bytes for starting one specific resource: read ahead of a restart, or kept since its start.
#[derive(Clone)]
pub struct PreparedRestartSources {
    name: String,
    path: std::path::PathBuf,
    sources: Vec<Source>,
}

impl PreparedRestartSources {
    pub fn new(resource: &Resource, sources: Vec<Source>) -> Self {
        Self { name: resource.name.clone(), path: resource.path.clone(), sources }
    }

    fn checks(&self) -> (bool, bool) {
        let has = |extension: &str| self.sources.iter().any(|(file, _)| {
            file.rsplit_once('.').is_some_and(|(_, suffix)| suffix.eq_ignore_ascii_case(extension))
        });
        (has("lua"), has("js"))
    }

    pub fn into_sources(self, resource: &Resource) -> Result<Vec<Source>, String> {
        if self.name != resource.name || self.path != resource.path {
            return Err("prepared script source does not match restart target".into());
        }
        Ok(self.sources)
    }
}

const MAX_RESTART_RESOURCES: usize = 32;
const MAX_RESTART_ENTRIES: usize = 256;
const MAX_RESTART_DEPENDENCY_EDGES: usize = 4096;
const MAX_RESTART_SOURCE_BYTES: u64 = 32 * 1024 * 1024;

/// One budget shared by a restart target and all dependencies staged with it.
pub struct RestartSourceBudget {
    entries_left: usize,
    bytes_left: u64,
}

impl RestartSourceBudget {
    /// Reserve one entry before reading it and return the remaining read budget.
    pub fn next_entry(&mut self) -> Result<u64, &'static str> {
        if self.entries_left == 0 {
            return Err("restart source preparation exceeds 256 script entries");
        }
        self.entries_left -= 1;
        Ok(self.bytes_left)
    }

    pub fn record_bytes(&mut self, size: u64) -> Result<(), &'static str> {
        self.bytes_left = self.bytes_left.checked_sub(size).ok_or("restart source byte budget exhausted")?;
        Ok(())
    }
}

/// Host-stdin information only: no sources are retained by a preview.
#[derive(Debug)]
pub struct RestartPreview {
    pub target_lua_checked: bool,
    pub target_js_staged: bool,
    pub dependencies_prepared: usize,
    pub dependency_lua_checked: bool,
    pub dependency_js_staged: bool,
    pub stop_order: Vec<String>,
}

struct RestartActivation {
    /// What the target needs started, itself last.
    order: Vec<String>,
    /// The scripts of those, of the running dependents and of what these newly need.
    prepared: BTreeMap<String, PreparedRestartSources>,
}

/// What actually loads and unloads resources. The manager decides the order; a runtime
/// does the work.
pub trait Runtime {
    /// Loads `resource`. Every dependency is already running. Returning an error means
    /// nothing of the resource is left loaded: the manager does not call [`Runtime::stop`]
    /// for it.
    fn start(&mut self, resource: &Resource) -> Result<(), String>;
    /// Teardown: unloads a running resource and releases everything it owns. Called
    /// after every resource that depends on it has stopped. Cannot fail.
    fn stop(&mut self, resource: &Resource);

    /// Runtime-specific total source limit, further capped by the manager.
    fn restart_source_limit(&self) -> u64 { MAX_RESTART_SOURCE_BYTES }

    /// Optional read-only check before replacing a running target. No lifecycle calls have run.
    fn preflight_restart(
        &self, _resource: &Resource, _budget: &mut RestartSourceBudget,
    ) -> Result<Option<PreparedRestartSources>, String> { Ok(None) }

    fn start_prepared(&mut self, _resource: &Resource, _prepared: PreparedRestartSources) -> Result<(), String> {
        Err("runtime cannot start prepared scripts".into())
    }

    /// The scripts running `resource` was started with, to start that copy again. `None`: they aren't kept, and
    /// [`Runtime::start`] does it.
    fn running_sources(&self, _resource: &Resource) -> Option<PreparedRestartSources> { None }

    /// The names of every resource the latest scan found, running or not. Default: ignored.
    fn found(&mut self, _names: Vec<String>) {}

    /// The folder of each of them. Default: ignored.
    fn folders(&mut self, _folders: Vec<(String, PathBuf)>) {}

    /// The resource that stands in for each name no resource has (`provide`), after each scan. Default: ignored.
    fn stand_ins(&mut self, _provided: BTreeMap<String, String>) {}

    /// A convar was set (`set`, `setr`, `sets`), so scripts read the new value with
    /// `GetConvar`. Default: ignored.
    fn convar(&mut self, _name: &str, _value: &str) {}

    /// `add_convar_permission`: from the first one on, only resources permitted this way read convar `name`.
    fn permit_convar(&mut self, _resource: &str, _name: &str) {}

    /// `add_filesystem_permission`: `resource` may read the files of `target`, or with `write` change them too.
    fn permit_files(&mut self, _resource: &str, _write: bool, _target: &str) {}

    /// Whether convar `name` is kept to some resources that way.
    fn convar_is_kept(&self, _name: &str) -> bool {
        false
    }

    /// A command a script registered (`RegisterCommand`): `Some(restricted)`. A restricted
    /// command needs the ACE `command.<name>`. Default: no script commands.
    fn command(&self, _name: &str) -> Option<bool> {
        None
    }

    /// Every script command, lowercase. Default: none.
    fn commands(&self) -> Vec<String> {
        Vec::new()
    }

    /// Runs a script command. `source` is 0 for the server console, otherwise the player's
    /// server ID. `raw` is the whole line. Errors mean the command could not run at all; a
    /// script error inside it is the runtime's to report.
    fn run_command(&mut self, _source: u32, name: &str, _args: &[String], _raw: &str) -> Result<(), String> {
        Err(format!("no script command `{name}`"))
    }

    /// The `resmon` command: what each running resource uses, or only `name`. Default: unsupported.
    fn usage_report(&self, _name: Option<&str>) -> Result<Vec<String>, String> {
        Err("this runtime doesn't measure resources".into())
    }

    /// The `resource_limit` command: shows or changes what resources may use. Default: unsupported.
    fn resource_limit(&mut self, _args: &[String]) -> Result<Vec<String>, String> {
        Err("this runtime has no resource limits".into())
    }

    /// The `profiler` command: records what scripts do; files go into `dir`. Default: unsupported.
    fn profiler(&mut self, _args: &[String], _dir: &std::path::Path) -> Result<Vec<String>, String> {
        Err("this runtime has no profiler".into())
    }
}

/// A runtime with nothing to load (for tools and tests that only check order).
#[derive(Debug, Default, Clone, Copy)]
pub struct NoRuntime;

impl Runtime for NoRuntime {
    fn start(&mut self, _: &Resource) -> Result<(), String> {
        Ok(())
    }
    fn stop(&mut self, _: &Resource) {}
}

/// A console or `server.cfg` command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Start(String),
    Stop(String),
    Restart(String),
    Ensure(String),
    Refresh,
}

/// Why a line is not a resource command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandError {
    /// The first word is not a resource command. Holds that word.
    Unknown(String),
    /// A resource command with the wrong arguments. Holds the message.
    Usage(String),
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CommandError::Unknown(w) => write!(f, "unknown command `{w}`"),
            CommandError::Usage(m) => f.write_str(m),
        }
    }
}

impl Command {
    /// Parses one line. Returns `Ok(None)` for blank lines and comments (`#` or `//`).
    /// The command word ignores ASCII case; a name may be in double quotes.
    pub fn parse(line: &str) -> Result<Option<Command>, CommandError> {
        let line = line.trim_start_matches('\u{feff}').trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            return Ok(None);
        }
        let mut words = line.split_whitespace();
        let word = words.next().unwrap_or_default();
        let args: Vec<&str> = words.collect();
        let verb = word.to_ascii_lowercase();
        let make: fn(String) -> Command = match verb.as_str() {
            "start" => Command::Start,
            "stop" => Command::Stop,
            "restart" => Command::Restart,
            "ensure" => Command::Ensure,
            "refresh" => {
                return if args.is_empty() {
                    Ok(Some(Command::Refresh))
                } else {
                    Err(CommandError::Usage("usage: refresh (it takes no arguments)".into()))
                };
            }
            _ => return Err(CommandError::Unknown(word.to_string())),
        };
        let usage = || CommandError::Usage(format!("usage: {verb} <resource or [category]>"));
        if args.len() != 1 {
            return Err(usage());
        }
        let name = args[0];
        let name = name.strip_prefix('"').and_then(|n| n.strip_suffix('"')).unwrap_or(name);
        if name.is_empty() {
            return Err(usage());
        }
        Ok(Some(make(name.to_string())))
    }
}

impl fmt::Display for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Command::Start(n) => write!(f, "start {n}"),
            Command::Stop(n) => write!(f, "stop {n}"),
            Command::Restart(n) => write!(f, "restart {n}"),
            Command::Ensure(n) => write!(f, "ensure {n}"),
            Command::Refresh => f.write_str("refresh"),
        }
    }
}

/// Something a command did or could not do, in the order it happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Started(String),
    /// Stopped by the command itself.
    Stopped(String),
    /// Stopped because a resource it depends on (the second name) stopped or restarted.
    StoppedDependent(String, String),
    /// A resource that was started for a failed command and stopped again.
    RolledBack(String),
    /// The new copy failed, so the previous deployment was started again.
    KeptPrevious { name: String, reason: String },
    /// A restart that was refused before anything stopped; the running copy is untouched.
    NotRestarted { name: String, reason: String },
    /// A start that failed; the resource is not running.
    Failed { name: String, reason: String },
    AlreadyRunning(String),
    NotRunning(String),
    /// A name or category that matches nothing.
    NotFound(String),
    Refreshed { added: Vec<String>, removed: Vec<String>, changed: Vec<String>, errors: usize },
}

impl Event {
    /// True if the command did not do what was asked.
    pub fn is_failure(&self) -> bool {
        matches!(self, Event::KeptPrevious { .. } | Event::NotRestarted { .. } | Event::Failed { .. } | Event::NotFound(_))
    }
}

impl fmt::Display for Event {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Event::Started(n) => write!(f, "started {n}"),
            Event::Stopped(n) => write!(f, "stopped {n}"),
            Event::StoppedDependent(n, d) => write!(f, "stopped {n} (it depends on {d})"),
            Event::RolledBack(n) => write!(f, "stopped {n} again (rolled back)"),
            Event::KeptPrevious { name, reason } => {
                write!(f, "couldn't start the new copy of {name}, so the previous one runs again: {reason}")
            }
            Event::NotRestarted { name, reason } => {
                write!(f, "didn't restart {name}, the running copy is unchanged: {reason}")
            }
            Event::Failed { name, reason } => write!(f, "couldn't start {name}: {reason}"),
            Event::AlreadyRunning(n) => write!(f, "{n} is already running"),
            Event::NotRunning(n) if is_category(n) => write!(f, "nothing in category {n} is running"),
            Event::NotRunning(n) => write!(f, "{n} is not running"),
            Event::NotFound(n) if is_category(n) => {
                write!(f, "no resources found in category {n} (run refresh after adding resources)")
            }
            Event::NotFound(n) => write!(f, "couldn't find resource {n} (run refresh after adding resources)"),
            Event::Refreshed { added, removed, changed, errors } => {
                write!(f, "refreshed: {} added, {} removed, {} changed", added.len(), removed.len(), changed.len())?;
                for (label, list) in [("added", added), ("removed", removed), ("changed", changed)] {
                    if !list.is_empty() {
                        write!(f, "; {label} {}", list.join(", "))?;
                    }
                }
                if *errors > 0 {
                    write!(f, "; {errors} error(s) in the resources folder")?;
                }
                Ok(())
            }
        }
    }
}

/// What one command did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Outcome {
    pub events: Vec<Event>,
}

impl Outcome {
    /// True if nothing failed.
    pub fn ok(&self) -> bool {
        !self.events.iter().any(Event::is_failure)
    }
}

/// One `server.cfg` line that could not be run as a resource command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CfgProblem {
    /// 1-based line number.
    pub line: usize,
    pub error: CommandError,
}

fn is_category(t: &str) -> bool {
    t.len() > 2 && t.starts_with('[') && t.ends_with(']')
}

#[derive(Debug, Clone)]
struct Deployment {
    resource: Resource,
    /// Start sequence number. A resource always has a higher number than every
    /// running resource it depends on.
    seq: u64,
    /// Which start's scripts and files it runs: its own number, or an earlier one's when that copy came back.
    copy: u64,
}

/// Keeps track of which resources run and starts and stops them in dependency order.
pub struct Manager<R: Runtime> {
    root: PathBuf,
    scan: Discovery,
    running: BTreeMap<String, Deployment>,
    next_seq: u64,
    runtime: R,
    /// Stopped by [`Manager::stop_over_limit`], and not started since.
    over_limit: BTreeSet<String>,
    /// The command being run comes from a script, which may not start those.
    by_script: bool,
}

impl<R: Runtime> Manager<R> {
    /// Scans `root` once. Nothing is started.
    pub fn new(root: &Path, runtime: R) -> Self {
        let mut m = Self { root: root.to_path_buf(), scan: discover(root), running: BTreeMap::new(), next_seq: 0, runtime, over_limit: BTreeSet::new(), by_script: false };
        m.tell_found();
        m
    }

    fn tell_found(&mut self) {
        self.runtime.found(self.scan.resources.iter().map(|r| r.name.clone()).collect());
        self.runtime.folders(self.scan.resources.iter().map(|r| (r.name.clone(), self.root.join(&r.path))).collect());
        self.runtime.stand_ins(self.scan.provided().clone());
    }

    /// The latest scan, including its diagnostics.
    pub fn discovery(&self) -> &Discovery {
        &self.scan
    }

    pub fn runtime(&self) -> &R {
        &self.runtime
    }

    pub fn runtime_mut(&mut self) -> &mut R {
        &mut self.runtime
    }

    pub fn is_running(&self, name: &str) -> bool {
        self.running.contains_key(name)
    }

    /// The copy a running resource was started with.
    pub fn deployed(&self, name: &str) -> Option<&Resource> {
        self.running.get(name).map(|d| &d.resource)
    }

    /// When a running resource started, as a sequence number: higher started later, and a restart
    /// gets a new number.
    pub fn start_seq(&self, name: &str) -> Option<u64> {
        self.running.get(name).map(|d| d.seq)
    }

    /// Which copy of a running resource runs, as a number: a restart gets a new one, but a copy that came back
    /// because the new one failed keeps the number it had.
    pub fn copy_id(&self, name: &str) -> Option<u64> {
        self.running.get(name).map(|d| d.copy)
    }

    /// Running resources in the order they started.
    pub fn running(&self) -> Vec<&str> {
        let mut v: Vec<&Deployment> = self.running.values().collect();
        v.sort_by_key(|d| d.seq);
        v.into_iter().map(|d| d.resource.name.as_str()).collect()
    }

    /// Runs one command.
    pub fn run(&mut self, cmd: &Command) -> Outcome {
        let mut ev = Vec::new();
        match cmd {
            Command::Refresh => self.refresh_into(&mut ev),
            Command::Start(t) | Command::Stop(t) | Command::Restart(t) | Command::Ensure(t) => {
                let names = self.targets(cmd, t);
                if names.is_empty() {
                    let known_category = is_category(t)
                        && self.scan.resources.iter().chain(self.running.values().map(|d| &d.resource)).any(|r| r.categories.contains(t));
                    ev.push(if known_category { Event::NotRunning(t.clone()) } else { Event::NotFound(t.clone()) });
                }
                // Within one category command, a resource already restarted as a dependent
                // is not restarted again.
                let mut done = BTreeSet::new();
                for n in names {
                    if done.contains(&n) {
                        continue;
                    }
                    let from = ev.len();
                    match cmd {
                        Command::Start(_) => self.start_into(&n, &mut ev),
                        Command::Stop(_) => self.stop_into(&n, &mut ev),
                        Command::Restart(_) => self.restart_into(&n, &mut ev),
                        Command::Ensure(_) if self.is_running(&n) => self.restart_into(&n, &mut ev),
                        Command::Ensure(_) => self.start_into(&n, &mut ev),
                        Command::Refresh => unreachable!(),
                    }
                    for e in &ev[from..] {
                        if let Event::Started(s) | Event::KeptPrevious { name: s, .. } = e {
                            done.insert(s.clone());
                        }
                    }
                }
            }
        }
        Outcome { events: ev }
    }

    /// Parses and runs a line. See [`Command::parse`].
    pub fn run_line(&mut self, line: &str) -> Result<Option<Outcome>, CommandError> {
        Ok(Command::parse(line)?.map(|c| self.run(&c)))
    }

    /// [`Manager::run_line`] for a script, which can't start what [`Manager::stop_over_limit`] stopped, itself
    /// included.
    pub fn run_script_line(&mut self, line: &str) -> Result<Option<Outcome>, CommandError> {
        self.by_script = true;
        let done = self.run_line(line);
        self.by_script = false;
        done
    }

    /// Runs every resource command in `server.cfg`-style text, line by line. A failed
    /// command does not stop the rest. Lines that are not resource commands are returned
    /// as problems and skipped.
    pub fn exec_cfg(&mut self, text: &str) -> (Vec<(usize, Command, Outcome)>, Vec<CfgProblem>) {
        let mut done = Vec::new();
        let mut problems = Vec::new();
        for (i, line) in text.lines().enumerate() {
            match Command::parse(line) {
                Ok(Some(c)) => {
                    let o = self.run(&c);
                    done.push((i + 1, c, o));
                }
                Ok(None) => {}
                Err(error) => problems.push(CfgProblem { line: i + 1, error }),
            }
        }
        (done, problems)
    }

    /// Stops every running resource, newest first. For server shutdown.
    pub fn stop_all(&mut self) -> Outcome {
        let mut ev = Vec::new();
        for n in self.running().into_iter().rev().map(str::to_string).collect::<Vec<_>>() {
            self.teardown(&n);
            ev.push(Event::Stopped(n));
        }
        Outcome { events: ev }
    }

    /// Resource names a command applies to: one name, or a category's members.
    fn targets(&self, cmd: &Command, t: &str) -> Vec<String> {
        if !is_category(t) {
            let known = self.scan.get(t).is_some() || self.running.contains_key(t);
            return if known { vec![t.to_string()] } else { self.scan.provider(t).map(str::to_string).into_iter().collect() };
        }
        let in_cat = |r: &Resource| r.categories.iter().any(|c| c == t);
        match cmd {
            // Stop and restart act on what runs now, newest first for stop.
            Command::Stop(_) | Command::Restart(_) => {
                let mut v: Vec<&Deployment> = self.running.values().filter(|d| in_cat(&d.resource)).collect();
                v.sort_by_key(|d| d.seq);
                if matches!(cmd, Command::Stop(_)) {
                    v.reverse();
                }
                v.into_iter().map(|d| d.resource.name.clone()).collect()
            }
            // Start and ensure act on the scan: startable ones in plan order, then the
            // blocked ones so their reasons are reported.
            _ => {
                let members: BTreeSet<&str> =
                    self.scan.resources.iter().filter(|r| in_cat(r)).map(|r| r.name.as_str()).collect();
                let plan = self.scan.activation_plan();
                let mut v: Vec<String> =
                    plan.order.iter().filter(|n| members.contains(n.as_str())).cloned().collect();
                v.extend(plan.blocked.iter().filter(|b| members.contains(b.name.as_str())).map(|b| b.name.clone()));
                v
            }
        }
    }

    fn refresh_into(&mut self, ev: &mut Vec<Event>) {
        let new = discover(&self.root);
        let old: BTreeMap<&str, &Resource> = self.scan.resources.iter().map(|r| (r.name.as_str(), r)).collect();
        let now: BTreeMap<&str, &Resource> = new.resources.iter().map(|r| (r.name.as_str(), r)).collect();
        let added = now.keys().filter(|n| !old.contains_key(*n)).map(|n| n.to_string()).collect();
        let removed = old.keys().filter(|n| !now.contains_key(*n)).map(|n| n.to_string()).collect();
        let changed = now
            .iter()
            .filter(|(n, r)| old.get(*n).is_some_and(|o| o != *r))
            .map(|(n, _)| n.to_string())
            .collect();
        let errors = new.errors().count();
        self.scan = new;
        self.tell_found();
        ev.push(Event::Refreshed { added, removed, changed, errors });
    }

    /// Why the latest scan of `name` cannot start, if it cannot.
    fn blocked_reason(&self, name: &str) -> Option<String> {
        if self.scan.get(name).is_none() {
            return Some(format!("`{name}` is no longer in the resources folder"));
        }
        self.scan.activation_plan().blocked.iter().find(|b| b.name == name).map(|b| b.reason.clone())
    }

    fn start_into(&mut self, name: &str, ev: &mut Vec<Event>) {
        if self.is_running(name) {
            ev.push(Event::AlreadyRunning(name.to_string()));
            return;
        }
        if let Err(reason) = self.start_tree(name, None, &mut BTreeMap::new(), ev) {
            ev.push(Event::Failed { name: name.to_string(), reason });
        }
    }

    /// The latest scan's activation order restricted to what actually needs to start.
    fn activation_order(
        &self, name: &str, stopping: &BTreeSet<&str>, restart: bool,
    ) -> Result<Vec<String>, String> {
        if let Some(reason) = self.blocked_reason(name) {
            return Err(reason);
        }
        let mut need = BTreeSet::new();
        let mut stack = vec![name.to_string()];
        let mut edges_left = MAX_RESTART_DEPENDENCY_EDGES;
        while let Some(n) = stack.pop() {
            if (self.is_running(&n) && !stopping.contains(n.as_str())) || !need.insert(n.clone()) {
                continue;
            }
            if restart && need.len() > MAX_RESTART_RESOURCES {
                return Err(format!("restart source preparation exceeds {MAX_RESTART_RESOURCES} resources"));
            }
            if let Some(m) = self.scan.get(&n).and_then(|r| r.manifest.as_ref()) {
                if restart {
                    edges_left = edges_left.checked_sub(m.dependencies.len()).ok_or_else(||
                        format!("restart source preparation exceeds {MAX_RESTART_DEPENDENCY_EDGES} dependency edges")
                    )?;
                }
                stack.extend(m.dependencies.iter().cloned());
            }
        }
        let order: Vec<String> =
            self.scan.activation_plan().order.iter().filter(|n| need.contains(n.as_str())).cloned().collect();
        debug_assert_eq!(order.len(), need.len());
        if let Some(n) = order.iter().find(|n| self.by_script && self.over_limit.contains(*n)) {
            return Err(format!("{n} was stopped for staying over its limits; only the operator can start it again"));
        }
        Ok(order)
    }

    /// Starts `name` from the latest scan, with every dependency that is not running.
    /// All or nothing: on failure, what this call started is stopped again.
    fn start_tree(
        &mut self, name: &str, order: Option<Vec<String>>, prepared: &mut BTreeMap<String, PreparedRestartSources>, ev: &mut Vec<Event>,
    ) -> Result<(), String> {
        let order = match order {
            Some(order) => order,
            None => self.activation_order(name, &BTreeSet::new(), false)?,
        };
        let mut started: Vec<String> = Vec::new();
        for n in order {
            let res = self.scan.get(&n).expect("planned resources exist").clone();
            let result = match prepared.remove(&n) {
                Some(bytes) => self.runtime.start_prepared(&res, bytes),
                None => self.runtime.start(&res),
            };
            match result {
                Ok(()) => {
                    self.deploy(res, None);
                    ev.push(Event::Started(n.clone()));
                    started.push(n);
                }
                Err(e) => {
                    for s in started.into_iter().rev() {
                        self.teardown(&s);
                        ev.push(Event::RolledBack(s));
                    }
                    return Err(if n == name { e } else { format!("dependency `{n}` failed to start: {e}") });
                }
            }
        }
        Ok(())
    }

    /// `copy`: the number of the earlier copy that runs again.
    fn deploy(&mut self, resource: Resource, copy: Option<u64>) {
        self.next_seq += 1;
        self.over_limit.remove(&resource.name);
        let copy = copy.unwrap_or(self.next_seq);
        self.running.insert(resource.name.clone(), Deployment { resource, seq: self.next_seq, copy });
    }

    fn teardown(&mut self, name: &str) {
        if let Some(d) = self.running.remove(name) {
            self.runtime.stop(&d.resource);
        }
    }

    /// Running resources that depend on `name`, directly or not, by their deployed
    /// manifests, newest first.
    fn running_dependents(&self, name: &str) -> Vec<String> {
        let mut found: BTreeSet<&str> = BTreeSet::new();
        let mut frontier = vec![name];
        while let Some(n) = frontier.pop() {
            for (m, d) in &self.running {
                let needs = d.resource.manifest.as_ref().is_some_and(|mf| mf.dependencies.iter().any(|x| x == n));
                if needs && m != name && found.insert(m) {
                    frontier.push(m);
                }
            }
        }
        let mut v: Vec<&Deployment> = found.iter().map(|n| &self.running[*n]).collect();
        v.sort_by_key(|d| std::cmp::Reverse(d.seq));
        v.into_iter().map(|d| d.resource.name.clone()).collect()
    }

    /// Stops the dependents of `name`, newest first.
    fn stop_dependents(&mut self, name: &str, dependents: Vec<String>, ev: &mut Vec<Event>) {
        for d in dependents {
            self.teardown(&d);
            ev.push(Event::StoppedDependent(d, name.to_string()));
        }
    }

    fn stop_into(&mut self, name: &str, ev: &mut Vec<Event>) {
        if !self.is_running(name) {
            ev.push(Event::NotRunning(name.to_string()));
            return;
        }
        self.stop_planned(name, self.running_dependents(name), ev);
    }

    fn stop_planned(&mut self, name: &str, dependents: Vec<String>, ev: &mut Vec<Event>) {
        self.stop_dependents(name, dependents, ev);
        self.teardown(name);
        ev.push(Event::Stopped(name.to_string()));
    }

    /// Stop only if the live teardown plan preserves all named required resources.
    pub fn stop_preserving_required(&mut self, name: &str, required: &[&str]) -> Result<(), &'static str> {
        if required.is_empty() {
            return Err("required resources are unconfigured");
        }
        if required.iter().any(|r| !self.is_running(r)) {
            return Err("a required resource is not running");
        }
        if is_category(name) || !self.is_running(name) {
            return Err("the selected resource is not running");
        }
        let dependents = self.running_dependents(name);
        if required.iter().any(|r| *r == name || dependents.iter().any(|d| d == *r)) {
            return Err("the stop plan includes a required resource");
        }
        self.stop_planned(name, dependents, &mut Vec::new());
        Ok(())
    }

    /// Stops `name` and its dependents because it used too much, unless that would stop one of `required`:
    /// then nothing stops and the error names it. Scripts can't start `name` again; the operator can.
    pub fn stop_over_limit(&mut self, name: &str, required: &[&str]) -> Result<Outcome, String> {
        if !self.is_running(name) {
            return Err(format!("{name} is not running"));
        }
        let dependents = self.running_dependents(name);
        if let Some(r) = required.iter().find(|r| **r == name || dependents.iter().any(|d| d == *r)) {
            return Err(if *r == name { format!("{name} is a required resource") } else { format!("the required resource {r} depends on it") });
        }
        let mut events = Vec::new();
        self.over_limit.insert(name.to_string());
        self.stop_planned(name, dependents, &mut events);
        Ok(Outcome { events })
    }

    /// Shares the restart guard, but does not run scripts, stop resources, or retain entries.
    pub fn preview_restart(&self, name: &str) -> Result<(bool, bool, Vec<String>), Event> {
        let p = self.preview_restart_details(name)?;
        Ok((p.target_lua_checked, p.target_js_staged, p.stop_order))
    }

    /// Detailed host preview includes the dependencies prepared for the target's activation.
    pub fn preview_restart_details(&self, name: &str) -> Result<RestartPreview, Event> {
        let (activation, mut stop_order) = self.prepare_restart(name)?;
        stop_order.push(name.to_string());
        let (target_lua_checked, target_js_staged) =
            activation.prepared.get(name).map_or((false, false), PreparedRestartSources::checks);
        let mut dependency_lua_checked = false;
        let mut dependency_js_staged = false;
        for (resource, sources) in &activation.prepared {
            if resource != name {
                let (lua, js) = sources.checks();
                dependency_lua_checked |= lua;
                dependency_js_staged |= js;
            }
        }
        Ok(RestartPreview {
            target_lua_checked, target_js_staged,
            dependencies_prepared: activation.order.len().saturating_sub(1),
            dependency_lua_checked, dependency_js_staged, stop_order,
        })
    }

    fn prepare_restart(&self, name: &str) -> Result<(RestartActivation, Vec<String>), Event> {
        if !self.is_running(name) {
            return Err(Event::NotRunning(name.to_string()));
        }
        let rejected = |reason| Event::NotRestarted { name: name.to_string(), reason };
        let dependents = self.running_dependents(name);
        let stopping: BTreeSet<&str> = dependents.iter().map(String::as_str).chain([name]).collect();
        let order = self.activation_order(name, &stopping, true).map_err(rejected)?;
        let mut budget = RestartSourceBudget {
            entries_left: MAX_RESTART_ENTRIES,
            bytes_left: self.runtime.restart_source_limit().min(MAX_RESTART_SOURCE_BYTES),
        };
        let mut prepared = BTreeMap::new();
        for n in &order {
            let resource = self.scan.get(n).expect("planned resources exist");
            let sources = self.runtime.preflight_restart(resource, &mut budget).map_err(|reason| {
                if n == name { rejected(reason) } else { rejected(format!("dependency {n:?}: {reason}")) }
            })?;
            if let Some(sources) = sources {
                prepared.insert(n.clone(), sources);
            }
        }
        // The dependents that will stop start again right after it: their scripts, and those of anything they newly
        // need, are read and checked before anything stops too, within the same limits.
        let mut checked: BTreeSet<String> = order.iter().cloned().collect();
        let startable: BTreeSet<&str> = self.scan.activation_plan().order.iter().map(String::as_str).collect();
        // A dependent that can't start from the latest scan runs its present copy again.
        for d in dependents.iter().rev().filter(|d| startable.contains(d.as_str())) {
            let whose = |reason: String| rejected(format!("dependent {d:?}: {reason}"));
            for n in self.activation_order(d, &stopping, true).map_err(whose)? {
                if !checked.insert(n.clone()) {
                    continue;
                }
                if checked.len() > MAX_RESTART_RESOURCES {
                    return Err(rejected(format!("restart source preparation exceeds {MAX_RESTART_RESOURCES} resources")));
                }
                let resource = self.scan.get(&n).expect("planned resources exist");
                if let Some(sources) = self.runtime.preflight_restart(resource, &mut budget).map_err(whose)? {
                    prepared.insert(n, sources);
                }
            }
        }
        Ok((RestartActivation { order, prepared }, dependents))
    }

    fn restart_into(&mut self, name: &str, ev: &mut Vec<Event>) {
        let (RestartActivation { order, mut prepared }, dependents) = match self.prepare_restart(name) {
            Ok(preparation) => preparation,
            Err(event) => {
                ev.push(event);
                return;
            }
        };
        // What runs now, to come back if the new copies don't start: oldest first.
        let keep = |m: &Self, n: &str| {
            let d = &m.running[n];
            Kept { sources: m.runtime.running_sources(&d.resource), resource: d.resource.clone(), copy: d.copy }
        };
        let kept_target = keep(self, name);
        let kept: Vec<Kept> = dependents.iter().rev().map(|d| keep(self, d)).collect();
        self.stop_dependents(name, dependents, ev);
        self.teardown(name);
        ev.push(Event::Stopped(name.to_string()));
        let came_back = self.start_or_keep(kept_target, Some(order), &mut prepared, ev);
        for d in kept {
            if self.is_running(&d.resource.name) {
                continue;
            }
            if came_back {
                // They ran with the copy that came back, so their own copies of then go with it.
                let name = d.resource.name.clone();
                ev.push(match self.start_kept(d) {
                    Ok(()) => Event::Started(name),
                    Err(reason) => Event::Failed { name, reason },
                });
            } else {
                self.start_or_keep(d, None, &mut prepared, ev);
            }
        }
    }

    /// Starts the latest copy of a resource that was running as `previous`. If that
    /// fails, starts `previous` again and returns true.
    fn start_or_keep(
        &mut self, previous: Kept, order: Option<Vec<String>>, prepared: &mut BTreeMap<String, PreparedRestartSources>, ev: &mut Vec<Event>,
    ) -> bool {
        let name = previous.resource.name.clone();
        let reason = match self.start_tree(&name, order, prepared, ev) {
            Ok(()) => return false,
            Err(e) => e,
        };
        match self.start_kept(previous) {
            Ok(()) => {
                ev.push(Event::KeptPrevious { name, reason });
                true
            }
            Err(e) => {
                ev.push(Event::Failed { name, reason: format!("{reason}; {e}") });
                false
            }
        }
    }

    /// Starts an earlier copy again, from the scripts it was started with.
    fn start_kept(&mut self, previous: Kept) -> Result<(), String> {
        let Kept { resource, sources, copy } = previous;
        if let Some(d) = resource.manifest.iter().flat_map(|m| &m.dependencies).find(|d| !self.is_running(d)) {
            return Err(format!("the previous copy can't start either, its dependency `{d}` is not running"));
        }
        let started = match sources {
            Some(sources) => self.runtime.start_prepared(&resource, sources),
            None => self.runtime.start(&resource),
        };
        started.map_err(|e| format!("the previous copy failed too: {e}"))?;
        self.deploy(resource, Some(copy));
        Ok(())
    }
}

/// A running resource as it was before a restart.
struct Kept {
    resource: Resource,
    sources: Option<PreparedRestartSources>,
    copy: u64,
}
