use super::*;
use sixm_assets::{PageSource, UiEntry};

fn entry(resource: &str, path: &str, loadscreen: bool, manual: bool) -> UiEntry {
    UiEntry { resource: resource.into(), source: PageSource::File(path.into()), loadscreen, manual_shutdown: manual }
}

fn snap(entries: Vec<UiEntry>) -> Snapshot {
    let mut s = Snapshot::default();
    for e in &entries {
        if let PageSource::File(p) = &e.source {
            s.files.entry(e.resource.clone()).or_default().insert(p.clone(), format!("/cache/{}", e.resource).into());
        }
    }
    s.ui.entries = entries;
    s
}

/// The commands, without snapshots (which every test gets first).
fn cmds(n: &mut Nui) -> Vec<Command> {
    n.take_commands().into_iter().filter(|c| !matches!(c, Command::Snapshot(_))).collect()
}

fn opened(c: &[Command]) -> Vec<String> {
    c.iter().filter_map(|c| if let Command::Open { view, .. } = c { Some(view.to_string()) } else { None }).collect()
}

fn hud() -> Nui {
    let mut n = Nui::new();
    n.set_loading(false);
    n.set_snapshot(snap(vec![entry("hud", "html/index.html", false, false), entry("bank", "ui.html", false, false)]));
    n
}

#[test]
fn page_opens_with_its_resource_and_messages_wait_for_it() {
    let mut n = hud();
    assert!(cmds(&mut n).is_empty(), "nothing opens before its resource runs");
    n.resource_started("hud");
    let c = cmds(&mut n);
    match &c[..] {
        [Command::Open { view, url, init_script, size: None }] => {
            assert_eq!(view, &ViewId::page("hud"));
            assert_eq!(url, "https://sixm-nui-hud/html/index.html");
            assert!(init_script.contains("GetParentResourceName"));
        }
        other => panic!("{other:?}"),
    }
    assert!(n.post("hud", "{\"a\":1}".into()));
    assert!(n.post("hud", "{\"a\":2}".into()));
    assert!(cmds(&mut n).is_empty(), "messages wait for the page to load");
    n.on_event(Event::Loaded(ViewId::page("hud")));
    let posts: Vec<_> = cmds(&mut n).into_iter().map(|c| match c { Command::Post { json, .. } => json, o => panic!("{o:?}") }).collect();
    assert_eq!(posts, vec!["{\"a\":1}", "{\"a\":2}"], "in order");
    assert!(n.post("hud", "{\"a\":3}".into()));
    assert_eq!(cmds(&mut n).len(), 1);

    assert!(!n.post("nopage", "{}".into()), "a resource with no page drops messages");
    assert_eq!(n.take_log().len(), 1);
    assert!(!n.post("nopage", "{}".into()));
    assert!(n.take_log().is_empty(), "said once");
}

#[test]
fn queue_and_message_limits() {
    let mut n = hud();
    n.resource_started("hud");
    cmds(&mut n);
    for _ in 0..MAX_QUEUED {
        assert!(n.post("hud", "1".into()));
    }
    assert!(!n.post("hud", "1".into()), "queue full");
    n.on_event(Event::Loaded(ViewId::page("hud")));
    assert_eq!(cmds(&mut n).len(), MAX_QUEUED);
    assert!(!n.post("hud", "x".repeat(MAX_MESSAGE + 1)));
    assert_eq!(n.stats.dropped, 2);
}

#[test]
fn focus_follows_the_newest_page_and_comes_back_on_stop() {
    let mut n = hud();
    n.resource_started("hud");
    n.resource_started("bank");
    cmds(&mut n);
    n.set_focus("hud", true, true);
    assert!(cmds(&mut n).is_empty(), "no focus before the page is ready");
    assert!(!n.is_focused());
    n.on_event(Event::Loaded(ViewId::page("hud")));
    n.on_event(Event::Loaded(ViewId::page("bank")));
    let c = cmds(&mut n);
    assert_eq!(c, vec![Command::Focus(FocusState { view: Some(ViewId::page("hud")), keyboard: true, cursor: true, keep_input: false })]);
    assert!(n.focus().blocks_game_input());

    n.set_focus("bank", true, false);
    assert_eq!(n.focus().view, Some(ViewId::page("bank")));
    assert!(!n.focus().cursor);
    n.set_keep_input("bank", true);
    assert!(!n.focus().blocks_game_input());

    n.resource_stopped("bank");
    let c = cmds(&mut n);
    assert!(c.contains(&Command::Close { view: ViewId::page("bank") }));
    assert_eq!(n.focus().view, Some(ViewId::page("hud")), "the page below gets focus back");
    n.set_focus("hud", false, false);
    assert_eq!(n.focus(), &FocusState::default());
    assert!(!n.focus().blocks_game_input());
}

