//! SixM v0.6: the crash-restart supervisor (`sixm-server --supervise`).
//!
//! The supervisor runs the server as a child process with the same arguments and decides what to do
//! when it exits:
//!
//! - exit 0 (`quit` on the console): stop.
//! - exit [`EXIT_RESTART`] (a planned restart): start it again at once.
//! - exit 2 (bad arguments or config): stop; starting again would fail the same way.
//! - anything else (a panic, a crash, a kill): a failure. Write a crash report, wait (1 s, doubling to at
//!   most 30 s) and start again. After `max_failures` failures in a row, stop with exit code 1. A run that
//!   lasted [`Policy::stable_after`] or longer clears the count first, so one crash a day never adds up.
//!
//! With updates installed ([`crate::update`]) the server it runs may be another build than itself. A waiting build
//! starts with the next planned restart, and a new build that fails a few times in a row is left for the one
//! before it, without counting toward `max_failures` ([`Programs`]).
//!
//! The deciding is [`Supervisor::after_exit`], separate from processes so it can be tested.

use std::time::Duration;

use crate::restart::EXIT_RESTART;

/// How the server process ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Exit 0: stopped on purpose.
    Quit,
    /// [`EXIT_RESTART`]: a planned restart.
    Restart,
    /// Exit 2: refused its arguments or config.
    Unusable,
    /// Anything else, described ("exit code 101", "signal 11").
    Failed(String),
}

impl Outcome {
    pub fn from_status(status: std::process::ExitStatus) -> Self {
        match status.code() {
            Some(0) => Self::Quit,
            Some(c) if c == i32::from(EXIT_RESTART) => Self::Restart,
            Some(2) => Self::Unusable,
            // Windows status codes (0xC0000005 access violation, 0xC0000409 abort) read best in hex.
            Some(c) if c < 0 || c > 0xFFFF => Self::Failed(format!("exit code {:#010X}", c as u32)),
            Some(c) => Self::Failed(format!("exit code {c}")),
            None => Self::Failed(signal(status)),
        }
    }
}

#[cfg(unix)]
fn signal(status: std::process::ExitStatus) -> String {
    use std::os::unix::process::ExitStatusExt;
    status.signal().map_or("no exit code".into(), |s| format!("signal {s}"))
}

#[cfg(not(unix))]
fn signal(_: std::process::ExitStatus) -> String {
    "no exit code".into()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    /// Failures in a row that stop the supervisor.
    pub max_failures: u32,
    /// A run at least this long clears the failure count.
    pub stable_after: Duration,
    /// The wait after the first failure; it doubles with each further one.
    pub backoff: Duration,
    pub backoff_max: Duration,
}

impl Default for Policy {
    fn default() -> Self {
        Self { max_failures: 5, stable_after: Duration::from_secs(600), backoff: Duration::from_secs(1), backoff_max: Duration::from_secs(30) }
    }
}

/// What the supervisor does next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Next {
    /// Start the server again after this long (zero: at once).
    Start(Duration),
    /// Stop with this exit code.
    Stop(u8),
}

#[derive(Debug, Default)]
pub struct Supervisor {
    pub policy: Policy,
    /// Failures in a row.
    pub failures: u32,
}

impl Supervisor {
    pub fn new(policy: Policy) -> Self {
        Self { policy, failures: 0 }
    }

    /// The server exited with `outcome` after running for `ran`.
    pub fn after_exit(&mut self, outcome: &Outcome, ran: Duration) -> Next {
        if ran >= self.policy.stable_after {
            self.failures = 0;
        }
        match outcome {
            Outcome::Quit => Next::Stop(0),
            Outcome::Unusable => Next::Stop(2),
            Outcome::Restart => {
                self.failures = 0;
                Next::Start(Duration::ZERO)
            }
            Outcome::Failed(_) => {
                self.failures += 1;
                if self.failures >= self.policy.max_failures {
                    return Next::Stop(1);
                }
                let wait = self.policy.backoff.saturating_mul(1 << (self.failures - 1).min(16));
                Next::Start(wait.min(self.policy.backoff_max))
            }
        }
    }
}

