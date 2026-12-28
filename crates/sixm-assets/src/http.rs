//! The little HTTP/1.1 both sides need: the server reads one request head, the client sends a `GET`
//! (optionally with `Range: bytes=N-`) and reads a response with a `Content-Length`. No chunked
//! encoding, no redirects: every byte delivered is checked against the manifest's SHA-256. Files at another address than
//! the game's ([`Target::at`]) may come over TLS, because proxies and file hosts often speak nothing else.

use std::cell::Cell;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use crate::url::Url;

/// Longest request or response head read.
pub const MAX_HEAD: usize = 8 * 1024;

/// Reads up to the blank line that ends a head. `Ok(None)` on a clean end of stream before any byte.
pub fn read_head(s: &mut impl Read) -> io::Result<Option<Vec<u8>>> {
    read_head_observed(s, &mut false)
}

fn read_head_observed(s: &mut impl Read, saw_response: &mut bool) -> io::Result<Option<Vec<u8>>> {
    let mut head = Vec::with_capacity(512);
    let mut b = [0u8; 1];
    loop {
        match s.read(&mut b) {
            Ok(0) if head.is_empty() => return Ok(None),
            Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "the connection closed mid-head")),
            Ok(_) => {
                *saw_response = true;
                head.push(b[0]);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
        if head.ends_with(b"\r\n\r\n") || head.ends_with(b"\n\n") {
            return Ok(Some(head));
        }
        if head.len() > MAX_HEAD {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "head too long"));
        }
    }
}

/// A parsed head: the first line's words and the headers (names lowercased).
#[derive(Debug, PartialEq, Eq)]
pub struct Head {
    pub first: Vec<String>,
    pub headers: Vec<(String, String)>,
}

