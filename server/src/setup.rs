//! SixM v0.6: the first-run setup wizard (docs/sixm/dashboard.md#setup).
//!
//! From a few answers it plans the changes to `sixm-server.toml` and `server.cfg` and which files to add: SixM's
//! stock resources, built into the server, and a small game type to start from. The plan is shown as a diff before
//! anything is written, goes through the same checks as a hand edit ([`crate::settings`]), and never changes a
//! resource that is already there. It works on a server that is already set up too: only the answered settings change.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use revived_net::proto::{info, MAX_PLAYERS};
use sixm_config::{get, quote, set};
use sixm_resources::{Manager, NoRuntime};

use crate::settings::{self, fingerprint, Files, Refused, Review, Which};
use crate::Config;

/// The port `--setup` turns the dashboard on at.
pub const DASHBOARD_PORT: u16 = 40120;
const FREEROAM: &str = "freeroam";

/// A resource's files: path and text.
type Text = &'static [(&'static str, &'static str)];

/// One resource built into the server.
pub struct Stock {
    pub name: &'static str,
    pub about: &'static str,
    /// Chosen for a new server.
    pub usual: bool,
    pub files: Text,
}

macro_rules! stock {
    ($($name:literal, $usual:literal, $about:literal: [$($file:literal),+];)+) => {
        /// SixM's stock resources (`resources/[sixm]`), in the order they start in.
        pub const STOCK: &[Stock] = &[$(Stock {
            name: $name,
            about: $about,
            usual: $usual,
            files: &[$(($file, include_str!(concat!("../../resources/[sixm]/", $name, "/", $file)))),+],
        }),+];
    };
}

stock! {
    "oxmysql", false, "MySQL or MariaDB for scripts, under oxmysql's name (needs mysql_connection_string)": ["fxmanifest.lua", "server.lua", "lib/MySQL.lua", "lib/MySQL.js"];
    "chat", true, "Players' chat, for scripts too": ["fxmanifest.lua", "client.lua", "server.lua"];
    "spawnmanager", true, "Spawn points and respawning": ["fxmanifest.lua", "client.lua"];
    "sessionmanager", true, "Answers FiveM scripts that ask who hosts the session": ["fxmanifest.lua", "server.lua"];
    "mapmanager", true, "Game types, maps and rounds": ["fxmanifest.lua", "client.lua", "server.lua"];
    "adminmenu", true, "The in-game admin menu (F2)": ["fxmanifest.lua", "client.lua", "server.lua", "html/index.html", "html/menu.css", "html/menu.js"];
    "vehiclecontrols", true, "Engine, lights, indicators, siren and /flip": ["fxmanifest.lua", "client.lua"];
    "baseevents", true, "Tells scripts about deaths and vehicles, as FiveM's baseevents": ["fxmanifest.lua", "client.lua", "server.lua"];
    "playernames", false, "Names over players drawn by a script, so you can restyle them": ["fxmanifest.lua", "client.lua", "server.lua"];
    "interiors", false, "Loads interiors from your own lists (brings no map data)": ["fxmanifest.lua", "server.lua"];
    "clothing-table", false, "Your list of what FiveM's clothing numbers stand for in GTA VI, and /outfit": ["fxmanifest.lua", "clothing.lua", "client.lua"];
    "skinchanger", false, "Lets ESX logins finish: stands in for ESX's skinchanger, with clothes from clothing-table": ["fxmanifest.lua", "client.lua", "server.lua"];
    "hardcap", false, "Refuses players when the server is full instead of queueing them": ["fxmanifest.lua", "server.lua"];
}

const FREEROAM_FILES: Text =
    &[("fxmanifest.lua", include_str!("../templates/freeroam/fxmanifest.lua")), ("server.lua", include_str!("../templates/freeroam/server.lua"))];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Template {
    /// Leaves game types alone.
    #[default]
    Empty,
    /// Adds [`FREEROAM_FILES`] and shares traffic and people between players.
    FreeRoam,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Password {
    #[default]
    Keep,
    None,
    New(String),
}

/// What the operator chose.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answers {
    pub name: String,
    pub description: String,
    pub password: Password,
    pub max_players: u8,
    /// "local", "private" or "public".
    pub lobby: String,
    pub directory: String,
    pub stock: BTreeSet<String>,
    pub template: Template,
}

