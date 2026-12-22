//! SixM v0.4: HTTP for server scripts.
//!
//! - [`Client`] runs scripts' outgoing requests (`PerformHttpRequest`) on worker threads, so a slow or
//!   dead remote host never stalls a server tick. Each request has a time limit, a response size limit
//!   and goes through [`Policy`]: an operator allowlist of host names and a guard that refuses loopback,
//!   private, link-local and other non-public addresses (server-side request forgery) unless the operator
//!   allows them. The guard checks the addresses a name resolves to, and the connection is made to those
//!   checked addresses only, so a name that resolves differently a second time (DNS rebinding) or a
//!   redirect to an internal address gets nowhere.
//! - [`Incoming`] and [`Reply`] carry requests to scripts' `SetHttpHandler` handlers from the server's
//!   local-only listener (`server/src/health.rs`) and their answers back.
//!
//! The behaviour follows FiveM's public documentation of `PerformHttpRequest` and `SetHttpHandler`
//! (docs.fivem.net); it was written from those pages only.

use std::collections::{BTreeMap, VecDeque};
use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The longest time limit a script may ask for, and the default.
pub const MAX_TIMEOUT: Duration = Duration::from_secs(30);
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(15);
/// The largest request body a script may send.
pub const MAX_REQUEST_BODY: usize = 2 << 20;
/// Redirects followed at most (each one goes through the policy again).
pub const MAX_REDIRECTS: u32 = 5;
/// Headers a script may send, and their total size.
pub const MAX_HEADERS: usize = 64;
pub const MAX_HEADER_BYTES: usize = 16 * 1024;
/// Requests waiting for a free worker; past that a request fails at once.
pub const MAX_QUEUED: usize = 256;
/// The longest URL accepted.
pub const MAX_URL: usize = 8 * 1024;

/// One host name pattern of the allowlist: `example.com` (that name only), `*.example.com` (its
/// subdomains, not the name itself), `*` (any host). An IP address literal matches itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HostPattern {
    Any,
    Exact(String),
    Suffix(String),
}

impl HostPattern {
    pub fn parse(s: &str) -> Option<Self> {
        let s = s.trim().to_ascii_lowercase();
        let s = s.strip_prefix('[').and_then(|r| r.strip_suffix(']')).map(str::to_string).unwrap_or(s);
        if s.is_empty() {
            return None;
        }
        if s == "*" {
            return Some(Self::Any);
        }
        if let Some(rest) = s.strip_prefix("*.") {
            let rest = rest.trim_end_matches('.');
            return (!rest.is_empty() && !rest.contains('*') && !rest.contains('/')).then(|| Self::Suffix(format!(".{rest}")));
        }
        let s = s.trim_end_matches('.');
        (!s.is_empty() && !s.contains('*') && !s.contains('/')).then(|| Self::Exact(s.to_string()))
    }

    pub fn matches(&self, host: &str) -> bool {
        match self {
            Self::Any => true,
            Self::Exact(h) => host == h,
            Self::Suffix(s) => host.len() > s.len() && host.ends_with(s.as_str()),
        }
    }
}

/// What scripts may reach. Set by the operator through convars (see `docs/sixm/http.md`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Policy {
    /// Host names requests may go to (`sixm_httpAllowedHosts`, comma or space separated). Empty: none.
    pub allowed: Vec<HostPattern>,
    /// Whether loopback, private and other non-public addresses may be reached (`sixm_httpAllowPrivate`).
    pub allow_private: bool,
    /// Requests running at once (`sixm_httpMaxConcurrent`); more wait in a queue.
    pub max_concurrent: usize,
    /// The largest response body read (`sixm_httpMaxResponseBytes`); a longer one fails the request.
    pub max_response: usize,
    /// The time limit of a request that names none.
    pub default_timeout: Duration,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            allowed: vec![HostPattern::Any],
            allow_private: false,
            max_concurrent: 16,
            max_response: 4 << 20,
            default_timeout: DEFAULT_TIMEOUT,
        }
    }
}

impl Policy {
    /// Parses an allowlist convar value: patterns separated by commas, semicolons or spaces.
    /// Returns the patterns and the parts that aren't patterns.
    pub fn parse_allowed(value: &str) -> (Vec<HostPattern>, Vec<String>) {
        let mut ok = Vec::new();
        let mut bad = Vec::new();
        for part in value.split([',', ';', ' ', '\t']).filter(|p| !p.trim().is_empty()) {
            match HostPattern::parse(part) {
                Some(p) => ok.push(p),
                None => bad.push(part.to_string()),
            }
        }
        (ok, bad)
    }

