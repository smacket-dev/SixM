//! The dashboard's rules: roles, ACE, sessions, CSRF, locality and the audit log.

use super::*;
use crate::config::perms::{Perms, RolesConfig};
use sixm_resources::{Manager, NoRuntime};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

const HOST_PW: &str = "host password 123";
const MOD_PW: &str = "moderator password 9";

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sixm-dash-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// An ACL with the dashboard defaults and then `extra` lines (as server.cfg would add).
fn acl(extra: &[&str]) -> Acl {
    let mut a = Acl::default();
    for l in DEFAULT_ACES.iter().chain(extra) {
        a.command(l).unwrap();
    }
    a
}

struct Rig {
    d: Dashboard,
    dir: PathBuf,
    view: SharedView,
    controls: Controls,
    jobs: Arc<Mutex<Vec<Job>>>,
    clock: Arc<AtomicU64>,
}

/// A dashboard with a host `alex` and a moderator `kim`, whose main loop records jobs and answers "Done.".
fn rig(tag: &str, extra_aces: &[&str]) -> Rig {
    rig_in(dir(tag), extra_aces)
}

fn rig_in(dir: PathBuf, extra_aces: &[&str]) -> Rig {
    let mut ops = Operators::load(dir.join(auth::OPERATORS_FILE)).unwrap();
    ops.put("alex", Role::Host, HOST_PW).unwrap();
    ops.put("kim", Role::Moderator, MOD_PW).unwrap();
    let view: SharedView = Arc::default();
    view.lock().unwrap().acl = acl(extra_aces);
    let controls: Controls = Arc::default();
    let jobs: Arc<Mutex<Vec<Job>>> = Arc::default();
    let j = jobs.clone();
    let exec: Exec = Box::new(move |job| {
        let shown = crate::dashboard::audit::redact_console(&job.line);
        j.lock().unwrap().push(job);
        Ok(Ran { shown, result: Ok(vec!["Done.".into()]) })
    });
    let clock = Arc::new(AtomicU64::new(1_000_000));
    let c = clock.clone();
    let (d, pin) = Dashboard::new(&dir, view.clone(), controls.clone(), exec, Box::new(|_| {})).unwrap();
    assert_eq!(pin, None, "a host exists, so no setup PIN");
    let d = d.with_clock(move || c.load(Ordering::Relaxed));
    Rig { d, dir, view, controls, jobs, clock }
}

fn local() -> SocketAddr {
    "127.0.0.1:50000".parse().unwrap()
}

fn get(path: &str, cookie: Option<&str>) -> Request {
    let mut headers = vec![("host".to_string(), "127.0.0.1:40120".to_string())];
    if let Some(c) = cookie {
        headers.push(("cookie".into(), format!("{COOKIE}={c}")));
    }
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    Request { method: "GET".into(), path: path.into(), query: query.into(), headers, body: String::new() }
}

/// A same-origin POST as the page sends it.
fn post(path: &str, cookie: Option<&str>, csrf: Option<&str>, body: &str) -> Request {
    let mut r = get(path, cookie);
    r.method = "POST".into();
    r.body = body.into();
    r.headers.push(("content-type".into(), "application/x-www-form-urlencoded".into()));
    r.headers.push(("x-sixm-dashboard".into(), "1".into()));
    r.headers.push(("origin".into(), "http://127.0.0.1:40120".into()));
    r.headers.push(("sec-fetch-site".into(), "same-origin".into()));
    if let Some(t) = csrf {
        r.headers.push(("x-csrf-token".into(), t.into()));
    }
    r
}

/// Signs in and returns (cookie token, CSRF token).
fn login(d: &mut Dashboard, name: &str, pw: &str) -> (String, String) {
    let a = d.handle(local(), &post("/api/login", None, None, &format!("name={name}&password={}", pw.replace(' ', "+")))).unwrap();
    assert_eq!(a.status, 200, "{}", a.text());
    let cookie = a.set_cookie.unwrap();
    assert!(cookie.contains("HttpOnly") && cookie.contains("SameSite=Strict"), "{cookie}");
    let token = cookie.split(';').next().unwrap().strip_prefix(&format!("{COOKIE}=")).unwrap().to_string();
    let text = a.body.clone();
    let text = String::from_utf8(text).unwrap();
    let csrf = text.split("\"csrf\":\"").nth(1).unwrap().split('"').next().unwrap().to_string();
    (token, csrf)
}

fn audit_lines(d: &Dashboard) -> Vec<String> {
    d.audit().recent().map(|r| r.line()).collect()
}

#[test]
fn moderator_actions_outside_the_role_are_denied_and_audited() {
    let mut r = rig("ceiling", &[]);
    let (t, c) = login(&mut r.d, "kim", MOD_PW);
    // Moderator work goes through.
    let a = r.d.handle(local(), &post("/api/kick", Some(&t), Some(&c), "id=3&reason=spawn+killing")).unwrap();
    assert_eq!(a.status, 200, "{}", a.text());
    assert_eq!(r.jobs.lock().unwrap()[0], Job { operator: "kim".into(), role: Role::Moderator, object: "command.clientkick".into(), line: "clientkick 3 spawn killing".into() });
    assert_eq!(r.d.handle(local(), &get("/api/players", Some(&t))).unwrap().status, 200);
    // Host work is refused, even though a server.cfg could try to grant it.
    for (path, body) in [("/api/resource", "action=stop&name=chat"), ("/api/console", "line=quit"), ("/api/operators/put", "name=x&role=host&password=0123456789ab")] {
        let a = r.d.handle(local(), &post(path, Some(&t), Some(&c), body)).unwrap();
        assert_eq!(a.status, 403, "{path}: {}", a.text());
        assert!(a.text().contains("a moderator can't do this"), "{}", a.text());
    }
    for path in ["/api/console", "/api/audit", "/api/operators", "/api/resources"] {
        assert_eq!(r.d.handle(local(), &get(path, Some(&t))).unwrap().status, 403, "{path}");
    }
    assert_eq!(r.jobs.lock().unwrap().len(), 1, "nothing refused reached the main loop");
    assert!(r.d.audit().recent().any(|x| x.operator == "kim" && x.action == "resource" && x.outcome == Outcome::Denied));
    // A granted-everything ACL still can't lift the ceiling.
    let wide = acl(&["add_ace group.dashboard_moderator command allow", "add_ace group.dashboard_moderator dashboard allow"]);
    assert!(authorize(&wide, "kim", Role::Moderator, "command.stop").is_err());
    assert!(authorize(&wide, "kim", Role::Moderator, "dashboard.console").is_err());
    assert!(authorize(&wide, "alex", Role::Host, "command.stop").is_ok());
}

