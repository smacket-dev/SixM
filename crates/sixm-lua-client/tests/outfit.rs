//! SixM v0.4 (protocol 35): dressing peds against the mock game: client scripts' outfits, the server's over them, new
//! bodies and models, items the game doesn't have, and FiveM's names through an owner's entries.

use std::cell::RefCell;
use std::rc::Rc;

use revived_net::proto::outfit::{dressed, Item};
use revived_net::proto::resource::{self, FileList};
use revived_net::proto::{flags, Event, PlayerState};
use revived_net::{CloseReason, LinkEvent};
use sixm_lua_client::{remote_ped, ClientScripts, EntityKind, Feature, Limits, MockHost, LOCAL_PED};

const DOG: u64 = 0x5555_6666_7777_8888;
const OWN: [Item; 2] = [[1, 1], [2, 1]];
const COP: [Item; 2] = [[10, 1], [11, 1]];

struct Game {
    c: ClientScripts,
    host: Rc<RefCell<MockHost>>,
    now: u64,
    scripts: u32,
    answers: Vec<(u16, u8, Vec<u32>, String)>,
}

impl Game {
    fn new() -> Self {
        let mut m = MockHost { player: Some(PlayerState { health: 200, model: 7, ..Default::default() }), ..Default::default() };
        m.models.insert(DOG, EntityKind::Ped);
        m.loaded.insert(DOG);
        m.outfits.insert(LOCAL_PED, OWN.to_vec());
        let host = Rc::new(RefCell::new(m));
        let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
        c.on_link_event(&LinkEvent::Joined { player_id: 1, players: vec![(2, "Kim".into())] });
        Game { c, host, now: 0, scripts: 0, answers: vec![] }
    }

    fn run(&mut self, ms: u64) {
        for _ in 0..ms / 50 {
            self.now += 50;
            for ev in self.c.tick(self.now) {
                if let Event::Dressed { rev, why, refused, text } = ev {
                    self.answers.push((rev, why, refused, text));
                }
            }
        }
    }

    /// Runs a script as a resource of its own and returns what everything logged.
    fn script(&mut self, src: &str) -> Vec<String> {
        self.scripts += 1;
        self.resource(&format!("s{}", self.scripts), src)
    }

    fn resource(&mut self, name: &str, src: &str) -> Vec<String> {
        let files = vec![("client.lua".to_string(), src.as_bytes().to_vec())];
        let list = FileList::of(&files).encode();
        self.c.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: name.into(), list: resource::digest(&list), size: list.len() as u32, more: false }));
        for blob in [&list, &files[0].1] {
            for ev in resource::split(blob) {
                self.c.on_link_event(&LinkEvent::Event(ev));
            }
        }
        self.run(1_000);
        self.log()
    }

    fn log(&mut self) -> Vec<String> {
        self.c.take_log().into_iter().map(|l| l.replace('\t', " ")).collect()
    }

    fn server(&mut self, rev: u16, items: Option<&[Item]>) {
        self.c.on_link_event(&LinkEvent::Event(Event::Dress { rev, items: items.map(<[Item]>::to_vec) }));
    }

    fn wears(&self) -> Vec<Item> {
        self.host.borrow().outfits[&LOCAL_PED].clone()
    }

    fn respawn(&mut self) {
        let mut h = self.host.borrow_mut();
        h.body_id += 1;
        h.outfits.insert(LOCAL_PED, OWN.to_vec());
    }
}

fn has(log: &[String], what: &str) -> usize {
    log.iter().filter(|l| l.contains(what)).count()
}

