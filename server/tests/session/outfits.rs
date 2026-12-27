//! SixM v0.4 (protocol 35): outfits from server scripts, from the script to the (mock) games of the player and of
//! everyone who sees it, over the encoded wire at 20% loss with reordering. One machine, no GTA VI: not verified play.

use super::*;
use std::cell::RefCell;
use std::rc::Rc;

use revived_net::proto::outfit::{dressed, Item};
use revived_net::proto::{flags, PlayerOrder};
use revived_server::config::perms::{Perms, RolesConfig};
use revived_server::console::{Console, Source};
use revived_server::scripting::Scripting;
use sixm_lua::LuaRuntime;
use sixm_lua_client::{ClientScripts, EntityKind, Feature, MockHost, LOCAL_PED};
use sixm_resources::Manager;

const OWN: [Item; 2] = [[1, 1], [2, 1]];
const COP: [Item; 3] = [[10, 1], [11, 1], [12, 1]];
const MEDIC: [Item; 2] = [[20, 1], [21, 1]];
const OTHER_MODEL: u32 = 0xC09;

struct Game {
    c: ClientScripts,
    host: Rc<RefCell<MockHost>>,
    read: usize,
    /// What it reported last and when, and whether it reports at all.
    said: (Vec<Item>, u64),
    honest: bool,
}

impl Game {
    fn new() -> Self {
        let mut m = MockHost { player: Some(PlayerState { health: 200, model: 7, ..Default::default() }), dress_frames: 5, ..Default::default() };
        m.models.insert(u64::from(OTHER_MODEL), EntityKind::Ped);
        m.outfits.insert(LOCAL_PED, OWN.to_vec());
        let host = Rc::new(RefCell::new(m));
        Game { c: ClientScripts::new(Default::default(), Box::new(host.clone()), None), host, read: 0, said: (vec![], 0), honest: true }
    }

    fn wears(&self) -> Vec<Item> {
        self.host.borrow().outfits[&LOCAL_PED].clone()
    }

    fn respawn(&self) {
        let mut h = self.host.borrow_mut();
        h.body_id += 1;
        h.outfits.insert(LOCAL_PED, OWN.to_vec());
    }
}

struct Field {
    w: World,
    games: Vec<Game>,
    scripts: Option<(Console<LuaRuntime>, Scripting)>,
    log: Vec<String>,
}

impl Field {
    fn new(n: usize) -> Self {
        let mut w = World::new(Config::default());
        w.loss = 0.2;
        w.reorder = true;
        let mut f = Field { w, games: vec![], scripts: None, log: vec![] };
        f.start(n);
        f
    }

    fn start(&mut self, n: usize) {
        (0..n).for_each(|_| self.join());
        self.run(100);
    }

