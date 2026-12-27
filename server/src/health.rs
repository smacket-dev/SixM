//! SixM v0.6: a local-only health and metrics endpoint, off by default (`health_port = 0`).
//!
//! With `health_port = N` the server answers HTTP on `127.0.0.1:N` only:
//!
//! - `GET /health`: JSON with uptime, players, resources, Lua memory, process memory, tick timing over
//!   the last [`TICK_WINDOW`] ticks, traffic totals and the next planned restart.
//! - `GET /metrics`: the same numbers in the Prometheus text format.
//!
//! It never lists players' names, addresses or identifiers. It is bound to the loopback address and
//! there is no setting to bind it elsewhere; a connection from any other address is closed unanswered,
//! and a request whose `Host` is not a loopback name is refused (so a web page can't read it through
//! DNS rebinding). To watch a server from another machine, tunnel to it (for example over SSH).
//!
//! The listener runs on its own thread with short timeouts, so a slow client never delays a tick. The
//! main loop publishes a fresh [`Health`] about once a second.
//!
//! SixM v0.4: with `http_handlers = true` the same listener also serves resources' `SetHttpHandler`
//! handlers under `/<resource>/...` (FiveM serves them on its game port; SixM keeps them on this
//! loopback-only listener). Each connection gets its own thread, at most [`MAX_CONNECTIONS`] at once;
//! a request is handed to the main loop ([`sixm_lua::HttpIncoming`]) and its answer awaited for at
//! most [`sixm_http::HANDLER_TIMEOUT`] (then 504). Bodies are limited to
//! [`sixm_http::MAX_INCOMING_BODY`] bytes and need a `Content-Length` (chunked uploads get 411).

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use sixm_lua::{HttpIncoming, HttpReply};

/// Connections served at once; more are closed unanswered until one ends.
pub const MAX_CONNECTIONS: usize = 32;

/// Ticks kept for the timing summary (10 seconds at 20 Hz).
pub const TICK_WINDOW: usize = 200;

/// The largest request read; longer ones are refused.
const MAX_REQUEST: usize = 8 * 1024;

/// How long one client may take to send its request or read the answer.
const IO_TIMEOUT: Duration = Duration::from_secs(2);

/// The last [`TICK_WINDOW`] ticks' durations and how many of them started late.
#[derive(Clone, Debug)]
pub struct TickRing {
    took_us: Vec<u32>,
    late: Vec<bool>,
    pos: usize,
}

impl Default for TickRing {
    fn default() -> Self {
        Self { took_us: Vec::with_capacity(TICK_WINDOW), late: Vec::with_capacity(TICK_WINDOW), pos: 0 }
    }
}

/// Tick timing over the window.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TickSummary {
    pub ticks: usize,
    pub mean_us: f64,
    pub p99_us: u32,
    pub max_us: u32,
    pub late: usize,
}

impl TickRing {
    /// One tick that took `took_us` and started `behind_us` after its scheduled time (late when that is
    /// more than one tick period, as in [`crate::perf`]).
    pub fn tick(&mut self, took_us: u64, behind_us: u64, period_us: u64) {
        let took = took_us.min(u64::from(u32::MAX)) as u32;
        let late = behind_us > period_us;
        if self.took_us.len() < TICK_WINDOW {
            self.took_us.push(took);
            self.late.push(late);
        } else {
            self.took_us[self.pos] = took;
            self.late[self.pos] = late;
            self.pos = (self.pos + 1) % TICK_WINDOW;
        }
    }

    pub fn summary(&self) -> TickSummary {
        let mut t = self.took_us.clone();
        t.sort_unstable();
        match t.len() {
            0 => TickSummary::default(),
            n => TickSummary {
                ticks: n,
                mean_us: t.iter().map(|&x| f64::from(x)).sum::<f64>() / n as f64,
                p99_us: t[(n * 99).div_ceil(100) - 1],
                max_us: t[n - 1],
                late: self.late.iter().filter(|&&l| l).count(),
            },
        }
    }
}

