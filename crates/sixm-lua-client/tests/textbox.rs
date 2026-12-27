//! SixM v0.5: the on-screen text box and the language readers against the mock game, from Lua and JavaScript:
//! accepting, cancelling, limits, Unicode, two resources asking at once, and everything that closes the box.

use std::cell::RefCell;
use std::rc::Rc;

use revived_net::proto::resource::{self, FileList};
use revived_net::proto::{Event, PlayerState};
use revived_net::{CloseReason, LinkEvent};
use sixm_lua_client::sixm_nui::{self, Command, Snapshot};
use sixm_lua_client::{ClientScripts, Feature, Limits, MockHost, TextBoxEnd, TextBoxSpec};

/// The documented loop, then what came of it; `status` and `cancel` for the tests to look and act in between.
const LUA: &str = r#"
    AddTextEntry('ask_name', 'Name the ~b~car~s~')
    function ask(title, text, max, kind)
        DisplayOnscreenKeyboard(kind or 1, title, '', text, '', '', '', max)
        CreateThread(function()
            while UpdateOnscreenKeyboard() == 0 do Wait(0) end
            print('ended', UpdateOnscreenKeyboard(), GetOnscreenKeyboardResult())
        end)
    end
    RegisterCommand('ask', function(_, a) ask(a[1] or 'ask_name', a[2] or '', tonumber(a[3] or 30), tonumber(a[4])) end)
    RegisterCommand('status', function() print('status', UpdateOnscreenKeyboard(), GetOnscreenKeyboardResult()) end)
    RegisterCommand('cancel', function() CancelOnscreenKeyboard() end)
    RegisterCommand('force', function() ForceCloseTextInputBox() end)
"#;
const JS: &str = r#"
    AddTextEntry('ask_name', 'Name the ~b~car~s~');
    const show = (what) => console.log([what, UpdateOnscreenKeyboard(), GetOnscreenKeyboardResult() ?? 'nil'].join('\t'));
    RegisterCommand('ask', (_, a) => {
        DisplayOnscreenKeyboard(Number(a[3] ?? 1), a[0] ?? 'ask_name', '', a[1] ?? '', '', '', '', Number(a[2] ?? 30));
        const t = setTick(() => { if (UpdateOnscreenKeyboard() !== 0) { clearTick(t); show('ended'); } });
    });
    RegisterCommand('status', () => show('status'));
    RegisterCommand('cancel', () => CancelOnscreenKeyboard());
    RegisterCommand('force', () => ForceCloseTextInputBox());
"#;
const BOTH: [(&str, &str); 2] = [("c.lua", LUA), ("c.js", JS)];

fn start(c: &mut ClientScripts, name: &str, file: &str, src: &str) {
    let files = vec![(file.to_string(), src.as_bytes().to_vec())];
    let list = FileList::of(&files).encode();
    c.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: name.into(), list: resource::digest(&list), size: list.len() as u32, more: false }));
    for blob in [&list, &files[0].1] {
        for ev in resource::split(blob) {
            c.on_link_event(&LinkEvent::Event(ev));
        }
    }
}

struct Bench {
    c: ClientScripts,
    host: Rc<RefCell<MockHost>>,
    t: u64,
}

impl Bench {
    fn new() -> Self {
        let host = Rc::new(RefCell::new(MockHost { player: Some(PlayerState::default()), ..Default::default() }));
        let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
        c.on_link_event(&LinkEvent::Joined { player_id: 4, players: vec![] });
        Self { c, host, t: 0 }
    }
    fn with(file: &str, src: &str) -> Self {
        let mut b = Self::new();
        start(&mut b.c, "menu", file, src);
        b.log();
        b
    }
    fn run(&mut self) {
        for _ in 0..3 {
            self.t += 10;
            let _ = self.c.tick(self.t);
        }
    }
    fn log(&mut self) -> Vec<String> {
        self.run();
        self.c.take_log()
    }
    fn cmd(&mut self, line: &str) {
        assert!(self.c.run_command(line), "{line}");
        self.run();
    }
    fn spec(&self) -> Option<TextBoxSpec> {
        self.host.borrow().text_box.clone()
    }
    fn end(&mut self, end: TextBoxEnd) -> Vec<String> {
        self.host.borrow_mut().text_box_end = Some(end);
        self.log()
    }
}