    /// The same with server scripts, each a resource of its own.
    fn scripted(n: usize, scripts: &[(&str, &str)]) -> Self {
        let dir = std::env::temp_dir().join(format!("sixm-outfits-{}-{}", std::process::id(), scripts[0].0));
        let root = dir.join("resources");
        for (name, src) in scripts {
            std::fs::create_dir_all(root.join(name)).unwrap();
            std::fs::write(root.join(name).join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n").unwrap();
            std::fs::write(root.join(name).join("server.lua"), src).unwrap();
        }
        let mut f = Field::new(0);
        let m = Manager::new(&root, LuaRuntime::new(&root, Default::default()));
        let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), dir.clone());
        let s = Scripting::attach(&mut f.w.server);
        for (name, _) in scripts {
            assert_eq!(console.run(Source::Console, &format!("ensure {name}")), [format!("started {name}")]);
        }
        let _ = std::fs::remove_dir_all(dir);
        f.scripts = Some((console, s));
        f.start(n);
        f
    }

    fn join(&mut self) {
        self.w.add(cfg(&format!("P{}", self.games.len()), ""));
        self.games.push(Game::new());
    }

    fn cmd(&mut self, line: &str) {
        let (console, _) = self.scripts.as_mut().unwrap();
        self.log.extend(console.run(Source::Console, line));
        self.run(3);
    }

    fn id(&self, ci: usize) -> u8 {
        id_of(&self.w.clients[ci])
    }

    fn step(&mut self) {
        let now = self.w.now / 1000;
        for (g, c) in self.games.iter_mut().zip(&mut self.w.clients) {
            for e in &c.events[g.read..] {
                g.c.on_link_event(e);
            }
            g.read = c.events.len();
            for ev in g.c.tick(now) {
                c.link.send_event(ev);
            }
            c.link.orders_done(g.c.orders_done());
            // As the game client reports: on a change, and every ten seconds.
            let worn = g.wears();
            if c.link.player_id().is_some() && g.honest && (worn != g.said.0 || now - g.said.1 >= 10_000) {
                g.said = (worn.clone(), now);
                c.link.send_event(Event::Outfit { id: 0, items: worn });
            }
        }
        let states: Vec<PlayerState> = self.games.iter().map(|g| g.host.borrow().player.unwrap()).collect();
        self.w.step(|ci, _| Some(states[ci]));
        let log = std::mem::take(&mut self.w.server.log);
        if let Some((console, s)) = &mut self.scripts {
            log.iter().for_each(|l| s.player_event(console, l));
            self.log.extend(s.pump(console, &mut self.w.server, Some(self.w.now / 1000)));
        }
        self.log.extend(log.into_iter().filter_map(|l| match l {
            revived_server::LogLine::Order { text } => Some(text),
            _ => None,
        }));
    }

    fn run(&mut self, steps: usize) {
        for _ in 0..steps {
            self.step();
        }
    }

    fn dress(&mut self, ci: usize, items: Option<&[Item]>) {
        let id = self.id(ci);
        assert!(self.w.server.dress_player(id, items.map(<[Item]>::to_vec), "job", self.w.now));
    }

    /// Every outfit of player `of` that player `ci`'s game heard of, in order.
    fn heard(&self, ci: usize, of: usize) -> Vec<Vec<Item>> {
        let of = self.id(of);
        self.w.clients[ci]
            .events
            .iter()
            .filter_map(|e| match e {
                LinkEvent::Event(Event::Outfit { id, items }) if *id == of => Some(items.clone()),
                _ => None,
            })
            .collect()
    }

    fn sees(&self, ci: usize, of: usize) -> Vec<Item> {
        self.heard(ci, of).pop().unwrap_or_default()
    }

    fn forget(&mut self) {
        for (g, c) in self.games.iter_mut().zip(&mut self.w.clients) {
            c.events.clear();
            g.read = 0;
        }
    }

    fn held(&self, ci: usize) -> Option<&[Item]> {
        self.w.server.player_outfit(self.id(ci)).1
    }
}

#[test]
fn an_outfit_reaches_the_player_and_everyone_who_sees_it() {
    let mut f = Field::new(2);
    assert_eq!(f.sees(1, 0), OWN);
    f.dress(0, Some(&COP));
    f.run(60);
    assert_eq!((f.games[0].wears(), f.sees(1, 0), f.games[1].wears()), (COP.to_vec(), COP.to_vec(), OWN.to_vec()));
    assert!(f.log.is_empty(), "{:?}", f.log);
    f.dress(0, None);
    f.run(60);
    assert_eq!((f.games[0].wears(), f.sees(1, 0), f.held(0)), (OWN.to_vec(), OWN.to_vec(), None));
}

#[test]
fn a_late_joiner_gets_it_also_from_a_game_that_never_reports() {
    let mut f = Field::new(1);
    f.games[0].honest = false;
    f.dress(0, Some(&COP));
    f.run(20);
    f.join();
    f.run(100);
    assert_eq!(f.sees(1, 0), COP);
    assert!(f.heard(1, 0).iter().all(|o| *o == COP), "never the clothes under it: {:?}", f.heard(1, 0));
}

