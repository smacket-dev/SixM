//! Browser UI plumbing from real client scripts against a mock browser: a resource's page opens when it
//! starts, `SendNUIMessage` reaches it once loaded, `RegisterNUICallback` handlers answer the page's fetches,
//! `SetNuiFocus` moves focus and focus comes back when the page fails or the resource stops, pages can't
//! reach other resources' callbacks, and the same from JavaScript.

use revived_net::proto::resource::{self, FileList};
use revived_net::proto::Event;
use revived_net::LinkEvent;
use sixm_lua_client::sixm_nui::{self, Command, FocusState, Snapshot, ViewId};
use sixm_lua_client::{Anchor, ClientScripts, Draw, Limits, MockHost};
use sixm_nui::route::{route, Request, Route};

fn deliver(c: &mut ClientScripts, name: &str, file: &str, src: &str) {
    let files = vec![(file.to_string(), src.as_bytes().to_vec())];
    let list = FileList::of(&files).encode();
    c.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: name.into(), list: resource::digest(&list), size: list.len() as u32, more: false }));
    for blob in [&list, &files[0].1] {
        for ev in resource::split(blob) {
            c.on_link_event(&LinkEvent::Event(ev));
        }
    }
}

/// The server's handover data, in the parts given.
fn hand_over(c: &mut ClientScripts, parts: &[&str]) {
    use revived_net::proto::netevent::{pack, split, Arg, HANDOVER_EVENT};
    for (n, part) in parts.iter().enumerate() {
        let payload = pack(&[Arg::Int(n as i64), Arg::Int(parts.len() as i64), Arg::Str(part.as_bytes().to_vec())]);
        for e in split(HANDOVER_EVENT, &payload).unwrap() {
            c.on_link_event(&LinkEvent::Event(e));
        }
    }
}

fn snap(pages: &[(&str, bool)]) -> Snapshot {
    let mut s = Snapshot::default();
    for (r, loadscreen) in pages {
        s.files.entry(r.to_string()).or_default().insert("ui/index.html".into(), format!("/cache/{r}").into());
        s.ui.entries.push(sixm_assets::UiEntry {
            resource: r.to_string(),
            source: sixm_assets::PageSource::File("ui/index.html".into()),
            loadscreen: *loadscreen,
            manual_shutdown: *loadscreen,
        });
    }
    s
}

/// Stands in for WebView2: loads every page at once, keeps what pages were sent and answered, and makes
/// fetches the way a page's script would, through the same router the real browser uses.
#[derive(Default)]
struct Browser {
    snap: std::sync::Arc<Snapshot>,
    open: Vec<ViewId>,
    messages: Vec<(String, serde_json::Value)>,
    answers: Vec<(u64, u16, String)>,
    focus: FocusState,
    next: u64,
    /// In-world pages' addresses and sizes, and the mouse input they got.
    pages: Vec<(ViewId, String, (u32, u32))>,
    /// The newest loading screen's script.
    loading_script: String,
    mouse: Vec<sixm_nui::Mouse>,
}

impl Browser {
    fn pump(&mut self, c: &mut ClientScripts) {
        for _ in 0..4 {
            let cmds = c.nui_commands();
            if cmds.is_empty() {
                break;
            }
            for cmd in cmds {
                match cmd {
                    Command::Snapshot(s) => self.snap = s,
                    Command::Open { view, init_script, url, size } => {
                        self.pages.extend(size.map(|s| (view.clone(), url, s)));
                        assert!(init_script.contains(&format!("const resource = \"{}\"", view.resource)));
                        self.open.push(view.clone());
                        if view.loadscreen {
                            self.loading_script = init_script;
                        }
                        c.nui_event(sixm_nui::Event::Loaded(view));
                    }
                    Command::Close { view } => self.open.retain(|v| *v != view),
                    Command::Post { view, json } => self.messages.push((view.resource, serde_json::from_str(&json).expect("posts are JSON"))),
                    Command::Focus(f) => self.focus = f,
                    Command::Respond { request, response } => self.answers.push((request, response.status, String::from_utf8(response.body).unwrap())),
                    Command::Mouse { input, .. } => self.mouse.push(input),
                    Command::Shutdown => self.open.clear(),
                }
            }
        }
    }

