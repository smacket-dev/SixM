use super::*;
use std::io::Write;
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};

/// A local test server: answers each connection with `answer(request)` on its own thread. Returns its
/// port and a count of connections it accepted.
fn server(answer: impl Fn(&str, &mut TcpStream) + Send + Sync + 'static) -> (u16, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let (h, answer) = (hits.clone(), Arc::new(answer));
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            h.fetch_add(1, Ordering::SeqCst);
            let answer = answer.clone();
            std::thread::spawn(move || {
                let mut s = s;
                s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                loop {
                    let n = s.read(&mut chunk).unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..end]).to_ascii_lowercase();
                        let len = head.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                        if buf.len() >= end + 4 + len {
                            break;
                        }
                    }
                }
                answer(&String::from_utf8_lossy(&buf), &mut s);
            });
        }
    });
    (port, hits)
}

fn ok(body: &str) -> impl Fn(&str, &mut TcpStream) + Send + Sync + 'static {
    let body = body.to_string();
    move |_, s| {
        let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nX-Test: a\r\nConnection: close\r\n\r\n{body}", body.len());
    }
}

fn private() -> Policy {
    Policy { allow_private: true, ..Policy::default() }
}

fn get(url: String) -> Request {
    Request { url, follow: true, ..Request::default() }
}

/// Polls `c` until `n` requests ended or 10 seconds passed.
fn wait(c: &mut Client, n: usize) -> Vec<Done> {
    let until = Instant::now() + Duration::from_secs(10);
    let mut out = Vec::new();
    while out.len() < n && Instant::now() < until {
        out.extend(c.poll());
        std::thread::sleep(Duration::from_millis(10));
    }
    out
}

#[test]
fn judges_addresses() {
    let bad = [
        "127.0.0.1", "127.255.0.9", "10.1.2.3", "172.16.0.1", "172.31.255.255", "192.168.1.20", "169.254.169.254",
        "100.64.0.1", "0.0.0.0", "0.1.2.3", "224.0.0.1", "255.255.255.255", "240.0.0.1", "192.0.2.5", "198.18.0.1",
        "::1", "::", "fc00::1", "fd12:3456::1", "fe80::1", "ff02::1", "::ffff:127.0.0.1", "::ffff:10.0.0.1",
        "::ffff:169.254.169.254", "64:ff9b::a9fe:a9fe", "2002:7f00:1::", "2001:0:4136:e378::1", "2001:db8::1",
    ];
    for ip in bad {
        assert!(non_public(ip.parse().unwrap()).is_some(), "{ip} should be refused");
    }
    let good = ["25.1.2.3", "1.1.1.1", "172.32.0.1", "100.128.0.1", "2606:4700::1111", "::ffff:25.1.2.3", "2002:1901:0203::"];
    for ip in good {
        assert_eq!(non_public(ip.parse().unwrap()), None, "{ip} should be allowed");
    }
    let p = private();
    assert_eq!(p.refuse_ip("127.0.0.1".parse().unwrap()), None);
    assert_eq!(p.refuse_ip("10.0.0.1".parse().unwrap()), None);
    assert!(p.refuse_ip("0.0.0.0".parse().unwrap()).is_some());
    assert!(p.refuse_ip("ff02::1".parse().unwrap()).is_some());
}

#[test]
fn parses_the_allowlist() {
    let (ok, bad) = Policy::parse_allowed("api.example.com, *.discord.com;25.1.2.3 [::1]  *.  a*b http://x/");
    assert_eq!(
        ok,
        vec![
            HostPattern::Exact("api.example.com".into()),
            HostPattern::Suffix(".discord.com".into()),
            HostPattern::Exact("25.1.2.3".into()),
            HostPattern::Exact("::1".into()),
        ]
    );
    assert_eq!(bad, vec!["*.", "a*b", "http://x/"]);
    let p = Policy { allowed: ok, ..Policy::default() };
    for h in ["api.example.com", "discord.com.evil", "x.api.example.com"] {
        assert_eq!(p.host_allowed(h), h == "api.example.com", "{h}");
    }
    assert!(p.host_allowed("cdn.discord.com") && p.host_allowed("a.b.discord.com"));
    assert!(!p.host_allowed("discord.com") && !p.host_allowed("evildiscord.com"));
    assert!(Policy::default().host_allowed("anything.example"));
    assert!(!Policy { allowed: vec![], ..Policy::default() }.host_allowed("anything.example"));
}