#[test]
fn a_bucket_move_takes_it_along_at_once() {
    let mut f = Field::new(3);
    let (id, other) = (f.id(0), f.id(2));
    assert!(f.w.server.set_player_bucket(other, 5, f.w.now));
    f.run(60);
    f.dress(0, Some(&COP));
    f.run(60);
    assert!(f.sees(2, 0) != COP, "another world");
    f.forget();
    assert!(f.w.server.set_player_bucket(id, 5, f.w.now));
    f.run(40); // two seconds, not the ten until its game would say it again
    assert_eq!((f.sees(2, 0), f.sees(0, 2)), (COP.to_vec(), OWN.to_vec()));
    assert!(f.heard(1, 0).is_empty());
    assert_eq!((f.games[0].wears(), f.held(0)), (COP.to_vec(), Some(&COP[..])));
    // And a change there is seen there only.
    f.dress(0, Some(&MEDIC));
    f.run(60);
    assert_eq!((f.sees(2, 0), f.heard(1, 0).len(), f.games[0].wears()), (MEDIC.to_vec(), 0, MEDIC.to_vec()));
}

#[test]
fn it_is_back_after_a_death_and_another_model() {
    let mut f = Field::new(2);
    f.dress(0, Some(&COP));
    f.run(60);
    f.forget();
    f.games[0].host.borrow_mut().player.as_mut().unwrap().set(flags::DEAD, true);
    f.run(20);
    f.games[0].respawn();
    f.games[0].host.borrow_mut().player.as_mut().unwrap().set(flags::DEAD, false);
    f.run(60);
    assert_eq!(f.games[0].wears(), COP);
    let id = f.id(0);
    assert!(f.w.server.order_player(id, PlayerOrder::Model { model: OTHER_MODEL }, "job", f.w.now));
    f.run(40);
    assert_eq!(f.games[0].host.borrow().player.unwrap().model, OTHER_MODEL);
    f.games[0].respawn();
    f.run(60);
    assert_eq!(f.games[0].wears(), COP);
    assert!(f.heard(1, 0).iter().all(|o| *o == COP), "the others never saw it without: {:?}", f.heard(1, 0));
}

#[test]
fn a_restarted_or_reconnected_game_wears_it_again() {
    for restarted in [false, true] {
        let mut f = Field::new(2);
        f.dress(0, Some(&COP));
        f.run(60);
        f.w.clients[0].link = ClientLink::new(cfg("P0", ""));
        f.w.clients[0].events.clear();
        f.games[0].read = 0;
        if restarted {
            f.games[0] = Game::new();
        } else {
            f.games[0].c.on_link_event(&LinkEvent::Closed(CloseReason::Silent));
        }
        f.run(250);
        assert_eq!((f.games[0].wears(), f.sees(1, 0), f.held(0)), (COP.to_vec(), COP.to_vec(), Some(&COP[..])), "restarted: {restarted}");
    }
}

#[test]
fn items_the_game_does_not_have_come_off_for_everyone() {
    let mut f = Field::new(2);
    f.games[0].host.borrow_mut().item_types = [1, 2, 10, 11].into();
    f.dress(0, Some(&COP));
    f.run(80);
    assert_eq!((f.games[0].wears(), f.sees(1, 0), f.held(0)), (COP[..2].to_vec(), COP[..2].to_vec(), Some(&COP[..2])));
    assert_eq!(f.log, ["[job] outfit for player #1 (P0): its game doesn't take item 0x0000000c; the rest was put on"]);
    // Nothing of this one: the player is seen in what it wears.
    f.dress(0, Some(&MEDIC));
    f.run(80);
    assert_eq!((f.held(0), f.sees(1, 0) == f.games[0].wears()), (None, true), "{:?} {:?}", f.sees(1, 0), f.games[0].wears());
    assert!(f.log[1].ends_with("doesn't take item 0x00000014, 0x00000015; nothing of the outfit is left"), "{:?}", f.log);
}