    /// Whether `host` (lowercase, no brackets) is on the allowlist.
    pub fn host_allowed(&self, host: &str) -> bool {
        self.allowed.iter().any(|p| p.matches(host))
    }

    /// Why `ip` may not be reached, or `None` if it may.
    pub fn refuse_ip(&self, ip: IpAddr) -> Option<&'static str> {
        if self.allow_private {
            // Even then, the unspecified address and multicast are never a server.
            return match ip {
                IpAddr::V4(v) if v.is_unspecified() || v.is_multicast() || v.is_broadcast() => Some("not a host address"),
                IpAddr::V6(v) if v.is_unspecified() || v.is_multicast() => Some("not a host address"),
                _ => None,
            };
        }
        non_public(ip)
    }
}

/// Why `ip` is not a public internet address (loopback, private, link-local, shared, reserved,
/// multicast...), or `None` if it is one. IPv6 addresses that embed an IPv4 address (mapped,
/// compatible, NAT64, 6to4, Teredo) are judged by that address.
pub fn non_public(ip: IpAddr) -> Option<&'static str> {
    match ip {
        IpAddr::V4(v) => non_public_v4(v),
        IpAddr::V6(v) => non_public_v6(v),
    }
}

fn non_public_v4(v: Ipv4Addr) -> Option<&'static str> {
    let [a, b, c, _] = v.octets();
    Some(match (a, b, c) {
        (127, ..) => "a loopback address",
        (10, ..) | (172, 16..=31, _) | (192, 168, _) => "a private address",
        (169, 254, _) => "a link-local address", // also where cloud instance metadata lives
        (100, 64..=127, _) => "a shared (carrier NAT) address",
        (0, ..) => "a \"this network\" address",
        (192, 0, 0) => "an IETF protocol address",
        (192, 0, 2) | (198, 51, 100) | (203, 0, 113) => "a documentation address",
        (198, 18..=19, _) => "a benchmarking address",
        (224..=239, ..) => "a multicast address",
        (240..=255, ..) => "a reserved address",
        _ => return None,
    })
}

fn non_public_v6(v: Ipv6Addr) -> Option<&'static str> {
    let s = v.segments();
    let embedded = |hi: u16, lo: u16| Ipv4Addr::new((hi >> 8) as u8, hi as u8, (lo >> 8) as u8, lo as u8);
    if v.is_loopback() {
        return Some("a loopback address");
    }
    if v.is_unspecified() {
        return Some("the unspecified address");
    }
    match s {
        // ::ffff:a.b.c.d (mapped) and ::a.b.c.d (compatible, deprecated)
        [0, 0, 0, 0, 0, 0xffff, hi, lo] | [0, 0, 0, 0, 0, 0, hi, lo] => return non_public_v4(embedded(hi, lo)),
        // 64:ff9b::/96 NAT64
        [0x64, 0xff9b, 0, 0, 0, 0, hi, lo] => return non_public_v4(embedded(hi, lo)),
        // 2002::/16 6to4: the IPv4 address is in segments 1 and 2
        [0x2002, hi, lo, ..] => return non_public_v4(embedded(hi, lo)),
        _ => {}
    }
    Some(match s[0] {
        0xfc00..=0xfdff => "a unique local (private) address",
        0xfe80..=0xfebf => "a link-local address",
        0xfec0..=0xfeff => "a site-local address",
        0xff00..=0xffff => "a multicast address",
        // 2001::/32 Teredo hides an IPv4 address; 2001:db8::/32 is documentation; 100::/64 discard.
        0x2001 if s[1] == 0 => "a Teredo address",
        0x2001 if s[1] == 0x0db8 => "a documentation address",
        0x0100 if s[1..4] == [0, 0, 0] => "a discard address",
        _ => return None,
    })
}

/// A script's request.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub url: String,
    /// `GET` when empty.
    pub method: String,
    pub body: Vec<u8>,
    pub headers: Vec<(String, String)>,
    /// Follow redirects (FiveM's `followLocation`, on by default).
    pub follow: bool,
    /// The time limit; `None` for the policy's default. Capped at [`MAX_TIMEOUT`].
    pub timeout: Option<Duration>,
}

/// How a request ended. A request that got any HTTP answer has its `status`, even 4xx and 5xx;
/// `status == 0` means no answer, and `error` says why.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
    /// Header names in lowercase. A repeated header's values are joined with `, `.
    pub headers: BTreeMap<String, String>,
    pub error: Option<String>,
}

