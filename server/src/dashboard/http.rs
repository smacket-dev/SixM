//! SixM v0.6: the small HTTP/1.1 layer the dashboard needs: one request per connection, a size limit,
//! form-encoded bodies, cookies and strict security headers. No third-party web stack.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

/// The largest request head read.
pub const MAX_HEAD: usize = 8 * 1024;
/// The largest request body read.
pub const MAX_BODY: usize = 16 * 1024;
/// The largest body for the settings editor: a whole 64 KiB file, form-encoded.
pub const MAX_SETTINGS_BODY: usize = 256 * 1024;
/// How long one client may take to send its request or read the answer.
pub const IO_TIMEOUT: Duration = Duration::from_secs(3);

/// A parsed request.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    /// The path without the query.
    pub path: String,
    pub query: String,
    /// Header names lower-cased.
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// A cookie's value.
    pub fn cookie(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .filter(|(k, _)| k == "cookie")
            .flat_map(|(_, v)| v.split(';'))
            .find_map(|c| c.trim().split_once('=').filter(|(k, _)| *k == name).map(|(_, v)| v))
    }

    /// A field of the form-encoded body.
    pub fn form(&self, name: &str) -> Option<String> {
        field(&self.body, name)
    }

    /// A field of the query string.
    pub fn arg(&self, name: &str) -> Option<String> {
        field(&self.query, name)
    }

    /// Parses a request head and body. `Err`: a status code and why.
    pub fn parse(head: &str, body: &[u8]) -> Result<Self, (u16, &'static str)> {
        let mut lines = head.split("\r\n");
        let mut first = lines.next().unwrap_or_default().split(' ');
        let (method, target, version) = (first.next().unwrap_or_default(), first.next().unwrap_or_default(), first.next().unwrap_or_default());
        if method.is_empty() || !target.starts_with('/') || !version.starts_with("HTTP/1.") {
            return Err((400, "bad request line"));
        }
        let mut headers = Vec::new();
        for l in lines.take_while(|l| !l.is_empty()) {
            let (k, v) = l.split_once(':').ok_or((400, "bad header"))?;
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
        let (path, query) = target.split_once('?').unwrap_or((target, ""));
        let body = String::from_utf8(body.to_vec()).map_err(|_| (400, "the body is not UTF-8"))?;
        Ok(Self { method: method.to_string(), path: path.to_string(), query: query.to_string(), headers, body })
    }
}

fn hex_val(b: u8) -> Option<u8> {
    (b as char).to_digit(16).map(|d| d as u8)
}

/// Decodes `application/x-www-form-urlencoded` text (`+` is a space). Bad escapes are kept as they are.
pub fn url_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < b.len() => match (hex_val(b[i + 1]), hex_val(b[i + 2])) {
                (Some(h), Some(l)) => {
                    out.push(h << 4 | l);
                    i += 2;
                }
                _ => out.push(b'%'),
            },
            c => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn field(encoded: &str, name: &str) -> Option<String> {
    encoded.split('&').find_map(|kv| {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        (url_decode(k) == name).then(|| url_decode(v))
    })
}

/// An answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub content_type: &'static str,
    pub body: Vec<u8>,
    pub set_cookie: Option<String>,
}

impl Response {
    pub fn new(status: u16, content_type: &'static str, body: impl Into<Vec<u8>>) -> Self {
        Self { status, content_type, body: body.into(), set_cookie: None }
    }

    pub fn json(status: u16, body: impl Into<String>) -> Self {
        Self::new(status, "application/json; charset=utf-8", body.into().into_bytes())
    }

    /// `{"error": "..."}`.
    pub fn error(status: u16, why: &str) -> Self {
        Self::json(status, format!("{{\"error\":{}}}", crate::health::json_str(why)))
    }

    pub fn with_cookie(mut self, cookie: String) -> Self {
        self.set_cookie = Some(cookie);
        self
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }

    pub fn bytes(&self, head_only: bool) -> Vec<u8> {
        let reason = match self.status {
            200 => "OK",
            400 => "Bad Request",
            401 => "Unauthorized",
            403 => "Forbidden",
            404 => "Not Found",
            405 => "Method Not Allowed",
            409 => "Conflict",
            413 => "Payload Too Large",
            415 => "Unsupported Media Type",
            429 => "Too Many Requests",
            503 => "Service Unavailable",
            _ => "Error",
        };
        let mut head = format!(
            "HTTP/1.1 {} {reason}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
             X-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\n\
             Cross-Origin-Opener-Policy: same-origin\r\nCross-Origin-Resource-Policy: same-origin\r\n\
             Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'self'; font-src 'self'; img-src 'self' blob:; \
             connect-src 'self'; form-action 'none'; frame-ancestors 'none'; base-uri 'none'\r\nConnection: close\r\n",
            self.status,
            self.content_type,
            self.body.len()
        );
        if let Some(c) = &self.set_cookie {
            head.push_str(&format!("Set-Cookie: {c}\r\n"));
        }
        head.push_str("\r\n");
        let mut out = head.into_bytes();
        if !head_only {
            out.extend_from_slice(&self.body);
        }
        out
    }
}