#[test]
fn a_host_sees_and_runs_updates_and_a_moderator_does_not() {
    let mut r = rig("updates", &[]);
    r.view.lock().unwrap().updates = crate::update::agent::Status { running: "0.0.91".into(), on: true, available: Some("0.0.92-sixm.1".into()), ..Default::default() };
    let (t, c) = login(&mut r.d, "alex", HOST_PW);
    let a = r.d.handle(local(), &get("/api/updates", Some(&t))).unwrap();
    assert!(a.status == 200 && a.text().contains("\"available\":\"0.0.92-sixm.1\"") && a.text().contains("\"pending\":null"), "{}", a.text());
    for (body, line) in [("action=check", "update_server check"), ("action=now&delay=5", "update_server now 5"), ("action=rollback", "update_server rollback")] {
        assert_eq!(r.d.handle(local(), &post("/api/update", Some(&t), Some(&c), body)).unwrap().status, 200, "{body}");
        let jobs = r.jobs.lock().unwrap();
        let j = jobs.last().unwrap();
        assert_eq!((j.object.as_str(), j.line.as_str()), ("command.update_server", line));
    }
    for body in ["action=quit", "action=now&delay=5+x", "action=now&delay=-1", ""] {
        assert_eq!(r.d.handle(local(), &post("/api/update", Some(&t), Some(&c), body)).unwrap().status, 400, "{body}");
    }
    let (t, c) = login(&mut r.d, "kim", MOD_PW);
    assert_eq!(r.d.handle(local(), &get("/api/updates", Some(&t))).unwrap().status, 403);
    assert_eq!(r.d.handle(local(), &post("/api/update", Some(&t), Some(&c), "action=now")).unwrap().status, 403);
    assert_eq!(r.jobs.lock().unwrap().len(), 3);
}

#[test]
fn ace_deny_refuses_a_moderator_ban() {
    let mut r = rig("acedeny", &["add_ace operator.kim command.ban deny"]);
    let (t, c) = login(&mut r.d, "kim", MOD_PW);
    let a = r.d.handle(local(), &post("/api/ban", Some(&t), Some(&c), "target=3&length=7d&reason=x")).unwrap();
    assert_eq!(a.status, 403, "{}", a.text());
    assert!(a.text().contains("needs command.ban"), "{}", a.text());
    assert!(r.jobs.lock().unwrap().is_empty());
    // Other moderators keep it; the host keeps everything.
    assert!(authorize(&acl(&["add_ace operator.kim command.ban deny"]), "sam", Role::Moderator, "command.ban").is_ok());
    let (ht, hc) = login(&mut r.d, "alex", HOST_PW);
    let a = r.d.handle(local(), &post("/api/ban", Some(&ht), Some(&hc), "target=ip%3A25.1.2.3&length=perm&reason=cheating")).unwrap();
    assert_eq!(a.status, 200, "{}", a.text());
    assert_eq!(r.jobs.lock().unwrap()[0].line, "ban ip:25.1.2.3 perm cheating");
    // Without the defaults nobody is allowed anything.
    assert!(authorize(&Acl::default(), "alex", Role::Host, "command.ban").is_err());
}

#[test]
fn the_main_loop_checks_again_with_the_live_acl() {
    let base = dir("runjob");
    let roles = RolesConfig { aces: DEFAULT_ACES.iter().map(|s| s.to_string()).collect(), ..RolesConfig::default() };
    let mut console: Console<NoRuntime> = Console::new(Perms::new(roles), None::<Manager<NoRuntime>>, &base);
    let job = |op: &str, role, object: &str, line: &str| Job { operator: op.into(), role, object: object.into(), line: line.into() };
    // A moderator's ban runs, named after the operator.
    let out = run_job(&mut console, &job("kim", Role::Moderator, "command.ban", "ban ip:25.1.2.3 1d griefing")).unwrap();
    assert!(out[0].starts_with("Banned ip:<hidden>"), "{out:?}");
    assert!(console.access.lock().unwrap().bans().any(|b| b.by == "kim (dashboard)"));
    // The ACL changed after the dashboard last saw it: the main loop refuses.
    console.run(Source::Console, "add_ace operator.kim command.unban deny");
    assert!(run_job(&mut console, &job("kim", Role::Moderator, "command.unban", "unban ip:25.1.2.3")).unwrap_err().contains("needs command.unban"));
    // And a forged moderator job for a host object never runs.
    assert!(run_job(&mut console, &job("kim", Role::Moderator, "command.add_ace", "add_ace operator.kim command allow")).is_err());
    assert!(!console.perms.acl().allowed(&["operator.kim"], "command.stop"));
    // `name value` changes a convar, so it needs what `set` needs.
    console.run(Source::Console, "set mood happy");
    console.run(Source::Console, "add_ace operator.alex command.set deny");
    assert!(run_job(&mut console, &job("alex", Role::Host, "command.mood", "mood sad")).unwrap_err().contains("needs command.set"));
    assert_eq!(console.convars.value("mood"), Some("happy"));
    // The host's console line runs with the console's reach.
    assert_eq!(run_job(&mut console, &job("alex", Role::Host, "command.test_ace", "test_ace group.dashboard_host command.stop")).unwrap(), ["group.dashboard_host is allowed command.stop."]);
}

#[test]
fn revoked_sessions_stop_working() {
    let mut r = rig("revoke", &[]);
    let (kt, kc) = login(&mut r.d, "kim", MOD_PW);
    let (kt2, _) = login(&mut r.d, "kim", MOD_PW);
    let (ht, hc) = login(&mut r.d, "alex", HOST_PW);
    assert_eq!(r.d.handle(local(), &get("/api/players", Some(&kt))).unwrap().status, 200);
    // The host ends every session of kim.
    let a = r.d.handle(local(), &post("/api/sessions/revoke", Some(&ht), Some(&hc), "operator=kim")).unwrap();
    assert_eq!(a.status, 200, "{}", a.text());
    for t in [&kt, &kt2] {
        assert_eq!(r.d.handle(local(), &get("/api/players", Some(t))).unwrap().status, 401);
    }
    assert_eq!(r.d.handle(local(), &post("/api/kick", Some(&kt), Some(&kc), "id=1")).unwrap().status, 401);
    // One session by its id.
    let (kt3, _) = login(&mut r.d, "kim", MOD_PW);
    let list = r.d.handle(local(), &get("/api/operators", Some(&ht))).unwrap().text();
    let id = list.split("\"operator\":\"kim\"").next().unwrap().rsplit("\"id\":\"").next().unwrap().split('"').next().unwrap().to_string();
    assert_eq!(r.d.handle(local(), &post("/api/sessions/revoke", Some(&ht), Some(&hc), &format!("id={id}"))).unwrap().status, 200);
    assert_eq!(r.d.handle(local(), &get("/api/players", Some(&kt3))).unwrap().status, 401);
    // The server console's dashboard_revoke, applied before the next request.
    let (kt4, _) = login(&mut r.d, "kim", MOD_PW);
    r.controls.lock().unwrap().push(Control::Revoke(None));
    assert_eq!(r.d.handle(local(), &get("/api/players", Some(&kt4))).unwrap().status, 401);
    assert_eq!(r.d.handle(local(), &get("/api/players", Some(&ht))).unwrap().status, 401, "everyone's");
    // Logging out ends that session only, and the cookie is cleared.
    let (a1, c1) = login(&mut r.d, "alex", HOST_PW);
    let (a2, _) = login(&mut r.d, "alex", HOST_PW);
    let out = r.d.handle(local(), &post("/api/logout", Some(&a1), Some(&c1), "")).unwrap();
    assert!(out.set_cookie.unwrap().contains("Max-Age=0"));
    assert_eq!(r.d.handle(local(), &get("/api/players", Some(&a1))).unwrap().status, 401);
    assert_eq!(r.d.handle(local(), &get("/api/players", Some(&a2))).unwrap().status, 200);
    // Removing an operator, or editing its line in the file, ends its sessions.
    let (kt5, _) = login(&mut r.d, "kim", MOD_PW);
    let ht2 = a2;
    let text = std::fs::read_to_string(r.dir.join(auth::OPERATORS_FILE)).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    std::fs::write(r.dir.join(auth::OPERATORS_FILE), text.lines().filter(|l| !l.starts_with("kim\t")).collect::<Vec<_>>().join("\n") + "\n# edited by hand\n").unwrap();
    assert_eq!(r.d.handle(local(), &get("/api/players", Some(&kt5))).unwrap().status, 401);
    assert_eq!(r.d.handle(local(), &get("/api/players", Some(&ht2))).unwrap().status, 200);
    // Idle sessions end.
    r.clock.fetch_add(auth::IDLE_SECS, Ordering::Relaxed);
    assert_eq!(r.d.handle(local(), &get("/api/players", Some(&ht2))).unwrap().status, 401);
    assert!(audit_lines(&r.d).iter().any(|l| l.contains("\tsessions.revoke\tok\tkim (2 ended)")), "{:#?}", audit_lines(&r.d));
}