/// How the server is set up now, for filling in the wizard.
#[derive(Clone, Debug, Default)]
pub struct Current {
    /// No startup file and no resources folder: nobody set this server up yet.
    pub fresh: bool,
    pub answers: Answers,
    pub has_password: bool,
    /// Fingerprints of the config and the startup file.
    pub base: String,
}

/// A startup file's command on this line, if it isn't a comment. `sv_hostname "x"` is `set sv_hostname "x"`.
fn command(line: &str) -> Option<(String, Vec<String>)> {
    let l = line.trim_start_matches('\u{feff}').trim();
    if l.starts_with('#') || l.starts_with("//") {
        return None;
    }
    let mut words = crate::console::tokenize(crate::console::without_comment(l)).ok()?;
    if words.len() == 2 && crate::console::is_setting(&words[0]) {
        words.insert(0, "set".into());
    }
    let mut words = words.into_iter();
    Some((words.next()?.to_ascii_lowercase(), words.collect()))
}

/// The resource (or `[category]`) this line starts.
fn starts(line: &str) -> Option<String> {
    command(line).filter(|(c, a)| ["ensure", "start"].contains(&c.as_str()) && a.len() == 1).map(|(_, mut a)| a.remove(0))
}

/// The last value a `set` line gives `convar`.
fn convar(text: &str, name: &str) -> Option<String> {
    text.lines()
        .filter_map(command)
        .filter(|(c, a)| crate::convar::Kind::from_command(c).is_some() && a.len() == 2 && a[0].eq_ignore_ascii_case(name))
        .map(|(_, mut a)| a.remove(1))
        .last()
}

/// Changes every `set` line of `convar`. Files without one stay as they are: the config decides then.
fn set_convar(text: &str, name: &str, value: &str) -> String {
    let value = value.replace('"', "'"); // the console has no way to write a quote inside quotes
    text.split_inclusive('\n')
        .map(|line| match command(line) {
            Some((c, a)) if crate::convar::Kind::from_command(&c).is_some() && a.len() == 2 && a[0].eq_ignore_ascii_case(name) => {
                let kept = crate::console::without_comment(line);
                let comment = if kept.len() < line.len() { format!(" {}", line[kept.len()..].trim_end()) } else { String::new() };
                format!("{c} {} \"{value}\"{comment}{}", a[0], line_end(line))
            }
            _ => line.to_string(),
        })
        .collect()
}

fn line_end(line: &str) -> &str {
    &line[line.trim_end_matches(['\r', '\n']).len()..]
}

const CATEGORY: &str = "[sixm]";

fn started(text: &str) -> BTreeSet<String> {
    let all: BTreeSet<String> = text.lines().filter_map(starts).collect();
    STOCK.iter().map(|s| s.name.to_string()).chain([FREEROAM.to_string()]).filter(|n| all.contains(n) || (n != FREEROAM && all.contains(CATEGORY))).collect()
}

/// `text` starting exactly the `wanted` ones of [`STOCK`]. Lines of others are commented out, not deleted, and new
/// ones go where the start order wants them.
fn ensure_stock(text: &str, wanted: &BTreeSet<String>) -> String {
    let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let known = |n: &str| STOCK.iter().position(|s| s.name == n);
    let mut lines: Vec<String> = Vec::new();
    let mut have: BTreeSet<usize> = BTreeSet::new();
    for line in text.split_inclusive('\n') {
        match starts(line) {
            // `ensure [sixm]` starts all of them: written out, so single ones can be left out.
            Some(n) if n == CATEGORY => {
                for (i, s) in STOCK.iter().enumerate().filter(|(_, s)| wanted.contains(s.name)) {
                    if have.insert(i) {
                        lines.push(format!("ensure {}{end}", s.name));
                    }
                }
            }
            Some(n) if known(&n).is_some() => {
                if wanted.contains(&n) {
                    have.insert(known(&n).unwrap());
                    lines.push(line.to_string());
                } else {
                    lines.push(format!("# {}", line.trim_start()));
                }
            }
            _ => lines.push(line.to_string()),
        }
    }
    if let Some(l) = lines.last_mut().filter(|l| !l.ends_with('\n')) {
        l.push_str(end);
    }
    for (i, s) in STOCK.iter().enumerate().filter(|(_, s)| wanted.contains(s.name)) {
        if !have.insert(i) {
            continue;
        }
        let new = format!("ensure {}{end}", s.name);
        // A line that was commented out earlier comes back where it was.
        if let Some(at) = lines.iter().position(|l| l.trim_start_matches(['#', ' ']).trim_end() == format!("ensure {}", s.name)) {
            lines[at] = new;
            continue;
        }
        let place = |l: &String| starts(l).as_deref().and_then(known);
        let after = lines.iter().rposition(|l| place(l).is_some_and(|k| k < i));
        let before = lines.iter().position(|l| starts(l).is_some());
        let at = after.map(|a| a + 1).or(before).unwrap_or(lines.len());
        lines.insert(at, new);
    }
    lines.concat()
}