impl Response {
    fn failed(why: impl Into<String>) -> Self {
        Self { error: Some(why.into()), ..Self::default() }
    }
}

/// A finished request, for the resource that made it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Done {
    pub id: u64,
    pub owner: String,
    pub response: Response,
}

/// Lowercase host and port of an `http` or `https` URL, checked before any connection.
pub fn check_url(url: &str) -> Result<(String, u16), String> {
    if url.len() > MAX_URL {
        return Err(format!("the URL is over {MAX_URL} bytes"));
    }
    let lower = url.trim_start().to_ascii_lowercase();
    let (rest, port) = if let Some(r) = lower.strip_prefix("http://") {
        (r, 80)
    } else if let Some(r) = lower.strip_prefix("https://") {
        (r, 443)
    } else {
        return Err("only http:// and https:// URLs can be requested".into());
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') {
        return Err("URLs with a user name or password are refused; send an Authorization header instead".into());
    }
    split_host_port(authority, port).ok_or_else(|| format!("{authority:?} is not a host name"))
}

/// `host[:port]` or `[v6][:port]`, lowercase, without brackets or a trailing dot.
fn split_host_port(netloc: &str, default_port: u16) -> Option<(String, u16)> {
    let (host, port) = if let Some(rest) = netloc.strip_prefix('[') {
        let (h, after) = rest.split_once(']')?;
        let port = match after {
            "" => default_port,
            p => p.strip_prefix(':')?.parse().ok()?,
        };
        (h.to_string(), port)
    } else {
        match netloc.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), p.parse().ok()?),
            None => (netloc.to_string(), default_port),
        }
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    (!host.is_empty() && port != 0).then_some((host, port))
}

/// The addresses `netloc` (`host:port`, from the HTTP client) may be reached at under `policy`: the
/// host must be on the allowlist and every address it resolves to must pass the guard (one bad
/// address refuses the name, so a name can't mix a public and an internal address).
pub fn resolve(policy: &Policy, netloc: &str) -> std::io::Result<Vec<SocketAddr>> {
    let refused = |why: String| std::io::Error::new(std::io::ErrorKind::PermissionDenied, why);
    let (host, port) = split_host_port(netloc, 80).ok_or_else(|| refused(format!("{netloc:?} is not a host name")))?;
    if !policy.host_allowed(&host) {
        return Err(refused(format!("{host} is not in sixm_httpAllowedHosts")));
    }
    // Every address is checked after resolution, so odd spellings of an address (`2130706433`,
    // `0x7f.1`) that a resolver turns into a loopback address are refused too.
    let addrs: Vec<SocketAddr> = match host.parse::<IpAddr>() {
        Ok(ip) => vec![SocketAddr::new(ip, port)],
        Err(_) => (host.as_str(), port).to_socket_addrs()?.collect(),
    };
    if addrs.is_empty() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, format!("{host} has no address")));
    }
    for a in &addrs {
        if let Some(why) = policy.refuse_ip(a.ip()) {
            return Err(refused(format!("{host} is {why} ({}); set sixm_httpAllowPrivate to reach it", a.ip())));
        }
    }
    Ok(addrs)
}

