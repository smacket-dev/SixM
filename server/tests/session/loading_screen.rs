//! What `deferrals.handover` gives a loading screen, from a server script to the page's own script, over a network that
//! loses and reorders packets: each player gets their own data, whole, and a reused ID gets none of the last player's.

use super::client_scripts::{mock, run, setup_as, setup_with, Setup};
use super::*;
use sixm_lua::Limits;
use sixm_lua_client::sixm_nui::{Command, Event as PageEvent, Snapshot, ViewId};
use sixm_lua_client::ClientScripts;

const MANIFEST: &str = "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\nfiles { 'load.html' }\nloadscreen 'load.html'\nloadscreen_manual_shutdown 'yes'\n";
const SERVER: &str = r#"
    AddEventHandler('playerConnecting', function(name, _, deferrals)
        local src = source
        deferrals.defer()
        Wait(200)
        if not name:find('Quiet') then
            deferrals.handover({ name = name, money = { cash = 5, bank = 1.5 }, jobs = { 'police', 'taxi' } })
            deferrals.handover({ note = ('"%s"\n'):format(name):rep(1500) })
        end
        deferrals.done()
    end)
"#;

fn files(manifest: &str) -> Setup {
    let mut st = setup_with(&[("fxmanifest.lua", manifest), ("server.lua", SERVER), ("load.html", "<p>Loading")]);
    st.pump(); // the server hears that scripts look at joins
    st
}

/// A client whose browser has the pages of resource `demo`.
fn client(st: &mut Setup, name: &str, port: u16) -> (usize, usize, ClientScripts) {
    let mut c = ClientScripts::new(Limits::default(), Box::new(mock()), None);
    let mut s = Snapshot::default();
    s.files.entry("demo".into()).or_default().insert("load.html".into(), "/cache/load.html".into());
    s.ui.entries.push(sixm_assets::UiEntry { resource: "demo".into(), source: sixm_assets::PageSource::File("load.html".into()), loadscreen: true, manual_shutdown: true });
    c.nui_snapshot(s);
    c.set_server_address(Some(([25, 1, 2, 3], port).into()));
    (st.w.add(cfg(name, "")), 0, c)
}

/// What the page reads as `window.nuiHandoverData`, once its loading screen opened.
fn data_of(c: &mut ClientScripts) -> Option<serde_json::Value> {
    let mut opened = c.nui_commands().into_iter().filter_map(|c| if let Command::Open { view, init_script, .. } = c { Some((view, init_script)) } else { None });
    let (view, script) = opened.next()?;
    assert_eq!(view, ViewId::loadscreen("demo"));
    assert!(opened.next().is_none(), "opened once");
    let text = script.split_once("nuiHandoverData = JSON.parse(").unwrap().1.strip_suffix(");").unwrap();
    Some(serde_json::from_str(&serde_json::from_str::<String>(text).unwrap()).unwrap())
}

#[test]
fn every_loading_screen_gets_its_own_players_data() {
    let mut st = files(&format!("{MANIFEST}loadscreen_cursor 'yes'\n"));
    st.w.loss = 0.2;
    st.w.reorder = true;
    let mut clients = vec![client(&mut st, "Ann", 4200), client(&mut st, "Bob", 4201), client(&mut st, "Quiet", 4202)];
    let (log, _) = run(&mut st, &mut clients, 200);
    assert!(log.is_empty(), "{log:?}");
    let expect = |name: &str, port: u16| {
        serde_json::json!({
            "name": name, "money": { "cash": 5, "bank": 1.5 }, "jobs": ["police", "taxi"],
            "note": format!("\"{name}\"\n").repeat(1500), "serverAddress": format!("25.1.2.3:{port}"),
        })
    };
    assert_eq!(data_of(&mut clients[0].2), Some(expect("Ann", 4200)));
    assert_eq!(data_of(&mut clients[1].2), Some(expect("Bob", 4201)));
    assert_eq!(data_of(&mut clients[2].2), Some(serde_json::json!({ "serverAddress": "25.1.2.3:4202" })));
    for (_, _, c) in &mut clients {
        c.nui_event(PageEvent::Loaded(ViewId::loadscreen("demo")));
        assert!(c.nui_focus().keyboard && c.nui_focus().cursor, "loadscreen_cursor came along");
        assert_eq!(c.stats.malformed_events, 0);
    }

    // Ann leaves and somebody without any data gets the ID.
    let id = st.w.clients[clients[0].0].link.player_id().unwrap();
    let from = st.w.clients[clients[0].0].addr;
    st.w.loss = 0.0;
    let bye = st.w.clients[clients[0].0].link.bye();
    st.w.put(None, from, bye);
    run(&mut st, &mut clients, 5);
    st.w.clients[clients[0].0].cut = true;
    st.w.loss = 0.2;
    let mut next = vec![client(&mut st, "Quieter", 4203)];
    run(&mut st, &mut next, 200);
    assert_eq!(st.w.clients[next[0].0].link.player_id(), Some(id), "the ID is used again: {:?}", st.w.clients[next[0].0].link.state());
    assert_eq!(data_of(&mut next[0].2), Some(serde_json::json!({ "serverAddress": "25.1.2.3:4203" })));
}

#[test]
fn nothing_is_sent_without_a_loading_screen() {
    let mut st = files("fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n");
    let mut clients = vec![client(&mut st, "Ann", 4200)];
    run(&mut st, &mut clients, 60);
    assert_eq!(st.w.server.script_event_stats().sent, 0);
    // A page the client has all the same (a resource that stopped a moment ago) opens without the data.
    assert_eq!(data_of(&mut clients[0].2), Some(serde_json::json!({ "serverAddress": "25.1.2.3:4200" })));
}

#[test]
fn a_player_who_takes_the_id_at_once_gets_only_their_own_data() {
    let mut st = setup_as(&[("fxmanifest.lua", MANIFEST), ("server.lua", SERVER), ("load.html", "<p>Loading")], Config { max_players: 1, queue_size: 4, ..Config::default() });
    st.pump();
    let mut ann = vec![client(&mut st, "Ann", 4200)];
    run(&mut st, &mut ann, 30);
    let id = st.w.clients[ann[0].0].link.player_id().unwrap();
    let mut bob = vec![client(&mut st, "Bob", 4201)];
    run(&mut st, &mut bob, 30);
    assert_eq!(st.w.clients[bob[0].0].link.player_id(), None, "in the queue");
    // Ann has only just joined, and is gone again before her data went out. Bob has the ID in the same tick.
    st.console.resources.as_mut().unwrap().runtime_mut().player_joined_from(id, "Ann", None);
    let from = st.w.clients[ann[0].0].addr;
    let bye = st.w.clients[ann[0].0].link.bye();
    st.w.put(None, from, bye);
    st.w.clients[ann[0].0].cut = true;
    let at = st.at;
    while st.w.clients[bob[0].0].link.player_id().is_none() {
        st.w.step(|_, _| Some(at));
    }
    assert_eq!(st.w.clients[bob[0].0].link.player_id(), Some(id));
    st.s.pump(&mut st.console, &mut st.w.server, Some(st.w.now / 1000));
    run(&mut st, &mut bob, 60);
    let data = data_of(&mut bob[0].2).unwrap();
    assert_eq!((&data["name"], &data["serverAddress"]), (&"Bob".into(), &"25.1.2.3:4201".into()));
}
