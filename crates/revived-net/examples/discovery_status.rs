//! One ordinary local UDP discovery query; never connects to a game session.

use revived_net::proto::info::{self, ServerInfo};
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::process::ExitCode;
use std::time::{Duration, Instant};

const USAGE: &str = "usage: discovery_status 127.0.0.1:PORT";
const WAIT: Duration = Duration::from_secs(1);
const MAX_RECEIVES: usize = 8;
// The wire format uses u8 lengths for text and bounded tags and names. 12 KiB covers
// even their maximum encoded sizes; the extra byte distinguishes a truncated receive.
const MAX_REPLY: usize = 12 * 1024;

fn endpoint(arg: &str) -> Option<SocketAddrV4> {
    let target: SocketAddrV4 = arg.parse().ok()?;
    (target.ip() == &Ipv4Addr::LOCALHOST && target.port() != 0).then_some(target)
}

fn query(target: SocketAddrV4) -> io::Result<Option<ServerInfo>> {
    let mut random = [0; 4];
    getrandom::getrandom(&mut random).map_err(|_| io::Error::other("nonce unavailable"))?;
    let nonce = u32::from_le_bytes(random);
    let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))?;
    socket.set_write_timeout(Some(WAIT))?;
    let deadline = Instant::now() + WAIT;
    let request = info::query(nonce);
    if socket.send_to(&request, target)? != request.len() {
        return Err(io::Error::new(io::ErrorKind::WriteZero, "incomplete UDP query"));
    }

    let mut reply = [0; MAX_REPLY + 1];
    for _ in 0..MAX_RECEIVES {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        socket.set_read_timeout(Some(remaining))?;
        match socket.recv_from(&mut reply) {
            Ok((size, from)) if from == SocketAddr::V4(target) && size <= MAX_REPLY => {
                if Instant::now() >= deadline {
                    break;
                }
                if let Some((reply_nonce, status)) = ServerInfo::parse(&reply[..size]) {
                    if reply_nonce == nonce {
                        return Ok(Some(status));
                    }
                }
            }
            Ok(_) => {}
            Err(err) if matches!(err.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => break,
            Err(err) if err.kind() == io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
    Ok(None)
}

fn report(status: &ServerInfo) -> String {
    let names = if status.player_names.is_empty() { "not-listed" } else { "listed" };
    format!("players={} capacity={} names={names}", status.players, status.max_players)
}

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let Some(target) = args.next().as_deref().and_then(|a| a.to_str()).and_then(endpoint) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if args.next().is_some() {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }

    match query(target) {
        Ok(Some(status)) => {
            println!("{}", report(&status));
            ExitCode::SUCCESS
        }
        Ok(None) => {
            eprintln!("no matching UDP discovery reply");
            ExitCode::from(1)
        }
        Err(_) => {
            eprintln!("local UDP discovery query failed");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_only_explicit_ipv4_localhost_and_nonzero_port() {
        assert_eq!(endpoint("127.0.0.1:7777"), Some(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 7777)));
        for denied in ["localhost:7777", "127.0.0.1:0", "[::1]:7777", "127.0.0.2:7777", "192.0.2.1:7777", "127.0.0.1"] {
            assert_eq!(endpoint(denied), None);
        }
    }

    #[test]
    fn reports_count_and_presence_without_showing_names_or_metadata() {
        let mut status = ServerInfo {
            max_players: 16,
            name: "synthetic server name".into(),
            description: "synthetic server description".into(),
            ..ServerInfo::default()
        };
        assert_eq!(report(&status), "players=0 capacity=16 names=not-listed");
        status.players = 2;
        assert_eq!(report(&status), "players=2 capacity=16 names=not-listed");
        status.player_names = vec!["synthetic member".into()];
        assert_eq!(report(&status), "players=2 capacity=16 names=listed");
    }
}