    /// `fetch(url, { method: 'POST', body })` from `from`'s page. Returns the request id, or the refusal.
    fn fetch(&mut self, c: &mut ClientScripts, from: &str, url: &str, body: &str) -> Result<u64, u16> {
        match route(&self.snap, from, &Request { method: "POST".into(), url: url.into(), origin: Some(format!("https://sixm-nui-{from}")) }) {
            Route::Callback { name } => {
                self.next += 1;
                let request = self.next;
                c.nui_event(sixm_nui::Event::Callback { request, view: ViewId::page(from), name, body: body.as_bytes().to_vec() });
                self.pump(c);
                Ok(request)
            }
            Route::Refuse { status, .. } => Err(status),
            other => panic!("{other:?}"),
        }
    }

    fn answer(&self, request: u64) -> Option<(u16, serde_json::Value)> {
        self.answers.iter().find(|a| a.0 == request).map(|a| (a.1, serde_json::from_str(&a.2).unwrap_or(serde_json::Value::String(a.2.clone()))))
    }
}

fn setup() -> (ClientScripts, Browser) {
    let mut c = ClientScripts::new(Limits::default(), Box::new(MockHost::default()), None);
    c.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![] });
    c.set_assets_ready(true);
    c.nui_snapshot(snap(&[("hud", false), ("bank", false)]));
    let _ = c.tick(0);
    let mut b = Browser::default();
    b.pump(&mut c);
    (c, b)
}

const HUD: &str = r#"
    local shown = 0
    RegisterNUICallback('close', function(data, cb)
        SetNuiFocus(false, false)
        cb({ ok = true, got = data.x, list = data.list, focused = IsNuiFocused() })
    end)
    RegisterNUICallback('late', function(data, cb)
        SetTimeout(50, function() cb('later') end)
    end)
    AddEventHandler('__cfx_nui:raw', function(data, cb) cb(data) end)
    RegisterNuiCallbackType('raw')
    RegisterCommand('show', function()
        shown = shown + 1
        SendNUIMessage({ type = 'show', n = shown, items = { 'a', 'b' }, nested = { hp = 87.5 } })
        SetNuiFocus(true, true)
        print('focused', IsNuiFocused(), IsNuiFocusKeepingInput())
    end, false)
    SendNUIMessage({ type = 'boot' })
"#;