/// What the endpoint reports.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Health {
    pub version: String,
    pub proto: u16,
    pub uptime_s: u64,
    pub players: usize,
    pub max_players: u8,
    pub tick_rate: u8,
    pub tick: TickSummary,
    pub resources_found: usize,
    pub resources_started: usize,
    /// Bytes held by every started resource's Lua state.
    pub lua_memory_bytes: u64,
    /// The process's resident memory (working set on Windows); `None` where the system can't say.
    pub memory_bytes: Option<u64>,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub datagrams_in: u64,
    pub datagrams_out: u64,
    /// Seconds until the next planned restart, and why.
    pub restart_in_s: Option<u64>,
    pub restart_reason: Option<String>,
    /// Optional configured-resource status for the localhost health JSON only.
    pub required_resource_running: Option<bool>,
}

/// A JSON string literal.
pub fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_opt<T: ToString>(v: &Option<T>) -> String {
    v.as_ref().map_or("null".into(), T::to_string)
}

impl Health {
    pub fn to_json(&self) -> String {
        format!(
            concat!(
                "{{\"status\":\"ok\",\"version\":{},\"proto\":{},\"uptime_s\":{},",
                "\"players\":{},\"max_players\":{},",
                "\"tick\":{{\"rate_hz\":{},\"window\":{},\"mean_us\":{:.0},\"p99_us\":{},\"max_us\":{},\"late\":{}}},",
                "\"resources\":{{\"found\":{},\"started\":{},\"lua_memory_bytes\":{}}},",
                "\"memory_bytes\":{},",
                "\"traffic\":{{\"bytes_in\":{},\"bytes_out\":{},\"datagrams_in\":{},\"datagrams_out\":{}}},",
                "\"restart\":{{\"in_s\":{},\"reason\":{}}}{}}}\n"
            ),
            json_str(&self.version),
            self.proto,
            self.uptime_s,
            self.players,
            self.max_players,
            self.tick_rate,
            self.tick.ticks,
            self.tick.mean_us,
            self.tick.p99_us,
            self.tick.max_us,
            self.tick.late,
            self.resources_found,
            self.resources_started,
            self.lua_memory_bytes,
            json_opt(&self.memory_bytes),
            self.bytes_in,
            self.bytes_out,
            self.datagrams_in,
            self.datagrams_out,
            json_opt(&self.restart_in_s),
            self.restart_reason.as_deref().map_or("null".into(), json_str),
            match self.required_resource_running {
                Some(true) => ",\"required_resource_running\":true",
                Some(false) => ",\"required_resource_running\":false",
                None => "",
            },
        )
    }

    /// The Prometheus text exposition format (version 0.0.4).
    pub fn to_prometheus(&self) -> String {
        let mut out = String::new();
        let mut m = |name: &str, kind: &str, help: &str, value: String| {
            out.push_str(&format!("# HELP sixm_{name} {help}\n# TYPE sixm_{name} {kind}\nsixm_{name} {value}\n"));
        };
        m("uptime_seconds", "gauge", "Seconds since the server started.", self.uptime_s.to_string());
        m("players", "gauge", "Players connected, in every world.", self.players.to_string());
        m("max_players", "gauge", "The player limit.", self.max_players.to_string());
        m("tick_mean_microseconds", "gauge", "Mean tick time over the last ticks.", format!("{:.0}", self.tick.mean_us));
        m("tick_p99_microseconds", "gauge", "99th percentile tick time over the last ticks.", self.tick.p99_us.to_string());
        m("tick_max_microseconds", "gauge", "Longest tick over the last ticks.", self.tick.max_us.to_string());
        m("ticks_late", "gauge", "Ticks among the last ones that started more than a period late.", self.tick.late.to_string());
        m("resources_found", "gauge", "Resources found in the resources folder.", self.resources_found.to_string());
        m("resources_started", "gauge", "Resources running.", self.resources_started.to_string());
        m("lua_memory_bytes", "gauge", "Bytes held by running resources' Lua states.", self.lua_memory_bytes.to_string());
        if let Some(b) = self.memory_bytes {
            m("memory_bytes", "gauge", "Resident memory of the server process.", b.to_string());
        }
        m("received_bytes_total", "counter", "UDP payload bytes received.", self.bytes_in.to_string());
        m("sent_bytes_total", "counter", "UDP payload bytes sent.", self.bytes_out.to_string());
        m("received_datagrams_total", "counter", "UDP datagrams received.", self.datagrams_in.to_string());
        m("sent_datagrams_total", "counter", "UDP datagrams sent.", self.datagrams_out.to_string());
        if let Some(s) = self.restart_in_s {
            m("restart_in_seconds", "gauge", "Seconds until the next planned restart.", s.to_string());
        }
        out
    }
}

