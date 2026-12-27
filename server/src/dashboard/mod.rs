//! SixM v0.6: a local-only web admin dashboard in the spirit of txAdmin, off by default
//! (`dashboard_port = 0`). See docs/sixm/dashboard.md.
//!
//! With `dashboard_port = N` the server serves a plain HTML, CSS and JavaScript page on `127.0.0.1:N` only.
//! Like the health endpoint ([`crate::health`]) it closes connections from other addresses unanswered and
//! refuses requests whose `Host` is not a loopback name (DNS rebinding). Operators reach it from another
//! machine only through a tunnel they set up themselves.
//!
//! - **Operators** ([`auth`]) sign in with a name and an Argon2id-hashed password and get a revocable session.
//!   The first host account is made in the browser with a one-time setup PIN the server prints at start.
//! - **Two roles that never mix.** A host runs the server (live console, resources, operators, audit); a
//!   moderator sees players and performance and can kick, ban and unban. [`ceiling`] fixes what a moderator
//!   can reach, whatever the ACL says.
//! - **ACE on every action.** Each request names an ACE object (`dashboard.view`, `command.ban`, ...) that the
//!   operator's principals `operator.<name>` and `group.dashboard_<role>` must be allowed ([`authorize`]).
//!   [`DEFAULT_ACES`] gives each role its usual objects; `server.cfg` can deny more (deny wins). Changes are
//!   checked again on the main loop with the live ACL ([`run_job`]) before they run.
//! - **CSRF.** Every change needs the session's own token in `X-CSRF-Token`, a same-origin request (`Origin`
//!   and `Sec-Fetch-Site` when the browser sends them) and the `X-SixM-Dashboard` header, which a cross-site
//!   form can't send. The session cookie is `HttpOnly; SameSite=Strict`.
//! - **Audit** ([`audit`]): every sign-in, refusal and change, redacted, in `sixm-audit.log`. SixM v0.8: the
//!   anticheat writes its judgements there too (operator `anticheat`), through [`Dashboard::with_shared_audit`].
//! - **Cheats** (SixM v0.8): the anticheat's recent judgements and evidence ([`View::detections`]), for hosts and
//!   moderators (`dashboard.view`).
//!
//! The listener runs on its own thread, so a slow browser never delays a tick. Changes reach the main loop as
//! [`Job`]s through the `exec` function given to [`Dashboard::new`]; what pages show comes from a [`View`] the
//! main loop publishes about once a second.

pub mod audit;
pub mod auth;
pub mod http;
pub mod manage;

use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::path::Path;
use std::sync::{Arc, Mutex};

use sixm_resources::Runtime;

use crate::config::perms::ace::Acl;
use crate::console::{ace_object, shown_identifier, tokenize, Console, Source, SEE_ADDRESSES};
use crate::records::{Kind, Who};
use crate::health::{json_str, loopback_host, Health};
use audit::{Audit, Outcome};
use auth::{Operators, Pin, Role, Session, Sessions, Throttle};
use http::{Request, Response};

/// The session cookie's name.
pub const COOKIE: &str = "sixm_dash";
/// Console lines kept for the live console.
pub const CONSOLE_KEEP: usize = 1000;

/// ACE entries the dashboard adds at start, before `server.cfg` runs (so its `deny` lines still win).
pub const DEFAULT_ACES: &[&str] = &[
    "add_ace group.dashboard_host dashboard allow",
    "add_ace group.dashboard_host command allow",
    "add_ace group.dashboard_moderator dashboard.view allow",
    "add_ace group.dashboard_moderator command.clientkick allow",
    "add_ace group.dashboard_moderator command.ban allow",
    "add_ace group.dashboard_moderator command.unban allow",
    "add_ace group.dashboard_moderator command.banlist allow",
    // SixM v0.6: moderation screenshots (docs/sixm/screenshots.md).
    "add_ace group.dashboard_moderator command.screenshot allow",
    "add_ace group.dashboard_moderator dashboard.screenshots allow",
    // SixM v0.6: player records (docs/sixm/player-records.md).
    "add_ace group.dashboard_host players.ip allow",
    "add_ace group.dashboard_moderator command.player.find allow",
    "add_ace group.dashboard_moderator command.player.show allow",
    "add_ace group.dashboard_moderator command.player.note allow",
    "add_ace group.dashboard_moderator command.player.warn allow",
    "add_ace group.dashboard_moderator command.player.undo allow",
    "add_ace group.dashboard_moderator command.allowlist.requests allow",
];

/// The most a moderator can ever be allowed, whatever the ACL says.
const MODERATOR_CEILING: &[&str] = &[
    "dashboard.view",
    "command.clientkick",
    "command.ban",
    "command.unban",
    "command.banlist",
    "command.screenshot",
    "dashboard.screenshots",
    "command.player.find",
    "command.player.show",
    "command.player.note",
    "command.player.warn",
    "command.player.undo",
    "command.allowlist.requests",
    // Not by default.
    SEE_ADDRESSES,
];

/// `role` may ever hold `object`. A host may hold anything; a moderator only [`MODERATOR_CEILING`].
pub fn ceiling(role: Role, object: &str) -> bool {
    role == Role::Host || MODERATOR_CEILING.contains(&object)
}

/// The operator `name` with `role` may do `object`: within the role's [`ceiling`], and allowed by the ACL
/// for the principals `operator.<name>` and `group.dashboard_<role>`.
pub fn authorize(acl: &Acl, name: &str, role: Role, object: &str) -> Result<(), String> {
    if !ceiling(role, object) {
        return Err(format!("a {} can't do this ({object} is for hosts)", role.name()));
    }
    let held = [format!("operator.{name}"), role.group()];
    let held: Vec<&str> = held.iter().map(String::as_str).collect();
    if acl.allowed(&held, object) {
        Ok(())
    } else {
        Err(format!("access denied (needs {object})"))
    }
}

