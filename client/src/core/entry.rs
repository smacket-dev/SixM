//! revived.dll's entry under larp.
//!
//! `DllMain` only starts the `revived-main` thread (nothing else may run under the loader lock).
//! That thread:
//! 1. reads `revived.toml` next to the DLL plus `REVIVED_*` env (core `config`); opens `revived.log`
//!    next to the DLL (or `REVIVED_LOG`) and logs the version and larp.exe's SHA-256;
//! 2. **stays off** unless a server is set: one log line, and the thread ends;
//! 3. waits for larp to map the title (`larp-image-*.dll`, A65) and hands its base to `game::mem`;
//! 4. starts the net thread and runs the tick at `tick_hz` against `RealGame`: no title code is hooked,
//!    and game memory is only written with `puppets` on (A68 test, off by default);
//! 5. every second writes the status file (`REVIVED_CLIENT_STATUS`, for the runner); every 5 s logs a
//!    summary and the budget line.

use std::ffi::c_void;
use std::fs::File;
use std::io::Write as _;
use std::net::ToSocketAddrs;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use windows_sys::Win32::Foundation::{BOOL, FALSE, HMODULE, TRUE};
use windows_sys::Win32::System::LibraryLoader::{DisableThreadLibraryCalls, GetModuleFileNameW};
use windows_sys::Win32::System::ProcessStatus::{EnumProcessModules, GetModuleBaseNameW};
use windows_sys::Win32::System::SystemServices::{DLL_PROCESS_ATTACH, DLL_PROCESS_DETACH};
use windows_sys::Win32::System::Threading::{CreateThread, GetCurrentProcess};

use super::tick::Ticker;
use super::config::Config;
use super::session::Session;
use crate::game::mem;
use crate::game::real::RealGame;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

static OUR_MODULE: AtomicUsize = AtomicUsize::new(0);

struct Log {
    start: Instant,
    file: Mutex<Option<File>>,
}

impl Log {
    fn line(&self, msg: &str) {
        // SixM v0.6: the last log lines end every crash report (redacted there), as what led up to it.
        sixm_crash::breadcrumb(msg);
        if let Ok(mut f) = self.file.lock() {
            if let Some(f) = f.as_mut() {
                let _ = writeln!(f, "[{:9.3}] {msg}", self.start.elapsed().as_secs_f64());
                let _ = f.flush();
            }
        }
    }
}