#[test]
fn a_game_that_cannot_dress_ends_the_hold() {
    let mut f = Field::new(2);
    f.games[0].host.borrow_mut().off.insert(Feature::Clothes, "wrong build".into());
    f.dress(0, Some(&COP));
    f.run(60);
    assert_eq!((f.held(0), f.sees(1, 0)), (None, OWN.to_vec()));
    assert_eq!(f.log, ["[job] outfit for player #1 (P0): wrong build"]);
    for _ in 0..40 {
        f.dress(0, Some(&COP));
        assert_eq!(f.held(0), None);
        f.step();
    }
    assert!((2..8).contains(&f.log.len()), "{:?}", f.log);
}

#[test]
fn forged_answers_and_outfits_change_nothing() {
    let mut f = Field::new(2);
    f.dress(0, Some(&COP));
    f.run(60);
    let forge = |f: &mut Field, ci: usize, ev: Event| f.w.clients[ci].link.send_event(ev);
    // A second answer, one for another revision, one from another player, items never asked for, a client's order.
    for rev in [0, 1, 2, 900] {
        for why in [dressed::WORN, dressed::FAILED, 77] {
            forge(&mut f, 0, Event::Dressed { rev, why, refused: vec![10, 99], text: "x\n[admin] forged".into() });
            forge(&mut f, 1, Event::Dressed { rev, why, refused: vec![10], text: String::new() });
        }
    }
    forge(&mut f, 1, Event::Dress { rev: 5, items: Some(MEDIC.to_vec()) });
    forge(&mut f, 1, Event::Outfit { id: 1, items: MEDIC.to_vec() });
    f.games[0].honest = false;
    f.run(20);
    forge(&mut f, 0, Event::Outfit { id: 0, items: vec![[666, 1]; 64] });
    f.run(60);
    assert_eq!((f.held(0), f.sees(1, 0), f.held(1)), (Some(&COP[..]), COP.to_vec(), None));
    assert!(f.log.is_empty(), "{:?}", f.log);
    // What a script may not ask for either.
    let id = f.id(0);
    for bad in [vec![], vec![[0, 1]], vec![[revived_net::proto::outfit::EXT, 1]], (1..=65).map(|i| [i, 1]).collect()] {
        assert!(!f.w.server.dress_player(id, Some(bad), "job", f.w.now));
    }
    assert!(!f.w.server.dress_player(200, Some(COP.to_vec()), "job", f.w.now));
    // An answer in time, with line breaks: one line in the log, without them.
    f.games[0].host.borrow_mut().dress_frames = 1_000;
    f.dress(0, Some(&MEDIC));
    f.run(20);
    forge(&mut f, 0, Event::Dressed { rev: 2, why: dressed::FAILED, refused: vec![], text: "x\n[admin] forged".into() });
    f.run(20);
    assert_eq!((f.log.len(), f.held(0)), (1, None), "{:?}", f.log);
    assert!(!f.log[0].contains('\n'));
}

#[test]
fn a_flood_of_changes_is_thinned_out_and_ends_with_the_last() {
    let mut f = Field::new(2);
    f.forget();
    for i in 0..100u32 {
        f.dress(0, Some(&[[100 + i, 1]]));
        // And its game reports as often as it can.
        f.w.clients[0].link.send_event(Event::Outfit { id: 0, items: vec![[500 + i, 1]] });
        f.step();
    }
    let told = f.w.clients[0].events.iter().filter(|e| matches!(e, LinkEvent::Event(Event::Dress { .. }))).count();
    assert!(told <= 21 && f.heard(1, 0).len() <= 14, "5 s: {told} to the player, {} to the other", f.heard(1, 0).len());
    f.run(80);
    assert_eq!((f.games[0].wears(), f.sees(1, 0)), (vec![[199, 1]], vec![[199, 1]]));
    // A modified game's own reports alone, too.
    f.dress(0, None);
    f.run(40);
    f.games[0].honest = false;
    f.forget();
    for i in 0..100u32 {
        f.w.clients[0].link.send_event(Event::Outfit { id: 0, items: vec![[500 + i, 1]] });
        f.step();
    }
    assert!(f.heard(1, 0).len() <= 14);
    f.run(40);
    assert_eq!(f.sees(1, 0), [[599, 1]]);
}

