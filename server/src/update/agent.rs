//! The running server's side of updates: checks the source now and then on a worker thread, decides when a
//! verified build goes in, and answers `update_server`. It never replaces a program itself: it leaves the build
//! waiting in the [`State`] and asks for a planned restart, and the supervisor switches.

use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use super::store::{self, Slot, StageError, State};
use super::{feed, platform, Build, Manifest, Mode, Settings};
use crate::console::UpdateCmd;

/// The first check, after the start.
const FIRST_CHECK_S: u64 = 30;
/// After a check or download that failed, at most this long until the next.
const RETRY_S: u64 = 3600;
/// `update_mode = "empty"`: how long nobody has to be on, so a player who reconnects is not met by a restart.
pub const EMPTY_FOR_S: u64 = 60;
/// A build that already waited when this server started: something kept the supervisor from switching, so an
/// empty server does not restart for it over and over.
const HOLD_S: u64 = 3600;
/// `update_server now` with players on: the warning they get.
const DEFAULT_WARNING_S: u64 = 60;

/// What the caller does for the agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Log(String),
    /// Plan a restart, as `restart_server` does.
    Restart { secs: u64, reason: String },
    /// Cancel the planned restart if it is still this one.
    CancelRestart { reason: String },
}

/// For the dashboard.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub running: String,
    /// `update_source` is set.
    pub on: bool,
    /// Started by a supervisor that can switch builds.
    pub switchable: bool,
    pub mode: String,
    /// The newest build seen, when it is newer than the running one.
    pub available: Option<String>,
    /// Waits for the next planned restart.
    pub pending: Option<String>,
    pub busy: bool,
    pub downloading: bool,
    pub trial: bool,
    pub can_roll_back: bool,
    /// What happened last.
    pub last: String,
    /// The last switch or rollback.
    pub note: String,
}

enum Work {
    Checked(Result<Manifest, String>),
    Staged(Build, Result<u32, StageError>),
}

pub struct Agent {
    settings: Settings,
    dir: PathBuf,
    /// This server's build and protocol.
    running: Build,
    proto: u32,
    switchable: bool,
    state: State,
    rx: mpsc::Receiver<Work>,
    tx: mpsc::Sender<Work>,
    busy: bool,
    downloading: bool,
    next_check: u64,
    /// `update_mode = "empty"` plans no restart before this.
    hold_until: u64,
    /// The check under way was asked for: log its result even if there is nothing new.
    asked: bool,
    /// Cancelled during a check: turn down whatever it finds.
    turn_down: bool,
    /// An operator asked for the newest build, with this restart delay.
    forced: Option<Option<u64>>,
    manifest: Option<Manifest>,
    /// The version last reported as available, so notices don't repeat.
    told: Option<Build>,
    empty_since: Option<u64>,
    /// The reason of the restart the agent planned.
    planned: Option<String>,
    /// The list that said the running build was withdrawn, so the warning isn't repeated at every check.
    warned_revoked: Option<u64>,
    last: String,
}

impl Agent {
    /// `running`: from the supervisor ([`super::BUILD_ENV`]); `None` when nothing can switch builds.
    pub fn new(settings: Settings, dir: PathBuf, running: Option<Build>, installed: Build, proto: u32) -> (Self, Vec<String>) {
        let mut said = Vec::new();
        let state = State::load(&dir).unwrap_or_else(|e| {
            said.push(format!("updates: {e}"));
            State::default()
        });
        let (tx, rx) = mpsc::channel();
        let hold_until = if state.pending.is_some() { HOLD_S } else { 0 };
        let mut a = Self {
            dir,
            running: running.unwrap_or(installed),
            proto,
            switchable: running.is_some(),
            state,
            rx,
            tx,
            busy: false,
            downloading: false,
            next_check: FIRST_CHECK_S,
            hold_until,
            asked: false,
            turn_down: false,
            forced: None,
            manifest: None,
            told: None,
            empty_since: None,
            planned: None,
            warned_revoked: None,
            last: String::new(),
            settings,
        };
        if a.on() {
            said.push(format!("updates: running {}; checking every {} h, update_mode \"{}\"", a.running, a.settings.check_hours, a.settings.mode.name()));
            if !a.switchable {
                said.push("updates: only reported: start the server with --supervise to install them".into());
            }
        }
        if !a.on() && a.switchable && matches!(a.state.pending, Some(Some(b)) if b > a.running) {
            // Updates were turned off while a build waited.
            said.extend(a.change(|s| s.pending = None).err().map(|e| format!("updates: {e}")));
        }
        if a.on_trial() {
            said.push(format!("updates: {} is new here: crashing {} times in a row brings back the build before it", a.running, store::TRIAL_FAILURES));
        }
        (a, said)
    }

    fn on(&self) -> bool {
        !self.settings.source.is_empty()
    }

