//! Release lists, signatures, archives, the switch and rollback, and the agent's policy.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::agent::{Action, Agent, EMPTY_FOR_S};
use super::store::{self, Builds, StageError, State};
use super::*;
use crate::console::UpdateCmd;
use crate::supervise::{run_loop, Outcome, Policy};

const SHORT: Duration = Duration::from_secs(3);

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sixm-update-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn b(s: &str) -> Build {
    Build::parse(s).unwrap()
}

fn zip_of(path: &Path, files: &[(&str, &[u8])]) {
    let mut z = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
    for (name, body) in files {
        z.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        z.write_all(body).unwrap();
    }
    z.finish().unwrap();
}

/// A folder with a signed release whose server is a script answering `--version`, and its public key.
#[cfg(unix)]
fn release(d: &Path, version: &str, says: &str) -> [u8; 32] {
    release_with(d, version, says, now(), 30, &[])
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

#[cfg(unix)]
fn release_with(d: &Path, version: &str, says: &str, now: u64, valid_days: u64, revoked: &[&str]) -> [u8; 32] {
    std::fs::create_dir_all(d).unwrap();
    let key = d.with_extension("key");
    if !key.exists() {
        std::fs::write(key.with_extension("pub"), sign::make_key(&key).unwrap()).unwrap();
    }
    let file = format!("SixM-{version}.zip");
    let script = format!("#!/bin/sh\necho '{says}'\n");
    let top = format!("SixM-{version}");
    zip_of(&d.join(&file), &[
        (&format!("{top}/server/{SERVER_EXE}"), script.as_bytes()),
        (&format!("{top}/server/dotnet/SixM.Core.dll"), b"x"),
        (&format!("{top}/mods/client.dll"), b"not for servers"),
    ]);
    // Each call is a list of its own, whatever its clock says.
    let _ = std::fs::remove_file(d.join(MANIFEST));
    let terms = sign::Terms { now, valid_days, revoked: revoked.iter().map(|r| b(r)).collect() };
    sign::publish(&key, d, b(version), &[(platform(), file)], terms).unwrap();
    unhex(&std::fs::read_to_string(key.with_extension("pub")).unwrap()).unwrap()
}

/// `v` as an installed build.
fn installed(d: &Path, v: &str) {
    let p = store::build_dir(d, b(v));
    std::fs::create_dir_all(&p).unwrap();
    std::fs::write(p.join(SERVER_EXE), "x").unwrap();
    std::fs::write(p.join("archive.sha256"), "x").unwrap();
}

fn builds(d: &Path, own: &str) -> Builds {
    let (x, said) = Builds::open(d.into(), "installed-server".into(), b(own));
    assert!(said.is_empty(), "{said:?}");
    x
}

fn failed() -> Outcome {
    Outcome::Failed("exit code 101".into())
}

#[test]
fn versions_parse_and_order() {
    assert_eq!(b("0.0.92-sixm.3").to_string(), "0.0.92-sixm.3");
    assert_eq!(b("0.0.92").to_string(), "0.0.92");
    assert!(b("0.0.92") < b("0.0.92-sixm.1") && b("0.0.92-sixm.9") < b("0.0.92-sixm.10") && b("0.0.92-sixm.10") < b("0.0.93"));
    for bad in ["", "1", "1.2", "1.2.3.4", "1.2.x", "1.2.3-sixm.0", "1.2.3-sixm.", "1.2.3-beta", "+1.2.3", "../1.2.3", "1.2.70000"] {
        assert_eq!(Build::parse(bad), None, "{bad}");
    }
}

#[test]
fn release_lists_are_strict_about_what_they_name() {
    let sha = "ab".repeat(32);
    let good = format!("sixm-update 1\nversion 0.0.92-sixm.3\nissued 100\nexpires 200\nrevoked 0.0.92-sixm.2\nfuture thing\narchive linux-x86_64 a.zip 10 {sha}\n");
    let m = Manifest::parse(&good).unwrap();
    assert_eq!((m.version, m.archives.len()), (b("0.0.92-sixm.3"), 1));
    assert_eq!(Manifest::parse(&m.to_text()).unwrap(), m);
    for bad in [
        String::new(),
        good.replace("update 1", "update 2"),
        good.replace("version 0.0.92-sixm.3\n", ""),
        good.replace("issued 100\n", ""),
        good.replace("expires 200\n", ""),
        good.replace("expires 200", "expires 100"),
        good.replace("revoked 0.0.92-sixm.2", "revoked 0.0.92-sixm.3"),
        format!("{good}issued 5\n"),
        good.replace("a.zip", "../a.zip"),
        good.replace("a.zip", "x/a.zip"),
        good.replace("a.zip", ".hidden"),
        good.replace("a.zip 10", "a.zip 0"),
        good.replace("a.zip 10", "a.zip 99999999999"),
        good.replace(&sha, "abcd"),
        format!("{good}archive linux-x86_64 b.zip 10 {sha}\n"),
        format!("{good}version 9.9.9\n"),
    ] {
        assert!(Manifest::parse(&bad).is_err(), "{bad}");
    }
}

#[test]
fn settings_need_a_key_and_a_safe_source() {
    let set = |k: &str, v: &str| Settings::default().set(k, v);
    for ok in ["", "https://example.com/releases", "/srv/builds", "D:\\builds", "http://127.0.0.1:8080/x"] {
        assert_eq!(set("update_source", ok), Ok(()), "{ok}");
    }
    for bad in ["http://example.com/x", "ftp://example.com", "https://user:pw@example.com/", "https://example.com/?token=1", "https://", "http://127.0.0.1.example.com/"] {
        let e = set("update_source", bad).unwrap_err();
        assert!(!e.contains("pw") && !e.contains("token"), "{e}");
    }
    assert!(set("update_key", "abcd").is_err());
    assert!(set("update_mode", "always").is_err());
    assert!(set("update_check_hours", "0").is_err());
    let cfg = crate::Config::parse("port = 1\nupdate_source = \"/srv/builds\"");
    assert_eq!(cfg.unwrap_err().line, 2);
    let key = "cd".repeat(32);
    let c = crate::Config::parse(&format!("update_source = \"/srv/builds/\"\nupdate_key = \"{key}, {key}\"\nupdate_mode = \"empty\"\nupdate_check_hours = 12\nupdate_protocol_changes = true")).unwrap();
    assert_eq!((c.update.source.as_str(), c.update.keys.len(), c.update.mode, c.update.check_hours, c.update.protocol_changes), ("/srv/builds/", 2, Mode::Empty, 12, true));
    assert!(crate::Config::default().update.source.is_empty(), "off by default");
}

#[cfg(unix)]
#[test]
fn only_a_list_signed_by_a_configured_key_is_used() {
    let d = dir("sign");
    let src = d.join("feed");
    let source = src.to_str().unwrap();
    let key = release(&src, "9.0.1", "sixm-server 9.0.1 protocol 5");
    assert_eq!(feed::check(source, &[key]).unwrap().version, b("9.0.1"));
    assert_eq!(feed::check(source, &[[7; 32], key]).unwrap().version, b("9.0.1"), "a second key works too");
    assert!(feed::check(source, &[[7; 32]]).unwrap_err().contains("does not match update_key"));
    assert!(feed::check(source, &[]).is_err());
    // One changed byte in the list.
    let list = std::fs::read_to_string(src.join(MANIFEST)).unwrap();
    std::fs::write(src.join(MANIFEST), list.replace("9.0.1", "9.0.2")).unwrap();
    assert!(feed::check(source, &[key]).unwrap_err().contains("does not match"));
    std::fs::write(src.join(SIGNATURE), "zz").unwrap();
    assert!(feed::check(source, &[key]).is_err());
    std::fs::write(src.join(MANIFEST), vec![b'x'; MAX_MANIFEST as usize + 1]).unwrap();
    assert!(feed::check(source, &[key]).unwrap_err().contains("too large"));
    // A key file is private and never replaced.
    use std::os::unix::fs::PermissionsExt;
    let file = src.with_extension("key");
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    assert!(sign::make_key(&file).is_err());
    std::fs::remove_dir_all(d).unwrap();
}

#[cfg(unix)]
#[test]
fn a_build_is_verified_unpacked_and_tried_out() {
    let d = dir("stage");
    let (src, up) = (d.join("feed"), d.join("up"));
    let source = src.to_str().unwrap();
    let key = release(&src, "9.0.1", "sixm-server 9.0.1 protocol 5");
    let a = feed::check(source, &[key]).unwrap().archive(&platform()).unwrap().clone();
    assert_eq!(store::stage(&up, source, b("9.0.1"), &a), Ok(5));
    let folder = store::build_dir(&up, b("9.0.1"));
    assert!(folder.join("dotnet/SixM.Core.dll").is_file());
    assert!(!folder.join("client.dll").exists() && !folder.join("mods").exists(), "only server/ is unpacked");
    assert!(!up.join("download.part").exists());
    // A changed archive of the same length.
    let zip = src.join(&a.file);
    let mut bytes = std::fs::read(&zip).unwrap();
    bytes[40] ^= 1;
    std::fs::write(&zip, &bytes).unwrap();
    assert_eq!(store::stage(&up, source, b("9.0.1"), &a), Ok(5), "already here from the signed archive");
    std::fs::remove_dir_all(&folder).unwrap();
    assert!(matches!(store::stage(&up, source, b("9.0.1"), &a), Err(StageError::Retry(e)) if e.contains("does not match the size and SHA-256")));
    bytes.push(0);
    std::fs::write(&zip, &bytes).unwrap();
    assert!(matches!(store::stage(&up, source, b("9.0.1"), &a), Err(StageError::Retry(e)) if e.contains("larger than")));
    assert!(!store::is_installed(&up, b("9.0.1")) && !up.join("download.part").exists());
    // Signed, but not what it says, or not a program for this machine.
    release(&src, "9.0.2", "sixm-server 9.0.1 protocol 5");
    let a = feed::check(source, &[key]).unwrap().archives[0].clone();
    assert!(matches!(store::stage(&up, source, b("9.0.2"), &a), Err(StageError::Unusable(e)) if e.contains("holds server 9.0.1")));
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn archives_with_unsafe_paths_or_no_server_are_refused() {
    let d = dir("zip");
    let z = d.join("a.zip");
    let exe = format!("server/{SERVER_EXE}");
    for bad in ["../server/x", "server/../../x", "/server/x", "server\\x", "C:/server/x", "R/server/a//b"] {
        zip_of(&z, &[(&exe, b"x"), (bad, b"x")]);
        assert!(store::check_archive(&z, SERVER_EXE).unwrap_err().contains("unsafe path"), "{bad}");
    }
    for bad in ["server/CON", "server/x/nul.txt", "server/foo.", "server/foo ", "server/a?", "server/é", "server/com1.dll"] {
        zip_of(&z, &[(&exe, b"x"), (bad, b"x")]);
        assert!(store::check_archive(&z, SERVER_EXE).unwrap_err().contains("not every system"), "{bad}");
    }
    for (one, two, why) in [("server/a", "server/A", "twice"), ("server/a", "R/server/a", "twice"), ("server/a", "server/A/b", "as a file and as a folder")] {
        zip_of(&z, &[(&exe, b"x"), (one, b"x"), (two, b"x")]);
        assert!(store::check_archive(&z, SERVER_EXE).unwrap_err().contains(why), "{one} {two}");
    }
    zip_of(&z, &[("R/mods/sixm-server", b"x"), ("sixm-server", b"x")]);
    assert!(store::check_archive(&z, SERVER_EXE).is_err());
    zip_of(&z, &[(&exe, b"x")]);
    assert_eq!(store::check_archive(&z, SERVER_EXE), Ok(()));
    std::fs::write(&z, "not a zip").unwrap();
    assert!(store::check_archive(&z, SERVER_EXE).is_err());
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn the_state_survives_a_round_trip_and_a_damaged_file_is_not_trusted() {
    let d = dir("state");
    assert_eq!(State::load(&d), Ok(State::default()));
    let s = State {
        current: Some(b("0.0.93")),
        previous: Some(None),
        pending: Some(Some(b("0.0.94-sixm.2"))),
        staged: Some(b("0.0.95")),
        seen: 1_797_900_000,
        trial: Some(1),
        bad: vec![b("0.0.92")],
        note: "two\nlines".into(),
    };
    s.save(&d).unwrap();
    assert_eq!(State::load(&d).unwrap(), State { note: "two lines".into(), ..s });
    std::fs::write(d.join("state.txt"), "current ../../evil\n").unwrap();
    assert!(State::load(&d).is_err());
    let (x, said) = Builds::open(d.clone(), "installed-server".into(), b("0.0.91"));
    assert_eq!((x.exe(), said.len()), ("installed-server".into(), 1));
    std::fs::remove_dir_all(d).unwrap();
}

/// Through the supervisor's own loop: the new build crashes, the old one comes back and keeps running.
#[test]
fn a_crash_looping_build_is_rolled_back_and_remembered() {
    let d = dir("rollback");
    installed(&d, "0.0.92");
    State { pending: Some(Some(b("0.0.92"))), ..State::default() }.save(&d).unwrap();
    let mut x = builds(&d, "0.0.91");
    let (mut ran, mut said) = (Vec::new(), Vec::new());
    let code = run_loop(
        Policy::default(),
        &mut x,
        |x| {
            ran.push(x.build().to_string());
            Ok((if x.build() == b("0.0.92") { failed() } else { Outcome::Quit }, SHORT))
        },
        |_| {},
        |l| said.push(l),
    );
    assert_eq!((code, ran.join(" ").as_str()), (0, "0.0.92 0.0.92 0.0.92 0.0.91"));
    assert!(said.iter().any(|l| l.contains("rolled back from 0.0.92 to 0.0.91 (the installed server): it failed 3 times in a row")), "{said:?}");
    let s = State::load(&d).unwrap();
    assert_eq!((s.current, s.trial, s.bad), (None, None, vec![b("0.0.92")]));
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn rollback_goes_to_the_build_before_and_counts_across_supervisor_restarts() {
    let d = dir("previous");
    installed(&d, "0.0.92");
    installed(&d, "0.0.93");
    State { current: Some(b("0.0.92")), pending: Some(Some(b("0.0.93"))), ..State::default() }.save(&d).unwrap();
    let p = Policy::default();
    let mut x = builds(&d, "0.0.91");
    x.switch();
    assert_eq!(x.build(), b("0.0.93"));
    assert_eq!(x.exited(&failed(), SHORT, p.stable_after, 5), None);
    assert_eq!(x.exited(&failed(), SHORT, p.stable_after, 5), None);
    // The machine restarts: a new supervisor reads the count back.
    let mut x = builds(&d, "0.0.91");
    x.switch();
    assert!(x.exited(&failed(), SHORT, p.stable_after, 5).is_some());
    assert_eq!(x.build(), b("0.0.92"));
    // If that crash-loops now as well, the installed server is next, and there it ends.
    assert!(x.exited(&failed(), SHORT, p.stable_after, 1).is_some());
    assert_eq!(x.exe(), PathBuf::from("installed-server"));
    assert_eq!(x.exited(&failed(), SHORT, p.stable_after, 1), None);
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn a_new_build_that_refuses_the_config_or_cannot_start_goes_at_once_and_a_long_run_keeps_it() {
    let d = dir("trial");
    let p = Policy::default();
    let fresh = |d: &Path| {
        installed(d, "0.0.92");
        State { pending: Some(Some(b("0.0.92"))), ..State::default() }.save(d).unwrap();
        let mut x = builds(d, "0.0.91");
        x.switch();
        x
    };
    assert!(fresh(&d).exited(&Outcome::Unusable, SHORT, p.stable_after, 5).is_some());
    assert!(fresh(&d).cannot_start("missing").is_some());
    assert!(builds(&d, "0.0.91").cannot_start("missing").is_none(), "nothing before the installed server");
    let mut x = fresh(&d);
    assert_eq!(x.exited(&failed(), p.stable_after, p.stable_after, 5), None);
    for _ in 0..4 {
        assert_eq!(x.exited(&failed(), SHORT, p.stable_after, 5), None, "kept after ten good minutes");
    }
    assert_eq!(x.build(), b("0.0.92"));
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn a_newer_installed_server_wins_and_old_builds_are_deleted() {
    let d = dir("newer");
    for v in ["0.0.90", "0.0.92", "0.0.93"] {
        installed(&d, v);
    }
    State { current: Some(b("0.0.93")), previous: Some(Some(b("0.0.92"))), ..State::default() }.save(&d).unwrap();
    builds(&d, "0.0.91").switch();
    assert!(!store::build_dir(&d, b("0.0.90")).exists());
    assert!(store::is_installed(&d, b("0.0.92")));
    let mut x = builds(&d, "0.0.94");
    x.switch();
    assert_eq!(x.exe(), PathBuf::from("installed-server"));
    assert!(!store::build_dir(&d, b("0.0.93")).exists());
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn a_build_still_on_trial_is_not_what_to_go_back_to() {
    let d = dir("untried");
    installed(&d, "0.0.92");
    installed(&d, "0.0.93");
    State { current: Some(b("0.0.92")), trial: Some(2), previous: Some(None), pending: Some(Some(b("0.0.93"))), ..State::default() }.save(&d).unwrap();
    let mut x = builds(&d, "0.0.91");
    x.switch();
    assert!(x.exited(&Outcome::Unusable, SHORT, Duration::from_secs(600), 5).is_some());
    assert_eq!(x.exe(), PathBuf::from("installed-server"));
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn going_back_to_a_build_the_installed_server_caught_up_with_runs_the_installed_server() {
    let d = dir("caught-up");
    installed(&d, "0.0.92");
    installed(&d, "0.0.93");
    State { current: Some(b("0.0.93")), pending: Some(Some(b("0.0.92"))), ..State::default() }.save(&d).unwrap();
    let mut x = builds(&d, "0.0.92");
    x.switch();
    assert_eq!((x.exe(), x.build()), ("installed-server".into(), b("0.0.92")));
    assert_eq!(State::load(&d).unwrap().bad, [b("0.0.93")]);
    std::fs::remove_dir_all(d).unwrap();
}

#[test]
fn an_unreadable_state_deletes_no_build_and_a_failed_write_is_made_up_for() {
    let d = dir("disk");
    installed(&d, "0.0.92");
    installed(&d, "0.0.93");
    std::fs::write(d.join("state.txt"), "current \u{1}\n").unwrap();
    Builds::open(d.clone(), "installed-server".into(), b("0.0.91")).0.switch();
    assert!(store::is_installed(&d, b("0.0.92")));

    // A folder in the way of the new file: writing fails.
    State { current: Some(b("0.0.92")), trial: Some(0), ..State::default() }.save(&d).unwrap();
    let mut x = builds(&d, "0.0.91");
    std::fs::create_dir(d.join("state.txt.new")).unwrap();
    let said = x.exited(&Outcome::Unusable, SHORT, Duration::from_secs(600), 5).unwrap();
    assert!(said.iter().any(|l| l.contains("can't write")), "{said:?}");
    assert_eq!(x.build(), b("0.0.91"), "rolled back all the same");
    // The disk works again and the server asks for another build.
    std::fs::remove_dir(d.join("state.txt.new")).unwrap();
    State { pending: Some(Some(b("0.0.93"))), ..State::load(&d).unwrap() }.save(&d).unwrap();
    x.switch();
    assert_eq!(x.build(), b("0.0.93"));
    let s = State::load(&d).unwrap();
    assert_eq!((s.current, s.pending, s.bad), (Some(b("0.0.93")), None, vec![b("0.0.92")]));

    // Can't record the switch: stay, rather than start a build that could not be left again.
    State { current: None, pending: Some(Some(b("0.0.93"))), ..State::default() }.save(&d).unwrap();
    std::fs::create_dir(d.join("state.txt.new")).unwrap();
    let mut x = builds(&d, "0.0.91");
    assert!(x.switch().iter().any(|l| l.contains("staying on 0.0.91")));
    assert_eq!(x.exe(), PathBuf::from("installed-server"));
    std::fs::remove_dir_all(d).unwrap();
}

/// An agent of server 9.0.0, protocol 5, and its clock.
#[cfg(unix)]
struct Rig {
    a: Agent,
    now: u64,
}

#[cfg(unix)]
impl Rig {
    fn new(d: &Path, key: [u8; 32], mode: Mode, supervised: bool) -> Self {
        let settings = Settings { source: d.join("feed").to_str().unwrap().into(), keys: vec![key], mode, ..Settings::default() };
        let (a, _) = Agent::new(settings, d.join("up"), supervised.then(|| b("9.0.0")), b("9.0.0"), 5);
        Self { a, now: 30 }
    }

    /// Polls until the worker is done; the clock stands still.
    fn settle(&mut self, empty: bool) -> Vec<Action> {
        let (mut out, begun) = (Vec::new(), Instant::now());
        loop {
            out.extend(self.a.poll(self.now, empty));
            if !self.a.status().busy {
                return out;
            }
            assert!(begun.elapsed() < Duration::from_secs(30));
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

#[cfg(unix)]
fn restarts(a: &[Action]) -> Vec<u64> {
    a.iter().filter_map(|a| if let Action::Restart { secs, .. } = a { Some(*secs) } else { None }).collect()
}

#[cfg(unix)]
#[test]
fn empty_mode_waits_for_a_minute_without_players() {
    let d = dir("empty");
    let key = release(&d.join("feed"), "9.0.1", "sixm-server 9.0.1 protocol 5");
    let mut r = Rig::new(&d, key, Mode::Empty, true);
    assert!(restarts(&r.settle(false)).is_empty());
    assert_eq!(State::load(&d.join("up")).unwrap().pending, Some(Some(b("9.0.1"))));
    assert!(restarts(&r.a.poll(1000, false)).is_empty(), "someone is on");
    assert!(restarts(&r.a.poll(1001, true)).is_empty());
    assert!(restarts(&r.a.poll(1002, false)).is_empty(), "someone came back");
    assert!(restarts(&r.a.poll(1003, true)).is_empty());
    assert!(restarts(&r.a.poll(1002 + EMPTY_FOR_S, true)).is_empty());
    assert_eq!(restarts(&r.a.poll(1003 + EMPTY_FOR_S, true)), [0]);
    assert!(restarts(&r.a.poll(1004 + EMPTY_FOR_S, true)).is_empty(), "asked once");
    std::fs::remove_dir_all(d).unwrap();
}

#[cfg(unix)]
#[test]
fn restart_mode_only_waits_and_notify_only_tells() {
    let d = dir("modes");
    let key = release(&d.join("feed"), "9.0.1", "sixm-server 9.0.1 protocol 5");
    let mut r = Rig::new(&d, key, Mode::Notify, true);
    let out = r.settle(true);
    assert!(out.iter().any(|a| matches!(a, Action::Log(l) if l.contains("9.0.1 is out"))), "{out:?}");
    assert_eq!(r.a.status().pending, None);
    // Cancelled during the download: nothing goes in.
    r.a.command(UpdateCmd::Now { secs: None }, true);
    r.a.command(UpdateCmd::Cancel, true).0.iter().for_each(|l| assert_eq!(l, "Cancelled."));
    assert!(restarts(&r.settle(true)).is_empty());
    assert_eq!(r.a.status().pending, None);

    let mut r = Rig::new(&d, key, Mode::Restart, true);
    r.settle(true);
    assert_eq!(r.a.status().pending.as_deref(), Some("9.0.1"));
    assert!(restarts(&r.a.poll(5000, true)).is_empty());
    // Turned down: not taken again by itself, but still on request.
    assert!(r.a.command(UpdateCmd::Cancel, true).0[0].contains("won't be installed by itself"));
    r.now = 30 + 6 * 3600;
    r.settle(true);
    assert_eq!(r.a.status().pending, None);
    r.a.command(UpdateCmd::Now { secs: Some(300) }, false);
    assert_eq!(restarts(&r.settle(false)), [300]);
    assert_eq!(State::load(&d.join("up")).unwrap().bad, []);
    std::fs::remove_dir_all(d).unwrap();
}

#[cfg(unix)]
#[test]
fn a_protocol_change_or_a_failed_build_waits_for_an_operator() {
    let d = dir("proto");
    let key = release(&d.join("feed"), "9.0.1", "sixm-server 9.0.1 protocol 6");
    let mut r = Rig::new(&d, key, Mode::Empty, true);
    let out = r.settle(true);
    assert!(out.iter().any(|a| matches!(a, Action::Log(l) if l.contains("protocol from 5 to 6"))), "{out:?}");
    assert_eq!(r.a.status().pending, None);
    r.a.command(UpdateCmd::Now { secs: None }, false);
    assert_eq!(restarts(&r.settle(false)), [60], "a minute's warning with players on");

    State { bad: vec![b("9.0.1")], ..State::default() }.save(&d.join("up")).unwrap();
    let mut r = Rig::new(&d, key, Mode::Empty, true);
    let out = r.settle(true);
    assert!(out.iter().any(|a| matches!(a, Action::Log(l) if l.contains("failed or was turned down"))), "{out:?}");
    assert_eq!(r.a.status().pending, None);
    std::fs::remove_dir_all(d).unwrap();
}

#[cfg(unix)]
#[test]
fn nothing_is_installed_without_a_supervisor_or_from_an_older_list() {
    let d = dir("older");
    let key = release(&d.join("feed"), "9.0.1", "sixm-server 9.0.1 protocol 5");
    let mut r = Rig::new(&d, key, Mode::Empty, false);
    r.settle(true);
    assert_eq!(r.a.status().pending, None);
    assert!(r.a.command(UpdateCmd::Now { secs: None }, true).0[0].contains("--supervise"));
    // A replayed older list, rightly signed.
    release(&d.join("feed"), "8.9.9", "sixm-server 8.9.9 protocol 5");
    let mut r = Rig::new(&d, key, Mode::Empty, true);
    r.settle(true);
    r.a.command(UpdateCmd::Now { secs: Some(0) }, true);
    assert!(restarts(&r.settle(true)).is_empty());
    assert_eq!((r.a.status().available, r.a.status().last.as_str()), (None, "9.0.0 is the newest build"));
    assert!(r.a.command(UpdateCmd::Rollback { secs: None }, true).0[0].contains("no earlier build"));
    std::fs::remove_dir_all(d).unwrap();
}

#[cfg(unix)]
#[test]
fn a_waiting_build_never_stops_a_server_nobody_restarts_or_restarts_it_over_and_over() {
    let d = dir("alone");
    let key = release(&d.join("feed"), "9.0.1", "sixm-server 9.0.1 protocol 5");
    let up = d.join("up");
    State { current: Some(b("9.0.1")), trial: Some(1), pending: Some(Some(b("9.0.1"))), ..State::default() }.save(&up).unwrap();
    let mut r = Rig::new(&d, key, Mode::Empty, false);
    for t in [1, 100, 700, 10_000] {
        assert!(restarts(&r.a.poll(t, true)).is_empty(), "no supervisor");
    }
    assert_eq!(State::load(&up).unwrap().trial, Some(1), "another build's trial is left alone");
    r.settle(true);
    State { pending: Some(Some(b("9.0.1"))), ..State::default() }.save(&up).unwrap();
    let mut r = Rig::new(&d, key, Mode::Empty, true);
    assert!(restarts(&r.a.poll(1, true)).is_empty());
    assert!(restarts(&r.a.poll(1000, true)).is_empty(), "it was not switched to at the start: wait an hour");
    assert_eq!(restarts(&r.a.poll(3600, true)), [0]);
    r.settle(true);
    std::fs::remove_dir_all(d).unwrap();
}

#[cfg(unix)]
#[test]
fn a_rollback_or_cancel_during_a_check_or_download_holds() {
    let d = dir("order");
    let key = release(&d.join("feed"), "9.0.1", "sixm-server 9.0.1 protocol 5");
    let up = d.join("up");
    installed(&up, "9.0.0");
    let current = State { current: Some(b("9.0.0")), previous: Some(None), ..State::default() };
    current.save(&up).unwrap();
    let mut r = Rig::new(&d, key, Mode::Restart, true);
    r.a.poll(30, true); // the first check is under way
    let (said, out) = r.a.command(UpdateCmd::Rollback { secs: Some(300) }, false);
    assert!(said[0].contains("the installed server") && restarts(&out) == [300], "{said:?}");
    r.settle(true);
    assert_eq!(State::load(&up).unwrap().pending, Some(None));
    let out = r.a.command(UpdateCmd::Cancel, true).1;
    assert!(matches!(&out[..], [Action::CancelRestart { .. }]), "{out:?}");

    current.save(&up).unwrap();
    let mut r = Rig::new(&d, key, Mode::Restart, true);
    r.a.command(UpdateCmd::Now { secs: None }, true);
    r.a.command(UpdateCmd::Cancel, true);
    r.settle(true);
    r.now += 6 * 3600;
    r.settle(true);
    let s = State::load(&up).unwrap();
    assert_eq!((s.pending, s.bad), (None, vec![b("9.0.1")]));
    // Waiting already: a check says so, also in notify mode.
    let mut r = Rig::new(&d, key, Mode::Notify, true);
    r.a.command(UpdateCmd::Now { secs: Some(300) }, false);
    r.settle(false);
    r.a.command(UpdateCmd::Check, false);
    r.settle(false);
    assert!(r.a.status().last.contains("is ready"), "{}", r.a.status().last);
    std::fs::remove_dir_all(d).unwrap();
}

#[cfg(unix)]
#[test]
fn an_older_or_expired_list_is_refused_and_a_withdrawn_build_is_dropped() {
    let d = dir("fresh");
    let (feed, up, t) = (d.join("feed"), d.join("up"), now());
    let says = |v: &str| format!("sixm-server {v} protocol 5");
    let key = release_with(&feed, "9.0.2", &says("9.0.2"), t - 100, 30, &[]);
    let mut r = Rig::new(&d, key, Mode::Restart, true);
    r.settle(true);
    assert_eq!(r.a.status().pending.as_deref(), Some("9.0.2"));
    let check = |r: &mut Rig| {
        r.a.command(UpdateCmd::Check, true);
        r.settle(true)
    };
    // The publisher takes 9.0.2 back.
    release_with(&feed, "9.0.1", &says("9.0.1"), t - 50, 30, &["9.0.2", "9.0.0"]);
    let out = check(&mut r);
    assert!(out.iter().any(|a| matches!(a, Action::Log(l) if l.contains("running build 9.0.0 was withdrawn"))), "{out:?}");
    assert_eq!(r.a.status().pending.as_deref(), Some("9.0.1"));
    // The old list again, rightly signed: also refused after a restart, and when forced.
    release_with(&feed, "9.0.2", &says("9.0.2"), t - 100, 30, &[]);
    check(&mut r);
    assert!(r.a.status().last.contains("older than one seen before"), "{}", r.a.status().last);
    let mut r = Rig::new(&d, key, Mode::Restart, true);
    r.a.command(UpdateCmd::Now { secs: Some(0) }, true);
    assert!(restarts(&r.settle(true)).is_empty());
    assert_eq!(State::load(&up).unwrap().pending, Some(Some(b("9.0.1"))));
    for (issued, why) in [(t - 5 * 86_400, "older than"), (t + 3 * 86_400, "from the future")] {
        release_with(&feed, "9.0.3", &says("9.0.3"), issued, 30, &[]);
        check(&mut r);
        assert!(r.a.status().last.contains(why), "{}", r.a.status().last);
    }
    std::fs::remove_dir_all(&up).unwrap();
    release_with(&feed, "9.0.3", &says("9.0.3"), t - 5 * 86_400, 3, &[]);
    let mut r = Rig::new(&d, key, Mode::Restart, true);
    r.settle(true);
    assert!(r.a.status().last.contains("expired") && r.a.status().pending.is_none(), "{}", r.a.status().last);
    std::fs::remove_dir_all(d).unwrap();
}

#[cfg(unix)]
#[test]
fn signing_again_keeps_withdrawals_and_never_drops_a_platform() {
    let d = dir("resign");
    let feed = d.join("feed");
    release_with(&feed, "9.0.2", "x", 1000, 1, &["9.0.1"]);
    let zip = "SixM-9.0.2.zip".to_string();
    let sign = |v: &str, p: &str, now: u64| {
        let terms = sign::Terms { now, valid_days: 1, revoked: vec![] };
        sign::publish(&feed.with_extension("key"), &feed, b(v), &[(p.into(), zip.clone())], terms)
    };
    assert!(sign("9.0.2", "linux-riscv64", 2000).unwrap_err().contains("already lists"));
    assert!(sign("9.0.2", &platform(), 500).unwrap_err().contains("clock"));
    assert_eq!(sign("9.0.3", &platform(), 2000).unwrap().revoked, [b("9.0.1")]);
    std::fs::remove_dir_all(d).unwrap();
}

#[cfg(unix)]
#[test]
fn a_cancelled_restart_holds_and_a_build_waiting_for_consent_is_kept() {
    let d = dir("hold");
    let (feed, up) = (d.join("feed"), d.join("up"));
    let key = release(&feed, "9.0.1", "sixm-server 9.0.1 protocol 5");
    let mut r = Rig::new(&d, key, Mode::Empty, true);
    r.a.command(UpdateCmd::Now { secs: Some(300) }, true);
    assert_eq!(restarts(&r.settle(true)), [300]);
    r.a.restart_cancelled();
    for t in [100, 200, 10_000] {
        assert!(restarts(&r.a.poll(t, true)).is_empty(), "{t}");
    }
    assert_eq!(r.a.status().pending.as_deref(), Some("9.0.1"), "still goes in at the next planned restart");
    r.settle(true);
    std::fs::remove_dir_all(&up).unwrap();

    release(&feed, "9.0.2", "sixm-server 9.0.2 protocol 6");
    Rig::new(&d, key, Mode::Empty, true).settle(true);
    assert_eq!(State::load(&up).unwrap().staged, Some(b("9.0.2")));
    builds(&up, "9.0.0").switch();
    assert!(store::is_installed(&up, b("9.0.2")), "not deleted at a restart");
    std::fs::remove_dir_all(d).unwrap();
}

/// The same feed over HTTP, from a small server on this machine.
#[cfg(unix)]
#[test]
fn a_feed_over_http_is_checked_the_same_way() {
    use std::io::{BufRead, BufReader};
    let d = dir("http");
    let src = d.join("feed");
    let key = release(&src, "9.0.1", "sixm-server 9.0.1 protocol 5");
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let source = format!("http://{}/builds", l.local_addr().unwrap());
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            let mut lines = BufReader::new(s.try_clone().unwrap()).lines().map_while(Result::ok);
            let first = lines.next().unwrap_or_default();
            lines.take_while(|l| !l.is_empty()).for_each(drop);
            let name = first.split(' ').nth(1).unwrap_or_default().trim_start_matches("/builds/").to_string();
            let (code, body) = std::fs::read(src.join(name)).map_or((404, Vec::new()), |b| (200, b));
            let _ = write!(s, "HTTP/1.1 {code} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
            let _ = s.write_all(&body);
        }
    });
    let m = feed::check(&source, &[key]).unwrap();
    assert_eq!(store::stage(&d.join("up"), &source, m.version, &m.archives[0]), Ok(5));
    assert!(feed::check(&format!("{source}/missing"), &[key]).unwrap_err().contains("answered 404"));
    std::fs::remove_dir_all(d).unwrap();
}
