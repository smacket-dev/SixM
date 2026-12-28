//! revived-server: UDP relay and session owner.
//!
//! ```text
//! revived-server [--config revived-server.toml] [--port N] [--bind ADDR] [--password PW] [--ambient] [--record DIR] [--pvp off|opt-in|on|teams]
//! ```
//! With no `--config`, `revived-server.toml` next to the working directory is read if it exists.
//! Logs go to stdout, one line each, prefixed with seconds since start.
//!
//! SixM: console commands on stdin, one per line: `quit`, and every command of the dispatcher in
//! console.rs (resources, ACE, `set`/`setr`/`sets`, convar reads, `exec`; see docs/sixm/console.md).
//! Players run the same commands from chat with `/` when they hold `command.<name>`.
//! SixM v0.5: `status`, `clientkick`, `ban`, `unban`, `banlist` and `allowlist`; bans and the allowlist are kept in
//! `sixm-bans.txt` and `sixm-allowlist.txt` in the working folder (docs/sixm/admin.md).
//! SixM v0.3: with a directory configured, `joincode`, `invite [minutes] [uses]` and `uninvite CODE`
//! (docs/sixm/directory.md); the server's directory key is kept in `sixm-server.key`.
//! SixM v0.6: `quit [reason]` tells players why; `restart_server` and `restart_times` plan restarts with
//! warnings (exit code 3); `health_port` serves /health and /metrics on 127.0.0.1; `dashboard_port` serves the web
//! admin dashboard on 127.0.0.1 (docs/sixm/dashboard.md); `--supervise [--max-failures N]`
//! runs the server as a child, restarting it after planned restarts and crashes (docs/sixm/monitoring.md).
//! With `update_source` set, signed newer builds are installed under `sixm-updates/` and started by the supervisor,
//! which goes back when one crash-loops (`update_server`; docs/sixm/updates.md).
//! Panics and crashes leave redacted reports in `crash-reports/`.

mod config_snapshot;
mod host_layout;
mod kvp_restore;
#[cfg(unix)]
mod offline_file;

use std::net::SocketAddr;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

use revived_net::Socket;
use revived_server::record::{Rec, Recorder};
use revived_server::config::perms::Perms;
use revived_server::console::{Console, Source};
use revived_server::{Config, LogLine, Server, TICK_US};
use revived_server::saved_entities::SavedEntities;
use revived_server::scripting::Scripting;
use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::Manager;

const USAGE: &str = "usage: sixm-server [--supervise [--max-failures N]] [--setup] [--config FILE] [--port N] [--bind ADDR] [--password PW] [--ambient] [--record DIR] [--pvp off|opt-in|on|teams] [+set NAME VALUE] [+exec FILE] [+COMMAND ...]\n       sixm-server --check-config FILE\n       sixm-server --check-config-ace FILE GROUP OBJECT allow|deny\n       sixm-server --check-host-layout CONFIG WORKDIR\n       sixm-server --snapshot-config FILE NEW_DIR\n       sixm-server --restore-config FILE NEW_DIR\n       sixm-server --restore-resource-kvp RESOURCE COLD_FILE NEW_DIR\n       sixm-server --version\n       sixm-server --make-update-key NEW_FILE\n       sixm-server --sign-update KEY_FILE DIR VERSION PLATFORM=ARCHIVE... [--valid-days N] [--revoke VERSION]..."; // SixM: name

static STOP: AtomicBool = AtomicBool::new(false);
/// SixM v0.6: what `quit <reason>` said, told to players as they are let go.
static QUIT_REASON: Mutex<String> = Mutex::new(String::new());
/// SixM v0.6: set by the supervisor for the server it runs.
const SUPERVISED_ENV: &str = "SIXM_SUPERVISED";

#[cfg(target_os = "linux")]
static DIRECT_TERM: AtomicBool = AtomicBool::new(false);

#[cfg(target_os = "linux")]
extern "C" fn note_direct_sigterm(_: libc::c_int) {
    // AtomicBool is lock-free on supported targets. Do not log, lock or shut down here.
    DIRECT_TERM.store(true, Ordering::Relaxed);
}

#[cfg(target_os = "linux")]
fn install_direct_sigterm() -> bool {
    // SAFETY: Linux sigaction can be initialized with a zeroed restorer and flags.
    // The mask is initialized before installation and the C-ABI callback lives for the
    // process and only stores to a lock-free atomic. No previous action is requested.
    unsafe {
        let mut action: libc::sigaction = std::mem::zeroed();
        action.sa_sigaction = note_direct_sigterm as *const () as libc::sighandler_t;
        action.sa_flags = libc::SA_RESTART;
        libc::sigemptyset(&mut action.sa_mask) == 0
            && libc::sigaction(libc::SIGTERM, &action, std::ptr::null_mut()) == 0
    }
}

#[inline]
fn direct_term_requested() -> bool {
    #[cfg(target_os = "linux")]
    { DIRECT_TERM.load(Ordering::Relaxed) }
    #[cfg(not(target_os = "linux"))]
    { false }
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn version() -> [u16; 3] {
    let v: Vec<u16> = env!("CARGO_PKG_VERSION").split('.').map(|x| x.parse().unwrap_or(0)).collect();
    [v[0], v[1], v[2]]
}

/// Names the file the owner passed, which needn't be sixm-server.toml.
fn config_error(file: &str, e: &revived_server::config::ConfigError) -> String {
    format!("{file} line {}: {}", e.line, e.msg)
}

/// What to change when the game port can't be opened.
fn bind_hint(e: &std::io::Error, port: u16) -> String {
    use std::io::ErrorKind::{AddrInUse, AddrNotAvailable, PermissionDenied};
    match e.kind() {
        AddrInUse => format!("another program, maybe another SixM server, uses port {port}: stop it or change port"),
        AddrNotAvailable => "this computer doesn't have that address: set bind = \"0.0.0.0\" to listen on all of its addresses".into(),
        PermissionDenied if port > 1023 => format!("Windows or another program keeps port {port} for itself: change port, for example to 7777"),
        PermissionDenied => format!("this account may not use port {port}: pick one above 1023, such as 7777"),
        _ => "check bind and port in the configuration; bind = \"0.0.0.0\" listens on every address".into(),
    }
}

fn load_discovered_config() -> Result<Config, String> {
    use std::io::ErrorKind::NotFound;

    for name in ["sixm-server.toml", "revived-server.toml"] {
        match std::fs::read_to_string(name) {
            Ok(text) => return Config::parse(&text).map_err(|e| config_error(name, &e)),
            Err(e) if e.kind() == NotFound
                && std::fs::symlink_metadata(name).is_err_and(|e| e.kind() == NotFound) =>
            {
                // A dangling link still names a config. Only a missing directory
                // entry permits trying an older config or using defaults.
            }
            Err(_) => return Err(format!("{name}: could not read configuration as UTF-8")),
        }
    }
    Ok(Config::default())
}

fn load_config(args: &[String]) -> Result<Config, String> {
    let mut path = None;
    let mut over: Vec<(&str, &str)> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let val = || args.get(i + 1).map(|s| s.as_str()).ok_or(format!("{flag} needs a value\n{USAGE}"));
        match flag {
            "--config" => path = Some(val()?.to_string()),
            // B99: switch ambient sync on (takes no value).
            "--ambient" => {
                over.push((flag, "true"));
                i += 1;
                continue;
            }
            "--port" | "--bind" | "--password" | "--record" | "--pvp" => over.push((flag, val()?)),
            "-h" | "--help" => return Err(USAGE.into()),
            _ => return Err(format!("unknown argument {flag:?}\n{USAGE}")),
        }
        i += 2;
    }
    let mut cfg = match &path {
        Some(p) => {
            let text = std::fs::read_to_string(p).map_err(|e| format!("can't read {p}: {e}"))?;
            Config::parse(&text).map_err(|e| config_error(p, &e))?
        }
        None => load_discovered_config()?,
    };
    for (flag, v) in over {
        match flag {
            "--port" => cfg.port = v.parse().map_err(|_| format!("--port: {v:?} is not a port"))?,
            "--bind" => cfg.bind = v.to_string(),
            "--password" => cfg.password = v.to_string(),
            "--record" => cfg.record = v.to_string(),
            "--pvp" => cfg.pvp = revived_server::pvp::Rule::parse(v).ok_or(format!("--pvp: {v:?} is not off, opt-in, on or teams"))?,
            "--ambient" => cfg.ambient = true,
            _ => unreachable!(),
        }
    }
    Ok(cfg)
}

/// The config the server reads: `--config`, or the one found in the working folder.
fn config_path(args: &[String]) -> std::path::PathBuf {
    if let Some(p) = args.iter().rposition(|a| a == "--config").and_then(|i| args.get(i + 1)) {
        return p.into();
    }
    let old = std::path::Path::new("revived-server.toml");
    let new = std::path::Path::new("sixm-server.toml");
    if !new.exists() && old.exists() { old.into() } else { new.into() }
}

/// SixM v0.6: puts a restore that waits for this start in place (docs/sixm/backups.md). `Err`: the server must not start.
fn finish_restore(config: &std::path::Path) -> Result<Option<revived_server::backup::Last>, String> {
    use revived_server::backup::{restore, Sources};
    use revived_server::dashboard::audit::{Audit, Outcome, AUDIT_FILE};
    let src = Sources { dir: ".".into(), config: config.into() };
    let set = std::fs::read_to_string(config).ok().and_then(|t| Config::parse(&t).ok()).map(|c| c.backup).unwrap_or_default();
    let Some(done) = restore::apply_pending(&src, &set, unix_now()) else { return Ok(None) };
    let last = done.last;
    println!("backups: {}", last.text);
    last.notes.iter().for_each(|n| println!("backups: {n}"));
    let outcome = if last.ok { Outcome::Ok } else { Outcome::Failed };
    Audit::new(Some(AUDIT_FILE.into())).record(unix_now(), &done.by, "backup.restored", outcome, &last.text);
    if done.stuck { Err(last.text) } else { Ok(Some(last)) }
}

fn check_config(args: &[std::ffi::OsString]) -> ExitCode {
    let [flag, file] = args else {
        eprintln!("usage: sixm-server --check-config FILE (no other options)");
        return ExitCode::from(2);
    };
    if flag != "--check-config" || file == "--check-config" {
        eprintln!("usage: sixm-server --check-config FILE (no other options)");
        return ExitCode::from(2);
    }
    let Ok(source) = std::fs::read_to_string(file) else {
        eprintln!("configuration file could not be read as UTF-8");
        return ExitCode::from(2);
    };
    match Config::parse(&source) {
        Ok(_) => {
            println!("configuration file passed static checks");
            ExitCode::SUCCESS
        }
        Err(e) => {
            // Parser messages may quote a field value. Keep only the line number.
            eprintln!("configuration file is invalid at line {}", e.line);
            ExitCode::from(2)
        }
    }
}

/// Assert a config-only decision for one hypothetical group, with no live player or dispatcher.
fn check_config_ace(args: &[std::ffi::OsString]) -> ExitCode {
    use revived_server::config::perms::ace::valid_principal;
    use std::io::Read;

    const USAGE: &str = "usage: sixm-server --check-config-ace FILE group.NAME OBJECT allow|deny (no other options)";
    const CONFIG_LIMIT: u64 = 64 * 1024;
    let usage = || {
        eprintln!("{USAGE}");
        ExitCode::from(2)
    };
    let [flag, file, group, object, expected] = args else { return usage(); };
    if flag != "--check-config-ace" || file.is_empty() || file.to_str().is_some_and(|s| s.starts_with("--")) {
        return usage();
    }
    let Some(group) = group.to_str().filter(|g| g.starts_with("group.") && valid_principal(g)) else { return usage(); };
    // Principals and objects share the existing ACE dotted-token grammar.
    let Some(object) = object.to_str().filter(|o| valid_principal(o)) else { return usage(); };
    let allow = match expected.to_str() {
        Some("allow") => true,
        Some("deny") => false,
        _ => return usage(),
    };
    let invalid_file = || {
        eprintln!("configuration must be one readable regular UTF-8 file of at most 64 KiB");
        ExitCode::from(2)
    };
    if !std::fs::symlink_metadata(file).is_ok_and(|m| m.is_file() && m.len() <= CONFIG_LIMIT) {
        return invalid_file();
    }
    let mut open = std::fs::OpenOptions::new();
    open.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        open.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let Ok(file) = open.open(file) else { return invalid_file(); };
    if !file.metadata().is_ok_and(|m| m.is_file() && m.len() <= CONFIG_LIMIT) {
        return invalid_file();
    }
    let mut source = Vec::new();
    if file.take(CONFIG_LIMIT + 1).read_to_end(&mut source).is_err() || source.len() as u64 > CONFIG_LIMIT {
        return invalid_file();
    }
    let Ok(source) = std::str::from_utf8(&source) else { return invalid_file(); };
    let invalid_config = || {
        // Parsing and ACL-construction errors may include config values.
        eprintln!("configuration did not pass static ACE checks");
        ExitCode::from(2)
    };
    let Ok(cfg) = Config::parse(source) else { return invalid_config(); };
    let Ok(acl) = cfg.roles.acl() else { return invalid_config(); };

    if acl.allowed(&[group], object) == allow {
        println!("static group ACE expectation matched");
        ExitCode::SUCCESS
    } else {
        eprintln!("static group ACE expectation did not match");
        ExitCode::from(1)
    }
}

