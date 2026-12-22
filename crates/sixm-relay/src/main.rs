//! sixm-relay: a self-hosted relay for SixM servers behind home routers (docs/sixm/hosting.md).
//!
//! ```text
//! sixm-relay [--bind ADDR:PORT] [--ports FIRST-LAST] [--secret-file FILE | --open] [--max-servers N]
//!            [--max-sessions N] [--sessions-per-ip N] [--packets-per-ip N]
//! ```
//! Defaults: control port `0.0.0.0:7800`, public ports 7801-7864. Give `--secret-file` so only servers that know the
//! secret can register, or `--open` to let any server register (up to the limits).

use std::process::ExitCode;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use sixm_relay::relay::{Options, Relay};

const USAGE: &str = "usage: sixm-relay [--bind ADDR:PORT] [--ports FIRST-LAST] [--secret-file FILE | --open] [--max-servers N] \
                     [--max-sessions N] [--sessions-per-ip N] [--packets-per-ip N]";

fn parse_args(args: &[String]) -> Result<(Options, Option<String>), String> {
    let mut o = Options::default();
    let mut secret_file = None;
    let mut open = false;
    let mut i = 0;
    while i < args.len() {
        if args[i] == "--open" {
            open = true;
            i += 1;
            continue;
        }
        let v = args.get(i + 1).ok_or_else(|| format!("{}: missing value", args[i]))?;
        let num = |v: &str| v.parse::<usize>().map_err(|_| format!("{}: {v:?} isn't a number", args[i]));
        match args[i].as_str() {
            "--bind" => o.bind = v.parse().map_err(|_| format!("--bind: {v:?} isn't ADDR:PORT"))?,
            "--ports" => {
                let (a, b) = v.split_once('-').ok_or("--ports: use FIRST-LAST, like 7801-7864")?;
                let (a, b) = (a.parse::<u16>().map_err(|_| "--ports: bad first port")?, b.parse::<u16>().map_err(|_| "--ports: bad last port")?);
                if a == 0 || a > b {
                    return Err("--ports: FIRST must be 1 or more and not above LAST".into());
                }
                o.ports = Some((a, b));
            }
            "--secret-file" => secret_file = Some(v.clone()),
            "--max-servers" => o.max_servers = num(v)?,
            "--max-sessions" => o.max_sessions = num(v)?,
            "--sessions-per-ip" => o.sessions_per_ip = num(v)?,
            "--packets-per-ip" => o.packets_per_ip_per_s = num(v)?.try_into().map_err(|_| "--packets-per-ip: too big")?,
            a => return Err(format!("unknown argument {a:?}")),
        }
        i += 2;
    }
    match (open, &secret_file) {
        (false, None) => return Err("give --secret-file FILE (only servers that know it may register) or --open (any server may)".into()),
        (true, Some(_)) => return Err("--open and --secret-file don't go together".into()),
        _ => {}
    }
    Ok((o, secret_file))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (mut opts, secret_file) = match parse_args(&args) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("{e}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    if let Some(f) = &secret_file {
        match std::fs::read_to_string(f) {
            Ok(s) if !s.trim().is_empty() => opts.secret = Some(s.trim().as_bytes().to_vec()),
            Ok(_) => {
                eprintln!("{f}: empty; put the shared secret on one line");
                return ExitCode::from(2);
            }
            Err(e) => {
                eprintln!("{f}: {e}");
                return ExitCode::from(2);
            }
        }
    }
    let start = Instant::now();
    let log = move |m: String| println!("[{:9.3}] {m}", start.elapsed().as_secs_f64());
    let summary = format!(
        "sixm-relay {} listening on udp {} (relay protocol {}, public ports {}, {}, at most {} servers and {} players)",
        env!("CARGO_PKG_VERSION"),
        opts.bind,
        sixm_relay::wire::VERSION,
        opts.ports.map_or("any".into(), |(a, b)| format!("{a}-{b}")),
        if opts.secret.is_some() { "secret required" } else { "open to any server" },
        opts.max_servers,
        opts.max_sessions,
    );
    let mut relay = match Relay::bind(opts) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("can't listen: {e}");
            return ExitCode::from(1);
        }
    };
    log(summary);
    relay.run(start, &AtomicBool::new(false), log);
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(s: &[&str]) -> Result<(Options, Option<String>), String> {
        parse_args(&s.iter().map(|x| x.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn arguments_parse_and_mistakes_are_named() {
        let (o, f) = a(&["--bind", "127.0.0.1:9000", "--ports", "9001-9010", "--secret-file", "s.txt", "--max-sessions", "5"]).unwrap();
        assert!(a(&["--open"]).unwrap().1.is_none());
        assert!(a(&[]).unwrap_err().contains("--open"), "an open relay must be asked for");
        assert!(a(&["--open", "--secret-file", "s"]).is_err());
        assert_eq!((o.bind.port(), o.ports, o.max_sessions, f.as_deref()), (9000, Some((9001, 9010)), 5, Some("s.txt")));
        assert!(a(&["--open", "--ports", "9010-9001"]).is_err());
        assert!(a(&["--open", "--ports", "0-5"]).is_err());
        assert!(a(&["--open", "--bind"]).unwrap_err().contains("missing"));
        assert!(a(&["--open", "--what", "1"]).unwrap_err().contains("unknown"));
    }
}
