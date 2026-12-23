//! In-world pages in the real browser: the example screen's page is opened in WebView2, captured, talked to,
//! clicked, hidden and closed. Needs Windows with the WebView2 Runtime and a signed-in desktop (GitHub's Windows
//! runners have both), so it only runs when asked for:
//!
//! `cargo test -p revived --lib browser_test -- --ignored --nocapture`
//!
//! It needs the internet (example.com), and a name that leads to this computer: `127.0.0.1 inside.sixm.test` in the
//! hosts file.
//!
//! `SIXM_BROWSER_TEST_OUT=<folder>` keeps what the page and a screen in perspective looked like, as BMP files.

use std::io::{Read, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use sixm_lua_client::sixm_nui::raster::{Painter, Target, Vertex};
use sixm_lua_client::sixm_nui::surface::{Frame, Level, IDLE_MS};
use sixm_lua_client::sixm_nui::{Button, Mouse, Nui, Snapshot};

const RES: &str = "screen-example";
const SIZE: (u32, u32) = (1280, 720);

struct Bench {
    nui: Nui,
    link: super::Link,
    calls: Vec<(String, String)>,
}

impl Bench {
    /// Runs the game side's loop until `done` or a minute passed (a browser's first start on a cold machine
    /// takes a while).
    fn until(&mut self, what: &str, mut done: impl FnMut(&mut Self) -> bool) {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(60) {
            for ev in self.link.events() {
                println!("event: {ev:?}");
                self.nui.on_event(ev);
            }
            for c in self.nui.take_calls() {
                self.nui.reply(RES, c.request, br#"{"text":"Pressed once"}"#.to_vec());
                self.calls.push((c.name, String::from_utf8_lossy(&c.body).into_owned()));
            }
            self.link.send(self.nui.take_commands());
            for l in self.nui.take_log() {
                println!("log: {l}");
            }
            if done(self) {
                println!("{what}: {} ms", start.elapsed().as_millis());
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!("{what}: not within a minute");
    }
}

fn at(l: &Level, x: u32, y: u32) -> u32 {
    l.px[(y * l.width + x) as usize]
}

fn save(name: &str, width: usize, height: usize, px: &[u32]) {
    let Some(dir) = std::env::var_os("SIXM_BROWSER_TEST_OUT") else { return };
    let mut b = b"BM".to_vec();
    for v in [54 + px.len() as u32 * 4, 0, 54, 40, width as u32, (height as i32).wrapping_neg() as u32, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
        b.extend(v.to_le_bytes());
    }
    px.iter().for_each(|p| b.extend(p.to_le_bytes()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(Path::new(&dir).join(name), b).unwrap();
}

/// The page on a screen seen at an angle, in a 1920x1080 picture.
fn in_perspective(f: &Frame) -> Vec<u32> {
    let (w, h) = (1920usize, 1080usize);
    let mut px = vec![0x0030_3840u32; w * h];
    let v = |x: f32, y: f32, w: f32, uv: [f32; 2]| Vertex { clip: [x, y, 0.0, w], uv };
    let (bl, br, tr, tl) = (v(-1.6, -1.6, 2.2, [0.0, 1.0]), v(2.6, -1.6, 4.4, [1.0, 1.0]), v(2.6, 1.9, 4.4, [1.0, 0.0]), v(-1.6, 1.9, 2.2, [0.0, 0.0]));
    let mut p = Painter::default();
    let start = Instant::now();
    let mut n = 0;
    for t in [[bl, br, tr], [bl, tr, tl]] {
        n += p.triangle(&mut Target { px: &mut px, width: w, height: h, view: [0.0, 0.0, w as f32, h as f32] }, t, f, [255; 3], false);
    }
    println!("drawn on a screen: {n} pixels in {} us", start.elapsed().as_micros());
    px
}

#[test]
#[ignore = "needs Windows with the WebView2 Runtime and a signed-in desktop"]
fn an_in_world_page_in_the_real_browser() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../resources").join(RES).join("html");
    let probe = std::env::temp_dir().join(format!("sixm-browser-test-{}.html", std::process::id()));
    // A page that moves all the time and says when it is hidden and shown.
    std::fs::write(&probe, r#"<body style="margin:0;background:#00ff00"><script>
        const say = (name, body) => fetch(`https://${GetParentResourceName()}/${name}`, { method: 'POST', body });
        document.addEventListener('visibilitychange', () => say('visible', document.visibilityState));
        addEventListener('wheel', (e) => say('wheel', `${Math.sign(e.deltaY)}`));
        let n = 0; const go = () => { document.body.style.background = `rgb(${n++ % 256}, 255, 0)`; requestAnimationFrame(go); }; go();
    </script>"#).unwrap();
    let mut snap = Snapshot::default();
    let files = snap.files.entry(RES.into()).or_default();
    for f in ["screen.html", "screen.css", "screen.js"] {
        files.insert(format!("html/{f}"), dir.join(f));
    }
    files.insert("probe.html".into(), probe.clone());
    let mut extra = vec![probe.clone()];
    for (name, html) in [
        ("hop.html", "<script>location.href = 'html/screen.html'</script>"),
        ("leave.html", "<body style='margin:0;background:#0000ff'><script>location.href = 'https://example.com/'</script>"),
    ] {
        let path = probe.with_extension(name);
        std::fs::write(&path, html).unwrap();
        files.insert(name.into(), path.clone());
        extra.push(path);
    }

    let mut nui = Nui::new();
    nui.set_loading(false);
    nui.set_snapshot(snap);
    nui.resource_started(RES);
    for name in ["pressed", "visible", "wheel"] {
        nui.register_callback(RES, name);
    }
    // Opened at once, before the browser is up, and one closed before it could open.
    let dui = nui.dui_create(RES, "nui://screen-example/html/screen.html", SIZE.0, SIZE.1).unwrap();
    let gone = nui.dui_create(RES, "about:blank", 64, 64).unwrap();
    nui.dui_destroy(RES, gone);
    // A local service. No page may send it a request, whatever name it goes by.
    let service = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = service.local_addr().unwrap().port();
    let named = std::net::ToSocketAddrs::to_socket_addrs(&("inside.sixm.test", port)).map(|a| a.collect::<Vec<_>>());
    assert!(named.is_ok_and(|a| a.iter().any(|a| a.ip().is_loopback())), "add `127.0.0.1 inside.sixm.test` to the hosts file");
    let reached = Arc::new(Mutex::new(Vec::new()));
    let heard = reached.clone();
    std::thread::spawn(move || {
        for mut s in service.incoming().flatten() {
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let mut b = [0u8; 256];
            let n = s.read(&mut b).unwrap_or(0);
            if n > 0 {
                heard.lock().unwrap().push(String::from_utf8_lossy(&b[..n]).lines().next().unwrap_or("").to_string());
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi");
            }
        }
    });
    // On a page from the web: green once everything it must not do has failed, red if something worked, blue if the
    // page isn't plain http (the browser would then block some of this by itself).
    *super::win::PROBE.lock().unwrap() = r#"if (location.hostname === 'example.com') addEventListener('load', async () => {
        const paint = (c) => { document.documentElement.innerHTML = `<body style="margin:0;width:100vw;height:100vh;background:${c}">`; };
        if (location.protocol !== 'http:') return paint('#0000ff');
        const get = (url, mode) => fetch(url, { mode, method: 'POST', body: 'stolen' }).then(() => true, () => false);
        const socket = () => new Promise((done) => { const w = new WebSocket('ws://inside.sixm.test:PORT/socket'); w.onopen = () => done(true); w.onerror = () => done(false); });
        const worked = [await get('http://inside.sixm.test:PORT/fetch', 'no-cors'), await get('https://screen-example/pressed', 'cors'), await socket()];
        paint(worked.includes(true) ? '#ff0000' : '#00ff00');
    });"#.replace("PORT", &port.to_string());
    let said = Arc::new(Mutex::new(String::new()));
    let hear = said.clone();
    let link = super::start(move |l| {
        println!("browser: {l}");
        hear.lock().unwrap().push_str(&l);
    })
    .expect("the browser starts");
    let mut b = Bench { nui, link, calls: Vec::new() };
    b.until("page loaded", |b| b.nui.dui_available(RES, dui));
    let txd = b.nui.create_txd(RES, "t").unwrap();
    let handle = b.nui.dui_handle(RES, dui).unwrap();
    b.nui.create_dui_texture(RES, txd, "page", &handle).unwrap();
    let id = b.nui.texture_surface("t", "page").unwrap();

    // The page's own colours, in the right places: border, header, background.
    b.until("first picture", |_| super::look_at(id).is_some_and(|f| at(f.full(), 640, 300) == 0xFF15_1927 && at(f.full(), 640, 20) == 0xFF20_2537 && at(f.full(), 3, 300) == 0xFFFF_763F));
    assert_eq!(super::surfaces(|s, _| s.len()), 1, "the page closed early never opened, or closed again");

    // A message changes it; a click runs its handler, which calls back and shows the answer.
    let before = super::look_at(id).unwrap();
    b.nui.dui_post(RES, dui, r#"{"type":"say","text":"Open until late"}"#.into());
    b.until("message shown", |_| super::look_at(id).is_some_and(|f| f.full().px[..1280 * 400] != before.full().px[..1280 * 400]));
    for m in [Mouse::Move { x: 640, y: 560 }, Mouse::Down(Button::Left), Mouse::Up(Button::Left)] {
        assert!(b.nui.dui_mouse(RES, dui, m));
    }
    b.until("click reached the script", |b| b.calls.iter().any(|c| c.0 == "pressed" && c.1 == r#"{"count":1}"#));
    std::thread::sleep(Duration::from_millis(300));
    b.until("answer shown", |_| super::look_at(id).is_some());
    std::thread::sleep(Duration::from_millis(300));
    let f = super::look_at(id).unwrap();
    save("page.bmp", 1280, 720, &f.full().px);
    save("screen.bmp", 1920, 1080, &in_perspective(&f));

    // Another address: a page that never stands still.
    b.nui.dui_set_url(RES, dui, "https://cfx-nui-screen-example/probe.html").unwrap();
    let id2 = b.nui.texture_surface("t", "page").unwrap();
    b.until("second page's picture", |_| super::look_at(id2).is_some_and(|f| at(f.full(), 10, 10) & 0xFF00_FFFF == 0xFF00_FF00));
    assert!(super::look_at(id).is_none(), "the first page's picture was freed");
    let (start, mut frames, mut last) = (Instant::now(), 0, None);
    while start.elapsed() < Duration::from_secs(3) {
        let f = super::look_at(id2).map(|f| std::sync::Arc::as_ptr(&f) as usize);
        frames += u32::from(f != last);
        last = f;
        std::thread::sleep(Duration::from_millis(4));
    }
    println!("pictures: {} a second", frames / 3);
    assert!((15..=105).contains(&frames), "{frames} in 3 s");
    b.nui.dui_mouse(RES, dui, Mouse::Wheel { dx: 0, dy: -120 });
    b.until("wheel", |b| b.calls.iter().any(|c| c == &("wheel".to_string(), "1".to_string())));

    // A page that goes on to another of its files while it loads, and one that tries to leave its site, both live.
    for (page, colour) in [("hop.html", 0xFF20_2537u32), ("leave.html", 0xFF00_00FF)] {
        b.nui.dui_set_url(RES, dui, &format!("nui://{RES}/{page}")).unwrap();
        let id = b.nui.texture_surface("t", "page").unwrap();
        b.until(page, |_| super::look_at(id).is_some_and(|f| at(f.full(), 640, 20) == colour));
        assert!(b.nui.dui_available(RES, dui), "{page}");
    }
    b.nui.dui_set_url(RES, dui, "nui://screen-example/probe.html").unwrap();
    let id2 = b.nui.texture_surface("t", "page").unwrap();
    b.until("moving page again", |_| super::look_at(id2).is_some());

    // Nobody looks: it is hidden and stops. Somebody looks again: it goes on.
    std::thread::sleep(Duration::from_millis(IDLE_MS));
    b.until("hidden", |b| b.calls.iter().any(|c| c.1 == "hidden"));
    let mut still = 0;
    b.until("shown again", |b| {
        still += usize::from(super::look_at(id2).is_some());
        b.calls.iter().any(|c| c.1 == "visible")
    });
    assert!(still > 0, "the last picture stays while it's hidden");

    // The graphics driver restarts: the page opens again with a new picture.
    super::win::LOSE.store(true, std::sync::atomic::Ordering::Relaxed);
    b.until("picture after a lost device", |b| b.nui.texture_surface("t", "page").is_some_and(|id| id != id2 && super::look_at(id).is_some()));
    assert!(super::look_at(id2).is_none());

    // A page from the web reaches neither the local service nor the resource's callbacks.
    b.calls.clear();
    b.nui.dui_set_url(RES, dui, "http://example.com/").unwrap();
    let id = b.nui.texture_surface("t", "page").unwrap();
    let mut colour = 0;
    b.until("web page tried", |_| {
        colour = super::look_at(id).map_or(0, |f| at(f.full(), 640, 300));
        [0xFF00_FF00, 0xFFFF_0000, 0xFF00_00FF].contains(&colour)
    });
    println!("web page: {colour:08X}, the service heard {:?}, callbacks {:?}", reached.lock().unwrap(), b.calls);
    assert_eq!(colour, 0xFF00_FF00);
    assert!(b.calls.is_empty());
    // Nor can a page be opened there by a name that hides the address.
    b.nui.dui_set_url(RES, dui, &format!("http://inside.sixm.test:{port}/page")).unwrap();
    b.until("local page refused", |_| said.lock().unwrap().contains("refused a request to inside.sixm.test"));
    std::thread::sleep(Duration::from_millis(500));
    assert!(reached.lock().unwrap().is_empty(), "{:?}", reached.lock().unwrap());

    b.nui.resource_stopped(RES);
    b.until("closed", |_| super::surfaces(|s, _| s.is_empty()));
    for f in extra {
        let _ = std::fs::remove_file(f);
    }
}