impl Head {
    pub fn parse(bytes: &[u8]) -> Option<Self> {
        let text = std::str::from_utf8(bytes).ok()?;
        let mut lines = text.split('\n').map(|l| l.trim_end_matches('\r'));
        let first: Vec<String> = lines.next()?.splitn(3, ' ').map(str::to_string).collect();
        let mut headers = Vec::new();
        for l in lines {
            if l.is_empty() {
                break;
            }
            let (k, v) = l.split_once(':')?;
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
        Some(Self { first, headers })
    }

    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// Every header with this name, in order.
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a str> {
        self.headers.iter().filter(move |(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

/// `bytes=N-` or `bytes=N-M` (one range only).
pub fn parse_range(v: &str) -> Option<(u64, Option<u64>)> {
    let r = v.trim().strip_prefix("bytes=")?;
    if r.contains(',') {
        return None;
    }
    let (a, b) = r.split_once('-')?;
    let start = a.trim().parse().ok()?;
    let end = match b.trim() {
        "" => None,
        e => Some(e.parse().ok()?),
    };
    Some((start, end))
}

/// What a `GET` answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub length: u64,
    /// The first byte the body starts at (from `Content-Range` on a 206, else 0).
    pub start: u64,
    pub etag: Option<String>,
    pub retry_after: Option<u64>,
    /// SixM v0.5: the server's key and signature on a manifest. Not checked here.
    pub signed: Option<crate::Signed>,
}

/// The request header with the client's nonce for a signed manifest, and the answer's key and signature (hex).
pub const NONCE_HEADER: &str = "X-SixM-Nonce";
pub const KEY_HEADER: &str = "X-SixM-Key";
pub const SIGNATURE_HEADER: &str = "X-SixM-Signature";

fn parse_signed(head: &Head) -> Option<crate::Signed> {
    let key = crate::from_hex(head.header("x-sixm-key")?)?;
    let (a, b) = head.header("x-sixm-signature")?.split_at_checked(64)?;
    let mut sig = [0; 64];
    sig[..32].copy_from_slice(&crate::from_hex(a)?);
    sig[32..].copy_from_slice(&crate::from_hex(b)?);
    Some((key, sig))
}

/// Where requests go.
#[derive(Clone, Debug)]
pub struct Target {
    addrs: Vec<SocketAddr>,
    host: String,
    /// The name the certificate has to be for, over TLS.
    tls: Option<String>,
    /// The folder before every path.
    prefix: String,
}

impl Target {
    /// The server's own port.
    pub fn direct(addr: SocketAddr) -> Self {
        let host = match addr {
            SocketAddr::V4(a) => format!("{}:{}", a.ip(), a.port()),
            SocketAddr::V6(a) => format!("[{}]:{}", a.ip(), a.port()),
        };
        Self { addrs: vec![addr], host, tls: None, prefix: String::new() }
    }

    /// Another address the server at `server` named. See [`Url::resolve`] for which it may.
    pub fn at(url: &Url, server: SocketAddr) -> io::Result<Self> {
        Ok(Self { addrs: url.resolve(server)?, host: url.authority(), tls: url.https.then(|| url.host.clone()), prefix: url.path.clone() })
    }

    /// The server's files address if it has one, or else its own port.
    pub fn of(server: SocketAddr, files: Option<&Url>) -> io::Result<Self> {
        files.map_or_else(|| Ok(Self::direct(server)), |url| Self::at(url, server))
    }

    /// Connects, within `timeout` for each address.
    fn connect<'a>(&self, timeout: Duration, end: &'a Cell<Option<Instant>>) -> io::Result<Conn<'a>> {
        let mut last = None;
        for addr in &self.addrs {
            let s = match TcpStream::connect_timeout(addr, timeout) {
                Ok(s) => s,
                Err(e) => {
                    last = Some(e);
                    continue;
                }
            };
            s.set_read_timeout(Some(timeout))?;
            s.set_write_timeout(Some(timeout))?;
            let _ = s.set_nodelay(true);
            let s = Until { inner: s, end };
            return Ok(match &self.tls {
                None => Conn::Plain(s),
                Some(name) => {
                    let name = rustls::pki_types::ServerName::try_from(name.clone()).map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e))?;
                    let c = rustls::ClientConnection::new(tls()?, name).map_err(io::Error::other)?;
                    Conn::Tls(Box::new(rustls::StreamOwned::new(c, s)))
                }
            });
        }
        Err(last.unwrap_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no address")))
    }
}

/// A PEM file with more certificate authorities to trust for files, for a proxy with a certificate of its own making.
pub const TLS_CA_ENV: &str = "SIXM_TLS_CA";

fn tls() -> io::Result<Arc<rustls::ClientConfig>> {
    use rustls::pki_types::{pem::PemObject, CertificateDer};
    static CONFIG: OnceLock<Result<Arc<rustls::ClientConfig>, String>> = OnceLock::new();
    let made = CONFIG.get_or_init(|| {
        let mut roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        if let Some(path) = std::env::var_os(TLS_CA_ENV) {
            let bad = |e: &dyn std::fmt::Display| format!("{TLS_CA_ENV}: {e}");
            for cert in CertificateDer::pem_file_iter(path).map_err(|e| bad(&e))? {
                roots.add(cert.map_err(|e| bad(&e))?).map_err(|e| bad(&e))?;
            }
        }
        // The deprecation is about keys a quantum computer couldn't break. What comes over this connection is public.
        #[allow(deprecated)]
        let config = rustls::ClientConfig::builder_with_provider(rustls::crypto::ring::default_provider().into())
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?;
        Ok(Arc::new(config.with_root_certificates(roots).with_no_client_auth()))
    });
    made.clone().map_err(io::Error::other)
}

/// An open connection.
enum Conn<'a> {
    Plain(Until<'a, TcpStream>),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, Until<'a, TcpStream>>>),
}

impl Read for Conn<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Conn::Plain(s) => s.read(buf),
            Conn::Tls(s) => s.read(buf),
        }
    }
}

impl Write for Conn<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Conn::Plain(s) => s.write(buf),
            Conn::Tls(s) => s.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Conn::Plain(s) => s.flush(),
            Conn::Tls(s) => s.flush(),
        }
    }
}