#[test]
fn the_player_accepts_or_cancels() {
    for (file, src) in BOTH {
        let mut b = Bench::with(file, src);
        b.cmd("status");
        assert_eq!(b.log(), ["[menu] status\t-1\tnil"], "{file}: never asked");
        b.cmd("ask ask_name Comet");
        assert_eq!(b.spec(), Some(TextBoxSpec { title: "Name the car".into(), text: "Comet".into(), max: 30, password: false }), "{file}");
        assert!(b.c.text_box_open());
        b.cmd("status");
        assert_eq!(b.log(), ["[menu] status\t0\tnil"]);
        assert_eq!(b.end(TextBoxEnd::Accepted("Señor 日本 😀".into())), ["[menu] ended\t1\tSeñor 日本 😀"], "{file}");
        assert!(b.spec().is_none() && !b.c.text_box_open());
        b.cmd("status");
        assert_eq!(b.log(), ["[menu] status\t1\tSeñor 日本 😀"], "stays until the next box");

        b.cmd("ask");
        b.cmd("status");
        assert_eq!(b.log(), ["[menu] status\t0\tnil"], "a new box forgets the last text");
        assert_eq!(b.end(TextBoxEnd::Cancelled(String::new())), ["[menu] ended\t2\tnil"]);
        // An empty answer is an answer.
        b.cmd("ask");
        assert_eq!(b.end(TextBoxEnd::Accepted(String::new())), ["[menu] ended\t1\t"]);
        for how in ["cancel", "force"] {
            b.cmd("ask");
            b.cmd(how);
            assert_eq!(b.log(), ["[menu] ended\t2\tnil"], "{file} {how}");
            assert!(b.spec().is_none());
        }
    }
}

#[test]
fn limits_titles_and_passwords() {
    for (file, src) in BOTH {
        let mut b = Bench::with(file, src);
        // The default text is cut too, and never inside a character; a host that lets more through is cut again.
        b.cmd("ask Plate 日本😀 3 2");
        assert_eq!(b.spec(), Some(TextBoxSpec { title: "Plate".into(), text: "日本".into(), max: 3, password: true }), "{file}");
        assert_eq!(b.end(TextBoxEnd::Accepted("a\nb😀c".into())), ["[menu] ended\t1\tab"], "{file}: one line, at most three");
        for (asked, max) in [("0", 256), ("-4", 256), ("9999", 256), ("1", 1)] {
            b.cmd(&format!("ask FMMC_KEY_TIP8 x {asked}"));
            let s = b.spec().unwrap();
            assert_eq!((s.max, s.title.as_str()), (max, "Enter text"), "GTA V's own labels aren't in this game");
            b.cmd("cancel");
        }
    }
    let mut b = Bench::with("c.lua", "DisplayOnscreenKeyboardWithLongerInitialString(1, 'x', '', 'a', 'b', nil, 'c', 'd', '', '', 'e', 900)");
    let s = b.spec().unwrap();
    assert_eq!((s.text.as_str(), s.max), ("abcde", 500));
    assert!(b.log().is_empty());
}