#[test]
fn checks_urls() {
    assert_eq!(check_url("https://API.Example.com./x?y").unwrap(), ("api.example.com".into(), 443));
    assert_eq!(check_url("http://[::1]:8080/").unwrap(), ("::1".into(), 8080));
    assert_eq!(check_url("http://25.1.2.3:30120").unwrap(), ("25.1.2.3".into(), 30120));
    for bad in ["ftp://x/", "file:///etc/passwd", "gopher://x", "http://", "http://user:pw@host/", "http://h:0/", "http://h:99999/", "x"] {
        assert!(check_url(bad).is_err(), "{bad}");
    }
    assert!(check_url(&format!("http://h/{}", "a".repeat(MAX_URL))).is_err());
}

#[test]
fn refuses_internal_targets_without_connecting() {
    let (port, hits) = server(ok("secret"));
    let p = Policy::default();
    for url in [
        format!("http://127.0.0.1:{port}/"),
        format!("http://localhost:{port}/"),
        format!("http://[::ffff:127.0.0.1]:{port}/"),
        format!("http://2130706433:{port}/"),
        format!("http://0x7f.1:{port}/"),
        "http://169.254.169.254/latest/meta-data/".to_string(),
        "http://[::1]/".to_string(),
    ] {
        let r = perform(&p, &get(url.clone()));
        assert_eq!(r.status, 0, "{url}");
        let e = r.error.unwrap();
        assert!(e.starts_with("refused:") || e.contains("not a host"), "{url}: {e}");
    }
    assert_eq!(hits.load(Ordering::SeqCst), 0, "no connection reached the server");
    // The operator can allow them.
    let r = perform(&private(), &get(format!("http://127.0.0.1:{port}/")));
    assert_eq!((r.status, r.body.as_slice(), r.error), (200, &b"secret"[..], None));
    assert_eq!(r.headers.get("x-test").map(String::as_str), Some("a"));
}