/// Sends `GET path` to `addr`, starting at byte `from` if it isn't 0, and passes the body to `sink` as it
/// arrives. A body over `max_body` is refused before reading. On anything but 200 or 206, the body is not
/// read and `sink` is not called.
pub fn get(
    addr: SocketAddr,
    path: &str,
    from: u64,
    max_body: u64,
    timeout: Duration,
    sink: &mut dyn FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<Response> {
    let ask = Ask { path, from, max_body, timeout, ..Ask::default() };
    get_observed(&Target::direct(addr), &ask, sink, &mut true)
}

/// Longest wait for a whole response head or for the next piece of a file, and for a whole body up to the manifest's size.
/// The socket's timeout only limits each read, so a server sending a byte now and then could otherwise hold a download for
/// hours.
const HEAD_TIME: Duration = Duration::from_secs(30);
const SMALL_BODY_TIME: Duration = Duration::from_secs(120);

/// A connection that gives up at a time that can move. It is under the TLS, so a handshake that never ends counts too.
struct Until<'a, S> {
    inner: S,
    end: &'a Cell<Option<Instant>>,
}

impl<S> Until<'_, S> {
    fn check(&self) -> io::Result<()> {
        if self.end.get().is_some_and(|t| Instant::now() >= t) {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "the server answers too slowly"));
        }
        Ok(())
    }
}

impl<S: Read> Read for Until<'_, S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.check()?;
        self.inner.read(buf)
    }
}

impl<S: Write> Write for Until<'_, S> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.check()?;
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Looks at an answer's head and says no before its body is read.
type Check<'a> = &'a dyn Fn(&Response) -> io::Result<()>;

/// One `GET`.
#[derive(Clone, Copy)]
pub(crate) struct Ask<'a> {
    pub path: &'a str,
    pub from: u64,
    pub max_body: u64,
    pub timeout: Duration,
    /// Asks for a signature.
    pub nonce: Option<&'a [u8; 32]>,
    /// Files may be large: their whole time is up to the caller, who sees every piece.
    pub file: bool,
    pub check: Check<'a>,
}

impl Default for Ask<'_> {
    fn default() -> Self {
        Self { path: "/", from: 0, max_body: 0, timeout: Duration::from_secs(10), nonce: None, file: false, check: &|_| Ok(()) }
    }
}

/// Marks failures retryable by phase only during the exchange before the first response byte.
pub(crate) fn get_observed(to: &Target, ask: &Ask<'_>, sink: &mut dyn FnMut(&[u8]) -> io::Result<()>, outside_pre_response: &mut bool) -> io::Result<Response> {
    *outside_pre_response = true;
    let began = Instant::now();
    let end = Cell::new(None);
    let mut s = to.connect(ask.timeout, &end)?;
    end.set(Some(Instant::now() + HEAD_TIME));
    let range = if ask.from > 0 { format!("Range: bytes={}-\r\n", ask.from) } else { String::new() };
    let nonce = ask.nonce.map(|n| format!("{NONCE_HEADER}: {}\r\n", crate::hex(n))).unwrap_or_default();
    let request = format!("GET {}{} HTTP/1.1\r\nHost: {}\r\nUser-Agent: SixM\r\n{range}{nonce}Connection: close\r\n\r\n", to.prefix, ask.path, to.host);
    *outside_pre_response = false;
    // A busy server answers 503 and closes without reading: the write may fail, but its answer is there.
    let sent = s.write_all(request.as_bytes()).and_then(|_| s.flush());
    let mut sink = |b: &[u8]| {
        end.set(Some(if ask.file { Instant::now() + HEAD_TIME } else { began + SMALL_BODY_TIME }));
        sink(b)
    };
    read_checked(&mut s, sent, ask.max_body, ask.check, &mut sink, outside_pre_response)
}