#[test]
fn a_script_dresses_the_player_and_undoes_it() {
    let mut g = Game::new();
    let log = g.script(
        r#"
        local ped = PlayerPedId()
        local own = SixM.GetPedOutfit(ped)
        print('own', #own, own[1].item, own[1].variant)
        print('set', SixM.SetPedOutfit(ped, { { item = 10, variant = 1 }, { item = 11, variant = 1 } }))
        print('add', SixM.AddPedOutfitItem(ped, 12, 3), SixM.AddPedOutfitItem(ped, 11, 2), SixM.RemovePedOutfitItem(ped, 10))
        print('now', json.encode(SixM.GetPedOutfit(ped)))
        print('gone', SixM.RemovePedOutfitItem(ped, 99))
    "#,
    );
    for want in ["own 2 1 1", "set true", "add true true true", "gone false"] {
        assert_eq!(has(&log, want), 1, "{want}: {log:#?}");
    }
    assert_eq!(g.wears(), [[11, 2], [12, 3]]);
    assert_eq!(g.host.borrow().dresses.len(), 1, "changes of one frame go on together");
    g.respawn();
    g.run(500);
    assert_eq!(g.wears(), [[11, 2], [12, 3]], "a new body is dressed again");
    g.script("SixM.ResetPedOutfit(PlayerPedId())");
    assert_eq!(g.wears(), OWN);
    g.respawn();
    g.run(500);
    assert_eq!(g.host.borrow().dresses.len(), 3, "nothing is put on any more");
}

#[test]
fn malformed_and_oversized_outfits_are_errors() {
    let mut g = Game::new();
    let log = g.script(
        r#"
        local ped = PlayerPedId()
        local long = {}
        for i = 1, 65 do long[i] = { item = i } end
        for _, bad in ipairs({ long, {}, { 5 }, { { item = 0 } } }) do print(pcall(SixM.SetPedOutfit, ped, bad)) end
        long[65] = nil
        print('full', SixM.SetPedOutfit(ped, long), SixM.AddPedOutfitItem(ped, 100), SixM.AddPedOutfitItem(ped, 64, 5))
        print('nobody', SixM.SetPedOutfit(12345, long), SixM.GetPedOutfit(12345))
    "#,
    );
    for want in ["at most 64 fit", "the outfit has no items", "item 1 must be a table", "other than 0", "full true false true", "nobody false nil"] {
        assert_eq!(has(&log, want), 1, "{want}: {log:#?}");
    }
    assert_eq!(g.wears().len(), 64);
}

#[test]
fn items_the_game_does_not_have_are_left_out_and_logged() {
    let mut g = Game::new();
    g.host.borrow_mut().item_types = [1, 2, 10].into();
    let set = "SixM.SetPedOutfit(PlayerPedId(), { { item = 10, variant = 1 }, { item = 11 } })";
    let log = g.resource("shop", &format!("{set} CreateThread(function() Wait(600) {set} end)"));
    assert_eq!(has(&log, "[shop] outfit: this game doesn't take item 0x0000000b"), 1, "{log:#?}");
    assert_eq!(g.wears(), [[10, 1]]);
    let log = g.resource("bad", "SixM.SetPedOutfit(PlayerPedId(), { { item = 77 } })");
    assert_eq!(has(&log, "[bad] outfit: this game doesn't take item 0x0000004d"), 1, "{log:#?}");
    assert_eq!(g.wears(), OWN, "nothing of it is left, so nothing lies over the player's own");
}

#[test]
fn the_servers_outfit_lies_over_a_scripts() {
    let mut g = Game::new();
    g.script("SixM.SetPedOutfit(PlayerPedId(), { { item = 20, variant = 1 } })");
    g.server(1, Some(&COP));
    g.run(500);
    assert_eq!(g.wears(), COP);
    assert_eq!(g.answers, [(1, dressed::WORN, vec![], String::new())]);
    let log = g.script("print('try', SixM.SetPedOutfit(PlayerPedId(), { { item = 21 } }), SixM.ResetPedOutfit(PlayerPedId()), #SixM.GetPedOutfit(PlayerPedId()))");
    assert_eq!((has(&log, "try false false 2"), has(&log, "a server script holds this player's outfit")), (1, 2), "{log:#?}");
    // Dead: it waits for the next body.
    g.host.borrow_mut().player.as_mut().unwrap().set(flags::DEAD, true);
    g.respawn();
    g.run(1_000);
    assert_eq!(g.wears(), OWN);
    g.host.borrow_mut().player.as_mut().unwrap().set(flags::DEAD, false);
    g.run(500);
    assert_eq!(g.wears(), COP);
    assert_eq!(g.answers.len(), 1, "answered once");
    // The same again is worn already; letting go brings the script's back.
    g.server(2, Some(&COP));
    g.run(100);
    assert_eq!(g.answers[1], (2, dressed::WORN, vec![], String::new()));
    g.server(3, None);
    g.run(500);
    assert_eq!((g.wears(), g.answers.len()), (vec![[20, 1]], 2));
}

#[test]
fn another_model_keeps_only_the_servers_outfit() {
    let mut g = Game::new();
    g.script("SixM.SetPedOutfit(PlayerPedId(), { { item = 20, variant = 1 } })");
    let change = |g: &mut Game, model: u32| {
        g.respawn();
        g.host.borrow_mut().player.as_mut().unwrap().model = model;
        g.run(500);
    };
    change(&mut g, 8);
    assert_eq!(g.wears(), OWN);
    g.server(1, Some(&COP));
    g.run(500);
    change(&mut g, 9);
    assert_eq!(g.wears(), COP);
}

#[test]
fn the_session_ends_and_so_does_the_outfit() {
    let mut g = Game::new();
    g.server(1, Some(&COP));
    g.run(500);
    g.c.on_link_event(&LinkEvent::Closed(CloseReason::Silent));
    g.run(500);
    assert_eq!(g.wears(), OWN);
    g.server(2, Some(&COP));
    g.run(500);
    assert_eq!(g.wears(), OWN, "no session, no server");
}

#[test]
fn a_game_that_cannot_dress_says_so() {
    let mut g = Game::new();
    g.host.borrow_mut().off.insert(Feature::Clothes, "wrong build".into());
    g.server(1, Some(&COP));
    g.run(500);
    assert_eq!(g.answers, [(1, dressed::OFF, vec![], "wrong build".into())]);
    let log = g.script("print('set', SixM.SetPedOutfit(PlayerPedId(), { { item = 1 } }), SixM.GetPedOutfit(PlayerPedId()))");
    assert_eq!((has(&log, "set false nil"), has(&log, "SixM.SetPedOutfit is turned off in this game (wrong build)")), (1, 1), "{log:#?}");

    let mut g = Game::new();
    g.host.borrow_mut().dress_error = Some("é".repeat(100));
    g.server(1, Some(&COP));
    g.run(5_000);
    assert!(g.answers.is_empty(), "tried again for a while");
    g.run(10_000);
    assert_eq!((g.answers.len(), g.answers[0].1, g.wears()), (1, dressed::FAILED, OWN.to_vec()));
    assert_eq!(g.answers[0].3, "é".repeat(60));
    let log = g.script("SixM.SetPedOutfit(PlayerPedId(), { { item = 5 } })");
    g.run(12_000);
    let log = [log, g.log()].concat();
    assert_eq!(has(&log, "outfit: it was not put on"), 1, "{log:#?}");
    assert!(g.host.borrow().dresses.len() < 30, "not every frame");
}

#[test]
fn an_outfit_the_game_lost_is_tried_again() {
    let mut g = Game::new();
    g.host.borrow_mut().dress_frames = 1_000_000;
    g.server(1, Some(&COP));
    g.run(1_000);
    g.host.borrow_mut().dress_frames = 1;
    g.run(25_000);
    assert_eq!((g.wears(), g.answers.len()), (COP.to_vec(), 1));
}

#[test]
fn own_clothes_not_read_yet_are_waited_for() {
    let mut g = Game::new();
    g.host.borrow_mut().outfits.clear();
    g.server(1, Some(&COP));
    g.run(1_000);
    assert!(g.host.borrow().dresses.is_empty());
    g.host.borrow_mut().outfits.insert(LOCAL_PED, OWN.to_vec());
    g.run(500);
    assert_eq!(g.wears(), COP);
    g.server(2, None);
    g.run(500);
    assert_eq!(g.wears(), OWN);
}

#[test]
fn script_made_peds_can_be_dressed_and_other_players_only_read() {
    let mut g = Game::new();
    g.host.borrow_mut().outfits.insert(remote_ped(2), COP.to_vec());
    g.c.set_remote_players([(2, PlayerState { health: 200, model: 7, ..Default::default() })]);
    let log = g.script(
        r#"
        dog = CreatePed(4, 0x5555666677778888, 0.0, 0.0, 0.0, 0.0, false, false)
        print('dog', SixM.SetPedOutfit(dog, { { item = 30, variant = 1 } }))
        local kim = GetPlayerPed(GetPlayerFromServerId(2))
        print('kim', #SixM.GetPedOutfit(kim), SixM.SetPedOutfit(kim, { { item = 30 } }))
    "#,
    );
    assert_eq!((has(&log, "dog true"), has(&log, "kim 2 false"), has(&log, "SixM.SetPlayerOutfit in a server script")), (1, 1, 1), "{log:#?}");
    // Its own clothes were never read: it is dressed all the same, a moment later.
    assert!(g.host.borrow().dresses.is_empty());
    g.run(3_000);
    let dresses = g.host.borrow().dresses.clone();
    assert!(dresses.len() == 1 && dresses[0].1 == [[30, 1]] && dresses[0].0 != LOCAL_PED, "{dresses:?}");
}

#[test]
fn fivem_numbers_go_through_the_owners_entries() {
    let mut g = Game::new();
    let log = g.script("for i = 1, 3 do SetPedComponentVariation(PlayerPedId(), i, 5, 0, 0) end");
    assert_eq!(has(&log, "SixM.RegisterClothing"), 1, "one line for all: {log:#?}");
    g.resource(
        "wardrobe",
        r#"SixM.RegisterClothing({
            { component = 11, drawable = 5, items = { { item = 50, variant = 1 } } },
            { component = 11, drawable = 5, texture = 2, items = { { item = 50, variant = 2 } } },
            { component = 11, drawable = 6, items = { { item = 51, variant = 1 } } },
            { prop = 0, drawable = 3, items = { { item = 60, variant = 1 } } },
            { prop = 1, drawable = 4, items = { { item = 61, variant = 1 } } },
        })"#,
    );
    let log = g.script(
        r#"
        local ped = PlayerPedId()
        SetPedComponentVariation(ped, 11, 5, 2, 0)
        SetPedPropIndex(ped, 0, 3, 0, true)
        SetPedPropIndex(ped, 1, 4, 0, true)
        for _ = 1, 3 do SetPedComponentVariation(ped, 11, 9, 0, 0) end
        print('reads', GetPedDrawableVariation(ped, 11), GetPedTextureVariation(ped, 11), GetPedPropIndex(ped, 0), GetPedPropTextureIndex(ped, 0), GetPedPropIndex(ped, 2))
        print('counts', GetNumberOfPedDrawableVariations(ped, 11), GetNumberOfPedTextureVariations(ped, 11, 5), GetNumberOfPedPropDrawableVariations(ped, 0))
        print('valid', IsPedComponentVariationValid(ped, 11, 6, 0), IsPedComponentVariationValid(ped, 11, 7, 0))
        ClearPedProp(ped, 1)
    "#,
    );
    for want in ["reads 5 2 3 0 -1", "counts 7 3 4", "valid true false", "no clothing entry for component 11, drawable 9, texture 0"] {
        assert_eq!(has(&log, want), 1, "{want}: {log:#?}");
    }
    assert_eq!(g.wears(), [OWN[0], OWN[1], [50, 2], [60, 1]]);
    g.script("ClearAllPedProps(PlayerPedId()) SetPedComponentVariation(PlayerPedId(), 11, 6, 0, 0)");
    assert_eq!(g.wears(), [OWN[0], OWN[1], [51, 1]]);
    g.script("SetPedDefaultComponentVariation(PlayerPedId())");
    assert_eq!(g.wears(), OWN);
    g.c.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: "wardrobe".into() }));
    let log = g.script("SetPedComponentVariation(PlayerPedId(), 11, 6, 0, 0) print('left', GetPedDrawableVariation(PlayerPedId(), 11))");
    assert_eq!((g.wears(), has(&log, "left 0")), (OWN.to_vec(), 1));
}

