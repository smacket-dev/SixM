//! SixM v0.6: the dashboard's Setup, Settings and Backups pages: [`crate::setup`], [`crate::settings`] and
//! [`crate::backup`] behind the dashboard's sessions, ACE and audit log. For hosts only.

use std::collections::BTreeSet;

use super::audit::Outcome;
use super::auth::Session;
use super::http::{Request, Response};
use super::{json_list, Dashboard};
use crate::backup::{archive, restore, Job, Kind, Part, Service};
use crate::health::json_str;
use crate::settings::{Files, Refused, Review, Which};
use crate::setup::{self, Answers, Password, Template};

/// The ACE object for the Setup and Settings pages.
pub const SETTINGS: &str = "dashboard.settings";
/// The ACE object for the Backups page.
pub const BACKUPS: &str = "dashboard.backups";

/// What the pages work on.
pub struct Manage {
    pub files: Files,
    pub backups: Service,
}

fn refusal(e: &Refused) -> Response {
    Response::error(if *e == Refused::Changed { 409 } else { 400 }, &e.to_string())
}

fn review_json(r: &Review) -> String {
    let found = |v: &[(usize, String)]| json_list(v, |(n, t)| format!("[{n},{}]", json_str(t)));
    format!(
        "{{\"errors\":{},\"warnings\":{},\"diff\":{},\"restart\":{}}}",
        found(&r.findings.errors),
        found(&r.findings.warnings),
        json_list(&r.diff, |(op, l)| format!("[{},{}]", json_str(op.mark()), json_str(l))),
        r.restart
    )
}

fn plan_json(p: &setup::Plan) -> String {
    format!(
        "{{\"ok\":{},\"config\":{},\"startup\":{},\"startup_name\":{},\"startup_new\":{},\"adds\":{}}}",
        p.ok(),
        review_json(&p.config),
        review_json(&p.startup),
        json_str(&p.startup_name),
        p.startup_new,
        json_list(&p.adds, |a| json_str(a))
    )
}

fn answers(req: &Request) -> Result<Answers, String> {
    let f = |k: &str| req.form(k).unwrap_or_default();
    Ok(Answers {
        name: f("name"),
        description: f("description"),
        password: match f("password_mode").as_str() {
            "keep" => Password::Keep,
            "none" => Password::None,
            "new" => Password::New(f("password")),
            _ => return Err("password_mode must be keep, none or new".into()),
        },
        max_players: f("max_players").trim().parse().map_err(|_| format!("the player limit is 1 to {}", revived_net::proto::MAX_PLAYERS))?,
        lobby: f("lobby"),
        directory: f("directory"),
        stock: f("stock").split(',').filter(|s| !s.is_empty()).map(str::to_string).collect::<BTreeSet<_>>(),
        template: match f("template").as_str() {
            "empty" => Template::Empty,
            "freeroam" => Template::FreeRoam,
            _ => return Err("template must be empty or freeroam".into()),
        },
    })
}