#[test]
fn a_failed_page_gives_focus_back_and_stays_closed_until_restart() {
    let mut n = hud();
    n.resource_started("hud");
    n.on_event(Event::Loaded(ViewId::page("hud")));
    n.set_focus("hud", true, true);
    cmds(&mut n);
    n.on_event(Event::Failed { view: ViewId::page("hud"), why: "renderer crashed".into() });
    assert_eq!(cmds(&mut n), vec![Command::Close { view: ViewId::page("hud") }, Command::Focus(FocusState::default())]);
    assert!(n.take_log()[0].contains("renderer crashed"));
    n.set_snapshot(n.snap.as_ref().clone());
    assert!(opened(&cmds(&mut n)).is_empty(), "not reopened at the same URL");
    n.resource_stopped("hud");
    n.resource_started("hud");
    assert_eq!(opened(&cmds(&mut n)), vec!["hud"], "a restart tries again");
    n.on_event(Event::Loaded(ViewId::page("hud")));
    assert!(!n.is_focused(), "focus isn't taken again without SetNuiFocus");
}

#[test]
fn browser_gone_restores_everything() {
    let mut n = hud();
    n.resource_started("hud");
    n.register_callback("hud", "close");
    n.on_event(Event::Loaded(ViewId::page("hud")));
    n.set_focus("hud", true, true);
    n.on_event(Event::Callback { request: 7, view: ViewId::page("hud"), name: "close".into(), body: b"{}".to_vec() });
    cmds(&mut n);
    n.on_event(Event::Gone("the WebView2 runtime isn't installed".into()));
    let c = cmds(&mut n);
    assert!(c.contains(&Command::Focus(FocusState::default())));
    assert!(c.iter().any(|c| matches!(c, Command::Respond { request: 7, response } if response.status == 503)));
    assert!(n.views().is_empty());
    assert!(!n.post("hud", "{}".into()));
    assert!(n.take_log().iter().any(|l| l.contains("browser UI is off")));
    n.resource_started("bank");
    assert!(opened(&cmds(&mut n)).is_empty(), "nothing opens without a browser");
}

#[test]
fn callbacks_reach_their_resource_and_are_answered_once() {
    let mut n = hud();
    n.resource_started("hud");
    n.on_event(Event::Loaded(ViewId::page("hud")));
    cmds(&mut n);
    n.on_event(Event::Callback { request: 1, view: ViewId::page("hud"), name: "close".into(), body: b"{}".to_vec() });
    assert!(matches!(&cmds(&mut n)[..], [Command::Respond { request: 1, response }] if response.status == 404), "unregistered");
    n.register_callback("hud", "close");
    n.on_event(Event::Callback { request: 2, view: ViewId::page("hud"), name: "close".into(), body: b"{\"x\":1}".to_vec() });
    let calls = n.take_calls();
    assert_eq!(calls, vec![Call { request: 2, resource: "hud".into(), name: "close".into(), body: b"{\"x\":1}".to_vec() }]);
    assert!(!n.reply("bank", 2, b"\"no\"".to_vec()), "only the resource called may answer");
    assert!(n.reply("hud", 2, b"\"ok\"".to_vec()));
    assert!(!n.reply("hud", 2, b"\"twice\"".to_vec()), "once");
    assert_eq!(cmds(&mut n), vec![Command::Respond { request: 2, response: Response::json(b"\"ok\"".to_vec()) }]);

    n.tick(1_000);
    n.on_event(Event::Callback { request: 3, view: ViewId::page("hud"), name: "close".into(), body: vec![] });
    n.tick(1_000 + CALLBACK_TIMEOUT_MS - 1);
    assert!(cmds(&mut n).is_empty());
    n.tick(1_000 + CALLBACK_TIMEOUT_MS);
    assert!(matches!(&cmds(&mut n)[..], [Command::Respond { request: 3, response }] if response.status == 504));
    assert!(!n.reply("hud", 3, b"1".to_vec()), "too late");
    assert_eq!(n.stats.timeouts, 1);

    for i in 0..MAX_PENDING as u64 {
        n.on_event(Event::Callback { request: 100 + i, view: ViewId::page("hud"), name: "close".into(), body: vec![] });
    }
    n.on_event(Event::Callback { request: 999, view: ViewId::page("hud"), name: "close".into(), body: vec![] });
    assert!(matches!(cmds(&mut n).last(), Some(Command::Respond { request: 999, response }) if response.status == 429));
    n.resource_stopped("hud");
    let c = cmds(&mut n);
    assert_eq!(c.iter().filter(|c| matches!(c, Command::Respond { response, .. } if response.status == 503)).count(), MAX_PENDING);
    assert!(n.take_calls().is_empty(), "calls of a stopped resource are dropped");
}