/// SixM v0.6: `--make-update-key` and `--sign-update`, for whoever publishes server builds (docs/sixm/updates.md).
fn update_tool(args: &[std::ffi::OsString]) -> ExitCode {
    use revived_server::update::{sign, Build, MANIFEST, VALID_DAYS};
    let words: Option<Vec<&str>> = args.iter().map(|a| a.to_str()).collect();
    let done = match words.as_deref() {
        Some(["--make-update-key", file]) if !file.starts_with("--") => sign::make_key(file.as_ref())
            .map(|public| format!("Key written to {file}: keep it private and backed up. Servers need:\nupdate_key = \"{public}\"")),
        Some(["--sign-update", key, dir, version, rest @ ..]) if !rest.is_empty() => (|| {
            let build = |v: &str| Build::parse(v).ok_or_else(|| "a version must look like 0.0.92-sixm.3".to_string());
            let mut terms = sign::Terms { now: unix_now(), valid_days: VALID_DAYS, revoked: Vec::new() };
            let (mut archives, mut rest) = (Vec::new(), rest.iter());
            while let Some(&word) = rest.next() {
                let mut value = || rest.next().copied().ok_or_else(|| format!("{word} needs a value"));
                match word {
                    "--valid-days" => terms.valid_days = value()?.parse().map_err(|_| "--valid-days needs a number")?,
                    "--revoke" => terms.revoked.push(build(value()?)?),
                    _ => {
                        let (p, f) = word.split_once('=').ok_or("archives are written as linux-x86_64=FILE.zip")?;
                        archives.push((p.to_string(), f.to_string()));
                    }
                }
            }
            if archives.is_empty() {
                return Err("name at least one archive".into());
            }
            sign::publish(key.as_ref(), dir.as_ref(), build(version)?, &archives, terms)
                .map(|m| format!("Signed {MANIFEST} for {}, good for {} days.", m.version, (m.expires - m.issued) / 86_400))
        })(),
        _ => Err("usage: sixm-server --make-update-key NEW_FILE\n       sixm-server --sign-update KEY_FILE DIR VERSION PLATFORM=ARCHIVE... [--valid-days N] [--revoke VERSION]...".into()),
    };
    match done {
        Ok(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}

/// SixM: starts UPnP port mapping and the relay link the config asks for. Returns the mapper and the relay's host
/// as configured (for the address players see).
fn start_hosting(cfg: &Config, sock: &mut Socket, log: &impl Fn(String)) -> (Option<revived_server::portmap::PortMapper>, String) {
    use revived_server::portmap::{Options, PortMapper, Proto};
    let upnp = cfg.upnp.then(|| {
        let protos = if cfg.assets { vec![Proto::Udp, Proto::Tcp] } else { vec![Proto::Udp] };
        log(format!("upnp: asking the router to forward {} {}", if cfg.assets { "udp and tcp" } else { "udp" }, cfg.port));
        PortMapper::start(Options::default(), cfg.port, protos)
    });
    // Testing only: behave as if behind a home router, to try hole punching and the relay on one PC.
    match std::env::var("SIXM_TEST_NAT").as_deref() {
        Ok("restricted") => sock.emulate_nat(revived_net::NatMode::Restricted),
        Ok("symmetric") => sock.emulate_nat(revived_net::NatMode::Symmetric),
        _ => {}
    }
    if std::env::var_os("SIXM_TEST_NAT").is_some() {
        log("WARNING: SIXM_TEST_NAT is set: unsolicited datagrams are dropped as a home router would (testing only)".into());
    }
    let host = cfg.relay.rsplit_once(':').map(|(h, _)| h.trim_start_matches('[').trim_end_matches(']').to_string()).unwrap_or_default();
    if cfg.relay.is_empty() {
        return (upnp, host);
    }
    let family_v4 = sock.local_addr().map(|a| a.is_ipv4()).unwrap_or(true);
    use std::net::ToSocketAddrs;
    match cfg.relay.to_socket_addrs().map(|mut a| a.find(|a| a.is_ipv4() == family_v4)) {
        Ok(Some(addr)) => {
            let secret = (!cfg.relay_secret.is_empty()).then(|| cfg.relay_secret.as_bytes().to_vec());
            log(format!("relay: registering with {} ({addr}){}", cfg.relay, if secret.is_some() { " with relay_secret" } else { "" }));
            sock.set_relay(revived_net::relay::link::Link::new(addr, secret));
        }
        Ok(None) => log(format!("relay: {} has no address of this socket's family; running without the relay", cfg.relay)),
        Err(e) => log(format!("relay: can't look up {} ({e}); running without the relay", cfg.relay)),
    }
    (upnp, host)
}

/// SixM: a relay link note as a log line.
fn relay_note(n: &revived_net::relay::link::Note, host: &str) -> String {
    use revived_net::relay::link::Note;
    match n {
        Note::Registered { public_port, seen } => {
            format!("relay: registered; players can join through {host}:{public_port} (the relay sees this server as {seen})")
        }
        Note::Denied { text, .. } => format!("relay: refused: {text}; trying again in 30 s"),
        Note::Lost => "relay: no answer for 20 s; registering again".into(),
        Note::Punch(p) => format!("relay: {p} is trying a direct path; opening the router towards it"),
    }
}

fn main() -> ExitCode {
    // These are standalone modes; reject combinations before supervisor or startup.
    let raw: Vec<_> = std::env::args_os().skip(1).collect();
    let mut scan = raw.iter();
    while let Some(arg) = scan.next() {
        match arg.to_str() {
            Some("--check-config") => return check_config(&raw),
            Some("--check-config-ace") => return check_config_ace(&raw),
            Some("--check-host-layout") => return host_layout::run(&raw),
            Some("--snapshot-config" | "--restore-config") => return config_snapshot::run(&raw),
            Some("--restore-resource-kvp") => return kvp_restore::run(&raw),
            // SixM v0.6: updates try a new build out with this before using it.
            Some("--version") => {
                println!("{}", revived_server::update::store::version_line());
                return ExitCode::SUCCESS;
            }
            Some("--make-update-key" | "--sign-update") => return update_tool(&raw),
            Some("--config" | "--port" | "--bind" | "--password" | "--record" | "--pvp" | "--max-failures") => {
                scan.next();
            }
            _ => {}
        }
    }
    // SixM v0.4: `+set name value`, `+exec file` and other commands, as FiveM's server takes them.
    let (mut args, commands) = match revived_server::console::split_command_line(std::env::args().skip(1).collect()) {
        Ok(split) => split,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    // SixM v0.6: `--setup` turns the dashboard on in the config, then the server starts as usual.
    if args.iter().any(|a| a == "--setup") {
        args.retain(|a| a != "--setup");
        match revived_server::setup::turn_on(&config_path(&args)) {
            Ok(said) => println!("{said}"),
            Err(e) => {
                eprintln!("{e}");
                return ExitCode::from(2);
            }
        }
    }
    // SixM v0.6: the supervisor runs the server as its child and does nothing else.
    if args.iter().any(|a| a == "--supervise") {
        return supervise(args, commands);
    }
    revived_server::crash::install_panic_hook(revived_server::crash::DIR.into(), Instant::now());
    // SixM v0.6: a restore from the dashboard goes in before anything is read. Held until the server stops, so a
    // second server started here by mistake doesn't swap files under this one.
    let config_file = config_path(&args);
    let here = std::path::Path::new(".");
    use revived_server::backup::restore;
    let mut folder_lock = restore::any_left(here).then(|| restore::lock(here));
    let restored = match &folder_lock {
        None => None,
        Some(Some(_)) => match finish_restore(&config_file) {
            Ok(r) => r,
            Err(_) => return ExitCode::from(2),
        },
        Some(None) => {
            eprintln!("another server already runs in this folder; a waiting restore is left to that one");
            None
        }
    };
    let mut cfg = match load_config(&args) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    // Only once the config is good, so a start that fails leaves no new file.
    folder_lock.get_or_insert_with(|| restore::lock(here));
    // SixM v0.6: the config and server.cfg as this start read them, for the dashboard's Settings page.
    let files = revived_server::settings::Files::new(
        ".",
        &config_file,
        args.iter().filter(|a| ["--port", "--bind", "--password", "--record", "--pvp", "--ambient"].contains(&a.as_str())).cloned().collect(),
        std::env::var_os(SUPERVISED_ENV).is_some(),
    );
    let backup_settings = cfg.backup;
    // SixM v0.3: the scope players' identifiers on this server are derived under. Kept in a file so they survive
    // restarts; losing it gives every player a new `sixm:` identifier here.
    if cfg.identity_scope.is_none() {
        match load_or_create_scope(std::path::Path::new(SCOPE_FILE)) {
            Ok(s) => cfg.identity_scope = Some(s),
            Err(e) => {
                eprintln!("{SCOPE_FILE}: {e} (set identity_scope in the config, or fix or remove the file)");
                return ExitCode::from(2);
            }
        }
    }
    // SixM (protocol 27): the key players know this server by. Without it nobody could tell it from an impostor, so it
    // doesn't start.
    let (server_id, key_warning) = match revived_server::directory::load_key() {
        Ok(k) => k,
        Err(e) => {
            eprintln!("{}: {e} (restore it from your backup, or remove it for a new key)", revived_server::directory::KEY_FILE);
            return ExitCode::from(2);
        }
    };
    let addr = format!("{}:{}", cfg.bind, cfg.port);
    let mut sock = match Socket::bind(&addr) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("can't listen on udp {addr}: {e}\n{}", bind_hint(&e, cfg.port));
            return ExitCode::from(1);
        }
    };
    sock.serve(server_id.clone(), &cfg.files_address);
    let files_address = cfg.files_address.clone();
    // SixM v0.6: cfg goes to the server below; the schedule and endpoint settings stay here.
    let (health_port, http_handlers, mut restarts) =
        (cfg.health_port, cfg.http_handlers, revived_server::restart::Restarts::new(cfg.restart_times.clone(), &cfg.restart_warnings));
    let dashboard_port = cfg.dashboard_port;
    let update_settings = cfg.update.clone();
    let start = Instant::now();
    let now_us = || start.elapsed().as_micros() as u64;
    // SixM v0.6: what the dashboard shows, its live console included (kept only when the dashboard is on).
    let view: revived_server::dashboard::SharedView = Default::default();
    let log_view = (dashboard_port != 0).then(|| view.clone());
    let log = move |msg: String| {
        let line = format!("[{:9.3}] {msg}", start.elapsed().as_secs_f64());
        println!("{line}");
        if let Some(Ok(mut v)) = log_view.as_ref().map(|v| v.lock()) {
            v.push_console(line);
        }
    };
    // SixM: resources are scanned and server.cfg runs before anyone can join; it may set sv_maxClients.
    let mut saved = SavedEntities::default();
    let mut console = match boot_console(&mut cfg, &commands, &mut saved, &log) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    if cfg.required_status(|name| console.resources.as_ref().is_some_and(|m| m.is_running(name))) == Some(false) {
        let failure = if cfg.required_resources.is_empty() {
            "required_resource is not running"
        } else {
            "not all required_resources are running"
        };
        eprintln!("startup check failed: {failure} after server.cfg");
        return ExitCode::from(2);
    }
    // Offline modes return earlier. The supervisor passes its own SIGTERM on to its child.
    #[cfg(target_os = "linux")]
    if !install_direct_sigterm() {
        log("WARNING: could not enable graceful SIGTERM for this server".into());
    }
    log(format!(
        "sixm-server {} listening on udp {} (proto {}, max {} players, password {}, build check {})", // SixM: name
        env!("CARGO_PKG_VERSION"),
        sock.local_addr().map(|a| a.to_string()).unwrap_or(addr),
        revived_net::proto::PROTO,
        cfg.max_players,
        if cfg.password.is_empty() { "off" } else { "on" },
        if cfg.exe_sha256.is_some() { "on" } else { "off" },
    ));
    key_warning.into_iter().for_each(&log);
    log(format!(
        "server key {} (docs/sixm/server-identity.md: players are warned if it changes; back up {})",
        revived_net::proto::fingerprint(&server_id.server_key()),
        revived_server::directory::KEY_FILE
    ));
    let stdin = stdin_console();
    // SixM: easy hosting (docs/sixm/hosting.md): the router forwards the port, and/or a relay carries players.
    let (mut upnp, relay_host) = start_hosting(&cfg, &mut sock, &log);
    let mut next_relay_poll = 0u64;
    // SixM v0.3: opt-in directory registration (docs/sixm/directory.md).
    let mut directory = match revived_server::directory::wanted(&cfg.directory, cfg.lobby) {
        None => {
            if !cfg.directory.is_empty() {
                log(format!("directory: {} not contacted: lobby is \"local\" (set \"public\" to be listed, \"private\" for a join code)", cfg.directory));
            } else if cfg.lobby != 0 {
                log("directory: this server is not listed and has no join code: lobby needs directory = \"host:port\" too".into());
            }
            None
        }
        Some(listed) => {
            match revived_server::directory::Link::start(cfg.directory.clone(), server_id.clone(), listed) {
                Ok(l) => Some(l),
                Err(e) => {
                    eprintln!("directory: {e} (set directory = \"\" to run without one)");
                    return ExitCode::from(2);
                }
            }
        }
    };
    let directory_port = cfg.port;
    let mut next_beat = 0u64;
    // SixM v0.6: the local-only health endpoint.
    // SixM v0.4: with http_handlers, it also serves resources' SetHttpHandler under /<resource>/.
    let (http_tx, http_rx) = match (health_port, http_handlers) {
        (0, true) => {
            log("http: http_handlers needs health_port set; resources' SetHttpHandler handlers are not served".into());
            (None, None)
        }
        (_, true) => {
            let (tx, rx) = std::sync::mpsc::channel();
            (Some(tx), Some(rx))
        }
        _ => (None, None),
    };
    let health = match health_port {
        0 => None,
        port => match revived_server::health::serve(port, http_tx) {
            Ok((at, shared)) => {
                log(format!("health: http://{at}/health and /metrics (this machine only)"));
                if http_handlers {
                    log(format!("http: resources' SetHttpHandler handlers at http://{at}/<resource>/ (this machine only)"));
                }
                Some(shared)
            }
            Err(e) => {
                log(format!("health: can't listen on 127.0.0.1:{port}: {e}; running without the health endpoint"));
                None
            }
        },
    };
    // SixM v0.6: the local-only web admin dashboard.
    let dashboard_controls: revived_server::dashboard::Controls = Default::default();
    // SixM v0.8: one audit log for the dashboard and the anticheat (written only when something happens).
    let audit: revived_server::dashboard::audit::SharedAudit = std::sync::Arc::new(std::sync::Mutex::new(
        revived_server::dashboard::audit::Audit::new(Some(std::path::PathBuf::from(revived_server::dashboard::audit::AUDIT_FILE))),
    ));
    // SixM v0.6: backups, on a schedule and from the dashboard.
    let backups = revived_server::backup::Service::new(
        revived_server::backup::Sources { dir: ".".into(), config: config_file },
        backup_settings,
        audit.clone(),
        Box::new(log.clone()),
    );
    restored.into_iter().for_each(|l| backups.set_last(l));
    if backup_settings.hours > 0 {
        log(format!("backups: every {} hours in {}/ (newest {} kept)", backup_settings.hours, revived_server::backup::DIR, backup_settings.keep));
        backups.schedule();
    }
    let manage = revived_server::dashboard::manage::Manage { files, backups };
    let (dashboard_jobs, dashboard) = match dashboard_port {
        0 => (None, false),
        port => match start_dashboard(port, &mut console, &view, &dashboard_controls, &audit, manage, &log, start) {
            Some(rx) => (Some(rx), true),
            None => (None, false),
        },
    };
    let mut ticks = revived_server::health::TickRing::default();
    let mut next_health = 0u64;
    if restarts.is_active() && std::env::var_os(SUPERVISED_ENV).is_none() {
        log("restarts: restart_times is set but no supervisor runs this server; it will stop at each restart. \
             Start it with --supervise to have it come back"
            .into());
    }
    // SixM v0.6: signed updates. Only a supervisor that can switch builds names the one it started.
    let (mut updates, said) = {
        use revived_server::update::{agent::Agent, store, Build, BUILD_ENV};
        let running = std::env::var(BUILD_ENV).ok().filter(|_| std::env::var_os(SUPERVISED_ENV).is_some()).and_then(|v| Build::parse(&v));
        let installed = std::env::current_exe().map_or_else(|_| Build::compiled(), |e| store::installed_build(&e));
        Agent::new(update_settings, store::DIR.into(), running, installed, u32::from(revived_net::proto::PROTO))
    };
    said.into_iter().for_each(&log);
    let (mut next_restart_poll, mut restart_reason): (u64, Option<String>) = (0, None);
    let mut rec = match Recording::start(&cfg.record, now_us()) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(1);
        }
    };
    if let Some(r) = &rec {
        log(format!("recording every player's path into {} (B107)", r.dir.display()));
    }
    // SixM: perf_every seconds between tick timing and traffic reports (0 = off).
    let perf_every_us = u64::from(cfg.perf_every) * 1_000_000;
    let mut perf = revived_server::perf::PerfWindow::new(now_us(), sock.traffic());
    let mut perf_queues = revived_server::perf::QueueWindow::default();
    let perf_kinds = std::cell::RefCell::new(revived_server::perf::Kinds::new(now_us()));
    let mut next_perf = now_us() + perf_every_us;
    // SixM v0.4: the asset server listens on TCP at the game's own address and port number.
    let assets_cfg = cfg.assets.then(|| {
        (
            sixm_assets::ServeConfig {
                max_connections: cfg.assets_connections,
                per_address: cfg.assets_per_address,
                bytes_per_second: cfg.assets_rate_kib * 1024,
                ..Default::default()
            },
            sixm_assets::Limits {
                max_file: cfg.assets_max_file_mib << 20,
                max_total: cfg.assets_max_total_mib << 20,
                ..Default::default()
            },
        )
    });
    let info_pages = cfg.info_pages;
    let assets_bind = sock.local_addr().ok();
    // SixM v0.8: cheat detection (docs/sixm/anticheat.md).
    log(format!("anticheat: {}", cfg.anticheat.summary()));
    let mut enforcer = revived_server::anticheat::Enforcer::default();
    let capture_limits = cfg.captures; // SixM v0.6: screenshots and players' crash reports
    let mut server = Server::new(cfg, version());
    server.set_access(console.access.clone()); // SixM v0.5: bans and the allowlist
    if console.access.lock().is_ok_and(|a| a.allowlist_on) {
        log("access: allowlist on (sv_allowlist): only listed identifiers can join".into());
    }
    // SixM v0.4: scripts started by server.cfg may already have written state or queued commands.
    let mut scripting = Scripting::attach(&mut server);
    scripting.world.saved = saved;
    scripting.audit = Some(audit.clone()); // SixM v0.6: SixM.AuditLog (the admin menu) writes to the same log
    // SixM v0.6: moderation screenshots and players' crash reports, kept in this folder (docs/sixm/screenshots.md).
    scripting.captures = revived_server::captures::Captures::new(".", capture_limits);
    log(format!(
        "screenshots: kept in {}/ (newest {}, {}, {} MiB at most, {} KiB each); players' crash reports in {}/ (newest {})",
        revived_server::captures::SCREENSHOT_DIR,
        capture_limits.keep,
        if capture_limits.days == 0 { "no age limit".to_string() } else { format!("{} days", capture_limits.days) },
        capture_limits.total_mib,
        capture_limits.max_kib,
        revived_server::captures::CLIENT_CRASH_DIR,
        capture_limits.crash_keep
    ));
    if let (Some(rx), true) = (http_rx, health.is_some()) {
        scripting.set_http(rx);
    }
    if let Some(m) = &console.resources {
        log(format!("http: scripts' PerformHttpRequest: {}", sixm_lua::describe_http_policy(&m.runtime().http_policy())));
    }
    match (assets_cfg, assets_bind) {
        (None, _) => log(format!("assets: off (assets = false): resources' files and stream/ folders are not sent to players{}", if info_pages { ", and /info.json, /players.json and /dynamic.json are not served" } else { "" })),
        (Some(_), None) => log("assets: off: can't tell the game socket's address".into()),
        (Some((serve, limits)), Some(at)) => match revived_server::assets::Assets::start(at, serve, limits) {
            Ok(a) => {
                log(format!("assets: serving resources' files on tcp {} (http)", a.addr()));
                log(if info_pages {
                    format!("info pages: /info.json, /players.json and /dynamic.json for anyone who asks on tcp {} (http)", a.addr())
                } else {
                    "info pages: off (info_pages = false)".into()
                });
                // SixM v0.5: players' launchers remember this key, so nobody else can swap add-ons (docs/sixm/addons.md).
                // Without resources too: the game refuses an unsigned list even when it is empty.
                log(format!("assets: signed; server key {}", a.sign_with(server_id.clone())));
                scripting.files_elsewhere = !files_address.is_empty();
                if scripting.files_elsewhere {
                    log(format!("assets: players get files from {files_address} (files_address)"));
                }
                scripting.assets = Some(a);
            }
            Err(e) => log(format!("assets: can't listen on tcp {at}: {e}; players won't get resources' files or streamed assets")),
        },
    }
    let clock_ms = || start.elapsed().as_millis() as u64;
    for l in scripting.pump(&mut console, &mut server, Some(clock_ms())) {
        log(l);
    }
    // SixM: show operators the configured worlds without printing assignment lists.
    let worlds: Vec<_> = server.bucket_rosters().map(|(id, _)| id).collect();
    if worlds.len() > 1 {
        log(format!("routing buckets enabled {worlds:?} (shared player limit)"));
    }
    let send = |sock: &Socket, out: Vec<(revived_net::proto::Packet, SocketAddr)>| {
        for (p, to) in out {
            match sock.send(&p, to) {
                Ok(n) if perf_every_us > 0 => perf_kinds.borrow_mut().sent(&p, n),
                Ok(_) => {}
                // Over-size or a dead address: worth a line, never fatal.
                Err(e) => println!("[{:9.3}] send to {to} failed: {e}", start.elapsed().as_secs_f64()),
            }
        }
    };
    let mut next_tick = now_us();
    let mut next_status = 60_000_000;
    let mut rcon = revived_server::rcon::Rcon::default();
    let (mut next_archive, mut rcon_rev) = (0u64, None);
    // SixM: mirrors and trusted proxies (docs/sixm/proxies.md).
    let (mut mirrors_rev, mut trusted, mut next_trouble) = (0u64, None, 0u64);
    let (mut query_window, mut query_seen): ((u64, u32), Vec<SocketAddr>) = ((0, 0), Vec::new());
    let mut drain_quit_armed = false;
    let mut drain_completed = false;
    'serve: while !STOP.load(Ordering::Relaxed) && !direct_term_requested() {
        // SixM: not without end, so a flood of datagrams can't keep the world from its tick.
        for _ in 0..4096 {
            if direct_term_requested() {
                break 'serve;
            }
            match sock.recv() {
                Ok(Some((p, from))) => {
                    let out = server.handle(p, from, now_us());
                    send(&sock, out);
                }
                Ok(None) => break,
                Err(e) => {
                    log(format!("recv error: {e}"));
                    break;
                }
            }
        }
        // A139: status queries (the launcher's server list), at most 20 answers a second in all, one per address
        // per second.
        if !sock.queries.is_empty() {
            let t = now_us();
            if t.saturating_sub(query_window.0) >= 1_000_000 {
                query_window = (t, 0);
                query_seen.clear();
            }
            let info = server.info(t);
            for (nonce, from) in std::mem::take(&mut sock.queries) {
                if query_window.1 >= 20 || query_seen.contains(&from) {
                    continue;
                }
                query_window.1 += 1;
                query_seen.push(from);
                let _ = sock.send_raw(&info.answer(nonce), from);
            }
        }
        // SixM: the remote console (docs/sixm/console.md#remote-console).
        if rcon_rev != Some(console.convars.revision()) {
            use revived_server::rcon::{Allowed, ALLOWED, PASSWORD};
            rcon_rev = Some(console.convars.revision());
            let allowed = Allowed::parse(console.convars.value(ALLOWED).unwrap_or_default()).unwrap_or_default();
            let access = revived_server::proxies::access(&console.convars);
            let ranges = revived_server::proxies::game_proxies(&console.convars);
            if trusted.as_ref() != Some(&(access.clone(), ranges.clone())) {
                trusted = Some((access.clone(), ranges.clone()));
                scripting.proxies = access.proxies.clone();
                sock.proxies = Some(Box::new(move |proxy, player| revived_server::proxies::may_speak(&ranges, proxy, player)));
                if let Some(a) = &scripting.assets {
                    a.set_access(access);
                }
            }
            sock.rcon_from = console.convars.value(PASSWORD).filter(|v| !v.is_empty()).map(|_| Box::new(move |ip| allowed.has(ip)) as _);
        }
        if let Some(a) = &scripting.assets {
            if mirrors_rev != console.file_servers.revision() {
                mirrors_rev = console.file_servers.revision();
                a.set_mirrors(console.file_servers.rules());
                console.file_servers.list().into_iter().for_each(|l| log(format!("assets: {l}")));
            }
            if now_us() >= next_trouble {
                next_trouble = now_us() + 1_000_000;
                if let Some(why) = a.take_proxy_trouble() {
                    next_trouble += 60_000_000;
                    log(format!("assets: a request from a proxy in sv_proxyIPRanges was refused: {why} (docs/sixm/proxies.md)"));
                }
            }
        }
        for (datagram, from) in std::mem::take(&mut sock.rcon) {
            use revived_server::dashboard::audit::Outcome;
            use revived_server::rcon::{answer, Request, ALLOWED, PASSWORD};
            let ip = from.ip().to_canonical();
            let note = |action: &str, outcome: Outcome, detail: &str| {
                let failed = audit.lock().ok().and_then(|mut a| a.record(unix_now(), "remote console", action, outcome, detail));
                failed.into_iter().for_each(&log);
            };
            let vars = &console.convars;
            rcon.limit = Some(revived_server::limiters::rate(vars, "rcon"));
            let said = match rcon.request(&datagram, ip, vars.value(PASSWORD).unwrap_or_default(), vars.value(ALLOWED).unwrap_or_default(), now_us()) {
                Request::Silent => continue,
                Request::Refused(why) => vec![why.to_string()],
                Request::Wrong { locked } => {
                    let then = locked.map(|s| format!("; not heard for {s} s")).unwrap_or_default();
                    log(format!("rcon: wrong password from {ip}{then}"));
                    note("rcon.password", Outcome::Denied, &format!("wrong password{then}"));
                    vec!["Invalid password.".into()]
                }
                Request::Run(line) => {
                    let shown = console.shown(&line);
                    log(format!("rcon: {ip}: {shown}"));
                    let mut out = console.run(Source::Rcon, &line);
                    let failed = out.iter().any(|l| l.starts_with("Error:"));
                    out.extend(restart_commands(&mut console, &mut restarts, &mut updates, &mut server, &log));
                    note("rcon.command", if failed { Outcome::Failed } else { Outcome::Ok }, &shown);
                    out.iter().for_each(|l| log(format!("rcon: {l}")));
                    apply_convars(&mut console, &mut server, &log);
                    // A script command answers by printing.
                    for l in scripting.pump(&mut console, &mut server, None) {
                        log(l.clone());
                        out.push(l);
                    }
                    out
                }
            };
            for d in answer(&said) {
                let _ = sock.send_raw(&d, from);
            }
        }
        // SixM v0.4: archived convars (seta) that changed, at most once a second.
        if now_us() >= next_archive {
            next_archive = now_us() + 1_000_000;
            if !save_archived(&mut console, &log) {
                next_archive += 60_000_000;
            }
        }
        // SixM v0.2: a Hello from another protocol version hears why in its own version's Refuse, within the
        // same answer budget as status queries (a client resends Hello every 0.5 s).
        if !sock.mismatched.is_empty() {
            let t = now_us();
            if t.saturating_sub(query_window.0) >= 1_000_000 {
                query_window = (t, 0);
                query_seen.clear();
            }
            for m in std::mem::take(&mut sock.mismatched) {
                if query_window.1 >= 20 || query_seen.contains(&m.from) {
                    continue;
                }
                query_window.1 += 1;
                query_seen.push(m.from);
                if let Some(bytes) = server.refuse_mismatched(m.from, m.proto, m.version) {
                    let _ = sock.send_raw(&bytes, m.from);
                }
            }
        }
        let t = now_us();
        if t >= next_tick {
            let out = server.tick(t);
            send(&sock, out);
            sock.keep(&server.channels()); // SixM (protocol 27)
            // SixM v0.4: script threads and timeouts run once per server tick.
            for l in scripting.pump(&mut console, &mut server, Some(clock_ms())) {
                log(l);
            }
            // SixM v0.8: what the cheat checks found: logged, audited, kicked or banned (kicks leave next tick).
            let perms = &console.perms;
            let found = revived_server::anticheat::enforce(&mut server, &mut enforcer, &console.access, |name, object| perms.ace_allowed(name, object), t);
            for d in found {
                log(d.line());
                let action = match d.action {
                    revived_server::anticheat::Action::Kick => "anticheat kick",
                    revived_server::anticheat::Action::Ban => "anticheat ban",
                    _ => "anticheat detect",
                };
                let detail = format!("{} #{} {:?} {}: {} (strike {})", d.check.name(), d.id, d.name, d.identifier, d.detail, d.strikes);
                let written = audit.lock().map(|mut a| a.record(unix_now(), "anticheat", action, revived_server::dashboard::audit::Outcome::Ok, &detail));
                if let Ok(Some(e)) = written {
                    log(e);
                }
                scripting.cheat_event(&mut console, &d);
            }
            if perf_every_us > 0 {
                perf.tick(now_us().saturating_sub(t), t - next_tick, TICK_US);
            }
            if health.is_some() || dashboard {
                ticks.tick(now_us().saturating_sub(t), t - next_tick, TICK_US);
            }
            if perf_every_us > 0 {
                perf_queues.observe(server.queue_depth());
            }
            if let Some(r) = &mut rec {
                let recs = r.rec.feed(server.states());
                if let Err(e) = r.write(recs) {
                    log(format!("recording stopped: {e}"));
                    rec = None;
                }
            }
            next_tick += TICK_US;
            if next_tick < t {
                next_tick = t + TICK_US; // fell behind (suspend): don't burst
            }
        }
        let lines: Vec<LogLine> = server.log.drain(..).collect();
        for l in lines {
            scripting.player_event(&mut console, &l);
            log(match l {
                LogLine::Scope { .. } => continue, // for scripts only: there can be hundreds
                LogLine::Joined { id, name, addr, identifiers, game_host, .. } => {
                    // SixM v0.3: roles and ACEs bound to its identifiers apply from now on (v0.5: and `status` lists it).
                    console.joined(id, &name, &addr.to_string(), &identifiers, &game_host);
                    let sixm = identifiers.iter().find(|i| i.starts_with("sixm:")).map(String::as_str).unwrap_or("?");
                    format!("join  #{id} {name:?} from {addr} as {sixm} on {}", game_host.label())
                }
                LogLine::Left { id, name, why } => {
                    console.left(id, &name);
                    format!("leave #{id} {name:?} ({why})")
                }
                LogLine::Refused { addr, reason, text } => format!("refused {addr}: {reason:?}: {text}"),
                // SixM v0.3 (protocol 8): deferrals and the queue; the queue priority comes from ACE principals.
                LogLine::Connecting { temp, name, addr, identifiers } => {
                    let priority = console.perms.queue_priority(&name, &identifiers, &server.config().queue_priority);
                    if priority != 0 {
                        server.set_connect_priority(temp, priority);
                    }
                    let sixm = identifiers.iter().find(|i| i.starts_with("sixm:")).map(String::as_str).unwrap_or("?");
                    format!("connecting {temp} {name:?} from {addr} as {sixm}{}", if priority != 0 { format!(" (queue priority {priority})") } else { String::new() })
                }
                LogLine::Mods { name, addr, mods } => format!("mods of {name:?} from {addr}: {mods}"), // SixM v0.5
                LogLine::CardAnswer { temp, .. } => format!("connecting {temp} answered a card"), // SixM (protocol 39)
                LogLine::ConnectNote { temp, text } => format!("connecting {temp}: {text}"),
                LogLine::ConnectEnded { temp, why } => format!("connecting {temp} ended: {why}"),
                LogLine::Chat { id, text } => format!("chat  #{id}: {text}"),
                LogLine::AmbientSource { id, source } if id == source => format!("world #{id} hosts its own area"),
                LogLine::AmbientSource { id, source: 0 } => format!("world #{id} has no host in reach"),
                LogLine::AmbientSource { id, source } => format!("world #{id} follows #{source}"),
                LogLine::Moved { id, from, to } => format!("player #{id} moved from routing bucket {from} to {to} by a script"), // SixM v0.4
                LogLine::Order { text } => text, // SixM v0.4 (protocol 31)
                LogLine::Population { bucket, enabled } => format!("routing bucket {bucket}: population {} by a script", if enabled { "on" } else { "off" }), // SixM v0.2
                LogLine::Died { id, killer: 0, weapon } => format!("player #{id} died (weapon {weapon:#010x})"), // SixM v0.2
                LogLine::Died { id, killer, weapon } => format!("player #{id} was killed by #{killer} (weapon {weapon:#010x})"),
                LogLine::Respawned { id, pos } => format!("player #{id} respawned at {:.1}, {:.1}, {:.1}", pos[0], pos[1], pos[2]),
            });
        }
        while let Ok(line) = stdin.try_recv() {
            if let Some(reply) = stdin_drain_quit(&server, &mut drain_quit_armed, &line) {
                println!("console: {reply}");
                continue;
            }
            if let Some(reply) = stdin_stop_preserving_required(server.config(), &mut console, &line) {
                println!("console: {reply}");
                apply_convars(&mut console, &mut server, &log);
                continue;
            }
            if let Some(reply) = stdin_departures(&server, &line) {
                println!("console: {reply}");
                continue;
            }
            if let Some(reply) = stdin_required_status(server.config(), &console, &line) {
                println!("console: {reply}");
                continue;
            }
            if let Some(reply) = stdin_admissions(&mut server, &line)
                .or_else(|| stdin_chat_mute(&mut server, &line))
            {
                if !server.admissions_paused() {
                    drain_quit_armed = false; // A resume cancels even if pause is reissued in this batch.
                }
                println!("console: {reply}");
                continue;
            }
            if let Some(reply) = stdin_export_check(&console, &line) {
                println!("console: {reply}");
                continue;
            }
            if let Some(lines) = stdin_resource_commands(&mut console, &line).or_else(|| stdin_restart_preview(&console, &line)) {
                for line in lines {
                    // Keep these local diagnostics out of the dashboard console stream.
                    println!("console: {line}");
                }
                continue;
            }
            // SixM v0.6: dashboard_revoke and dashboard_pin go to the dashboard.
            if let Some(l) = dashboard_command(&line, dashboard, &dashboard_controls) {
                log(format!("console: {l}"));
                continue;
            }
            // SixM v0.3: joincode, invite and uninvite go to the directory.
            match (revived_server::directory::parse_command(&line), &directory) {
                (Some(Ok(c)), Some(d)) => {
                    d.run(c);
                    continue;
                }
                (Some(Err(usage)), Some(_)) => {
                    log(format!("console: {usage}"));
                    continue;
                }
                (Some(_), None) => {
                    log("console: no directory: set directory = \"host:port\" and lobby = \"public\" or \"private\" in the config".into());
                    continue;
                }
                (None, _) => {}
            }
            let mut out = console.run(Source::Console, &line);
            out.extend(restart_commands(&mut console, &mut restarts, &mut updates, &mut server, &log));
            for l in out {
                log(format!("console: {l}"));
            }
            apply_convars(&mut console, &mut server, &log);
        }
        // SixM v0.6: dashboard changes, checked again here against the live ACL.
        if let Some(rx) = &dashboard_jobs {
            while let Ok((job, reply)) = rx.try_recv() {
                let shown = console.shown(&job.line);
                let result = revived_server::dashboard::run_job(&mut console, &job);
                let mut out = result.clone().unwrap_or_default();
                out.extend(restart_commands(&mut console, &mut restarts, &mut updates, &mut server, &log));
                match &result {
                    Ok(_) => log(format!("dashboard: {} ({}): {shown}", job.operator, job.role.name())),
                    Err(e) => log(format!("dashboard: {} ({}): {shown}: refused: {e}", job.operator, job.role.name())),
                }
                for l in &out {
                    log(format!("dashboard: {l}"));
                }
                let _ = reply.send(revived_server::dashboard::Ran { shown, result: result.map(|_| out) });
                apply_convars(&mut console, &mut server, &log);
            }
        }
        // SixM v0.4: players' /commands, checked against command.<name>.
        for c in std::mem::take(&mut server.commands) {
            if !server.chat_command_is_current(&c) {
                continue;
            }
            let word = c.line.split_whitespace().next().unwrap_or_default().to_ascii_lowercase();
            let scripted = console.script_commands().contains(&word);
            let mut out = console.run(Source::Player(c.id, &c.name), &c.line);
            out.extend(restart_commands(&mut console, &mut restarts, &mut updates, &mut server, &log));
            let failed = out.first().is_some_and(|l| l.starts_with("Error:"));
            // The word only: a value may be a secret.
            log(format!("command #{} {:?}: /{word}{}", c.id, c.name, if failed { " (refused or failed)" } else { "" }));
            // A script command answers for itself.
            if out.is_empty() && !scripted {
                out.push("Done.".into());
            }
            if server.chat_command_is_current(&c) {
                for l in out {
                    server.tell(c.id, l);
                }
            }
            apply_convars(&mut console, &mut server, &log);
        }
        // SixM v0.4: what commands and joins made scripts do (state writes, ExecuteCommand, output).
        for l in scripting.pump(&mut console, &mut server, None) {
            log(l);
        }
        // SixM v0.6: a script's ExecuteCommand("restart_server ...").
        for l in restart_commands(&mut console, &mut restarts, &mut updates, &mut server, &log) {
            log(format!("restarts: {l}"));
        }
        // SixM v0.5: kicks and bans from the console, players and scripts (DropPlayer). The Byes go with the next tick.
        for d in std::mem::take(&mut console.drops) {
            server.drop_player(d.id, &d.reason, &d.why, now_us());
        }
        if perf_every_us > 0 && t >= next_perf {
            next_perf = t + perf_every_us;
            log(perf.report(t, sock.traffic(), server.player_count()));
            log(perf_kinds.borrow_mut().report(t));
            if let Some(line) = perf_queues.report() {
                log(line);
            }
        }
        // SixM: relay registration, keepalives and punch datagrams; UPnP results.
        if t >= next_relay_poll {
            next_relay_poll = t + 20_000;
            sock.relay_poll(sixm_directory::unix_now());
            if let Some(link) = sock.relay_mut() {
                for n in std::mem::take(&mut link.notes) {
                    log(relay_note(&n, &relay_host));
                }
            }
            if let Some(u) = &upnp {
                for l in u.log.try_iter() {
                    log(l);
                }
            }
        }
        if let Some(d) = &directory {
            if t >= next_beat {
                next_beat = t + sixm_directory::HEARTBEAT_EVERY_S * 1_000_000;
                let relay = sock.relay().and_then(|l| l.public_port()).map(|p| format!("{relay_host}:{p}")).unwrap_or_default();
                d.beat(&server.info(t), directory_port, relay);
            }
            for l in d.poll() {
                log(l);
            }
        }
        // SixM v0.6: restart warnings and planned restarts, checked every second.
        if t >= next_restart_poll {
            next_restart_poll = t + 1_000_000;
            let unix = unix_now();
            let actions = updates.poll(t / 1_000_000, server.admissions_empty());
            update_actions(actions, &mut restarts, &mut server, &log);
            for a in restarts.poll(unix, revived_server::restart::local_offset(unix)) {
                match a {
                    revived_server::restart::Action::Warn(text) => {
                        server.announce(&text);
                        log(format!("restarts: {text}"));
                    }
                    revived_server::restart::Action::Restart(text) => restart_reason = Some(text),
                }
            }
            if restart_reason.is_some() {
                break;
            }
        }
        // After processing the current iteration, with the normal restart check already run.
        if drain_quit_armed && !STOP.load(Ordering::Relaxed) && server.admissions_drained() {
            drain_completed = true;
            break;
        }
        // SixM v0.6: the health endpoint's and the dashboard's numbers, once a second.
        if (health.is_some() || dashboard) && t >= next_health {
            next_health = t + 1_000_000;
            let mut snapshot = health_snapshot(&console, &server, &sock, &ticks, &restarts, t);
            if dashboard {
                publish_view(&console, &view, snapshot.clone());
                if let Ok(mut v) = view.lock() {
                    v.detections = enforcer.recent().cloned().collect(); // SixM v0.8
                    v.anticheat = server.config().anticheat.summary();
                    v.updates = updates.status(); // SixM v0.6
                }
            }
            if let Some(Ok(mut shared)) = health.as_ref().map(|h| h.lock()) {
                snapshot.required_resource_running = server.config().required_status(
                    |name| console.resources.as_ref().is_some_and(|m| m.is_running(name)),
                );
                *shared = snapshot;
            }
        }
        if t >= next_status {
            next_status = t + 60_000_000;
            log(format!(
                "status: {} players {:?}, {} bad datagrams, {} unrelayed events",
                server.player_count(),
                server.bucket_rosters().collect::<Vec<_>>(), // SixM: players grouped by world
                sock.rejected,
                server.dropped_events
            ));
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    // Once a shutdown path is chosen, finish it. An observed direct TERM takes
    // priority over a planned restart so this process stops rather than requesting a restart.
    let reason = if direct_term_requested() {
        restart_reason = None;
        "Server stopping: termination requested".into()
    } else {
        restart_reason.clone().unwrap_or_else(|| {
            let r = QUIT_REASON.lock().map(|r| r.clone()).unwrap_or_default();
            if drain_completed && !STOP.load(Ordering::Relaxed) {
                "Server stopping: admission drain complete".into()
            } else if r.is_empty() {
                r
            } else {
                format!("Server stopping: {r}")
            }
        })
    };
    if !reason.is_empty() {
        log(format!("stopping: {reason}"));
    }
    send(&sock, server.shutdown_with(&reason));
    // SixM: leave the relay and remove the router's forwards. A planned restart leaves the forwards: the next
    // run asks for the same ones.
    sock.relay_goodbye();
    if let Some(u) = upnp.take() {
        if restart_reason.is_none() {
            for l in u.stop(Duration::from_secs(3)) {
                log(l);
            }
        }
    }
    // A planned restart keeps the listing and invitations: the restarted server heartbeats again
    // with the same key, and an unrefreshed listing still expires after 180 s.
    if let Some(d) = directory.take().filter(|_| restart_reason.is_none()) {
        for l in d.withdraw(Duration::from_secs(3)) {
            log(l);
        }
    }
    save_archived(&mut console, &log);
    if let Some(m) = &mut console.resources {
        // SixM v0.4: scripts hear that everyone leaves, and may save them, before they stop.
        m.runtime_mut().drop_everyone(if reason.is_empty() { "Server stopping" } else { &reason }, Duration::from_secs(5));
        for e in m.stop_all().events {
            log(format!("resources: {e}"));
        }
        for l in m.runtime_mut().take_log() {
            log(l.to_string());
        }
    }
    for l in scripting.finish(&mut console, &mut server) {
        log(l); // SixM: saved entities as they are now
    }
    if let Some(m) = &mut console.resources {
        // SixM v0.4: what scripts saved as they stopped is still on its way to the database.
        let left = m.runtime_mut().finish_database(Duration::from_secs(10));
        for l in m.runtime_mut().take_log() {
            log(l.to_string());
        }
        if left > 0 {
            log(format!("mysql: {left} database queries were still waiting after 10 s and are lost"));
        }
    }
    if restart_reason.is_some() {
        log(format!("stopped for a restart (exit code {})", revived_server::restart::EXIT_RESTART));
        return ExitCode::from(revived_server::restart::EXIT_RESTART);
    }
    log("stopped".into());
    // The supervisor starts a server again that something else terminated; when it was asked to stop itself, it
    // stops whatever this code is. 128 + SIGTERM, as shells report it.
    if direct_term_requested() && std::env::var_os(SUPERVISED_ENV).is_some() {
        return ExitCode::from(143);
    }
    ExitCode::SUCCESS
}