const NEW_CFG_HEAD: &str = "\
# server.cfg: console commands the server runs when it starts (docs/sixm/console.md).
# The name, password and player limit are in sixm-server.toml.

# SixM's stock resources. Keep them in this order.
";
const NEW_CFG_TAIL: &str = "
# Your own resources go below, one \"ensure <name>\" line each.
";

/// Everything one run of the wizard would do.
#[derive(Clone, Debug)]
pub struct Plan {
    pub config: Review,
    pub startup: Review,
    /// The startup file's name, and whether it is new.
    pub startup_name: String,
    pub startup_new: bool,
    /// New resources, as `resources/[sixm]/chat`.
    pub adds: Vec<String>,
    /// Where each new resource goes, and its files.
    new: Vec<(PathBuf, Text)>,
    bases: (String, String),
    startup_path: PathBuf,
}

impl Plan {
    pub fn ok(&self) -> bool {
        self.config.findings.ok() && self.startup.findings.ok()
    }
}

fn config_text(files: &Files) -> Result<String, String> {
    let text = files.read(Which::Config)?;
    Config::parse(&text).map_err(|e| format!("the config has a mistake in line {}: fix it on the Settings page first", e.line))?;
    Ok(text)
}

fn startup_file(files: &Files, config: &str) -> Result<(PathBuf, String), String> {
    if get(config, "server_cfg").is_some_and(|n| !n.is_empty()) {
        return Ok((files.path(Which::Startup)?, files.read(Which::Startup)?));
    }
    // One that is already there is kept and changed, not replaced.
    let path = files.dir.join("server.cfg");
    let text = match fs::read_to_string(&path) {
        Ok(t) if t.len() <= settings::MAX_BYTES => t,
        Ok(_) => return Err("server.cfg is too large to change here".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("can't read server.cfg: {e}")),
    };
    Ok((path, text))
}

fn base(config: &str, startup: &str) -> String {
    fingerprint(&format!("{}{}", fingerprint(config), fingerprint(startup)))
}

pub fn current(files: &Files) -> Result<Current, String> {
    let text = config_text(files)?;
    let c = Config::parse(&text).unwrap_or_default();
    let (_, cfg) = startup_file(files, &text)?;
    let fresh = c.server_cfg.is_empty() && c.resources.is_empty();
    let on = started(&cfg);
    let answers = Answers {
        name: convar(&cfg, "sv_hostname").unwrap_or(c.name),
        description: c.description,
        password: Password::Keep,
        max_players: convar(&cfg, "sv_maxClients").and_then(|v| v.parse().ok()).unwrap_or(c.max_players),
        lobby: get(&text, "lobby").unwrap_or_else(|| "local".into()),
        directory: c.directory,
        stock: STOCK.iter().filter(|s| if fresh { s.usual } else { on.contains(s.name) }).map(|s| s.name.to_string()).collect(),
        template: if fresh || on.contains(FREEROAM) { Template::FreeRoam } else { Template::Empty },
    };
    Ok(Current { fresh, answers, has_password: !c.password.is_empty(), base: base(&text, &cfg) })
}