#[test]
fn loading_screen_closes_when_joined_or_when_told() {
    let mut n = joined(vec![entry("welcome", "index.html", true, false)]);
    assert_eq!(opened(&cmds(&mut n)), vec!["welcome (loading screen)"], "shows while joining, without the resource running");
    n.loading_progress(0.5);
    n.on_event(Event::Loaded(ViewId::loadscreen("welcome")));
    assert!(matches!(&cmds(&mut n)[..], [Command::Post { json, .. }] if json.contains("\"loadFraction\":0.5")));
    assert!(n.post_loadscreen("any", "{\"step\":1}".into()));
    cmds(&mut n);
    n.set_loading(false);
    assert_eq!(cmds(&mut n), vec![Command::Close { view: ViewId::loadscreen("welcome") }]);

    let mut n = joined(vec![entry("welcome", "index.html", true, true)]);
    cmds(&mut n);
    n.set_loading(false);
    assert!(cmds(&mut n).is_empty(), "manual shutdown keeps it");
    n.shutdown_loadscreen();
    assert_eq!(cmds(&mut n), vec![Command::Close { view: ViewId::loadscreen("welcome") }]);

    let mut n = joined(vec![entry("welcome", "index.html", true, true)]);
    cmds(&mut n);
    n.set_loading(false);
    n.tick(LOADSCREEN_CAP_MS);
    assert_eq!(cmds(&mut n), vec![Command::Close { view: ViewId::loadscreen("welcome") }], "never stuck on it");
}

#[test]
fn shutdown_closes_all_and_gives_input_back() {
    let mut n = hud();
    n.resource_started("hud");
    n.on_event(Event::Loaded(ViewId::page("hud")));
    n.set_focus("hud", true, true);
    cmds(&mut n);
    n.shutdown();
    let c = cmds(&mut n);
    assert_eq!(c, vec![Command::Focus(FocusState::default()), Command::Shutdown]);
}

#[test]
fn pages_follow_new_snapshots() {
    let mut n = hud();
    n.resource_started("hud");
    cmds(&mut n);
    n.set_snapshot(snap(vec![entry("hud", "html/v2.html", false, false)]));
    let c = cmds(&mut n);
    assert_eq!(c[0], Command::Close { view: ViewId::page("hud") });
    assert!(matches!(&c[1], Command::Open { url, .. } if url.ends_with("/html/v2.html")));
    n.set_snapshot(snap(vec![]));
    assert_eq!(cmds(&mut n), vec![Command::Close { view: ViewId::page("hud") }]);
}

#[test]
fn a_lost_session_leaves_no_loading_screen_until_the_player_is_back() {
    for manual in [false, true] {
        let mut n = Nui::new();
        n.set_snapshot(snap(vec![entry("welcome", "index.html", true, manual)]));
        n.set_loading(false);
        if manual {
            n.shutdown_loadscreen();
        }
        n.shutdown();
        cmds(&mut n);
        // Not joined any more: the runtime calls that loading.
        n.set_loading(true);
        assert!(opened(&cmds(&mut n)).is_empty(), "the player plays on while SixM tries to get back");
        n.session_started();
        n.set_loading(true);
        n.set_handover(Handover::default());
        assert_eq!(opened(&cmds(&mut n)), ["welcome (loading screen)"]);
        n.set_loading(false);
        // The first session's own start changes nothing.
        n.shutdown_loadscreen();
        n.session_started();
        n.set_loading(true);
        cmds(&mut n);
        assert!(n.views().is_empty(), "closed for this session");
    }
}