#[test]
fn csrf_and_cross_site_requests_are_refused() {
    let mut r = rig("csrf", &[]);
    let (t, c) = login(&mut r.d, "alex", HOST_PW);
    let body = "action=stop&name=chat";
    // No token, a wrong token, another session's token.
    let (_, other) = login(&mut r.d, "kim", MOD_PW);
    for csrf in [None, Some("0".repeat(64)), Some(other)] {
        let a = r.d.handle(local(), &post("/api/resource", Some(&t), csrf.as_deref(), body)).unwrap();
        assert_eq!(a.status, 403, "{csrf:?}: {}", a.text());
        assert!(a.text().contains("CSRF"), "{}", a.text());
    }
    // A cross-site page: a foreign Origin, cross-site fetch metadata, or a plain form without the header.
    let mut evil = post("/api/resource", Some(&t), Some(&c), body);
    evil.headers.retain(|(k, _)| k != "origin");
    evil.headers.push(("origin".into(), "http://evil.example".into()));
    assert_eq!(r.d.handle(local(), &evil).unwrap().status, 403);
    let mut cross = post("/api/resource", Some(&t), Some(&c), body);
    cross.headers.retain(|(k, _)| k != "sec-fetch-site");
    cross.headers.push(("sec-fetch-site".into(), "cross-site".into()));
    assert_eq!(r.d.handle(local(), &cross).unwrap().status, 403);
    let mut form = post("/api/resource", Some(&t), Some(&c), body);
    form.headers.retain(|(k, _)| k != "x-sixm-dashboard");
    assert_eq!(r.d.handle(local(), &form).unwrap().status, 403);
    // Login needs the header too (no login CSRF).
    let mut login_form = post("/api/login", None, None, &format!("name=alex&password={}", HOST_PW.replace(' ', "+")));
    login_form.headers.retain(|(k, _)| k != "x-sixm-dashboard");
    assert_eq!(r.d.handle(local(), &login_form).unwrap().status, 403);
    assert!(r.jobs.lock().unwrap().is_empty());
    // A GET never changes anything.
    assert_eq!(r.d.handle(local(), &get("/api/resource?action=stop&name=chat", Some(&t))).unwrap().status, 404);
    // The right token works.
    assert_eq!(r.d.handle(local(), &post("/api/resource", Some(&t), Some(&c), body)).unwrap().status, 200);
    assert_eq!(r.jobs.lock().unwrap().len(), 1);
    assert!(audit_lines(&r.d).iter().filter(|l| l.contains("\tdenied\t")).count() >= 6);
}

#[test]
fn non_local_requests_are_refused() {
    let mut r = rig("local", &[]);
    let (t, _) = login(&mut r.d, "alex", HOST_PW);
    for peer in ["25.1.2.3:4000", "192.168.1.20:4000", "[2001:db8::1]:4000"] {
        assert_eq!(r.d.handle(peer.parse().unwrap(), &get("/api/players", Some(&t))), None, "{peer}");
        assert_eq!(r.d.handle(peer.parse().unwrap(), &get("/", None)), None, "{peer}");
    }
    for host in ["evil.example", "evil.example:40120", "127.0.0.1.evil.example", "25.1.2.3"] {
        let mut req = get("/api/players", Some(&t));
        req.headers[0].1 = host.into();
        assert_eq!(r.d.handle(local(), &req).unwrap().status, 403, "{host}");
    }
    let mut no_host = get("/", None);
    no_host.headers.clear();
    assert_eq!(r.d.handle(local(), &no_host).unwrap().status, 403);
    let v6: SocketAddr = "[::1]:5".parse().unwrap();
    assert_eq!(r.d.handle(v6, &get("/", None)).unwrap().status, 200);
}

#[test]
fn audit_records_are_redacted_and_complete() {
    let mut r = rig("audit", &[]);
    // A wrong password, then a right one.
    let bad = r.d.handle(local(), &post("/api/login", None, None, "name=kim&password=not+the+password")).unwrap();
    assert_eq!(bad.status, 401);
    let (t, c) = login(&mut r.d, "alex", HOST_PW);
    r.d.handle(local(), &post("/api/ban", Some(&t), Some(&c), "target=ip%3A25.1.2.3&length=7d&reason=from+25.1.2.4")).unwrap();
    r.d.handle(local(), &post("/api/console", Some(&t), Some(&c), "line=sets+sv_licenseKey+hunter2secret")).unwrap();
    r.d.handle(local(), &post("/api/operators/put", Some(&t), Some(&c), "name=sam&role=moderator&password=sams+password+1")).unwrap();
    let lines = audit_lines(&r.d);
    let all = lines.join("\n");
    assert!(lines[0].ends_with("\tkim\tlogin\tdenied\twrong name or password"), "{all}");
    assert!(lines[1].ends_with("\talex\tlogin\tok\thost"), "{all}");
    assert!(lines[2].ends_with("\talex\tban\tok\tban ip:<ip> 7d from <ip>"), "{all}");
    assert!(lines[3].ends_with("\talex\tconsole\tok\tsets sv_licenseKey <value hidden>"), "{all}");
    assert!(lines[4].ends_with("\talex\toperator.put\tok\tsam as moderator"), "{all}");
    for secret in ["25.1.2.3", "25.1.2.4", "hunter2", "not the password", "sams password", HOST_PW, &c, &t] {
        assert!(!all.contains(secret), "{secret} leaked: {all}");
    }
    // The same lines are in the file, and the audit page shows them newest first to the host only.
    let file = std::fs::read_to_string(r.dir.join(audit::AUDIT_FILE)).unwrap();
    assert_eq!(file.lines().collect::<Vec<_>>(), lines);
    let page = r.d.handle(local(), &get("/api/audit", Some(&t))).unwrap().text();
    assert!(page.find("operator.put").unwrap() < page.find("\"login\"").unwrap(), "{page}");
    // A locked name is refused and audited without trying the password.
    for _ in 0..auth::MAX_FAILURES {
        r.d.handle(local(), &post("/api/login", None, None, "name=sam&password=wrong+wrong+wrong"));
    }
    let locked = r.d.handle(local(), &post("/api/login", None, None, "name=sam&password=sams+password+1")).unwrap();
    assert_eq!(locked.status, 429, "{}", locked.text());
    r.clock.fetch_add(auth::LOCK_SECS, Ordering::Relaxed);
    login(&mut r.d, "sam", "sams password 1");
}