/// An HTTP answer: status code, content type and body.
#[derive(Debug, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub content_type: &'static str,
    pub body: String,
}

impl Answer {
    fn text(status: u16, body: &str) -> Self {
        Self { status, content_type: "text/plain; charset=utf-8", body: format!("{body}\n") }
    }

    fn bytes(&self) -> Vec<u8> {
        let reason = match self.status {
            200 => "OK",
            400 => "Bad Request",
            403 => "Forbidden",
            404 => "Not Found",
            405 => "Method Not Allowed",
            _ => reason(self.status),
        };
        format!(
            "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
             X-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n{}",
            self.status,
            self.content_type,
            self.body.len(),
            self.body
        )
        .into_bytes()
    }
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        204 => "No Content",
        301 => "Moved Permanently",
        302 => "Found",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        411 => "Length Required",
        413 => "Content Too Large",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        _ => "Status",
    }
}

/// A handler's answer as bytes. Headers the listener owns (length, connection, framing) and headers
/// with line breaks are dropped.
fn reply_bytes(r: &HttpReply, head_only: bool) -> Vec<u8> {
    let mut out = format!("HTTP/1.1 {} {}\r\n", r.status, reason(r.status));
    let mut typed = false;
    for (k, v) in &r.headers {
        let lk = k.to_ascii_lowercase();
        if matches!(lk.as_str(), "content-length" | "connection" | "transfer-encoding" | "keep-alive")
            || k.is_empty()
            || k.bytes().any(|b| !b.is_ascii_graphic() || b == b':')
            || v.bytes().any(|b| b == b'\r' || b == b'\n' || b == 0)
        {
            continue;
        }
        typed |= lk == "content-type";
        out.push_str(&format!("{k}: {v}\r\n"));
    }
    if !typed {
        out.push_str("Content-Type: text/plain; charset=utf-8\r\n");
    }
    out.push_str(&format!("Content-Length: {}\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n", r.body.len()));
    let mut bytes = out.into_bytes();
    if !head_only {
        bytes.extend_from_slice(&r.body);
    }
    bytes
}

/// The resource and the path after it, for `/<resource>[/rest]`. Resource names are letters, digits,
/// `_`, `-` and `.` (not `.` or `..`).
pub fn script_route(target: &str) -> Option<(String, String)> {
    let rest = target.strip_prefix('/')?;
    let end = rest.find(['/', '?']).unwrap_or(rest.len());
    let (name, after) = rest.split_at(end);
    if name.is_empty() || name == "." || name == ".." || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')) {
        return None;
    }
    let path = if after.is_empty() {
        "/".to_string()
    } else if after.starts_with('?') {
        format!("/{after}")
    } else {
        after.to_string()
    };
    Some((name.to_string(), path))
}

/// `host` (a `Host` header value) names this machine's loopback: `127.0.0.1`, `localhost` or `[::1]`,
/// with or without a port.
pub fn loopback_host(host: &str) -> bool {
    let host = host.trim().to_ascii_lowercase();
    let name = if let Some(rest) = host.strip_prefix('[') {
        rest.split_once(']').map(|(h, _)| h).unwrap_or("")
    } else {
        host.rsplit_once(':').map_or(host.as_str(), |(h, port)| if port.bytes().all(|b| b.is_ascii_digit()) { h } else { "" })
    };
    name == "localhost" || name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// Answers one request from `peer`. `None`: close without answering (the peer is not on this machine).
pub fn answer(peer: SocketAddr, request: &str, health: &Health) -> Option<Answer> {
    if !peer.ip().is_loopback() {
        return None;
    }
    let mut lines = request.split("\r\n");
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (method, target) = (first.next().unwrap_or_default(), first.next().unwrap_or_default());
    let host = lines.take_while(|l| !l.is_empty()).find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("host")).map(|(_, v)| v));
    if !host.is_some_and(loopback_host) {
        return Some(Answer::text(403, "forbidden: the Host must be 127.0.0.1, localhost or [::1]"));
    }
    if method != "GET" && method != "HEAD" {
        return Some(Answer::text(405, "only GET"));
    }
    let path = target.split('?').next().unwrap_or_default();
    Some(match path {
        "/health" | "/health.json" => Answer { status: 200, content_type: "application/json", body: health.to_json() },
        "/metrics" => Answer { status: 200, content_type: "text/plain; version=0.0.4; charset=utf-8", body: health.to_prometheus() },
        _ => Answer::text(404, "not found: try /health or /metrics, or /<resource>/ with http_handlers on"),
    })
}