    /// This very server is the build on trial (not one started by hand while another waits for its trial).
    fn on_trial(&self) -> bool {
        self.switchable && self.state.trial.is_some() && self.state.current == Some(self.running)
    }

    /// An operator asked to go back, which an automatic update must not undo.
    fn going_back(&self) -> bool {
        self.state.pending.is_some_and(|s| s.is_none_or(|b| b < self.running))
    }

    fn available(&self) -> Option<Build> {
        self.manifest.as_ref().map(|m| m.version).filter(|&v| v > self.running)
    }

    pub fn status(&self) -> Status {
        Status {
            running: self.running.to_string(),
            on: self.on(),
            switchable: self.switchable,
            mode: self.settings.mode.name().into(),
            available: self.available().map(|b| b.to_string()),
            pending: self.state.pending.map(|s| s.map_or("the installed server".into(), |b| b.to_string())),
            busy: self.busy,
            downloading: self.downloading,
            trial: self.on_trial(),
            can_roll_back: self.switchable && self.state.current.is_some(),
            last: self.last.clone(),
            note: self.state.note.clone(),
        }
    }

    fn say(&mut self, out: &mut Vec<Action>, text: String) {
        out.push(Action::Log(format!("updates: {text}")));
        self.last = text;
    }

    /// Changes the state on disk; on an error nothing changed.
    fn change(&mut self, f: impl FnOnce(&mut State)) -> Result<(), String> {
        let mut s = self.state.clone();
        f(&mut s);
        s.save(&self.dir)?;
        self.state = s;
        Ok(())
    }

    fn start(&mut self, work: impl FnOnce() -> Work + Send + 'static) {
        let tx = self.tx.clone();
        // A failed spawn leaves `busy` off, so the next check tries again.
        self.busy = std::thread::Builder::new().name("updates".into()).spawn(move || drop(tx.send(work()))).is_ok();
    }

    fn check(&mut self) {
        let (source, keys) = (self.settings.source.clone(), self.settings.keys.clone());
        self.start(move || Work::Checked(feed::check(&source, &keys)));
    }

    /// Call about once a second. `now`: seconds since the start. `empty`: nobody plays, joins or queues.
    pub fn poll(&mut self, now: u64, empty: bool) -> Vec<Action> {
        let mut out = Vec::new();
        // The supervisor judges a run by its length too; noting it here covers a machine that is switched off.
        if self.on_trial() && Duration::from_secs(now) >= crate::supervise::Policy::default().stable_after {
            match self.change(|s| s.trial = None) {
                Ok(()) => self.say(&mut out, format!("{} has run well for {} minutes: kept", self.running, now / 60)),
                Err(e) => self.say(&mut out, e),
            }
        }
        if self.on() && !self.busy && now >= self.next_check {
            self.next_check = now + u64::from(self.settings.check_hours) * 3600;
            self.check();
        }
        while let Ok(w) = self.rx.try_recv() {
            (self.busy, self.downloading) = (false, false);
            match w {
                Work::Checked(r) => self.checked(r, now, empty, &mut out),
                Work::Staged(b, r) => self.staged(b, r, now, empty, &mut out),
            }
        }
        self.empty_since = if empty { self.empty_since.or(Some(now)) } else { None };
        let waiting = self.switchable && self.state.pending.is_some() && self.planned.is_none() && now >= self.hold_until;
        if self.settings.mode == Mode::Empty && self.on() && waiting && self.empty_since.is_some_and(|t| now >= t + EMPTY_FOR_S) {
            self.restart(0, &mut out);
        }
        out
    }

    fn failed(&mut self, e: String, now: u64, out: &mut Vec<Action>) {
        self.forced = None;
        (self.asked, self.turn_down) = (false, false);
        self.next_check = self.next_check.min(now + RETRY_S);
        self.say(out, e);
    }