fn module_path(module: HMODULE) -> String {
    let mut buf = [0u16; 1024];
    // SAFETY: our buffer and its length.
    let n = unsafe { GetModuleFileNameW(module, buf.as_mut_ptr(), buf.len() as u32) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

fn sha256_file(path: &str) -> Option<[u8; 32]> {
    let bytes = std::fs::read(path).ok()?;
    Some(Sha256::digest(&bytes).into())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The base of the title image the host maps under a name with `prefix`, if it is mapped.
fn title_image(prefix: &str) -> Option<(usize, String)> {
    let mut handles = vec![std::ptr::null_mut::<c_void>(); 1024];
    let mut needed = 0u32;
    // SAFETY: our buffer and its size in bytes.
    if unsafe { EnumProcessModules(GetCurrentProcess(), handles.as_mut_ptr(), (handles.len() * 8) as u32, &mut needed) } == 0 {
        return None;
    }
    let count = (needed as usize / 8).min(handles.len());
    handles[..count].iter().find_map(|&h| {
        let mut name = [0u16; 260];
        // SAFETY: our buffer and its length.
        let n = unsafe { GetModuleBaseNameW(GetCurrentProcess(), h, name.as_mut_ptr(), name.len() as u32) } as usize;
        let name = String::from_utf16_lossy(&name[..n]);
        name.to_ascii_lowercase().starts_with(prefix).then_some((h as usize, name))
    })
}

fn write_status(path: &str, json: &str) {
    let tmp = format!("{path}.tmp");
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

unsafe extern "system" fn main_thread(_: *mut c_void) -> u32 {
    let epoch = Instant::now();
    let dll = module_path(OUR_MODULE.load(Ordering::Relaxed) as HMODULE);
    let dir = std::path::Path::new(&dll).parent().map(|p| p.to_path_buf()).unwrap_or_default();

    // SixM: SIXM_* settings onto REVIVED_*, and sixm.toml / sixm.log (client/src/sixm/names.rs).
    let aliased = crate::sixm::names::alias_env();
    let mut config_note: String;
    let cfg = {
        let file = crate::sixm::names::config_file(&dir); // SixM
        let mut c = match std::fs::read_to_string(&file) {
            Ok(text) => match Config::parse(&text) {
                Ok(c) => {
                    config_note = format!("config {}", file.display());
                    Some(c)
                }
                Err(e) => {
                    config_note = format!("{e}: SixM stays off"); // SixM: name
                    None
                }
            },
            Err(_) => {
                config_note = "no sixm.toml".into(); // SixM: name
                Some(Config::default())
            }
        };
        if let Some(cc) = c.as_mut() {
            if let Err(e) = cc.apply_env(|k| std::env::var(k).ok()) {
                config_note = format!("{e}: SixM stays off"); // SixM: name
                c = None;
            }
        }
        c
    };
    let log_path = cfg.as_ref().and_then(|c| c.log.clone()).unwrap_or_else(|| dir.join(crate::sixm::names::LOG).display().to_string()); // SixM: name
    let log = Arc::new(Log { start: epoch, file: Mutex::new(File::create(&log_path).ok()) });
    let exe = module_path(std::ptr::null_mut());
    let exe_hash = sha256_file(&exe);
    log.line(&format!("SixM {VERSION} loaded from {dll} ({aliased} SIXM_* setting(s))")); // SixM: name
    // SixM (protocol 29): what the game runs on.
    let host = crate::sixm::host::profile(&exe);
    log.line(&format!("host: {} ({exe}) SHA-256 {}", host.label, exe_hash.map(|h| hex(&h)).unwrap_or("unreadable".into())));
    log.line(&config_note);
    let Some(cfg) = cfg else { return 0 };
    // SixM v0.6: panics and unhandled faults become redacted local reports (client/src/sixm/crash.rs).
    log.line(&crate::sixm::crash::install(&dir, VERSION));
    // SixM: VODKA ends with TerminateProcess; send the parting Bye first (client/src/sixm/exit.rs).
    log.line(&crate::sixm::exit::install().unwrap_or_else(|e| format!("sixm: no clean leave on TerminateProcess ({e})")));
    // A121: split screen's one controller per game, before the title starts reading pads.
    if let Some(pad) = cfg.pad {
        log.line(&match super::pads::install(pad) {
            Ok(note) => {
                if matches!(pad, super::pads::Pad::Slot(_)) {
                    // 0.0.67: nobody watches this game's title screen; continue past it with A until in the world.
                    super::pads::set_auto_continue(true);
                    format!("{note}; auto-continue: A on this controller every 2 s until in the world")
                } else {
                    note
                }
            }
            Err(e) => format!("controllers: can't limit this game to one ({e}); it reads them all"),
        });
    }
    if !cfg.active() {
        log.line(if cfg.enabled { "off: no server set (revived.toml `server` or REVIVED_SERVER)" } else { "off: enabled = false" });
        return 0;
    }
    let server = match cfg.server.to_socket_addrs().ok().and_then(|mut a| a.next()) {
        Some(a) => a,
        None => {
            log.line(&format!("off: can't resolve server {:?}", cfg.server));
            return 0;
        }
    };
    // SixM: a relay of the server's address family (docs/sixm/hosting.md); a bad one is logged and ignored.
    let relay = if cfg.relay.is_empty() {
        None
    } else {
        match cfg.relay.to_socket_addrs().ok().and_then(|mut a| a.find(|a| a.is_ipv4() == server.is_ipv4())) {
            Some(a) => Some(a),
            None => {
                log.line(&format!("relay {:?} can't be resolved to an address like the server's; joining directly only", cfg.relay));
                None
            }
        }
    };

    // Wait for the title image (larp maps it a few hundred ms after loading mods; A65).
    let wait = Instant::now();
    let base = loop {
        if let Some((b, name)) = title_image(host.image_prefix) {
            log.line(&format!("title image {name} at {b:#x}"));
            break b;
        }
        if wait.elapsed() > Duration::from_secs(600) {
            log.line(&format!("off: {} didn't map the game (no {}*.dll) in 10 minutes", host.label, host.image_prefix));
            super::pads::set_auto_continue(false);
            return 0;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    // SixM (protocol 29): nothing reads or changes a game version SixM has no addresses for.
    let Some(build) = crate::sixm::host::find_build(crate::sixm::host::BUILDS, |rva, out| mem::read_into(base + rva, out)) else {
        let why = crate::sixm::host::unknown_build(host);
        log.line(&format!("off: {why}"));
        super::pads::set_auto_continue(false);
        // The player sees why too, also with the overlay off: it shows this one line and reads nothing.
        let olog = log.clone();
        crate::overlay::win::start(Arc::new(Mutex::new(crate::overlay::Frame { hud: why, ..Default::default() })), move |l| olog.line(&l));
        return 0;
    };
    let addon_loader = crate::sixm::host::loaded(sixm_assets::addons::LOADER_DLL);
    let game_host = crate::sixm::host::report(host, crate::sixm::host::file_version(&exe), exe_hash, build.version, addon_loader);
    log.line(&format!("runs on {}", game_host.label()));
    mem::set_base(base);
    let dedicated = cfg.puppets && std::env::var("REVIVED_DEDICATED").as_deref() == Ok("1");
    let mut dedicated_ready = false;
    if dedicated {
        if let Some(path) = std::env::var_os("REVIVED_PRESETS") {
            let result = crate::game::menu::load_presets(std::path::Path::new(&path));
            log.line(&format!("preset import: {result:?}"));
        }
        match crate::game::dedicated::install(base) {
            Ok(()) => { dedicated_ready = true; log.line("dedicated: validated Xbox home callback installed"); }
            Err(e) => log.line(&format!("dedicated disabled: {e}")),
        }
    }
    // B92: frame mode (session tick from the look_pull hook) is the default; REVIVED_TICK_ON_FRAME=0 or
    // REVIVED_GAME_THREAD=0 keeps the tick on revived-main (see core::tick::hook_modes).
    let (game_thread, tick_on_frame) = super::tick::hook_modes(
        std::env::var("REVIVED_TICK_ON_FRAME").ok().as_deref(),
        std::env::var("REVIVED_GAME_THREAD").ok().as_deref(),
    );
    let mut frame_hooked = false;
    if game_thread && !host.frame_hook {
        log.line(&format!("game-thread hook: not used on {}", host.label));
    }
    if game_thread && host.frame_hook {
        match super::frame::install(base) {
            Ok(()) => {
                frame_hooked = true;
                let writes = cfg.puppets;
                crate::game::puppet::FRAME_WRITES.store(writes, Ordering::Relaxed);
                log.line(if writes {
                    "game-thread hook: look_pull entry hooked; puppet writes happen there (frame mode)"
                } else {
                    "game-thread hook: look_pull entry hooked (counting calls only)"
                });
            }
            Err(e) => log.line(&format!("game-thread hook: not installed: {e}")),
        }
    }
    let mut last_calls = 0u64;
    if std::env::var("REVIVED_TRACE_PEDS").is_ok_and(|v| v == "1") {
        let tlog = log.clone();
        let _ = std::thread::Builder::new()
            .name("revived-trace".into())
            .spawn(move || crate::game::trace::run(crate::game::real::LOCAL_PLAYER, move |l| tlog.line(&l)));
    }

    let (to_tick, from_net) = channel();
    let (to_net, from_tick) = channel();
    // Never set: larp ends the process without unloading mods. The leave on exit is the parting Bye
    // that DllMain sends on DLL_PROCESS_DETACH (core/parting.rs).
    let stop = Arc::new(AtomicBool::new(false));
    // SixM v0.3: the player's persistent key (servers derive the player's `sixm:` identifier from it). A file
    // that can't be read is left alone and this session plays under a throwaway identity.
    let id_file = crate::sixm::names::identity_file(&dir);
    let identity = match revived_net::Identity::load_or_create(&id_file) {
        Ok((id, created)) => {
            log.line(&format!("identity {} {}", if created { "created in" } else { "from" }, id_file.display()));
            id
        }
        Err(e) => {
            log.line(&format!("identity: {e}; playing under a temporary identity (servers won't know you as before)"));
            match revived_net::Identity::generate() {
                Ok(id) => id,
                Err(e) => {
                    log.line(&format!("off: {e}"));
                    return 0;
                }
            }
        }
    };
    let link_cfg = revived_net::ClientConfig {
        name: cfg.name.clone(),
        password: String::new(), // each server gets its own
        version: version(),
        exe_sha256: exe_hash.unwrap_or([0; 32]),
        identity,
        game_host,
    };
    // SixM (protocol 27): the key this server must prove: the one the launcher checked, or the one remembered here.
    let trust = match (cfg.server_key.as_str(), revived_net::proto::parse_hex32(&cfg.server_key)) {
        (text, None) if !text.is_empty() => Err("server_key (SIXM_SERVER_KEY) isn't 64 hex digits".to_string()),
        (_, accepted) => {
            let name = cfg.server.trim().to_ascii_lowercase();
            revived_net::known::Trust::new(&crate::sixm::names::known_servers_file(&dir), &name, server, accepted).map_err(|e| e.to_string())
        }
    };
    // SixM: the server's files and pages (TCP, same port number) and uploads to it, once it proved its key: a server the
    // player didn't accept must not get to show pages in the game.
    let (alog, astop, adir) = (log.clone(), stop.clone(), dir.clone());
    let mut on_server = None;
    let at = move |to: Option<(std::net::SocketAddr, [u8; 32], String)>| {
        // SixM v0.4: the player left with the console's `disconnect`, `connect` or `quit`.
        let Some((server, key, files)) = to else {
            on_server = None;
            crate::sixm::assets::stop();
            if let Ok(mut s) = crate::sixm::uploads::SERVER.lock() {
                *s = None;
            }
            return;
        };
        // Back on the same server (the net thread takes no other key): the download thread still runs.
        if on_server.replace((server, key, files.clone())) == Some((server, key, files.clone())) {
            crate::sixm::assets::check_again();
            return;
        }
        // SixM v0.4: resources' key-value stores are kept per server.
        if let Ok(mut k) = crate::sixm::scripts::SERVER_KEY.lock() {
            *k = Some(key);
        }
        // SixM v0.6: screenshots and crash reports (client/src/sixm/uploads.rs).
        if let Ok(mut s) = crate::sixm::uploads::SERVER.lock() {
            *s = Some(server);
        }
        if let Ok(mut f) = crate::sixm::uploads::FILES.lock() {
            *f = sixm_assets::Url::parse(&files).ok();
        }
        // SixM v0.4: resources' files and streamed assets.
        if std::env::var("SIXM_ASSETS").map_or(true, |v| v != "0") {
            let cache = adir.join("sixm-cache").join("assets");
            alog.line(&format!("assets on: kept in {} (up to {} MiB)", cache.display(), crate::sixm::assets::cache_limit() >> 20));
            let log = alog.clone();
            crate::sixm::assets::start(server, key, &files, cache, astop.clone(), move |l| log.line(&l));
        } else {
            alog.line("assets off (SIXM_ASSETS=0)");
        }
    };
    let first = super::net::Target { server, relay, trust, password: cfg.password.clone() };
    let nlog = log.clone();
    let nstop = stop.clone();
    if let Err(e) = std::thread::Builder::new()
        .name("revived-net".into())
        .spawn(move || super::net::serve(first, link_cfg, epoch, to_tick, from_tick, nstop, true, at, crate::sixm::exit::quit, move |l| nlog.line(&l)))
    {
        log.line(&format!("off: can't start the net thread: {e}"));
        return 0;
    }
    log.line(&format!("tick at {} Hz on revived-main ({})", cfg.tick_hz, if cfg.puppets { "writes: puppets" } else { "read-only" }));

    let frame = Arc::new(Mutex::new(crate::overlay::Frame::default()));
    if cfg.overlay {
        let olog = log.clone();
        crate::overlay::win::start(frame.clone(), move |l| olog.line(&l));
    } else {
        log.line("overlay off (overlay = false / REVIVED_OVERLAY=0)");
    }
    let mut overlay_started = cfg.overlay;

    let mut session = Session::new();
    // SixM v0.4: the player's console: where `connect` looks up servers' keys, and the profiler's files go.
    let known = crate::sixm::names::known_servers_file(&dir);
    session.console = crate::sixm::console::Console::new(crate::sixm::console::screen());
    session.console.resolve = Some(Arc::new(move |name, password| crate::sixm::console::resolve(&known, name, password)));
    session.console.profiles = Some(crate::sixm::names::appdata_dir().unwrap_or_else(|| dir.clone()).join("profiles"));
    let game = RealGame::with_puppets(cfg.puppets && !dedicated);
    // B99: ambient sync (A80 does the game side through GameApi::ambient_*).
    session.ambient.on = cfg.ambient;
    if cfg.ambient {
        log.line("ambient sync ON (B99): offering to host; the host's traffic and peds go to the game");
    }
    // SixM v0.4: the server's client scripts, with downloads kept next to the DLL. SIXM_SCRIPTS=0 turns them off.
    if std::env::var("SIXM_SCRIPTS").map_or(true, |v| v != "0") {
        let cache = dir.join("sixm-cache").join("resources");
        log.line(&format!("client scripts on (Lua); downloads kept in {}", cache.display()));
        let mut scripts = crate::sixm::scripts::Scripts::new(Some(cache)).with_overlay(cfg.overlay);
        // Key bindings for script key mappings are the player's, kept beside the menu's settings.
        if let Some(dir) = crate::sixm::names::appdata_dir() {
            scripts = scripts.with_key_bindings(dir.join("key-bindings.tsv")).with_kvp(dir.join("kvp"));
        }
        // SixM v0.6: crash reports are offered on join only as the player chose (crash_reports in sixm.toml).
        if let Some(r) = crate::sixm::crash::reports() {
            log.line(&format!("crash reports: {:?} when joining a server", cfg.crash_reports).to_lowercase());
            scripts = scripts.with_crash_reports(r, cfg.crash_reports);
        }
        session.scripts = Some(scripts);
    } else {
        log.line("client scripts off (SIXM_SCRIPTS=0)");
    }
    session.puppets_on = cfg.puppets && !dedicated;
    session.body_scope.enabled = cfg.stream_players; // SixM: independent of the server mode
    if session.puppets_on {
        log.line("puppets ON (A68 test): nearby peds are borrowed as bodies for other players; this writes game memory");
    }
    // B92: the tick lives in a Ticker; in frame mode the look_pull hook runs it on the game's thread.
    let ticker = Arc::new(Mutex::new(Ticker::new(session, game, cfg.tick_hz, from_net, to_net)));
    let frame_mode = frame_hooked && tick_on_frame;
    if frame_mode {
        super::frame::set_ticker(ticker.clone(), epoch);
        log.line("tick on the game thread (frame mode): the look_pull hook ticks; revived-main takes over after 500 ms without a frame tick");
    } else if tick_on_frame {
        log.line("tick on the game thread requested but the frame hook isn't installed: ticking on revived-main");
    }
    let mut last_frame_ticks = 0u64;
    let mut last_report = None;
    let period = Duration::from_micros(1_000_000 / cfg.tick_hz as u64);
    let mut next = Instant::now();
    let mut next_status = Instant::now();
    let mut next_summary = Instant::now() + Duration::from_secs(5);
    let mut was_in_world = false;
    let mut stable_since = Instant::now();
    // REVIVED_RECORD_PATH: the local player's walk in revived-bot's path format, 10 lines a second.
    let mut record = std::env::var("REVIVED_RECORD_PATH").ok().and_then(|p| {
        let f = File::create(&p).ok();
        log.line(&format!("recording the local player's path to {p}: {}", if f.is_some() { "on" } else { "can't create it" }));
        f
    });
    let mut record_t0: Option<Instant> = None;
    let mut next_record = Instant::now();
    if let Some(f) = record.as_mut() {
        let _ = writeln!(f, "# revived-bot path recorded by SixM {VERSION}: t x y z heading move"); // SixM: name
    }
    loop {
        let now_us = epoch.elapsed().as_micros() as u64;
        let mut out_log = Lines::default();
        let mut status_json = None;
        let mut rec_line = None;
        {
            let mut guard = ticker.lock().unwrap_or_else(|e| e.into_inner());
            if super::tick::main_should_tick(frame_mode, now_us) {
                guard.step(now_us);
            }
            let t = &mut *guard;
            out_log.0.append(&mut t.lines);
            let (session, game, budget) = (&mut t.session, &mut t.game, &mut t.budget);
            if !session.in_world { stable_since = Instant::now(); }
            if dedicated_ready && session.in_world && stable_since.elapsed() >= Duration::from_secs(3) && !session.join_alerts.is_empty() {
                crate::game::dedicated::announce(session.join_alerts.drain(..));
            }
            if dedicated_ready {
                crate::game::dedicated::set_session(session.rtt_us, session.player_id);
                // SixM: publish the global roster and local body membership together.
                crate::game::dedicated::publish(&session.views, session.camera.as_ref(),
                    session.in_world && stable_since.elapsed() >= Duration::from_secs(3), &session.body_scope);
            }
            if cfg.overlay {
                if let Ok(mut f) = frame.lock() {
                    f.in_world = session.in_world;
                    f.hud = session.hud(VERSION);
                    f.ghosts.clone_from(&session.views);
                    f.camera = session.camera; // SixM v0.4: scripts' 3D text and markers
                }
            }
            // SixM: the way back to a lost server shows with the overlay off too; its window starts when first needed.
            let panel = session.rejoin_panel();
            let warning = session.warning_panel(); // SixM v0.6
            if (panel.is_some() || warning.is_some() || session.figures.is_some()) && !std::mem::replace(&mut overlay_started, true) {
                let olog = log.clone();
                crate::overlay::win::start(frame.clone(), move |l| olog.line(&l));
            }
            if overlay_started {
                if let Ok(mut f) = frame.lock() {
                    f.rejoin = panel;
                    f.warning = warning;
                    f.figures.clone_from(&session.figures); // SixM v0.4
                }
            }
            if record.is_some() && Instant::now() >= next_record {
                next_record = Instant::now() + Duration::from_millis(100);
                let t = record_t0.get_or_insert_with(Instant::now).elapsed().as_secs_f64();
                rec_line = session.path_line(t);
            }
            crate::sixm::pause::log_ignored(|l| out_log.line(l)); // SixM: pause blips (client/src/sixm/pause.rs)
            if session.in_world != was_in_world {
                was_in_world = session.in_world;
                // SixM: the "left" line says which check failed (game/real.rs out_of_world_why).
                out_log.line(&if was_in_world { "in the world".to_string() } else {
                    format!("left the world (loading, menu or cutscene): {}", crate::game::real::out_of_world_why())
                });
                if was_in_world && cfg.pad.is_some() {
                    super::pads::set_auto_continue(false);
                    out_log.line(&format!("auto-continue off: in the world ({} presses)", super::pads::AUTO_PRESSES.load(Ordering::Relaxed)));
                }
            }
            let now = Instant::now();
            if now >= next_summary {
                next_summary = now + Duration::from_secs(5);
                out_log.line(&session.summary());
                if game_thread {
                    let c = super::frame::CALLS.load(Ordering::Relaxed);
                    out_log.line(&format!(
                        "game-thread hook: {} calls in 5 s ({:.1}/s), thread {}, calls from other threads {}; our tick thread {}",
                        c - last_calls,
                        (c - last_calls) as f64 / 5.0,
                        super::frame::THREAD.load(Ordering::Relaxed),
                        super::frame::OTHER_THREAD_CALLS.load(Ordering::Relaxed),
                        unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() }
                    ));
                    last_calls = c;
                    if frame_mode {
                        let ft = super::tick::FRAME_TICKS.load(Ordering::Relaxed);
                        out_log.line(&format!(
                            "frame ticks: {} in 5 s, {} skipped (main held the lock)",
                            ft - last_frame_ticks,
                            super::tick::FRAME_BUSY.load(Ordering::Relaxed)
                        ));
                        last_frame_ticks = ft;
                    }
                    if cfg.puppets {
                        use crate::game::puppet as pp;
                        out_log.line(&format!(
                            "frame writes: {} applied, {} skipped busy, max {} us, copies {}",
                            pp::FRAME_APPLIED.load(Ordering::Relaxed),
                            pp::FRAME_BUSY.load(Ordering::Relaxed),
                            pp::FRAME_MAX_US.load(Ordering::Relaxed),
                            if pp::COPIES_OFF.load(Ordering::Relaxed) { "OFF (an apply took > 2 ms)" } else { "on" }
                        ));
                    }
                }
                if dedicated_ready {
                    out_log.line(&crate::game::dedicated::report());
                    if let Some(line) = crate::game::dedicated::take_menu_log() { out_log.line(&format!("menu: {line}")); }
                }
                if session.puppets_on {
                    session.puppet_lines = game.puppet_report();
                    for l in &session.puppet_lines {
                        out_log.line(l);
                    }
                    if game.puppets_lost > 0 {
                        out_log.line(&format!("puppets lost to the game and re-borrowed: {}", game.puppets_lost));
                    }
                }
                if let Some(r) = budget.take() {
                    out_log.line(&r.line());
                    last_report = Some(r);
                }
            }
            if let Some(path) = &cfg.status_file {
                if now >= next_status {
                    next_status = now + Duration::from_secs(1);
                    status_json = Some((path.clone(), session.status_json(VERSION, last_report.as_ref())));
                }
            }
        }
        for l in &out_log.0 {
            log.line(l);
        }
        if let (Some(f), Some(line)) = (record.as_mut(), rec_line) {
            let _ = writeln!(f, "{line}");
        }
        if let Some((path, json)) = status_json {
            write_status(&path, &json);
        }
        next += period;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
        } else {
            next = now;
        }
    }
}

/// Log lines gathered while the ticker is locked, written after it is released.
#[derive(Default)]
struct Lines(Vec<String>);

impl Lines {
    fn line(&mut self, msg: &str) {
        self.0.push(msg.to_string());
    }
}

fn version() -> [u16; 3] {
    let v: Vec<u16> = VERSION.split('.').map(|x| x.parse().unwrap_or(0)).collect();
    [v[0], v[1], v[2]]
}

/// # Safety
/// Called by the Windows loader.
#[no_mangle]
pub unsafe extern "system" fn DllMain(module: HMODULE, reason: u32, _: *mut c_void) -> BOOL {
    if reason == DLL_PROCESS_ATTACH {
        OUR_MODULE.store(module as usize, Ordering::Relaxed);
        // SAFETY: our own module handle.
        unsafe { DisableThreadLibraryCalls(module) };
        // SAFETY: a plain thread with our routine; it starts once the loader lock is free.
        let thread = unsafe { CreateThread(std::ptr::null(), 0, Some(main_thread), std::ptr::null(), 0, std::ptr::null_mut()) };
        if thread.is_null() {
            return FALSE;
        }
    } else if reason == DLL_PROCESS_DETACH {
        // B92 clean leave: one ready-made Bye so the others drop our body now, not after the
        // server's 10 s timeout. No waiting, no allocation, no log file here (core/parting.rs).
        super::parting::send();
    }
    TRUE
}