#[test]
fn messages_callbacks_and_focus_from_lua() {
    let (mut c, mut b) = setup();
    deliver(&mut c, "hud", "client.lua", HUD);
    let _ = c.tick(10);
    b.pump(&mut c);
    assert_eq!(b.open, vec![ViewId::page("hud")]);
    assert_eq!(b.messages, vec![("hud".to_string(), serde_json::json!({ "type": "boot" }))], "sent before the page loaded, delivered after");

    assert!(c.run_command("show"));
    b.pump(&mut c);
    assert_eq!(b.messages[1].1, serde_json::json!({ "type": "show", "n": 1, "items": ["a", "b"], "nested": { "hp": 87.5 } }));
    assert_eq!(b.focus, FocusState { view: Some(ViewId::page("hud")), keyboard: true, cursor: true, keep_input: false });
    let log = c.take_log().join("\n");
    assert!(log.contains("focused\ttrue\tfalse"), "{log}");

    let id = b.fetch(&mut c, "hud", "https://hud/close", r#"{"x":5,"list":[]}"#).unwrap();
    assert_eq!(b.answer(id), Some((200, serde_json::json!({ "ok": true, "got": 5, "list": [], "focused": false }))), "empty arrays stay arrays");
    assert_eq!(b.focus, FocusState::default(), "SetNuiFocus(false, false) gave the game its input back");

    let id = b.fetch(&mut c, "hud", "https://hud/raw", "not json").unwrap();
    assert_eq!(b.answer(id), Some((200, serde_json::json!("not json"))), "a body that isn't JSON comes as text");

    let id = b.fetch(&mut c, "hud", "https://hud/late", "").unwrap();
    assert_eq!(b.answer(id), None);
    for t in 1..10 {
        let _ = c.tick(10 + t * 10);
    }
    b.pump(&mut c);
    assert_eq!(b.answer(id), Some((200, serde_json::json!("later"))), "cb can answer after the handler returns");

    let id = b.fetch(&mut c, "hud", "https://hud/missing", "{}").unwrap();
    assert_eq!(b.answer(id).map(|a| a.0), Some(404));
}

#[test]
fn pages_are_kept_apart() {
    let (mut c, mut b) = setup();
    deliver(&mut c, "hud", "client.lua", HUD);
    deliver(&mut c, "bank", "client.lua", "RegisterNUICallback('withdraw', function(d, cb) cb({ money = 1000 }) end)");
    let _ = c.tick(10);
    b.pump(&mut c);
    assert_eq!(b.fetch(&mut c, "hud", "https://bank/withdraw", "{}"), Err(403), "another resource's callbacks");
    assert_eq!(route(&b.snap, "hud", &Request { method: "GET".into(), url: "https://sixm-nui-bank/ui/index.html".into(), origin: None }).clone(), Route::Refuse { status: 403, why: "hud's page may not read the files of resource bank".into() });
    let id = b.fetch(&mut c, "bank", "https://bank/withdraw", "{}").unwrap();
    assert_eq!(b.answer(id), Some((200, serde_json::json!({ "money": 1000 }))));
    // A script can't answer another resource's request.
    deliver(&mut c, "thief", "client.lua", "RegisterCommand('steal', function() print('stole', SixMNuiReplyJson(7, '{}')) end, false)");
    c.run_command("steal");
    assert!(c.take_log().iter().any(|l| l.contains("stole\tfalse")));
}

#[test]
fn focus_comes_back_when_the_page_fails_or_the_resource_stops() {
    let (mut c, mut b) = setup();
    deliver(&mut c, "hud", "client.lua", HUD);
    let _ = c.tick(10);
    b.pump(&mut c);
    c.run_command("show");
    b.pump(&mut c);
    assert!(b.focus.blocks_game_input());
    b.open.clear();
    c.nui_event(sixm_nui::Event::Failed { view: ViewId::page("hud"), why: "the renderer crashed".into() });
    b.pump(&mut c);
    assert_eq!(b.focus, FocusState::default());
    assert!(c.take_log().iter().any(|l| l.contains("[hud] nui: page hud closed: the renderer crashed")));

    c.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: "hud".into() }));
    deliver(&mut c, "hud", "client.lua", HUD);
    let _ = c.tick(20);
    b.pump(&mut c);
    assert_eq!(b.open, vec![ViewId::page("hud")], "a restart opens it again");
    c.run_command("show");
    b.pump(&mut c);
    assert!(b.focus.blocks_game_input());
    c.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: "hud".into() }));
    b.pump(&mut c);
    assert_eq!(b.focus, FocusState::default());
    assert!(b.open.is_empty());
}

