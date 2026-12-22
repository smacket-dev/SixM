//! The directory over TCP: a thread per connection (at most [`MAX_CONNECTIONS`] at once), short timeouts, the
//! state in [`crate::store::Directory`] behind a lock, saved to disk when invitations change.

use std::net::{IpAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::io::Read;
use std::time::{Duration, Instant};

use crate::http::{read_message, write_response};
use crate::store::{Directory, Request};
use crate::{unix_now, MAX_BODY};

/// Connections served at once; more are closed straight away.
pub const MAX_CONNECTIONS: usize = 128;
const IO_TIMEOUT: Duration = Duration::from_secs(5);
/// The whole request must arrive within this, so a client trickling bytes can't hold a connection slot.
const REQUEST_DEADLINE: Duration = Duration::from_secs(10);

#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Where invitations and replay timestamps are kept (`None`: in memory only).
    pub state: Option<PathBuf>,
    /// Take the client address from the last `X-Forwarded-For` entry (only behind a proxy you run).
    pub trust_proxy: bool,
}

pub type Shared = Arc<Mutex<Directory>>;

/// Serves `listener` until the process ends. Log lines go to `log`.
pub fn serve(listener: TcpListener, dir: Shared, opts: Options, log: Arc<dyn Fn(String) + Send + Sync>) {
    if let Some(path) = opts.state.clone() {
        let (dir, log) = (dir.clone(), log.clone());
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(5));
            let Ok(mut d) = dir.lock() else { return };
            d.prune(unix_now());
            if d.dirty {
                if let Err(e) = d.save(&path) {
                    log(format!("can't save {}: {e}", path.display()));
                }
            }
        });
    }
    let busy = Arc::new(AtomicUsize::new(0));
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        if busy.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            busy.fetch_sub(1, Ordering::SeqCst);
            continue; // dropped: closed
        }
        let (dir, conn_busy, trust_proxy) = (dir.clone(), busy.clone(), opts.trust_proxy);
        let spawned = std::thread::Builder::new().name("conn".into()).spawn(move || {
            let _ = serve_one(stream, &dir, trust_proxy);
            conn_busy.fetch_sub(1, Ordering::SeqCst);
        });
        if spawned.is_err() {
            busy.fetch_sub(1, Ordering::SeqCst);
            log("can't start a connection thread".into());
        }
    }
}

fn serve_one(mut stream: TcpStream, dir: &Shared, trust_proxy: bool) -> std::io::Result<()> {
    stream.set_read_timeout(Some(IO_TIMEOUT))?;
    stream.set_write_timeout(Some(IO_TIMEOUT))?;
    let peer = stream.peer_addr()?.ip();
    let mut timed = Deadline { stream: &stream, until: Instant::now() + REQUEST_DEADLINE };
    let m = match read_message(&mut timed, MAX_BODY, false) {
        Ok(m) => m,
        Err(e) => {
            let status = if e.to_string().contains("too large") { 413 } else { 400 };
            let body = serde_json::json!({ "api": crate::API_VERSION, "error": e.to_string() }).to_string();
            return write_response(&mut stream, status, &body);
        }
    };
    let peer = if trust_proxy { forwarded(m.header("x-forwarded-for")).unwrap_or(peer) } else { peer };
    let req = Request {
        method: &m.start.0,
        path: &m.start.1,
        key: m.header("x-sixm-key"),
        signature: m.header("x-sixm-signature"),
        body: &m.body,
        peer: canonical(peer),
    };
    let resp = match dir.lock() {
        Ok(mut d) => d.handle(&req, unix_now()),
        Err(_) => return Ok(()),
    };
    write_response(&mut stream, resp.status, &resp.body)
}

/// Reads from a stream until a fixed time, then fails with `TimedOut`: the per-read timeout alone would let a
/// client that sends a byte every few seconds keep its connection (and one of [`MAX_CONNECTIONS`]) for minutes.
struct Deadline<'a> {
    stream: &'a TcpStream,
    until: Instant,
}

impl Read for Deadline<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::Error::new(std::io::ErrorKind::TimedOut, "request took too long"));
        }
        self.stream.set_read_timeout(Some(left.min(IO_TIMEOUT)))?;
        self.stream.read(buf)
    }
}

/// The last address in `X-Forwarded-For`: the one the operator's own proxy added.
fn forwarded(h: Option<&str>) -> Option<IpAddr> {
    h?.rsplit(',').next()?.trim().parse().ok()
}

/// IPv4 seen through an IPv6 socket as plain IPv4, so per-address limits count it once.
fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        v4 => v4,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trickled_request_is_cut_off_at_the_deadline() {
        use std::io::Write;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let writer = std::thread::spawn(move || {
            let mut c = TcpStream::connect(addr).unwrap();
            for _ in 0..40 {
                if c.write_all(b"x").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let (s, _) = listener.accept().unwrap();
        let start = Instant::now();
        let mut d = Deadline { stream: &s, until: start + Duration::from_millis(500) };
        let err = read_message(&mut d, MAX_BODY, false).unwrap_err();
        assert!(start.elapsed() < Duration::from_millis(1500), "{err}");
        writer.join().unwrap();
    }

    #[test]
    fn forwarded_takes_the_proxys_entry() {
        assert_eq!(forwarded(Some("1.1.1.1, 25.1.2.3")), Some("25.1.2.3".parse().unwrap()));
        assert_eq!(forwarded(Some("junk")), None);
        assert_eq!(forwarded(None), None);
        assert_eq!(canonical("::ffff:25.1.2.3".parse().unwrap()), "25.1.2.3".parse::<IpAddr>().unwrap());
    }
}
