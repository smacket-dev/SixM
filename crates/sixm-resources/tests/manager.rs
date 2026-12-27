//! Start, stop, restart, ensure and refresh through `Manager`, with a runtime that
//! records calls and fails resources whose manifest has `fail_start 'yes'`.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use sixm_resources::{Command, CommandError, Event, Manager, Outcome, Resource, Runtime};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Root(PathBuf);

impl Root {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "sixm-manager-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Root(p)
    }

    /// Writes a resource with a minimal manifest plus `extra` lines (replacing any old one).
    fn res(&self, rel: &str, extra: &str) -> &Self {
        let p = self.0.join(rel).join("fxmanifest.lua");
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, format!("fx_version 'cerulean'\ngame 'gta6'\n{extra}\n")).unwrap();
        self
    }

    fn remove(&self, rel: &str) {
        fs::remove_dir_all(self.0.join(rel)).unwrap();
    }

    fn manager(&self) -> Manager<Rec> {
        Manager::new(&self.0, Rec::default())
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Records `+name@version` for starts and `-name@version` for stops.
#[derive(Default)]
struct Rec {
    log: Vec<String>,
    /// Number of resources loaded right now; must never go negative.
    loaded: Vec<String>,
}

fn tag(r: &Resource) -> String {
    let v = r.manifest.as_ref().and_then(|m| m.version.clone()).unwrap_or_else(|| "-".into());
    format!("{}@{v}", r.name)
}

impl Runtime for Rec {
    fn start(&mut self, r: &Resource) -> Result<(), String> {
        let fail = r.manifest.as_ref().is_some_and(|m| m.metadata("fail_start").next().is_some());
        if fail {
            self.log.push(format!("!{}", tag(r)));
            return Err("script error".into());
        }
        // Every dependency is loaded first.
        for d in &r.manifest.as_ref().unwrap().dependencies {
            assert!(self.loaded.contains(d), "{} started before its dependency {d}", r.name);
        }
        assert!(!self.loaded.contains(&r.name), "{} started twice", r.name);
        self.loaded.push(r.name.clone());
        self.log.push(format!("+{}", tag(r)));
        Ok(())
    }

    fn stop(&mut self, r: &Resource) {
        let i = self.loaded.iter().position(|n| *n == r.name).expect("stop of a resource that isn't loaded");
        self.loaded.remove(i);
        self.log.push(format!("-{}", tag(r)));
    }
}

fn run(m: &mut Manager<Rec>, line: &str) -> Outcome {
    m.runtime_mut().log.clear();
    m.run_line(line).unwrap().unwrap()
}

fn log(m: &Manager<Rec>) -> Vec<&str> {
    m.runtime().log.iter().map(String::as_str).collect()
}

fn text(o: &Outcome) -> Vec<String> {
    o.events.iter().map(|e| e.to_string()).collect()
}

#[test]
fn start_brings_dependencies_first_in_plan_order() {
    let r = Root::new();
    r.res("base", "").res("util", "dependency 'base'").res("zz", "").res("app", "dependencies { 'zz', 'util' }");
    let mut m = r.manager();
    let o = run(&mut m, "start app");
    assert!(o.ok(), "{o:?}");
    assert_eq!(log(&m), ["+base@-", "+util@-", "+zz@-", "+app@-"]);
    assert_eq!(m.running(), ["base", "util", "zz", "app"]);
    // Starting again does nothing.
    let o = run(&mut m, "start app");
    assert_eq!(o.events, [Event::AlreadyRunning("app".into())]);
    assert!(o.ok());
    assert!(log(&m).is_empty());
    // A dependency that already runs is not started again.
    run(&mut m, "stop app");
    let o = run(&mut m, "start app");
    assert_eq!(log(&m), ["+app@-"]);
    assert_eq!(o.events, [Event::Started("app".into())]);
}

#[test]
fn stop_stops_dependents_first_newest_first() {
    let r = Root::new();
    r.res("base", "").res("mid", "dependency 'base'").res("top", "dependency 'mid'").res("side", "dependency 'base'");
    r.res("other", "");
    let mut m = r.manager();
    for n in ["top", "side", "other"] {
        assert!(run(&mut m, &format!("start {n}")).ok());
    }
    let o = run(&mut m, "stop base");
    assert!(o.ok());
    assert_eq!(log(&m), ["-side@-", "-top@-", "-mid@-", "-base@-"]);
    assert_eq!(
        text(&o),
        ["stopped side (it depends on base)", "stopped top (it depends on base)", "stopped mid (it depends on base)", "stopped base"]
    );
    assert_eq!(m.running(), ["other"]);
    assert_eq!(run(&mut m, "stop base").events, [Event::NotRunning("base".into())]);
}

#[test]
fn cycles_and_missing_dependencies_refuse_to_start() {
    let r = Root::new();
    r.res("a", "dependency 'b'").res("b", "dependency 'a'").res("c", "dependency 'a'").res("d", "dependency 'nope'");
    let mut m = r.manager();
    for (n, why) in [("a", "dependency cycle: a -> b -> a"), ("c", "dependency `a` cannot start"), ("d", "`nope` was not found")] {
        let o = run(&mut m, &format!("ensure {n}"));
        assert!(!o.ok());
        let msg = text(&o).join("\n");
        assert!(msg.contains(why), "{msg}");
    }
    assert!(log(&m).is_empty());
    assert!(m.running().is_empty());
    let o = run(&mut m, "start ghost");
    assert_eq!(o.events, [Event::NotFound("ghost".into())]);
    assert!(!o.ok());
}

#[test]
fn failed_start_rolls_back_what_it_started() {
    let r = Root::new();
    r.res("base", "").res("keep", "").res("lib", "dependency 'base'\nfail_start 'yes'").res("app", "dependencies { 'keep', 'lib' }");
    let mut m = r.manager();
    run(&mut m, "start keep");
    let o = run(&mut m, "start app");
    assert!(!o.ok());
    // keep was already running and stays; base was started for app and is stopped again.
    assert_eq!(log(&m), ["+base@-", "!lib@-", "-base@-"]);
    assert_eq!(
        text(&o),
        ["started base", "stopped base again (rolled back)", "couldn't start app: dependency `lib` failed to start: script error"]
    );
    assert_eq!(m.running(), ["keep"]);
}

#[test]
fn restart_restarts_dependents_with_their_new_copies() {
    let r = Root::new();
    r.res("base", "version '1'").res("app", "version '1'\ndependency 'base'").res("other", "version '1'");
    let mut m = r.manager();
    run(&mut m, "start app");
    run(&mut m, "start other");
    r.res("base", "version '2'").res("app", "version '2'\ndependency 'base'").res("other", "version '2'");
    // Without refresh, the old scan is used.
    run(&mut m, "restart base");
    assert_eq!(log(&m), ["-app@1", "-base@1", "+base@1", "+app@1"]);
    let o = run(&mut m, "refresh");
    assert_eq!(text(&o), ["refreshed: 0 added, 0 removed, 3 changed; changed app, base, other"]);
    assert!(log(&m).is_empty(), "refresh must not touch running resources");
    assert_eq!(m.deployed("other").unwrap().manifest.as_ref().unwrap().version.as_deref(), Some("1"));
    let o = run(&mut m, "restart base");
    assert!(o.ok());
    assert_eq!(log(&m), ["-app@1", "-base@1", "+base@2", "+app@2"]);
    assert_eq!(m.running(), ["other", "base", "app"]);
    // Restarting something that does not run does nothing.
    run(&mut m, "stop app");
    let o = run(&mut m, "restart app");
    assert_eq!(o.events, [Event::NotRunning("app".into())]);
    assert!(log(&m).is_empty());
}

#[test]
fn restart_keeps_the_last_good_deployment() {
    let r = Root::new();
    r.res("base", "version '1'").res("app", "version '1'\ndependency 'base'");
    let mut m = r.manager();
    run(&mut m, "start app");

    // A copy that fails its checks is refused before anything stops.
    r.res("base", "version '2'\ndata_file 'X' 'x.meta'");
    run(&mut m, "refresh");
    let o = run(&mut m, "restart base");
    assert!(!o.ok());
    assert!(log(&m).is_empty());
    assert!(text(&o)[0].starts_with("didn't restart base, the running copy is unchanged: it has errors"), "{o:?}");

    // A copy that fails while starting: the old one runs again, and so does app.
    r.res("base", "version '3'\nfail_start 'yes'");
    run(&mut m, "refresh");
    let o = run(&mut m, "ensure base");
    assert!(!o.ok());
    assert_eq!(log(&m), ["-app@1", "-base@1", "!base@3", "+base@1", "+app@1"]);
    assert_eq!(m.running(), ["base", "app"]);
    assert!(text(&o).iter().any(|l| l == "couldn't start the new copy of base, so the previous one runs again: script error"));
    assert_eq!(m.deployed("base").unwrap().manifest.as_ref().unwrap().version.as_deref(), Some("1"));

    // A dependent whose new copy fails keeps its old copy too.
    r.res("base", "version '4'").res("app", "version '4'\ndependency 'base'\nfail_start 'yes'");
    run(&mut m, "refresh");
    let o = run(&mut m, "restart base");
    assert_eq!(log(&m), ["-app@1", "-base@1", "+base@4", "!app@4", "+app@1"]);
    assert!(!o.ok());
    assert_eq!(m.running(), ["base", "app"]);
}

#[test]
fn removed_resources_keep_running_until_stopped() {
    let r = Root::new();
    r.res("gone", "");
    let mut m = r.manager();
    run(&mut m, "start gone");
    r.remove("gone");
    let o = run(&mut m, "refresh");
    assert_eq!(text(&o), ["refreshed: 0 added, 1 removed, 0 changed; removed gone"]);
    assert!(m.is_running("gone"));
    let o = run(&mut m, "restart gone");
    assert!(!o.ok());
    assert!(log(&m).is_empty());
    assert!(run(&mut m, "stop gone").ok());
    assert_eq!(log(&m), ["-gone@-"]);
    assert_eq!(run(&mut m, "start gone").events, [Event::NotFound("gone".into())]);
}

#[test]
fn refresh_finds_new_resources() {
    let r = Root::new();
    let mut m = r.manager();
    assert_eq!(run(&mut m, "start late").events, [Event::NotFound("late".into())]);
    r.res("late", "").res("broken", "game 'gta5'");
    let o = run(&mut m, "refresh");
    assert_eq!(o.events.len(), 1);
    let Event::Refreshed { added, errors, .. } = &o.events[0] else { panic!() };
    assert_eq!(added, &["broken", "late"]);
    assert!(*errors >= 1);
    assert!(run(&mut m, "start late").ok());
}

#[test]
fn categories() {
    let r = Root::new();
    r.res("base", "")
        .res("[cars]/sports", "dependency 'base'")
        .res("[cars]/[old]/vintage", "dependency 'sports'")
        .res("[cars]/bad", "dependency 'missing'")
        .res("[maps]/island", "");
    let mut m = r.manager();
    let o = run(&mut m, "start [cars]");
    assert!(!o.ok(), "bad is reported");
    assert_eq!(log(&m), ["+base@-", "+sports@-", "+vintage@-"]);
    assert!(text(&o).last().unwrap().starts_with("couldn't start bad: dependency `missing` was not found"));
    run(&mut m, "start [maps]");
    // Restarting the category restarts each member once.
    let o = run(&mut m, "restart [cars]");
    assert!(o.ok(), "{o:?}");
    assert_eq!(log(&m), ["-vintage@-", "-sports@-", "+sports@-", "+vintage@-"]);
    let o = run(&mut m, "stop [cars]");
    assert!(o.ok(), "{o:?}");
    assert_eq!(log(&m), ["-vintage@-", "-sports@-"]);
    assert_eq!(m.running(), ["base", "island"]);
    assert_eq!(run(&mut m, "stop [nothing]").events, [Event::NotFound("[nothing]".into())]);
    // Stopping an empty but existing category is fine.
    assert!(run(&mut m, "stop [cars]").ok());
}

#[test]
fn server_cfg_runs_every_line_and_reports_others() {
    let r = Root::new();
    r.res("chat", "").res("race", "dependency 'chat'").res("bad", "fail_start 'yes'");
    let mut m = r.manager();
    let cfg = "\u{feff}# SixM server.cfg\nensure chat\n// comment\nstart bad\n\nENSURE race\nset sv_hostname \"x\"\nstop\nstart race\n";
    let (done, problems) = m.exec_cfg(cfg);
    let lines: Vec<(usize, String, bool)> = done.iter().map(|(l, c, o)| (*l, c.to_string(), o.ok())).collect();
    assert_eq!(
        lines,
        [(2, "ensure chat".into(), true), (4, "start bad".into(), false), (6, "ensure race".into(), true), (9, "start race".into(), true)]
    );
    assert_eq!(problems.len(), 2);
    assert_eq!((problems[0].line, &problems[0].error), (7, &CommandError::Unknown("set".into())));
    assert_eq!(problems[1].line, 8);
    assert_eq!(problems[1].error.to_string(), "usage: stop <resource or [category]>");
    assert_eq!(m.running(), ["chat", "race"]);
    let o = m.stop_all();
    assert_eq!(text(&o), ["stopped race", "stopped chat"]);
    assert!(m.running().is_empty());
}

#[test]
fn command_parsing() {
    assert_eq!(Command::parse("  start \"chat\"  "), Ok(Some(Command::Start("chat".into()))));
    assert_eq!(Command::parse("Refresh"), Ok(Some(Command::Refresh)));
    assert_eq!(Command::parse("restart [cars]"), Ok(Some(Command::Restart("[cars]".into()))));
    assert_eq!(Command::parse("# start x"), Ok(None));
    assert_eq!(Command::parse("\r\n"), Ok(None));
    assert!(matches!(Command::parse("refresh now"), Err(CommandError::Usage(_))));
    assert!(matches!(Command::parse("ensure a b"), Err(CommandError::Usage(_))));
    assert!(matches!(Command::parse("start \"\""), Err(CommandError::Usage(_))));
    assert_eq!(Command::parse("quit"), Err(CommandError::Unknown("quit".into())));
}

/// Fails starts while `fail` is set, whatever the manifest says.
#[derive(Default)]
struct Flaky {
    fail: bool,
    log: Vec<String>,
}

impl Runtime for Flaky {
    fn start(&mut self, r: &Resource) -> Result<(), String> {
        self.log.push(format!("+{}", r.name));
        if self.fail {
            Err("out of memory".into())
        } else {
            Ok(())
        }
    }
    fn stop(&mut self, r: &Resource) {
        self.log.push(format!("-{}", r.name));
    }
}

#[test]
fn restart_where_both_copies_fail_leaves_dependents_stopped() {
    let r = Root::new();
    r.res("base", "").res("app", "dependency 'base'").res("solo", "");
    let mut m = Manager::new(&r.0, Flaky::default());
    assert!(m.run(&Command::Ensure("app".into())).ok());
    assert!(m.run(&Command::Ensure("solo".into())).ok());
    m.runtime_mut().fail = true;
    let o = m.run(&Command::Restart("base".into()));
    assert!(!o.ok());
    let msgs: Vec<String> = o.events.iter().map(|e| e.to_string()).collect();
    assert_eq!(msgs[0], "stopped app (it depends on base)");
    assert!(msgs.iter().any(|l| l == "couldn't start base: out of memory; the previous copy failed too: out of memory"), "{msgs:?}");
    assert!(msgs.last().unwrap().starts_with("couldn't start app:"), "{msgs:?}");
    // Unrelated resources keep running.
    assert_eq!(m.running(), ["solo"]);
    m.runtime_mut().fail = false;
    let o = m.run(&Command::Ensure("app".into()));
    assert!(o.ok());
    assert_eq!(m.running(), ["solo", "base", "app"]);
}

#[test]
fn restart_prepares_dependencies_in_exact_order_and_uses_the_staged_bytes() {
    use sixm_resources::{PreparedRestartSources, RestartSourceBudget};

    struct Snap { fixture: PathBuf, checked: std::cell::RefCell<Vec<String>>, rec: Rec }
    impl Runtime for Snap {
        fn start(&mut self, r: &Resource) -> Result<(), String> { self.rec.start(r) }
        fn stop(&mut self, r: &Resource) {
            if r.name == "target" {
                // Simulate a later disk edit during lifecycle activity after successful preflight.
                fs::write(self.fixture.join("base/entry.lua"), b"disk edit").unwrap();
            }
            self.rec.stop(r);
        }
        fn preflight_restart(
            &self, r: &Resource, budget: &mut RestartSourceBudget,
        ) -> Result<Option<PreparedRestartSources>, String> {
            self.checked.borrow_mut().push(r.name.clone());
            if r.name == "base" {
                let bytes = fs::read(self.fixture.join("base/entry.lua")).unwrap();
                assert!(bytes.len() as u64 <= budget.next_entry()?);
                budget.record_bytes(bytes.len() as u64)?;
                return Ok(Some(PreparedRestartSources::new(r, vec![("entry.lua".into(), bytes.into())])));
            }
            Ok(None)
        }
        fn start_prepared(&mut self, r: &Resource, prepared: PreparedRestartSources) -> Result<(), String> {
            assert_eq!(r.name, "base");
            assert_eq!(prepared.into_sources(r)?, [("entry.lua".into(), b"checked bytes".to_vec().into())]);
            assert_eq!(fs::read(self.fixture.join("base/entry.lua")).unwrap(), b"disk edit");
            self.start(r)
        }
    }

    let root = Root::new();
    root.res("target", "version '1'").res("existing", "").res("downstream", "dependency 'target'");
    let mut m = Manager::new(&root.0, Snap { fixture: root.0.clone(), checked: Default::default(), rec: Rec::default() });
    assert!(m.run_line("start downstream").unwrap().unwrap().ok());
    assert!(m.run_line("start existing").unwrap().unwrap().ok());
    root.res("target", "version '2'\ndependencies { 'leaf', 'existing' }")
        .res("leaf", "dependency 'base'").res("base", "server_script 'entry.lua'");
    fs::write(root.0.join("base/entry.lua"), b"checked bytes").unwrap();
    m.run_line("refresh").unwrap();
    let before = m.runtime().rec.log.clone();
    let preview = m.preview_restart_details("target").unwrap();
    assert_eq!(preview.stop_order, ["downstream", "target"]);
    assert_eq!(preview.dependencies_prepared, 2);
    assert!(preview.dependency_lua_checked);
    // Running dependents are preflighted too (#177).
    assert_eq!(*m.runtime().checked.borrow(), ["base", "leaf", "target", "downstream"]);
    assert_eq!(m.runtime().rec.log, before);

    assert!(m.run_line("restart target").unwrap().unwrap().ok());
    assert_eq!(*m.runtime().checked.borrow(), ["base", "leaf", "target", "downstream", "base", "leaf", "target", "downstream"]);
    assert_eq!(&m.runtime().rec.log[before.len()..], [
        "-downstream@-", "-target@1", "+base@-", "+leaf@-", "+target@2", "+downstream@-",
    ]);
}

#[test]
fn restart_rejects_resource_fanout_before_stopping_but_normal_start_is_unchanged() {
    let root = Root::new();
    root.res("target", "");
    let mut m = root.manager();
    assert!(run(&mut m, "start target").ok());
    let deps: Vec<_> = (0..32).map(|i| format!("dep-{i:02}")).collect();
    for dep in &deps { root.res(dep, ""); }
    let deps: Vec<_> = deps.into_iter().map(|dep| format!("'{dep}'")).collect();
    root.res("target", &format!("dependencies {{ {} }}", deps.join(", ")));
    run(&mut m, "refresh");
    assert!(m.preview_restart("target").unwrap_err().to_string().contains("exceeds 32 resources"));
    let restart = run(&mut m, "restart target");
    assert!(matches!(&restart.events[..], [Event::NotRestarted { reason, .. }] if reason.contains("exceeds 32 resources")));
    assert!(log(&m).is_empty());
    assert_eq!(m.running(), ["target"]);
    assert!(run(&mut m, "stop target").ok());
    assert!(run(&mut m, "start target").ok());
    assert_eq!(m.running().len(), 33);
}