#[test]
fn one_box_at_a_time_and_text_only_for_who_asked() {
    for (file, src) in BOTH {
        let mut b = Bench::with(file, src);
        // Another resource, in the other language, with commands of its own.
        let (other, code) = if file == "c.lua" { BOTH[1] } else { BOTH[0] };
        let code = ["ask", "status", "cancel", "force"].iter().fold(code.to_string(), |s, n| s.replace(&format!("RegisterCommand('{n}'"), &format!("RegisterCommand('{n}2'")));
        start(&mut b.c, "shop", other, &code);
        b.log();
        b.cmd("ask First");
        b.cmd("ask2 Second");
        assert_eq!(b.spec().unwrap().title, "First", "{file}");
        let log = b.log();
        assert_eq!(log[1..], ["[shop] ended\t3\tnil"], "{log:?}");
        assert!(log[0].contains("menu's text box is open"), "{log:?}");
        b.cmd("cancel2");
        b.cmd("ask Again");
        assert_eq!(b.spec().unwrap().title, "First", "neither the other resource nor a second ask touches it");
        let ended = b.end(TextBoxEnd::Accepted("secret".into()));
        assert!(!ended.is_empty() && ended.iter().all(|l| l == "[menu] ended\t1\tsecret"), "{ended:?}");
        b.cmd("status2");
        assert_eq!(b.log(), ["[shop] status\t3\tnil"]);
        b.cmd("ask2 Second");
        assert_eq!(b.end(TextBoxEnd::Accepted("mine".into())), ["[shop] ended\t1\tmine"]);
        b.cmd("status");
        assert_eq!(b.log(), ["[menu] status\t1\tsecret"]);
    }
}

#[test]
fn pause_alt_tab_and_a_page_with_focus_close_the_box() {
    for (file, src) in BOTH {
        let mut b = Bench::with(file, src);
        b.cmd("ask");
        b.host.borrow_mut().paused = true;
        assert_eq!(b.log(), ["[menu] text box closed: the pause menu opened", "[menu] ended\t2\tnil"], "{file}");
        assert!(b.spec().is_none());
        b.host.borrow_mut().paused = false;

        b.cmd("ask");
        assert_eq!(b.end(TextBoxEnd::Cancelled("the player left the game's window".into())).len(), 2);
        assert!(b.spec().is_none());

        let mut snap = Snapshot::default();
        snap.files.entry("page".into()).or_default().insert("ui/index.html".into(), "/cache/page".into());
        snap.ui.entries.push(sixm_assets::UiEntry { resource: "page".into(), source: sixm_assets::PageSource::File("ui/index.html".into()), loadscreen: false, manual_shutdown: false });
        b.c.nui_snapshot(snap);
        start(&mut b.c, "page", "p.lua", "RegisterCommand('focus', function(_, a) SetNuiFocus(a[1] == 'on', false) SetNuiFocusKeepInput(a[2] == 'keep') end)");
        for cmd in b.c.nui_commands() {
            if let Command::Open { view, .. } = cmd {
                b.c.nui_event(sixm_nui::Event::Loaded(view));
            }
        }
        b.log();
        b.cmd("ask");
        b.cmd("focus on");
        assert_eq!(b.log(), ["[menu] text box closed: a page took the keyboard", "[menu] ended\t2\tnil"], "{file}");
        b.cmd("ask");
        let log = b.log();
        assert!(log[0].contains("a page has the keyboard") && log[1] == "[menu] ended\t3\tnil", "{log:?}");
        b.cmd("focus on keep");
        b.cmd("ask");
        assert!(b.spec().is_some(), "a page that leaves the keys to the game is no obstacle");
    }
}

#[test]
fn stopping_and_disconnecting_close_the_box_and_drop_the_text() {
    for (file, src) in BOTH {
        let mut b = Bench::with(file, src);
        b.cmd("ask");
        b.cmd("status");
        b.host.borrow_mut().text_box_end = Some(TextBoxEnd::Accepted("too late".into()));
        b.c.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: "menu".into() }));
        assert!(b.spec().is_none() && !b.c.text_box_open());
        assert_eq!(b.host.borrow().text_boxes_closed, 1);
        start(&mut b.c, "menu", file, src);
        b.log();
        b.cmd("status");
        assert_eq!(b.log(), ["[menu] status\t-1\tnil"], "{file}");
        b.cmd("ask");
        assert!(b.spec().is_some());
        b.c.on_link_event(&LinkEvent::Closed(CloseReason::Silent));
        assert!(b.spec().is_none() && !b.c.text_box_open(), "{file}");
    }
}

