//! Syncs a server's delivered files into a cache folder, as the game client does, and prints what happened.
//!
//! ```text
//! cargo run -p sixm-assets --example fetch -- 25.1.2.3:7777 cache            # sync
//! cargo run -p sixm-assets --example fetch -- 25.1.2.3:7777 cache --rollback # previous set back
//! cargo run -p sixm-assets --example fetch -- 127.0.0.1:7777 cache --recover-rollback # offline
//! cargo run -p sixm-assets --example fetch -- 127.0.0.1:7777 cache --verify-active # offline
//! ```

use std::net::ToSocketAddrs;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (Some(server), Some(dir)) = (args.first(), args.get(1)) else {
        eprintln!("usage: fetch <host:port> <cache folder> [--rollback|--recover-rollback|--verify-active]");
        std::process::exit(2);
    };
    // Recognize this offline flag even in the wrong position, so usage errors cannot
    // fall through to endpoint resolution or the normal sync path.
    if args.iter().any(|arg| arg == "--finish-activation") {
        let (addr, expected) = match args.as_slice() {
            [server, _, flag, id] if flag == "--finish-activation" => {
                (server.parse::<std::net::SocketAddr>().ok(), sixm_assets::from_hex(id))
            }
            _ => (None, None),
        };
        let (Some(addr), Some(expected)) = (addr, expected) else {
            eprintln!("usage: fetch <numeric-address:port> <cache folder> --finish-activation <expected-manifest-sha256>");
            std::process::exit(2);
        };
        match sixm_assets::Cache::finish_activation(std::path::Path::new(dir), addr, expected) {
            Ok(id) => println!("finished activation of manifest {}", sixm_assets::hex(&id)),
            Err(e) => {
                eprintln!("offline activation refused: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    if args.iter().any(|arg| matches!(arg.as_str(), "--recover-rollback" | "--verify-active")) {
        use sixm_assets::cache::RollbackRecovery;
        if args.len() != 3 || !matches!(args[2].as_str(), "--recover-rollback" | "--verify-active") {
            eprintln!("usage: fetch <numeric-address:port> <cache folder> [--recover-rollback|--verify-active]");
            std::process::exit(2);
        }
        let Ok(addr) = server.parse::<std::net::SocketAddr>() else {
            eprintln!("offline cache commands need a numeric socket address");
            std::process::exit(2);
        };
        let dir = std::path::Path::new(dir);
        if args[2] == "--verify-active" {
            match sixm_assets::Cache::verify_active(dir, addr) {
                Ok(Some(set)) => println!("verified manifest {}: {} files", sixm_assets::hex(&set.id), set.manifest.files.len()),
                Ok(None) => {
                    eprintln!("no active cached manifest");
                    std::process::exit(1);
                }
                Err(e) => {
                    eprintln!("offline active cache verification refused: {e}");
                    std::process::exit(1);
                }
            }
            return;
        }
        match sixm_assets::Cache::recover_rollback(dir, addr) {
            Ok(RollbackRecovery::NothingToRecover) => println!("no interrupted rollback to recover"),
            Ok(RollbackRecovery::RestoredCurrent) => println!("restored current; interrupted rollback was not completed"),
            Ok(RollbackRecovery::RestoredPrevious) => println!("restored previous; completed rollback bookkeeping"),
            Err(e) => {
                eprintln!("offline rollback recovery refused: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    let Some(addr) = server.to_socket_addrs().ok().and_then(|mut a| a.next()) else {
        eprintln!("can't resolve {server}");
        std::process::exit(2);
    };
    let cache = sixm_assets::Cache::open(std::path::Path::new(dir), 2048 << 20).expect("cache folder");
    let key = sixm_assets::cache::server_key(&addr);
    if args.iter().any(|a| a == "--rollback") {
        match cache.rollback(&key) {
            Ok(set) => println!("rolled back to manifest {}", sixm_assets::hex(&set.id)),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return;
    }
    let started = std::time::Instant::now();
    let mut last = 0;
    let r = cache.sync(&sixm_assets::HttpFetch::new(addr), &key, &Default::default(), &mut |p| {
        let pct = if p.total_bytes == 0 { 100 } else { p.done_bytes * 100 / p.total_bytes };
        if pct >= last + 10 || p.files_done == p.files_total {
            last = pct;
            println!("{pct:3}%  {} of {} files  {}", p.files_done, p.files_total, p.current);
        }
    });
    match r {
        Ok(r) => println!(
            "ok in {:.2} s: {} files, {} cached, {} bytes downloaded, {} resumed, {} repaired, {}, manifest {}",
            started.elapsed().as_secs_f64(),
            r.files,
            r.hits,
            r.downloaded_bytes,
            r.resumed_bytes,
            r.repaired,
            if r.activated { "activated" } else { "already active" },
            sixm_assets::hex(&r.id)
        ),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
