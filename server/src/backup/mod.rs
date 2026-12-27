//! SixM v0.6: backups of a dedicated server and restoring them (docs/sixm/backups.md).
//!
//! A backup is one zip in [`DIR`], in the server's folder: the config and `server.cfg` files, the resources folder,
//! bans and allowlist, resources' key-value stores and the server's key ([`Part`]). Dashboard accounts, logs,
//! screenshots and installed updates stay out: restoring an old backup must not bring back an operator who was
//! removed.
//!
//! - [`archive`] writes, lists and checks them. Every file is listed with its size and SHA-256.
//! - [`restore`] unpacks a checked archive beside the live files, and the next start of the server swaps the two
//!   before it reads anything. The server never changes files under itself, and a swap that is cut short goes on
//!   at the start after it.
//! - [`Service`] runs the slow work on its own thread, one job at a time, and makes the scheduled backups.
//!
//! The archive holds `sixm-server.key` and the config with its passwords. It is written for this account only
//! ([`revived_net::identity::restrict`]), and never leaves the machine by itself.

pub mod archive;
mod database;
pub mod restore;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use crate::dashboard::audit::{Outcome, SharedAudit};

/// The folder of archives, in the server's folder.
pub const DIR: &str = "sixm-backups";
/// Resources' key-value stores (`SetResourceKvp`), in the server's folder.
pub const KVP_DIR: &str = "sixm-kvp";
/// The server's identity scope, when the config sets none.
pub const SCOPE_FILE: &str = "sixm-server.identity";

/// `backup_hours`, `backup_keep` and `backup_max_mib`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Hours between scheduled backups (0: none).
    pub hours: u32,
    /// Newest backups kept of each [`Kind`].
    pub keep: usize,
    /// Most MiB one backup may hold, unpacked. Larger ones are neither made nor restored.
    pub max_mib: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Self { hours: 0, keep: 10, max_mib: 2048 }
    }
}

/// What a backup holds, and what can be restored on its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Part {
    /// `sixm-server.toml` and the `.cfg` files.
    Config,
    Resources,
    /// Bans and the allowlist.
    Bans,
    Kvp,
    /// `sixm-server.key` and `sixm-server.identity`.
    Key,
}

impl Part {
    pub const ALL: [Part; 5] = [Part::Config, Part::Resources, Part::Bans, Part::Kvp, Part::Key];

    pub fn name(self) -> &'static str {
        match self {
            Part::Config => "config",
            Part::Resources => "resources",
            Part::Bans => "bans",
            Part::Kvp => "kvp",
            Part::Key => "key",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == s)
    }
}

/// Why a backup was made. Retention counts each kind on its own, so a schedule never pushes out one made by hand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Manual,
    Scheduled,
    /// The state a restore replaced.
    BeforeRestore,
    /// A zip somebody put here. Never deleted by retention.
    Other,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Manual => "manual",
            Kind::Scheduled => "scheduled",
            Kind::BeforeRestore => "before-restore",
            Kind::Other => "other",
        }
    }
}

/// Where a server's files are.
#[derive(Clone, Debug)]
pub struct Sources {
    /// The server's working folder.
    pub dir: PathBuf,
    /// Its config, which `--config` may put elsewhere.
    pub config: PathBuf,
}

/// Makes new and renamed entries of a folder survive a power cut (Windows has no such call; NTFS journals them).
pub(crate) fn sync_dir(dir: &Path) {
    #[cfg(unix)]
    if let Ok(d) = std::fs::File::open(dir) {
        let _ = d.sync_all();
    }
    #[cfg(not(unix))]
    let _ = dir;
}

/// A folder only this account can open.
pub(crate) fn private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// A path from the config without `./` in front and `/` behind, which mean nothing.
pub(crate) fn tidy(mut path: &str) -> &str {
    while let Some(rest) = path.strip_prefix("./").or_else(|| path.strip_prefix(".\\")) {
        path = rest;
    }
    path.trim_end_matches(['/', '\\'])
}

/// How the last job ended, for the dashboard.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Last {
    pub at: u64,
    pub ok: bool,
    /// One line, then what the operator should know.
    pub text: String,
    pub notes: Vec<String>,
}

/// A job for the [`Service`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Job {
    Make(Kind),
    /// Unpacks the archive as a restore would, then throws it away.
    Check(String),
    Restore(String, Vec<Part>),
}

impl Job {
    fn doing(&self) -> String {
        match self {
            Job::Make(_) => "Making a backup".into(),
            Job::Check(f) => format!("Checking {f}"),
            Job::Restore(f, _) => format!("Preparing {f}"),
        }
    }

    fn action(&self) -> &'static str {
        match self {
            Job::Make(_) => "backup.make",
            Job::Check(_) => "backup.check",
            Job::Restore(..) => "backup.restore",
        }
    }
}

#[derive(Default)]
struct State {
    busy: Option<String>,
    last: Option<Last>,
}

struct Inner {
    sources: Sources,
    settings: Settings,
    state: Mutex<State>,
    audit: SharedAudit,
    log: Box<dyn Fn(String) + Send + Sync>,
}

