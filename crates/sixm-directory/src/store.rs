//! The directory's state and every request's rules, with the clock passed in (so expiry is tested without
//! waiting). [`crate::service`] puts it behind HTTP; nothing here does I/O except [`Directory::save`] and
//! [`Directory::load`].

use std::collections::HashMap;
use std::net::IpAddr;
use std::path::Path;

use revived_proto::{hex32, parse_hex32, verify_directory};
use serde::{Deserialize, Serialize};

use crate::*;

/// One HTTP request, as [`crate::service`] read it.
pub struct Request<'a> {
    pub method: &'a str,
    pub path: &'a str,
    /// `X-SixM-Key` (64 hex digits) and `X-SixM-Signature` (128 hex digits): writes only.
    pub key: Option<&'a str>,
    pub signature: Option<&'a str>,
    pub body: &'a [u8],
    /// Where the request came from (the proxy's `X-Forwarded-For` only when the operator trusts it).
    pub peer: IpAddr,
}

#[derive(Debug, PartialEq)]
pub struct Response {
    pub status: u16,
    pub body: String,
}

impl Response {
    fn ok<T: Serialize>(v: &T) -> Self {
        Self { status: 200, body: serde_json::to_string(v).unwrap_or_else(|_| "{}".into()) }
    }
    fn err(status: u16, why: impl Into<String>) -> Self {
        Self::ok(&ApiError { api: API_VERSION, error: why.into() }).with_status(status)
    }
    fn with_status(mut self, status: u16) -> Self {
        self.status = status;
        self
    }
}

#[derive(Clone, Debug)]
struct Server {
    ip: IpAddr,
    port: u16,
    listed: bool,
    info: Info,
    code: String,
    expires_at: u64,
    last_beat: u64,
    relay: String,
    server_key: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct InviteEntry {
    code: String,
    /// The server's directory key, hex.
    key: String,
    expires_at: u64,
    /// `None`: any number of uses.
    uses_left: Option<u32>,
    revoked: bool,
}

/// What [`Directory::save`] keeps: invitations and the newest timestamp seen per key (so a request captured before a
/// restart can't be replayed after it). Listings aren't kept: servers re-register within a minute.
#[derive(Default, Serialize, Deserialize)]
struct Saved {
    format: u32,
    invites: Vec<InviteEntry>,
    last_time: HashMap<String, u64>,
}

#[derive(Default)]
pub struct Directory {
    pub ttl_s: u64,
    servers: HashMap<[u8; 32], Server>,
    last_time: HashMap<[u8; 32], u64>,
    invites: HashMap<String, InviteEntry>,
    /// Code lookups per address in the current minute: (minute, count).
    lookups: HashMap<IpAddr, (u64, u32)>,
    /// Invitations or timestamps changed since the last save.
    pub dirty: bool,
}

/// Kept this long after it ends, so a player hears "expired" or "revoked" rather than "unknown".
const ENDED_KEPT_S: u64 = 24 * 3600;

impl Directory {
    pub fn new(ttl_s: u64) -> Self {
        Self { ttl_s: ttl_s.max(MIN_HEARTBEAT_GAP_S * 2), ..Default::default() }
    }

    /// Servers listed or registered now.
    pub fn counts(&self, now: u64) -> (usize, usize) {
        let live: Vec<&Server> = self.servers.values().filter(|s| s.expires_at > now).collect();
        (live.iter().filter(|s| s.listed).count(), live.len())
    }

    /// Drops expired listings, ended invitations past [`ENDED_KEPT_S`], timestamps too old to matter and last
    /// minute's lookup counts.
    pub fn prune(&mut self, now: u64) {
        self.servers.retain(|_, s| s.expires_at > now);
        let before = (self.invites.len(), self.last_time.len());
        self.invites.retain(|_, i| now < i.expires_at.saturating_add(ENDED_KEPT_S));
        // A timestamp older than the skew window can't be replayed anyway.
        self.last_time.retain(|_, t| t.saturating_add(MAX_SKEW_S) >= now);
        if before != (self.invites.len(), self.last_time.len()) {
            self.dirty = true;
        }
        self.lookups.retain(|_, (m, _)| *m == now / 60);
    }

