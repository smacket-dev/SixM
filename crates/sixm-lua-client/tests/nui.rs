//! Browser UI plumbing from real client scripts against a mock browser: a resource's page opens when it
//! starts, `SendNUIMessage` reaches it once loaded, `RegisterNUICallback` handlers answer the page's fetches,
//! `SetNuiFocus` moves focus and focus comes back when the page fails or the resource stops, pages can't
//! reach other resources' callbacks, and the same from JavaScript.

use revived_net::proto::resource::{self, FileList};
use revived_net::proto::Event;
use revived_net::LinkEvent;
use sixm_lua_client::sixm_nui::{self, Command, FocusState, Snapshot, ViewId};
use sixm_lua_client::{ClientScripts, Limits, MockHost};
use sixm_nui::route::{route, Request, Route};

fn deliver(c: &mut ClientScripts, name: &str, file: &str, src: &str) {
    let files = vec![(file.to_string(), src.as_bytes().to_vec())];
    let list = FileList::of(&files).encode();
    c.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: name.into(), list: resource::digest(&list), size: list.len() as u32 }));
    for blob in [&list, &files[0].1] {
        for ev in resource::split(blob) {
            c.on_link_event(&LinkEvent::Event(ev));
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
                    Command::Open { view, init_script, .. } => {
                        assert!(init_script.contains(&format!("const resource = \"{}\"", view.resource)));
                        self.open.push(view.clone());
                        c.nui_event(sixm_nui::Event::Loaded(view));
                    }
                    Command::Close { view } => self.open.retain(|v| *v != view),
                    Command::Post { view, json } => self.messages.push((view.resource, serde_json::from_str(&json).expect("posts are JSON"))),
                    Command::Focus(f) => self.focus = f,
                    Command::Respond { request, response } => self.answers.push((request, response.status, String::from_utf8(response.body).unwrap())),
                    Command::Shutdown => self.open.clear(),
                }
            }
        }
    }

    /// `fetch(url, { method: 'POST', body })` from `from`'s page. Returns the request id, or the refusal.
    fn fetch(&mut self, c: &mut ClientScripts, from: &str, url: &str, body: &str) -> Result<u64, u16> {
        match route(&self.snap, from, &Request { method: "POST".into(), url: url.into() }) {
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
    assert_eq!(route(&b.snap, "hud", &Request { method: "GET".into(), url: "https://sixm-nui-bank/ui/index.html".into() }).clone(), Route::Refuse { status: 403, why: "hud's page may not read the files of resource bank".into() });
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
    let _ = c.tick(0);
    let mut b = Browser::default();
    b.pump(&mut c);
    assert_eq!(b.open, vec![ViewId::loadscreen("welcome")], "shows before joining");
    c.loading_progress(0.25);
    b.pump(&mut c);
    assert_eq!(b.messages[0].1, serde_json::json!({ "eventName": "loadProgress", "loadFraction": 0.25 }));
    c.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![] });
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