/// SixM v0.6: logs what the update agent reports and plans or cancels its restarts.
fn update_actions(
    actions: Vec<revived_server::update::agent::Action>,
    restarts: &mut revived_server::restart::Restarts,
    server: &mut Server,
    log: &dyn Fn(String),
) {
    use revived_server::update::agent::Action;
    for a in actions {
        let text = match a {
            Action::Log(l) => {
                log(l);
                continue;
            }
            Action::Restart { secs, reason } => restarts.schedule_in(unix_now(), secs, &reason),
            Action::CancelRestart { reason } => {
                if restarts.next().is_none_or(|p| p.reason != reason) {
                    continue;
                }
                restarts.cancel();
                format!("The server restart ({reason}) was cancelled.")
            }
        };
        server.announce(&text);
        log(format!("restarts: {text}"));
    }
}

/// SixM v0.6: carries out `restart_server` and `update_server` requests the console collected, and returns what
/// to answer.
fn restart_commands(
    console: &mut Console<LuaRuntime>,
    restarts: &mut revived_server::restart::Restarts,
    updates: &mut revived_server::update::agent::Agent,
    server: &mut Server,
    log: &dyn Fn(String),
) -> Vec<String> {
    use revived_server::console::RestartCmd;
    use revived_server::restart::describe;
    let now = unix_now();
    let mut answers = Vec::new();
    for cmd in std::mem::take(&mut console.updates) {
        let (answer, actions) = updates.command(cmd, server.admissions_empty());
        answers.extend(answer);
        update_actions(actions, restarts, server, log);
    }
    answers.extend(std::mem::take(&mut console.restarts)
        .into_iter()
        .map(|cmd| match cmd {
            RestartCmd::In { secs, reason } => {
                let text = restarts.schedule_in(now, secs, &reason);
                server.announce(&text);
                log(format!("restarts: {text}"));
                format!("Restart planned. Players were told: {text}")
            }
            RestartCmd::Cancel => match restarts.cancel() {
                Some(p) => {
                    let text = format!("The server restart ({}) was cancelled.", p.reason);
                    server.announce(&text);
                    log(format!("restarts: {text}"));
                    updates.restart_cancelled();
                    "Restart cancelled.".into()
                }
                None => "No restart is planned.".into(),
            },
            RestartCmd::Show => match restarts.next() {
                Some(p) => format!("Next restart in {}: {}", describe(p.at.saturating_sub(now)), p.reason),
                None if restarts.is_active() => "The next restart is planned within a second.".into(),
                None => "No restart is planned (restart_times is empty).".into(),
            },
        }));
    answers
}

