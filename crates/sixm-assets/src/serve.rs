//! The asset server: HTTP over TCP on the game's port number (UDP and TCP ports are separate, so the
//! game's UDP socket and this listener share the number, as FiveM's do).
//!
//! It answers these requests, one per connection:
//!
//! - `GET /sixm/assets/v1/manifest`: the current [`AssetManifest`](crate::AssetManifest) text, with its
//!   SHA-256 as the `ETag`. SixM v0.5: with a nonce in `X-SixM-Nonce`, also the server's key and signature.
//! - `GET /sixm/assets/v1/blob/<sha256 hex>`: one file of the current manifest, whole (200) or from a byte
//!   (`Range: bytes=N-` or `N-M`, 206). A blob not in the current manifest is 404, and so is one whose file
//!   changed on disk since it was listed (the server logs that the resource needs a restart).
//!
//! - `GET /sixm/assets/v1/mirrors`: which download mirrors have which resources ([`crate::mirrors`]), signed likewise.
//! - SixM v0.5: `GET /sixm/assets/v1/ui`: the [`UiIndex`](crate::UiIndex) of the running resources' pages.
//! - `GET /info.json`, `/players.json` and `/dynamic.json`: the server's public pages ([`crate::pages`]).
//! - SixM v0.6: `POST /sixm/upload/v1/<token>`: a player's upload for a one-time ticket ([`crate::upload`]).
//!
//! Limits: at most `max_connections` at once and `per_address` from one address (more get 503 with
//! `Retry-After`), a 10 second timeout on every read and write, heads up to 8 KiB, and optional pacing of
//! each connection to `bytes_per_second`. Every connection runs on its own short-lived thread, so the game
//! loop never waits for it.
//!
//! Behind a reverse proxy ([`Access`]) the limits for one address go by the address the proxy names.

use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

use crate::build::Published;
use crate::pages::Answer;
use crate::mirrors::{MirrorList, Rule, MIRRORS_PATH};
use crate::proxies::{Caller, IpRanges};
use crate::http::{parse_range, read_head, Head, KEY_HEADER, SIGNATURE_HEADER};
use crate::{from_hex, hex, BLOB_PREFIX, MANIFEST_PATH};

/// Server limits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ServeConfig {
    pub max_connections: usize,
    pub per_address: usize,
    /// Pacing per connection (0 = as fast as the link allows).
    pub bytes_per_second: u64,
    pub timeout: Duration,
}

impl Default for ServeConfig {
    fn default() -> Self {
        Self { max_connections: 64, per_address: 4, bytes_per_second: 0, timeout: Duration::from_secs(10) }
    }
}

/// Counters for logs and the health endpoint.
#[derive(Debug, Default)]
pub struct ServeStats {
    pub requests: AtomicU64,
    pub bytes_sent: AtomicU64,
    pub busy: AtomicU64,
    pub not_found: AtomicU64,
    /// Blobs refused because their file changed after the manifest was made.
    pub changed: AtomicU64,
    pub bad_requests: AtomicU64,
}

/// Who may reach the port how.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Access {
    /// Proxies whose word counts on who is asking (`sv_proxyIPRanges`).
    pub proxies: IpRanges,
    /// Players' files only through them (`sv_httpFileServerProxyOnly`).
    pub files_through_proxy_only: bool,
}

/// What every connection sees.
struct Shared {
    current: RwLock<Arc<Published>>,
    stats: Arc<ServeStats>,
    uploads: Arc<crate::upload::Uploads>,
    signer: OnceLock<crate::Signer>,
    pages: Arc<crate::pages::Pages>,
    /// The mirrors, and the list of them for the current set.
    mirrors: RwLock<(Vec<Rule>, Arc<str>)>,
    access: RwLock<Arc<Access>>,
    /// Why a trusted proxy's request was refused last.
    proxy_trouble: Mutex<Option<String>>,
    slots: Slots,
    stop: AtomicBool,
    cfg: ServeConfig,
}