#[test]
fn javascript_scripts_use_the_same_natives() {
    let (mut c, mut b) = setup();
    deliver(&mut c, "hud", "client.js", r#"
        RegisterNuiCallback('close', (data, cb) => {
            SetNuiFocus(false, false);
            cb({ ok: true, got: data.x, list: data.list });
        });
        on('__cfx_nui:echo', (data, cb) => cb(data));
        RegisterNuiCallbackType('echo');
        SendNUIMessage({ type: 'boot', empty: [], none: null });
        SetNuiFocus(true, false);
        SetNuiFocusKeepInput(true);
    "#);
    let _ = c.tick(10);
    b.pump(&mut c);
    assert_eq!(b.messages, vec![("hud".to_string(), serde_json::json!({ "type": "boot", "empty": [], "none": null }))]);
    assert_eq!(b.focus, FocusState { view: Some(ViewId::page("hud")), keyboard: true, cursor: false, keep_input: true });
    assert!(!b.focus.blocks_game_input());
    let id = b.fetch(&mut c, "hud", "https://hud/close", r#"{"x":"y","list":[1]}"#).unwrap();
    assert_eq!(b.answer(id), Some((200, serde_json::json!({ "ok": true, "got": "y", "list": [1] }))));
    let id = b.fetch(&mut c, "hud", "https://hud/echo", r#"{"a":[]}"#).unwrap();
    assert_eq!(b.answer(id), Some((200, serde_json::json!({ "a": [] }))));
    assert_eq!(b.focus, FocusState::default());
    let log = c.take_log().join("\n");
    assert!(!log.contains("error"), "{log}");
}

#[test]
fn loading_screen_stays_until_shutdown_and_gets_messages() {
    let mut c = ClientScripts::new(Limits::default(), Box::new(MockHost::default()), None);
    c.nui_snapshot(snap(&[("welcome", true)]));
    c.loading_progress(0.25);
    let _ = c.tick(0);
    let mut b = Browser::default();
    b.pump(&mut c);
    assert!(b.open.is_empty(), "the queue's messages show until the player is in");
    c.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![] });
    hand_over(&mut c, &[r#"{"data":{},"cursor":[]}"#]);
    b.pump(&mut c);
    assert_eq!(b.open, vec![ViewId::loadscreen("welcome")], "shows while the player joins");
    assert_eq!(b.messages[0].1, serde_json::json!({ "eventName": "loadProgress", "loadFraction": 0.25 }));
    c.set_assets_ready(true);
    deliver(&mut c, "spawn", "client.lua", r#"
        SendLoadingScreenMessage(json.encode({ step = 'spawning' }))
        RegisterCommand('ready', function() ShutdownLoadingScreenNui() end, false)
    "#);
    let _ = c.tick(10);
    b.pump(&mut c);
    assert_eq!(b.messages[1].1, serde_json::json!({ "step": "spawning" }));
    assert_eq!(b.open, vec![ViewId::loadscreen("welcome")], "manual shutdown: still up after joining");
    c.run_command("ready");
    let _ = c.tick(20);
    b.pump(&mut c);
    assert!(b.open.is_empty());
}

#[test]
fn bad_json_and_disconnects() {
    let (mut c, mut b) = setup();
    deliver(&mut c, "hud", "client.lua", r#"
        print(pcall(SendNuiMessage, '{not json'))
        print(pcall(SendNUIMessage, { f = print }))
        SetNuiFocus(true, true)
    "#);
    let _ = c.tick(10);
    b.pump(&mut c);
    let log = c.take_log().join("\n");
    assert!(log.contains("SendNuiMessage: expected JSON text"), "{log}");
    assert!(log.contains("SendNUIMessage: runtime error: unsupported JSON value"), "{log}");
    assert!(b.focus.blocks_game_input());
    c.on_link_event(&LinkEvent::Closed(revived_net::CloseReason::Silent));
    b.pump(&mut c);
    assert_eq!(b.focus, FocusState::default(), "the session ending gives input back");
    assert!(b.open.is_empty());
}

#[test]
fn loading_example_waits_for_a_slow_browser() {
    let mut c = ClientScripts::new(Limits::default(), Box::new(MockHost::default()), None);
    c.nui_snapshot(snap(&[("loading-example", true)]));
    let _ = c.tick(0);
    c.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![] });
    c.set_assets_ready(true);
    deliver(&mut c, "loading-example", "client.lua", include_str!("../../../resources/loading-example/client.lua"));
    for t in [10, 110, 3000, 9000] {
        let _ = c.tick(t);
    }
    let mut b = Browser::default();
    b.pump(&mut c);
    assert_eq!(b.open, vec![ViewId::loadscreen("loading-example")]);
    assert!(b.messages.iter().any(|(_, m)| m["eventName"] == "scriptsStarted"));
    for t in [9200, 10000, 11000] {
        let _ = c.tick(t);
        b.pump(&mut c);
        assert_eq!(b.open.len(), 1);
    }
    let _ = c.tick(11500);
    b.pump(&mut c);
    assert!(b.open.is_empty(), "{:?}", c.take_log());
}

/// The example resources in resources/: their manifests are accepted, and the HUD's script works the page's
/// way (ready, settings, close with focus given back).
#[test]
fn the_example_hud_and_loading_screen() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources");
    let found = sixm_resources::discover(&root);
    for name in ["hud-example", "loading-example"] {
        let r = found.resources.iter().find(|r| r.name == name).unwrap_or_else(|| panic!("{name} not found"));
        assert!(!r.has_errors, "{name}: {:?}", found.diagnostics);
        let m = r.manifest.as_ref().unwrap();
        assert!(m.ui_page.is_some() || m.loadscreen.is_some(), "{name}");
    }

    let (mut c, mut b) = setup();
    c.nui_snapshot(snap(&[("hud-example", false)]));
    deliver(&mut c, "hud-example", "client.lua", include_str!("../../../resources/hud-example/client.lua"));
    let _ = c.tick(10);
    let _ = c.tick(300);
    b.pump(&mut c);
    assert!(b.messages.iter().any(|(r, m)| r == "hud-example" && m["type"] == "stats"), "{:?}", b.messages);
    let id = b.fetch(&mut c, "hud-example", "https://hud-example/ready", "{}").unwrap();
    assert_eq!(b.answer(id).unwrap().1["settings"], serde_json::json!({ "visible": true, "compact": false }));
    assert!(c.run_command("hud"));
    b.pump(&mut c);
    assert!(b.focus.blocks_game_input() && b.focus.cursor);
    let id = b.fetch(&mut c, "hud-example", "https://hud-example/settings", r#"{"compact":true}"#).unwrap();
    assert_eq!(b.answer(id).unwrap().1["settings"]["compact"], true);
    let id = b.fetch(&mut c, "hud-example", "https://hud-example/close", "{}").unwrap();
    assert_eq!(b.answer(id).unwrap().0, 200);
    assert_eq!(b.focus, FocusState::default());
    let log = c.take_log().join("\n");
    assert!(!log.contains("error"), "{log}");
}

/// In-world pages from scripts: opened, drawn, clicked, and gone with their resource.
#[test]
fn the_example_screen_opens_draws_and_closes() {
    use sixm_nui::{Button, Mouse};
    let host = std::rc::Rc::new(std::cell::RefCell::new(MockHost {
        player: Some(revived_net::proto::PlayerState { pos: [100.0, 200.0, 30.0], health: 180, ..Default::default() }),
        ..Default::default()
    }));
    let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
    c.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![] });
    c.set_assets_ready(true);
    let mut s = Snapshot::default();
    s.files.entry("screen-example".into()).or_default().insert("html/screen.html".into(), "/cache/s".into());
    c.nui_snapshot(s);
    let mut b = Browser::default();
    deliver(&mut c, "screen-example", "client.lua", include_str!("../../../resources/screen-example/client.lua"));
    let _ = c.tick(10);
    b.pump(&mut c);
    assert!(b.open.is_empty(), "nothing opens before /screen");
    assert!(c.run_command("screen"));
    b.pump(&mut c);
    let (view, url, size) = b.pages[0].clone();
    assert_eq!((url.as_str(), size), ("https://sixm-nui-screen-example/html/screen.html", (1280, 720)));
    let _ = c.tick(20);
    let polys: Vec<_> = host.borrow().drawn.clone().into_iter().filter_map(|d| if let Draw::SpritePoly { surface, corners, uv, .. } = d { Some((surface, corners, uv)) } else { None }).collect();
    assert_eq!(polys.len(), 2);
    assert_eq!(Some(polys[0].0), view.surface);
    // Heading 0 looks north: the screen is 4 m north, its left to the west, bottom left first.
    assert_eq!((polys[0].1[0], polys[0].2[0]), ([98.4, 204.0, 29.6], [0.0, 1.0]));
    assert_eq!((polys[0].1[2], polys[0].2[2]), ([101.6, 204.0, 31.4], [1.0, 0.0]));

    c.run_command("screensay Welcome to the shop");
    c.run_command("screenpress");
    b.pump(&mut c);
    assert_eq!(b.messages.last().unwrap().1, serde_json::json!({ "type": "say", "text": "Welcome to the shop" }));
    assert_eq!(b.mouse, [Mouse::Move { x: 640, y: 560 }, Mouse::Down(Button::Left), Mouse::Up(Button::Left)]);
    let id = b.fetch(&mut c, "screen-example", "https://screen-example/pressed", r#"{"count":2}"#);
    assert_eq!(id, Ok(1));

    c.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: "screen-example".into() }));
    b.pump(&mut c);
    let _ = c.tick(30);
    assert!(b.open.is_empty() && host.borrow().drawn.is_empty());
    let log = c.take_log().join("\n");
    assert!(!log.contains("error"), "{log}");
}