/// Runs one request to the end. Blocking: [`Client`] calls it on a worker thread.
pub fn perform(policy: &Policy, req: &Request) -> Response {
    if let Err(e) = check_url(&req.url) {
        return Response::failed(e);
    }
    if req.body.len() > MAX_REQUEST_BODY {
        return Response::failed(format!("the request body is over {MAX_REQUEST_BODY} bytes"));
    }
    if req.headers.len() > MAX_HEADERS || req.headers.iter().map(|(k, v)| k.len() + v.len()).sum::<usize>() > MAX_HEADER_BYTES {
        return Response::failed(format!("too many request headers (at most {MAX_HEADERS}, {MAX_HEADER_BYTES} bytes)"));
    }
    let method = if req.method.is_empty() { "GET".to_string() } else { req.method.to_ascii_uppercase() };
    if !method.bytes().all(|b| b.is_ascii_alphabetic()) || method.len() > 16 {
        return Response::failed(format!("{method:?} is not an HTTP method"));
    }
    let timeout = req.timeout.unwrap_or(policy.default_timeout).min(MAX_TIMEOUT);
    let deadline = Instant::now() + timeout;
    let p = policy.clone();
    let agent = ureq::AgentBuilder::new()
        .resolver(move |netloc: &str| resolve(&p, netloc))
        .timeout(timeout)
        .timeout_connect(timeout.min(Duration::from_secs(10)))
        .redirects(if req.follow { MAX_REDIRECTS } else { 0 })
        .max_idle_connections(0)
        .user_agent(concat!("SixM/", env!("CARGO_PKG_VERSION")))
        .build();
    let mut r = agent.request(&method, &req.url);
    for (k, v) in &req.headers {
        if k.is_empty() || k.bytes().any(|b| !b.is_ascii_graphic() || b == b':') || v.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0) {
            return Response::failed(format!("request header {k:?} is not valid"));
        }
        if k.eq_ignore_ascii_case("host") || k.eq_ignore_ascii_case("content-length") || k.eq_ignore_ascii_case("transfer-encoding") {
            continue; // set by the client from the URL and body
        }
        r = r.set(k, v);
    }
    let sent = if req.body.is_empty() && matches!(method.as_str(), "GET" | "HEAD" | "DELETE" | "OPTIONS") { r.call() } else { r.send_bytes(&req.body) };
    let resp = match sent {
        Ok(r) | Err(ureq::Error::Status(_, r)) => r,
        Err(ureq::Error::Transport(t)) => return Response::failed(transport_error(&t, Instant::now() >= deadline)),
    };
    let status = resp.status();
    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    for name in resp.headers_names() {
        let joined = resp.all(&name).join(", ");
        headers.insert(name.to_ascii_lowercase(), joined);
    }
    if let Some(len) = headers.get("content-length").and_then(|v| v.trim().parse::<u64>().ok()) {
        if len > policy.max_response as u64 {
            return Response::failed(format!("the response body is over {} bytes ({len})", policy.max_response));
        }
    }
    let mut body = Vec::new();
    match resp.into_reader().take(policy.max_response as u64 + 1).read_to_end(&mut body) {
        Ok(_) if body.len() > policy.max_response => {
            return Response::failed(format!("the response body is over {} bytes", policy.max_response));
        }
        Ok(_) => {}
        Err(e) if Instant::now() >= deadline || matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => {
            return Response::failed("timed out");
        }
        Err(e) => return Response::failed(format!("reading the response failed: {e}")),
    }
    Response { status, body, headers, error: None }
}

fn transport_error(t: &ureq::Transport, late: bool) -> String {
    // A refusal by the policy surfaces as a resolver error; show its own words.
    let mut src: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(t);
    while let Some(e) = src {
        if let Some(io) = e.downcast_ref::<std::io::Error>() {
            if io.kind() == std::io::ErrorKind::PermissionDenied {
                return format!("refused: {io}");
            }
            if io.kind() == std::io::ErrorKind::TimedOut || io.kind() == std::io::ErrorKind::WouldBlock {
                return "timed out".into();
            }
        }
        src = e.source();
    }
    if late {
        return "timed out".into();
    }
    let s = t.to_string();
    if s.contains("timed out") || s.contains("Timeout") {
        return "timed out".into();
    }
    s
}

struct Waiting {
    id: u64,
    owner: String,
    req: Request,
}

struct Running {
    owner: String,
    deadline: Instant,
}

/// Scripts' outgoing requests. Lives with the script runtime on the main thread; workers report back
/// through a channel that [`Client::poll`] drains.
pub struct Client {
    policy: Arc<Policy>,
    next: u64,
    queue: VecDeque<Waiting>,
    running: BTreeMap<u64, Running>,
    tx: mpsc::Sender<(u64, Response)>,
    rx: mpsc::Receiver<(u64, Response)>,
    /// Finished before they were polled (refused at once, or from the queue).
    ready: Vec<Done>,
}

impl Default for Client {
    fn default() -> Self {
        Self::new(Policy::default())
    }
}

impl Client {
    pub fn new(policy: Policy) -> Self {
        let (tx, rx) = mpsc::channel();
        Self { policy: Arc::new(policy), next: 0, queue: VecDeque::new(), running: BTreeMap::new(), tx, rx, ready: Vec::new() }
    }

    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    /// Applies to requests started from now on.
    pub fn set_policy(&mut self, policy: Policy) {
        self.policy = Arc::new(policy);
    }

    /// Requests running now and waiting.
    pub fn in_flight(&self) -> (usize, usize) {
        (self.running.len(), self.queue.len())
    }