    fn checked(&mut self, r: Result<Manifest, String>, now: u64, empty: bool, out: &mut Vec<Action>) {
        let m = match r {
            Ok(m) => m,
            Err(e) => return self.failed(e, now, out),
        };
        if let Err(e) = m.check_fresh(unix_now(), self.state.seen).and_then(|()| self.seen(&m, out)) {
            return self.failed(e, now, out);
        }
        let v = m.version;
        let archive = m.archive(&platform()).cloned();
        self.manifest = Some(m);
        let (asked, turn_down) = (std::mem::take(&mut self.asked), std::mem::take(&mut self.turn_down));
        if v <= self.running {
            let text = format!("{} is the newest build", self.running);
            let forced = self.forced.take().is_some();
            if asked || forced {
                self.say(out, text);
            } else {
                self.last = text;
            }
            return;
        }
        let Some(archive) = archive else {
            self.forced = None;
            return self.news(v, format!("{v} is out, but not for {}", platform()), "", out);
        };
        let forced = self.forced.is_some();
        if !self.switchable {
            return self.news(v, format!("{v} is out; start the server with --supervise to install updates"), "", out);
        }
        if turn_down && !forced && self.settings.mode != Mode::Notify {
            if let Err(e) = self.change(|s| s.mark_bad(v)) {
                return self.failed(e, now, out);
            }
        }
        if !forced && self.going_back() {
            return self.news(v, format!("{v} is out; going back to an earlier build first"), "", out);
        }
        if self.state.pending == Some(Some(v)) && store::is_installed(&self.dir, v) {
            return self.ready(v, empty, out);
        }
        if !forced && self.state.bad.contains(&v) {
            return self.news(v, format!("{v} is out, but it failed or was turned down here"), "; update_server now installs it anyway", out);
        }
        if !forced && self.settings.mode == Mode::Notify {
            return self.news(v, format!("{v} is out"), "; type update_server now to install it", out);
        }
        self.say(out, format!("downloading {v}"));
        let (dir, source) = (self.dir.clone(), self.settings.source.clone());
        // Its folder is about to be written: nothing may switch to it meanwhile.
        if self.state.pending == Some(Some(v)) {
            if let Err(e) = self.change(|s| s.pending = None) {
                return self.failed(e, now, out);
            }
        }
        self.start(move || Work::Staged(v, store::stage(&dir, &source, v, &archive)));
        self.downloading = self.busy;
    }

    /// Notes a fresh list, and drops a waiting build its publisher took back: one it withdraws, or no longer names.
    fn seen(&mut self, m: &Manifest, out: &mut Vec<Action>) -> Result<(), String> {
        let gone = |b: &Build| *b > self.running && *b != m.version;
        let pending = self.state.pending.flatten().filter(gone);
        let staged = self.state.staged.filter(gone);
        if m.issued > self.state.seen || pending.is_some() || staged.is_some() {
            self.change(|s| {
                s.seen = s.seen.max(m.issued);
                if pending.is_some() {
                    s.pending = None;
                }
                if staged.is_some() {
                    s.staged = None;
                }
            })?;
        }
        if let Some(b) = pending {
            self.say(out, format!("{b} is no longer offered: not installed"));
            if let Some(reason) = self.planned.take() {
                out.push(Action::CancelRestart { reason });
            }
        }
        if m.revoked.contains(&self.running) && self.warned_revoked.replace(m.issued) != Some(m.issued) {
            out.push(Action::Log(format!("updates: WARNING: the running build {} was withdrawn by its publisher", self.running)));
        }
        Ok(())
    }

    /// Reports `text` about version `v`, once. `hint` is for the console only: the dashboard has buttons.
    fn news(&mut self, v: Build, text: String, hint: &str, out: &mut Vec<Action>) {
        if self.told.replace(v) != Some(v) {
            out.push(Action::Log(format!("updates: {text}{hint}")));
        }
        self.last = text;
    }

    fn staged(&mut self, v: Build, r: Result<u32, StageError>, now: u64, empty: bool, out: &mut Vec<Action>) {
        let proto = match r {
            Ok(p) => p,
            Err(StageError::Retry(e)) => return self.failed(e, now, out),
            Err(StageError::Unusable(e)) => {
                let _ = self.change(|s| s.mark_bad(v));
                return self.failed(format!("{v} was not installed: {e}"), now, out);
            }
        };
        let changes = proto != self.proto;
        let players = if changes { format!(" It changes the protocol from {} to {proto}: players need the matching client.", self.proto) } else { String::new() };
        // Checked again: `update_server cancel` or `rollback` may have come during the download.
        if self.forced.is_none() && (self.settings.mode == Mode::Notify || self.state.bad.contains(&v) || self.going_back()) {
            return;
        }
        if changes && !self.settings.protocol_changes && self.forced.is_none() {
            // Kept for `update_server now`, also over restarts.
            if self.state.staged != Some(v) {
                if let Err(e) = self.change(|s| s.staged = Some(v)) {
                    return self.failed(e, now, out);
                }
            }
            return self.news(v, format!("{v} is ready but waits for you.{players}"), " Type update_server now to install it.", out);
        }
        if let Err(e) = self.change(|s| {
            s.pending = Some(Some(v));
            s.staged = None;
            s.bad.retain(|b| *b != v);
        }) {
            return self.failed(e, now, out);
        }
        self.hold_until = 0;
        if changes {
            self.say(out, format!("{v}:{players}"));
        }
        self.ready(v, empty, out);
    }

    /// `v` waits in the state: say when it goes in, and restart if an operator asked for it.
    fn ready(&mut self, v: Build, empty: bool, out: &mut Vec<Action>) {
        if let Some(secs) = self.forced.take() {
            self.say(out, format!("{v} is ready"));
            return self.restart(secs.unwrap_or(if empty { 0 } else { DEFAULT_WARNING_S }), out);
        }
        let when = if self.settings.mode == Mode::Empty { "once nobody is on, or at the next planned restart" } else { "at the next planned restart" };
        self.news(v, format!("{v} is ready: it goes in {when}"), "", out);
    }