impl Dashboard {
    /// The reads of these pages. The caller checked the session and the ACE object.
    pub(super) fn read_manage(&mut self, req: &Request, path: &str) -> Option<Response> {
        if !matches!(path, "/api/settings" | "/api/wizard" | "/api/backups") {
            return None;
        }
        let Some(m) = &self.manage else { return Some(Response::error(404, "this server can't be managed here")) };
        let restart = format!("\"restart_needed\":{},\"supervised\":{}", m.files.restart_needed(), m.files.supervised);
        Some(match path {
            "/api/settings" => {
                let Some(which) = Which::parse(&req.arg("file").unwrap_or_default()) else { return Some(Response::error(400, "file must be config or startup")) };
                match m.files.show(which) {
                    Ok(s) => Response::json(
                        200,
                        format!("{{\"name\":{},\"text\":{},\"base\":{},\"can_undo\":{},{restart}}}", json_str(&s.name), json_str(&s.text), json_str(&s.base), s.can_undo),
                    ),
                    Err(e) => Response::error(400, &e),
                }
            }
            "/api/wizard" => match setup::current(&m.files) {
                Ok(c) => Response::json(
                    200,
                    format!(
                        "{{\"fresh\":{},\"base\":{},\"name\":{},\"description\":{},\"has_password\":{},\"max_players\":{},\"most_players\":{},\"lobby\":{},\"directory\":{},\"template\":{},\"stock\":{},{restart}}}",
                        c.fresh,
                        json_str(&c.base),
                        json_str(&c.answers.name),
                        json_str(&c.answers.description),
                        c.has_password,
                        c.answers.max_players,
                        revived_net::proto::MAX_PLAYERS,
                        json_str(&c.answers.lobby),
                        json_str(&c.answers.directory),
                        json_str(if c.answers.template == Template::FreeRoam { "freeroam" } else { "empty" }),
                        json_list(setup::STOCK, |s| format!("{{\"name\":{},\"about\":{},\"on\":{}}}", json_str(s.name), json_str(s.about), c.answers.stock.contains(s.name))),
                    ),
                ),
                Err(e) => Response::error(400, &e),
            },
            _ => {
                let dir = &m.backups.sources().dir;
                let set = m.backups.settings();
                let (busy, last) = m.backups.status();
                let parts = |p: &[Part]| json_list(p, |p| json_str(p.name()));
                Response::json(
                    200,
                    format!(
                        "{{\"folder\":{},\"hours\":{},\"keep\":{},\"busy\":{},\"last\":{},\"pending\":{},\"backups\":{},{restart}}}",
                        json_str(&std::path::absolute(dir.join(crate::backup::DIR)).unwrap_or_default().display().to_string()),
                        set.hours,
                        set.keep,
                        busy.as_deref().map_or("null".into(), json_str),
                        last.map_or("null".into(), |l| format!(
                            "{{\"at\":{},\"ok\":{},\"text\":{},\"notes\":{}}}",
                            l.at,
                            l.ok,
                            json_str(&l.text),
                            json_list(&l.notes, |n| json_str(n))
                        )),
                        restore::pending(dir).map_or("null".into(), |p| format!("{{\"file\":{},\"by\":{},\"parts\":{}}}", json_str(&p.archive), json_str(&p.by), parts(&p.parts))),
                        json_list(archive::list(dir), |b| format!("{{\"file\":{},\"kind\":{},\"at\":{},\"bytes\":{}}}", json_str(&b.file), json_str(b.kind.name()), b.at, b.bytes)),
                    ),
                )
            }
        })
    }

    /// The changes of these pages. The caller checked the session and the CSRF token. `None`: not one of them.
    pub(super) fn change_manage(&mut self, s: &Session, req: &Request, path: &str) -> Option<Response> {
        let (page, verb) = path.strip_prefix("/api/")?.split_once('/')?;
        let object = match (page, verb) {
            ("settings", "check" | "save" | "undo") | ("wizard", "check" | "apply") => SETTINGS,
            ("backups", "make" | "check" | "restore" | "cancel" | "delete") => BACKUPS,
            _ => return None,
        };
        let action = format!("{}.{verb}", match page { "wizard" => "setup", "backups" => "backup", _ => page });
        if let Err(r) = self.allow(s, object, &action) {
            return Some(r);
        }
        // Taken out so the audit log can be written while it is used.
        let Some(m) = self.manage.take() else { return Some(Response::error(404, "this server can't be managed here")) };
        let answer = match page {
            "settings" => self.change_settings(&m, s, req, verb),
            "wizard" => self.change_wizard(&m, s, req, verb),
            _ => self.change_backups(&m, s, req, verb),
        };
        self.manage = Some(m);
        Some(answer)
    }