    pub fn handle(&mut self, r: &Request, now: u64) -> Response {
        self.prune(now);
        let path = r.path.split('?').next().unwrap_or("");
        match (r.method, path) {
            ("GET", "/" | "/v1" | "/v1/") => Response::ok(&serde_json::json!({
                "api": API_VERSION, "service": "sixm-directory", "version": env!("CARGO_PKG_VERSION"),
                "listed": self.counts(now).0,
            })),
            ("GET", "/v1/servers") => Response::ok(&self.list(now)),
            ("GET", p) if p.starts_with("/v1/resolve/") => self.resolve(&p["/v1/resolve/".len()..], r.peer, now),
            ("POST", "/v1/heartbeat" | "/v1/withdraw" | "/v1/invite" | "/v1/revoke") => match self.authenticate(r, path, now) {
                Ok(key) => match path {
                    "/v1/heartbeat" => self.heartbeat(key, r, now),
                    "/v1/withdraw" => self.withdraw(key),
                    "/v1/invite" => self.invite(key, r.body, now),
                    _ => self.revoke(key, r.body),
                },
                Err(e) => e,
            },
            (_, p) if p.starts_with("/v") && !p.starts_with("/v1/") => {
                Response::err(404, format!("this directory speaks API version {API_VERSION} only (paths under /v1/)"))
            }
            ("GET" | "POST", _) => Response::err(404, "no such request"),
            _ => Response::err(405, "only GET and POST"),
        }
    }

    /// Checks the signature, the API version and the timestamp of a write; the key it was signed with.
    fn authenticate(&mut self, r: &Request, path: &str, now: u64) -> Result<[u8; 32], Response> {
        let key = r.key.and_then(parse_hex32).ok_or_else(|| Response::err(401, "missing or malformed X-SixM-Key"))?;
        let sig = r.signature.and_then(parse_hex64).ok_or_else(|| Response::err(401, "missing or malformed X-SixM-Signature"))?;
        if !verify_directory(&key, &sig, path, r.body) {
            return Err(Response::err(401, "bad signature"));
        }
        #[derive(Deserialize)]
        struct Head {
            api: u32,
            time: u64,
        }
        let head: Head = serde_json::from_slice(r.body).map_err(|e| Response::err(400, format!("bad body: {e}")))?;
        if head.api != API_VERSION {
            return Err(Response::err(400, format!("directory API version {} isn't supported: this directory speaks version {API_VERSION}", head.api)));
        }
        if head.time.abs_diff(now) > MAX_SKEW_S {
            return Err(Response::err(400, format!("timestamp {}s off the directory's clock (at most {MAX_SKEW_S}s): check the server's clock", head.time as i64 - now as i64)));
        }
        if self.last_time.get(&key).is_some_and(|t| head.time <= *t) {
            return Err(Response::err(409, "replayed or out-of-order request (timestamp not newer than the last one)"));
        }
        self.last_time.insert(key, head.time);
        self.dirty = true;
        Ok(key)
    }

    fn heartbeat(&mut self, key: [u8; 32], r: &Request, now: u64) -> Response {
        let hb: Heartbeat = match serde_json::from_slice(r.body) {
            Ok(h) => h,
            Err(e) => return Response::err(400, format!("bad heartbeat: {e}")),
        };
        if hb.port == 0 {
            return Response::err(400, "port 0");
        }
        if !hb.relay.is_empty() && !crate::valid_relay(&hb.relay) {
            return Response::err(400, "relay: expected host:port");
        }
        if !hb.server_key.is_empty() && parse_hex32(&hb.server_key).is_none() {
            return Response::err(400, "server_key: expected 64 hex digits");
        }
        match self.servers.get(&key) {
            Some(s) if now.saturating_sub(s.last_beat) < MIN_HEARTBEAT_GAP_S => {
                return Response::err(429, format!("heartbeats at most every {MIN_HEARTBEAT_GAP_S}s"));
            }
            Some(_) => {}
            None => {
                if self.servers.len() >= MAX_SERVERS {
                    return Response::err(503, "the directory is full");
                }
                if self.servers.values().filter(|s| s.ip == r.peer).count() >= MAX_KEYS_PER_IP {
                    return Response::err(429, format!("at most {MAX_KEYS_PER_IP} servers per address"));
                }
            }
        }
        let code = server_code(&key);
        self.servers.insert(
            key,
            Server { ip: r.peer, port: hb.port, listed: hb.listed, info: hb.info.cleaned(), code: code.clone(), expires_at: now + self.ttl_s, last_beat: now, relay: hb.relay, server_key: hb.server_key },
        );
        Response::ok(&Registered { api: API_VERSION, code: display_code(&code), listed: hb.listed, expires_in: self.ttl_s })
    }

