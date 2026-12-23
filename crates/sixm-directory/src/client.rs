//! Talking to a directory: what game servers (heartbeats, invitations) and the launcher (the list, codes) use.
//! Blocking, with short timeouts: call it from a background thread.

use std::fmt;
use std::io::Write;
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::Serialize;

use crate::http::read_message;
use crate::*;

/// Signs a request: (path, body) to (public key, signature). Servers pass their identity's `sign_directory`.
pub type Signer<'a> = &'a dyn Fn(&str, &[u8]) -> ([u8; 32], [u8; 64]);

const TIMEOUT: Duration = Duration::from_secs(4);
/// The largest answer read (a full list of [`MAX_SERVERS`] fits).
const MAX_ANSWER: usize = 16 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// The directory couldn't be reached or didn't answer like one: carry on without it.
    Offline(String),
    /// The directory answered with a refusal: (HTTP status, its reason).
    Refused(u16, String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Offline(e) => write!(f, "directory unreachable: {e}"),
            Error::Refused(_, e) => f.write_str(e),
        }
    }
}

/// `host`, `host:port` or `http://host:port/` as (host, port). `https://` isn't spoken (see the module docs of
/// [`crate::http`]).
pub fn parse_address(s: &str) -> Result<(String, u16), String> {
    let s = s.trim();
    if s.starts_with("https://") {
        return Err("https isn't supported: give the directory's plain host:port".into());
    }
    let s = s.strip_prefix("http://").unwrap_or(s).trim_end_matches('/');
    if s.is_empty() || s.contains('/') || s.contains(char::is_whitespace) {
        return Err(format!("{s:?} isn't a directory address (host or host:port)"));
    }
    // A bare IPv6 address has several colons; a port then needs brackets.
    let (host, port) = match s.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') || h.ends_with(']') => (h, p.parse().map_err(|_| format!("bad port {p:?}"))?),
        _ => (s, DEFAULT_PORT),
    };
    Ok((host.trim_start_matches('[').trim_end_matches(']').to_string(), port))
}

