//! sixm-directory: a self-hosted SixM server directory (docs/sixm/directory.md).
//!
//! ```text
//! sixm-directory [--bind ADDR:PORT] [--state FILE] [--ttl SECONDS] [--trust-proxy]
//! ```
//! Defaults: `0.0.0.0:7790`, state in `sixm-directory.json` in the working folder, listings live 180 s after their
//! last heartbeat. `--trust-proxy` takes client addresses from `X-Forwarded-For`: use it only behind your own proxy.

use std::net::TcpListener;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use sixm_directory::service::{serve, Options};
use sixm_directory::store::Directory;
use sixm_directory::{DEFAULT_PORT, DEFAULT_TTL_S};

const USAGE: &str = "usage: sixm-directory [--bind ADDR:PORT] [--state FILE] [--ttl SECONDS] [--trust-proxy]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut bind = format!("0.0.0.0:{DEFAULT_PORT}");
    let mut state = Some(std::path::PathBuf::from("sixm-directory.json"));
    let mut ttl = DEFAULT_TTL_S;
    let mut trust_proxy = false;
    let mut i = 0;
    while i < args.len() {
        let val = args.get(i + 1).cloned();
        match (args[i].as_str(), val) {
            ("--bind", Some(v)) => bind = v,
            ("--state", Some(v)) => state = (!v.is_empty()).then(|| v.into()),
            ("--ttl", Some(v)) => match v.parse() {
                Ok(t) => ttl = t,
                Err(_) => {
                    eprintln!("--ttl: {v:?} isn't a number of seconds\n{USAGE}");
                    return ExitCode::from(2);
                }
            },
            ("--trust-proxy", _) => {
                trust_proxy = true;
                i += 1;
                continue;
            }
            (a, _) => {
                eprintln!("{} {a:?}\n{USAGE}", if a.starts_with("--") { "missing value or unknown argument" } else { "unknown argument" });
                return ExitCode::from(2);
            }
        }
        i += 2;
    }
    let start = Instant::now();
    let log: Arc<dyn Fn(String) + Send + Sync> = Arc::new(move |m| println!("[{:9.3}] {m}", start.elapsed().as_secs_f64()));
    let mut dir = Directory::new(ttl);
    if let Some(p) = &state {
        if let Err(e) = dir.load(p) {
            eprintln!("{}: {e} (fix or move the file; it holds open invitations)", p.display());
            return ExitCode::from(2);
        }
    }
    let listener = match TcpListener::bind(&bind) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("can't listen on tcp {bind}: {e}");
            return ExitCode::from(1);
        }
    };
    log(format!(
        "sixm-directory {} listening on tcp {bind} (API {}, listings live {}s, state {}{})",
        env!("CARGO_PKG_VERSION"),
        sixm_directory::API_VERSION,
        dir.ttl_s,
        state.as_ref().map_or("in memory only".into(), |p| p.display().to_string()),
        if trust_proxy { ", client addresses from X-Forwarded-For" } else { "" }
    ));
    serve(listener, Arc::new(Mutex::new(dir)), Options { state, trust_proxy }, log);
    ExitCode::SUCCESS
}