/// Joined, with the server's handover data there.
fn joined(entries: Vec<UiEntry>) -> Nui {
    let mut n = Nui::new();
    n.set_snapshot(snap(entries));
    n.session_started();
    n.set_handover(Handover::default());
    n
}

fn loading_script(c: &[Command]) -> Option<String> {
    c.iter().find_map(|c| if let Command::Open { view, init_script, .. } = c { view.loadscreen.then(|| init_script.clone()) } else { None })
}

#[test]
fn a_loading_screen_opens_with_the_handover_data() {
    let mut n = Nui::new();
    n.set_snapshot(snap(vec![entry("welcome", "index.html", true, true), entry("hud", "hud.html", false, false)]));
    n.loading_progress(0.25);
    n.tick(1_000);
    assert!(opened(&cmds(&mut n)).is_empty(), "the queue's messages show until the player is in");
    assert_eq!(n.loadscreen_ready("welcome"), None);
    assert!(!n.post_loadscreen("any", "0".into()));

    n.session_started();
    n.tick(1_010);
    assert!(opened(&cmds(&mut n)).is_empty(), "the data is on its way");
    assert_eq!(n.loadscreen_ready("welcome"), Some(false), "a script that waits for the page goes on waiting");
    assert_eq!(n.loadscreen_ready("hud"), None);
    assert!(n.post_loadscreen("any", "1".into()), "kept for the page");
    let data = serde_json::json!({ "name": "Ann", "serverAddress": "25.1.2.3:4200" });
    n.set_handover(Handover { data: data.as_object().unwrap().clone(), cursor: vec![] });
    n.resource_started("hud");
    let c = cmds(&mut n);
    assert!(loading_script(&c).unwrap().contains(r#"nuiHandoverData = JSON.parse("{\"name\":\"Ann\",\"serverAddress\":\"25.1.2.3:4200\"}")"#), "{c:?}");
    assert!(c.iter().all(|c| !matches!(c, Command::Open { view, init_script, .. } if !view.loadscreen && init_script.contains("nuiHandoverData"))), "only a loading screen gets it");
    n.on_event(Event::Loaded(ViewId::loadscreen("welcome")));
    let posts: Vec<String> = cmds(&mut n).into_iter().filter_map(|c| if let Command::Post { json, .. } = c { Some(json) } else { None }).collect();
    assert_eq!(posts, [r#"{"eventName":"loadProgress","loadFraction":0.25}"#, "1"], "in order, once the page is there");

    // The same session starting over leaves the page alone.
    n.session_started();
    n.set_handover(Handover::default());
    assert!(cmds(&mut n).is_empty());

    // The next session's page doesn't see this one's data.
    n.shutdown();
    n.set_handover(Handover { data: data.as_object().unwrap().clone(), cursor: vec![] });
    n.session_started();
    n.tick(2_000);
    n.tick(2_000 + HANDOVER_WAIT_MS);
    assert!(!loading_script(&cmds(&mut n)).unwrap().contains("Ann"));
}

#[test]
fn a_loading_screen_opens_without_data_from_an_older_server() {
    let mut n = Nui::new();
    n.set_snapshot(snap(vec![entry("welcome", "index.html", true, false)]));
    n.session_started();
    for t in [5_000, 5_100, 5_000 + HANDOVER_WAIT_MS - 1] {
        n.tick(t);
        assert!(opened(&cmds(&mut n)).is_empty(), "at {t}");
    }
    n.tick(5_000 + HANDOVER_WAIT_MS);
    assert!(loading_script(&cmds(&mut n)).unwrap().contains("nuiHandoverData = JSON.parse(\"{}\")"));

    // A part of the data gives the rest more time.
    let mut slow = Nui::new();
    slow.set_snapshot(snap(vec![entry("welcome", "index.html", true, false)]));
    slow.session_started();
    slow.tick(5_000);
    slow.tick(6_000);
    slow.handover_coming();
    slow.tick(5_000 + HANDOVER_WAIT_MS);
    assert!(opened(&cmds(&mut slow)).is_empty());
    slow.tick(6_000 + HANDOVER_WAIT_MS);
    assert_eq!(opened(&cmds(&mut slow)).len(), 1);

    // Empty data that comes after all changes nothing.
    let mut late = Nui::new();
    late.set_snapshot(snap(vec![entry("welcome", "index.html", true, false)]));
    late.set_server_address(Some("25.1.2.3:4200".into()));
    late.session_started();
    late.tick(0);
    late.tick(HANDOVER_WAIT_MS);
    assert!(loading_script(&cmds(&mut late)).unwrap().contains(r#"{\"serverAddress\":\"25.1.2.3:4200\"}"#));
    n.set_handover(Handover::default());
    assert!(cmds(&mut n).is_empty());

    // Real data opens the page again, since it reads the data as it starts.
    late.set_handover(Handover { data: serde_json::json!({ "name": "Ann" }).as_object().unwrap().clone(), cursor: vec![] });
    let c = cmds(&mut late);
    assert_eq!(c[0], Command::Close { view: ViewId::loadscreen("welcome") });
    assert!(loading_script(&c).unwrap().contains("Ann"));

    // Closed before it could open: it stays closed.
    let mut n = Nui::new();
    n.set_snapshot(snap(vec![entry("welcome", "index.html", true, true)]));
    n.session_started();
    n.shutdown_loadscreen();
    n.set_handover(Handover::default());
    assert!(cmds(&mut n).iter().all(|c| matches!(c, Command::Snapshot(_))));
}

#[test]
fn a_loading_screen_has_the_keyboard_and_a_cursor_if_it_asks() {
    for cursor in [false, true] {
        let mut n = Nui::new();
        n.set_snapshot(snap(vec![entry("welcome", "index.html", true, true), entry("hud", "hud.html", false, false)]));
        n.session_started();
        let with = if cursor { vec!["welcome".to_string()] } else { vec!["other".to_string()] };
        n.set_handover(Handover { cursor: with, ..Default::default() });
        n.on_event(Event::Loaded(ViewId::loadscreen("welcome")));
        assert_eq!(n.focus(), &FocusState::default(), "the game's menus have the keys until the player is in the world");
        n.set_in_world(true);
        let on_screen = FocusState { view: Some(ViewId::loadscreen("welcome")), keyboard: true, cursor, keep_input: false };
        assert_eq!(n.focus(), &on_screen);
        assert!(n.focus().blocks_game_input());
        assert!(!n.is_focused(), "IsNuiFocused is about SetNuiFocus");

        // A page that takes focus is above it, and gives it back.
        n.resource_started("hud");
        n.on_event(Event::Loaded(ViewId::page("hud")));
        n.set_focus("hud", true, true);
        assert_eq!(n.focus().view, Some(ViewId::page("hud")));
        assert!(n.is_focused());
        n.set_focus("hud", false, false);
        assert_eq!(n.focus(), &on_screen);

        // However it goes, the game gets its input back.
        cmds(&mut n);
        if cursor {
            n.shutdown_loadscreen();
        } else {
            n.on_event(Event::Failed { view: ViewId::loadscreen("welcome"), why: "crashed".into() });
        }
        assert_eq!(cmds(&mut n), vec![Command::Close { view: ViewId::loadscreen("welcome") }, Command::Focus(FocusState::default())]);
    }
}

#[test]
fn a_resource_that_starts_while_playing_brings_no_loading_screen() {
    for manual in [false, true] {
        let mut n = joined(vec![entry("welcome", "index.html", true, manual)]);
        n.set_in_world(true);
        n.on_event(Event::Loaded(ViewId::loadscreen("welcome")));
        n.set_loading(false);
        n.tick(1_000);
        // Still joining: the next resource was announced a moment later.
        n.set_loading(true);
        n.tick(1_100);
        assert_eq!(n.views().len(), 1);
        n.set_loading(false);
        n.tick(1_200);
        n.tick(1_200 + LOADED_AFTER_MS);
        assert_eq!(n.views().len(), usize::from(manual), "a manual one waits for its script, however long");
        n.shutdown_loadscreen();
        cmds(&mut n);
        n.set_loading(true);
        n.tick(60_000);
        assert!(cmds(&mut n).is_empty(), "the player keeps the keyboard and mouse");
    }
    // The same when the screen closed by itself, or its resource only starts now.
    let mut n = joined(vec![entry("welcome", "index.html", true, false)]);
    n.set_loading(false);
    n.tick(1_000);
    n.tick(1_000 + LOADED_AFTER_MS);
    n.set_loading(true);
    assert!(n.views().is_empty());
    let mut n = joined(vec![]);
    n.set_loading(false);
    n.tick(1_000);
    n.tick(1_000 + LOADED_AFTER_MS);
    n.set_snapshot(snap(vec![entry("welcome", "index.html", true, true)]));
    assert!(n.views().is_empty());
}

fn card_view() -> ViewId {
    ViewId::page(card::VIEW)
}

fn posts(c: &[Command]) -> Vec<&str> {
    c.iter().filter_map(|c| if let Command::Post { json, .. } = c { Some(json.as_str()) } else { None }).collect()
}

#[test]
fn a_join_card_has_the_keyboard_until_the_join_is_over() {
    let mut n = Nui::new();
    n.tick(1_000);
    n.show_card(1, r#"{"body":[]}"#, "Ours", false);
    let c = cmds(&mut n);
    assert!(matches!(&c[..], [Command::Open { url, .. }] if url == card::URL), "{c:?}");
    n.on_event(Event::Loaded(card_view()));
    let c = cmds(&mut n);
    assert!(posts(&c)[0].contains(r#""id":1"#));
    assert!(matches!(c.last(), Some(Command::Focus(f)) if f.keyboard && f.cursor && f.blocks_game_input()), "{c:?}");
    // The page's requests: only an answer to the card that shows goes on.
    let ask = |n: &mut Nui, name: &str, body: &str| {
        n.on_event(Event::Callback { request: 5, view: card_view(), name: name.into(), body: body.into() });
        let status = cmds(n).iter().find_map(|c| if let Command::Respond { response, .. } = c { Some(response.status) } else { None });
        (status.unwrap(), n.take_card_asks())
    };
    assert_eq!(ask(&mut n, "submit", r#"1 {"a":"b"}"#), (200, vec![card::Ask::Submit { card: 1, json: r#"{"a":"b"}"#.into() }]));
    assert_eq!(ask(&mut n, "submit", r#"2 {"a":"b"}"#), (409, vec![]));
    assert_eq!(ask(&mut n, "unknown", r#"["Media"]"#), (200, vec![]));
    ask(&mut n, "unknown", r#"["More"]"#);
    assert_eq!(n.take_log(), ["the server's card has parts SixM doesn't draw: Media"], "once a card");
    // A server that sends cards all the time gets the newest drawn, a few times a second.
    for i in 2..100 {
        n.show_card(i, "{}", "Ours", false);
    }
    assert!(posts(&cmds(&mut n)).is_empty());
    n.tick(1_300);
    assert!(posts(&cmds(&mut n))[0].contains(r#""id":99"#));
    // Taken away: the game has the keyboard again, and the page stays for the next card.
    n.hide_card();
    let c = cmds(&mut n);
    assert_eq!(posts(&c), [r#"{"type":"hide"}"#]);
    assert!(matches!(c.last(), Some(Command::Focus(f)) if f.view.is_none()));
    assert_eq!(ask(&mut n, "submit", "99 {}"), (409, vec![]));
    n.show_card(100, "{}", "Ours", false);
    n.end_card();
    assert!(cmds(&mut n).iter().any(|c| matches!(c, Command::Close { view } if *view == card_view())));
    assert!(n.views().is_empty() && n.focus().view.is_none());
}

#[test]
fn a_card_that_cannot_be_shown_is_said() {
    let mut n = Nui::new();
    n.show_card(1, "[]", "", false);
    assert!(matches!(&n.take_card_asks()[..], [card::Ask::CantShow(_)]));
    n.show_card(2, "{}", "", false);
    n.on_event(Event::Failed { view: card_view(), why: "crashed".into() });
    assert_eq!(n.take_card_asks(), [card::Ask::CantShow("crashed".into())]);
    assert!(n.focus().view.is_none());
    cmds(&mut n);
    n.show_card(3, "{}", "", false);
    assert_eq!(opened(&cmds(&mut n)).len(), 1, "the next one gets a new page");
    n.on_event(Event::Gone("no browser".into()));
    n.show_card(4, "{}", "", false);
    assert_eq!(n.take_card_asks(), [card::Ask::CantShow("no browser".into()), card::Ask::CantShow("no browser".into())]);
}
