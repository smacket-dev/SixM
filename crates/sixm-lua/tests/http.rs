//! SixM v0.4: PerformHttpRequest and SetHttpHandler in server Lua and JavaScript, through the real
//! resource manager. Outgoing requests go to small local test servers (so private addresses are
//! allowed where a test needs to reach one); incoming requests are handed in as the listener would.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use sixm_lua::{HttpIncoming, HttpReply, Limits, LuaRuntime};
use sixm_resources::{Manager, Runtime};

type Spec<'a> = (&'a str, &'a [(&'a str, &'a str)]);

fn folder(resources: &[Spec]) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!("sixm-http-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    for (name, files) in resources {
        let rdir = dir.join(name);
        std::fs::create_dir_all(&rdir).unwrap();
        let list: Vec<String> = files.iter().map(|(f, _)| format!("'{f}'")).collect();
        let manifest = format!("fx_version 'cerulean'\ngame 'gta6'\nserver_scripts {{ {} }}\n", list.join(", "));
        std::fs::write(rdir.join("fxmanifest.lua"), manifest).unwrap();
        for (f, text) in *files {
            std::fs::write(rdir.join(f), text).unwrap();
        }
    }
    dir
}

fn manager(dir: &Path) -> Manager<LuaRuntime> {
    Manager::new(dir, LuaRuntime::new(dir, Limits::default()))
}

fn ensure(m: &mut Manager<LuaRuntime>, name: &str) {
    let o = m.run_line(&format!("ensure {name}")).unwrap().unwrap();
    assert!(o.ok(), "{:?}", o.events);
}

fn log(m: &mut Manager<LuaRuntime>) -> Vec<String> {
    m.runtime_mut().take_log().into_iter().map(|l| format!("{}: {}{}", l.resource, if l.error { "ERROR " } else { "" }, l.text.replace('\t', " "))).collect()
}

/// Ticks the runtime until a log line contains every one of `want` (or 10 s pass). Returns all lines.
fn until(m: &mut Manager<LuaRuntime>, want: &[&str]) -> Vec<String> {
    let start = Instant::now();
    let mut all = Vec::new();
    let mut t = 0;
    while start.elapsed() < Duration::from_secs(10) {
        t += 10;
        m.runtime_mut().tick(t);
        all.extend(log(m));
        if want.iter().all(|w| all.iter().any(|l| l.contains(w))) {
            return all;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    panic!("never logged {want:?}; got {all:#?}");
}

/// A local HTTP server that answers every request with `status` and `body`, echoing the request
/// line in header X-Echo. Returns its port and how many connections it took.
fn server(status: u16, body: &'static str, delay: Duration) -> (u16, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let hits = Arc::new(AtomicUsize::new(0));
    let h = hits.clone();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            h.fetch_add(1, Ordering::SeqCst);
            std::thread::spawn(move || answer(s, status, body, delay));
        }
    });
    (port, hits)
}

fn answer(mut s: TcpStream, status: u16, body: &str, delay: Duration) {
    s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    // The body too: closing a connection with bytes left unread resets it, and the client may lose the answer.
    let whole = |buf: &[u8]| {
        let Some(head) = buf.windows(4).position(|w| w == b"\r\n\r\n") else { return false };
        let text = String::from_utf8_lossy(&buf[..head]).to_ascii_lowercase();
        let body: usize = text.lines().find_map(|l| l.strip_prefix("content-length:")).map_or(0, |n| n.trim().parse().unwrap());
        buf.len() >= head + 4 + body
    };
    while !whole(&buf) {
        match s.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
        }
    }
    std::thread::sleep(delay);
    let line = String::from_utf8_lossy(&buf).lines().next().unwrap_or_default().to_string();
    let _ = write!(s, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nX-Echo: {line}\r\nConnection: close\r\n\r\n{body}", body.len());
}