/// Sends `body` as `POST path`. Returns the answer's status.
pub(crate) fn post(to: &Target, path: &str, content_type: &str, body: &[u8], timeout: Duration) -> io::Result<u16> {
    let end = Cell::new(None);
    let mut s = to.connect(timeout, &end)?;
    let head = format!(
        "POST {}{path} HTTP/1.1\r\nHost: {}\r\nUser-Agent: SixM\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        to.prefix,
        to.host,
        body.len()
    );
    let sent = s.write_all(head.as_bytes()).and_then(|_| s.write_all(body)).and_then(|_| s.flush());
    end.set(Some(Instant::now() + HEAD_TIME));
    // A refusal can come before the body is read: its answer still counts.
    let head = match read_head(&mut s) {
        Ok(Some(h)) => h,
        Ok(None) => return Err(sent.err().unwrap_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "no answer"))),
        Err(e) => return Err(sent.err().unwrap_or(e)),
    };
    let head = Head::parse(&head).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad response head"))?;
    head.first.get(1).and_then(|s| s.parse().ok()).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad status line"))
}

#[cfg(test)]
fn read_response(
    s: &mut impl Read,
    sent: io::Result<()>,
    max_body: u64,
    sink: &mut dyn FnMut(&[u8]) -> io::Result<()>,
    saw_response: &mut bool,
) -> io::Result<Response> {
    read_checked(s, sent, max_body, &|_| Ok(()), sink, saw_response)
}