    /// Queues `req` for resource `owner` and returns its id (from 1). Every request ends in exactly one
    /// [`Done`] from [`Client::poll`], unless [`Client::forget`] drops its owner first. Requests the
    /// policy refuses outright end without touching the network.
    pub fn submit(&mut self, owner: &str, req: Request) -> u64 {
        self.next += 1;
        let id = self.next;
        let early = check_url(&req.url).err().or_else(|| {
            let (host, _) = check_url(&req.url).ok()?;
            (!self.policy.host_allowed(&host)).then(|| format!("refused: {host} is not in sixm_httpAllowedHosts"))
        });
        if let Some(why) = early {
            self.ready.push(Done { id, owner: owner.to_string(), response: Response::failed(why) });
        } else if self.queue.len() >= MAX_QUEUED {
            self.ready.push(Done { id, owner: owner.to_string(), response: Response::failed(format!("too many HTTP requests waiting (over {MAX_QUEUED})")) });
        } else {
            self.queue.push_back(Waiting { id, owner: owner.to_string(), req });
            self.start_waiting();
        }
        id
    }

    fn start_waiting(&mut self) {
        while self.running.len() < self.policy.max_concurrent.max(1) {
            let Some(w) = self.queue.pop_front() else { break };
            let timeout = w.req.timeout.unwrap_or(self.policy.default_timeout).min(MAX_TIMEOUT);
            // A little slack over the request's own limit, for a worker stuck in a name lookup.
            let deadline = Instant::now() + timeout + Duration::from_secs(2);
            let (tx, policy, id) = (self.tx.clone(), self.policy.clone(), w.id);
            let spawned = std::thread::Builder::new().name("sixm-http".into()).spawn(move || {
                let r = perform(&policy, &w.req);
                let _ = tx.send((id, r));
            });
            match spawned {
                Ok(_) => {
                    self.running.insert(id, Running { owner: w.owner, deadline });
                }
                Err(e) => self.ready.push(Done { id, owner: w.owner, response: Response::failed(format!("can't start a worker: {e}")) }),
            }
        }
    }

    /// Requests that ended since the last call, in the order they ended. A worker that overstays its
    /// time limit (a hung name lookup) is given up on: its request ends as timed out and its slot is
    /// freed; whatever it finds later is dropped.
    pub fn poll(&mut self) -> Vec<Done> {
        let mut out = std::mem::take(&mut self.ready);
        while let Ok((id, response)) = self.rx.try_recv() {
            if let Some(r) = self.running.remove(&id).filter(|r| !r.owner.is_empty()) {
                out.push(Done { id, owner: r.owner, response });
            }
        }
        let now = Instant::now();
        let late: Vec<u64> = self.running.iter().filter(|(_, r)| r.deadline <= now).map(|(id, _)| *id).collect();
        for id in late {
            if let Some(r) = self.running.remove(&id).filter(|r| !r.owner.is_empty()) {
                out.push(Done { id, owner: r.owner, response: Response::failed("timed out") });
            }
        }
        self.start_waiting();
        out
    }

    /// Drops everything `owner` asked for (the resource stopped): no [`Done`] comes for them. Running
    /// workers finish on their own, within their time limit, and still hold their slot until then.
    pub fn forget(&mut self, owner: &str) {
        self.queue.retain(|w| w.owner != owner);
        self.ready.retain(|d| d.owner != owner);
        for r in self.running.values_mut() {
            if r.owner == owner {
                r.owner.clear();
            }
        }
    }
}

/// A request to a resource's `SetHttpHandler`, from the server's listener.
#[derive(Debug)]
pub struct Incoming {
    pub resource: String,
    /// Uppercase, as sent.
    pub method: String,
    /// The path after `/<resource>`, with the query: `/` for `/<resource>` and `/<resource>/`.
    pub path: String,
    /// Header names as sent, in order.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// The client's address and port (always a loopback address: the listener is local-only).
    pub address: String,
    /// Where the answer goes. Dropping it unanswered makes the listener answer 500.
    pub reply: mpsc::Sender<Reply>,
}

/// A handler's answer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn text(status: u16, body: &str) -> Self {
        Self { status, headers: vec![("Content-Type".into(), "text/plain; charset=utf-8".into())], body: format!("{body}\n").into_bytes() }
    }
}

/// The largest request body the listener passes to a handler, and the largest answer it sends.
pub const MAX_INCOMING_BODY: usize = 1 << 20;
pub const MAX_REPLY_BODY: usize = 8 << 20;
/// How long a handler has to answer before the listener answers 504 itself.
pub const HANDLER_TIMEOUT: Duration = Duration::from_secs(30);

#[cfg(test)]
mod tests;