/// A change for the main loop: a console line run for an operator once [`run_job`] checks `object` again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Job {
    pub operator: String,
    pub role: Role,
    pub object: String,
    pub line: String,
}

/// Runs a [`Job`] on the main loop: checks the role and the live ACL, then runs the line as
/// [`Source::Dashboard`]. `Err`: refused.
pub fn run_job<R: Runtime>(console: &mut Console<R>, job: &Job) -> Result<Vec<String>, String> {
    authorize(console.perms.acl(), &job.operator, job.role, &job.object)?;
    if crate::console::tokenize(&job.line).is_ok_and(|w| console.sets_bare(&w)) {
        authorize(console.perms.acl(), &job.operator, job.role, "command.set")?;
    }
    Ok(console.run(Source::Dashboard(&job.operator, job.role), &job.line))
}

/// What became of a [`Job`].
#[derive(Clone, Debug)]
pub struct Ran {
    /// The line for the audit ([`Console::shown`]).
    pub shown: String,
    /// What [`run_job`] answered.
    pub result: Result<Vec<String>, String>,
}

/// How the dashboard reaches the main loop. `Err`: it didn't answer.
pub type Exec = Box<dyn FnMut(Job) -> Result<Ran, String> + Send>;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlayerRow {
    pub id: u8,
    pub name: String,
    /// The `sixm:` identifier, or empty. Addresses are never shown.
    pub sixm: String,
    /// What its game says it runs on (protocol 29).
    pub host: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResourceRow {
    pub name: String,
    pub running: bool,
    /// Why it can't start, if it can't.
    pub blocked: Option<String>,
    pub runtime: Option<sixm_lua::RuntimeUsage>,
}

/// Existing Resources endpoint snapshot; stopped/discovered-only rows have no usage.
pub fn resource_rows(m: &sixm_resources::Manager<sixm_lua::LuaRuntime>) -> Vec<ResourceRow> {
    let blocked = &m.discovery().activation_plan().blocked;
    m.discovery().resources.iter().map(|r| {
        let running = m.is_running(&r.name);
        ResourceRow {
            name: r.name.clone(),
            running,
            blocked: blocked.iter().find(|b| b.name == r.name).map(|b| b.reason.clone()),
            runtime: if running { m.runtime().runtime_usage(&r.name) } else { None },
        }
    }).collect()
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BanRow {
    pub identifier: String,
    pub term: String,
    pub by: String,
    pub reason: String,
}

/// What the pages show, published by the main loop.
#[derive(Clone, Debug, Default)]
pub struct View {
    pub players: Vec<PlayerRow>,
    pub resources: Vec<ResourceRow>,
    pub bans: Vec<BanRow>,
    pub health: Health,
    /// SixM v0.8: the anticheat's recent judgements, newest last, and its settings line.
    pub detections: Vec<crate::anticheat::Detection>,
    pub anticheat: String,
    /// SixM v0.6: signed updates.
    pub updates: crate::update::agent::Status,
    /// The server's ACL, for checking reads and changes before they reach the main loop.
    pub acl: Acl,
    /// The last [`CONSOLE_KEEP`] log lines, numbered.
    console: VecDeque<(u64, String)>,
    console_seq: u64,
}

impl View {
    /// One server log line for the live console.
    pub fn push_console(&mut self, line: String) {
        self.console_seq += 1;
        if self.console.len() == CONSOLE_KEEP {
            self.console.pop_front();
        }
        self.console.push_back((self.console_seq, line));
    }
}

pub type SharedView = Arc<Mutex<View>>;

/// Requests from the server console to the dashboard, applied before its next request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Control {
    /// `dashboard_revoke <operator>` (`None`: everyone).
    Revoke(Option<String>),
    /// `dashboard_pin`: a new setup PIN.
    Pin(Pin),
}

pub type Controls = Arc<Mutex<Vec<Control>>>;

/// The page, its script and its style, built into the server.
const INDEX_HTML: &str = include_str!("web/index.html");
const APP_JS: &str = include_str!("web/app.js");
const APP_CSS: &str = include_str!("web/app.css");

fn now_unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// A JSON array of `items`.
fn json_list<T>(items: impl IntoIterator<Item = T>, f: impl Fn(T) -> String) -> String {
    format!("[{}]", items.into_iter().map(f).collect::<Vec<_>>().join(","))
}

fn session_json(s: &Session) -> String {
    format!("{{\"name\":{},\"role\":{},\"csrf\":{}}}", json_str(&s.operator), json_str(s.role.name()), json_str(&s.csrf))
}

fn cookie(token: &str) -> String {
    format!("{COOKIE}={token}; Path=/; HttpOnly; SameSite=Strict; Max-Age={}", auth::MAX_SESSION_SECS)
}

fn clear_cookie() -> String {
    format!("{COOKIE}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0")
}

/// `Origin` is absent or this machine's loopback over http.
fn same_origin(req: &Request) -> bool {
    let origin_ok = req.header("origin").is_none_or(|o| o.strip_prefix("http://").is_some_and(loopback_host));
    let site_ok = req.header("sec-fetch-site").is_none_or(|s| s == "same-origin" || s == "none");
    origin_ok && site_ok
}

/// A reason without quotes or control characters, so it stays one argument list on one line.
fn reason_arg(s: &str) -> String {
    crate::admin::clean_reason(&s.replace('"', "'"))
}

/// A resource name as a console argument.
fn resource_arg(s: &str) -> Option<&str> {
    let ok = !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.');
    ok.then_some(s)
}

/// The dashboard's state. Owned by its listener thread.
pub struct Dashboard {
    ops: Operators,
    sessions: Sessions,
    throttle: Throttle,
    audit: audit::SharedAudit,
    pin: Option<Pin>,
    view: SharedView,
    controls: Controls,
    exec: Exec,
    /// Lines for the server log (problems with files).
    log: Box<dyn Fn(String) + Send>,
    /// The clock, Unix seconds (tests move it).
    clock: Box<dyn Fn() -> u64 + Send>,
    /// SixM v0.6: the server's folder, where `screenshots/` and `crash-reports/clients/` are.
    base: std::path::PathBuf,
    /// SixM v0.6: settings, setup and backups.
    manage: Option<manage::Manage>,
    /// SixM v0.6: player records, and the allowlist's requests.
    records: crate::records::Shared,
    access: crate::admin::Shared,
    /// Per session, the search and the record its page shows: the page asks again every 2 s, the audit log gets each
    /// once.
    looked: std::collections::BTreeMap<String, (String, Option<Who>)>,
}

impl Dashboard {
    /// A dashboard keeping its operators and audit log in `dir`. Returns it and, when no host exists yet, the
    /// setup PIN to print.
    pub fn new(dir: &Path, view: SharedView, controls: Controls, exec: Exec, log: Box<dyn Fn(String) + Send>) -> Result<(Self, Option<Pin>), String> {
        let ops = Operators::load(dir.join(auth::OPERATORS_FILE))?;
        let pin = (!ops.has_host()).then(|| Pin::new(now_unix()));
        let d = Self {
            ops,
            sessions: Sessions::default(),
            throttle: Throttle::default(),
            audit: Arc::new(Mutex::new(Audit::new(Some(dir.join(audit::AUDIT_FILE))))),
            pin: pin.clone(),
            view,
            controls,
            exec,
            log,
            clock: Box::new(now_unix),
            base: dir.to_path_buf(),
            manage: None,
            records: crate::records::Records::default().shared(),
            access: crate::admin::Access::default().shared(),
            looked: Default::default(),
        };
        Ok((d, pin))
    }

    /// Replaces the clock (tests).
    pub fn with_clock(mut self, clock: impl Fn() -> u64 + Send + 'static) -> Self {
        self.clock = Box::new(clock);
        self
    }

    /// Replaces the audit log (tests: memory only).
    pub fn with_audit(mut self, audit: Audit) -> Self {
        self.audit = Arc::new(Mutex::new(audit));
        self
    }

    /// SixM v0.8: uses an audit log the main loop writes too (the anticheat's judgements).
    pub fn with_shared_audit(mut self, audit: audit::SharedAudit) -> Self {
        self.audit = audit;
        self
    }

    /// SixM v0.6: turns on the Setup, Settings and Backups pages.
    pub fn with_manage(mut self, manage: manage::Manage) -> Self {
        self.manage = Some(manage);
        self
    }

    /// SixM v0.6: the server's own player records and allowlist, for the History page.
    pub fn with_records(mut self, records: crate::records::Shared, access: crate::admin::Shared) -> Self {
        (self.records, self.access) = (records, access);
        self
    }

    pub fn audit(&self) -> std::sync::MutexGuard<'_, Audit> {
        self.audit.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn record(&mut self, operator: &str, action: &str, outcome: Outcome, detail: &str) {
        let written = self.audit().record((self.clock)(), operator, action, outcome, detail);
        if let Some(e) = written {
            (self.log)(e);
        }
    }

    /// Answers one request from `peer`. `None`: close without answering (the peer is not on this machine).
    pub fn handle(&mut self, peer: SocketAddr, req: &Request) -> Option<Response> {
        if !peer.ip().is_loopback() {
            return None;
        }
        if !req.header("host").is_some_and(loopback_host) {
            return Some(Response::error(403, "forbidden: the Host must be 127.0.0.1, localhost or [::1]"));
        }
        let controls = self.controls.lock().map(|mut c| std::mem::take(&mut *c)).unwrap_or_default();
        for c in controls {
            match c {
                Control::Revoke(who) => {
                    let n = self.sessions.revoke_operator(who.as_deref());
                    self.record("console", "sessions.revoke", Outcome::Ok, &format!("{} ({n} ended)", who.as_deref().unwrap_or("everyone")));
                }
                Control::Pin(p) => self.pin = Some(p),
            }
        }
        if let Some(e) = self.ops.refresh() {
            (self.log)(format!("dashboard: {e}"));
        }
        let now = (self.clock)();
        let get = req.method == "GET" || req.method == "HEAD";
        Some(match (get, req.path.as_str()) {
            (true, "/") => Response::new(200, "text/html; charset=utf-8", INDEX_HTML),
            (true, "/app.js") => Response::new(200, "text/javascript; charset=utf-8", APP_JS),
            (true, "/app.css") => Response::new(200, "text/css; charset=utf-8", APP_CSS),
            (true, "/bay.jpg") => Response::new(200, "image/jpeg", include_bytes!("../../../site/assets/bay.jpg").as_slice()),
            (true, "/archivo.woff2") => Response::new(200, "font/woff2", include_bytes!("../../../site/assets/fonts/archivo.woff2").as_slice()),
            (true, "/archivo-license.txt") => Response::new(200, "text/plain; charset=utf-8", include_str!("../../../site/assets/fonts/Archivo-OFL.txt")),
            (true, "/api/state") => {
                let setup = self.pin.as_ref().is_some_and(|p| now < p.until);
                let me = req.cookie(COOKIE).and_then(|t| self.sessions.get(t, &self.ops, now));
                Response::json(200, format!("{{\"setup\":{setup},\"me\":{}}}", me.as_ref().map_or("null".into(), session_json)))
            }
            (true, p) if p.starts_with("/api/") => self.read(req, p, now),
            (false, p) if p.starts_with("/api/") && req.method == "POST" => self.change(req, p, now),
            (false, _) => Response::error(405, "method not allowed"),
            (true, _) => Response::error(404, "not found"),
        })
    }

    /// The signed-in session, or a 401.
    fn session(&mut self, req: &Request, now: u64) -> Result<(String, Session), Response> {
        let token = req.cookie(COOKIE).ok_or_else(|| Response::error(401, "sign in first"))?.to_string();
        let s = self.sessions.get(&token, &self.ops, now).ok_or_else(|| Response::error(401, "your session ended: sign in again"))?;
        Ok((token, s))
    }

    /// Checks `object` for `s` with the published ACL. Refusals are audited.
    fn allow(&mut self, s: &Session, object: &str, action: &str) -> Result<(), Response> {
        let acl = self.view.lock().map(|v| v.acl.clone()).unwrap_or_default();
        authorize(&acl, &s.operator, s.role, object).map_err(|e| {
            self.record(&s.operator, action, Outcome::Denied, &e);
            Response::error(403, &e)
        })
    }

    fn read(&mut self, req: &Request, path: &str, now: u64) -> Response {
        let s = match self.session(req, now) {
            Ok((_, s)) => s,
            Err(r) => return r,
        };
        let object = match path {
            "/api/players" | "/api/perf" | "/api/anticheat" => "dashboard.view",
            "/api/bans" => "command.banlist",
            "/api/records" => "command.player.find",
            "/api/record" => "command.player.show",
            "/api/record/export" => "command.player.export",
            "/api/requests" => "command.allowlist.requests",
            "/api/resources" => "dashboard.resources",
            "/api/console" => "dashboard.console",
            "/api/audit" => "dashboard.audit",
            "/api/operators" => "dashboard.operators",
            "/api/updates" => "dashboard.updates",
            // SixM v0.6: screenshots for moderators, players' crash reports for hosts.
            "/api/screenshots" | "/api/screenshot" => "dashboard.screenshots",
            "/api/crashes" | "/api/crash" => "dashboard.crashes",
            "/api/settings" | "/api/wizard" => manage::SETTINGS,
            "/api/backups" => manage::BACKUPS,
            _ => return Response::error(404, "not found"),
        };
        if let Err(r) = self.allow(&s, object, &format!("view {}", &path[5..])) {
            return r;
        }
        if path == "/api/audit" {
            let audit = self.audit();
            let rows = json_list(audit.recent().rev().take(200), |r| {
                format!(
                    "{{\"at\":{},\"operator\":{},\"action\":{},\"outcome\":{},\"detail\":{}}}",
                    r.at,
                    json_str(&r.operator),
                    json_str(&r.action),
                    json_str(r.outcome.name()),
                    json_str(&r.detail)
                )
            });
            return Response::json(200, format!("{{\"records\":{rows}}}"));
        }
        if let Some(r) = self.read_manage(req, path) {
            return r;
        }
        if let Some(r) = self.read_captures(&s, req, path) {
            return r;
        }
        if let Some(r) = self.read_records(&s, req, path) {
            return r;
        }
        if path == "/api/operators" {
            let ops = json_list(self.ops.all(), |o| format!("{{\"name\":{},\"role\":{}}}", json_str(&o.name), json_str(o.role.name())));
            let me = s.id.clone();
            let sessions = json_list(self.sessions.list(now), |x| {
                format!(
                    "{{\"id\":{},\"operator\":{},\"role\":{},\"created\":{},\"seen\":{},\"current\":{}}}",
                    json_str(&x.id),
                    json_str(&x.operator),
                    json_str(x.role.name()),
                    x.created,
                    x.seen,
                    x.id == me
                )
            });
            return Response::json(200, format!("{{\"operators\":{ops},\"sessions\":{sessions}}}"));
        }
        let Ok(v) = self.view.lock() else { return Response::error(503, "the server is busy") };
        Response::json(
            200,
            match path {
                "/api/players" => format!(
                    "{{\"players\":{}}}",
                    json_list(&v.players, |p| format!("{{\"id\":{},\"name\":{},\"sixm\":{},\"host\":{}}}", p.id, json_str(&p.name), json_str(&p.sixm), json_str(&p.host)))
                ),
                "/api/perf" => v.health.to_json(),
                // SixM v0.8: newest first. Identifiers are `sixm:` ones (an `ip:` fallback is hidden).
                "/api/anticheat" => format!(
                    "{{\"settings\":{},\"detections\":{}}}",
                    json_str(&v.anticheat),
                    json_list(v.detections.iter().rev().take(200), |d| format!(
                        "{{\"at\":{},\"id\":{},\"name\":{},\"identifier\":{},\"check\":{},\"detail\":{},\"strikes\":{},\"action\":{},\"exempt\":{}}}",
                        d.at,
                        d.id,
                        json_str(&d.name),
                        json_str(if d.identifier.starts_with("ip:") { "ip:<hidden>" } else { &d.identifier }),
                        json_str(d.check.name()),
                        json_str(&audit::redact(&d.detail)),
                        d.strikes,
                        json_str(d.action.name()),
                        d.exempt
                    ))
                ),
                "/api/updates" => {
                    let u = &v.updates;
                    let text = |s: &Option<String>| s.as_deref().map_or("null".into(), json_str);
                    format!(
                        "{{\"running\":{},\"protocol\":{},\"on\":{},\"switchable\":{},\"mode\":{},\"available\":{},\"pending\":{},\"busy\":{},\"downloading\":{},\"trial\":{},\"can_roll_back\":{},\"last\":{},\"note\":{},\"restart_in_s\":{}}}",
                        json_str(&u.running),
                        v.health.proto,
                        u.on,
                        u.switchable,
                        json_str(&u.mode),
                        text(&u.available),
                        text(&u.pending),
                        u.busy,
                        u.downloading,
                        u.trial,
                        u.can_roll_back,
                        json_str(&u.last),
                        json_str(&u.note),
                        v.health.restart_in_s.map_or("null".into(), |s| s.to_string()),
                    )
                }
                "/api/bans" => format!(
                    "{{\"bans\":{}}}",
                    json_list(&v.bans, |b| format!(
                        "{{\"identifier\":{},\"term\":{},\"by\":{},\"reason\":{}}}",
                        json_str(shown_identifier(&b.identifier, authorize(&v.acl, &s.operator, s.role, SEE_ADDRESSES).is_ok())),
                        json_str(&b.term),
                        json_str(&b.by),
                        json_str(&b.reason)
                    ))
                ),
                "/api/resources" => format!(
                    "{{\"resources\":{}}}",
                    json_list(&v.resources, |r| format!(
                        "{{\"name\":{},\"running\":{},\"blocked\":{},\"runtime\":{}}}",
                        json_str(&r.name),
                        r.running,
                        r.blocked.as_deref().map_or("null".into(), json_str),
                        r.runtime.map_or_else(|| "null".into(), |s| format!(
                            concat!(
                                "{{\"memory_bytes\":{},\"pending\":{},\"budget_overruns\":{},",
                                "\"tick_us\":{},\"tick_max_us\":{},\"tick_limit_us\":{},\"memory_limit_bytes\":{},",
                                "\"action\":\"{}\",\"over\":{}}}"
                            ),
                            s.memory_bytes, s.pending, s.budget_overruns,
                            s.tick_us, s.tick_max_us, s.budget.tick.as_micros(), s.budget.memory,
                            s.budget.action.name(), s.over,
                        ))
                    ))
                ),
                _ => {
                    let after: u64 = req.arg("after").and_then(|a| a.parse().ok()).unwrap_or(0);
                    let lines = json_list(v.console.iter().filter(|(n, _)| *n > after), |(n, l)| format!("[{n},{}]", json_str(l)));
                    format!("{{\"seq\":{},\"lines\":{lines}}}", v.console_seq)
                }
            },
        )
    }

    fn looks_at(&mut self, s: &Session) -> &mut (String, Option<Who>) {
        if self.looked.len() > 100 {
            self.looked.clear(); // sessions long over
        }
        self.looked.entry(s.id.clone()).or_default()
    }

    /// SixM v0.6: the History page: players on record and requests for the allowlist. Searches, opened records and
    /// exports are audited.
    fn read_records(&mut self, s: &Session, req: &Request, path: &str) -> Option<Response> {
        let who = || Who::parse(&req.arg("id").unwrap_or_default());
        Some(match path {
            "/api/records" => {
                let q = crate::admin::clean_to(&req.arg("q").unwrap_or_default(), 100);
                if self.looks_at(s).0 != q {
                    if !q.is_empty() {
                        self.record(&s.operator, "player.find", Outcome::Ok, &q);
                    }
                    self.looks_at(s).0.clone_from(&q);
                }
                self.looks_at(s).1 = None;
                let r = self.records.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                let (total, found) = r.find(&q, 50);
                let set = r.settings();
                drop(r);
                let rows = json_list(&found, |f| {
                    let [notes, warnings, kicks, bans] = f.counts;
                    format!(
                        "{{\"identifier\":{},\"online\":{},\"name\":{},\"last\":{},\"played\":{},\"notes\":{notes},\"warnings\":{warnings},\"kicks\":{kicks},\"bans\":{bans},\"banned\":{}}}",
                        json_str(&f.who.to_string()),
                        f.online.map_or("null".into(), |i| i.to_string()),
                        json_str(&f.name),
                        f.last,
                        f.played,
                        f.banned
                    )
                });
                Response::json(200, format!("{{\"on\":{},\"days\":{},\"total\":{total},\"players\":{rows}}}", set.on, set.days))
            }
            "/api/record" | "/api/record/export" => {
                let json = who().and_then(|w| self.records.lock().unwrap_or_else(std::sync::PoisonError::into_inner).json(w).map(|j| (w, j)));
                let Some((who, json)) = json else { return Some(Response::error(404, "there is no record of that player")) };
                if path == "/api/record/export" {
                    self.record(&s.operator, "player.export", Outcome::Ok, &who.to_string());
                } else if self.looks_at(s).1 != Some(who) {
                    self.record(&s.operator, "player.show", Outcome::Ok, &who.to_string());
                    self.looks_at(s).1 = Some(who);
                }
                Response::json(200, json)
            }
            "/api/requests" => {
                let Ok(a) = self.access.lock() else { return Some(Response::error(503, "the server is busy")) };
                let rows = json_list(a.requests(), |r| format!("{{\"code\":{},\"name\":{},\"identifier\":{},\"at\":{}}}", json_str(&r.code), json_str(&r.name), json_str(&r.identifier), r.at));
                Response::json(200, format!("{{\"on\":{},\"requests\":{rows}}}", a.allowlist_on))
            }
            _ => return None,
        })
    }

    /// SixM v0.6: the screenshot and crash report pages. Opening one picture or report is audited.
    fn read_captures(&mut self, s: &Session, req: &Request, path: &str) -> Option<Response> {
        use crate::captures;
        let shots = self.base.join(captures::SCREENSHOT_DIR);
        let crashes = self.base.join(captures::CLIENT_CRASH_DIR);
        Some(match path {
            "/api/screenshots" => {
                let rows = json_list(captures::list_screenshots(&shots).into_iter().take(500), |x| {
                    format!(
                        "{{\"file\":{},\"at\":{},\"player\":{},\"identifier\":{},\"by\":{},\"reason\":{},\"bytes\":{}}}",
                        json_str(&x.file),
                        x.at,
                        json_str(&x.player),
                        json_str(&x.identifier),
                        json_str(&x.by),
                        json_str(&x.reason),
                        x.bytes
                    )
                });
                Response::json(200, format!("{{\"screenshots\":{rows}}}"))
            }
            "/api/screenshot" => {
                let file = req.arg("file").unwrap_or_default();
                match captures::read_screenshot(&shots, &file) {
                    Some(bytes) => {
                        self.record(&s.operator, "view screenshot", Outcome::Ok, &file);
                        Response::new(200, "image/jpeg", bytes)
                    }
                    None => Response::error(404, "no such screenshot (it may have been deleted by the retention limits)"),
                }
            }
            "/api/crashes" => {
                let rows = json_list(captures::list_client_crashes(&crashes).into_iter().take(500), |(f, n)| format!("{{\"file\":{},\"bytes\":{n}}}", json_str(&f)));
                Response::json(200, format!("{{\"reports\":{rows}}}"))
            }
            "/api/crash" => {
                let file = req.arg("file").unwrap_or_default();
                match captures::read_client_crash(&crashes, &file) {
                    Some(text) => {
                        self.record(&s.operator, "view crash report", Outcome::Ok, &file);
                        Response::new(200, "text/plain; charset=utf-8", text)
                    }
                    None => Response::error(404, "no such report"),
                }
            }
            _ => return None,
        })
    }

    fn change(&mut self, req: &Request, path: &str, now: u64) -> Response {
        // A cross-site page can neither send this header nor read the answers.
        if req.header("x-sixm-dashboard") != Some("1") || !same_origin(req) {
            self.record("-", path, Outcome::Denied, "cross-site request refused");
            return Response::error(403, "cross-site request refused");
        }
        if !req.header("content-type").is_some_and(|c| c.starts_with("application/x-www-form-urlencoded")) {
            return Response::error(415, "send a form-encoded body");
        }
        match path {
            "/api/login" => return self.login(req, now),
            "/api/setup" => return self.setup(req, now),
            _ => {}
        }
        let (token, s) = match self.session(req, now) {
            Ok(x) => x,
            Err(r) => return r,
        };
        let csrf_ok = req.header("x-csrf-token").is_some_and(|t| auth::same(t.as_bytes(), s.csrf.as_bytes()));
        if !csrf_ok {
            self.record(&s.operator, path, Outcome::Denied, "missing or wrong CSRF token");
            return Response::error(403, "missing or wrong CSRF token: reload the page");
        }
        let f = |k: &str| req.form(k).unwrap_or_default();
        match path {
            "/api/logout" => {
                self.sessions.end(&token);
                self.record(&s.operator, "logout", Outcome::Ok, "");
                Response::json(200, "{\"ok\":true}").with_cookie(clear_cookie())
            }
            "/api/kick" => {
                let id = f("id");
                if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
                    return Response::error(400, "id must be a server ID");
                }
                self.job(&s, "kick", "command.clientkick", format!("clientkick {id} {}", reason_arg(&f("reason"))))
            }
            // SixM v0.6: asks the player's game for a screenshot (docs/sixm/screenshots.md).
            "/api/screenshot" => {
                let id = f("id");
                if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
                    return Response::error(400, "id must be a server ID");
                }
                self.job(&s, "screenshot", "command.screenshot", format!("screenshot {id} {}", reason_arg(&f("reason"))))
            }
            "/api/ban" => {
                let (target, length) = (f("target"), f("length"));
                let target_ok = (!target.is_empty() && target.bytes().all(|b| b.is_ascii_digit())) || crate::admin::parse_identifier(&target).is_ok();
                if !target_ok {
                    return Response::error(400, "target must be a server ID or an identifier (sixm:... or ip:...)");
                }
                if let Err(e) = crate::admin::parse_duration(&length) {
                    return Response::error(400, &e);
                }
                let target = crate::admin::parse_identifier(&target).unwrap_or(target);
                self.job(&s, "ban", "command.ban", format!("ban {target} {length} {}", reason_arg(&f("reason"))))
            }
            "/api/unban" => match crate::admin::parse_identifier(&f("identifier")) {
                Ok(i) => self.job(&s, "unban", "command.unban", format!("unban {i}")),
                Err(e) => Response::error(400, &e),
            },
            // SixM v0.6: `player note`, `warn` and `delete` on one record, and `undo` on one entry of it.
            "/api/record/note" | "/api/record/warn" | "/api/record/delete" => {
                let verb = &path["/api/record/".len()..];
                let Some(who) = Who::parse(&f("id")) else { return Response::error(400, "id must be a sixm: identifier") };
                let text = crate::admin::clean_to(&f("text").replace('"', "'"), crate::records::MAX_NOTE);
                if verb != "delete" && text.is_empty() {
                    return Response::error(400, "write what it is about");
                }
                let text = if verb == "delete" { String::new() } else { format!(" \"{text}\"") };
                self.job(&s, &format!("player.{verb}"), &format!("command.player.{verb}"), format!("player {verb} {who}{text}"))
            }
            "/api/record/undo" => {
                let id = f("action");
                let kind = self.records.lock().unwrap_or_else(std::sync::PoisonError::into_inner).of_action(&id).map(|(_, a)| (a.id.clone(), a.kind));
                let Some((id, kind)) = kind else { return Response::error(404, "there is no such entry") };
                // Undoing a ban lifts it, which needs both.
                let mut object = "command.player.undo";
                if kind == Kind::Ban {
                    if let Err(r) = self.allow(&s, object, "player.undo") {
                        return r;
                    }
                    object = "command.unban";
                }
                self.job(&s, "player.undo", object, format!("player undo {id}"))
            }
            "/api/requests/answer" => {
                let (code, verb) = (f("code"), f("answer"));
                if code.is_empty() || code.len() > 16 || !code.bytes().all(|b| b.is_ascii_alphanumeric()) || !["accept", "refuse"].contains(&verb.as_str()) {
                    return Response::error(400, "answer must be accept or refuse, with a request's code");
                }
                self.job(&s, "allowlist", "command.allowlist.requests", format!("allowlist {verb} {code}"))
            }
            "/api/resource" => {
                let action = f("action").to_ascii_lowercase();
                let name = f("name");
                let (true, Some(name)) = (["start", "stop", "restart", "ensure"].contains(&action.as_str()), resource_arg(&name)) else {
                    return Response::error(400, "action must be start, stop, restart or ensure, with a resource name");
                };
                self.job(&s, "resource", &format!("command.{action}"), format!("{action} {name}"))
            }
            // SixM v0.6: `update_server` with the page's buttons.
            "/api/update" => {
                let (action, delay) = (f("action"), f("delay"));
                let delay_ok = delay.is_empty() || (delay.len() <= 5 && delay.bytes().all(|b| b.is_ascii_digit()));
                match action.as_str() {
                    "check" | "cancel" => self.job(&s, "update", "command.update_server", format!("update_server {action}")),
                    "now" | "rollback" if delay_ok => {
                        self.job(&s, "update", "command.update_server", format!("update_server {action} {delay}").trim_end().to_string())
                    }
                    _ => Response::error(400, "action must be check, cancel, now or rollback, with a delay in minutes"),
                }
            }
            "/api/console" => {
                let line = f("line");
                let line = line.trim();
                if line.is_empty() || line.len() > 1000 || line.contains(['\r', '\n']) {
                    return Response::error(400, "one console line, up to 1000 bytes");
                }
                let word = line.split_whitespace().next().unwrap_or_default().to_ascii_lowercase();
                if !word.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.' || b == b':') {
                    return Response::error(400, "a console line starts with a command or convar name");
                }
                // Typing into the console is for who has it, even a command that a page would run for them.
                if let Err(r) = self.allow(&s, "dashboard.console", "console") {
                    return r;
                }
                // What a part of a command needs, too: `player delete` is more than `player show`.
                let object = tokenize(line).map_or_else(|_| format!("command.{word}"), |w| ace_object(&w));
                self.job(&s, "console", &object, line.to_string())
            }
            "/api/operators/put" => {
                if let Err(r) = self.allow(&s, "dashboard.operators", "operator.put") {
                    return r;
                }
                let Some(role) = Role::parse(&f("role")) else { return Response::error(400, "role must be host or moderator") };
                let name = f("name");
                match self.ops.put(&name, role, &f("password")) {
                    Ok(()) => {
                        self.record(&s.operator, "operator.put", Outcome::Ok, &format!("{} as {}", name.to_ascii_lowercase(), role.name()));
                        Response::json(200, "{\"ok\":true}")
                    }
                    Err(e) => {
                        self.record(&s.operator, "operator.put", Outcome::Failed, &format!("{}: {e}", name.to_ascii_lowercase()));
                        Response::error(400, &e)
                    }
                }
            }
            "/api/operators/remove" => {
                if let Err(r) = self.allow(&s, "dashboard.operators", "operator.remove") {
                    return r;
                }
                let name = f("name").to_ascii_lowercase();
                match self.ops.remove(&name) {
                    Ok(found) => {
                        let n = self.sessions.revoke_operator(Some(&name));
                        self.record(&s.operator, "operator.remove", if found { Outcome::Ok } else { Outcome::Failed }, &format!("{name} ({n} sessions ended)"));
                        if found {
                            Response::json(200, "{\"ok\":true}")
                        } else {
                            Response::error(400, "no such operator")
                        }
                    }
                    Err(e) => {
                        self.record(&s.operator, "operator.remove", Outcome::Failed, &format!("{name}: {e}"));
                        Response::error(409, &e)
                    }
                }
            }
            "/api/sessions/revoke" => {
                if let Err(r) = self.allow(&s, "dashboard.operators", "sessions.revoke") {
                    return r;
                }
                let (id, operator) = (f("id"), f("operator"));
                let detail = if !id.is_empty() {
                    match self.sessions.revoke_id(&id) {
                        Some(op) => format!("a session of {op}"),
                        None => return Response::error(400, "no such session"),
                    }
                } else if !operator.is_empty() {
                    let n = self.sessions.revoke_operator(Some(&operator));
                    format!("{} ({n} ended)", operator.to_ascii_lowercase())
                } else {
                    return Response::error(400, "give a session id or an operator");
                };
                self.record(&s.operator, "sessions.revoke", Outcome::Ok, &detail);
                Response::json(200, "{\"ok\":true}")
            }
            // SixM v0.6: applies saved settings and restores.
            "/api/restart" => {
                let delay = f("delay");
                if delay.is_empty() || delay.len() > 4 || !delay.bytes().all(|b| b.is_ascii_digit()) {
                    return Response::error(400, "delay must be a number of minutes");
                }
                self.job(&s, "restart", "command.restart_server", format!("restart_server {delay} {}", reason_arg(&f("reason"))))
            }
            _ => self.change_manage(&s, req, path).unwrap_or_else(|| Response::error(404, "not found")),
        }
    }

    /// Checks `object`, then hands the line to the main loop and answers with what it printed.
    fn job(&mut self, s: &Session, action: &str, object: &str, line: String) -> Response {
        let words = audit::words_of(&line);
        // Until the main loop answers, a word that isn't built in may be a convar with its value.
        let detail = match &words[..] {
            [first, _, ..] if !crate::console::is_command(first) => format!("{first} <value hidden>"),
            _ => audit::redact_console(&line),
        };
        if let Err(r) = self.allow(s, object, action) {
            return r;
        }
        let job = Job { operator: s.operator.clone(), role: s.role, object: object.to_string(), line };
        let (detail, result) = match (self.exec)(job) {
            Ok(ran) => (ran.shown, ran.result),
            Err(e) => (detail, Err(e)),
        };
        match result {
            Ok(out) => {
                let failed = out.iter().any(|l| l.starts_with("Error:"));
                self.record(&s.operator, action, if failed { Outcome::Failed } else { Outcome::Ok }, &detail);
                Response::json(200, format!("{{\"ok\":{},\"output\":{}}}", !failed, json_list(&out, |l| json_str(l))))
            }
            Err(e) => {
                self.record(&s.operator, action, Outcome::Denied, &format!("{detail}: {e}"));
                Response::error(403, &e)
            }
        }
    }

    fn login(&mut self, req: &Request, now: u64) -> Response {
        let (name, password) = (req.form("name").unwrap_or_default().to_ascii_lowercase(), req.form("password").unwrap_or_default());
        if let Err(left) = self.throttle.check(&name, now) {
            self.record(&name, "login", Outcome::Denied, "locked after failed attempts");
            return Response::error(429, &format!("too many wrong passwords: try again in {left} s"));
        }
        let Some(op) = self.ops.verify(&name, &password).cloned() else {
            self.throttle.failed(&name, now);
            self.record(&name, "login", Outcome::Denied, "wrong name or password");
            return Response::error(401, "wrong name or password");
        };
        self.throttle.succeeded(&name);
        let (token, s) = self.sessions.create(&op, now);
        self.record(&op.name, "login", Outcome::Ok, op.role.name());
        Response::json(200, format!("{{\"me\":{}}}", session_json(&s))).with_cookie(cookie(&token))
    }

    /// Makes a host account with the setup PIN, then signs it in.
    fn setup(&mut self, req: &Request, now: u64) -> Response {
        const KEY: &str = "#setup";
        if let Err(left) = self.throttle.check(KEY, now) {
            return Response::error(429, &format!("too many wrong PINs: try again in {left} s"));
        }
        let name = req.form("name").unwrap_or_default();
        let pin_ok = self.pin.as_ref().is_some_and(|p| p.matches(&req.form("pin").unwrap_or_default(), now));
        if !pin_ok {
            self.throttle.failed(KEY, now);
            self.record(&name, "setup", Outcome::Denied, "wrong or expired setup PIN");
            return Response::error(403, "wrong or expired setup PIN (type dashboard_pin in the server console for a new one)");
        }
        if let Err(e) = self.ops.put(&name, Role::Host, &req.form("password").unwrap_or_default()) {
            return Response::error(400, &e);
        }
        self.pin = None;
        self.throttle.succeeded(KEY);
        let op = self.ops.get(&name).cloned().expect("just added");
        let (token, s) = self.sessions.create(&op, now);
        self.record(&op.name, "setup", Outcome::Ok, "host account created with the setup PIN");
        Response::json(200, format!("{{\"me\":{}}}", session_json(&s))).with_cookie(cookie(&token))
    }
}

/// Starts the dashboard on `127.0.0.1:port` (`0`: any free port, for tests). Returns the address.
pub fn serve(port: u16, mut dashboard: Dashboard) -> std::io::Result<SocketAddr> {
    let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port))?;
    let addr = listener.local_addr()?;
    std::thread::Builder::new().name("dashboard".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            // A failed client is that client's problem only.
            let _ = serve_one(stream, &mut dashboard);
        }
    })?;
    Ok(addr)
}

fn serve_one(mut stream: std::net::TcpStream, d: &mut Dashboard) -> std::io::Result<()> {
    let peer = stream.peer_addr()?;
    if !peer.ip().is_loopback() {
        return Ok(()); // closed unanswered
    }
    let answer = match http::read(&mut stream)? {
        Ok(None) => return Ok(()),
        Ok(Some(req)) => match d.handle(peer, &req) {
            Some(a) => (a, req.method == "HEAD"),
            None => return Ok(()),
        },
        Err(a) => (a, false),
    };
    http::write(&mut stream, &answer.0, answer.1)
}

#[cfg(test)]
mod tests;