#[test]
fn two_scripts_at_once_both_count() {
    let mut g = Game::new();
    g.script("CreateThread(function() Wait(1500) SixM.AddPedOutfitItem(PlayerPedId(), 30, 1) end)");
    g.script("CreateThread(function() Wait(500) SixM.AddPedOutfitItem(PlayerPedId(), 31, 1) end)");
    g.run(1_000);
    let mut worn = g.wears();
    worn.sort();
    assert_eq!(worn, [OWN[0], OWN[1], [30, 1], [31, 1]]);
}

#[test]
fn a_saved_outfit_comes_back_as_it_was() {
    let mut g = Game::new();
    g.server(1, Some(&[[0xFFFF_FFFF, 0x44E2_1C90], [10, 0]]));
    g.run(500);
    let log = g.script("local text = json.encode(SixM.GetPedOutfit(PlayerPedId())) print('saved', text, json.encode(json.decode(text)) == text)");
    assert_eq!(has(&log, "saved [{"), 1, "{log:#?}");
    g.server(2, None);
    g.run(500);
    let log = g.script(r#"SixM.SetPedOutfit(PlayerPedId(), json.decode('[{"item":4294967295,"variant":1155669136},{"item":10,"variant":0}]')) print('ok')"#);
    assert_eq!((has(&log, "ok"), g.wears()), (1, vec![[0xFFFF_FFFF, 0x44E2_1C90], [10, 0]]));
}

#[test]
fn a_stopped_resource_takes_its_outfit_along() {
    let mut g = Game::new();
    g.resource("shop", "SixM.SetPedOutfit(PlayerPedId(), { { item = 20, variant = 1 } })");
    assert_eq!(g.wears(), [[20, 1]]);
    g.c.on_link_event(&LinkEvent::Event(Event::ResourceStop { name: "shop".into() }));
    g.run(500);
    assert_eq!(g.wears(), OWN);
    g.respawn();
    g.run(1_000);
    assert_eq!(g.wears(), OWN);
}

#[test]
fn own_clothes_the_game_refuses_are_not_tried_for_ever() {
    for takes in [vec![1, 10, 11], vec![10, 11]] {
        let mut g = Game::new();
        g.host.borrow_mut().item_types = takes.into_iter().collect();
        g.server(1, Some(&COP));
        g.run(500);
        g.server(2, None);
        g.run(10_000);
        assert_eq!(g.host.borrow().dresses.len(), 2);
        assert_eq!(has(&g.log(), "items of the ped's own clothes"), 1);
    }
}

#[test]
fn a_new_session_does_not_take_the_old_outfit_for_worn() {
    let mut g = Game::new();
    g.server(1, Some(&COP));
    g.run(500);
    g.c.on_link_event(&LinkEvent::Closed(CloseReason::Silent));
    // The game side took it off, as it does when scripts stop.
    g.host.borrow_mut().outfits.insert(LOCAL_PED, OWN.to_vec());
    g.c.on_link_event(&LinkEvent::Joined { player_id: 1, players: vec![] });
    g.server(1, Some(&COP));
    g.run(500);
    assert_eq!((g.wears(), g.answers.len()), (COP.to_vec(), 2));
    g.server(2, None);
    g.run(500);
    assert_eq!(g.wears(), OWN);
}

#[test]
fn a_body_that_takes_less_does_not_end_the_servers_hold() {
    let mut g = Game::new();
    g.server(1, Some(&COP));
    g.run(500);
    let change = |g: &mut Game, model: u32, takes: &[u32]| {
        g.respawn();
        let mut h = g.host.borrow_mut();
        h.player.as_mut().unwrap().model = model;
        h.item_types = takes.iter().copied().collect();
        drop(h);
        g.run(1_500);
    };
    change(&mut g, 8, &[1, 2, 10]);
    assert_eq!(g.wears(), [COP[0]]);
    change(&mut g, 9, &[1, 2]);
    assert_eq!(g.wears(), OWN);
    let log = g.script("print('try', SixM.IsPedOutfitHeld(PlayerPedId()), SixM.SetPedOutfit(PlayerPedId(), { { item = 1 } }))");
    assert_eq!(has(&log, "try true false"), 1, "{log:#?}");
    change(&mut g, 7, &[1, 2, 10, 11]);
    assert_eq!((g.wears(), g.answers.len()), (COP.to_vec(), 1));
    g.server(2, None);
    g.run(500);
    assert_eq!(g.wears(), OWN);
}