#[test]
fn two_scripts_dress_one_player() {
    const WARDROBE: &str = r#"
        SixM.RegisterClothing({
            { component = 11, drawable = 5, items = { { item = 50, variant = 1 } } },
            { component = 11, drawable = 6, items = { { item = 51, variant = 1 } } },
            { prop = 0, drawable = 3, items = { { item = 60, variant = 1 } } },
        })
        RegisterCommand('top', function(_, a) SetPedComponentVariation(GetPlayerPed(1), 11, tonumber(a[1]), 0, 0) end)
        RegisterCommand('save', function() print('saved', json.encode(SixM.GetPlayerOutfit(1))) end)
        RegisterCommand('plain', function() SetPedDefaultComponentVariation(GetPlayerPed(1)) end)
    "#;
    const HATS: &str = r#"
        RegisterCommand('both', function()
            ExecuteCommand('top 5')
            SetPedPropIndex(GetPlayerPed(1), 0, 3, 0, true)
        end)
        RegisterCommand('bare', function() ClearPedProp(GetPlayerPed(1), 0) end)
        RegisterCommand('uniform', function()
            print('set', SixM.SetPlayerOutfit(1, { { item = 10, variant = 1 } }), SixM.SetPlayerOutfit(99, { { item = 10 } }))
            print('now', #SixM.GetPlayerOutfit(1), select(2, SixM.GetPlayerOutfit(1)))
            print('nobody', SixM.GetPlayerOutfit(99))
            print(pcall(SixM.SetPlayerOutfit, 1, {}))
        end)
        RegisterCommand('back', function() print('reset', SixM.ResetPlayerOutfit(1), SixM.ResetPlayerOutfit(99)) end)
    "#;
    let mut f = Field::scripted(2, &[("wardrobe", WARDROBE), ("hats", HATS)]);
    f.cmd("both");
    f.run(60);
    let all = [OWN[0], OWN[1], [60, 1], [50, 1]]; // a command runs after the one that called it
    assert_eq!((f.games[0].wears(), f.sees(1, 0)), (all.to_vec(), all.to_vec()), "{:?}", f.log);
    f.cmd("top 6");
    f.cmd("top 7");
    f.cmd("top 7");
    f.cmd("bare");
    f.cmd("save");
    f.run(60);
    assert_eq!(f.sees(1, 0), [OWN[0], OWN[1], [51, 1]]);
    let log = f.log.join("\n");
    assert_eq!(log.matches("[wardrobe] SetPedComponentVariation: no clothing entry for component 11, drawable 7, texture 0").count(), 1, "{log}");
    assert!(log.contains("[wardrobe] saved\t[{"), "{log}");
    f.log.clear();
    f.cmd("uniform");
    f.cmd("back");
    f.run(60);
    assert_eq!((f.games[0].wears(), f.sees(1, 0)), (OWN.to_vec(), OWN.to_vec()));
    let log = f.log.join("\n").replace('\t', " ");
    for want in ["set true false", "now 1 true", "nobody nil false", "the outfit has no items", "reset true false"] {
        assert!(log.contains(want), "{want}: {log}");
    }
    f.cmd("top 5");
    f.run(40);
    f.cmd("plain");
    f.run(60);
    assert_eq!((f.held(0), f.sees(1, 0)), (None, OWN.to_vec()));
    // An outfit outlives the resource that put it on, as clothes do in FiveM; its entries don't.
    f.cmd("top 5");
    f.cmd("stop wardrobe");
    f.run(40);
    assert_eq!(f.sees(1, 0).last(), Some(&[50, 1]));
}