#[test]
fn redirects_go_through_the_policy() {
    let (inner, inner_hits) = server(ok("internal"));
    let (outer, _) = server(move |_, s| {
        let _ = write!(s, "HTTP/1.1 302 Found\r\nLocation: http://localhost:{inner}/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    });
    // 127.0.0.1 is allowed, localhost is not: following the redirect is refused.
    let p = Policy { allowed: vec![HostPattern::Exact("127.0.0.1".into())], ..private() };
    let r = perform(&p, &get(format!("http://127.0.0.1:{outer}/")));
    assert_eq!(r.status, 0);
    assert!(r.error.as_deref().unwrap().contains("localhost is not in sixm_httpAllowedHosts"), "{r:?}");
    assert_eq!(inner_hits.load(Ordering::SeqCst), 0);
    // Not following it gives the 302 itself.
    let r = perform(&p, &Request { follow: false, ..get(format!("http://127.0.0.1:{outer}/")) });
    assert_eq!((r.status, r.error), (302, None));
    // Allowed, it's followed.
    let r = perform(&Policy { allowed: vec![HostPattern::Any], ..private() }, &get(format!("http://127.0.0.1:{outer}/")));
    assert_eq!((r.status, r.body.as_slice()), (200, &b"internal"[..]));
}

#[test]
fn a_silent_host_times_out() {
    let (port, _) = server(|_, _| std::thread::sleep(Duration::from_secs(8)));
    let t = Instant::now();
    let r = perform(&private(), &Request { timeout: Some(Duration::from_millis(400)), ..get(format!("http://127.0.0.1:{port}/")) });
    assert_eq!(r.status, 0);
    assert_eq!(r.error.as_deref(), Some("timed out"), "{r:?}");
    assert!(t.elapsed() < Duration::from_secs(3), "{:?}", t.elapsed());
    // A host that sends headers then stalls in the body also times out.
    let (port, _) = server(|_, s| {
        let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nabc");
        std::thread::sleep(Duration::from_secs(8));
    });
    let t = Instant::now();
    let r = perform(&private(), &Request { timeout: Some(Duration::from_millis(400)), ..get(format!("http://127.0.0.1:{port}/")) });
    assert_eq!((r.status, r.error.as_deref()), (0, Some("timed out")), "{r:?}");
    assert!(t.elapsed() < Duration::from_secs(3));
}

#[test]
fn refuses_an_oversized_body() {
    let big = "x".repeat(300_000);
    let (port, _) = server(ok(&big));
    let p = Policy { max_response: 100_000, ..private() };
    let r = perform(&p, &get(format!("http://127.0.0.1:{port}/")));
    assert_eq!(r.status, 0);
    assert!(r.error.as_deref().unwrap().contains("over 100000 bytes"), "{r:?}");
    // Without a Content-Length (read until close), it stops reading at the limit.
    let (port, _) = server(|_, s| {
        let _ = write!(s, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
        let chunk = vec![b'y'; 65536];
        for _ in 0..64 {
            if s.write_all(&chunk).is_err() {
                break;
            }
        }
    });
    let r = perform(&p, &get(format!("http://127.0.0.1:{port}/")));
    assert!(r.error.as_deref().unwrap().contains("over 100000 bytes"), "{r:?}");
    // Exactly at the limit is fine.
    let (port, _) = server(ok(&"z".repeat(100_000)));
    assert_eq!(perform(&p, &get(format!("http://127.0.0.1:{port}/"))).body.len(), 100_000);
    // A request body over the limit isn't sent.
    let r = perform(&p, &Request { method: "POST".into(), body: vec![0; MAX_REQUEST_BODY + 1], ..get(format!("http://127.0.0.1:{port}/")) });
    assert!(r.error.unwrap().contains("request body"));
}

#[test]
fn sends_method_headers_and_body_and_keeps_error_statuses() {
    let (port, _) = server(|req, s| {
        let echo = req.replace("\r\n", "|");
        let _ = write!(s, "HTTP/1.1 418 I'm a teapot\r\nContent-Length: {}\r\nSet-Cookie: a\r\nSet-Cookie: b\r\n\r\n{echo}", echo.len());
    });
    let r = perform(
        &private(),
        &Request {
            method: "post".into(),
            body: b"{\"a\":1}".to_vec(),
            headers: vec![("Content-Type".into(), "application/json".into()), ("Host".into(), "evil".into())],
            ..get(format!("http://127.0.0.1:{port}/hook?x=1"))
        },
    );
    assert_eq!(r.status, 418);
    let echo = String::from_utf8(r.body).unwrap();
    assert!(echo.starts_with("POST /hook?x=1 HTTP/1.1|"), "{echo}");
    assert!(echo.contains("Content-Type: application/json|") && echo.ends_with("{\"a\":1}"), "{echo}");
    assert!(!echo.contains("evil"), "the Host header comes from the URL");
    assert_eq!(r.headers.get("set-cookie").map(String::as_str), Some("a, b"));
    // Header injection is refused.
    let r = perform(&private(), &Request { headers: vec![("X".into(), "a\r\nEvil: 1".into())], ..get(format!("http://127.0.0.1:{port}/")) });
    assert!(r.error.unwrap().contains("not valid"));
}

#[test]
fn client_caps_concurrency_and_reports_every_request() {
    let (slow, _) = server(|_, s| {
        std::thread::sleep(Duration::from_millis(300));
        let _ = write!(s, "HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n");
    });
    let mut c = Client::new(Policy { max_concurrent: 2, ..private() });
    let ids: Vec<u64> = (0..5).map(|_| c.submit("res", get(format!("http://127.0.0.1:{slow}/")))).collect();
    assert_eq!(ids, vec![1, 2, 3, 4, 5]);
    assert_eq!(c.in_flight(), (2, 3));
    let done = wait(&mut c, 5);
    assert_eq!(done.len(), 5);
    assert!(done.iter().all(|d| d.owner == "res" && d.response.status == 204), "{done:?}");
    let mut got: Vec<u64> = done.iter().map(|d| d.id).collect();
    got.sort();
    assert_eq!(got, ids);
    assert_eq!(c.in_flight(), (0, 0));
}

#[test]
fn client_refuses_at_once_and_forgets_stopped_owners() {
    let mut c = Client::new(Policy { allowed: vec![HostPattern::Exact("api.example.com".into())], ..Policy::default() });
    let id = c.submit("a", get("http://elsewhere.example/".into()));
    let id2 = c.submit("a", get("ftp://x/".into()));
    let done = c.poll();
    assert_eq!(done.len(), 2);
    assert_eq!((done[0].id, done[0].response.status), (id, 0));
    assert!(done[0].response.error.as_deref().unwrap().contains("not in sixm_httpAllowedHosts"));
    assert_eq!(done[1].id, id2);

    let (slow, _) = server(|_, s| {
        std::thread::sleep(Duration::from_millis(200));
        let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n");
    });
    let mut c = Client::new(Policy { max_concurrent: 1, ..private() });
    c.submit("gone", get(format!("http://127.0.0.1:{slow}/")));
    c.submit("gone", get(format!("http://127.0.0.1:{slow}/")));
    let kept = c.submit("kept", get(format!("http://127.0.0.1:{slow}/")));
    c.forget("gone");
    let done = wait(&mut c, 1);
    std::thread::sleep(Duration::from_millis(300));
    let done: Vec<Done> = done.into_iter().chain(c.poll()).collect();
    assert_eq!(done.iter().map(|d| (d.id, d.owner.as_str())).collect::<Vec<_>>(), vec![(kept, "kept")]);
}