/// Problems with the answers themselves.
fn check_answers(a: &Answers) -> Result<(), String> {
    if info::clean(&a.name, info::MAX_SERVER_NAME).is_empty() {
        return Err("give the server a name".into());
    }
    if !(1..=MAX_PLAYERS).contains(&a.max_players) {
        return Err(format!("the player limit is 1 to {MAX_PLAYERS}"));
    }
    if let Password::New(p) = &a.password {
        if p.is_empty() || p.len() > 128 || p.chars().any(char::is_control) {
            return Err("a server password is 1 to 128 characters on one line".into());
        }
    }
    if !["local", "private", "public"].contains(&a.lobby.as_str()) {
        return Err("listing must be local, private or public".into());
    }
    if a.lobby != "local" && a.directory.trim().is_empty() {
        return Err("a private or public server needs the address of a server directory (host:port)".into());
    }
    if let Some(n) = a.stock.iter().find(|n| !STOCK.iter().any(|s| s.name == **n)) {
        return Err(format!("{:?} is not a stock resource", n.chars().take(40).collect::<String>()));
    }
    Ok(())
}

/// Plans what `a` asks for, over the files with fingerprint `from` ([`Current::base`]).
pub fn plan(files: &Files, a: &Answers, from: &str) -> Result<Plan, Refused> {
    check_answers(a)?;
    let old_config = config_text(files)?;
    let old = Config::parse(&old_config).unwrap_or_default();
    let (startup_path, old_cfg) = startup_file(files, &old_config)?;
    if base(&old_config, &old_cfg) != from {
        return Err(Refused::Changed);
    }
    let name = info::clean(&a.name, info::MAX_SERVER_NAME);

    let mut config = old_config.clone();
    // An answer that says what the config already does adds no line.
    let mut put = |key: &str, value: String, is_so: bool| {
        if !is_so {
            config = set(&config, key, &value);
        }
    };
    put("name", quote(&name), old.name == name);
    let about = info::clean(&a.description, info::MAX_DESCRIPTION);
    put("description", quote(&about), old.description == about);
    match &a.password {
        Password::Keep => {}
        Password::None => put("password", quote(""), old.password.is_empty()),
        Password::New(p) => put("password", quote(p), old.password == *p),
    }
    put("max_players", a.max_players.to_string(), old.max_players == a.max_players);
    let lobby = get(&old_config, "lobby").unwrap_or_else(|| "local".into());
    put("lobby", quote(&a.lobby), lobby == a.lobby);
    put("directory", quote(a.directory.trim()), old.directory == a.directory.trim());
    let resources = if old.resources.is_empty() { "resources".to_string() } else { old.resources.clone() };
    put("resources", quote(&resources), !old.resources.is_empty());
    put("server_cfg", quote("server.cfg"), !old.server_cfg.is_empty());
    // An explicit `ambient = false` is somebody's choice.
    put("ambient", "true".into(), a.template == Template::Empty || get(&old_config, "ambient").is_some());

    let startup_new = old_cfg.is_empty();
    let mut cfg = if startup_new {
        let lines: String = STOCK.iter().filter(|s| a.stock.contains(s.name)).map(|s| format!("ensure {}\n", s.name)).collect();
        format!("{NEW_CFG_HEAD}{lines}{NEW_CFG_TAIL}")
    } else {
        ensure_stock(&old_cfg, &a.stock)
    };
    // These win over the config, so they have to say the same.
    if convar(&cfg, "sv_hostname").is_some_and(|v| v != name) {
        cfg = set_convar(&cfg, "sv_hostname", &name);
    }
    if convar(&cfg, "sv_maxClients").is_some_and(|v| v != a.max_players.to_string()) {
        cfg = set_convar(&cfg, "sv_maxClients", &a.max_players.to_string());
    }
    if a.template == Template::FreeRoam && !started(&cfg).contains(FREEROAM) {
        if !cfg.ends_with('\n') {
            cfg.push('\n');
        }
        cfg.push_str(if cfg.contains("\r\n") { "ensure freeroam\r\n" } else { "ensure freeroam\n" });
    }

    let root = files.dir.join(&resources);
    let found = Manager::new(&root, NoRuntime);
    let has = |n: &str| found.discovery().resources.iter().any(|r| r.name == n);
    let mut add: Vec<(&str, PathBuf, Text)> =
        STOCK.iter().filter(|s| a.stock.contains(s.name) && !has(s.name)).map(|s| (s.name, Path::new(CATEGORY).join(s.name), s.files)).collect();
    if a.template == Template::FreeRoam && !has(FREEROAM) {
        add.push((FREEROAM, PathBuf::from(FREEROAM), FREEROAM_FILES));
    }
    if let Some((_, at, _)) = add.iter().find(|(_, at, _)| fs::symlink_metadata(root.join(at)).is_ok()) {
        // Something is there that is no working resource: not ours to overwrite.
        return Err(Refused::Other(format!("{resources}/{} is already there but isn't a resource: move it away first", at.display())));
    }
    let planned: Vec<String> = add.iter().map(|(n, ..)| n.to_string()).collect();

    let mut review = files.review_text(Which::Config, &old_config, config.clone());
    // The startup file and folder this plan makes are missing now, which is no mistake.
    if !startup_path.is_file() {
        review.findings.errors.retain(|(_, e)| !e.starts_with("server_cfg: there is no file"));
    }
    if !planned.is_empty() {
        review.findings.warnings.retain(|(_, w)| !w.starts_with("resources: there is no folder"));
    }
    let mut startup = files.review_text(Which::Startup, &old_cfg, cfg.clone());
    startup.findings = files.check_startup(&cfg, &config, &planned);
    Ok(Plan {
        config: review,
        startup,
        startup_name: startup_path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        startup_new,
        adds: add.iter().map(|(_, at, _)| format!("{resources}/{}", at.display()).replace('\\', "/")).collect(),
        new: add.iter().map(|(_, at, list)| (root.join(at), *list)).collect(),
        bases: (fingerprint(&old_config), fingerprint(&old_cfg)),
        startup_path,
    })
}