#[test]
fn in_world_pages_from_scripts_that_ask_for_too_much() {
    let host = std::rc::Rc::new(std::cell::RefCell::new(MockHost::default()));
    let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
    c.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![] });
    c.set_assets_ready(true);
    let mut b = Browser::default();
    deliver(&mut c, "tv", "client.lua", r#"
        print('bad', CreateDui('nui://bank/a.html', 10, 10), CreateDui('https://example.com', 9999, 10), CreateDui('https://example.com', 0/0, -5))
        dui = CreateDui('https://example.com', 640, 360)
        print('state', IsDuiAvailable(dui), GetDuiHandle(dui) ~= '', GetDuiHandle(99) == '', IsDuiAvailable(-1))
        print('json', pcall(SendDuiMessage, dui, '{nope'))
        print('button', pcall(SendDuiMouseDown, dui, 'thumb'))
        local txd = CreateRuntimeTxd('Tv')
        print('txd', HasStreamedTextureDictLoaded('TV'), HasStreamedTextureDictLoaded('commonmenu'), CreateRuntimeTextureFromDuiHandle(txd, 'x', 'nonsense'))
        CreateRuntimeTextureFromDuiHandle(txd, 'screen', GetDuiHandle(dui))
        AddReplaceTexture('prop_tv', 'screen', 'tv', 'screen'); AddReplaceTexture('prop_tv', 'screen', 'tv', 'screen')
        print('nan', pcall(DrawSpritePoly, 0/0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 1.0, 0.0, 255, 255, 255, 255, 'tv', 'screen', 0.0, 0.0, 1.0, 1.0, 0.0, 1.0, 1.0, 1.0, 1.0))
        CreateThread(function() while true do
            DrawSprite('tv', 'screen', 0.5, 0.25, 0.2, 0.1, 45.0, 255, 128, 0, 300)
            DrawSprite('commonmenu', 'arrow', 0.5, 0.25, 0.2, 0.1, 0.0, 255, 255, 255, 255)
            Wait(0)
        end end)
        RegisterCommand('wheel', function() SendDuiMouseWheel(dui, 120, -1e12) SetDuiUrl(dui, 'https://example.com/2') end, false)
    "#);
    let _ = c.tick(10);
    b.pump(&mut c);
    let _ = c.tick(20);
    let log = c.take_log().join("\n");
    for line in ["bad\t0\t0\t0", "state\tfalse\ttrue\ttrue\tfalse", "json\tfalse", "button\tfalse", "txd\ttrue\tfalse\t0", "nan\tfalse", "can't open files of another resource"] {
        assert!(log.contains(line), "{line}: {log}");
    }
    assert_eq!(log.matches("can't be replaced").count(), 1, "{log}");
    assert_eq!(log.matches("the texture isn't an open in-world page's").count(), 1, "{log}");
    let surface = b.pages[0].0.surface.unwrap();
    assert_eq!(host.borrow().drawn, vec![Draw::Sprite { surface, at: Anchor::Screen([0.5, 0.25]), size: [0.2, 0.1], heading: 45.0, rgba: [255, 128, 0, 255] }]);
    c.run_command("wheel");
    b.pump(&mut c);
    assert_eq!(b.mouse, [sixm_nui::Mouse::Wheel { dy: 120, dx: -32_768 }]);
    assert_eq!(b.open.len(), 1, "the new address replaced the old page");
    let _ = c.tick(30);
    assert!(matches!(host.borrow().drawn[0], Draw::Sprite { surface: s, .. } if s != surface));
    c.on_link_event(&LinkEvent::Closed(revived_net::CloseReason::Silent));
    b.pump(&mut c);
    assert!(b.open.is_empty());
}

