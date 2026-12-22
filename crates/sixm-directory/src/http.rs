//! Just enough HTTP/1.1 for the directory API: one request per connection, `Content-Length` bodies only, small
//! limits. Plain HTTP: put the directory behind a TLS proxy if its listing should be private in transit (writes are
//! signed either way, see docs/sixm/directory.md).

use std::io::{self, Read, Write};

/// The most header bytes read before giving up.
pub const MAX_HEAD: usize = 8 * 1024;

/// A parsed message: a request (`start` = method and path) or a response (`start` = status line).
#[derive(Debug, Default, PartialEq)]
pub struct Message {
    /// Request: method, path. Response: "HTTP/1.1", status.
    pub start: (String, String),
    /// Header names in lower case.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Message {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }
}

fn bad(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_string())
}

/// Reads one message from `r`: the head up to a blank line (at most [`MAX_HEAD`] bytes), then a body of
/// `Content-Length` bytes (at most `max_body`). Responses without a length are read to the end (capped).
pub fn read_message(r: &mut impl Read, max_body: usize, response: bool) -> io::Result<Message> {
    let mut buf = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let head_end = loop {
        if let Some(p) = find(&buf, b"\r\n\r\n") {
            if p > MAX_HEAD {
                return Err(bad("header too long"));
            }
            break p;
        }
        if buf.len() > MAX_HEAD {
            return Err(bad("header too long"));
        }
        let n = r.read(&mut chunk)?;
        if n == 0 {
            return Err(bad("connection closed in the header"));
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = std::str::from_utf8(&buf[..head_end]).map_err(|_| bad("header isn't UTF-8"))?;
    let mut lines = head.split("\r\n");
    let first = lines.next().unwrap_or_default();
    let mut parts = first.splitn(3, ' ');
    let (a, b) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
    if a.is_empty() || b.is_empty() {
        return Err(bad("bad start line"));
    }
    let mut m = Message { start: (a.to_string(), b.to_string()), ..Default::default() };
    for l in lines {
        let (n, v) = l.split_once(':').ok_or_else(|| bad("bad header line"))?;
        m.headers.push((n.trim().to_ascii_lowercase(), v.trim().to_string()));
        if m.headers.len() > 64 {
            return Err(bad("too many headers"));
        }
    }
    if m.header("transfer-encoding").is_some() {
        return Err(bad("chunked bodies aren't supported"));
    }
    let mut body = buf[head_end + 4..].to_vec();
    match m.header("content-length") {
        Some(v) => {
            let len: usize = v.parse().map_err(|_| bad("bad Content-Length"))?;
            if len > max_body {
                return Err(bad("body too large"));
            }
            if body.len() > len {
                body.truncate(len);
            }
            while body.len() < len {
                let n = r.read(&mut chunk)?;
                if n == 0 {
                    return Err(bad("connection closed in the body"));
                }
                body.extend_from_slice(&chunk[..n.min(len - body.len())]);
            }
        }
        None if response => {
            r.take((max_body + 1 - body.len().min(max_body)) as u64).read_to_end(&mut body)?;
            if body.len() > max_body {
                return Err(bad("body too large"));
            }
        }
        None => body.clear(),
    }
    m.body = body;
    Ok(m)
}

fn find(h: &[u8], n: &[u8]) -> Option<usize> {
    h.windows(n.len()).position(|w| w == n)
}

pub fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        410 => "Gone",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

/// Writes a JSON response and closes (the caller drops the stream).
pub fn write_response(w: &mut impl Write, status: u16, body: &str) -> io::Result<()> {
    write!(
        w,
        "HTTP/1.1 {status} {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nCache-Control: no-store\r\n\
         Access-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n{body}",
        reason(status),
        body.len()
    )?;
    w.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_requests_and_refuses_oversize_or_odd_ones() {
        let raw = b"POST /v1/heartbeat HTTP/1.1\r\nHost: x\r\nX-SixM-Key: ab\r\nContent-Length: 5\r\n\r\nhelloEXTRA";
        let m = read_message(&mut &raw[..], 100, false).unwrap();
        assert_eq!(m.start, ("POST".into(), "/v1/heartbeat".into()));
        assert_eq!(m.header("x-sixm-key"), Some("ab"));
        assert_eq!(m.body, b"hello");
        assert!(read_message(&mut &b"POST / HTTP/1.1\r\nContent-Length: 999\r\n\r\n"[..], 100, false).is_err());
        assert!(read_message(&mut &b"POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n"[..], 100, false).is_err());
        assert!(read_message(&mut &b"GET / HTTP/1.1\r\nContent-Length: 4\r\n\r\nab"[..], 100, false).is_err(), "short body");
        assert!(read_message(&mut &b"garbage\r\n\r\n"[..], 100, false).is_err());
        let long = format!("GET / HTTP/1.1\r\nX: {}\r\n\r\n", "a".repeat(MAX_HEAD + 10));
        assert!(read_message(&mut long.as_bytes(), 100, false).is_err());
        let resp = b"HTTP/1.1 410 Gone\r\nContent-Type: application/json\r\n\r\n{\"a\":1}";
        let m = read_message(&mut &resp[..], 100, true).unwrap();
        assert_eq!(m.start.1, "410");
        assert_eq!(m.body, b"{\"a\":1}");
        assert!(read_message(&mut &resp[..], 3, true).is_err(), "unbounded response capped");
    }
}
