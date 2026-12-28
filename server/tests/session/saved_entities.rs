//! SixM: entities scripts saved outlive the server (docs/sixm/saved-entities.md): with their model, place, bucket and
//! state bag, once, whatever happened to the server or the file.

use super::*;
use revived_net::proto::{net_kind, veh_class, BagId, NetId, Value};
use revived_server::config::perms::{Perms, RolesConfig};
use revived_server::console::{Console, Source};
use revived_server::saved_entities::{SavedEntities, FILE, SAVE_EVERY_US};
use revived_server::scripting::Scripting;
use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::Manager;
use std::path::{Path, PathBuf};

/// A server whose `garage` keeps one car, as the guide shows.
const GARAGE: &str = r#"
car = SixM.GetSavedEntity('car')
if car == 0 then
    car = CreateVehicleServerSetter('adder', 'automobile', 10.0, 20.0, 30.0, 90.0)
    SetEntityRoutingBucket(car, 4)
    SixM.SaveEntity(car, 'car')
    Entity(car).state.fuel = 50
    Entity(car).state:set('owner', { name = 'Ari', ids = { 1, 2, 3 } }, true)
    Entity(car).state:set('secret', 'x', false)
    print('made')
else
    CreateThread(function()
        while not DoesEntityExist(car) do Wait(0) end
        local at = GetEntityCoords(car)
        print(('back %d %.0f %.0f %s %s'):format(GetEntityRoutingBucket(car), at.x, GetEntityHeading(car), Entity(car).state.fuel, Entity(car).state.owner.name))
    end)
end
CreateObject('prop_unsaved', 1.0, 2.0, 3.0, true, true, false)
"#;

struct Dir(PathBuf);