fn call(directory: &str, method: &str, path: &str, sign: Option<(Signer, &[u8])>) -> Result<Vec<u8>, Error> {
    let (host, port) = parse_address(directory).map_err(Error::Offline)?;
    let addr = (host.as_str(), port)
        .to_socket_addrs()
        .map_err(|e| Error::Offline(format!("{host}: {e}")))?
        .next()
        .ok_or_else(|| Error::Offline(format!("{host}: no address")))?;
    let mut s = TcpStream::connect_timeout(&addr, TIMEOUT).map_err(|e| Error::Offline(e.to_string()))?;
    let _ = s.set_read_timeout(Some(TIMEOUT));
    let _ = s.set_write_timeout(Some(TIMEOUT));
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nUser-Agent: SixM\r\nConnection: close\r\n");
    let body: &[u8] = match sign {
        Some((signer, body)) => {
            let (key, sig) = signer(path, body);
            req += &format!("Content-Type: application/json\r\nX-SixM-Key: {}\r\nX-SixM-Signature: {}\r\n", revived_proto::hex32(&key), hex(&sig));
            body
        }
        None => b"",
    };
    req += &format!("Content-Length: {}\r\n\r\n", body.len());
    let mut bytes = req.into_bytes();
    bytes.extend_from_slice(body);
    s.write_all(&bytes).map_err(|e| Error::Offline(e.to_string()))?;
    let m = read_message(&mut s, MAX_ANSWER, true).map_err(|e| Error::Offline(e.to_string()))?;
    let status: u16 = m.start.1.parse().map_err(|_| Error::Offline("not an HTTP answer".into()))?;
    if status == 200 {
        return Ok(m.body);
    }
    match serde_json::from_slice::<ApiError>(&m.body) {
        Ok(e) => Err(Error::Refused(status, e.error)),
        Err(_) => Err(Error::Offline(format!("HTTP {status} from something that isn't a SixM directory"))),
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn parse<T: DeserializeOwned>(b: Vec<u8>) -> Result<T, Error> {
    serde_json::from_slice(&b).map_err(|e| Error::Offline(format!("unexpected answer: {e}")))
}

fn post<B: Serialize, T: DeserializeOwned>(directory: &str, path: &str, sign: Signer, body: &B) -> Result<T, Error> {
    let body = serde_json::to_vec(body).map_err(|e| Error::Offline(e.to_string()))?;
    parse(call(directory, "POST", path, Some((sign, &body)))?)
}

/// Registers or refreshes this server.
pub fn heartbeat(directory: &str, sign: Signer, hb: &Heartbeat) -> Result<Registered, Error> {
    post(directory, "/v1/heartbeat", sign, hb)
}

/// Leaves the directory now (listing and invitations).
pub fn withdraw(directory: &str, sign: Signer, time: u64) -> Result<(), Error> {
    post::<_, serde_json::Value>(directory, "/v1/withdraw", sign, &Withdraw { api: API_VERSION, time }).map(|_| ())
}

/// A new invitation: `minutes` until it expires, `uses` joins (0 = any number).
pub fn invite(directory: &str, sign: Signer, minutes: u32, uses: u32, time: u64) -> Result<Invite, Error> {
    post(directory, "/v1/invite", sign, &InviteRequest { api: API_VERSION, time, minutes, uses })
}

/// Ends one of this server's invitations.
pub fn revoke(directory: &str, sign: Signer, code: &str, time: u64) -> Result<(), Error> {
    post::<_, serde_json::Value>(directory, "/v1/revoke", sign, &RevokeRequest { api: API_VERSION, time, code: code.into() }).map(|_| ())
}

/// The listed servers.
pub fn list(directory: &str) -> Result<Vec<Listing>, Error> {
    let l: List = parse(call(directory, "GET", "/v1/servers", None)?)?;
    if l.api != API_VERSION {
        return Err(Error::Offline(format!("the directory speaks API version {}, this build {API_VERSION}", l.api)));
    }
    Ok(l.servers)
}

/// Where a join code or invitation leads. `code` must pass [`normalize_code`].
pub fn resolve(directory: &str, code: &str) -> Result<Resolved, Error> {
    let c = normalize_code(code).ok_or_else(|| Error::Refused(400, "a code is 8 letters and digits, like ABCD-1234".into()))?;
    parse(call(directory, "GET", &format!("/v1/resolve/{c}"), None)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::{serve, Options};
    use crate::store::Directory;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[test]
    fn addresses_parse() {
        assert_eq!(parse_address("dir.example"), Ok(("dir.example".into(), DEFAULT_PORT)));
        assert_eq!(parse_address("http://25.1.2.3:9000/"), Ok(("25.1.2.3".into(), 9000)));
        assert_eq!(parse_address("[::1]:9000"), Ok(("::1".into(), 9000)));
        assert_eq!(parse_address("::1"), Ok(("::1".into(), DEFAULT_PORT)));
        assert!(parse_address("https://x").is_err());
        assert!(parse_address("x:99999").is_err());
        assert!(parse_address("x/y").is_err());
        assert!(parse_address("").is_err());
    }

    /// The whole path over real sockets: a server registers, invites, a player resolves, the server withdraws.
    #[test]
    fn end_to_end_over_tcp() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let dir = format!("127.0.0.1:{}", l.local_addr().unwrap().port());
        let shared = Arc::new(Mutex::new(Directory::new(DEFAULT_TTL_S)));
        let s2 = shared.clone();
        std::thread::spawn(move || serve(l, s2, Options::default(), Arc::new(|_| {})));
        let seed = [5u8; 32];
        let sign = |p: &str, b: &[u8]| revived_proto::sign_directory(&seed, p, b);
        let now = unix_now();
        let info = Info { name: "Loop".into(), players: 2, max_players: 8, ..Default::default() };
        let reg = heartbeat(&dir, &sign, &Heartbeat { api: API_VERSION, time: now, port: 7777, listed: true, info, relay: String::new(), server_key: String::new() }).unwrap();
        let listed = list(&dir).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].address, "127.0.0.1:7777");
        assert_eq!(listed[0].code, reg.code);
        let inv = invite(&dir, &sign, 30, 1, now + 1).unwrap();
        let r = resolve(&dir, &inv.code.to_lowercase()).unwrap();
        assert_eq!((r.address.as_str(), r.kind.as_str()), ("127.0.0.1:7777", "invite"));
        assert!(matches!(resolve(&dir, &inv.code), Err(Error::Refused(410, ref e)) if e.contains("used up")));
        let inv2 = invite(&dir, &sign, 30, 0, now + 2).unwrap();
        revoke(&dir, &sign, &inv2.code, now + 3).unwrap();
        assert!(matches!(resolve(&dir, &inv2.code), Err(Error::Refused(410, ref e)) if e.contains("revoked")));
        assert!(matches!(revoke(&dir, &sign, "AAAA-AAAA", now + 4), Err(Error::Refused(404, _))));
        // A replay of an older timestamp is refused through the client too.
        assert!(matches!(withdraw(&dir, &sign, now), Err(Error::Refused(409, _))));
        withdraw(&dir, &sign, now + 5).unwrap();
        assert!(list(&dir).unwrap().is_empty());
        assert!(matches!(resolve(&dir, &reg.code), Err(Error::Refused(404, _))));
        assert!(matches!(resolve(&dir, "nope"), Err(Error::Refused(400, _))));
    }

    #[test]
    fn an_unreachable_directory_is_offline_not_a_refusal() {
        // A port nothing listens on: bind one and close it.
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let dir = format!("127.0.0.1:{port}");
        assert!(matches!(list(&dir), Err(Error::Offline(_))));
        assert!(matches!(resolve(&dir, "ABCD-1234"), Err(Error::Offline(_))));
        // Something that answers HTTP but isn't a directory.
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let other = format!("127.0.0.1:{}", l.local_addr().unwrap().port());
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = l.accept() {
                let _ = read_message(&mut s, 1024, false);
                let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 9\r\n\r\nnot found");
            }
        });
        assert!(matches!(list(&other), Err(Error::Offline(e)) if e.contains("isn't a SixM directory")));
    }
}