#[test]
fn first_host_is_made_with_the_setup_pin() {
    let dir = dir("setup");
    let view: SharedView = Arc::default();
    view.lock().unwrap().acl = acl(&[]);
    let (mut d, pin) = Dashboard::new(&dir, view, Arc::default(), Box::new(|_| Ok(Ran { shown: String::new(), result: Ok(vec![]) })), Box::new(|_| {})).unwrap();
    let pin = pin.expect("no host yet: a PIN");
    assert!(d.handle(local(), &get("/api/state", None)).unwrap().text().contains("\"setup\":true"));
    let wrong = d.handle(local(), &post("/api/setup", None, None, "pin=00000000&name=alex&password=0123456789")).unwrap();
    // (One in 10^8 the random PIN is all zeros.)
    if pin.code != "00000000" {
        assert_eq!(wrong.status, 403);
    }
    let ok = d.handle(local(), &post("/api/setup", None, None, &format!("pin={}&name=Alex&password=0123456789", pin.code))).unwrap();
    assert_eq!(ok.status, 200, "{}", ok.text());
    assert!(ok.text().contains("\"role\":\"host\""));
    assert!(d.handle(local(), &get("/api/state", None)).unwrap().text().contains("\"setup\":false"));
    // The PIN is single use.
    let again = d.handle(local(), &post("/api/setup", None, None, &format!("pin={}&name=mallory&password=0123456789", pin.code))).unwrap();
    assert_eq!(again.status, 403);
    let file = std::fs::read_to_string(dir.join(auth::OPERATORS_FILE)).unwrap();
    assert!(file.contains("alex\thost\t$argon2id$") && !file.contains("0123456789\n") && !file.contains("mallory"), "{file}");
}

#[test]
fn pages_and_live_console_are_served() {
    let mut r = rig("pages", &[]);
    let index = r.d.handle(local(), &get("/", None)).unwrap();
    assert_eq!(index.status, 200);
    assert!(index.text().contains("<script src=\"/app.js\""));
    assert!(!index.text().contains("http://") && !index.text().contains("https://"), "no CDN or other origin");
    assert!(!APP_JS.contains("innerHTML") && !APP_JS.contains("eval("), "server text is never parsed as HTML or code");
    let (t, c) = login(&mut r.d, "alex", HOST_PW);
    {
        let mut v = r.view.lock().unwrap();
        v.push_console("[    1.000] hello \"world\"".into());
        v.push_console("[    2.000] second".into());
        v.players.push(PlayerRow { id: 1, name: "Ann <b>".into(), sixm: "sixm:ab".into(), host: "larp, game 1.0.2.1".into() });
    }
    let all = r.d.handle(local(), &get("/api/console", Some(&t))).unwrap().text();
    assert_eq!(all, "{\"seq\":2,\"lines\":[[1,\"[    1.000] hello \\\"world\\\"\"],[2,\"[    2.000] second\"]]}");
    let after = r.d.handle(local(), &get("/api/console?after=1", Some(&t))).unwrap().text();
    assert_eq!(after, "{\"seq\":2,\"lines\":[[2,\"[    2.000] second\"]]}");
    assert_eq!(r.d.handle(local(), &get("/api/players", Some(&t))).unwrap().text(), "{\"players\":[{\"id\":1,\"name\":\"Ann <b>\",\"sixm\":\"sixm:ab\",\"host\":\"larp, game 1.0.2.1\"}]}");
    for _ in 0..CONSOLE_KEEP + 5 {
        r.view.lock().unwrap().push_console("x".into());
    }
    assert_eq!(r.view.lock().unwrap().console.len(), CONSOLE_KEEP);
    // A console line runs as the host; a multi-line one is refused.
    let a = r.d.handle(local(), &post("/api/console", Some(&t), Some(&c), "line=ensure+chat")).unwrap();
    assert_eq!(a.text(), "{\"ok\":true,\"output\":[\"Done.\"]}");
    assert_eq!(r.jobs.lock().unwrap()[0].object, "command.ensure");
    assert_eq!(r.d.handle(local(), &post("/api/console", Some(&t), Some(&c), "line=status%0Aquit")).unwrap().status, 400);
    assert_eq!(r.d.handle(local(), &post("/api/resource", Some(&t), Some(&c), "action=stop&name=chat%3Bquit")).unwrap().status, 400);
    assert_eq!(r.d.handle(local(), &post("/api/kick", Some(&t), Some(&c), "id=1+quit")).unwrap().status, 400);
    let a = r.d.handle(local(), &post("/api/kick", Some(&t), Some(&c), "id=1&reason=a+%22quoted%22+reason")).unwrap();
    assert_eq!(a.status, 200);
    assert_eq!(r.jobs.lock().unwrap()[1].line, "clientkick 1 a 'quoted' reason");

    let preview = "line=sixm_translation_preview+es+help";
    let object = "command.sixm_translation_preview";
    r.view.lock().unwrap().acl.command("add_ace operator.kim command.sixm_translation_preview allow").unwrap();
    let (mt, mc) = login(&mut r.d, "kim", MOD_PW);
    assert_eq!(r.d.handle(local(), &post("/api/console", Some(&mt), Some(&mc), preview)).unwrap().status, 403);
    assert_eq!(r.jobs.lock().unwrap().len(), 2);
    assert_eq!(r.d.handle(local(), &post("/api/console", Some(&t), Some(&c), preview)).unwrap().status, 200);
    assert_eq!(r.jobs.lock().unwrap()[2].object, object);
    assert_eq!(r.jobs.lock().unwrap()[2].line, "sixm_translation_preview es help");
    r.view.lock().unwrap().acl.command("add_ace operator.alex command.sixm_translation_preview deny").unwrap();
    assert_eq!(r.d.handle(local(), &post("/api/console", Some(&t), Some(&c), preview)).unwrap().status, 403);
    assert_eq!(r.jobs.lock().unwrap().len(), 3);
}