/// A dashboard change waiting for the main loop, and where to send its answer.
type DashboardJob = (revived_server::dashboard::Job, mpsc::Sender<revived_server::dashboard::Ran>);

/// SixM v0.6: starts the web admin dashboard on 127.0.0.1:`port` (docs/sixm/dashboard.md): gives its roles their
/// default ACEs, prints the setup PIN when no host account exists, and returns where its changes arrive. `None`:
/// it could not start (the server runs without it).
fn start_dashboard(
    port: u16,
    console: &mut Console<LuaRuntime>,
    view: &revived_server::dashboard::SharedView,
    controls: &revived_server::dashboard::Controls,
    audit: &revived_server::dashboard::audit::SharedAudit,
    manage: revived_server::dashboard::manage::Manage,
    log: &(dyn Fn(String) + Sync),
    started: Instant,
) -> Option<mpsc::Receiver<DashboardJob>> {
    use revived_server::dashboard;
    for line in dashboard::DEFAULT_ACES {
        console.perms.console(line);
    }
    let (tx, rx) = mpsc::channel::<DashboardJob>();
    let exec: dashboard::Exec = Box::new(move |job| {
        let (reply_tx, reply_rx) = mpsc::channel();
        tx.send((job, reply_tx)).map_err(|_| "the server is stopping".to_string())?;
        reply_rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "the server did not answer in time".to_string())
    });
    let dash_log = Box::new(move |l: String| println!("[{:9.3}] {l}", started.elapsed().as_secs_f64()));
    let (d, pin) = match dashboard::Dashboard::new(std::path::Path::new("."), view.clone(), controls.clone(), exec, dash_log) {
        Ok((d, pin)) => (d.with_shared_audit(audit.clone()).with_manage(manage).with_records(console.records.clone(), console.access.clone()), pin),
        Err(e) => {
            log(format!("dashboard: {e}; running without the dashboard"));
            return None;
        }
    };
    publish_view(console, view, Default::default());
    match dashboard::serve(port, d) {
        Ok(at) => {
            log(format!("dashboard: http://{at}/ (this machine only)"));
            if let Some(p) = pin {
                log(format!("dashboard: setup PIN {} (good for 15 minutes): open the dashboard and make the host account", p.code));
            }
            Some(rx)
        }
        Err(e) => {
            log(format!("dashboard: can't listen on 127.0.0.1:{port}: {e}; running without the dashboard"));
            None
        }
    }
}