/// The published state the endpoint reads.
pub type Shared = Arc<Mutex<Health>>;

/// Starts the endpoint on `127.0.0.1:port` (`0`: any free port, for tests). Returns the address it
/// listens on and the state to publish into. With `scripts`, other paths go to resources' handlers
/// through that channel (see the module notes).
pub fn serve(port: u16, scripts: Option<mpsc::Sender<HttpIncoming>>) -> std::io::Result<(SocketAddr, Shared)> {
    let listener = TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port))?;
    let addr = listener.local_addr()?;
    let shared: Shared = Arc::default();
    let state = shared.clone();
    let open = Arc::new(AtomicUsize::new(0));
    std::thread::Builder::new().name("health".into()).spawn(move || {
        for stream in listener.incoming().flatten() {
            if open.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
                continue; // dropped: too many at once
            }
            open.fetch_add(1, Ordering::SeqCst);
            let (state, scripts, open2) = (state.clone(), scripts.clone(), open.clone());
            let spawned = std::thread::Builder::new().name("health-conn".into()).spawn(move || {
                // A failed client is that client's problem only.
                let mut stream = stream;
                if handle(&mut stream, &state, scripts.as_ref()).is_ok() {
                    finish(&mut stream);
                }
                open2.fetch_sub(1, Ordering::SeqCst);
            });
            if spawned.is_err() {
                open.fetch_sub(1, Ordering::SeqCst);
            }
        }
    })?;
    Ok((addr, shared))
}

/// Closes after an answer. Closing with part of the request unread resets the connection, and the caller (a reverse
/// proxy, say) loses the answer, such as a 413 to a large body. So this side says it is done, then reads the rest away.
fn finish(stream: &mut TcpStream) {
    const LONGEST: Duration = Duration::from_secs(2);
    const MOST: usize = 32 * 1024 * 1024;
    let end = Instant::now() + LONGEST;
    let (mut chunk, mut read) = ([0u8; 16 * 1024], 0);
    if stream.shutdown(std::net::Shutdown::Write).is_err() {
        return;
    }
    while read < MOST {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() || stream.set_read_timeout(Some(left)).is_err() {
            return;
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => read += n,
        }
    }
}

fn handle(stream: &mut TcpStream, state: &Shared, scripts: Option<&mpsc::Sender<HttpIncoming>>) -> std::io::Result<()> {
    let peer = stream.peer_addr()?;
    if !peer.ip().is_loopback() {
        return Ok(()); // dropped: closed unanswered
    }
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 4096];
    let head_end = loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p + 4;
        }
        if buf.len() > MAX_REQUEST {
            return stream.write_all(&Answer::text(400, "request too large").bytes());
        }
        match stream.read(&mut chunk)? {
            0 => return Ok(()),
            n => buf.extend_from_slice(&chunk[..n]),
        }
    };
    let request = String::from_utf8_lossy(&buf[..head_end]).into_owned();
    let target = request.split(' ').nth(1).unwrap_or_default();
    let path = target.split('?').next().unwrap_or_default();
    let fixed = matches!(path, "/health" | "/health.json" | "/metrics");
    let route = scripts.filter(|_| !fixed).and_then(|tx| Some((tx, script_route(target)?)));
    let Some((tx, (resource, sub))) = route else {
        let health = state.lock().map(|h| h.clone()).unwrap_or_default();
        if let Some(a) = answer(peer, &request, &health) {
            let mut bytes = a.bytes();
            if request.starts_with("HEAD ") {
                let end = bytes.windows(4).position(|w| w == b"\r\n\r\n").map_or(bytes.len(), |p| p + 4);
                bytes.truncate(end);
            }
            stream.write_all(&bytes)?;
        }
        return Ok(());
    };
    let reply = script_request(stream, peer, &request, &buf[head_end..], tx, resource, sub)?;
    stream.write_all(&reply_bytes(&reply, request.starts_with("HEAD ")))
}