    fn restart(&mut self, secs: u64, out: &mut Vec<Action>) {
        let reason = match self.state.pending {
            Some(Some(b)) if b > self.running => format!("server update to {b}"),
            _ => "going back to an earlier server version".into(),
        };
        self.planned = Some(reason.clone());
        out.push(Action::Restart { secs, reason });
    }

    /// Carries out `update_server`. Returns the answer and what the caller has to do.
    pub fn command(&mut self, cmd: UpdateCmd, empty: bool) -> (Vec<String>, Vec<Action>) {
        let mut out = Vec::new();
        let answer = match self.run(cmd, empty, &mut out) {
            Ok(a) => a,
            Err(e) => vec![format!("Error: {e}")],
        };
        (answer, out)
    }

    fn run(&mut self, cmd: UpdateCmd, empty: bool, out: &mut Vec<Action>) -> Result<Vec<String>, String> {
        const OFF: &str = "updates are off: set update_source and update_key in the config (docs/sixm/updates.md)";
        const UNSUPERVISED: &str = "start the server with --supervise: nothing else can switch builds";
        match cmd {
            UpdateCmd::Show => {
                let s = self.status();
                let mut v = vec![format!("Running {}{}.", s.running, if s.trial { " (new, on trial)" } else { "" })];
                if !s.on {
                    v.push("Updates are off (update_source is empty).".into());
                } else {
                    v.push(format!("Updates: update_mode \"{}\"{}.", s.mode, if s.busy { ", working on it now" } else { "" }));
                }
                v.extend(s.available.map(|a| format!("Newest: {a}.")));
                v.extend(s.pending.map(|p| format!("At the next planned restart: {p}.")));
                v.extend((!s.last.is_empty()).then(|| format!("Last: {}", s.last)));
                v.extend((!s.note.is_empty()).then(|| format!("Before: {}", s.note)));
                Ok(v)
            }
            UpdateCmd::Check => {
                if !self.on() {
                    return Err(OFF.into());
                }
                self.told = None;
                self.asked = true;
                if !self.busy {
                    self.check();
                }
                Ok(vec!["Checking for updates.".into()])
            }
            UpdateCmd::Now { secs } => {
                if !self.on() {
                    return Err(OFF.into());
                }
                if !self.switchable {
                    return Err(UNSUPERVISED.into());
                }
                self.forced = Some(secs);
                self.turn_down = false;
                // A running check or download picks `forced` up when it ends.
                if !self.busy {
                    self.check();
                }
                Ok(vec!["Getting the newest build; the server restarts once it is verified.".into()])
            }
            UpdateCmd::Cancel => {
                let waiting = self.state.pending;
                let asked = self.forced.take().is_some();
                let seen = self.available().filter(|_| self.settings.mode != Mode::Notify);
                let Some(what) = waiting.or(seen.map(Some)).or(asked.then_some(None)) else {
                    return Err("no update is waiting".into());
                };
                self.turn_down = self.busy && !self.downloading;
                // Turned down: automatic checks leave it alone from now on.
                let running = self.running;
                self.change(|s| {
                    s.pending = None;
                    if let Some(b) = what.filter(|&b| b > running) {
                        s.mark_bad(b);
                    }
                })?;
                if let Some(reason) = self.planned.take() {
                    out.push(Action::CancelRestart { reason });
                }
                self.last = "cancelled by an admin".into();
                Ok(vec![match what {
                    Some(b) if b > running => format!("{b} won't be installed by itself; update_server now still installs it."),
                    _ => "Cancelled.".into(),
                }])
            }
            UpdateCmd::Rollback { secs } => {
                if !self.switchable {
                    return Err(UNSUPERVISED.into());
                }
                if self.state.current.is_none() {
                    return Err("this is the installed server: there is no earlier build to go back to".into());
                }
                let to: Slot = self.state.previous.flatten().filter(|&b| store::is_installed(&self.dir, b));
                self.forced = None;
                self.change(|s| s.pending = Some(to))?;
                self.restart(secs.unwrap_or(if empty { 0 } else { DEFAULT_WARNING_S }), out);
                Ok(vec![format!("Going back to {} at the restart.", to.map_or("the installed server".into(), |b| b.to_string()))])
            }
        }
    }

    /// The planned restart was cancelled with `restart_server cancel`: the build waits for the next planned one, and
    /// an empty server does not plan one by itself again.
    pub fn restart_cancelled(&mut self) {
        if self.planned.take().is_some() {
            self.hold_until = u64::MAX;
        }
    }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}