    fn withdraw(&mut self, key: [u8; 32]) -> Response {
        let was = self.servers.remove(&key).is_some();
        let k = hex32(&key);
        let before = self.invites.len();
        self.invites.retain(|_, i| i.key != k);
        let invites = before - self.invites.len();
        Response::ok(&serde_json::json!({ "api": API_VERSION, "withdrawn": was, "invites_removed": invites }))
    }

    fn invite(&mut self, key: [u8; 32], body: &[u8], now: u64) -> Response {
        let req: InviteRequest = match serde_json::from_slice(body) {
            Ok(r) => r,
            Err(e) => return Response::err(400, format!("bad invitation request: {e}")),
        };
        if !(1..=MAX_INVITE_MINUTES).contains(&req.minutes) {
            return Response::err(400, format!("minutes must be 1 to {MAX_INVITE_MINUTES}"));
        }
        if !self.servers.contains_key(&key) {
            return Response::err(409, "register with a heartbeat first");
        }
        let k = hex32(&key);
        if self.invites.values().filter(|i| i.key == k && !i.revoked && i.expires_at > now).count() >= MAX_INVITES_PER_KEY {
            return Response::err(429, format!("at most {MAX_INVITES_PER_KEY} open invitations; revoke some"));
        }
        let code = loop {
            match random_code() {
                Ok(c) if !self.invites.contains_key(&c) && !self.servers.values().any(|s| s.code == c) => break c,
                Ok(_) => continue,
                Err(e) => return Response::err(500, e.to_string()),
            }
        };
        let expires_at = now + u64::from(req.minutes) * 60;
        self.invites.insert(code.clone(), InviteEntry { code: code.clone(), key: k, expires_at, uses_left: (req.uses > 0).then_some(req.uses), revoked: false });
        self.dirty = true;
        Response::ok(&Invite { api: API_VERSION, code: display_code(&code), expires_at, uses: req.uses })
    }

    fn revoke(&mut self, key: [u8; 32], body: &[u8]) -> Response {
        let req: RevokeRequest = match serde_json::from_slice(body) {
            Ok(r) => r,
            Err(e) => return Response::err(400, format!("bad revocation: {e}")),
        };
        let k = hex32(&key);
        match normalize_code(&req.code).and_then(|c| self.invites.get_mut(&c)) {
            // Another server's invitation looks the same as none: codes don't leak whose they are.
            Some(i) if i.key == k => {
                i.revoked = true;
                self.dirty = true;
                Response::ok(&serde_json::json!({ "api": API_VERSION, "revoked": display_code(&i.code) }))
            }
            _ => Response::err(404, "no such invitation of this server"),
        }
    }

    fn list(&self, now: u64) -> List {
        let mut servers: Vec<Listing> = self
            .servers
            .values()
            .filter(|s| s.listed && s.expires_at > now)
            .map(|s| Listing { address: addr(s.ip, s.port), code: display_code(&s.code), info: s.info.clone(), relay: s.relay.clone(), server_key: s.server_key.clone() })
            .collect();
        servers.sort_by(|a, b| b.info.players.cmp(&a.info.players).then_with(|| a.info.name.cmp(&b.info.name)).then_with(|| a.address.cmp(&b.address)));
        List { api: API_VERSION, servers }
    }