#[test]
fn in_world_pages_from_javascript() {
    let mut c = ClientScripts::new(Limits::default(), Box::new(MockHost::default()), None);
    c.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![] });
    let mut b = Browser::default();
    deliver(&mut c, "tv", "client.js", r#"
        const dui = CreateDui('https://example.com/', 800, 600);
        SendDuiMessage(dui, JSON.stringify({ channel: 3 }));
        const made = CreateRuntimeTextureFromDuiHandle(CreateRuntimeTxd('tv'), 'screen', GetDuiHandle(dui));
        console.log('made ' + (made > 0));
        RegisterCommand('off', () => DestroyDui(dui), false);
    "#);
    let _ = c.tick(10);
    b.pump(&mut c);
    assert_eq!((b.open.len(), &b.messages[0].1), (1, &serde_json::json!({ "channel": 3 })));
    c.run_command("off");
    b.pump(&mut c);
    assert!(b.open.is_empty());
    let log = c.take_log().join("\n");
    assert!(log.contains("made true") && !log.contains("error"), "{log}");
}

#[test]
fn the_loading_screen_gets_the_handover_data_in_parts() {
    let mut c = ClientScripts::new(Limits::default(), Box::new(MockHost::default()), None);
    let mut b = Browser::default();
    c.nui_snapshot(snap(&[("welcome", true)]));
    let mut opened = |c: &mut ClientScripts, address: &str, parts: &[&str]| {
        c.set_server_address(Some(address.parse().unwrap()));
        c.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![] });
        let _ = c.tick(10);
        hand_over(c, parts);
        b.pump(c);
        let open = !b.open.is_empty();
        c.on_link_event(&LinkEvent::Closed(revived_net::CloseReason::Silent));
        b.pump(c);
        open.then(|| std::mem::take(&mut b.loading_script))
    };
    // A script can't pretend to be another server.
    let script = opened(&mut c, "25.1.2.3:4200", &[r#"{"data":{"name":"An"#, r#"n","serverAddress":"x"},"cursor":["welcome"]}"#]).unwrap();
    assert!(script.contains(r#"JSON.parse("{\"name\":\"Ann\",\"serverAddress\":\"25.1.2.3:4200\"}")"#), "{script}");
    let script = opened(&mut c, "[2001:db8::1]:4200", &[r#"{"data":[],"later":1}"#]).unwrap();
    assert!(script.contains(r#"{\"serverAddress\":\"[2001:db8::1]:4200\"}"#), "{script}");
    assert_eq!(c.stats.malformed_events, 0);

    // Damaged data opens nothing by itself; the page then comes without, as from an older server.
    for parts in [&["{\"data\":"][..], &["[]"], &["nonsense", "more"]] {
        let before = c.stats.malformed_events;
        assert_eq!(opened(&mut c, "25.1.2.3:4200", parts), None, "{parts:?}");
        assert_eq!(c.stats.malformed_events, before + 1);
    }
}

#[test]
fn the_cursor_position() {
    for (cursor, want) in [(Some((640, -3)), "640 -3"), (None, "0 0")] {
        let host = MockHost { cursor, ..Default::default() };
        let mut c = ClientScripts::new(Limits::default(), Box::new(host), None);
        c.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![] });
        c.set_assets_ready(true);
        deliver(&mut c, "a", "client.lua", "print('lua', GetNuiCursorPosition())");
        deliver(&mut c, "b", "client.js", "const [x, y] = GetNuiCursorPosition(); console.log(`js ${x} ${y}`)");
        let _ = c.tick(10);
        let log = c.take_log().join("\n").replace('\t', " ");
        assert!(log.contains(&format!("lua {want}")) && log.contains(&format!("js {want}")), "{log}");
    }
}