/// SixM v0.6: `dashboard_revoke [operator]` and `dashboard_pin` from the server console. `None`: not one of them.
fn dashboard_command(line: &str, on: bool, controls: &revived_server::dashboard::Controls) -> Option<String> {
    use revived_server::dashboard::{auth::Pin, Control};
    let mut words = line.split_whitespace();
    let word = words.next()?.to_ascii_lowercase();
    if word != "dashboard_revoke" && word != "dashboard_pin" {
        return None;
    }
    if !on {
        return Some("Error: the dashboard is off: set dashboard_port in the config".into());
    }
    let control = match (word.as_str(), words.next(), words.next()) {
        ("dashboard_revoke", who, None) => Control::Revoke(who.map(str::to_ascii_lowercase)),
        ("dashboard_pin", None, None) => Control::Pin(Pin::new(unix_now())),
        _ => return Some("Error: usage: dashboard_revoke [operator], or dashboard_pin".into()),
    };
    let answer = match &control {
        Control::Revoke(Some(who)) => format!("Ending {who}'s dashboard sessions."),
        Control::Revoke(None) => "Ending every dashboard session.".into(),
        Control::Pin(p) => format!("Dashboard setup PIN {} (good for 15 minutes, makes one host account).", p.code),
    };
    controls.lock().ok()?.push(control);
    Some(answer)
}