impl Dir {
    fn new(tag: &str) -> Dir {
        let d = Dir(std::env::temp_dir().join(format!("sixm-saved-{tag}-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&d.0);
        std::fs::create_dir_all(&d.0).unwrap();
        d
    }
    fn kvp(&self) -> PathBuf {
        self.0.join("sixm-kvp")
    }
    fn file(&self) -> PathBuf {
        self.kvp().join(FILE)
    }
    fn resource(&self, name: &str, text: &str) {
        let r = self.0.join("resources").join(name);
        std::fs::create_dir_all(&r).unwrap();
        std::fs::write(r.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'a.lua'\n").unwrap();
        std::fs::write(r.join("a.lua"), text).unwrap();
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Run {
    w: World,
    console: Console<LuaRuntime>,
    s: Scripting,
    log: Vec<String>,
    t: u64,
}

impl Run {
    /// The server starts with `resources` ensured, as main.rs does it.
    fn boot(dir: &Path, resources: &[&str]) -> Run {
        let root = dir.join("resources");
        let mut rt = LuaRuntime::new(&root, Limits::default());
        let (saved, log) = SavedEntities::open(&dir.join("sixm-kvp"));
        rt.set_saved_entities(saved.known());
        let mut console = Console::new(Perms::new(RolesConfig::default()), Some(Manager::new(&root, rt)), dir);
        for r in resources {
            assert_eq!(console.run(Source::Console, &format!("ensure {r}")), [format!("started {r}")]);
        }
        let mut w = World::new(Config::default());
        let mut s = Scripting::attach(&mut w.server);
        s.world.saved = saved;
        let mut r = Run { w, console, s, log, t: 0 };
        r.pump(5);
        r
    }

    fn pump(&mut self, n: usize) {
        for _ in 0..n {
            self.t += 50;
            let l = self.s.pump(&mut self.console, &mut self.w.server, Some(self.t));
            self.log.extend(l);
        }
    }

    /// With players in it.
    fn play(&mut self, steps: usize) {
        for _ in 0..steps {
            self.w.run(1);
            for l in std::mem::take(&mut self.w.server.log) {
                self.s.player_event(&mut self.console, &l);
            }
            self.t = self.t.max(self.w.now / 1000);
            self.pump(1);
        }
    }

    /// Until everything as it is now was handed to the disk.
    fn autosave(&mut self) {
        self.pump((SAVE_EVERY_US / 50_000) as usize * 2);
        self.s.world.saved.wait_written();
    }

    fn run(&mut self, line: &str) -> Vec<String> {
        let out = self.console.run(Source::Console, line);
        self.pump(3);
        out
    }

    fn stop(mut self) -> Vec<String> {
        self.console.resources.as_mut().unwrap().stop_all();
        let mut log = std::mem::take(&mut self.log);
        log.extend(self.s.finish(&mut self.console, &mut self.w.server));
        log
    }

    /// The server dies here: nothing more is saved.
    fn die(self) {
        self.s.world.saved.abandon();
    }

    fn entities(&self) -> Vec<(u8, NetId, u32)> {
        (0..=5).flat_map(|b| self.w.server.entities_in(b).map(move |e| (b, e.id, e.model))).collect()
    }

    fn said(&self, what: &str) -> usize {
        self.log.iter().filter(|l| l.contains(what)).count()
    }
}

fn adder() -> u32 {
    sixm_lua::hash_key(b"adder") as u32
}

#[test]
fn a_saved_vehicle_is_back_after_a_restart_as_it_was() {
    let dir = Dir::new("restart");
    dir.resource("garage", GARAGE);
    let mut r = Run::boot(&dir.0, &["garage"]);
    assert_eq!(r.said("made"), 1, "{:#?}", r.log);
    let (bucket, net, model) = r.entities().into_iter().find(|e| e.2 == adder()).unwrap();
    assert_eq!((bucket, model), (4, adder()));
    // It drives off and burns fuel; a large value goes along.
    assert!(r.w.server.move_entity_in(4, net, Some([400.0, 20.0, 30.0]), Some(180.0), 1));
    r.w.server.set_state(4, BagId::Entity(net), "fuel", Some(Value::Int(33)), true).unwrap();
    let long = Value::packed(revived_net::proto::netevent::Arg::Str("x".repeat(6000).into_bytes())).unwrap();
    r.w.server.set_state(4, BagId::Entity(net), "long", Some(long.clone()), true).unwrap();
    let log = r.stop();
    assert!(!log.iter().any(|l| l.contains("saved entit")), "{log:#?}");

    for _ in 0..3 {
        let r = Run::boot(&dir.0, &["garage"]);
        assert_eq!((r.said("back 4 400 180 33 Ari"), r.said("made")), (1, 0), "{:#?}", r.log);
        assert_eq!(r.entities().len(), 2, "the car once, and the prop nobody saved is only the script's new one");
        let (bucket, net, _) = r.entities().into_iter().find(|e| e.2 == adder()).unwrap();
        let e = r.w.server.entity_in(bucket, net).unwrap();
        assert_eq!((e.kind, e.vehicle.unwrap().class), (net_kind::VEHICLE, veh_class::CAR));
        assert_eq!(r.w.server.state(4, BagId::Entity(net), "long").unwrap().value, long);
        assert!(!r.w.server.state(4, BagId::Entity(net), "secret").unwrap().replicated, "what players weren't told stays that way");
        r.stop();
    }
}

#[test]
fn a_resource_that_starts_again_finds_its_entity_and_makes_no_second() {
    let dir = Dir::new("resource");
    dir.resource("garage", GARAGE);
    // What a script sets as it stops counts.
    dir.resource("late", &format!("{GARAGE}\nAddEventHandler('onResourceStop', function(n) if n == 'late' then Entity(car).state.fuel = 7 end end)"));
    let mut r = Run::boot(&dir.0, &["garage", "late"]);
    assert_eq!(r.said("made"), 2);
    for k in 1..4 {
        r.run("restart garage");
        assert_eq!((r.said("made"), r.said("back 4 10 90 50 Ari")), (2, k), "{:#?}", r.log);
        assert_eq!(r.entities().iter().filter(|e| e.2 == adder()).count(), 2);
    }
    r.run("stop late");
    assert_eq!(r.entities().iter().filter(|e| e.2 == adder()).count(), 1, "gone with its resource, as every entity");
    r.run("start late");
    assert_eq!(r.said("back 4 10 90 7 Ari"), 1, "{:#?}", r.log);
}

const TOOLS: &str = r#"
local function say(...) print(table.concat({...}, ' ')) end
RegisterCommand('make', function(_, a)
    local e = CreateObject('prop', tonumber(a[2]) or 0.0, 0.0, 0.0, true, true, false)
    say('save', tostring(SixM.SaveEntity(e, a[1])))
end)
RegisterCommand('makewith', function(_, a)
    local e = CreateObject('prop', 0.0, 0.0, 0.0, true, true, false)
    Entity(e).state.before = 1
    SixM.SaveEntity(e, a[1])
    Entity(e).state.after = 2
end)
RegisterCommand('makenowhere', function(_, a)
    say('save', tostring(SixM.SaveEntity(CreateObject('prop', 1e9, 0.0, 0.0, true, true, false), a[1])))
end)
RegisterCommand('del', function(_, a) DeleteEntity(SixM.GetSavedEntity(a[1])) end)
RegisterCommand('forget', function(_, a) say('forget', tostring(SixM.ForgetEntity(a[1]))) end)
RegisterCommand('forgethandle', function(_, a) say('forget', tostring(SixM.ForgetEntity(SixM.GetSavedEntity(a[1])))) end)
RegisterCommand('rename', function(_, a) say('save', tostring(SixM.SaveEntity(SixM.GetSavedEntity(a[1]), a[2]))) end)
RegisterCommand('list', function()
    local t = {}
    for k, h in pairs(SixM.GetSavedEntities()) do t[#t + 1] = k .. '=' .. tostring(DoesEntityExist(h)) end
    table.sort(t)
    say('list', table.concat(t, ','))
end)
RegisterCommand('bad', function()
    say('bad', tostring(pcall(SixM.SaveEntity, 1, '')), tostring(pcall(SixM.SaveEntity, 1, ('x'):rep(65))), tostring(SixM.SaveEntity(999999, 'a')), tostring(SixM.SaveEntity(GetPlayerPed(1), 'a')))
end)
"#;

#[test]
fn keys_name_one_entity_and_deleting_or_forgetting_ends_it() {
    let dir = Dir::new("keys");
    dir.resource("tools", TOOLS);
    dir.resource("other", TOOLS);
    let mut r = Run::boot(&dir.0, &["tools"]);
    r.run("make a 1");
    r.run("make b 2");
    r.run("make c 3");
    r.run("make a 4");
    assert_eq!(r.entities().len(), 3, "the second a replaced the first");
    r.run("del b");
    r.run("rename c d");
    r.run("make e 5");
    r.run("forget e");
    r.run("make f 6");
    r.run("forgethandle f");
    r.run("forget nothing");
    r.run("bad");
    r.run("list");
    assert_eq!(r.said("list a=true,d=true"), 1, "{:#?}", r.log);
    assert_eq!((r.said("forget true"), r.said("forget false")), (2, 1));
    assert_eq!(r.said("bad false false false false"), 1, "{:#?}", r.log);
    assert_eq!(r.entities().len(), 4, "a forgotten entity stays until its resource stops");
    r.stop();
    // Another resource has its own keys.
    let mut r = Run::boot(&dir.0, &["other"]);
    r.run("list");
    r.run("make a 9");
    assert_eq!((r.said("list"), r.said("list a"), r.entities().len()), (1, 0, 1), "{:#?}", r.log);
    r.stop();
    let mut r = Run::boot(&dir.0, &["tools"]);
    r.run("list");
    assert_eq!(r.said("list a=true,d=true"), 1, "{:#?}", r.log);
    let mut x: Vec<f64> = r.w.server.entities_in(0).map(|e| e.pos[0]).collect();
    x.sort_by(f64::total_cmp);
    assert_eq!(x, [3.0, 4.0]);
    // An entity the server lost some other way (its owner deleted it) isn't brought back.
    let net = r.entities()[0].1;
    assert!(r.w.server.delete_entity_in(0, net, 1));
    r.pump(3);
    r.stop();
    assert_eq!(Run::boot(&dir.0, &["tools"]).entities().len(), 1);
}

/// What replaces a saved entity can be refused by the server: then the stored one stays stored.
#[test]
fn an_entity_the_server_refuses_does_not_cost_the_saved_one() {
    let dir = Dir::new("refused");
    dir.resource("tools", TOOLS);
    let mut r = Run::boot(&dir.0, &["tools"]);
    r.run("make a 7");
    r.run("makenowhere a");
    assert_eq!(r.said("was not created"), 1, "{:#?}", r.log);
    r.stop();
    let r = Run::boot(&dir.0, &["tools"]);
    assert_eq!(r.w.server.entities_in(0).map(|e| e.pos[0]).collect::<Vec<_>>(), [7.0]);
}

/// What a script says about its entity right after it saves it is part of that save.
#[test]
fn a_crash_right_after_the_save_keeps_the_state_set_with_it() {
    let dir = Dir::new("same-tick");
    dir.resource("tools", TOOLS);
    let mut r = Run::boot(&dir.0, &["tools"]);
    r.run("makewith a");
    r.s.world.saved.wait_written();
    r.die();
    let e = SavedEntities::open(&dir.kvp()).0.entity("tools", "a").unwrap();
    assert_eq!(e.state.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["before", "after"]);
}

/// Two resources stop at once, and the second makes, saves and describes an entity as it goes.
#[test]
fn what_resources_do_as_they_stop_together_is_saved() {
    let dir = Dir::new("stop-together");
    dir.resource("one", "SixM.SaveEntity(CreateObject('prop', 1.0, 0.0, 0.0, true, true, false), 'x')");
    dir.resource("two", r#"
        local had = SixM.GetSavedEntity('late')
        if had ~= 0 then CreateThread(function() Wait(0) print('late ' .. tostring(Entity(had).state.why)) end) end
        AddEventHandler('onResourceStop', function(name)
            if name ~= GetCurrentResourceName() or had ~= 0 then return end
            local e = CreateObject('prop', 2.0, 0.0, 0.0, true, true, false)
            SixM.SaveEntity(e, 'late')
            Entity(e).state.why = 'closing'
        end)
    "#);
    let mut r = Run::boot(&dir.0, &["one", "two"]);
    let m = r.console.resources.as_mut().unwrap();
    m.run_line("stop one").unwrap();
    m.run_line("stop two").unwrap();
    r.pump(3);
    r.stop();
    assert_eq!(Run::boot(&dir.0, &["one", "two"]).said("late closing"), 1);
}

/// Its owner deletes it and its resource stops before the server's next look.
#[test]
fn an_entity_deleted_just_before_its_resource_stops_stays_gone() {
    let dir = Dir::new("gone-first");
    dir.resource("tools", TOOLS);
    let mut r = Run::boot(&dir.0, &["tools"]);
    r.run("make a 1");
    let net = r.entities()[0].1;
    assert!(r.w.server.delete_entity_in(0, net, 1));
    r.stop();
    assert_eq!(Run::boot(&dir.0, &["tools"]).entities().len(), 0);
}

const FILL: &str = r#"
RegisterCommand('fill' .. GetCurrentResourceName(), function(_, a)
    local ok = 0
    for i = 1, tonumber(a[1]) do
        if SixM.SaveEntity(CreateObject('prop', 0.0, 0.0, 0.0, true, true, false), 'k' .. i) then ok = ok + 1 end
    end
    print('filled ' .. ok)
end)
"#;

#[test]
fn a_resource_saves_so_many_and_no_more() {
    let dir = Dir::new("limits");
    for n in ["r1", "r2", "r3", "r4", "r5"] {
        dir.resource(n, FILL);
    }
    let mut r = Run::boot(&dir.0, &["r1", "r2", "r3", "r4", "r5"]);
    for (n, ask, got) in [("r1", 260, 256), ("r2", 256, 256), ("r3", 256, 256), ("r4", 200, 200), ("r5", 100, 56)] {
        r.run(&format!("fill{n} {ask}"));
assert_eq!(r.said(&format!("[{n}] filled {got}")), 1, "{:#?}", r.log);
    }
    assert!(r.said("SaveEntity") >= 2, "it says why");
    r.stop();
    let r = Run::boot(&dir.0, &["r1", "r5"]);
    assert_eq!(r.entities().len(), 312);
}

#[test]
fn a_crash_loses_at_most_the_last_seconds() {
    let dir = Dir::new("crash");
    dir.resource("garage", GARAGE);
    let mut r = Run::boot(&dir.0, &["garage"]);
    let net = r.entities().into_iter().find(|e| e.2 == adder()).unwrap().1;
    r.w.server.set_state(4, BagId::Entity(net), "fuel", Some(Value::Int(40)), true).unwrap();
    r.autosave();
    r.w.server.set_state(4, BagId::Entity(net), "fuel", Some(Value::Int(39)), true).unwrap();
    r.pump(2);
    r.die();
    let r = Run::boot(&dir.0, &["garage"]);
    assert_eq!(r.said("back 4 10 90 40 Ari"), 1, "{:#?}", r.log);
}

/// The file as a crash leaves it: cut at every byte of the last save, the entity is as in the save before.
#[test]
fn a_save_cut_short_anywhere_leaves_the_one_before() {
    let dir = Dir::new("cut");
    dir.resource("garage", GARAGE);
    let mut r = Run::boot(&dir.0, &["garage"]);
    let net = r.entities().into_iter().find(|e| e.2 == adder()).unwrap().1;
    r.autosave();
    let before = std::fs::read(dir.file()).unwrap();
    r.w.server.set_state(4, BagId::Entity(net), "fuel", Some(Value::Int(1)), true).unwrap();
    r.autosave();
    let after = std::fs::read(dir.file()).unwrap();
    assert!(after.starts_with(&before) && after.len() > before.len());
    r.die();
    let fuel = |bytes: &[u8]| {
        std::fs::write(dir.file(), bytes).unwrap();
        let (saved, _) = SavedEntities::open(&dir.kvp());
        let e = saved.entity("garage", "car").expect("still there");
        e.state.iter().find(|(k, ..)| k == "fuel").map(|(_, e)| e.value.clone())
    };
    for cut in before.len()..after.len() {
        assert_eq!(fuel(&after[..cut]), Some(Value::Int(50)), "cut at {cut} of {}", after.len());
    }
    assert_eq!(fuel(&after), Some(Value::Int(1)));
}

#[test]
fn a_damaged_file_costs_only_what_is_damaged_and_is_kept() {
    let dir = Dir::new("damaged");
    dir.resource("tools", TOOLS);
    let mut r = Run::boot(&dir.0, &["tools"]);
    for i in 0..6 {
        r.run(&format!("make k{i} {i}"));
    }
    r.stop();
    let good = std::fs::read(dir.file()).unwrap();
    let keys = |bytes: &[u8]| {
        std::fs::write(dir.file(), bytes).unwrap();
        let (saved, log) = SavedEntities::open(&dir.kvp());
        (saved.known().len(), log)
    };
    assert_eq!(keys(&good).0, 6);
    let kept = dir.kvp().join(format!("{FILE}.damaged"));
    assert!(!kept.exists());
    for at in 0..good.len() {
        let mut bad = good.clone();
        bad[at] ^= 0x55;
        let (n, log) = keys(&bad);
        assert!(n >= 5, "byte {at}: {n} left");
        // A record that only looks unfinished at the end is what a crash leaves, and is dropped without a word.
        if log.is_empty() {
            assert!(!kept.exists() && n == 5, "byte {at}");
        } else {
            assert!(log.iter().any(|l| l.contains("damaged")), "{log:?}");
            assert_eq!(std::fs::read(&kept).unwrap(), bad, "a copy of what was there");
            std::fs::remove_file(&kept).unwrap();
        }
        assert_eq!(keys(&std::fs::read(dir.file()).unwrap()).1, Vec::<String>::new(), "repaired");
    }
    // An older copy is never lost to a newer one.
    let mut bad = good.clone();
    bad[40] ^= 0x55;
    std::fs::write(&kept, "from before").unwrap();
    keys(&bad);
    assert_eq!(std::fs::read(&kept).unwrap(), b"from before");
    assert_eq!(std::fs::read(dir.kvp().join(format!("{FILE}.damaged.2"))).unwrap(), bad);
    // No room for a copy: what can be read is still there, and saving goes on.
    let copies = |on: bool| (1..=9).for_each(|i| {
        let p = dir.kvp().join(if i == 1 { format!("{FILE}.damaged") } else { format!("{FILE}.damaged.{i}") });
        let _ = std::fs::remove_file(&p);
        if on { std::fs::create_dir_all(&p).unwrap() } else { let _ = std::fs::remove_dir(&p); }
    });
    copies(true);
    assert!(keys(&bad).0 >= 5);
    assert_eq!(std::fs::read(dir.file()).unwrap(), bad, "not touched without a copy");
    let mut r = Run::boot(&dir.0, &["tools"]);
    r.run("make y 1");
    r.stop();
    assert!(SavedEntities::open(&dir.kvp()).0.entity("tools", "y").is_some());
    copies(false);
    // Something else entirely: the server starts, empty, and saves again.
    let (n, log) = keys(b"what is this");
    assert!(n == 0 && log.len() == 1, "{log:?}");
    let mut r = Run::boot(&dir.0, &["tools"]);
    r.run("make z 1");
    r.stop();
    assert_eq!(Run::boot(&dir.0, &["tools"]).entities().len(), 1);
}

#[test]
fn an_operator_lists_and_clears_what_a_removed_resource_left() {
    let dir = Dir::new("operator");
    dir.resource("tools", TOOLS);
    let mut r = Run::boot(&dir.0, &["tools"]);
    r.run("make a 1");
    r.stop();
    let mut r = Run::boot(&dir.0, &[]);
    r.run("saved_entities");
    assert_eq!(r.said("tools: 1 saved, 0 in the world"), 1, "{:#?}", r.log);
    r.run("saved_entities clear tools");
    r.stop();
    assert!(Run::boot(&dir.0, &["tools"]).entities().is_empty());
}

/// SixM v0.2 (protocol 38): a wreck is still one after a restart, for scripts and for whoever sees it.
#[test]
fn a_saved_car_keeps_its_damage_parts_plate_and_dents() {
    use revived_net::proto::car::{CarRef, Dents, Plate};
    const WRECK: &str = r#"
car = SixM.GetSavedEntity('car')
if car == 0 then
    car = CreateVehicle(GetHashKey('adder'), 10.0, 20.0, 30.0, 90.0, true, true)
    SixM.SaveEntity(car, 'car')
    SetVehicleNumberPlateText(car, 'WRECK')
    SetVehicleDoorBroken(car, 2, true)
end
RegisterCommand('see', function()
    print('see', GetVehicleNumberPlateText(car), GetVehicleBodyHealth(car), IsVehicleDoorDamaged(car, 2), #(SixM.GetVehicleParts(car) or {}))
end)
"#;
    let dir = Dir::new("wreck");
    dir.resource("wreck", WRECK);
    let mut r = Run::boot(&dir.0, &["wreck"]);
    let a = r.w.add(cfg("Driver", ""));
    r.play(30);
    let of = |r: &Run, i: usize| {
        let mut v = revived_net::netview::NetView::default();
        r.w.clients[i].events.iter().for_each(|e| if let LinkEvent::Event(e) = e {
            v.apply_event(e);
        });
        let e = v.entities().next().unwrap().clone();
        e
    };
    let e = of(&r, a);
    let mut now = e.sheet.clone();
    now.condition.as_mut().unwrap().body = 77;
    now.parts = Some(vec![5, 9]);
    now.dents = Some(Dents { groups: vec![1], points: vec![[0.5, 0.0, 0.0]; 300] }.pack().unwrap().into());
    now.events(CarRef::Net { net: e.id, epoch: e.epoch }, e.rev).into_iter().for_each(|ev| r.w.clients[a].link.send_event(ev));
    r.play(30);
    r.autosave();
    drop(r);

    let mut r = Run::boot(&dir.0, &["wreck"]);
    r.run("see");
    assert_eq!(r.log.last().unwrap(), "[wreck] see\tWRECK   \t77.0\ttrue\t2");
    let b = r.w.add(cfg("Later", ""));
    r.play(30);
    assert_eq!(of(&r, b).sheet, now);
    assert_eq!(now.plate, Some(Plate::new("WRECK")));
}