/// Which program [`run_loop`] runs. `()` always runs the same one.
pub trait Programs {
    /// Before the first run and after each planned restart: may switch to another build. Returns what to report.
    fn switch(&mut self) -> Vec<String> {
        Vec::new()
    }
    /// The run ended. `Some`: that build is given up, run the one before it at once.
    fn exited(&mut self, _outcome: &Outcome, _ran: Duration, _policy: &Policy) -> Option<Vec<String>> {
        None
    }
    /// The program could not be started. `Some`: run the one before it instead.
    fn cannot_start(&mut self, _why: &str) -> Option<Vec<String>> {
        None
    }
}

impl Programs for () {}

impl Programs for crate::update::store::Builds {
    fn switch(&mut self) -> Vec<String> {
        Self::switch(self)
    }
    fn exited(&mut self, outcome: &Outcome, ran: Duration, policy: &Policy) -> Option<Vec<String>> {
        Self::exited(self, outcome, ran, policy.stable_after, policy.max_failures)
    }
    fn cannot_start(&mut self, why: &str) -> Option<Vec<String>> {
        Self::cannot_start(self, why)
    }
}

/// Runs the loop: `run` starts the server `programs` names and waits for it, returning how it ended and how long
/// it ran (an error: it could not be started); `wait` sleeps; `say` reports. Returns the supervisor's exit code.
pub fn run_loop<P: Programs>(
    policy: Policy,
    programs: &mut P,
    mut run: impl FnMut(&P) -> std::io::Result<(Outcome, Duration)>,
    mut wait: impl FnMut(Duration),
    mut say: impl FnMut(String),
) -> u8 {
    let mut sup = Supervisor::new(policy);
    programs.switch().into_iter().for_each(&mut say);
    loop {
        let (outcome, ran) = match run(programs) {
            Ok(r) => r,
            Err(e) => {
                say(format!("supervisor: can't start the server: {e}"));
                match programs.cannot_start(&e.to_string()) {
                    Some(lines) => {
                        lines.into_iter().for_each(&mut say);
                        sup.failures = 0;
                        continue;
                    }
                    None => return 1,
                }
            }
        };
        if let Some(lines) = programs.exited(&outcome, ran, &sup.policy) {
            lines.into_iter().for_each(&mut say);
            sup.failures = 0;
            continue;
        }
        let next = sup.after_exit(&outcome, ran);
        match (&outcome, &next) {
            (Outcome::Quit, _) => say("supervisor: the server stopped (quit); not restarting".into()),
            (Outcome::Unusable, _) => say("supervisor: the server refused its arguments or config; fix them and start it again".into()),
            (Outcome::Restart, _) => say("supervisor: planned restart; starting the server again".into()),
            (Outcome::Failed(how), Next::Stop(_)) => say(format!(
                "supervisor: the server failed ({how}) {} times in a row; giving up. See the crash-reports folder.",
                sup.failures
            )),
            (Outcome::Failed(how), Next::Start(d)) => say(format!(
                "supervisor: the server failed ({how}) after {} s; failure {} of {}, starting again in {} s",
                ran.as_secs(),
                sup.failures,
                sup.policy.max_failures,
                d.as_secs()
            )),
        }
        match next {
            Next::Stop(code) => return code,
            Next::Start(d) => {
                if !d.is_zero() {
                    wait(d);
                }
                if outcome == Outcome::Restart {
                    programs.switch().into_iter().for_each(&mut say);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHORT: Duration = Duration::from_secs(3);

    fn failed() -> Outcome {
        Outcome::Failed("exit code 101".into())
    }

    #[test]
    fn backs_off_and_stops_after_n_failures_in_a_row() {
        let mut s = Supervisor::new(Policy::default());
        let waits: Vec<Next> = (0..5).map(|_| s.after_exit(&failed(), SHORT)).collect();
        assert_eq!(
            waits,
            vec![
                Next::Start(Duration::from_secs(1)),
                Next::Start(Duration::from_secs(2)),
                Next::Start(Duration::from_secs(4)),
                Next::Start(Duration::from_secs(8)),
                Next::Stop(1),
            ]
        );
    }

    #[test]
    fn backoff_is_capped() {
        let mut s = Supervisor::new(Policy { max_failures: 100, ..Policy::default() });
        let last = (0..40).map(|_| s.after_exit(&failed(), SHORT)).last().unwrap();
        assert_eq!(last, Next::Start(Duration::from_secs(30)));
    }

    #[test]
    fn a_long_run_or_a_planned_restart_clears_the_count() {
        let mut s = Supervisor::new(Policy { max_failures: 3, ..Policy::default() });
        s.after_exit(&failed(), SHORT);
        s.after_exit(&failed(), SHORT);
        // Ran 10 minutes before failing: this is failure 1 again.
        assert_eq!(s.after_exit(&failed(), Duration::from_secs(600)), Next::Start(Duration::from_secs(1)));
        s.after_exit(&failed(), SHORT);
        assert_eq!(s.after_exit(&Outcome::Restart, SHORT), Next::Start(Duration::ZERO));
        assert_eq!(s.failures, 0);
        s.after_exit(&failed(), SHORT);
        s.after_exit(&failed(), SHORT);
        assert_eq!(s.after_exit(&failed(), SHORT), Next::Stop(1));
    }

    #[test]
    fn quit_and_bad_config_stop() {
        let mut s = Supervisor::new(Policy::default());
        assert_eq!(s.after_exit(&Outcome::Quit, SHORT), Next::Stop(0));
        assert_eq!(s.after_exit(&Outcome::Unusable, SHORT), Next::Stop(2));
    }

    #[test]
    fn the_loop_restarts_failed_runs_until_the_limit() {
        let mut runs = 0;
        let mut waited = Vec::new();
        let mut said = Vec::new();
        let code = run_loop(
            Policy { max_failures: 3, ..Policy::default() },
            &mut (),
            |_| {
                runs += 1;
                Ok((if runs == 1 { Outcome::Restart } else { failed() }, SHORT))
            },
            |d| waited.push(d.as_secs()),
            |s| said.push(s),
        );
        assert_eq!((code, runs), (1, 4), "one planned restart, then three failures");
        assert_eq!(waited, vec![1, 2]);
        assert!(said.last().unwrap().contains("failed (exit code 101) 3 times in a row; giving up"), "{said:?}");
    }

    #[test]
    fn the_loop_stops_when_the_server_quits_or_cannot_start() {
        let mut runs = 0;
        let code = run_loop(
            Policy::default(),
            &mut (),
            |_| {
                runs += 1;
                Ok((if runs < 3 { failed() } else { Outcome::Quit }, SHORT))
            },
            |_| {},
            |_| {},
        );
        assert_eq!((code, runs), (0, 3));
        let code = run_loop(Policy::default(), &mut (), |_| Err(std::io::Error::other("missing")), |_| {}, |_| {});
        assert_eq!(code, 1);
    }

    #[cfg(unix)]
    #[test]
    fn reads_real_exit_statuses() {
        use std::process::Command;
        let st = |c: &str| Command::new("sh").args(["-c", c]).status().unwrap();
        assert_eq!(Outcome::from_status(st("exit 0")), Outcome::Quit);
        assert_eq!(Outcome::from_status(st("exit 3")), Outcome::Restart);
        assert_eq!(Outcome::from_status(st("exit 2")), Outcome::Unusable);
        assert_eq!(Outcome::from_status(st("exit 101")), Outcome::Failed("exit code 101".into()));
        assert_eq!(Outcome::from_status(st("kill -9 $$")), Outcome::Failed("signal 9".into()));
    }
}