/// SixM v0.6: what the dashboard shows: players (no addresses), resources, bans, the ACL and `health`.
fn publish_view(console: &Console<LuaRuntime>, view: &revived_server::dashboard::SharedView, health: revived_server::health::Health) {
    use revived_server::dashboard::{BanRow, PlayerRow};
    let players = console
        .online()
        .map(|(id, p)| PlayerRow { id, name: p.name.clone(), sixm: p.identifiers.iter().find(|i| i.starts_with("sixm:")).cloned().unwrap_or_default(), host: p.game_host.label() })
        .collect();
    let resources = console.resources.as_ref().map_or_else(Vec::new, revived_server::dashboard::resource_rows);
    let bans = console.access.lock().map_or_else(
        |_| Vec::new(),
        |a| {
            let now = a.now();
            a.bans().map(|b| BanRow { identifier: b.identifier.clone(), term: b.term(now), by: b.by.clone(), reason: b.reason.clone() }).collect()
        },
    );
    let acl = console.perms.acl().clone();
    if let Ok(mut v) = view.lock() {
        (v.players, v.resources, v.bans, v.health, v.acl) = (players, resources, bans, health, acl);
    }
}

/// SixM v0.6: the numbers the health endpoint shows.
fn health_snapshot(
    console: &Console<LuaRuntime>,
    server: &Server,
    sock: &Socket,
    ticks: &revived_server::health::TickRing,
    restarts: &revived_server::restart::Restarts,
    now_us: u64,
) -> revived_server::health::Health {
    let (mut found, mut started, mut lua) = (0, 0, 0u64);
    if let Some(m) = &console.resources {
        found = m.discovery().resources.len();
        for r in &m.discovery().resources {
            if m.is_running(&r.name) {
                started += 1;
                lua += m.runtime().stats(&r.name).map_or(0, |s| s.memory as u64);
            }
        }
    }
    let traffic = sock.traffic();
    let next = restarts.next();
    revived_server::health::Health {
        version: env!("CARGO_PKG_VERSION").into(),
        proto: revived_net::proto::PROTO,
        uptime_s: now_us / 1_000_000,
        players: server.player_count(),
        max_players: server.config().max_players,
        tick_rate: revived_server::TICK_RATE,
        tick: ticks.summary(),
        resources_found: found,
        resources_started: started,
        lua_memory_bytes: lua,
        memory_bytes: revived_server::health::process_memory(),
        bytes_in: traffic.bytes_in,
        bytes_out: traffic.bytes_out,
        datagrams_in: traffic.datagrams_in,
        datagrams_out: traffic.datagrams_out,
        restart_in_s: next.map(|p| p.at.saturating_sub(unix_now())),
        restart_reason: next.map(|p| p.reason.clone()),
        required_resource_running: None,
    }
}

/// SixM v0.6: waits for the supervised server. On Linux a SIGTERM to the supervisor (`docker stop`, a service
/// manager) is passed on once, and the server says goodbye to its players.
fn wait_for(child: &mut std::process::Child) -> std::io::Result<std::process::ExitStatus> {
    #[cfg(target_os = "linux")]
    {
        let mut told = false;
        loop {
            if let Some(status) = child.try_wait()? {
                return Ok(status);
            }
            if direct_term_requested() && !told {
                told = true;
                // SAFETY: kill has no memory preconditions. The child was not reaped yet (try_wait above returned
                // None and only this thread waits for it), so its process ID still names it.
                unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    #[cfg(not(target_os = "linux"))]
    child.wait()
}

/// SixM v0.6: `--supervise`: runs this program again without `--supervise` (and `--max-failures`), restarts it
/// after planned restarts and failures, and writes a crash report with the last log lines after each failure.
/// The server's stdin is this process's (console commands reach it); its output passes through here.
fn supervise(args: Vec<String>, commands: Vec<Vec<String>>) -> ExitCode {
    use revived_server::supervise::{run_loop, Outcome, Policy};
    use std::collections::VecDeque;
    use std::io::BufRead;
    use std::sync::Arc;
    const TAIL: usize = 200;

    let mut policy = Policy::default();
    let mut child_args = Vec::new();
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--supervise" => {}
            "--max-failures" => match it.next().and_then(|v| v.parse::<u32>().ok()).filter(|&n| n >= 1) {
                Some(n) => policy.max_failures = n,
                None => {
                    eprintln!("--max-failures needs a number of 1 or more\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            _ => child_args.push(a),
        }
    }
    for mut words in commands {
        words[0].insert(0, '+');
        child_args.extend(words);
    }
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("supervisor: can't find this program to run it: {e}");
            return ExitCode::from(1);
        }
    };
    // SixM v0.6: updates may have it run another build than this program (docs/sixm/updates.md).
    use revived_server::update::{store, BUILD_ENV};
    let dir = std::env::current_dir().unwrap_or_default().join(store::DIR);
    let installed = store::installed_build(&exe);
    let (mut builds, said) = store::Builds::open(dir, exe, installed);
    #[cfg(target_os = "linux")]
    if !install_direct_sigterm() {
        eprintln!("supervisor: could not enable graceful SIGTERM");
    }
    let started = Instant::now();
    let say = |msg: String| println!("[{:9.3}] {msg}", started.elapsed().as_secs_f64());
    say(format!("supervisor: running the server; it is restarted after crashes, {} failures in a row stop it", policy.max_failures));
    said.into_iter().for_each(say);
    let code = run_loop(
        policy,
        &mut builds,
        |builds| {
            if direct_term_requested() {
                return Ok((Outcome::Quit, Duration::ZERO));
            }
            let begun = Instant::now();
            let mut child = std::process::Command::new(builds.exe())
                .args(&child_args)
                .env(SUPERVISED_ENV, "1")
                .env(BUILD_ENV, builds.build().to_string())
                .stdout(std::process::Stdio::piped())
                .spawn()?;
            let tail: Arc<Mutex<VecDeque<String>>> = Arc::default();
            let reader = child.stdout.take().map(|out| {
                let tail = tail.clone();
                std::thread::spawn(move || {
                    for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                        println!("{line}");
                        if let Ok(mut t) = tail.lock() {
                            if t.len() == TAIL {
                                t.pop_front();
                            }
                            t.push_back(line);
                        }
                    }
                })
            });
            let status = wait_for(&mut child)?;
            if let Some(r) = reader {
                let _ = r.join();
            }
            let ran = begun.elapsed();
            let mut outcome = Outcome::from_status(status);
            // Asked to stop: a child that ended before it could stop cleanly is not a crash.
            if direct_term_requested() {
                outcome = Outcome::Quit;
            }
            if let Outcome::Failed(how) = &outcome {
                let lines: Vec<String> = tail.lock().map(|t| t.iter().cloned().collect()).unwrap_or_default();
                let body = format!(
                    "kind: unplanned exit\nhow: {how}\nran: {} s\n\nlast {} log lines:\n{}",
                    ran.as_secs(),
                    lines.len(),
                    lines.join("\n")
                );
                match revived_server::crash::write_report(std::path::Path::new(revived_server::crash::DIR), "exit", &body, revived_server::crash::KEEP) {
                    Ok(p) => say(format!("supervisor: crash report written to {}", p.display())),
                    Err(e) => say(format!("supervisor: can't write a crash report: {e}")),
                }
            }
            Ok((outcome, ran))
        },
        |d| {
            let until = Instant::now() + d;
            while !direct_term_requested() && Instant::now() < until {
                std::thread::sleep(until.saturating_duration_since(Instant::now()).min(Duration::from_millis(100)));
            }
        },
        say,
    );
    ExitCode::from(code)
}

/// B107: `--record DIR` / `record = "DIR"`: the recorder plus its open files.
struct Recording {
    dir: std::path::PathBuf,
    rec: Recorder,
    files: std::collections::HashMap<String, std::fs::File>,
}

impl Recording {
    fn start(dir: &str, now_us: u64) -> Result<Option<Self>, String> {
        if dir.is_empty() {
            return Ok(None);
        }
        // A folder per run, so a restart never overwrites an earlier recording.
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let dir = std::path::Path::new(dir).join(format!("session-{stamp}"));
        std::fs::create_dir_all(&dir).map_err(|e| format!("can't create recording folder {}: {e}", dir.display()))?;
        Ok(Some(Self { dir, rec: Recorder::new(now_us, env!("CARGO_PKG_VERSION")), files: Default::default() }))
    }

    fn write(&mut self, recs: Vec<Rec>) -> std::io::Result<()> {
        use std::io::Write;
        for r in recs {
            match r {
                Rec::Open { file, header } => {
                    let mut f = std::fs::File::create(self.dir.join(&file))?;
                    f.write_all(header.as_bytes())?;
                    self.files.insert(file, f);
                }
                Rec::Line { file, line } => {
                    if let Some(f) = self.files.get_mut(&file) {
                        writeln!(f, "{line}")?;
                    }
                }
                Rec::Close { file } => {
                    self.files.remove(&file);
                }
            }
        }
        Ok(())
    }
}

/// Host stdin only, not a shared console, script, startup-recipe or dashboard command.
fn stdin_drain_quit(server: &Server, armed: &mut bool, line: &str) -> Option<&'static str> {
    let mut words = line.split_ascii_whitespace();
    if !words.next()?.eq_ignore_ascii_case("drain-quit") {
        return None;
    }
    match (words.next(), words.next()) {
        (Some(action), None) if action.eq_ignore_ascii_case("cancel") => {
            *armed = false;
            Some("drain-quit: canceled")
        }
        (Some(action), None) if action.eq_ignore_ascii_case("arm") => {
            if !server.admissions_paused() {
                return Some("drain-quit: pause admissions first");
            }
            *armed = true;
            Some("drain-quit: armed")
        }
        _ => Some("usage: drain-quit arm|cancel"),
    }
}

fn stdin_admissions(server: &mut Server, line: &str) -> Option<&'static str> {
    let mut words = line.split_whitespace();
    if !words.next()?.eq_ignore_ascii_case("admissions") {
        return None;
    }
    const USAGE: &str = "usage: admissions pause|resume|status";
    let Some(action) = words.next() else { return Some(USAGE); };
    if words.next().is_some() {
        return Some(USAGE);
    }
    if action.eq_ignore_ascii_case("pause") {
        server.set_admissions_paused(true);
    } else if action.eq_ignore_ascii_case("resume") {
        server.set_admissions_paused(false);
    } else if !action.eq_ignore_ascii_case("status") {
        return Some(USAGE);
    }
    Some(if server.admissions_paused() { "admissions: paused" } else { "admissions: open" })
}