/// Reads the body of a request for a resource's handler, hands it over and waits for the answer.
fn script_request(
    stream: &mut TcpStream,
    peer: SocketAddr,
    head: &str,
    already: &[u8],
    tx: &mpsc::Sender<HttpIncoming>,
    resource: String,
    path: String,
) -> std::io::Result<HttpReply> {
    let mut lines = head.split("\r\n");
    let method = lines.next().unwrap_or_default().split(' ').next().unwrap_or_default().to_string();
    let headers: Vec<(String, String)> = lines
        .take_while(|l| !l.is_empty())
        .filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim().to_string(), v.trim().to_string())))
        .collect();
    let get = |name: &str| headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str());
    if !get("host").is_some_and(loopback_host) {
        return Ok(HttpReply::text(403, "forbidden: the Host must be 127.0.0.1, localhost or [::1]"));
    }
    if method.is_empty() || !method.bytes().all(|b| b.is_ascii_uppercase()) {
        return Ok(HttpReply::text(400, "bad request"));
    }
    if get("transfer-encoding").is_some() {
        return Ok(HttpReply::text(411, "send a Content-Length (chunked bodies are not accepted)"));
    }
    let len = match get("content-length").map(|v| v.parse::<usize>()) {
        None => 0,
        Some(Ok(n)) => n,
        Some(Err(_)) => return Ok(HttpReply::text(400, "bad Content-Length")),
    };
    if len > sixm_http::MAX_INCOMING_BODY {
        return Ok(HttpReply::text(413, &format!("the body is over {} bytes", sixm_http::MAX_INCOMING_BODY)));
    }
    let mut body = already[..already.len().min(len)].to_vec();
    let mut chunk = [0u8; 8192];
    while body.len() < len {
        match stream.read(&mut chunk)? {
            0 => return Ok(HttpReply::text(400, "the body ended early")),
            n => body.extend_from_slice(&chunk[..n.min(len - body.len())]),
        }
    }
    let (reply_tx, reply_rx) = mpsc::channel();
    let req = HttpIncoming { resource, method, path, headers, body, address: peer.to_string(), reply: reply_tx };
    if tx.send(req).is_err() {
        return Ok(HttpReply::text(503, "the server is shutting down"));
    }
    Ok(match reply_rx.recv_timeout(sixm_http::HANDLER_TIMEOUT) {
        Ok(r) => r,
        Err(mpsc::RecvTimeoutError::Timeout) => HttpReply::text(504, "the resource's handler did not answer in time"),
        Err(mpsc::RecvTimeoutError::Disconnected) => HttpReply::text(500, "the request was dropped unanswered"),
    })
}

/// The process's resident memory in bytes, or `None` where the system can't say.
pub fn process_memory() -> Option<u64> {
    sys::process_memory()
}

#[cfg(windows)]
mod sys {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    pub fn process_memory() -> Option<u64> {
        let size = std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
        // SAFETY: GetCurrentProcess returns a pseudo-handle that needs no closing and is valid for this
        // process. K32GetProcessMemoryInfo writes at most `size` bytes into `pmc`, a writable local of
        // exactly that size; a zero return means failure and `pmc` is then not read.
        let mut pmc: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
        pmc.cb = size;
        let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut pmc, size) } != 0;
        ok.then_some(pmc.WorkingSetSize as u64)
    }
}