const LUA_CLIENT: &str = r#"
RegisterCommand('get', function(_, args)
    local opts = args[2] and { timeout = tonumber(args[2]) } or nil
    PerformHttpRequest(args[1], function(status, body, headers, err)
        print('got', status, tostring(body), headers['x-echo'] or '-', tostring(err))
    end, 'GET', nil, { ['X-Test'] = 'yes' }, opts)
end, false)
RegisterCommand('await', function(_, args)
    local status, body = PerformHttpRequestAwait(args[1], 'POST', 'payload')
    print('awaited', status, body)
end, false)
"#;

fn run(m: &mut Manager<LuaRuntime>, line: &str) {
    let mut words = line.split(' ');
    let name = words.next().unwrap();
    let args: Vec<String> = words.map(str::to_string).collect();
    m.runtime_mut().run_command(0, name, &args, line).unwrap();
}

#[test]
fn lua_requests_reach_allowed_hosts_and_report_failures() {
    let dir = folder(&[("web", &[("main.lua", LUA_CLIENT)])]);
    let mut m = manager(&dir);
    ensure(&mut m, "web");
    let (port, hits) = server(200, "hello", Duration::ZERO);
    let url = format!("http://127.0.0.1:{port}/x");

    // Loopback is refused by default, before any connection.
    run(&mut m, &format!("get {url}"));
    let l = until(&mut m, &["got 0"]);
    assert!(l.iter().any(|l| l.contains("got 0 nil - refused: 127.0.0.1 is a loopback address")), "{l:#?}");
    assert_eq!(hits.load(Ordering::SeqCst), 0);

    // The operator allows private addresses: it goes through.
    m.runtime_mut().convar("sixm_httpAllowPrivate", "true");
    run(&mut m, &format!("get {url}"));
    let l = until(&mut m, &["got 200"]);
    assert!(l.iter().any(|l| l.contains("got 200 hello GET /x HTTP/1.1 nil")), "{l:#?}");
    run(&mut m, &format!("await {url}"));
    until(&mut m, &["awaited 200 hello"]);

    // An allowlist without this host refuses it.
    m.runtime_mut().convar("sixm_httpAllowedHosts", "api.example.com, *.discord.com");
    run(&mut m, &format!("get {url}"));
    let l = until(&mut m, &["got 0"]);
    assert!(l.iter().any(|l| l.contains("refused: 127.0.0.1 is not in sixm_httpAllowedHosts")), "{l:#?}");
    m.runtime_mut().convar("sixm_httpAllowedHosts", "127.0.0.1");

    // A 4xx answer: no body, its body as the error.
    let (bad, _) = server(404, "nope", Duration::ZERO);
    run(&mut m, &format!("get http://127.0.0.1:{bad}/"));
    until(&mut m, &["got 404 nil GET / HTTP/1.1 nope"]);

    // A slow host times out without holding up ticks.
    let (slow, _) = server(200, "late", Duration::from_secs(5));
    run(&mut m, &format!("get http://127.0.0.1:{slow}/ 300"));
    let t = Instant::now();
    until(&mut m, &["got 0 nil - timed out"]);
    assert!(t.elapsed() < Duration::from_secs(3));

    // A bad convar value is reported, the rest kept.
    m.runtime_mut().convar("sixm_httpAllowedHosts", "127.0.0.1 a*b");
    assert!(log(&mut m).iter().any(|l| l.contains("ignored a*b")));
    assert_eq!(m.runtime().http_policy().allowed.len(), 1);
}

#[test]
fn scripts_cannot_fake_the_runtime_events() {
    let dir = folder(&[(
        "web",
        &[(
            "main.lua",
            r#"
PerformHttpRequest('http://127.0.0.1:1/', function(...) print('callback', ...) end)
local ok, err = pcall(TriggerEvent, '__sixm_internal:httpResponse', 1, 200, 'fake', {}, nil)
print('trigger', ok, err)
"#,
        )],
    )]);
    let mut m = manager(&dir);
    ensure(&mut m, "web");
    let l = until(&mut m, &["trigger false", "callback 0"]);
    assert!(l.iter().any(|l| l.contains("belong to the runtime")), "{l:#?}");
    assert!(!l.iter().any(|l| l.contains("fake")), "{l:#?}");
}