/// Change only ordinary text relay for one live admission from the host stdin.
fn stdin_chat_mute(server: &mut Server, line: &str) -> Option<&'static str> {
    let mut words = line.split_whitespace();
    if !words.next()?.eq_ignore_ascii_case("chatmute") {
        return None;
    }
    const USAGE: &str = "usage: chatmute <live-id> on|off|status";
    let Some(id) = words.next().filter(|word| word.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|word| word.parse::<u8>().ok()).filter(|&id| id != 0) else {
        return Some(USAGE);
    };
    let Some(action) = words.next() else { return Some(USAGE); };
    if words.next().is_some() {
        return Some(USAGE);
    }
    let setting = if action.eq_ignore_ascii_case("on") {
        Some(true)
    } else if action.eq_ignore_ascii_case("off") {
        Some(false)
    } else if action.eq_ignore_ascii_case("status") {
        None
    } else {
        return Some(USAGE);
    };
    Some(match server.live_chat_mute(id, setting) {
        Some(true) => "chatmute: ordinary text muted",
        Some(false) => "chatmute: ordinary text open",
        None => "chatmute: no live player with that ID",
    })
}

/// Stop only on the physical server stdin, without admitting the option to shared command ingress.
fn stdin_stop_preserving_required(
    cfg: &Config, console: &mut Console<LuaRuntime>, line: &str,
) -> Option<String> {
    let mut words = line.split_ascii_whitespace();
    if !words.next()?.eq_ignore_ascii_case("stop") || !words.next()?.eq_ignore_ascii_case("--preserve-required") {
        return None;
    }
    let name = match (words.next(), words.next()) {
        (Some(name), None) if !name.starts_with('[') => name,
        _ => return Some("usage: stop --preserve-required <exact-resource>".into()),
    };
    let required: Vec<_> = cfg.required_names().collect();
    let Some(manager) = console.resources.as_mut() else {
        return Some("guarded stop refused: resources are off".into());
    };
    Some(match manager.stop_preserving_required(name, &required) {
        Ok(()) => "guarded stop completed".into(),
        Err(reason) => format!("guarded stop refused: {reason}"),
    })
}

/// Report only process-lifetime aggregate removals, directly on host stdin.
fn stdin_departures(server: &Server, line: &str) -> Option<String> {
    let mut words = line.split_whitespace();
    if !words.next()?.eq_ignore_ascii_case("departures") {
        return None;
    }
    if words.next().is_some() {
        return Some("usage: departures".into());
    }
    let (bye, inactive) = server.departure_counts();
    Some(format!("departures: bye={bye} inactivity={inactive}"))
}

/// Report only the live running bits, never the configured names. This is actual stdin only.
fn stdin_required_status(cfg: &Config, console: &Console<LuaRuntime>, line: &str) -> Option<String> {
    let mut words = line.split_whitespace();
    if !words.next()?.eq_ignore_ascii_case("required-status") {
        return None;
    }
    if words.next().is_some() {
        return Some("usage: required-status".into());
    }

    let running = |name: &str| console.resources.as_ref().is_some_and(|m| m.is_running(name));
    if cfg.required_resources.is_empty() {
        return Some(match cfg.required_status(running) {
            None => "required resources: unconfigured",
            Some(true) => "required resource: running",
            Some(false) => "required resource: not-running",
        }.into());
    }

    // Config already bounds the plural list to at most 16 names in its declared order.
    let mut status = String::from("required resources:");
    for (index, name) in cfg.required_names().enumerate() {
        use std::fmt::Write as _;
        let position = index + 1;
        let state = if running(name) { "running" } else { "not-running" };
        write!(status, " {position}={state}").expect("writing to String cannot fail");
    }
    Some(status)
}

/// Check only a bounded exact registry key. Never dispatch or invoke the export.
fn stdin_export_check(console: &Console<LuaRuntime>, line: &str) -> Option<&'static str> {
    let mut words = line.split_ascii_whitespace();
    if !words.next()?.eq_ignore_ascii_case("exportcheck") {
        return None;
    }
    let literal = |value: &str| value.len() <= 64 && value.bytes().all(|b| b.is_ascii_graphic());
    let (Some(resource), Some(name), None) = (words.next(), words.next(), words.next()) else {
        return Some("usage: exportcheck <exact-resource> <literal-export>");
    };
    if !literal(resource) || !literal(name) {
        return Some("usage: exportcheck <exact-resource> <literal-export>");
    }
    let registered = console.resources.as_ref().is_some_and(|manager|
        manager.runtime().has_registered_export(resource, name));
    Some(if registered { "exportcheck: registered" } else { "exportcheck: not registered" })
}

/// Detailed command inventory is only handled at the stdin boundary.
fn stdin_resource_commands(console: &mut Console<LuaRuntime>, line: &str) -> Option<Vec<String>> {
    let mut words = line.split_ascii_whitespace();
    if !words.next()?.eq_ignore_ascii_case("cmdlist") || !words.next()?.eq_ignore_ascii_case("--resource") {
        return None;
    }
    let resource = match (words.next(), words.next(), words.next()) {
        (Some(flag), Some(resource), None)
            if flag.eq_ignore_ascii_case("--measure") || flag.eq_ignore_ascii_case("--report") =>
        {
            let Some(manager) = console.resources.as_mut() else {
                return Some(vec!["Error: resources are off".into()]);
            };
            if !manager.is_running(resource) {
                return Some(vec!["Error: the selected resource is not running".into()]);
            }
            let rt = manager.runtime_mut();
            let result = if flag.eq_ignore_ascii_case("--measure") {
                rt.start_runtime_measurement(resource).map(|()| "Runtime measurement started".into())
            } else {
                rt.finish_runtime_measurement(resource).map(|m| {
                    format!("Runtime measurement: slices={} total_us={} max_us={} error_lines={}", m.slices, m.total_us, m.max_us, m.error_lines)
                })
            };
            return Some(vec![result.unwrap_or_else(|e| format!("Error: {e}"))]);
        }
        (Some(flag), Some(resource), None) if flag.eq_ignore_ascii_case("--drift") => {
            let Some(manager) = console.resources.as_ref() else {
                return Some(vec!["Error: resources are off".into()]);
            };
            return Some(stdin_resource_drift(manager, resource));
        }
        (Some(resource), None, None) => resource,
        _ => return Some(vec!["Error: usage: cmdlist --resource <name>".into()]),
    };
    let Some(manager) = console.resources.as_ref() else {
        return Some(vec!["Error: resources are off".into()]);
    };
    if !manager.is_running(resource) {
        return Some(vec!["Error: the selected resource is not running".into()]);
    }
    let commands = manager.runtime().registered_resource_commands(resource);
    let mut lines = vec![format!("{} registered command(s)", commands.len())];
    lines.extend(commands.into_iter().map(|(name, restricted)| {
        let flag = if restricted { "restricted" } else { "unrestricted" };
        format!("  {name:?} (registered {flag})")
    }));
    Some(lines)
}

/// Compare only the active deployment and the last discovery snapshot. Neither
/// looking at changed files nor preparing a restart belongs in this query.
fn stdin_resource_drift(manager: &Manager<LuaRuntime>, name: &str) -> Vec<String> {
    use std::collections::BTreeSet;

    let Some(deployed) = manager.deployed(name) else {
        return vec!["Resource drift: the selected resource is not running".into()];
    };
    let scan = manager.discovery();
    let Some(scanned) = scan.get(name) else {
        return vec!["Resource drift: running; absent from the latest scan".into()];
    };
    if scanned.has_errors || scanned.manifest.is_none() {
        return vec!["Resource drift: running; latest scan is invalid".into()];
    }
    let (Some(active), Some(next)) = (&deployed.manifest, &scanned.manifest) else {
        return vec!["Resource drift: running; deployed manifest unavailable for comparison".into()];
    };
    let blocked = scan.activation_plan().blocked.iter().any(|item| item.name == name);
    let mut lines = vec![if blocked {
        "Resource drift: running; latest scan blocks activation".into()
    } else {
        "Resource drift: running; latest scan has a candidate".into()
    }];

    // Never render raw metadata, diagnostics, or paths. Dependency names are
    // escaped and capped independently of manifest size.
    fn describe<'a>(lines: &mut Vec<String>, label: &str, values: impl Iterator<Item = &'a str>, known_name: impl Fn(&str) -> bool) {
        const NAMES: usize = 8;
        const CHARS: usize = 32;
        let mut shown = Vec::new();
        let mut omitted = 0usize;
        let mut hidden = 0usize;
        for value in values {
            if !known_name(value) {
                hidden += 1;
                continue;
            }
            if shown.len() == NAMES {
                omitted += 1;
                continue;
            }
            let short: String = value.chars().take(CHARS).collect();
            let truncated = if short.len() < value.len() { " (name clipped)" } else { "" };
            shown.push(format!("{short:?}{truncated}"));
        }
        if omitted != 0 {
            shown.push(format!("{omitted} additional name(s) omitted"));
        }
        if hidden != 0 {
            shown.push(format!("{hidden} unresolved or non-name value(s) hidden"));
        }
        if !shown.is_empty() {
            lines.push(format!("  {label}: {}", shown.join(", ")));
        }
    }

    if active.dependencies != next.dependencies {
        let before: BTreeSet<_> = active.dependencies.iter().map(String::as_str).collect();
        let after: BTreeSet<_> = next.dependencies.iter().map(String::as_str).collect();
        if before == after {
            lines.push("  Dependency order or multiplicity changed".into());
        } else {
            let known_name = |value: &str| {
                !value.chars().any(|c| matches!(c, '/' | '\\' | ':'))
                    && (manager.is_running(value) || scan.get(value).is_some())
            };
            describe(&mut lines, "Dependencies added", after.difference(&before).copied(), known_name);
            describe(&mut lines, "Dependencies removed", before.difference(&after).copied(), known_name);
        }
    }
    for (changed, label) in [
        (deployed.server_scripts != scanned.server_scripts, "Ordered server entries changed"),
        (deployed.shared_scripts != scanned.shared_scripts, "Ordered shared entries changed"),
        (deployed.client_scripts != scanned.client_scripts, "Ordered client entries changed"),
        (deployed.files != scanned.files, "Resolved files changed"),
        (deployed.path != scanned.path, "Resource location changed"),
        (deployed.borrowed != scanned.borrowed, "Location of scripts from other resources changed"),
        (active.metadata != next.metadata, "Manifest metadata or declarations changed"),
    ] {
        if changed {
            lines.push(format!("  {label}"));
        }
    }
    if lines.len() == 1 {
        lines.push("  No drift in the compared manifest fields".into());
    }
    lines
}

fn stdin_restart_preview(console: &Console<LuaRuntime>, line: &str) -> Option<Vec<String>> {
    let mut words = line.split_ascii_whitespace();
    if !words.next()?.eq_ignore_ascii_case("restart") || !words.next()?.eq_ignore_ascii_case("--check") {
        return None;
    }
    // With no third token this is an ordinary restart of a resource named --check.
    let resource = words.next()?;
    if words.next().is_some() || (resource.starts_with('[') && resource.ends_with(']')) {
        return Some(vec!["Error: usage: restart --check <exact-resource-name>".into()]);
    }
    let Some(manager) = console.resources.as_ref() else {
        return Some(vec!["Error: resources are off".into()]);
    };
    Some(match manager.preview_restart_details(resource) {
        Ok(preview) => {
            let lua = if preview.target_lua_checked { "target Lua preflight passed" } else { "no target Lua entries checked" };
            let js = if preview.target_js_staged { "; target JavaScript entries staged (syntax not checked)" } else { "" };
            let mut dependencies = String::new();
            if preview.dependencies_prepared != 0 {
                let lua = if preview.dependency_lua_checked { "Lua preflight passed" } else { "no Lua entries checked" };
                let js = if preview.dependency_js_staged { ", JavaScript entries staged (syntax not checked)" } else { "" };
                dependencies = format!("; {} dependencies to activate: {lua}{js}", preview.dependencies_prepared);
            }
            vec![format!("Restart preview: {lua}{js}{dependencies}; would stop in order: {:?}", preview.stop_order)]
        }
        Err(event) => vec![format!("Restart preview: {event}")],
    })
}