#[cfg(target_os = "linux")]
mod sys {
    pub fn process_memory() -> Option<u64> {
        let status = std::fs::read_to_string("/proc/self/status").ok()?;
        let kb = status.lines().find_map(|l| l.strip_prefix("VmRSS:"))?.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()?;
        Some(kb * 1024)
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod sys {
    pub fn process_memory() -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Health {
        Health {
            version: "0.0.91".into(),
            proto: 5,
            uptime_s: 42,
            players: 3,
            max_players: 16,
            tick_rate: 20,
            tick: TickSummary { ticks: 200, mean_us: 512.4, p99_us: 900, max_us: 1500, late: 1 },
            resources_found: 4,
            resources_started: 2,
            lua_memory_bytes: 1 << 20,
            memory_bytes: Some(50 << 20),
            bytes_in: 10,
            bytes_out: 20,
            datagrams_in: 1,
            datagrams_out: 2,
            restart_in_s: Some(600),
            restart_reason: Some("new \"map\"".into()),
            required_resource_running: None,
        }
    }

    fn local() -> SocketAddr {
        "127.0.0.1:50000".parse().unwrap()
    }

    #[test]
    fn tick_ring_keeps_the_last_window() {
        let mut r = TickRing::default();
        assert_eq!(r.summary(), TickSummary::default());
        for i in 1..=(TICK_WINDOW as u64 + 50) {
            r.tick(i, if i == 10 || i == 240 { 200_000 } else { 0 }, 50_000);
        }
        let s = r.summary();
        assert_eq!((s.ticks, s.max_us, s.late), (TICK_WINDOW, 250, 1), "tick 10 left the window, tick 240 is in it");
        assert_eq!(s.p99_us, 248);
        assert!((s.mean_us - 150.5).abs() < 1e-9);
    }

    #[test]
    fn json_and_prometheus_carry_every_number() {
        let j = sample().to_json();
        assert!(j.starts_with("{\"status\":\"ok\",\"version\":\"0.0.91\",\"proto\":5,\"uptime_s\":42,\"players\":3,"), "{j}");
        assert!(j.contains("\"tick\":{\"rate_hz\":20,\"window\":200,\"mean_us\":512,\"p99_us\":900,\"max_us\":1500,\"late\":1}"), "{j}");
        assert!(j.contains("\"memory_bytes\":52428800"), "{j}");
        assert!(j.contains("\"restart\":{\"in_s\":600,\"reason\":\"new \\\"map\\\"\"}"), "{j}");
        let none = Health { memory_bytes: None, restart_in_s: None, restart_reason: None, ..sample() }.to_json();
        assert!(none.contains("\"memory_bytes\":null") && none.contains("\"restart\":{\"in_s\":null,\"reason\":null}"), "{none}");
        assert!(!j.contains("\"required_resource_running\""));
        let not_running = Health { required_resource_running: Some(false), ..sample() };
        assert!(not_running.to_json().contains("\"required_resource_running\":false"));
        let p = sample().to_prometheus();
        assert_eq!(not_running.to_prometheus(), p);
        assert!(p.contains("# TYPE sixm_players gauge\nsixm_players 3\n"), "{p}");
        assert!(p.contains("sixm_sent_bytes_total 20\n") && p.contains("sixm_restart_in_seconds 600\n"), "{p}");
    }

    #[test]
    fn answers_local_requests() {
        let a = answer(local(), "GET /health HTTP/1.1\r\nHost: 127.0.0.1:30121\r\n\r\n", &sample()).unwrap();
        assert_eq!((a.status, a.content_type), (200, "application/json"));
        let a = answer(local(), "GET /metrics HTTP/1.1\r\nhost: localhost\r\n\r\n", &sample()).unwrap();
        assert_eq!(a.status, 200);
        let v6: SocketAddr = "[::1]:5".parse().unwrap();
        assert_eq!(answer(v6, "GET /health?x=1 HTTP/1.1\r\nHost: [::1]:30121\r\n\r\n", &sample()).unwrap().status, 200);
        assert_eq!(answer(local(), "GET /players.json HTTP/1.1\r\nHost: localhost\r\n\r\n", &sample()).unwrap().status, 404);
        assert_eq!(answer(local(), "POST /health HTTP/1.1\r\nHost: localhost\r\n\r\n", &sample()).unwrap().status, 405);
    }

    #[test]
    fn refuses_other_machines_and_foreign_hosts() {
        let req = "GET /health HTTP/1.1\r\nHost: 127.0.0.1\r\n\r\n";
        for peer in ["25.1.2.3:4000", "192.168.1.20:4000", "[2001:db8::1]:4000"] {
            assert_eq!(answer(peer.parse().unwrap(), req, &sample()), None, "{peer}");
        }
        // DNS rebinding: a page on evil.example resolved to 127.0.0.1 still sends its own name.
        for host in ["evil.example", "evil.example:30121", "127.0.0.1.evil.example", "25.1.2.3", "localhost.", ""] {
            let req = format!("GET /health HTTP/1.1\r\nHost: {host}\r\n\r\n");
            assert_eq!(answer(local(), &req, &sample()).unwrap().status, 403, "{host:?}");
        }
        assert_eq!(answer(local(), "GET /health HTTP/1.1\r\n\r\n", &sample()).unwrap().status, 403, "no Host");
    }

    fn fetch(addr: SocketAddr, req: &str) -> String {
        let mut s = TcpStream::connect(addr).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s.write_all(req.as_bytes()).unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    }

    #[test]
    fn serves_over_tcp_on_loopback_only() {
        let (addr, shared) = serve(0, None).unwrap();
        assert!(addr.ip().is_loopback());
        *shared.lock().unwrap() = sample();
        let host = format!("Host: 127.0.0.1:{}", addr.port());
        let got = fetch(addr, &format!("GET /health HTTP/1.1\r\n{host}\r\n\r\n"));
        assert!(got.starts_with("HTTP/1.1 200 OK\r\n"), "{got}");
        assert!(got.contains("\r\n\r\n{\"status\":\"ok\""), "{got}");
        let head = fetch(addr, &format!("HEAD /metrics HTTP/1.1\r\n{host}\r\n\r\n"));
        assert!(head.starts_with("HTTP/1.1 200 OK\r\n") && head.ends_with("\r\n\r\n"), "{head}");
        let too_big = fetch(addr, &format!("GET /health HTTP/1.1\r\nX: {}\r\n", "a".repeat(MAX_REQUEST + 10)));
        assert!(too_big.starts_with("HTTP/1.1 400"), "{too_big}");
        // Not reachable on other addresses of this machine.
        if let Ok(ips) = std::net::UdpSocket::bind("0.0.0.0:0").and_then(|s| s.connect("25.1.2.3:9").and(s.local_addr())) {
            if !ips.ip().is_unspecified() && !ips.ip().is_loopback() {
                assert!(TcpStream::connect_timeout(&SocketAddr::new(ips.ip(), addr.port()), Duration::from_secs(1)).is_err());
            }
        }
    }

    #[test]
    fn routes_resource_paths() {
        assert_eq!(script_route("/api"), Some(("api".into(), "/".into())));
        assert_eq!(script_route("/api/"), Some(("api".into(), "/".into())));
        assert_eq!(script_route("/api?x=1"), Some(("api".into(), "/?x=1".into())));
        assert_eq!(script_route("/my-res.v2/a/b?c"), Some(("my-res.v2".into(), "/a/b?c".into())));
        for bad in ["/", "", "api", "/../x", "/./x", "/a%2f/x", "/a b/"] {
            assert_eq!(script_route(bad), None, "{bad}");
        }
    }

    /// Serves with resource handlers on; a thread stands in for the main loop and answers each request
    /// with its method, resource, path and body (resource "silent" drops it unanswered).
    fn serve_scripts() -> SocketAddr {
        let (tx, rx) = mpsc::channel::<HttpIncoming>();
        let (addr, shared) = serve(0, Some(tx)).unwrap();
        *shared.lock().unwrap() = sample();
        std::thread::spawn(move || {
            for req in rx {
                if req.resource == "silent" {
                    continue;
                }
                let body = format!("{} {} {} {} {}", req.method, req.resource, req.path, String::from_utf8_lossy(&req.body), req.address.starts_with("127.0.0.1:"));
                let _ = req.reply.send(HttpReply {
                    status: 201,
                    headers: vec![("X-A".into(), "b".into()), ("Content-Length".into(), "999".into()), ("X-Bad".into(), "a\r\nInjected: 1".into())],
                    body: body.into_bytes(),
                });
            }
        });
        addr
    }

    #[test]
    fn serves_resource_handlers_beside_health() {
        let addr = serve_scripts();
        let host = format!("Host: 127.0.0.1:{}", addr.port());
        let got = fetch(addr, &format!("POST /api/items?x=1 HTTP/1.1\r\n{host}\r\nContent-Length: 5\r\n\r\nhello"));
        assert!(got.starts_with("HTTP/1.1 201 Created\r\n"), "{got}");
        assert!(got.contains("X-A: b\r\n") && got.contains("Content-Length: 30\r\n"), "{got}");
        assert!(!got.contains("999") && !got.contains("Injected"), "{got}");
        assert!(got.ends_with("\r\n\r\nPOST api /items?x=1 hello true"), "{got}");
        // Health is still there.
        assert!(fetch(addr, &format!("GET /health HTTP/1.1\r\n{host}\r\n\r\n")).starts_with("HTTP/1.1 200 OK"));
        // DNS rebinding is refused for handlers too.
        let got = fetch(addr, "GET /api/ HTTP/1.1\r\nHost: evil.example\r\n\r\n");
        assert!(got.starts_with("HTTP/1.1 403"), "{got}");
        // Chunked and oversized bodies.
        let got = fetch(addr, &format!("POST /api/ HTTP/1.1\r\n{host}\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"));
        assert!(got.starts_with("HTTP/1.1 411"), "{got}");
        let got = fetch(addr, &format!("POST /api/ HTTP/1.1\r\n{host}\r\nContent-Length: {}\r\n\r\n", sixm_http::MAX_INCOMING_BODY + 1));
        assert!(got.starts_with("HTTP/1.1 413"), "{got}");
        // The refusal arrives even when the caller sends the whole body first, as reverse proxies do.
        let large = "z".repeat(sixm_http::MAX_INCOMING_BODY + 300_000);
        for path in ["/api/", "/nobody", "/health"] {
            let got = fetch(addr, &format!("POST {path} HTTP/1.1\r\n{host}\r\nContent-Length: {}\r\n\r\n{large}", large.len()));
            assert!(got.starts_with("HTTP/1.1 4"), "{path}: {got}");
        }
        // A request the main loop drops unanswered.
        let got = fetch(addr, &format!("GET /silent/ HTTP/1.1\r\n{host}\r\n\r\n"));
        assert!(got.starts_with("HTTP/1.1 500"), "{got}");
        // A large body arriving in pieces.
        let big = "z".repeat(200_000);
        let got = fetch(addr, &format!("PUT /api HTTP/1.1\r\n{host}\r\nContent-Length: {}\r\n\r\n{big}", big.len()));
        assert!(got.ends_with(&format!("PUT api / {big} true")), "{}", &got[..200]);
    }

    #[test]
    fn a_slow_handler_does_not_block_health() {
        let (tx, rx) = mpsc::channel::<HttpIncoming>();
        let (addr, shared) = serve(0, Some(tx)).unwrap();
        *shared.lock().unwrap() = sample();
        let host = format!("Host: 127.0.0.1:{}", addr.port());
        let h2 = host.clone();
        let slow = std::thread::spawn(move || fetch(addr, &format!("GET /api/ HTTP/1.1\r\n{h2}\r\n\r\n")));
        let req = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let t = std::time::Instant::now();
        assert!(fetch(addr, &format!("GET /health HTTP/1.1\r\n{host}\r\n\r\n")).starts_with("HTTP/1.1 200 OK"));
        assert!(t.elapsed() < Duration::from_secs(1));
        req.reply.send(HttpReply::text(200, "done")).unwrap();
        assert!(slow.join().unwrap().ends_with("done\n"));
    }

    #[test]
    fn reads_process_memory_where_supported() {
        if cfg!(any(windows, target_os = "linux")) {
            assert!(process_memory().unwrap() > 1 << 20);
        }
    }
}