/// A running asset server.
pub struct AssetServer {
    shared: Arc<Shared>,
    pub stats: Arc<ServeStats>,
    pub addr: SocketAddr,
    /// SixM v0.6: tickets and bodies of players' uploads.
    pub uploads: Arc<crate::upload::Uploads>,
    /// SixM: `/info.json` and the others.
    pub pages: Arc<crate::pages::Pages>,
}

impl AssetServer {
    /// SixM v0.5: signs manifests from now on for clients that ask. Only the first call counts.
    pub fn sign_with(&self, signer: crate::Signer) {
        let _ = self.shared.signer.set(signer);
    }

    /// Serves `p` from now on. Downloads already running finish with the set they started with.
    pub fn publish(&self, p: Published) {
        *self.shared.current.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(p);
        let rules = self.shared.mirrors.read().unwrap_or_else(|e| e.into_inner()).0.clone();
        self.set_mirrors(rules);
    }

    /// Tells players about these mirrors from now on.
    pub fn set_mirrors(&self, rules: Vec<Rule>) {
        let list = MirrorList::of(&rules, &self.current().manifest).render();
        *self.shared.mirrors.write().unwrap_or_else(|e| e.into_inner()) = (rules, list.into());
    }

    pub fn set_access(&self, access: Access) {
        *self.shared.access.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(access);
    }