#[test]
fn javascript_requests_work_too() {
    let dir = folder(&[(
        "webjs",
        &[(
            "main.js",
            r#"
RegisterCommand('get', (src, args) => {
    PerformHttpRequest(args[0], (status, body, headers, err) => {
        console.log('got', status, body, headers['x-echo'], err);
    }, 'POST', { a: 1 }, { 'Content-Type': 'application/json' });
}, false);
RegisterCommand('await', async (src, args) => {
    const [status, body] = await PerformHttpRequestAwait(args[0]);
    console.log('awaited', status, body);
}, false);
"#,
        )],
    )]);
    let mut m = manager(&dir);
    ensure(&mut m, "webjs");
    let (port, hits) = server(201, "made", Duration::ZERO);
    run(&mut m, &format!("get http://127.0.0.1:{port}/js"));
    let l = until(&mut m, &["got 0"]);
    assert!(l.iter().any(|l| l.contains("refused")), "{l:#?}");
    assert_eq!(hits.load(Ordering::SeqCst), 0);
    m.runtime_mut().convar("sixm_httpAllowPrivate", "1");
    run(&mut m, &format!("get http://127.0.0.1:{port}/js"));
    until(&mut m, &["got 201 made POST /js HTTP/1.1 null"]);
    run(&mut m, &format!("await http://127.0.0.1:{port}/"));
    until(&mut m, &["awaited 201 made"]);
}

/// Hands a request to the runtime as the listener does and returns where its answer comes.
fn incoming(m: &mut Manager<LuaRuntime>, resource: &str, method: &str, path: &str, body: &str) -> mpsc::Receiver<HttpReply> {
    let (tx, rx) = mpsc::channel();
    m.runtime_mut().http_incoming(HttpIncoming {
        resource: resource.into(),
        method: method.into(),
        path: path.into(),
        headers: vec![("Content-Type".into(), "text/plain".into())],
        body: body.as_bytes().to_vec(),
        address: "127.0.0.1:50000".into(),
        reply: tx,
    });
    rx
}

fn ask(m: &mut Manager<LuaRuntime>, resource: &str, method: &str, path: &str, body: &str) -> HttpReply {
    let rx = incoming(m, resource, method, path, body);
    reply(m, &rx)
}