#[test]
fn keys_typed_into_the_box_run_no_commands_and_a_game_without_boxes_says_so() {
    let mut b = Bench::with("c.lua", &format!("{LUA} RegisterCommand('horn', function() print('honk') end) RegisterKeyMapping('horn', 'Horn', 'keyboard', 'H')"));
    b.cmd("ask");
    b.host.borrow_mut().held.insert("KEYBOARD:H".into());
    assert!(b.log().is_empty());
    b.host.borrow_mut().held.clear();
    b.cmd("cancel");
    b.log();
    b.host.borrow_mut().held.insert("KEYBOARD:H".into());
    assert_eq!(b.log(), ["[menu] honk"]);

    b.host.borrow_mut().off.insert(Feature::TextInput, "no windows here".into());
    b.cmd("ask");
    let log = b.log();
    assert!(log[0].contains("no windows here") && log[1] == "[menu] ended\t3\tnil", "{log:?}");
}

#[test]
fn scripts_read_the_games_language_or_the_systems() {
    for (file, src) in [
        ("c.lua", "RegisterCommand('lang', function() print(GetCurrentLanguage(), LocalizationGetSystemLanguage()) end)"),
        ("c.js", "RegisterCommand('lang', () => console.log(GetCurrentLanguage() + '\\t' + LocalizationGetSystemLanguage()))"),
    ] {
        let mut b = Bench::with(file, src);
        b.host.borrow_mut().system_language = 11;
        b.cmd("lang");
        b.host.borrow_mut().language = Some(4);
        b.cmd("lang");
        assert_eq!(b.log(), ["[menu] 11\t11", "[menu] 4\t11"], "{file}");
    }
}

#[test]
fn the_localization_resource_speaks_the_players_language_or_english() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../resources/localization");
    let files: Vec<(String, Vec<u8>)> = ["shared.lua", "client.lua"].iter().map(|f| (f.to_string(), std::fs::read(dir.join(f)).unwrap())).collect();
    let list = FileList::of(&files).encode();
    let mut b = Bench::new();
    b.c.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: "localization".into(), list: resource::digest(&list), size: list.len() as u32, more: false }));
    for blob in [&list, &files[0].1, &files[1].1] {
        for ev in resource::split(blob) {
            b.c.on_link_event(&LinkEvent::Event(ev));
        }
    }
    start(&mut b.c, "lua", "c.lua", "RegisterCommand('say', function() local l = exports.localization print(l:language(), l:translate('welcome'), l:translate('help'), l:translate('nope', 'x')) end)");
    start(&mut b.c, "js", "c.js", "RegisterCommand('say2', () => { const l = exports.localization; console.log([l.language(), l.translate('welcome'), l.translate('help'), l.translate('nope', 'x')].join('\t')); })");
    b.log();
    b.cmd("say");
    assert_eq!(b.log(), ["[lua] en-us\twelcome\thelp\tx"], "before the player's files are there");
    let locales = ["en", "es", "es-mx"].iter().map(|l| (format!("locales/{l}.json"), dir.join(format!("locales/{l}.json")))).collect();
    b.c.engine().set_file_source("localization", Some(sixm_lua_client::FileSource::Files(locales)));
    b.t += 1000;
    b.run();
    for (number, line) in [
        (11, "es-mx\tQué gusto verte en SixM\tPídele ayuda al anfitrión\tx"),
        (4, "es-es\tBienvenido a SixM\tPídele ayuda al anfitrión\tx"),
        (1, "fr-fr\tWelcome to SixM\tAsk the host for help\tx"),
        (99, "en-us\tWelcome to SixM\tAsk the host for help\tx"),
    ] {
        b.host.borrow_mut().language = Some(number);
        b.cmd("say");
        b.cmd("say2");
        assert_eq!(b.log(), [format!("[lua] {line}"), format!("[js] {line}")]);
    }
}