#[test]
fn serves_over_tcp_on_loopback_only() {
    use std::io::{Read, Write};
    let r = rig("tcp", &[]);
    let addr = serve(0, r.d).unwrap();
    assert!(addr.ip().is_loopback());
    let fetch = |req: String| {
        let mut s = std::net::TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    };
    let host = format!("Host: 127.0.0.1:{}", addr.port());
    let page = fetch(format!("GET / HTTP/1.1\r\n{host}\r\n\r\n"));
    assert!(page.starts_with("HTTP/1.1 200 OK\r\n") && page.contains("Content-Security-Policy:"), "{page}");
    let body = format!("name=alex&password={}", HOST_PW.replace(' ', "+"));
    let login = fetch(format!(
        "POST /api/login HTTP/1.1\r\n{host}\r\nX-SixM-Dashboard: 1\r\nContent-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    ));
    assert!(login.starts_with("HTTP/1.1 200 OK\r\n") && login.contains(&format!("Set-Cookie: {COOKIE}=")), "{login}");
    let big = fetch(format!("POST /api/login HTTP/1.1\r\n{host}\r\nContent-Length: {}\r\n\r\n", http::MAX_BODY + 1));
    assert!(big.starts_with("HTTP/1.1 413"), "{big}");
    // Not reachable on this machine's other addresses.
    if let Ok(ip) = std::net::UdpSocket::bind("0.0.0.0:0").and_then(|s| s.connect("25.1.2.3:9").and(s.local_addr())) {
        if !ip.ip().is_unspecified() && !ip.ip().is_loopback() {
            assert!(std::net::TcpStream::connect_timeout(&SocketAddr::new(ip.ip(), addr.port()), std::time::Duration::from_secs(1)).is_err());
        }
    }
}

#[test]
fn dashboard_resource_runtime_tracks_real_work_and_restart() {
    use sixm_lua::{Limits, LuaRuntime};
    use std::time::Duration;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let root = loop {
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("sixm-dashboard-runtime-{}-{id}", std::process::id()));
        match std::fs::create_dir(&p) {
            Ok(()) => break p,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("create dashboard runtime fixture: {e}"),
        }
    };
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    let _cleanup = Cleanup(root.clone());
    let scripts = root.join("resources");
    let write = |name: &str, file: &str, contents: &str| {
        let dir = scripts.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(file), contents).unwrap();
    };
    write("mixed", "fxmanifest.lua", "fx_version 'cerulean'\ngame 'gta6'\nserver_scripts {'run.lua','run.js'}");
    write("mixed", "run.lua", r#"
        RegisterCommand('runtime_lua_work', function() SetTimeout(60000, function() end) end, true)
        RegisterCommand('runtime_lua_budget', function() while true do end end, true)
        RegisterCommand('runtime_lua_error', function() error('fixture ordinary error') end, true)
    "#);
    write("mixed", "run.js", r#"
        RegisterCommand('runtime_js_work', () => setTimeout(() => {}, 60000), true);
        RegisterCommand('runtime_js_budget', () => { while (true) {} }, true);
    "#);
    write("control", "fxmanifest.lua", "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'run.lua'");
    write("control", "run.lua", "local value = 'control'");
    let mut r = rig_in(root.clone(), &["add_ace operator.kim dashboard.resources allow"]);
    let (host, csrf) = login(&mut r.d, "alex", HOST_PW);
    let (moderator, _) = login(&mut r.d, "kim", MOD_PW);
    let roles = RolesConfig { aces: DEFAULT_ACES.iter().map(|s| s.to_string()).collect(), ..RolesConfig::default() };
    let limits = Limits { call: Duration::from_millis(25), start: Duration::from_millis(100), ..Limits::default() };
    let manager = Manager::new(&scripts, LuaRuntime::new(&scripts, limits));
    assert!(manager.discovery().errors().next().is_none());
    let mut console = Console::new(Perms::new(roles), Some(manager), &root);
    let snapshot = |r: &mut Rig, console: &Console<LuaRuntime>| {
        r.view.lock().unwrap().resources = resource_rows(console.resources.as_ref().unwrap());
        let result = r.d.handle(local(), &get("/api/resources", Some(&host))).unwrap();
        assert_eq!(result.status, 200);
        result.text()
    };
    let route = |r: &mut Rig, console: &mut Console<LuaRuntime>, path: &str, form: &str| {
        assert_eq!(r.d.handle(local(), &post(path, Some(&host), Some(&csrf), form)).unwrap().status, 200);
        let job = r.jobs.lock().unwrap().pop().unwrap();
        let result = run_job(console, &job).unwrap();
        assert!(!result.iter().any(|s| s.starts_with("Error:")), "{result:?}");
    };
    let stopped = "\"name\":\"mixed\",\"running\":false,\"blocked\":null,\"runtime\":null";
    assert!(snapshot(&mut r, &console).contains(stopped));
    assert_eq!(r.d.handle(local(), &get("/api/resources", Some(&moderator))).unwrap().status, 403);
    route(&mut r, &mut console, "/api/resource", "action=start&name=control");
    route(&mut r, &mut console, "/api/resource", "action=start&name=mixed");
    for command in ["runtime_lua_work", "runtime_js_work", "runtime_lua_error", "runtime_lua_budget", "runtime_js_budget"] {
        route(&mut r, &mut console, "/api/console", &format!("line={command}"));
    }
    let visible = snapshot(&mut r, &console);
    let counter = {
        let view = r.view.lock().unwrap();
        let mixed = view.resources.iter().find(|row| row.name == "mixed").unwrap().runtime.unwrap();
        let control = view.resources.iter().find(|row| row.name == "control").unwrap().runtime.unwrap();
        assert_eq!(mixed.pending, 2);
        assert_eq!(mixed.budget_overruns, 2);
        assert!(mixed.memory_bytes > 0);
        assert_eq!(control.pending, 0);
        assert_eq!(control.budget_overruns, 0);
        mixed
    };
    assert!(visible.contains(&format!("\"runtime\":{{\"memory_bytes\":{},\"pending\":2,\"budget_overruns\":2,\"tick_us\":", counter.memory_bytes)));
    // The commands ran before the first tick, so only the limits have values yet.
    assert!(visible.contains("\"tick_us\":0,\"tick_max_us\":0,\"tick_limit_us\":10000,\"memory_limit_bytes\":67108864,\"action\":\"stop\",\"over\":false}"), "{visible}");
    let logs = console.resources.as_mut().unwrap().runtime_mut().take_log();
    assert!(logs.iter().any(|r| r.resource == "mixed" && r.error && r.text.contains("fixture ordinary error")));
    assert!(!visible.contains("fixture ordinary error"));
    route(&mut r, &mut console, "/api/resource", "action=restart&name=mixed");
    assert!(snapshot(&mut r, &console).contains("\"pending\":0,\"budget_overruns\":0"));
    {
        let view = r.view.lock().unwrap();
        let restarted = view.resources.iter().find(|row| row.name == "mixed").unwrap().runtime.unwrap();
        assert_eq!((restarted.pending, restarted.budget_overruns), (0, 0));
    }
    route(&mut r, &mut console, "/api/resource", "action=stop&name=mixed");
    assert!(snapshot(&mut r, &console).contains(stopped));
    r.view.lock().unwrap().acl.command("add_ace operator.alex dashboard.resources deny").unwrap();
    assert_eq!(r.d.handle(local(), &get("/api/resources", Some(&host))).unwrap().status, 403);
}

/// SixM v0.8: moderators see the anticheat's evidence (newest first, `ip:` identifiers hidden, addresses
/// redacted), and judgements the main loop writes share the audit log.
#[test]
fn moderators_see_cheat_evidence_and_the_audit_is_shared() {
    use crate::anticheat::{Action, Check, Detection};
    let mut r = rig("cheats", &[]);
    let shared: audit::SharedAudit = Arc::new(Mutex::new(Audit::new(None)));
    r.d = r.d.with_shared_audit(shared.clone());
    let (t, _) = login(&mut r.d, "kim", MOD_PW);
    {
        let mut v = r.view.lock().unwrap();
        v.anticheat = "speed=log teleport=kick".into();
        let d = |id: u8, identifier: &str, check, detail: &str, action| Detection {
            at: 10, id, name: format!("p{id}"), identifier: identifier.into(), check, detail: detail.into(), strikes: 1, action, exempt: false,
        };
        v.detections.push(d(1, "sixm:ab", Check::Speed, "70 m/s on foot", Action::Log));
        v.detections.push(d(2, "ip:25.1.2.3", Check::Teleport, "from 25.1.2.3:4000 moved 2000 m", Action::Kick));
    }
    let a = r.d.handle(local(), &get("/api/anticheat", Some(&t))).unwrap();
    assert_eq!(a.status, 200, "{}", a.text());
    let text = a.text();
    assert!(text.starts_with("{\"settings\":\"speed=log teleport=kick\",\"detections\":[{\"at\":10,\"id\":2,"), "{text}");
    assert!(text.contains("\"identifier\":\"ip:<hidden>\"") && !text.contains("25.1.2.3"), "{text}");
    assert!(text.contains("\"check\":\"speed\"") && text.contains("\"action\":\"kick\""), "{text}");
    // The main loop's line and the dashboard's own land in the same log.
    shared.lock().unwrap().record(11, "anticheat", "anticheat kick", Outcome::Ok, "teleport #2");
    let _ = r.d.handle(local(), &get("/api/audit", Some(&t)));
    let lines = audit_lines(&r.d);
    assert!(lines.iter().any(|l| l.contains("anticheat\tanticheat kick")), "{lines:?}");
    assert!(lines.iter().any(|l| l.contains("kim")), "{lines:?}");
}

/// SixM v0.6: moderators ask for screenshots and look at them; players' crash reports are for hosts. Opening a
/// picture or report is audited; names outside the folders are refused.
#[test]
fn screenshots_for_moderators_crash_reports_for_hosts() {
    let mut r = rig("captures", &[]);
    let shots = r.dir.join(crate::captures::SCREENSHOT_DIR);
    let crashes = r.dir.join(crate::captures::CLIENT_CRASH_DIR);
    std::fs::create_dir_all(&shots).unwrap();
    std::fs::create_dir_all(&crashes).unwrap();
    std::fs::write(shots.join("1700000000-3.jpg"), [0xFF, 0xD8, 0xFF, 0xD9]).unwrap();
    std::fs::write(shots.join("1700000000-3.txt"), "player: Ann\nid: 3\nidentifier: sixm:abc\nby: kim (dashboard)\nreason: wallhack\nat: 1700000000\n").unwrap();
    std::fs::write(crashes.join("1700000001-3.txt"), "SixM client crash report").unwrap();
    std::fs::write(r.dir.join("secret.jpg"), "no").unwrap();

    let (kim, csrf) = login(&mut r.d, "kim", MOD_PW);
    let a = r.d.handle(local(), &post("/api/screenshot", Some(&kim), Some(&csrf), "id=3&reason=wall+hack")).unwrap();
    assert_eq!(a.status, 200, "{}", a.text());
    assert_eq!(r.jobs.lock().unwrap().last().unwrap().line, "screenshot 3 wall hack");
    assert_eq!(r.d.handle(local(), &post("/api/screenshot", Some(&kim), Some(&csrf), "id=x")).unwrap().status, 400);

    let list = r.d.handle(local(), &get("/api/screenshots", Some(&kim))).unwrap();
    assert_eq!(list.status, 200);
    let text = list.text();
    assert!(text.contains("\"file\":\"1700000000-3.jpg\"") && text.contains("\"reason\":\"wallhack\"") && text.contains("\"player\":\"Ann\""), "{text}");
    let pic = r.d.handle(local(), &get("/api/screenshot?file=1700000000-3.jpg", Some(&kim))).unwrap();
    assert_eq!((pic.status, pic.content_type, pic.body.len()), (200, "image/jpeg", 4));
    for bad in ["../secret.jpg", "secret.jpg", "1700000000-3.txt", "%2e%2e%2fsecret.jpg"] {
        assert_eq!(r.d.handle(local(), &get(&format!("/api/screenshot?file={bad}"), Some(&kim))).unwrap().status, 404, "{bad}");
    }
    assert!(audit_lines(&r.d).iter().any(|l| l.contains("\tkim\tview screenshot\tok\t1700000000-3.jpg")), "{:?}", audit_lines(&r.d));

    // A moderator can't read crash reports, a host can.
    assert_eq!(r.d.handle(local(), &get("/api/crashes", Some(&kim))).unwrap().status, 403);
    assert_eq!(r.d.handle(local(), &get("/api/crash?file=1700000001-3.txt", Some(&kim))).unwrap().status, 403);
    let (host, _) = login(&mut r.d, "alex", HOST_PW);
    assert!(r.d.handle(local(), &get("/api/crashes", Some(&host))).unwrap().text().contains("1700000001-3.txt"));
    let rep = r.d.handle(local(), &get("/api/crash?file=1700000001-3.txt", Some(&host))).unwrap();
    assert_eq!((rep.status, rep.text().as_str()), (200, "SixM client crash report"));

    // server.cfg can still take screenshots away from moderators.
    let mut r = rig("captures-deny", &["add_ace group.dashboard_moderator command.screenshot deny"]);
    let (kim, csrf) = login(&mut r.d, "kim", MOD_PW);
    assert_eq!(r.d.handle(local(), &post("/api/screenshot", Some(&kim), Some(&csrf), "id=3")).unwrap().status, 403);
    assert!(r.jobs.lock().unwrap().is_empty());
}

// ---------- Setup, Settings and Backups ----------

/// A rig that manages a small server in its own folder.
fn managed(tag: &str) -> Rig {
    let mut r = rig(tag, &[]);
    std::fs::write(r.dir.join("sixm-server.toml"), "# mine\nname = \"Old\"\npassword = \"hunter2\"\nserver_cfg = \"server.cfg\"\n").unwrap();
    std::fs::write(r.dir.join("server.cfg"), "# mine\nset rcon_password \"hunter2\"\n").unwrap();
    let sources = crate::backup::Sources { config: r.dir.join("sixm-server.toml"), dir: r.dir.clone() };
    let files = crate::settings::Files::new(&r.dir, &sources.config, Vec::new(), true);
    let backups = crate::backup::Service::new(sources, Default::default(), r.d.audit.clone(), Box::new(|_| {}));
    r.d = r.d.with_manage(manage::Manage { files, backups });
    r
}

/// The value of `"key":"..."` in an answer, unescaped enough for the tests.
fn field(text: &str, key: &str) -> String {
    text.split(&format!("\"{key}\":\"")).nth(1).unwrap_or_else(|| panic!("no {key} in {text}")).split('"').next().unwrap().into()
}

fn enc(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

const MANAGE_POSTS: &[&str] = &[
    "/api/settings/check",
    "/api/settings/save",
    "/api/settings/undo",
    "/api/wizard/check",
    "/api/wizard/apply",
    "/api/backups/make",
    "/api/backups/check",
    "/api/backups/restore",
    "/api/backups/cancel",
    "/api/backups/delete",
    "/api/restart",
];

#[test]
fn a_moderator_is_refused_setup_settings_and_backups() {
    let mut r = managed("managemod");
    let (t, c) = login(&mut r.d, "kim", MOD_PW);
    let files = || std::fs::read_dir(&r.dir).unwrap().count();
    let before = files();
    for path in ["/api/settings?file=config", "/api/settings?file=startup", "/api/wizard", "/api/backups"] {
        let a = r.d.handle(local(), &get(path, Some(&t))).unwrap();
        assert_eq!(a.status, 403, "{path}: {}", a.text());
        assert_eq!(r.d.handle(local(), &get(path, None)).unwrap().status, 401, "{path}");
    }
    let body = "file=config&base=x&text=x&delay=0&confirm=1&parts=key";
    for path in MANAGE_POSTS {
        let a = r.d.handle(local(), &post(path, Some(&t), Some(&c), body)).unwrap();
        assert_eq!(a.status, 403, "{path}: {}", a.text());
        assert_eq!(r.d.handle(local(), &post(path, None, None, body)).unwrap().status, 401, "{path}");
    }
    assert_eq!(audit_lines(&r.d).iter().filter(|l| l.contains("\tkim\t") && l.contains("\tdenied\t")).count(), 4 + MANAGE_POSTS.len(), "{:#?}", audit_lines(&r.d));
    assert_eq!(files(), before);
    assert!(r.jobs.lock().unwrap().is_empty());
    // Not even with everything granted, and a host only with the token of its own session.
    let wide = acl(&["add_ace group.dashboard_moderator dashboard allow", "add_ace group.dashboard_moderator command allow"]);
    for o in [manage::SETTINGS, manage::BACKUPS, "command.restart_server"] {
        assert!(authorize(&wide, "kim", Role::Moderator, o).is_err());
        assert!(authorize(&wide, "alex", Role::Host, o).is_ok());
    }
    let (ht, _) = login(&mut r.d, "alex", HOST_PW);
    for path in MANAGE_POSTS {
        for csrf in [None, Some(c.as_str())] {
            assert_eq!(r.d.handle(local(), &post(path, Some(&ht), csrf, body)).unwrap().status, 403, "{path}");
        }
    }
    // A host the operator took a page from.
    r.view.lock().unwrap().acl = acl(&["add_ace operator.alex dashboard.backups deny"]);
    assert_eq!(r.d.handle(local(), &get("/api/backups", Some(&ht))).unwrap().status, 403);
    assert_eq!(r.d.handle(local(), &get("/api/wizard", Some(&ht))).unwrap().status, 200);
    std::fs::remove_dir_all(&r.dir).unwrap();
}

#[test]
fn a_host_edits_the_config_and_passwords_stay_on_the_server() {
    let mut r = managed("managehost");
    let (t, c) = login(&mut r.d, "alex", HOST_PW);
    let mut seen = String::new();
    let mut ask = |d: &mut Dashboard, path: &str, body: Option<String>| {
        let q = match &body {
            None => get(path, Some(&t)),
            Some(b) => post(path, Some(&t), Some(&c), b),
        };
        let a = d.handle(local(), &q).unwrap();
        seen.push_str(&a.text());
        (a.status, a.text())
    };
    let config = r.dir.join("sixm-server.toml");
    let original = std::fs::read_to_string(&config).unwrap();
    let (s, page) = ask(&mut r.d, "/api/settings?file=config", None);
    assert!(s == 200 && page.contains("<hidden 1>") && page.contains("\"can_undo\":false") && page.contains("\"restart_needed\":false"), "{page}");
    let base = field(&page, "base");
    let form = |text: &str| Some(format!("file=config&base={base}&text={}", enc(text)));
    let shown = original.replace("\"hunter2\"", "\"<hidden 1>\"");

    // A mistake is named with its line, and neither saved nor hidden from the audit log.
    let (s, a) = ask(&mut r.d, "/api/settings/save", form(&(shown.clone() + "max_players = lots\n")));
    assert!(s == 200 && a.contains("\"saved\":false") && a.contains("[5,\"max_players"), "{a}");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), original);
    // Checking a good one doesn't save it; saving does.
    let good = shown.replace("Old", "New");
    let (_, a) = ask(&mut r.d, "/api/settings/check", form(&good));
    assert!(a.contains("\"saved\":false") && a.contains("[\"+\",\"name = \\\"New\\\"\"]") && a.contains("\"restart\":true"), "{a}");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), original);
    let (_, a) = ask(&mut r.d, "/api/settings/save", form(&good));
    assert!(a.contains("\"saved\":true"), "{a}");
    assert_eq!(std::fs::read_to_string(&config).unwrap(), original.replace("Old", "New"), "with the real password");
    // The form is stale now.
    assert_eq!(ask(&mut r.d, "/api/settings/save", form(&good)).0, 409);
    // Undo shows first and saves when confirmed.
    let (_, page) = ask(&mut r.d, "/api/settings?file=config", None);
    let base = field(&page, "base");
    assert!(page.contains("\"can_undo\":true") && page.contains("\"restart_needed\":true"), "{page}");
    assert!(ask(&mut r.d, "/api/settings/undo", Some(format!("file=config&base={base}"))).1.contains("\"saved\":false"));
    assert!(ask(&mut r.d, "/api/settings/undo", Some(format!("file=config&base={base}&confirm=1"))).1.contains("\"saved\":true"));
    assert_eq!(std::fs::read_to_string(&config).unwrap(), original);

    // The wizard, with a new password.
    let (_, w) = ask(&mut r.d, "/api/wizard", None);
    assert!(w.contains("\"has_password\":true") && w.contains("\"fresh\":false"), "{w}");
    let answers = |players: &str| Some(format!("base={}&name=Vice&password_mode=new&password=hunter2+again&max_players={players}&lobby=local&stock=chat&template=empty", field(&w, "base")));
    assert_eq!(ask(&mut r.d, "/api/wizard/apply", answers("999")).0, 400);
    let (s, a) = ask(&mut r.d, "/api/wizard/apply", answers("8"));
    assert!(s == 200 && a.contains("\"saved\":true") && a.contains("resources/[sixm]/chat"), "{a}");
    assert!(std::fs::read_to_string(&config).unwrap().contains("password = \"hunter2 again\""));
    ask(&mut r.d, "/api/settings?file=startup", None);
    ask(&mut r.d, "/api/backups", None);

    let lines = audit_lines(&r.d);
    let all = lines.join("\n");
    for l in ["\tsettings.save\tfailed\tconfig: refused, it has mistakes", "\tsettings.save\tok\tconfig: name", "\tsettings.undo\tok\tconfig: name", "\tsetup.apply\tok\t"] {
        assert!(all.contains(l), "{l} not in {all}");
    }
    assert!(!seen.contains("hunter2") && !all.contains("hunter2"), "{seen}\n{all}");
    std::fs::remove_dir_all(&r.dir).unwrap();
}