    fn change_settings(&mut self, m: &Manage, s: &Session, req: &Request, verb: &str) -> Response {
        let f = |k: &str| req.form(k).unwrap_or_default();
        let Some(which) = Which::parse(&f("file")) else { return Response::error(400, "file must be config or startup") };
        let reviewed = if verb == "undo" {
            m.files.review_undo(which).and_then(|(base, r)| if base == f("base") { Ok(r) } else { Err(Refused::Changed) })
        } else {
            m.files.review(which, &f("base"), &f("text"))
        };
        let review = match reviewed {
            Ok(r) => r,
            Err(e) => return refusal(&e),
        };
        let save = verb == "save" || (verb == "undo" && f("confirm") == "1");
        if !save || !review.findings.ok() {
            if save {
                self.record(&s.operator, "settings.save", Outcome::Failed, &format!("{}: refused, it has mistakes", f("file")));
            }
            return Response::json(200, format!("{{\"saved\":false,\"review\":{}}}", review_json(&review)));
        }
        let action = if verb == "undo" { "settings.undo" } else { "settings.save" };
        match m.files.save(which, &f("base"), &review) {
            Ok(()) => {
                self.record(&s.operator, action, Outcome::Ok, &format!("{}: {}", f("file"), if review.touched.is_empty() { "no change" } else { &review.touched }));
                Response::json(200, format!("{{\"saved\":true,\"review\":{}}}", review_json(&review)))
            }
            Err(e) => {
                self.record(&s.operator, action, Outcome::Failed, &format!("{}: {e}", f("file")));
                refusal(&e)
            }
        }
    }

    fn change_wizard(&mut self, m: &Manage, s: &Session, req: &Request, verb: &str) -> Response {
        let planned = answers(req).map_err(Refused::Other).and_then(|a| setup::plan(&m.files, &a, &req.form("base").unwrap_or_default()));
        let plan = match planned {
            Ok(p) => p,
            Err(e) => return refusal(&e),
        };
        if verb == "check" || !plan.ok() {
            return Response::json(200, format!("{{\"saved\":false,\"plan\":{}}}", plan_json(&plan)));
        }
        let touched: Vec<&str> = [plan.config.touched.as_str(), plan.startup.touched.as_str()].into_iter().chain(plan.adds.iter().map(String::as_str)).filter(|t| !t.is_empty()).collect();
        let touched = touched.join(", ");
        match setup::apply(&m.files, &plan) {
            Ok(()) => {
                self.record(&s.operator, "setup.apply", Outcome::Ok, &touched);
                Response::json(200, format!("{{\"saved\":true,\"plan\":{}}}", plan_json(&plan)))
            }
            Err(e) => {
                self.record(&s.operator, "setup.apply", Outcome::Failed, &e.to_string());
                refusal(&e)
            }
        }
    }

    fn change_backups(&mut self, m: &Manage, s: &Session, req: &Request, verb: &str) -> Response {
        let file = req.form("file").unwrap_or_default();
        let dir = &m.backups.sources().dir;
        if matches!(verb, "check" | "restore" | "delete") {
            if let Err(e) = archive::find(dir, &file) {
                return Response::error(404, &e);
            }
        }
        let job = match verb {
            "make" => Job::Make(Kind::Manual),
            "check" => Job::Check(file.clone()),
            "restore" => {
                let parts: Option<Vec<Part>> = req.form("parts").unwrap_or_default().split(',').filter(|p| !p.is_empty()).map(Part::parse).collect();
                match parts.filter(|p| !p.is_empty()) {
                    Some(p) => Job::Restore(file.clone(), p),
                    None => return Response::error(400, "choose what to restore: config, resources, bans, kvp or key"),
                }
            }
            // The two that are done at once.
            _ => {
                let done = if verb == "delete" { m.backups.delete(&file) } else { m.backups.cancel_restore().map(drop) };
                let action = if verb == "delete" { "backup.delete" } else { "backup.cancel" };
                return match done {
                    Ok(()) => {
                        self.record(&s.operator, action, Outcome::Ok, &file);
                        Response::json(200, "{\"ok\":true}")
                    }
                    Err(e) => {
                        self.record(&s.operator, action, Outcome::Failed, &format!("{file}: {e}"));
                        Response::error(409, &e)
                    }
                };
            }
        };
        // The service writes the audit line when the job ends.
        match m.backups.start(job, &s.operator) {
            Ok(()) => Response::json(200, "{\"ok\":true}"),
            Err(e) => Response::error(409, &e),
        }
    }
}