/// A stdin line "quit" stops the server cleanly (Bye to everyone). Ctrl+C or killing the process
/// generally makes players time out; direct Linux SIGTERM is handled separately. Every other line is passed to the main
/// loop as a console command.
fn stdin_console() -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    let spawned = std::thread::Builder::new().name("stdin".into()).spawn(move || {
        let mut line = String::new();
        while std::io::stdin().read_line(&mut line).map(|n| n > 0).unwrap_or(false) {
            if let Some(reason) = quit_reason(&line) {
                if let Ok(mut r) = QUIT_REASON.lock() {
                    *r = reason;
                }
                STOP.store(true, Ordering::Relaxed);
                return;
            }
            if tx.send(std::mem::take(&mut line)).is_err() {
                return;
            }
        }
    });
    if let Err(e) = spawned {
        println!("no console: {e}");
    }
    rx
}

/// SixM: scans the resources folder (if any), runs server.cfg (if any) through the console, then applies
/// the startup convars to `cfg` and seals them.
/// SixM v0.4: where resources' key-value stores (`SetResourceKvp`) live, one file per resource (in the
/// working folder, next to the identity file). Back it up with the server's data.
const KVP_DIR: &str = revived_server::backup::KVP_DIR;

/// SixM v0.3: where the server keeps its identity scope when the config sets none (in its working folder).
const SCOPE_FILE: &str = revived_server::backup::SCOPE_FILE;

/// The scope in `path` (64 hex digits on the first line that isn't a comment), or a new random one written there.
/// A file that can't be read or parsed is an error: replacing it would change every player's identifier.
fn load_or_create_scope(path: &std::path::Path) -> Result<[u8; 32], String> {
    match std::fs::read_to_string(path) {
        Ok(text) => text
            .lines()
            .map(str::trim)
            .find(|l| !l.is_empty() && !l.starts_with('#'))
            .and_then(revived_net::proto::parse_hex32)
            .ok_or_else(|| "expected 64 hex digits".to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let scope = revived_net::identity::random_bytes::<32>().map_err(|e| e.to_string())?;
            let text = format!(
                "{}\n# SixM server identity scope: players' sixm: identifiers on this server are derived under it.\n\
                 # Keep it to keep their identifiers (and the roles bound to them); it is not a secret.\n",
                revived_net::proto::hex32(&scope)
            );
            std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .and_then(|mut f| std::io::Write::write_all(&mut f, text.as_bytes()))
                .map_err(|e| format!("can't create it: {e}"))?;
            Ok(scope)
        }
        Err(e) => Err(e.to_string()),
    }
}

fn boot_console(cfg: &mut Config, commands: &[Vec<String>], saved: &mut SavedEntities, log: &dyn Fn(String)) -> Result<Console<LuaRuntime>, String> {
    let resources = if cfg.resources.is_empty() {
        None
    } else {
        let root = std::path::Path::new(&cfg.resources);
        let mut rt = LuaRuntime::new(root, Limits::default());
        rt.set_kvp_dir(Some(std::path::PathBuf::from(KVP_DIR)));
        // SixM: the working folder holds the server's keys, config and saves (docs/sixm/files.md).
        rt.engine().protect_files([".", &cfg.server_cfg].into_iter().filter(|p| !p.is_empty()).map(Into::into).collect());
        // SixM: entities scripts saved, before server.cfg starts their resources.
        let (kept, lines) = SavedEntities::open(std::path::Path::new(KVP_DIR));
        lines.into_iter().for_each(log);
        rt.set_saved_entities(kept.known());
        *saved = kept;
        let m = Manager::new(root, rt);
        let found = m.discovery();
        for d in &found.diagnostics {
            log(format!("resources: {d}"));
        }
        log(format!(
            "resources: {} found in {}, {} can start (server Lua scripts run here; client and shared scripts go to players)",
            found.resources.len(),
            cfg.resources,
            found.activation_plan().order.len()
        ));
        Some(m)
    };
    let (perms, problem) = Perms::new_checked(cfg.roles.clone());
    if let Some(e) = problem {
        log(format!("permissions: {e}"));
    }
    let mut perms = perms;
    for line in revived_server::config::perms::STOCK_ACES {
        perms.console(line);
    }
    // Relative exec paths start in the server's working folder, its data folder.
    let mut console = Console::new(perms, resources, ".");
    console.web = revived_server::console::Web { assets: cfg.assets, info_pages: cfg.info_pages };
    // SixM v0.5: bans and the allowlist, before server.cfg (which may set sv_allowlist).
    let access = revived_server::admin::Access::load(revived_server::admin::BANS_FILE, revived_server::admin::ALLOWLIST_FILE)?.with_requests(revived_server::admin::REQUESTS_FILE)?;
    log(format!(
        "access: {} bans in {}, {} on the allowlist in {}",
        access.bans().count(),
        revived_server::admin::BANS_FILE,
        access.allowed().count(),
        revived_server::admin::ALLOWLIST_FILE
    ));
    console.access = access.shared();
    // SixM v0.6: what the server remembers of its players.
    let (records, lines) = revived_server::records::Records::open(std::path::Path::new(KVP_DIR), cfg.records);
    lines.into_iter().for_each(log);
    console.records = records.shared();
    let hosts_error = format!("{}: ", revived_server::hosts::CONVAR_NAME);
    let mut refused = None;
    let mut say = |from: &str, lines: Vec<String>| {
        for l in lines {
            if l.contains(&hosts_error) {
                refused = Some(format!("{from}: {l}"));
            }
            log(l);
        }
    };
    // SixM v0.4: archived convars first, so everything after them wins.
    {
        use revived_server::convar::ARCHIVE_FILE;
        match std::fs::read_to_string(ARCHIVE_FILE) {
            Ok(text) => say(ARCHIVE_FILE, console.load_archived(&text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            // Going on would write a new one over it.
            Err(e) => return Err(format!("can't read {ARCHIVE_FILE}: {e}")),
        }
    }
    say("the command line", console.command_line(commands, true, ""));
    if !cfg.server_cfg.is_empty() {
        std::fs::metadata(&cfg.server_cfg).map_err(|e| format!("can't read {}: {e}", cfg.server_cfg))?;
        say(&cfg.server_cfg, console.exec(&cfg.server_cfg));
    }
    say("the command line", console.command_line(commands, false, &cfg.server_cfg));
    // SixM (protocol 29): a rule with a mistake would otherwise leave the server open to every host.
    if let Some(l) = refused {
        return Err(l);
    }
    if console.convars.value(revived_server::rcon::PASSWORD).is_some_and(|v| !v.is_empty()) {
        let more = console.convars.value(revived_server::rcon::ALLOWED).filter(|v| !v.trim().is_empty());
        log(match more {
            None => "rcon: the remote console is on, for programs on this machine only".into(),
            Some(v) => format!("rcon: WARNING: the remote console is on for this machine and {v}. It is not encrypted: anyone on the way can read the password. Use it through a VPN or an SSH tunnel."),
        });
    }
    if let Some(v) = console.convars.value(revived_server::hosts::CONVAR).filter(|v| !v.trim().is_empty()) {
        log(format!("access: only games running on {v} may join ({})", revived_server::hosts::CONVAR_NAME));
    }
    if let Some(v) = console.convars.value("sv_maxclients") {
        cfg.max_players = v.parse().expect("checked when set");
    }
    if let Some(v) = console.convars.value("sv_hostname") {
        cfg.name = revived_net::proto::info::clean(v, revived_net::proto::info::MAX_SERVER_NAME);
    }
    console.convars.seal();
    console.convars.take_changed();
    // SixM v0.3: names are typed by players; identifiers are proven.
    let named = console.perms.name_grants();
    if !named.is_empty() {
        log(format!(
            "permissions: WARNING: {} grant(s) trust a bare player name, which anyone can type while that player is off ({}). \
             Bind roles to identifiers instead: `add_principal identifier.sixm:<id> group.admin` (each player's id is in their join line)",
            named.len(),
            named.iter().take(3).cloned().collect::<Vec<_>>().join("; ")
        ));
    }
    Ok(console)
}

/// SixM v0.4: writes archived convars (`seta`) if they changed. `false`: it failed, and they wait for the next time.
fn save_archived(console: &mut Console<LuaRuntime>, log: &dyn Fn(String)) -> bool {
    use revived_server::convar::ARCHIVE_FILE;
    let Some(text) = console.convars.take_unsaved() else { return true };
    match revived_server::settings::write_atomic(std::path::Path::new(ARCHIVE_FILE), &text, None) {
        Ok(()) => true,
        Err(e) => {
            log(format!("convars: {e}; trying again in a minute"));
            console.convars.not_saved();
            false
        }
    }
}

/// SixM v0.4: convars the running server follows. `sv_hostname` renames it in the server list.
fn apply_convars(console: &mut Console<LuaRuntime>, server: &mut Server, log: &dyn Fn(String)) {
    for name in console.convars.take_changed() {
        if name == "sv_hostname" {
            server.set_name(console.convars.value(&name).unwrap_or_default());
            log(format!("server name is now {:?}", server.config().name));
        }
    }
}

/// A parent that writes stdin as UTF-8 with a byte-order mark (PowerShell with a UTF-8
/// console input encoding) puts U+FEFF before the first line. `trim` keeps it.
/// SixM v0.6: `quit <reason>`: `Some(reason)` (empty for a bare `quit`).
fn quit_reason(line: &str) -> Option<String> {
    let line = line.trim_start_matches('\u{feff}').trim();
    let rest = line.strip_prefix("quit")?;
    if rest.is_empty() {
        return Some(String::new());
    }
    rest.starts_with(char::is_whitespace).then(|| rest.trim().trim_matches('"').to_string())
}

#[cfg(test)]
fn is_quit(line: &str) -> bool {
    quit_reason(line).is_some()
}

#[cfg(test)]
mod tests {
    use super::{is_quit, load_or_create_scope, quit_reason, SCOPE_FILE};

    #[test]
    fn chatmute_stdin_requires_exact_action_and_live_id() {
        use super::{stdin_chat_mute, version, Config, Server};
        let mut server = Server::new(Config::default(), version());
        assert_eq!(stdin_chat_mute(&mut server, "status"), None);
        for wrong in ["chatmute", "chatmute +1 on", "chatmute 0 on", "chatmute 256 off",
            "chatmute 1 maybe", "chatmute 1 on extra"] {
            assert_eq!(stdin_chat_mute(&mut server, wrong), Some("usage: chatmute <live-id> on|off|status"));
        }
        assert_eq!(stdin_chat_mute(&mut server, "CHATMUTE 1 ON"), Some("chatmute: no live player with that ID"));
        assert_eq!(stdin_chat_mute(&mut server, "chatmute 1 status"), Some("chatmute: no live player with that ID"));
    }

    #[test]
    fn maintenance_admissions_stdin_parses_exact_actions() {
        use super::{stdin_admissions, version, Config, Server};
        let mut server = Server::new(Config::default(), version());
        assert_eq!(stdin_admissions(&mut server, "admissions status"), Some("admissions: open"));
        assert_eq!(stdin_admissions(&mut server, "admissions pause extra"), Some("usage: admissions pause|resume|status"));
        assert!(!server.admissions_paused());
        assert_eq!(stdin_admissions(&mut server, " ADMISSIONS PAUSE "), Some("admissions: paused"));
        assert_eq!(stdin_admissions(&mut server, "admissions"), Some("usage: admissions pause|resume|status"));
        assert_eq!(stdin_admissions(&mut server, "restart_server"), None);
        assert!(server.admissions_paused());
        assert_eq!(stdin_admissions(&mut server, "admissions resume"), Some("admissions: open"));
    }

    #[test]
    fn scope_file_is_created_once_and_kept() {
        let d = std::env::temp_dir().join(format!("sixm-scope-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join(SCOPE_FILE);
        let a = load_or_create_scope(&p).unwrap();
        assert_eq!(load_or_create_scope(&p).unwrap(), a);
        std::fs::write(&p, "garbage\n").unwrap();
        assert!(load_or_create_scope(&p).is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "garbage\n", "a bad file is left alone");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn quit_ignores_line_ending_and_byte_order_mark() {
        for line in ["quit\n", "quit\r\n", " quit ", "\u{feff}quit\r\n"] {
            assert!(is_quit(line), "{line:?}");
        }
        for line in ["", "\n", "quitx\n", "q uit", "\u{feff}\n"] {
            assert!(!is_quit(line), "{line:?}");
        }
        assert_eq!(quit_reason("quit\r\n").as_deref(), Some(""));
        assert_eq!(quit_reason("quit  \"moving hosts\" \r\n").as_deref(), Some("moving hosts"));
        assert_eq!(quit_reason("quitting now"), None);
    }
}