    fn resolve(&mut self, raw: &str, peer: IpAddr, now: u64) -> Response {
        let minute = now / 60;
        let n = self.lookups.entry(peer).or_insert((minute, 0));
        if n.0 != minute {
            *n = (minute, 0);
        }
        if n.1 >= MAX_RESOLVES_PER_MINUTE {
            return Response::err(429, "too many code lookups; try again in a minute");
        }
        n.1 += 1;
        let Some(code) = normalize_code(&percent_decode(raw)) else {
            return Response::err(400, "a code is 8 letters and digits, like ABCD-1234");
        };
        if let Some(inv) = self.invites.get(&code) {
            let why = if inv.revoked {
                Some("this invitation was revoked")
            } else if inv.expires_at <= now {
                Some("this invitation has expired")
            } else if inv.uses_left == Some(0) {
                Some("this invitation has been used up")
            } else {
                None
            };
            if let Some(why) = why {
                return Response::err(410, why);
            }
            let Some(key) = parse_hex32(&inv.key) else { return Response::err(500, "damaged invitation") };
            let Some(s) = self.servers.get(&key).filter(|s| s.expires_at > now) else {
                return Response::err(404, "the server of this invitation is offline");
            };
            let out = resolved(s, "invite");
            if let Some(u) = self.invites.get_mut(&code).and_then(|i| i.uses_left.as_mut()) {
                *u -= 1;
                self.dirty = true;
            }
            return Response::ok(&out);
        }
        match self.servers.values().find(|s| s.code == code && s.expires_at > now) {
            Some(s) => Response::ok(&resolved(s, "server")),
            None => Response::err(404, "unknown code, or its server is offline"),
        }
    }

    /// Writes the saved state to `path` (through a temporary file, so a crash never leaves half a file).
    pub fn save(&mut self, path: &Path) -> std::io::Result<()> {
        let saved = Saved {
            format: 1,
            invites: self.invites.values().cloned().collect(),
            last_time: self.last_time.iter().map(|(k, t)| (hex32(k), *t)).collect(),
        };
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&saved).map_err(std::io::Error::other)?)?;
        std::fs::rename(&tmp, path)?;
        self.dirty = false;
        Ok(())
    }

    /// Reads state written by [`Directory::save`]. A missing file is a fresh start; a damaged one is an error (left
    /// alone, so invitations aren't silently lost).
    pub fn load(&mut self, path: &Path) -> std::io::Result<()> {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        let saved: Saved = serde_json::from_slice(&bytes).map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
        if saved.format != 1 {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, format!("state format {} (expected 1)", saved.format)));
        }
        self.invites = saved.invites.into_iter().filter(|i| normalize_code(&i.code).as_deref() == Some(&i.code)).map(|i| (i.code.clone(), i)).collect();
        self.last_time = saved.last_time.iter().filter_map(|(k, t)| Some((parse_hex32(k)?, *t))).collect();
        Ok(())
    }
}

fn resolved(s: &Server, kind: &str) -> Resolved {
    Resolved {
        api: API_VERSION,
        address: addr(s.ip, s.port),
        code: display_code(&s.code),
        kind: kind.into(),
        name: s.info.name.clone(),
        password: s.info.password,
        relay: s.relay.clone(),
        server_key: s.server_key.clone(),
    }
}

fn addr(ip: IpAddr, port: u16) -> String {
    std::net::SocketAddr::new(ip, port).to_string()
}

fn parse_hex64(s: &str) -> Option<[u8; 64]> {
    let s = s.trim();
    if s.len() != 128 || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; 64];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// `%2D` and friends in a code typed into a URL; anything odd is left for [`normalize_code`] to refuse.
fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            let hex = |c: u8| (c as char).to_digit(16);
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(if b[i] == b'+' { b' ' } else { b[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    const T0: u64 = 1_800_000_000;
    const IP: IpAddr = IpAddr::V4(Ipv4Addr::new(25, 1, 2, 3));

    fn seed(n: u8) -> [u8; 32] {
        [n; 32]
    }

    fn signed(dir: &mut Directory, s: [u8; 32], path: &str, body: &str, peer: IpAddr, now: u64) -> Response {
        let (key, sig) = revived_proto::sign_directory(&s, path, body.as_bytes());
        let (k, g) = (hex32(&key), sig.iter().map(|b| format!("{b:02x}")).collect::<String>());
        dir.handle(&Request { method: "POST", path, key: Some(&k), signature: Some(&g), body: body.as_bytes(), peer }, now)
    }

    fn get(dir: &mut Directory, path: &str, peer: IpAddr, now: u64) -> Response {
        dir.handle(&Request { method: "GET", path, key: None, signature: None, body: b"", peer }, now)
    }

    fn beat(dir: &mut Directory, s: u8, listed: bool, time: u64, now: u64) -> Response {
        let hb = Heartbeat { api: API_VERSION, time, port: 7777, listed, info: Info { name: format!("srv{s}"), players: s, max_players: 16, ..Default::default() }, relay: String::new(), server_key: String::new() };
        signed(dir, seed(s), "/v1/heartbeat", &serde_json::to_string(&hb).unwrap(), IP, now)
    }

    fn listed(dir: &mut Directory, now: u64) -> Vec<String> {
        let r = get(dir, "/v1/servers", IP, now);
        assert_eq!(r.status, 200);
        serde_json::from_str::<List>(&r.body).unwrap().servers.into_iter().map(|l| l.info.name).collect()
    }

    fn invite(dir: &mut Directory, s: u8, minutes: u32, uses: u32, time: u64) -> Response {
        let body = serde_json::to_string(&InviteRequest { api: API_VERSION, time, minutes, uses }).unwrap();
        signed(dir, seed(s), "/v1/invite", &body, IP, time)
    }

    #[test]
    fn listings_expire_without_heartbeats_and_heartbeats_keep_them() {
        let mut d = Directory::new(DEFAULT_TTL_S);
        let r = beat(&mut d, 1, true, T0, T0);
        assert_eq!(r.status, 200, "{}", r.body);
        let reg: Registered = serde_json::from_str(&r.body).unwrap();
        assert_eq!(normalize_code(&reg.code), Some(server_code(&revived_proto::directory_public_key(&seed(1)))));
        assert_eq!(listed(&mut d, T0 + 1), ["srv1"]);
        assert_eq!(beat(&mut d, 1, true, T0 + 60, T0 + 60).status, 200);
        assert_eq!(listed(&mut d, T0 + 60 + DEFAULT_TTL_S - 1), ["srv1"], "refreshed");
        assert!(listed(&mut d, T0 + 60 + DEFAULT_TTL_S).is_empty(), "expired");
        let code = reg.code;
        assert_eq!(get(&mut d, &format!("/v1/resolve/{code}"), IP, T0 + 60 + DEFAULT_TTL_S).status, 404, "an expired server's code leads nowhere");
    }

    #[test]
    fn forged_replayed_and_stale_heartbeats_are_refused() {
        let mut d = Directory::new(DEFAULT_TTL_S);
        let hb = serde_json::to_string(&Heartbeat { api: API_VERSION, time: T0, port: 7777, listed: true, info: Info::default(), relay: String::new(), server_key: String::new() }).unwrap();
        // Signed by one key, presented as another's.
        let (_, sig) = revived_proto::sign_directory(&seed(1), "/v1/heartbeat", hb.as_bytes());
        let other = hex32(&revived_proto::directory_public_key(&seed(2)));
        let g: String = sig.iter().map(|b| format!("{b:02x}")).collect();
        let r = d.handle(&Request { method: "POST", path: "/v1/heartbeat", key: Some(&other), signature: Some(&g), body: hb.as_bytes(), peer: IP }, T0);
        assert_eq!(r.status, 401);
        // A body changed after signing (players, listed flag).
        let (k, sig) = revived_proto::sign_directory(&seed(1), "/v1/heartbeat", hb.as_bytes());
        let (k, g) = (hex32(&k), sig.iter().map(|b| format!("{b:02x}")).collect::<String>());
        let tampered = hb.replace("\"listed\":true", "\"listed\":false");
        let r = d.handle(&Request { method: "POST", path: "/v1/heartbeat", key: Some(&k), signature: Some(&g), body: tampered.as_bytes(), peer: IP }, T0);
        assert_eq!(r.status, 401);
        // A heartbeat's signature reused for a withdrawal.
        let r = d.handle(&Request { method: "POST", path: "/v1/withdraw", key: Some(&k), signature: Some(&g), body: hb.as_bytes(), peer: IP }, T0);
        assert_eq!(r.status, 401);
        // Missing headers.
        let r = d.handle(&Request { method: "POST", path: "/v1/heartbeat", key: None, signature: None, body: hb.as_bytes(), peer: IP }, T0);
        assert_eq!(r.status, 401);
        assert!(listed(&mut d, T0).is_empty());
        // The genuine one passes once; the same bytes again are a replay.
        assert_eq!(beat(&mut d, 1, true, T0, T0).status, 200);
        let again = beat(&mut d, 1, true, T0, T0 + 30);
        assert_eq!(again.status, 409, "{}", again.body);
        // Too old or from the future.
        assert_eq!(beat(&mut d, 3, true, T0 - MAX_SKEW_S - 1, T0).status, 400);
        assert_eq!(beat(&mut d, 3, true, T0 + MAX_SKEW_S + 1, T0).status, 400);
        // Too soon after the last one.
        assert_eq!(beat(&mut d, 1, true, T0 + 1, T0 + 1).status, 429);
    }

    #[test]
    fn other_api_versions_are_refused_by_name() {
        let mut d = Directory::new(DEFAULT_TTL_S);
        let body = serde_json::to_string(&Heartbeat { api: 2, time: T0, port: 7777, listed: true, info: Info::default(), relay: String::new(), server_key: String::new() }).unwrap();
        let r = signed(&mut d, seed(1), "/v1/heartbeat", &body, IP, T0);
        assert_eq!(r.status, 400);
        assert!(r.body.contains("version 2") && r.body.contains("version 1"), "{}", r.body);
        let r = get(&mut d, "/v2/servers", IP, T0);
        assert_eq!(r.status, 404);
        assert!(r.body.contains("API version 1"), "{}", r.body);
        let info: serde_json::Value = serde_json::from_str(&get(&mut d, "/v1", IP, T0).body).unwrap();
        assert_eq!(info["api"], API_VERSION);
    }

    #[test]
    fn withdrawal_unlists_at_once_and_ends_invitations() {
        let mut d = Directory::new(DEFAULT_TTL_S);
        beat(&mut d, 1, true, T0, T0);
        let inv: Invite = serde_json::from_str(&invite(&mut d, 1, 60, 0, T0 + 1).body).unwrap();
        let body = serde_json::to_string(&Withdraw { api: API_VERSION, time: T0 + 2 }).unwrap();
        // Someone else can't withdraw it.
        assert_eq!(signed(&mut d, seed(9), "/v1/withdraw", &body, IP, T0 + 2).status, 200, "withdrawing nothing is fine");
        assert_eq!(listed(&mut d, T0 + 2), ["srv1"]);
        let r = signed(&mut d, seed(1), "/v1/withdraw", &body, IP, T0 + 2);
        assert_eq!(r.status, 200);
        assert!(r.body.contains("\"withdrawn\":true") && r.body.contains("\"invites_removed\":1"), "{}", r.body);
        assert!(listed(&mut d, T0 + 3).is_empty());
        assert_eq!(get(&mut d, &format!("/v1/resolve/{}", inv.code), IP, T0 + 3).status, 404);
        // The withdrawal can't be replayed after the server comes back.
        assert_eq!(beat(&mut d, 1, true, T0 + 60, T0 + 60).status, 200);
        assert_eq!(signed(&mut d, seed(1), "/v1/withdraw", &body, IP, T0 + 61).status, 409);
        assert_eq!(listed(&mut d, T0 + 61), ["srv1"]);
    }

    #[test]
    fn private_servers_stay_unlisted_but_their_code_works() {
        let mut d = Directory::new(DEFAULT_TTL_S);
        let reg: Registered = serde_json::from_str(&beat(&mut d, 2, false, T0, T0).body).unwrap();
        assert!(!reg.listed);
        assert!(listed(&mut d, T0).is_empty());
        let all = get(&mut d, "/v1/servers", IP, T0).body;
        assert!(!all.contains("srv2") && !all.contains(&reg.code), "{all}");
        let r = get(&mut d, &format!("/v1/resolve/{}", reg.code.to_lowercase()), IP, T0);
        assert_eq!(r.status, 200, "{}", r.body);
        let res: Resolved = serde_json::from_str(&r.body).unwrap();
        assert_eq!((res.address.as_str(), res.kind.as_str(), res.name.as_str()), ("25.1.2.3:7777", "server", "srv2"));
        // What a listing publishes: no key, no player names.
        beat(&mut d, 3, true, T0, T0);
        let body = get(&mut d, "/v1/servers", IP, T0).body;
        assert!(!body.contains(&hex32(&revived_proto::directory_public_key(&seed(3)))));
        assert!(!body.contains("player_names") && !body.contains("uptime"), "{body}");
    }

    #[test]
    fn invitations_expire_run_out_and_can_be_revoked() {
        let mut d = Directory::new(DEFAULT_TTL_S);
        assert_eq!(invite(&mut d, 7, 60, 0, T0).status, 409, "register first");
        assert_eq!(beat(&mut d, 1, true, T0, T0).status, 200);
        assert_eq!(invite(&mut d, 1, 0, 0, T0 + 1).status, 400);
        assert_eq!(invite(&mut d, 1, MAX_INVITE_MINUTES + 1, 0, T0 + 2).status, 400);
        let short: Invite = serde_json::from_str(&invite(&mut d, 1, 1, 0, T0 + 3).body).unwrap();
        let twice: Invite = serde_json::from_str(&invite(&mut d, 1, 60, 2, T0 + 4).body).unwrap();
        let revoked: Invite = serde_json::from_str(&invite(&mut d, 1, 60, 0, T0 + 5).body).unwrap();
        assert_eq!(short.expires_at, T0 + 3 + 60);
        let look = |d: &mut Directory, code: &str, now: u64| get(d, &format!("/v1/resolve/{code}"), IpAddr::V4(Ipv4Addr::new(25, 9, 9, (now % 200) as u8)), now);
        let ok = look(&mut d, &short.code, T0 + 10);
        assert_eq!(ok.status, 200);
        assert_eq!(serde_json::from_str::<Resolved>(&ok.body).unwrap().kind, "invite");
        assert_eq!(look(&mut d, &short.code, T0 + 63).status, 410, "expired");
        assert!(look(&mut d, &short.code, T0 + 63).body.contains("expired"));
        assert_eq!(look(&mut d, &twice.code, T0 + 10).status, 200);
        assert_eq!(look(&mut d, &twice.code, T0 + 11).status, 200);
        let r = look(&mut d, &twice.code, T0 + 12);
        assert_eq!(r.status, 410);
        assert!(r.body.contains("used up"));
        // Only its own server can revoke it.
        beat(&mut d, 2, true, T0 + 6, T0 + 6);
        let rv = |time| serde_json::to_string(&RevokeRequest { api: API_VERSION, time, code: revoked.code.clone() }).unwrap();
        assert_eq!(signed(&mut d, seed(2), "/v1/revoke", &rv(T0 + 20), IP, T0 + 20).status, 404);
        assert_eq!(look(&mut d, &revoked.code, T0 + 21).status, 200);
        assert_eq!(signed(&mut d, seed(1), "/v1/revoke", &rv(T0 + 22), IP, T0 + 22).status, 200);
        let r = look(&mut d, &revoked.code, T0 + 23);
        assert_eq!(r.status, 410);
        assert!(r.body.contains("revoked"));
        // A live invitation of a server that went offline.
        let later: Invite = serde_json::from_str(&invite(&mut d, 2, 600, 0, T0 + 30).body).unwrap();
        assert_eq!(look(&mut d, &later.code, T0 + 30 + DEFAULT_TTL_S).status, 404);
    }

    #[test]
    fn guessing_codes_is_rate_limited_and_hosts_cant_flood() {
        let mut d = Directory::new(DEFAULT_TTL_S);
        for _ in 0..MAX_RESOLVES_PER_MINUTE {
            assert_eq!(get(&mut d, "/v1/resolve/AAAA-AAAA", IP, T0).status, 404);
        }
        assert_eq!(get(&mut d, "/v1/resolve/AAAA-AAAA", IP, T0).status, 429);
        assert_eq!(get(&mut d, "/v1/resolve/AAAA-AAAA", IP, T0 + 60).status, 404, "a new minute");
        assert_eq!(get(&mut d, "/v1/resolve/not-a-real-code", IpAddr::V4(Ipv4Addr::LOCALHOST), T0).status, 400);
        for s in 1..=MAX_KEYS_PER_IP as u8 {
            assert_eq!(beat(&mut d, s, true, T0, T0).status, 200);
        }
        assert_eq!(beat(&mut d, 99, true, T0, T0).status, 429);
    }

    #[test]
    fn invitations_and_timestamps_survive_a_restart() {
        let dir = std::env::temp_dir().join(format!("sixm-directory-state-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        let mut d = Directory::new(DEFAULT_TTL_S);
        beat(&mut d, 1, true, T0, T0);
        let inv: Invite = serde_json::from_str(&invite(&mut d, 1, 60, 0, T0 + 1).body).unwrap();
        assert!(d.dirty);
        d.save(&path).unwrap();
        let mut e = Directory::new(DEFAULT_TTL_S);
        e.load(&path).unwrap();
        assert_eq!(beat(&mut e, 1, true, T0, T0 + 20).status, 409, "a pre-restart heartbeat can't be replayed");
        assert_eq!(beat(&mut e, 1, true, T0 + 20, T0 + 20).status, 200);
        assert_eq!(get(&mut e, &format!("/v1/resolve/{}", inv.code), IP, T0 + 21).status, 200);
        std::fs::write(&path, "{not json").unwrap();
        assert!(Directory::new(DEFAULT_TTL_S).load(&path).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn percent_decoding_is_safe() {
        assert_eq!(percent_decode("ABCD%2D1234"), "ABCD-1234");
        assert_eq!(percent_decode("%"), "%");
        assert_eq!(percent_decode("%4"), "%4");
        assert_eq!(percent_decode("%zz+"), "%zz ");
        assert_eq!(percent_decode("%E2%82"), "\u{fffd}");
        assert_eq!(percent_decode("%\u{e9}9"), "%\u{e9}9", "no panic on a multi-byte character");
    }

    #[test]
    fn a_relay_named_in_the_heartbeat_reaches_the_list_and_lookups() {
        let mut d = Directory::new(DEFAULT_TTL_S);
        let hb = |relay: &str, time: u64| Heartbeat { api: API_VERSION, time, port: 7777, listed: true, info: Info::default(), relay: relay.into(), server_key: if relay.is_empty() { String::new() } else { "ab".repeat(32) } };
        for (i, bad) in ["nohost", "relay.example:0", "a b:7801", "http://x:1", &format!("{}:1", "x".repeat(300))].iter().enumerate() {
            let r = signed(&mut d, seed(1), "/v1/heartbeat", &serde_json::to_string(&hb(bad, T0 + i as u64)).unwrap(), IP, T0);
            assert_eq!(r.status, 400, "{bad:?}");
        }
        let r = signed(&mut d, seed(1), "/v1/heartbeat", &serde_json::to_string(&hb("relay.example:7801", T0 + 10)).unwrap(), IP, T0);
        assert_eq!(r.status, 200, "{}", r.body);
        let reg: Registered = serde_json::from_str(&r.body).unwrap();
        let list: List = serde_json::from_str(&get(&mut d, "/v1/servers", IP, T0).body).unwrap();
        assert_eq!(list.servers[0].relay, "relay.example:7801");
        let res: Resolved = serde_json::from_str(&get(&mut d, &format!("/v1/resolve/{}", reg.code), IP, T0).body).unwrap();
        assert_eq!((res.address.as_str(), res.relay.as_str()), ("25.1.2.3:7777", "relay.example:7801"));
        assert_eq!((&list.servers[0].server_key, &res.server_key), (&"ab".repeat(32), &"ab".repeat(32)));
        let r = signed(&mut d, seed(2), "/v1/heartbeat", &serde_json::to_string(&Heartbeat { server_key: "ab".into(), ..hb("", T0 + 10) }).unwrap(), IP, T0);
        assert_eq!(r.status, 400, "not a key");
        // Without one, the field is left out, so version-1 readers see what they always did.
        let body = serde_json::to_string(&hb("", T0)).unwrap();
        assert!(!body.contains("relay") && !body.contains("server_key"));
        let old: Resolved = serde_json::from_str(r#"{"api":1,"address":"25.1.2.3:7777","code":"X","kind":"server","name":"n","password":false}"#).unwrap();
        assert_eq!(old.relay, "");
    }
}