/// Reads one request from `stream`. `Ok(None)`: the client went away. `Err`: answer this and close.
pub fn read(stream: &mut TcpStream) -> std::io::Result<Result<Option<Request>, Response>> {
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 2048];
    let end = loop {
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p + 4;
        }
        if buf.len() > MAX_HEAD {
            return Ok(Err(Response::error(413, "request too large")));
        }
        match stream.read(&mut chunk)? {
            0 => return Ok(Ok(None)),
            n => buf.extend_from_slice(&chunk[..n]),
        }
    };
    let head = String::from_utf8_lossy(&buf[..end]).into_owned();
    let length = head
        .split("\r\n")
        .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("content-length")).map(|(_, v)| v.trim().parse::<usize>()))
        .unwrap_or(Ok(0));
    let Ok(length) = length else { return Ok(Err(Response::error(400, "bad Content-Length"))) };
    let limit = if head.starts_with("POST /api/settings/") { MAX_SETTINGS_BODY } else { MAX_BODY };
    if length > limit {
        return Ok(Err(Response::error(413, "request too large")));
    }
    if head.split("\r\n").any(|l| l.to_ascii_lowercase().starts_with("transfer-encoding:")) {
        return Ok(Err(Response::error(400, "send a Content-Length")));
    }
    let mut body = buf[end..].to_vec();
    while body.len() < length {
        match stream.read(&mut chunk)? {
            0 => return Ok(Ok(None)),
            n => body.extend_from_slice(&chunk[..n]),
        }
    }
    body.truncate(length);
    Ok(match Request::parse(&head, &body) {
        Ok(r) => Ok(Some(r)),
        Err((status, why)) => Err(Response::error(status, why)),
    })
}

pub fn write(stream: &mut TcpStream, r: &Response, head_only: bool) -> std::io::Result<()> {
    stream.write_all(&r.bytes(head_only))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_requests_forms_and_cookies() {
        let r = Request::parse(
            "POST /api/ban?x=1 HTTP/1.1\r\nHost: 127.0.0.1:40120\r\nCookie: a=1; sixm_dash=abc\r\nX-CSRF-Token: t\r\n\r\n",
            b"target=3&length=7d&reason=team+killing+%22again%22%2",
        )
        .unwrap();
        assert_eq!((r.method.as_str(), r.path.as_str(), r.query.as_str()), ("POST", "/api/ban", "x=1"));
        assert_eq!(r.header("x-csrf-token"), Some("t"));
        assert_eq!(r.cookie("sixm_dash"), Some("abc"));
        assert_eq!(r.cookie("sixm"), None);
        assert_eq!(r.form("reason").as_deref(), Some("team killing \"again\"%2"));
        assert_eq!(r.form("length").as_deref(), Some("7d"));
        assert_eq!(r.arg("x").as_deref(), Some("1"));
        assert_eq!(url_decode("%e2%9c%93%"), "✓%");
        assert!(Request::parse("GET nothing HTTP/1.1\r\n\r\n", b"").is_err());
        assert!(Request::parse("GET / HTTP/1.1\r\nno colon\r\n\r\n", b"").is_err());
    }

    #[test]
    fn answers_carry_security_headers() {
        let r = Response::error(403, "no \"way\"").with_cookie("sixm_dash=x; HttpOnly".into());
        let s = String::from_utf8(r.bytes(false)).unwrap();
        assert!(s.starts_with("HTTP/1.1 403 Forbidden\r\n"), "{s}");
        for h in ["Content-Security-Policy: default-src 'none'", "X-Frame-Options: DENY", "Cache-Control: no-store", "Set-Cookie: sixm_dash=x; HttpOnly"] {
            assert!(s.contains(h), "{h}: {s}");
        }
        assert!(s.ends_with("{\"error\":\"no \\\"way\\\"\"}"), "{s}");
        assert!(String::from_utf8(r.bytes(true)).unwrap().ends_with("\r\n\r\n"));
    }
}
