//! Download mirrors that are good, slow, broken, half empty or hostile, and callers behind a proxy.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sixm_assets::mirrors::Rule;
use sixm_assets::serve::Access;
use sixm_assets::{build, hex, serve, AssetServer, Cache, DigestMemo, Fetch, HttpFetch, IpRanges, Limits, ServeConfig, SyncError, SyncOptions, Url, UPLOAD_PREFIX};

struct Tmp(PathBuf);

impl Tmp {
    fn new() -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let p = std::env::temp_dir().join(format!("sixm-mirrors-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        Self(p)
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Requests as a mirror got them.
type Seen = Arc<Mutex<Vec<String>>>;

/// A web server that answers each request with `answer(request head, connection)`.
fn mirror(answer: impl Fn(&str, &mut TcpStream) + Send + Sync + 'static) -> (Url, Seen) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = Url::parse(&format!("http://{}/files", l.local_addr().unwrap())).unwrap();
    let seen = Seen::default();
    let (s2, answer) = (seen.clone(), Arc::new(answer));
    std::thread::spawn(move || {
        for s in l.incoming() {
            let (mut s, seen, answer) = (s.unwrap(), s2.clone(), answer.clone());
            std::thread::spawn(move || {
                let head = sixm_assets::http::read_head(&mut s).unwrap().unwrap_or_default();
                let head = String::from_utf8(head).unwrap();
                seen.lock().unwrap().push(head.clone());
                answer(&head, &mut s);
            });
        }
    });
    (url, seen)
}

fn wanted(head: &str) -> (String, usize) {
    let hash = head.split(' ').nth(1).unwrap().rsplit('/').next().unwrap().to_string();
    let from = head.lines().find_map(|l| l.strip_prefix("Range: bytes=")).map_or(0, |r| r.trim_end_matches('-').parse().unwrap());
    (hash, from)
}

/// The two resources' files by hash.
type Files = HashMap<String, Vec<u8>>;

fn give(files: &Files, head: &str, s: &mut TcpStream) {
    let (hash, from) = wanted(head);
    let Some(body) = files.get(&hash) else {
        let _ = s.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n");
        return;
    };
    let _ = match from {
        0 => write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len()),
        _ => write!(s, "HTTP/1.1 206 Partial Content\r\nContent-Length: {}\r\nContent-Range: bytes {from}-{}/{}\r\n\r\n", body.len() - from, body.len() - 1, body.len()),
    };
    let _ = s.write_all(&body[from..]);
}

const KEY: [u8; 32] = [1; 32];

fn origin(dir: &Path) -> (AssetServer, Files) {
    let mut files = Files::new();
    for (r, n) in [("cars", 5u8), ("maps", 2)] {
        std::fs::create_dir_all(dir.join(r).join("data")).unwrap();
        std::fs::write(dir.join(r).join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nfiles { 'data/*.bin' }\n").unwrap();
        for i in 0..n {
            let body: Vec<u8> = (0..200_000u32).map(|k| (k.wrapping_mul(2654435761) >> 24) as u8 ^ i ^ r.as_bytes()[0]).collect();
            std::fs::write(dir.join(r).join(format!("data/{i}.bin")), &body).unwrap();
            files.insert(hex(&sixm_assets::digest(&body)), body);
        }
    }
    let found = sixm_resources::discover(dir);
    let refs: Vec<&sixm_resources::Resource> = found.resources.iter().collect();
    let (p, problems) = build(dir, &refs, &Limits::default(), &mut DigestMemo::default());
    assert!(problems.is_empty(), "{problems:?}");
    let server = serve("127.0.0.1:0".parse().unwrap(), ServeConfig::default()).unwrap();
    server.sign_with(Box::new(|n, d| revived_proto::sign_assets(&KEY, n, d)));
    server.publish(p);
    (server, files)
}

fn key() -> [u8; 32] {
    revived_proto::sign_assets(&KEY, &[0; 32], &[0; 32]).0
}

fn all(url: &Url) -> Rule {
    Rule { url: url.clone(), has: Arc::new(|_| true) }
}

fn quick() -> Cache {
    static KEEP: Mutex<Vec<Tmp>> = Mutex::new(Vec::new());
    let t = Tmp::new();
    let c = Cache::open(&t.0, 1 << 30).unwrap();
    KEEP.lock().unwrap().push(t);
    c
}

/// Downloads everything and checks that it is what the server has.
fn sync(fetch: &HttpFetch, files: &Files) -> Vec<String> {
    let cache = quick();
    let mut last = Default::default();
    let r = cache.sync(fetch, "k", &SyncOptions::default(), &mut |p| last = p.clone()).unwrap();
    assert!(r.activated);
    assert_eq!((last.done_bytes, last.total_bytes), (1_400_000, 1_400_000));
    let set = cache.active("k").unwrap();
    for f in &set.manifest.files {
        assert_eq!(&std::fs::read(set.blob_path(&f.digest)).unwrap(), &files[&hex(&f.digest)], "{}", f.path);
    }
    fetch.mirrors.take_notes()
}

fn blobs_from_origin(s: &AssetServer) -> u64 {
    // The manifest, its mirrors, and the blobs.
    s.stats.requests.load(Ordering::Relaxed).saturating_sub(2)
}

#[test]
fn a_good_mirror_serves_its_resources_and_learns_only_hashes() {
    let t = Tmp::new();
    let (server, files) = origin(&t.0);
    let f = files.clone();
    let (url, seen) = mirror(move |h, s| give(&f, h, s));
    server.set_mirrors(vec![Rule { url: url.clone(), has: Arc::new(|r| r == "cars") }]);
    let fetch = HttpFetch::signed_by(server.addr, key());
    assert!(sync(&fetch, &files).is_empty());
    assert_eq!((blobs_from_origin(&server), fetch.mirrors.bytes()), (2, 1_000_000), "maps came from the server");
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 5);
    for head in seen.iter() {
        let hash = wanted(head).0;
        let host = format!("{}:{}", url.host, url.port);
        assert_eq!(*head, format!("GET /files/{hash} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: SixM\r\nConnection: close\r\n\r\n"));
        assert!(files.contains_key(&hash));
    }
    // Who doesn't know the server's key can't check its list, so mirrors aren't used.
    let plain = HttpFetch::new(server.addr);
    sync(&plain, &files);
    assert_eq!((plain.mirrors.bytes(), seen.len()), (0, 5));
}

#[test]
fn whatever_a_mirror_does_the_files_come_out_right() {
    type Act = fn(&Files, &str, &mut TcpStream);
    let bad: [(&str, Act, &str); 10] = [
        ("changed bytes", |f, h, s| {
            let f = f.iter().map(|(k, v)| (k.clone(), v.iter().map(|b| b ^ 1).collect())).collect();
            give(&f, h, s)
        }, "isn't used any more"),
        ("another file of that size", |f, h, s| {
            let other = f.keys().find(|k| **k != wanted(h).0).unwrap();
            give(f, &h.replace(&wanted(h).0, other), s)
        }, "isn't used any more"),
        ("a page instead", |_, _, s| s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nhello").unwrap(), "where 200000 were expected"),
        ("far too much", |_, _, s| s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 99999999999\r\n\r\n").unwrap(), "where"),
        ("no length", |_, _, s| s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n").unwrap(), "Content-Length"),
        ("an error", |_, _, s| s.write_all(b"HTTP/1.1 500 Oops\r\nContent-Length: 0\r\n\r\n").unwrap(), "HTTP 500"),
        ("elsewhere", |_, _, s| s.write_all(b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/\r\nContent-Length: 0\r\n\r\n").unwrap(), "HTTP 302"),
        ("nothing", |_, _, _| {}, "no answer"),
        ("noise", |_, _, s| s.write_all(&[0xFF; 9000]).unwrap(), "isn't used for"),
        ("half, then it hangs up", |f, h, s| {
            let (hash, from) = wanted(h);
            assert_eq!(from, 0, "it isn't asked for the rest");
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: 200000\r\n\r\n");
            let _ = s.write_all(&f[&hash][..100_000]);
        }, "to go"),
    ];
    let t = Tmp::new();
    let (server, files) = origin(&t.0);
    for (what, act, note) in bad {
        let f = files.clone();
        let (url, seen) = mirror(move |h, s| act(&f, h, s));
        server.set_mirrors(vec![all(&url)]);
        let fetch = HttpFetch::signed_by(server.addr, key());
        let notes = sync(&fetch, &files);
        assert_eq!(notes.len(), 1, "{what}: {notes:?}");
        assert!(notes[0].contains(note), "{what}: {notes:?}");
        assert_eq!(seen.lock().unwrap().len(), 1, "{what}: it isn't asked again");
    }
}

#[test]
fn a_missing_a_dead_and_a_half_filled_mirror_are_passed_over() {
    let t = Tmp::new();
    let (server, files) = origin(&t.0);
    let some: Files = files.iter().take(3).map(|(k, v)| (k.clone(), v.clone())).collect();
    let (half, seen) = mirror(move |h, s| give(&some, h, s));
    let gone = Url::parse("http://127.0.0.1:9").unwrap(); // nobody listens there
    let nowhere = Url::parse("https://nowhere.invalid/x").unwrap();
    server.set_mirrors(vec![all(&nowhere), all(&gone), all(&half)]);
    let fetch = HttpFetch::signed_by(server.addr, key());
    let notes = sync(&fetch, &files);
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert_eq!((seen.lock().unwrap().len(), fetch.mirrors.bytes(), blobs_from_origin(&server)), (7, 600_000, 4));
}

#[test]
fn a_trickling_mirror_is_left_and_its_part_is_kept() {
    let t = Tmp::new();
    let (server, files) = origin(&t.0);
    let f = files.clone();
    // 5 KB a second.
    let (slow, _) = mirror(move |h, s| {
        let (hash, from) = wanted(h);
        let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Length: 200000\r\n\r\n");
        for piece in f[&hash][from..].chunks(500) {
            if s.write_all(piece).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    // This one doesn't know ranges and sends files from their start.
    let f = files.clone();
    let (whole, seen) = mirror(move |h, s| give(&f, &h.replace("Range", "X-Range"), s));
    server.set_mirrors(vec![all(&slow), all(&whole)]);
    let fetch = HttpFetch::signed_by(server.addr, key());
    let began = Instant::now();
    let notes = sync(&fetch, &files);
    assert!(began.elapsed() < Duration::from_secs(20), "{:?}", began.elapsed());
    assert!(notes.len() == 1 && notes[0].contains("too slow"), "{notes:?}");
    assert!(seen.lock().unwrap()[0].contains("Range: bytes="), "the slow one's part is built on");
    assert_eq!((fetch.mirrors.bytes(), blobs_from_origin(&server)), (1_400_000, 0));
}

#[test]
fn a_forged_list_of_mirrors_is_not_used() {
    let t = Tmp::new();
    let (server, files) = origin(&t.0);
    // Someone between the player and the server adds a mirror of their own.
    let (url, seen) = mirror(|_, _| {});
    let real = server.addr;
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let between = l.local_addr().unwrap();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            let head = sixm_assets::http::read_head(&mut s).unwrap().unwrap();
            let mut on = TcpStream::connect(real).unwrap();
            on.write_all(&head).unwrap();
            let mut answer = Vec::new();
            on.read_to_end(&mut answer).unwrap();
            if head.starts_with(b"GET /sixm/assets/v1/mirrors") {
                let text = String::from_utf8(answer).unwrap();
                let list = format!("sixm-mirrors 1\nmirror {url}\nall\n");
                let (h, _) = text.split_once("\r\n\r\n").unwrap();
                answer = format!("{}\r\n\r\n{list}", h.replace("Content-Length: 15", &format!("Content-Length: {}", list.len()))).into_bytes();
            }
            s.write_all(&answer).unwrap();
        }
    });
    let fetch = HttpFetch::signed_by(between, key());
    let notes = sync(&fetch, &files);
    assert!(notes.len() == 1 && notes[0].contains("signature"), "{notes:?}");
    assert!(seen.lock().unwrap().is_empty());
}

#[test]
fn a_players_own_full_disk_is_no_fault_of_the_mirror() {
    let t = Tmp::new();
    let (server, files) = origin(&t.0);
    let f = files.clone();
    let (url, _) = mirror(move |h, s| give(&f, h, s));
    server.set_mirrors(vec![all(&url)]);
    let fetch = HttpFetch::signed_by(server.addr, key());
    let manifest = fetch.manifest().unwrap();
    let m = sixm_assets::AssetManifest::parse(&manifest, &Limits::default()).unwrap();
    let (d, size) = m.blobs()[0];
    let r = fetch.blob(&d, size, 0, &mut |_| Err(std::io::Error::other("the disk is full")));
    assert!(matches!(&r, Err(SyncError::Network(e)) if e.to_string().contains("disk")), "{r:?}");
    assert!(fetch.mirrors.take_notes().is_empty());
}

fn ask(addr: SocketAddr, path: &str, headers: &str) -> String {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\n{headers}\r\n").unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out
}

#[test]
fn the_address_a_trusted_proxy_names_is_the_callers() {
    let t = Tmp::new();
    let (server, _) = origin(&t.0);
    let manifest = sixm_assets::MANIFEST_PATH;
    let ticket = |from: &str| {
        let t = sixm_assets::Ticket { kind: "x".into(), player: 1, from: Some(from.parse().unwrap()), max_bytes: 9, content_types: vec!["a/b".into()], expires: Instant::now() + Duration::from_secs(60) };
        server.uploads.issue(t).unwrap()
    };
    let upload = |token: &str, headers: &str| {
        let mut s = TcpStream::connect(server.addr).unwrap();
        write!(s, "POST {UPLOAD_PREFIX}{token} HTTP/1.1\r\nHost: x\r\nContent-Type: a/b\r\nContent-Length: 1\r\n{headers}\r\nx").unwrap();
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    };
    // Nobody is trusted: headers mean nothing, and forging a player's address doesn't open their ticket.
    let token = ticket("25.1.2.3");
    assert!(upload(&token, "X-Real-IP: 25.1.2.3\r\n").starts_with("HTTP/1.1 404"));
    // Someone else holds the four slots of this address; a trusted proxy has more callers than that.
    let trust = |only| server.set_access(Access { proxies: IpRanges::local(), files_through_proxy_only: only });
    trust(false);
    assert!(upload(&token, "X-Real-IP: 25.1.2.4\r\n").starts_with("HTTP/1.1 404"));
    assert!(upload(&token, "X-Real-IP: 25.1.2.3\r\n").starts_with("HTTP/1.1 200"));
    assert!(ask(server.addr, manifest, "X-Real-IP: 25.1.2.3\r\nX-Forwarded-For: 25.9.9.9\r\n").starts_with("HTTP/1.1 400"));
    assert!(server.take_proxy_trouble().unwrap().contains("different addresses"));
    let slow: Vec<TcpStream> = (0..8).map(|_| TcpStream::connect(server.addr).unwrap()).collect();
    std::thread::sleep(Duration::from_millis(100));
    assert!(ask(server.addr, manifest, "X-Real-IP: 25.1.2.3\r\n").starts_with("HTTP/1.1 200"));
    drop(slow);
    // Files through the proxy only: a player who comes to the port itself is told no.
    server.set_access(Access { proxies: IpRanges::parse("10.0.0.0/8").unwrap(), files_through_proxy_only: true });
    let paths = [manifest.to_string(), sixm_assets::mirrors::MIRRORS_PATH.into(), sixm_assets::ui::UI_PATH.into(), format!("{}{}", sixm_assets::BLOB_PREFIX, "0".repeat(64))];
    for path in &paths {
        assert!(ask(server.addr, path, "X-Real-IP: 10.0.0.1\r\n").starts_with("HTTP/1.1 403"), "{path}");
    }
    trust(true);
    assert!(ask(server.addr, manifest, "X-Forwarded-For: 25.1.2.3\r\n").starts_with("HTTP/1.1 200"));
    let blob = ask(server.addr, &paths[3], "");
    assert!(blob.starts_with("HTTP/1.1 404") && blob.contains("no-store"), "a cache doesn't keep this: {blob}");
}

#[test]
fn one_caller_behind_a_proxy_has_as_many_connections_as_anyone() {
    let t = Tmp::new();
    std::fs::create_dir_all(t.0.join("big")).unwrap();
    let server = serve("127.0.0.1:0".parse().unwrap(), ServeConfig { per_address: 2, ..ServeConfig::default() }).unwrap();
    server.set_access(Access { proxies: IpRanges::local(), files_through_proxy_only: false });
    // Uploads whose body doesn't come hold their connections.
    let hold = |ip: &str| {
        let t = sixm_assets::Ticket { kind: "x".into(), player: 1, from: None, max_bytes: 9, content_types: vec!["a/b".into()], expires: Instant::now() + Duration::from_secs(60) };
        let token = server.uploads.issue(t).unwrap();
        let mut s = TcpStream::connect(server.addr).unwrap();
        write!(s, "POST {UPLOAD_PREFIX}{token} HTTP/1.1\r\nHost: x\r\nX-Real-IP: {ip}\r\nContent-Type: a/b\r\nContent-Length: 5\r\n\r\n").unwrap();
        s
    };
    let held = [hold("25.1.2.3"), hold("25.1.2.3")];
    std::thread::sleep(Duration::from_millis(200));
    let status = |ip: &str| ask(server.addr, sixm_assets::MANIFEST_PATH, &format!("X-Real-IP: {ip}\r\n"))[9..12].to_string();
    assert_eq!((status("25.1.2.3").as_str(), status("25.1.2.4").as_str()), ("503", "200"));
    drop(held);
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(status("25.1.2.3"), "200");
}