fn read_checked(
    s: &mut impl Read,
    sent: io::Result<()>,
    max_body: u64,
    check: Check<'_>,
    sink: &mut dyn FnMut(&[u8]) -> io::Result<()>,
    saw_response: &mut bool,
) -> io::Result<Response> {
    let head = match read_head_observed(s, saw_response) {
        Ok(Some(h)) => h,
        Ok(None) => return Err(sent.err().unwrap_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "no answer"))),
        Err(e) => return Err(sent.err().unwrap_or(e)),
    };
    let head = Head::parse(&head).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad response head"))?;
    let status: u16 = head
        .first
        .get(1)
        .and_then(|s| s.parse().ok())
        .filter(|_| head.first.first().is_some_and(|v| v.starts_with("HTTP/1.")))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad status line"))?;
    let etag = head.header("etag").map(|e| e.trim_matches('"').to_string());
    let retry_after = head.header("retry-after").and_then(|v| v.parse().ok());
    let length: u64 = match head.header("content-length").and_then(|v| v.parse().ok()) {
        Some(n) => n,
        None if status == 200 || status == 206 => return Err(io::Error::new(io::ErrorKind::InvalidData, "no Content-Length")),
        None => 0,
    };
    let mut start = 0;
    if status == 206 {
        // Content-Range: bytes S-E/T
        start = head
            .header("content-range")
            .and_then(|v| v.strip_prefix("bytes "))
            .and_then(|v| v.split_once('-'))
            .and_then(|(a, _)| a.parse().ok())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "a 206 without Content-Range"))?;
    }
    let resp = Response { status, length, start, etag, retry_after, signed: parse_signed(&head) };
    if status != 200 && status != 206 {
        return Ok(resp);
    }
    check(&resp)?;
    if length > max_body {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("the server sent {length} bytes where at most {max_body} were expected")));
    }
    let mut left = length;
    let mut buf = vec![0u8; 64 * 1024];
    while left > 0 {
        let want = buf.len().min(left as usize);
        let n = match s.read(&mut buf[..want]) {
            Ok(0) => return Err(io::Error::new(io::ErrorKind::UnexpectedEof, format!("the connection closed with {left} bytes to go"))),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        sink(&buf[..n])?;
        left -= n as u64;
    }
    Ok(resp)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Synthetic transport outcomes only: no listener or network access.
    struct ReadError(io::ErrorKind);
    impl Read for ReadError {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(self.0.into())
        }
    }

    #[test]
    fn manifest_retry_requires_zero_response_bytes() {
        use crate::{cache::get_with_busy_retry, SyncError, MANIFEST_PATH};
        let good = &b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"[..];
        let busy = &b"HTTP/1.1 503 Busy\r\nRetry-After: 9\r\n\r\n"[..];
        let abort = io::ErrorKind::ConnectionAborted;
        let mut n = 0;
        let mut waits = Vec::new();
        let mut out = Vec::new();
        let response = get_with_busy_retry(MANIFEST_PATH, 0, 2, |outside| {
            *outside = false; // Synthetic socket setup completed.
            n += 1;
            let mut sink = |b: &[u8]| { out.extend_from_slice(b); Ok(()) };
            match n {
                1 => read_response(&mut ReadError(abort), Ok(()), 2, &mut sink, outside),
                2 => read_response(&mut &busy[..], Ok(()), 2, &mut sink, outside),
                _ => read_response(&mut &good[..], Ok(()), 2, &mut sink, outside),
            }
        }, |wait| waits.push(wait)).unwrap();
        assert_eq!((response.status, n, out.as_slice()), (200, 3, &b"ok"[..]));
        assert_eq!(waits, [Duration::from_secs(1), Duration::from_secs(5)]);

        for (prefix, sink_error, transport, path, from, limit, setup_done, expected) in [
            (&b"H"[..], false, abort, MANIFEST_PATH, 0, 2, true, abort),
            (&b"bad\r\n\r\n"[..], false, abort, MANIFEST_PATH, 0, 2, true, io::ErrorKind::InvalidData),
            (&good[..good.len()-1], false, abort, MANIFEST_PATH, 0, 2, true, abort),
            (good, true, abort, MANIFEST_PATH, 0, 2, true, abort),
            (&b""[..], false, abort, "/blob/test", 0, 2, true, abort),
            (&b""[..], false, abort, MANIFEST_PATH, 1, 2, true, abort),
            (&b""[..], false, abort, MANIFEST_PATH, 0, 0, true, abort),
            (&b""[..], false, abort, MANIFEST_PATH, 0, 2, false, abort),
            (&b""[..], false, io::ErrorKind::TimedOut, MANIFEST_PATH, 0, 2, true, io::ErrorKind::TimedOut),
        ] {
            let r = get_with_busy_retry(path, from, limit, |outside| {
                if !setup_done { return Err(transport.into()); }
                *outside = false;
                read_response(&mut prefix.chain(ReadError(transport)), Ok(()), 2, &mut |_| {
                    if sink_error { Err(abort.into()) } else { Ok(()) }
                }, outside)
            }, |_| panic!("unexpected retry"));
            assert!(matches!(r, Err(SyncError::Network(ref e)) if e.kind() == expected), "{r:?}");
        }
    }

    #[test]
    fn a_trickling_server_is_given_up_on() {
        let end = Cell::new(Some(Instant::now() + Duration::from_secs(60)));
        let mut r = Until { inner: &b"HTTP"[..], end: &end };
        let mut b = [0u8; 1];
        assert_eq!(r.read(&mut b).unwrap(), 1);
        end.set(Some(Instant::now()));
        assert_eq!(r.read(&mut b).unwrap_err().kind(), io::ErrorKind::TimedOut);
        end.set(None);
        assert_eq!(r.read(&mut b).unwrap(), 1);
    }

    #[test]
    fn heads_and_ranges() {
        let h = Head::parse(b"GET /x HTTP/1.1\r\nRange: bytes=5-\r\nHost: a\r\n\r\n").unwrap();
        assert_eq!(h.first, vec!["GET", "/x", "HTTP/1.1"]);
        assert_eq!(h.header("range"), Some("bytes=5-"));
        assert_eq!(parse_range("bytes=5-"), Some((5, None)));
        assert_eq!(parse_range("bytes=5-9"), Some((5, Some(9))));
        assert_eq!(parse_range("bytes=1-2,4-5"), None);
        assert_eq!(parse_range("items=1-"), None);
        assert_eq!(read_head(&mut &b""[..]).unwrap(), None);
        assert!(read_head(&mut &vec![b'a'; MAX_HEAD + 10][..]).is_err());
    }
}
