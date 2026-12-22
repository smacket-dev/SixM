//! SixM v0.6: uploads from players to the server, on the asset server's HTTP side channel (no game protocol change).
//!
//! The server issues a one-time [`Ticket`] for a player (a screenshot an operator asked for, or a crash report the
//! player chose to send) and tells that player its token over the game connection. The player's client then sends
//! `POST /sixm/upload/v1/<token>` with the body to the asset server. A ticket:
//!
//! - works once, for the address of the player it was issued for, until it expires;
//! - takes one body of an allowed `Content-Type` and at most `max_bytes` (never more than [`HARD_MAX`]), with a
//!   `Content-Length` (no chunked bodies);
//! - is gone when it's used, refused, expired, or revoked because the player left.
//!
//! Bodies wait in [`Uploads::take`] for the server's main loop, which checks and stores them.

use std::collections::HashMap;
use std::io::{self, Read};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Uploads go to this path followed by the token.
pub const UPLOAD_PREFIX: &str = "/sixm/upload/v1/";
/// No ticket takes more than this, whatever it says.
pub const HARD_MAX: usize = 16 << 20;
/// Tickets waiting at once; more are refused (a server asking for that many is broken).
pub const MAX_TICKETS: usize = 256;
/// Bodies waiting for the main loop; more are refused with 503.
pub const MAX_WAITING: usize = 32;

/// What an upload is allowed to be.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ticket {
    /// What it is for (`"screenshot"`, `"crash"`), for the server's own bookkeeping.
    pub kind: String,
    /// The player's server ID.
    pub player: u8,
    /// Only this address may use it (the player's), if set.
    pub from: Option<IpAddr>,
    pub max_bytes: usize,
    /// Allowed `Content-Type`s (without parameters).
    pub content_types: Vec<String>,
    pub expires: Instant,
}

/// A body that arrived for a ticket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Received {
    pub token: String,
    pub ticket: Ticket,
    pub content_type: String,
    pub body: Vec<u8>,
}

/// Counters for logs and tests.
#[derive(Debug, Default)]
pub struct UploadStats {
    pub accepted: AtomicU64,
    /// Unknown, used, expired or wrong-address tokens.
    pub unknown: AtomicU64,
    /// Too big, wrong type, no length, cut short.
    pub refused: AtomicU64,
}

/// The tickets and the bodies waiting for the server.
#[derive(Debug, Default)]
pub struct Uploads {
    tickets: Mutex<HashMap<String, Ticket>>,
    received: Mutex<Vec<Received>>,
    /// Tickets used up by a refused upload, reported once by [`Uploads::take_refused`].
    refused: Mutex<Vec<(String, Ticket, String)>>,
    pub stats: UploadStats,
}