    /// Why a trusted proxy's request was refused, once: its settings don't fit.
    pub fn take_proxy_trouble(&self) -> Option<String> {
        self.shared.proxy_trouble.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    /// The set served now.
    pub fn current(&self) -> Arc<Published> {
        self.shared.current.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

impl Drop for AssetServer {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        // Wake the accept loop so it sees the flag.
        let _ = TcpStream::connect_timeout(&self.addr, Duration::from_millis(200));
    }
}

/// Starts serving on `bind` (TCP). Port 0 picks a free port (tests); see [`AssetServer::addr`].
pub fn serve(bind: SocketAddr, cfg: ServeConfig) -> io::Result<AssetServer> {
    serve_inner(bind, cfg, #[cfg(test)] None)
}

fn serve_inner(
    bind: SocketAddr,
    cfg: ServeConfig,
    #[cfg(test)] admitted_signal: Option<std::sync::mpsc::Sender<SocketAddr>>,
) -> io::Result<AssetServer> {
    let listener = TcpListener::bind(bind)?;
    let addr = listener.local_addr()?;
    let shared = Arc::new(Shared {
        current: RwLock::new(Arc::new(Published::new(Default::default(), HashMap::new()))),
        stats: Default::default(),
        uploads: Default::default(),
        signer: OnceLock::new(),
        pages: Default::default(),
        mirrors: RwLock::new((Vec::new(), MirrorList::default().render().into())),
        access: Default::default(),
        proxy_trouble: Mutex::new(None),
        slots: Slots::default(),
        stop: AtomicBool::new(false),
        cfg,
    });
    let sh = shared.clone();
    std::thread::Builder::new().name("sixm-assets".into()).spawn(move || accept_loop(listener, sh, #[cfg(test)] admitted_signal))?;
    Ok(AssetServer { stats: shared.stats.clone(), uploads: shared.uploads.clone(), pages: shared.pages.clone(), shared, addr })
}

#[derive(Default)]
struct Slots {
    total: AtomicUsize,
    by_ip: Mutex<HashMap<IpAddr, usize>>,
}

/// One of all connections.
struct Slot(Arc<Shared>);

impl Slot {
    fn take(sh: &Arc<Shared>) -> Option<Self> {
        let n = sh.slots.total.fetch_add(1, Ordering::Relaxed);
        let slot = Self(sh.clone());
        (n < sh.cfg.max_connections).then_some(slot)
    }
}

impl Drop for Slot {
    fn drop(&mut self) {
        self.0.slots.total.fetch_sub(1, Ordering::Relaxed);
    }
}

/// One of an address's connections.
struct AddressSlot(Arc<Shared>, IpAddr);

impl AddressSlot {
    fn take(sh: &Arc<Shared>, ip: IpAddr) -> Option<Self> {
        let mut m = sh.slots.by_ip.lock().unwrap_or_else(|e| e.into_inner());
        let n = m.get(&ip).copied().unwrap_or(0);
        if n >= sh.cfg.per_address {
            return None;
        }
        m.insert(ip, n + 1);
        Some(Self(sh.clone(), ip))
    }
}

impl Drop for AddressSlot {
    fn drop(&mut self) {
        let mut m = self.0.slots.by_ip.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = m.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.1);
            }
        }
    }
}

const BUSY: &[u8] = b"HTTP/1.1 503 Service Unavailable\r\nRetry-After: 2\r\nContent-Length: 0\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n";

/// Answers that there is no room now, without reading the request; the client retries after the pause.
fn busy(s: &mut TcpStream, stats: &ServeStats) {
    stats.busy.fetch_add(1, Ordering::Relaxed);
    let _ = s.write_all(BUSY);
    // Take what request bytes already arrived, without waiting, so closing doesn't reset the
    // connection before the client reads the answer.
    let _ = s.shutdown(std::net::Shutdown::Write);
    if s.set_nonblocking(true).is_ok() {
        let mut sink = [0u8; 4096];
        for _ in 0..4 {
            if !matches!(s.read(&mut sink), Ok(n) if n > 0) {
                break;
            }
        }
    }
}

fn accept_loop(listener: TcpListener, sh: Arc<Shared>, #[cfg(test)] admitted_signal: Option<std::sync::mpsc::Sender<SocketAddr>>) {
    for conn in listener.incoming() {
        if sh.stop.load(Ordering::Relaxed) {
            return;
        }
        let Ok(mut s) = conn else { continue };
        let Ok(peer) = s.peer_addr() else { continue };
        let ip = peer.ip().to_canonical();
        let access = sh.access.read().unwrap_or_else(|e| e.into_inner()).clone();
        // A trusted proxy brings many callers: who this one is comes with the request.
        let proxy = access.proxies.contains(ip);
        if !proxy && sh.pages.blocked(ip, Instant::now()) {
            continue; // closes it
        }
        let _ = s.set_read_timeout(Some(sh.cfg.timeout));
        let _ = s.set_write_timeout(Some(sh.cfg.timeout));
        let own = if proxy { Some(None) } else { AddressSlot::take(&sh, ip).map(Some) };
        let (Some(own), Some(slot)) = (own, Slot::take(&sh)) else {
            busy(&mut s, &sh.stats);
            continue;
        };
        // If the thread can't start, its closure is dropped and gives the slots back.
        let sh = sh.clone();
        let spawned = std::thread::Builder::new().name("sixm-asset-conn".into()).spawn(move || {
            let _slots = (slot, own);
            let _ = handle(&mut s, ip, &sh, &access);
        });
        #[cfg(test)]
        if spawned.is_ok() {
            if let Some(signal) = &admitted_signal {
                let _ = signal.send(peer);
            }
        }
        drop(spawned);
    }
}

fn reply(s: &mut TcpStream, status: &str, extra: &str, body: &[u8]) -> io::Result<()> {
    // A cache in front must not keep an error for a file that comes a moment later.
    let fresh = if status.starts_with('2') { "" } else { "Cache-Control: no-store\r\n" };
    write!(s, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{fresh}{extra}\r\n", body.len())?;
    s.write_all(body)
}

fn handle(s: &mut TcpStream, peer: IpAddr, sh: &Arc<Shared>, access: &Access) -> io::Result<()> {
    let (stats, cfg, signer) = (&*sh.stats, &sh.cfg, sh.signer.get());
    let Some(raw) = read_head(s)? else { return Ok(()) };
    stats.requests.fetch_add(1, Ordering::Relaxed);
    let Some(head) = Head::parse(&raw).filter(|h| h.first.len() == 3 && h.first[2].starts_with("HTTP/1.")) else {
        stats.bad_requests.fetch_add(1, Ordering::Relaxed);
        return reply(s, "400 Bad Request", "", b"");
    };
    let from = match crate::proxies::caller(peer, &head, &access.proxies) {
        Ok(from) => from,
        Err(why) => {
            stats.bad_requests.fetch_add(1, Ordering::Relaxed);
            *sh.proxy_trouble.lock().unwrap_or_else(|e| e.into_inner()) = Some(format!("{why} (from the proxy {peer})"));
            return reply(s, "400 Bad Request", "", b"");
        }
    };
    let _behind = match from {
        Caller::Behind(ip) if sh.pages.blocked(ip, Instant::now()) => return Ok(()),
        Caller::Behind(ip) => match AddressSlot::take(sh, ip) {
            Some(slot) => Some(slot),
            None => {
                stats.busy.fetch_add(1, Ordering::Relaxed);
                return s.write_all(BUSY);
            }
        },
        _ => None,
    };
    // SixM: `sv_requestParanoia` looks at every request, so this comes first.
    if let Some(answer) = sh.pages.answer(from, if head.first[0] == "GET" { &head.first[1] } else { "" }, &head, Instant::now()) {
        const JSON: &str = "Content-Type: application/json; charset=utf-8\r\nCache-Control: no-cache\r\nX-Content-Type-Options: nosniff\r\n";
        const TEXT: &str = "Content-Type: text/plain; charset=utf-8\r\n";
        return match answer {
            Answer::Body(body) => {
                stats.bytes_sent.fetch_add(body.len() as u64, Ordering::Relaxed);
                reply(s, "200 OK", JSON, body.as_bytes())
            }
            Answer::TooMany => reply(s, "429 Too Many Requests", &format!("Retry-After: 1\r\n{TEXT}"), b"Too many requests.\n"),
            Answer::Nope => reply(s, "403 Forbidden", TEXT, b"Nope."),
            Answer::Close => Ok(()),
        };
    }
    // SixM v0.6: players' uploads for one-time tickets.
    if head.first[0] == "POST" && head.first[1].starts_with(crate::upload::UPLOAD_PREFIX) {
        let status = sh.uploads.receive(from.ip(), &head.first[1], &head, s);
        reply(s, status, "", b"")?;
        if !status.starts_with("200") {
            // A refusal may come before the body was read: take some of what's still coming, briefly, so
            // closing doesn't reset the connection before the client reads the answer.
            let _ = s.shutdown(std::net::Shutdown::Write);
            let _ = s.set_read_timeout(Some(Duration::from_millis(500)));
            let mut sink = [0u8; 16 * 1024];
            let mut left = 1usize << 20;
            while left > 0 {
                match s.read(&mut sink) {
                    Ok(n) if n > 0 => left = left.saturating_sub(n),
                    _ => break,
                }
            }
        }
        return Ok(());
    }
    if head.first[0] != "GET" {
        stats.bad_requests.fetch_add(1, Ordering::Relaxed);
        return reply(s, "405 Method Not Allowed", "Allow: GET, POST\r\n", b"");
    }
    let path = head.first[1].as_str();
    if access.files_through_proxy_only && matches!(from, Caller::Direct(_)) {
        return reply(s, "403 Forbidden", "Content-Type: text/plain; charset=utf-8\r\n", b"This server's files are at its files address.\n");
    }
    let p = sh.current.read().unwrap_or_else(|e| e.into_inner()).clone();
    // For a client that sent a nonce: the signature of the text with this SHA-256.
    let signature = |id: &crate::Digest| match (signer, head.header("x-sixm-nonce").and_then(from_hex)) {
        (Some(sign), Some(nonce)) => {
            let (key, sig) = sign(&nonce, id);
            let sig: String = sig.iter().map(|b| format!("{b:02x}")).collect();
            format!("{KEY_HEADER}: {}\r\n{SIGNATURE_HEADER}: {sig}\r\n", hex(&key))
        }
        _ => String::new(),
    };
    if path == crate::ui::UI_PATH {
        let head = format!("Content-Type: text/plain; charset=utf-8\r\nCache-Control: no-cache\r\n{}", signature(&crate::digest(&p.ui_text)));
        stats.bytes_sent.fetch_add(p.ui_text.len() as u64, Ordering::Relaxed);
        return reply(s, "200 OK", &head, &p.ui_text);
    }
    if path == MIRRORS_PATH {
        let list = sh.mirrors.read().unwrap_or_else(|e| e.into_inner()).1.clone();
        let head = format!("Content-Type: text/plain; charset=utf-8\r\nCache-Control: no-cache\r\n{}", signature(&crate::digest(list.as_bytes())));
        return reply(s, "200 OK", &head, list.as_bytes());
    }
    if path == MANIFEST_PATH {
        let etag = format!("ETag: \"{}\"\r\nContent-Type: text/plain; charset=utf-8\r\nCache-Control: no-cache\r\n{}", hex(&p.id), signature(&p.id));
        stats.bytes_sent.fetch_add(p.text.len() as u64, Ordering::Relaxed);
        return reply(s, "200 OK", &etag, &p.text);
    }
    let Some((d, blob)) = path.strip_prefix(BLOB_PREFIX).and_then(from_hex).and_then(|d| Some((d, p.blobs.get(&d)?))) else {
        stats.not_found.fetch_add(1, Ordering::Relaxed);
        return reply(s, "404 Not Found", "", b"");
    };
    // The file must still be what was listed.
    let mut f = match std::fs::File::open(&blob.path) {
        Ok(f) => f,
        Err(_) => {
            stats.changed.fetch_add(1, Ordering::Relaxed);
            return reply(s, "404 Not Found", "", b"");
        }
    };
    let meta = f.metadata()?;
    if meta.len() != blob.size || meta.modified().ok() != blob.modified {
        stats.changed.fetch_add(1, Ordering::Relaxed);
        return reply(s, "404 Not Found", "", b"");
    }
    let size = blob.size;
    let (status, start, end) = match head.header("range") {
        None => ("200 OK", 0, size),
        Some(r) => match parse_range(r) {
            Some((a, b)) if a < size || (a == 0 && size == 0) => {
                let end = b.map_or(size, |b| (b + 1).min(size));
                if end < a {
                    return reply(s, "416 Range Not Satisfiable", &format!("Content-Range: bytes */{size}\r\n"), b"");
                }
                ("206 Partial Content", a, end)
            }
            _ => return reply(s, "416 Range Not Satisfiable", &format!("Content-Range: bytes */{size}\r\n"), b""),
        },
    };
    let len = end - start;
    let range = if status.starts_with("206") { format!("Content-Range: bytes {start}-{}/{size}\r\n", end.saturating_sub(1)) } else { String::new() };
    write!(s, "HTTP/1.1 {status}\r\nContent-Length: {len}\r\nContent-Type: application/octet-stream\r\nX-Content-Type-Options: nosniff\r\nETag: \"{}\"\r\nCache-Control: public, max-age=31536000, immutable\r\nAccept-Ranges: bytes\r\n{range}Connection: close\r\n\r\n", hex(&d))?;
    f.seek(SeekFrom::Start(start))?;
    let mut f = f.take(len);
    let mut buf = vec![0u8; 64 * 1024];
    let began = Instant::now();
    let mut sent = 0u64;
    loop {
        let chunk = if cfg.bytes_per_second > 0 { buf.len().min(cfg.bytes_per_second.max(1024) as usize) } else { buf.len() };
        let n = f.read(&mut buf[..chunk])?;
        if n == 0 {
            break;
        }
        s.write_all(&buf[..n])?;
        sent += n as u64;
        stats.bytes_sent.fetch_add(n as u64, Ordering::Relaxed);
        if cfg.bytes_per_second > 0 {
            let due = Duration::from_secs_f64(sent as f64 / cfg.bytes_per_second as f64);
            if let Some(wait) = due.checked_sub(began.elapsed()) {
                std::thread::sleep(wait);
            }
        }
    }
    // A file that shrank mid-send leaves the client short; it sees the early close and resumes later.
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Fetch, HttpFetch};

    #[test]
    fn busy_connection_sends_503_and_manifest_retries_after_release() {
        let (signal, admitted) = std::sync::mpsc::channel();
        let limit = Duration::from_secs(5);
        let server = serve_inner(
            "127.0.0.1:0".parse().unwrap(),
            ServeConfig { per_address: 1, ..ServeConfig::default() },
            Some(signal),
        ).unwrap();
        let held = TcpStream::connect_timeout(&server.addr, limit).unwrap();
        assert_eq!(admitted.recv_timeout(limit).unwrap(), held.local_addr().unwrap());

        // Rejection is intentionally sent before the server reads a request. Receive its wire
        // head without writing, to avoid racing Windows' close with extra inbound data.
        let mut excess = TcpStream::connect_timeout(&server.addr, limit).unwrap();
        excess.set_read_timeout(Some(limit)).unwrap();
        let head = Head::parse(&read_head(&mut excess).unwrap().unwrap()).unwrap();
        assert_eq!(head.first.get(1).map(String::as_str), Some("503"));
        assert_eq!(head.header("retry-after"), Some("2"));
        assert_eq!(head.header("content-length"), Some("0"));
        assert_eq!(server.stats.busy.load(Ordering::Relaxed), 1);
        drop(excess);

        // Hold the slot until the real manifest client is actually denied. A bounded observer
        // releases it on that event, not after an assumed amount of scheduler time.
        let stats = server.stats.clone();
        let release = std::thread::spawn(move || {
            let deadline = Instant::now() + limit;
            while stats.busy.load(Ordering::Relaxed) < 2 {
                assert!(Instant::now() < deadline, "manifest client did not hit the occupied slot");
                std::thread::sleep(Duration::from_millis(5));
            }
            drop(held);
        });
        let got = HttpFetch { addr: server.addr, timeout: limit, busy_retries: 3, ..HttpFetch::new(server.addr) }.manifest();
        release.join().unwrap();
        assert_eq!(got.unwrap(), server.current().text);
        assert!(server.stats.busy.load(Ordering::Relaxed) >= 2);
        assert_eq!(server.stats.requests.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn only_a_fresh_signature_of_this_manifest_passes() {
        let server = serve("127.0.0.1:0".parse().unwrap(), ServeConfig::default()).unwrap();
        let fetch = HttpFetch::new(server.addr);
        assert!(matches!(fetch.signed_manifest(), Err(crate::SyncError::Unsigned)));
        server.sign_with(Box::new(|n, d| revived_proto::sign_assets(&[1; 32], n, d)));
        let (text, key) = fetch.signed_manifest().unwrap();
        assert_eq!((&text, key), (&server.current().text, revived_proto::sign_assets(&[1; 32], &[0; 32], &[0; 32]).0));
        assert_eq!(fetch.manifest().unwrap(), text, "clients that don't ask get what they always got");
        // The game asks for the key the server proved, for the list and for its pages.
        let known = HttpFetch::signed_by(server.addr, key);
        assert_eq!((known.manifest().unwrap(), known.ui().unwrap()), (text, fetch.ui().unwrap()));
        assert!(known.ui().unwrap().is_some());
        let posing = HttpFetch::signed_by(server.addr, [9; 32]);
        assert!(matches!(posing.manifest(), Err(crate::SyncError::OtherKey)));
        assert!(matches!(posing.ui(), Err(crate::SyncError::OtherKey)));

        for forged in [
            (|_, d| revived_proto::sign_assets(&[1; 32], &[7; 32], d)) as fn(&[u8; 32], &crate::Digest) -> crate::Signed, // replayed
            |n, _| revived_proto::sign_assets(&[1; 32], n, &[7; 32]),                                                      // another list
            |n, d| (revived_proto::sign_assets(&[2; 32], n, d).0, revived_proto::sign_assets(&[1; 32], n, d).1),           // another key
        ] {
            let bad = serve("127.0.0.1:0".parse().unwrap(), ServeConfig::default()).unwrap();
            bad.sign_with(Box::new(forged));
            assert!(matches!(HttpFetch::new(bad.addr).signed_manifest(), Err(crate::SyncError::BadSignature)));
        }
    }
}