/// Runs backup jobs on their own thread, one at a time.
#[derive(Clone)]
pub struct Service(Arc<Inner>);

pub(crate) fn now_unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl Service {
    pub fn new(sources: Sources, settings: Settings, audit: SharedAudit, log: Box<dyn Fn(String) + Send + Sync>) -> Self {
        Self(Arc::new(Inner { sources, settings, state: Mutex::default(), audit, log }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn settings(&self) -> Settings {
        self.0.settings
    }

    pub fn sources(&self) -> &Sources {
        &self.0.sources
    }

    /// What it is doing now, if anything, and how the last job ended.
    pub fn status(&self) -> (Option<String>, Option<Last>) {
        let s = self.state();
        (s.busy.clone(), s.last.clone())
    }

    /// Says how a restore at this start went.
    pub fn set_last(&self, last: Last) {
        self.state().last = Some(last);
    }

    /// Starts `job` for `by`. `Err`: another one is running.
    pub fn start(&self, job: Job, by: &str) -> Result<(), String> {
        self.claim(&job)?;
        let (me, by) = (self.clone(), by.to_string());
        let spawned = std::thread::Builder::new().name("backup".into()).spawn(move || me.run(job, &by));
        spawned.map(drop).map_err(|e| {
            self.state().busy = None;
            format!("can't start the backup thread: {e}")
        })
    }

    /// Deletes an archive, unless a job is running (it may be reading it).
    pub fn delete(&self, file: &str) -> Result<(), String> {
        let state = self.state();
        if let Some(b) = &state.busy {
            return Err(format!("{b}: wait until it is done"));
        }
        archive::delete(&self.0.sources.dir, file)
    }

    /// Drops a restore that waits for the next start. `Ok(false)`: none waits.
    pub fn cancel_restore(&self) -> Result<bool, String> {
        let state = self.state();
        if let Some(b) = &state.busy {
            return Err(format!("{b}: wait until it is done"));
        }
        restore::cancel(&self.0.sources.dir)
    }

    fn claim(&self, job: &Job) -> Result<(), String> {
        let mut s = self.state();
        if let Some(b) = &s.busy {
            return Err(format!("{b}: wait until it is done"));
        }
        s.busy = Some(job.doing());
        Ok(())
    }

    /// Clears `busy` also when a job panics, so the next one can run.
    fn run(&self, job: Job, by: &str) -> bool {
        struct Free<'a>(&'a Service);
        impl Drop for Free<'_> {
            fn drop(&mut self) {
                self.0.state().busy = None;
            }
        }
        let _free = Free(self);
        let Inner { sources, settings, audit, log, .. } = &*self.0;
        let now = now_unix();
        let done = match &job {
            Job::Make(kind) => archive::create(sources, settings, *kind, now).map(|m| (m.summary(), m.notes)),
            Job::Check(file) => restore::check(sources, settings, file),
            Job::Restore(file, parts) => restore::stage(sources, settings, file, parts, by),
        };
        let (ok, text, notes) = match done {
            Ok((text, notes)) => (true, text, notes),
            Err(e) => (false, e, Vec::new()),
        };
        log(format!("backups: {text}"));
        for n in &notes {
            log(format!("backups: {n}"));
        }
        let outcome = if ok { Outcome::Ok } else { Outcome::Failed };
        let written = audit.lock().unwrap_or_else(PoisonError::into_inner).record(now, by, job.action(), outcome, &text);
        written.into_iter().for_each(log);
        self.state().last = Some(Last { at: now, ok, text, notes });
        ok
    }

    /// Makes scheduled backups for as long as the server runs. Counts from the newest scheduled archive, so a
    /// restart doesn't start the interval again, and from its own last one, so a clock that is changed doesn't
    /// either. After a failure it waits an hour.
    pub fn schedule(&self) {
        let hours = self.0.settings.hours;
        if hours == 0 {
            return;
        }
        let me = self.clone();
        let spawned = std::thread::Builder::new().name("backup-schedule".into()).spawn(move || {
            // When it ran last, and how long to wait from then.
            let mut ran: Option<(Instant, Duration)> = None;
            loop {
                let now = now_unix();
                if ran.is_none_or(|(at, wait)| at.elapsed() >= wait) && due(archive::newest(&me.0.sources.dir, Kind::Scheduled, now), hours, now) {
                    let job = Job::Make(Kind::Scheduled);
                    if me.claim(&job).is_ok() {
                        let made = me.run(job, "schedule");
                        // A little less than the interval: `due` decides on the exact time.
                        ran = Some((Instant::now(), Duration::from_secs(if made { u64::from(hours) * 3600 - 60 } else { 3600 })));
                    }
                }
                std::thread::sleep(Duration::from_secs(20));
            }
        });
        if let Err(e) = spawned {
            (self.0.log)(format!("backups: can't start the schedule: {e}"));
        }
    }
}

/// A scheduled backup is due: none was made in the last `hours`.
fn due(last: Option<u64>, hours: u32, now: u64) -> bool {
    last.is_none_or(|at| now.saturating_sub(at) >= u64::from(hours) * 3600)
}

#[cfg(test)]
mod tests;