/// A random token: 32 hex digits.
fn new_token() -> io::Result<String> {
    let mut b = [0u8; 16];
    getrandom::getrandom(&mut b).map_err(|e| io::Error::other(format!("no random numbers: {e}")))?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

impl Uploads {
    /// A new ticket: returns its token.
    pub fn issue(&self, ticket: Ticket) -> io::Result<String> {
        let mut t = self.tickets.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        t.retain(|_, x| x.expires > now);
        if t.len() >= MAX_TICKETS {
            return Err(io::Error::other("too many uploads are waiting"));
        }
        let token = new_token()?;
        t.insert(token.clone(), ticket);
        Ok(token)
    }

    /// Ends every ticket of `player` (it left). Returns them.
    pub fn revoke_player(&self, player: u8) -> Vec<(String, Ticket)> {
        let mut t = self.tickets.lock().unwrap_or_else(|e| e.into_inner());
        let gone: Vec<String> = t.iter().filter(|(_, x)| x.player == player).map(|(k, _)| k.clone()).collect();
        gone.into_iter().filter_map(|k| t.remove(&k).map(|x| (k, x))).collect()
    }

    /// Ends the ticket `token` (the player said it can't send). Returns it if it was there.
    pub fn revoke(&self, token: &str) -> Option<Ticket> {
        self.tickets.lock().unwrap_or_else(|e| e.into_inner()).remove(token)
    }

    /// Ends and returns tickets past their time.
    pub fn take_expired(&self, now: Instant) -> Vec<(String, Ticket)> {
        let mut t = self.tickets.lock().unwrap_or_else(|e| e.into_inner());
        let gone: Vec<String> = t.iter().filter(|(_, x)| x.expires <= now).map(|(k, _)| k.clone()).collect();
        gone.into_iter().filter_map(|k| t.remove(&k).map(|x| (k, x))).collect()
    }

    /// Bodies that arrived since the last call.
    pub fn take(&self) -> Vec<Received> {
        std::mem::take(&mut *self.received.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Tickets an upload used up but that were refused (too big, wrong type, cut short), with why.
    pub fn take_refused(&self) -> Vec<(String, Ticket, String)> {
        std::mem::take(&mut *self.refused.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Whether a ticket is still waiting.
    pub fn waiting(&self, token: &str) -> bool {
        self.tickets.lock().unwrap_or_else(|e| e.into_inner()).contains_key(token)
    }

    /// Handles one `POST` to `path` from `peer` whose head is `head`, reading the body from `s`. Returns the
    /// status line to answer with.
    pub(crate) fn receive(&self, peer: IpAddr, path: &str, head: &crate::http::Head, s: &mut impl Read) -> &'static str {
        let Some(token) = path.strip_prefix(UPLOAD_PREFIX).filter(|t| t.len() == 32 && t.bytes().all(|c| c.is_ascii_hexdigit())) else {
            self.stats.unknown.fetch_add(1, Ordering::Relaxed);
            return "404 Not Found";
        };
        // The ticket is taken now: one try only.
        let ticket = {
            let mut t = self.tickets.lock().unwrap_or_else(|e| e.into_inner());
            match t.get(token) {
                Some(x) if x.expires > Instant::now() && x.from.is_none_or(|f| same_host(f, peer)) => t.remove(token),
                _ => None,
            }
        };
        let Some(ticket) = ticket else {
            self.stats.unknown.fetch_add(1, Ordering::Relaxed);
            return "404 Not Found";
        };
        let refuse = |status: &'static str, why: String| {
            self.stats.refused.fetch_add(1, Ordering::Relaxed);
            self.refused.lock().unwrap_or_else(|e| e.into_inner()).push((token.to_string(), ticket.clone(), why));
            status
        };
        if head.header("transfer-encoding").is_some() {
            return refuse("411 Length Required", "a chunked body".into());
        }
        let Some(len) = head.header("content-length").and_then(|v| v.parse::<usize>().ok()) else {
            return refuse("411 Length Required", "no Content-Length".into());
        };
        let max = ticket.max_bytes.min(HARD_MAX);
        if len == 0 || len > max {
            return refuse("413 Payload Too Large", format!("{len} bytes, at most {max} allowed"));
        }
        let ctype = head.header("content-type").unwrap_or("").split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        if !ticket.content_types.iter().any(|c| *c == ctype) {
            return refuse("415 Unsupported Media Type", format!("type {ctype:?}"));
        }
        if self.received.lock().unwrap_or_else(|e| e.into_inner()).len() >= MAX_WAITING {
            return refuse("503 Service Unavailable", "the server is busy with other uploads".into());
        }
        let mut body = vec![0u8; len];
        if let Err(e) = s.read_exact(&mut body) {
            return refuse("400 Bad Request", format!("the body was cut short ({e})"));
        }
        self.stats.accepted.fetch_add(1, Ordering::Relaxed);
        let mut q = self.received.lock().unwrap_or_else(|e| e.into_inner());
        q.push(Received { token: token.to_string(), ticket, content_type: ctype, body });
        "200 OK"
    }
}

/// IPv4 and its IPv6-mapped form are the same host.
fn same_host(a: IpAddr, b: IpAddr) -> bool {
    let canon = |ip: IpAddr| match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        v4 => v4,
    };
    canon(a) == canon(b)
}

/// Client side: sends `body` as `POST path` to `addr`. Returns the answer's status.
pub fn post(addr: SocketAddr, path: &str, content_type: &str, body: &[u8], timeout: Duration) -> io::Result<u16> {
    use std::io::Write;
    let mut s = TcpStream::connect_timeout(&addr, timeout)?;
    s.set_read_timeout(Some(timeout))?;
    s.set_write_timeout(Some(timeout))?;
    let host = match addr {
        SocketAddr::V4(a) => format!("{}:{}", a.ip(), a.port()),
        SocketAddr::V6(a) => format!("[{}]:{}", a.ip(), a.port()),
    };
    let sent = write!(s, "POST {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: SixM\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len())
        .and_then(|_| s.write_all(body));
    // A refusal can come before the body is read: its answer still counts.
    let head = match crate::http::read_head(&mut s) {
        Ok(Some(h)) => h,
        Ok(None) => return Err(sent.err().unwrap_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "no answer"))),
        Err(e) => return Err(sent.err().unwrap_or(e)),
    };
    let head = crate::http::Head::parse(&head).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad response head"))?;
    head.first.get(1).and_then(|s| s.parse().ok()).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad status line"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{serve, ServeConfig};

    fn ticket(max: usize) -> Ticket {
        Ticket {
            kind: "screenshot".into(),
            player: 3,
            from: Some("127.0.0.1".parse().unwrap()),
            max_bytes: max,
            content_types: vec!["image/jpeg".into()],
            expires: Instant::now() + Duration::from_secs(30),
        }
    }

    #[test]
    fn a_ticket_takes_one_body_of_its_type_and_size_from_its_player() {
        let server = serve("127.0.0.1:0".parse().unwrap(), ServeConfig::default()).unwrap();
        let up = server.uploads.clone();
        let t = Duration::from_secs(5);
        let token = up.issue(ticket(1000)).unwrap();
        let path = format!("{UPLOAD_PREFIX}{token}");
        assert_eq!(post(server.addr, &path, "image/png", b"x", t).unwrap(), 415, "wrong type uses the ticket up");
        assert_eq!(post(server.addr, &path, "image/jpeg", b"x", t).unwrap(), 404, "one try only");
        let refused = up.take_refused();
        assert_eq!(refused.len(), 1);
        assert!(refused[0].2.contains("image/png"), "{refused:?}");

        let token = up.issue(ticket(1000)).unwrap();
        let path = format!("{UPLOAD_PREFIX}{token}");
        assert_eq!(post(server.addr, &path, "image/jpeg", &[1u8; 1001], t).unwrap(), 413);
        let token = up.issue(ticket(1000)).unwrap();
        let path = format!("{UPLOAD_PREFIX}{token}");
        assert_eq!(post(server.addr, &path, "image/jpeg; q=1", &[7u8; 1000], t).unwrap(), 200);
        assert_eq!(post(server.addr, &path, "image/jpeg", &[7u8; 10], t).unwrap(), 404);
        let got = up.take();
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].ticket.player, got[0].body.len(), got[0].content_type.as_str()), (3, 1000, "image/jpeg"));

        // Someone else's address, an unknown token, an expired one, a revoked one.
        let mut other = ticket(10);
        other.from = Some("25.1.2.3".parse().unwrap());
        let token = up.issue(other).unwrap();
        assert_eq!(post(server.addr, &format!("{UPLOAD_PREFIX}{token}"), "image/jpeg", b"x", t).unwrap(), 404);
        assert_eq!(post(server.addr, &format!("{UPLOAD_PREFIX}{}", "0".repeat(32)), "image/jpeg", b"x", t).unwrap(), 404);
        assert_eq!(post(server.addr, &format!("{UPLOAD_PREFIX}../x"), "image/jpeg", b"x", t).unwrap(), 404);
        let mut old = ticket(10);
        old.expires = Instant::now();
        let token = up.issue(old).unwrap();
        assert_eq!(post(server.addr, &format!("{UPLOAD_PREFIX}{token}"), "image/jpeg", b"x", t).unwrap(), 404);
        let token = up.issue(ticket(10)).unwrap();
        assert_eq!(up.revoke_player(3).len(), 2, "the other-address ticket and this one");
        assert_eq!(post(server.addr, &format!("{UPLOAD_PREFIX}{token}"), "image/jpeg", b"x", t).unwrap(), 404);
        assert!(up.take().is_empty());
        // GETs of the asset server still work beside uploads.
        assert_eq!(crate::http::get(server.addr, crate::MANIFEST_PATH, 0, 1 << 20, t, &mut |_| Ok(())).unwrap().status, 200);
    }

    #[test]
    fn expired_tickets_are_reported_once() {
        let up = Uploads::default();
        let mut t = ticket(10);
        t.expires = Instant::now() + Duration::from_millis(1);
        let token = up.issue(t).unwrap();
        assert!(up.waiting(&token));
        std::thread::sleep(Duration::from_millis(5));
        let gone = up.take_expired(Instant::now());
        assert_eq!(gone.len(), 1);
        assert_eq!(gone[0].0, token);
        assert!(up.take_expired(Instant::now()).is_empty());
    }
}