fn reply(m: &mut Manager<LuaRuntime>, rx: &mpsc::Receiver<HttpReply>) -> HttpReply {
    for t in 0..200 {
        m.runtime_mut().tick(100_000 + t * 10);
        if let Ok(r) = rx.try_recv() {
            return r;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    panic!("no answer; log {:#?}", log(m));
}

const LUA_HANDLER: &str = r#"
SetHttpHandler(function(req, res)
    if req.path == '/hang' then return end
    if req.method == 'POST' then
        req.setDataHandler(function(body)
            res.writeHead(201, { ['Content-Type'] = 'application/json' })
            res.send(json and json.encode and json.encode({ got = body }) or ('got ' .. body))
        end)
        return
    end
    res.writeHead(200, { ['X-Path'] = req.path })
    res.write('hello ')
    res.send(req.address .. ' ' .. req.headers['Content-Type'])
end)
"#;

const JS_HANDLER: &str = r#"
SetHttpHandler((req, res) => {
    if (req.path === '/hang') return;
    res.setHeader('X-Lang', 'js');
    res.writeHead(202);
    res.end(`${req.method} ${req.path} ${req.body}`);
});
"#;

#[test]
fn handlers_answer_requests_and_go_with_their_resource() {
    let dir = folder(&[("api", &[("main.lua", LUA_HANDLER)]), ("apijs", &[("main.js", JS_HANDLER)]), ("plain", &[("main.lua", "")])]);
    let mut m = manager(&dir);
    for r in ["api", "apijs", "plain"] {
        ensure(&mut m, r);
    }
    assert!(m.runtime().has_http_handler("api") && m.runtime().has_http_handler("apijs") && !m.runtime().has_http_handler("plain"));

    let r = ask(&mut m, "api", "GET", "/status?x=1", "");
    assert_eq!(r.status, 200);
    assert_eq!(String::from_utf8(r.body).unwrap(), "hello 127.0.0.1:50000 text/plain");
    assert_eq!(r.headers, vec![("X-Path".to_string(), "/status?x=1".to_string())]);

    let r = ask(&mut m, "api", "POST", "/", "data");
    assert_eq!(r.status, 201);
    assert!(String::from_utf8(r.body).unwrap().contains("data"));

    let r = ask(&mut m, "apijs", "PUT", "/a/b", "xyz");
    assert_eq!((r.status, String::from_utf8(r.body).unwrap().as_str()), (202, "PUT /a/b xyz"));
    assert_eq!(r.headers, vec![("X-Lang".to_string(), "js".to_string())]);

    // No handler: 404 at once.
    let r = incoming(&mut m, "plain", "GET", "/", "").try_recv().unwrap();
    assert_eq!(r.status, 404);
    let r = incoming(&mut m, "nothing", "GET", "/", "").try_recv().unwrap();
    assert_eq!(r.status, 404);

    // A request the handler never answers waits; stopping the resource answers it 503 and removes
    // the handler, so later requests get 404.
    for res in ["api", "apijs"] {
        let hung = incoming(&mut m, res, "GET", "/hang", "");
        m.runtime_mut().tick(200_000);
        assert!(hung.try_recv().is_err());
        assert_eq!(m.runtime().http_pending(), 1);
        m.run_line(&format!("stop {res}")).unwrap().unwrap();
        assert_eq!(hung.try_recv().unwrap().status, 503);
        assert_eq!(m.runtime().http_pending(), 0);
        assert!(!m.runtime().has_http_handler(res));
        assert_eq!(incoming(&mut m, res, "GET", "/", "").try_recv().unwrap().status, 404);
    }
    // Started again, it serves again.
    ensure(&mut m, "api");
    assert_eq!(ask(&mut m, "api", "GET", "/", "").status, 200);
    assert!(!log(&mut m).iter().any(|l| l.contains("ERROR")));
}

#[test]
fn lua_handler_withdrawal_and_reopening_keeps_one_application_dispatch() {
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    const LIFECYCLE: &str = r#"
local count, held = 0, nil
local function open(label)
    SetHttpHandler(function(req, res)
        count = count + 1
        print('handled ' .. label .. ' ' .. req.path .. ' ' .. count)
        if req.path == '/wait' then
            held = res
        else
            res.writeHead(201)
            res.send(label .. ':' .. count)
        end
    end)
end
RegisterCommand('handler_variant', function(_, args)
    if args[1] == 'close' then
        SetHttpHandler(nil)
    elseif args[1] == 'finish' then
        held.writeHead(202)
        held.send('finished original request')
        held = nil
    else
        open(args[1])
    end
end, false)
open('first')
"#;
    let d = Scratch(folder(&[("lifecycle", &[("main.lua", LIFECYCLE)]), ("decoy", &[("main.js", JS_HANDLER)])]));
    let mut m = manager(&d.0);
    ensure(&mut m, "lifecycle");
    ensure(&mut m, "decoy");
    let _ = log(&mut m);

    let normal = |m: &mut Manager<LuaRuntime>, label: &str, count: u8| {
        let r = ask(m, "lifecycle", "GET", "/check", "");
        assert_eq!(r.status, 201);
        assert_eq!(r.body, format!("{label}:{count}").into_bytes());
        assert_eq!(log(m), [format!("lifecycle: handled {label} /check {count}")]);
    };
    let closed = |m: &mut Manager<LuaRuntime>| {
        let r = incoming(m, "lifecycle", "GET", "/check", "").try_recv().unwrap();
        assert_eq!(r.status, 404);
        assert!(log(m).is_empty());
    };
    normal(&mut m, "first", 1);
    run(&mut m, "handler_variant replacement");
    normal(&mut m, "replacement", 2);

    let holding = incoming(&mut m, "lifecycle", "GET", "/wait", "");
    assert_eq!(log(&mut m), ["lifecycle: handled replacement /wait 3"]);
    assert_eq!(m.runtime().http_pending(), 1);
    run(&mut m, "handler_variant close");
    assert!(holding.try_recv().is_err());
    assert_eq!(m.runtime().http_pending(), 1);
    closed(&mut m);
    run(&mut m, "handler_variant finish");
    let r = holding.try_recv().unwrap();
    assert_eq!((r.status, r.body), (202, b"finished original request".to_vec()));
    assert_eq!(m.runtime().http_pending(), 0);
    assert!(log(&mut m).is_empty());

    for (label, count) in [("reopen", 4), ("open-again", 5)] {
        run(&mut m, &format!("handler_variant {label}"));
        normal(&mut m, label, count);
        run(&mut m, "handler_variant close");
        closed(&mut m);
    }
    let other = ask(&mut m, "decoy", "GET", "/keep", "");
    assert_eq!((other.status, other.body), (202, b"GET /keep ".to_vec()));
    assert!(log(&mut m).is_empty());

    run(&mut m, "handler_variant before-stop");
    let pending = incoming(&mut m, "lifecycle", "GET", "/wait", "");
    assert_eq!(log(&mut m), ["lifecycle: handled before-stop /wait 6"]);
    let stopped = m.run_line("stop lifecycle").unwrap().unwrap();
    assert!(stopped.ok(), "{:?}", stopped.events);
    assert_eq!(pending.try_recv().unwrap().status, 503);
    assert_eq!(m.runtime().http_pending(), 0);
    closed(&mut m);
    assert!(m.runtime().has_http_handler("decoy"));
    ensure(&mut m, "lifecycle");
    normal(&mut m, "first", 1);
}

#[test]
fn a_handler_cannot_answer_another_resources_request_or_answer_twice() {
    let dir = folder(&[
        ("a", &[("main.lua", "SetHttpHandler(function(req, res) _G.last = req end)\nRegisterCommand('ans', function() print('a answers', SixM.HttpRespond(1, 200, nil, 'x')) end, false)")]),
        ("b", &[("main.lua", "RegisterCommand('steal', function() print('b answers', SixM.HttpRespond(1, 200, nil, 'stolen')) end, false)")]),
    ]);
    let mut m = manager(&dir);
    ensure(&mut m, "a");
    ensure(&mut m, "b");
    let rx = incoming(&mut m, "a", "GET", "/", "");
    m.runtime_mut().tick(1);
    run(&mut m, "steal");
    assert!(rx.try_recv().is_err());
    run(&mut m, "ans");
    run(&mut m, "ans");
    assert_eq!(String::from_utf8(rx.try_recv().unwrap().body).unwrap(), "x");
    let l = log(&mut m);
    assert!(l.contains(&"b: b answers false".to_string()) && l.contains(&"a: a answers true".to_string()) && l.contains(&"a: a answers false".to_string()), "{l:#?}");
}

#[test]
fn bad_answers_become_500() {
    let dir = folder(&[("a", &[("main.lua", "SetHttpHandler(function(req, res) res.writeHead(9999) res.send('x') end)")])]);
    let mut m = manager(&dir);
    ensure(&mut m, "a");
    let r = ask(&mut m, "a", "GET", "/", "");
    assert_eq!(r.status, 500);
    assert!(log(&mut m).iter().any(|l| l.contains("9999 is not an HTTP status")));
}