#[test]
fn backups_only_name_files_in_their_folder() {
    let mut r = managed("managefiles");
    let (t, c) = login(&mut r.d, "alex", HOST_PW);
    for file in ["../sixm-server.toml", "/etc/passwd", "none.zip", ""] {
        for verb in ["check", "restore", "delete"] {
            let a = r.d.handle(local(), &post(&format!("/api/backups/{verb}"), Some(&t), Some(&c), &format!("file={}&parts=config", enc(file)))).unwrap();
            assert_eq!(a.status, 404, "{verb} {file}: {}", a.text());
        }
    }
    assert!(r.dir.join("sixm-server.toml").exists());
    assert_eq!(r.d.handle(local(), &post("/api/backups/make", Some(&t), Some(&c), "")).unwrap().status, 200);
    let file = loop {
        let a = r.d.handle(local(), &get("/api/backups", Some(&t))).unwrap().text();
        if a.contains("\"busy\":null") && a.contains("-manual.zip") {
            break field(&a, "file");
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    for parts in ["", "operators", "config,operators"] {
        let a = r.d.handle(local(), &post("/api/backups/restore", Some(&t), Some(&c), &format!("file={file}&parts={parts}"))).unwrap();
        assert_eq!(a.status, 400, "{parts}");
    }
    assert_eq!(r.d.handle(local(), &post("/api/backups/delete", Some(&t), Some(&c), &format!("file={file}"))).unwrap().status, 200);
    assert!(audit_lines(&r.d).iter().any(|l| l.contains("\talex\tbackup.make\tok\t")) && audit_lines(&r.d).iter().any(|l| l.ends_with(&format!("\talex\tbackup.delete\tok\t{file}"))));
    // The restart goes through the console's own command.
    assert_eq!(r.d.handle(local(), &post("/api/restart", Some(&t), Some(&c), "delay=5&reason=New+settings")).unwrap().status, 200);
    assert_eq!(r.jobs.lock().unwrap()[0].line, "restart_server 5 New settings");
    for delay in ["", "-1", "5+x", "99999"] {
        assert_eq!(r.d.handle(local(), &post("/api/restart", Some(&t), Some(&c), &format!("delay={delay}"))).unwrap().status, 400);
    }
    std::fs::remove_dir_all(&r.dir).unwrap();
}

/// SixM v0.6: the History page: who may see and do what, each audited once however often the page asks again.
#[test]
fn moderators_work_with_player_records_and_only_hosts_export_and_delete() {
    use crate::admin::Access;
    use crate::records::Records;
    let id = |n: u8| format!("sixm:{}", format!("{n:02x}").repeat(20));
    let mut records = Records::default();
    records.joined(4, "Ari <b>", &[id(1), "ip:25.1.2.3".into()]);
    records.joined(5, "Bea", &[id(2)]);
    let warning = records.warn(Who::parse(&id(1)).unwrap(), "Mo", "no \"ramming\"").unwrap();
    let mut access = Access::default();
    access.allowlist_on = true;
    access.check_join(&[id(3)], "Cam").unwrap_err();
    let code = access.requests().next().unwrap().code.clone();
    let mut r = rig("records", &[]);
    r.view.lock().unwrap().bans.push(BanRow { identifier: "ip:25.1.2.3".into(), term: "permanent".into(), by: "console".into(), reason: String::new() });
    r.d = r.d.with_records(records.shared(), access.shared());
    let (t, c) = login(&mut r.d, "kim", MOD_PW);
    let ask = |r: &mut Rig, path: &str| r.d.handle(local(), &get(path, Some(&t))).unwrap();
    for _ in 0..3 {
        let a = ask(&mut r, "/api/records?q=ari");
        assert_eq!(a.status, 200, "{}", a.text());
        assert!(a.text().contains("\"total\":1") && a.text().contains("\"warnings\":1") && !a.text().contains("25.1.2.3"), "{}", a.text());
        let _ = ask(&mut r, "/api/records?q=");
        let a = ask(&mut r, &format!("/api/record?id={}", id(1)));
        assert!(a.text().contains("no \\\"ramming\\\"") && a.text().contains("\"name\":\"Ari <b>\""), "{}", a.text());
        let _ = ask(&mut r, &format!("/api/record?id={}", id(1)));
    }
    assert_eq!(ask(&mut r, "/api/record?id=sixm:12").status, 404);
    assert!(ask(&mut r, "/api/requests").text().contains(&code));
    let audits = |r: &Rig, what: &str| audit_lines(&r.d).iter().filter(|l| l.contains(what)).count();
    assert_eq!((audits(&r, "player.find"), audits(&r, "player.show")), (3, 3));
    // An address is for those who may see it.
    assert!(ask(&mut r, "/api/bans").text().contains("ip:<hidden>"));

    // What becomes a console line, and what doesn't.
    let one = id(1);
    let send = |r: &mut Rig, path: &str, body: &str| r.d.handle(local(), &post(path, Some(&t), Some(&c), body)).unwrap().status;
    assert_eq!(send(&mut r, "/api/record/note", &format!("id={one}&text=says+%22hi%22%0Aquit")), 200);
    assert_eq!(send(&mut r, "/api/record/warn", &format!("id={one}&text=calm+down")), 200);
    assert_eq!(send(&mut r, "/api/record/undo", &format!("action={warning}")), 200);
    assert_eq!(send(&mut r, "/api/requests/answer", &format!("code={code}&answer=accept")), 200);
    for (path, body, status) in [
        ("/api/record/warn", format!("id={one}&text=+"), 400),
        ("/api/record/warn", "id=4&text=x".to_string(), 400),
        ("/api/record/undo", "action=W-AAAAAA".into(), 404),
        ("/api/requests/answer", "code=a+b&answer=accept".into(), 400),
        ("/api/requests/answer", format!("code={code}&answer=list"), 400),
        ("/api/record/delete", format!("id={one}"), 403),
    ] {
        assert_eq!(send(&mut r, path, &body), status, "{path} {body}");
    }
    assert_eq!(ask(&mut r, &format!("/api/record/export?id={one}")).status, 403);
    // The console is no way around the pages, and a line that got there anyway shows no address and lifts no ban.
    assert_eq!(send(&mut r, "/api/console", "line=banlist"), 403);
    let mut console = Console::new(Perms::new(RolesConfig::default()), None::<Manager<NoRuntime>>, &r.dir);
    for l in DEFAULT_ACES.iter().chain(&["add_ace group.dashboard_moderator command.unban deny"]) {
        console.run(Source::Console, l);
    }
    console.run(Source::Console, "ban ip:25.1.2.3 perm");
    console.records.lock().unwrap().joined(4, "Ari", &[id(1)]);
    console.run(Source::Console, &format!("ban {} perm", id(1)));
    let ban = console.records.lock().unwrap().get(Who::parse(&id(1)).unwrap()).unwrap().actions[0].id.clone();
    let mut run = |role, line: String| console.run(Source::Dashboard("kim", role), &line).join("\n");
    assert!(!run(Role::Moderator, "banlist".into()).contains("25.1.2.3"));
    assert!(run(Role::Moderator, format!("player undo {ban}")).contains("needs command.unban"));
    assert!(run(Role::Host, "banlist".into()).contains("25.1.2.3"));
    assert!(run(Role::Host, format!("player undo {ban}")).contains("The ban is lifted"));
    let lines: Vec<(String, String)> = r.jobs.lock().unwrap().iter().map(|j| (j.object.clone(), j.line.clone())).collect();
    let want = [
        ("command.player.note", format!("player note {one} \"says 'hi' quit\"")),
        ("command.player.warn", format!("player warn {one} \"calm down\"")),
        ("command.player.undo", format!("player undo {warning}")),
        ("command.allowlist.requests", format!("allowlist accept {code}")),
    ];
    assert_eq!(lines, want.map(|(o, l)| (o.to_string(), l)));

    // A host sees addresses, exports (audited) and deletes.
    let (t, c) = login(&mut r.d, "alex", HOST_PW);
    let get = |r: &mut Rig, path: &str| r.d.handle(local(), &get(path, Some(&t))).unwrap();
    assert!(get(&mut r, "/api/bans").text().contains("25.1.2.3"));
    assert_eq!(get(&mut r, &format!("/api/record/export?id={one}")).status, 200);
    assert_eq!(audits(&r, "player.export"), 2, "one refused, one done");
    assert_eq!(r.d.handle(local(), &post("/api/record/delete", Some(&t), Some(&c), &format!("id={one}"))).unwrap().status, 200);
    assert_eq!(r.jobs.lock().unwrap().last().unwrap().line, format!("player delete {one}"));
}