/// Carries out a plan. The config comes last: if anything before it fails, the server still starts as it did.
pub fn apply(files: &Files, p: &Plan) -> Result<(), Refused> {
    if !p.ok() {
        return Err(Refused::Other("fix the mistakes first".into()));
    }
    // Each resource is written beside the others and moved in whole.
    let part = files.dir.join("sixm-setup.part");
    let add = || -> std::io::Result<()> {
        if part.exists() {
            fs::remove_dir_all(&part)?;
        }
        for (i, (to, list)) in p.new.iter().enumerate() {
            let at = part.join(i.to_string());
            for (f, text) in *list {
                let f = at.join(f);
                fs::create_dir_all(f.parent().expect("a file in a resource"))?;
                fs::write(f, text)?;
            }
            fs::create_dir_all(to.parent().expect("a resource in a folder"))?;
            fs::rename(at, to)?;
        }
        if p.new.is_empty() { Ok(()) } else { fs::remove_dir_all(&part) }
    };
    add().map_err(|e| format!("can't add the resources: {e}"))?;
    files.replace(&p.startup_path, &p.bases.1, p.startup.text())?;
    files.replace(&files.config, &p.bases.0, p.config.text())
}

/// `sixm-server --setup`: turns the dashboard on in the config, making the config if there is none. Returns what to
/// say.
pub fn turn_on(config: &Path) -> Result<String, String> {
    let name = config.display();
    let text = match fs::read_to_string(config) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "# sixm-server.toml: this server's settings. Every key is in docs/sixm; the dashboard can change them.\n".into(),
        Err(e) => return Err(format!("can't read {name}: {e}")),
    };
    let c = Config::parse(&text).map_err(|e| e.to_string())?;
    if c.dashboard_port != 0 {
        return Ok(format!("setup: the dashboard is already on in {name}: open http://127.0.0.1:{}/", c.dashboard_port));
    }
    let port = if c.health_port == DASHBOARD_PORT { DASHBOARD_PORT + 1 } else { DASHBOARD_PORT };
    settings::write_atomic(config, &set(&text, "dashboard_port", &port.to_string()), Some(config))?;
    Ok(format!("setup: the dashboard is on in {name}: open http://127.0.0.1:{port}/ and type the setup PIN below"))
}

#[cfg(test)]
mod tests;
