//! SixM v0.4 and v0.5: `resources/street-race` as shipped, from the marker to the results: the server's scripts, every
//! driver's own client scripts and page messages, over the encoded wire at 20% loss with reordering. The drivers are
//! mock games that steer to the blip their race script shows. One machine, no GTA VI: not verified play.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::*;
use revived_net::proto::{flags, VehicleState};
use revived_server::config::perms::{Perms, RolesConfig};
use revived_server::console::{Console, Source};
use revived_server::scripting::Scripting;
use serde_json::Value;
use sixm_lua::LuaRuntime;
use sixm_lua_client::sixm_nui::{self, Command, Snapshot};
use sixm_lua_client::{BlipAt, ClientScripts, Draw, EntityKind, Limits, MockHost, Motion, RemoteVehicle};
use sixm_resources::Manager;

const CAR: u64 = 0x0000_0002_BC79_92D1;
/// The marker of the shipped route.
const MARKER: [f64; 3] = [-2580.0, -3188.0, 9.8];
const SPEED: f64 = 45.0;

/// Two short routes of a host's own, from another resource.
const TRACKS: &str = "fx_version 'cerulean'\ngame 'gta6'\nserver_script 's.lua'\nrace_route 'a.json'\nrace_route 'b.json'\n";
const WATCH: &str = r#"
AddEventHandler('race:ended', function(r) print('ended', json.encode(r)) end)
RegisterNetEvent('baseevents:onPlayerDied', function(kind, at) print('died', source, kind, #at) end)
RegisterNetEvent('baseevents:leftVehicle', function(_, seat, name) print('left', source, seat, name) end)
RegisterCommand('races', function() print('races', json.encode(exports['street-race']:getRaces())) end)
RegisterCommand('saved', function(_, a) print('saved', json.encode(exports['street-race']:getResults(a[1])), json.encode(exports['street-race']:getRecord(a[1]))) end)
RegisterCommand('take', function(_, a) SetPlayerRoutingBucket(a[1], tonumber(a[2])) end)
"#;

fn track(id: &str, y: f64, laps: u32) -> String {
    format!(
        r#"{{"id":"{id}","label":"Track {id}","laps":{laps},"vehicle":"0xBC7992D1","lobbySeconds":5,"finishSeconds":10,
        "start":{{"x":0,"y":{y},"z":5}},
        "grid":[{{"x":0,"y":{y},"z":5,"heading":0}},{{"x":4,"y":{y},"z":5,"heading":0}},{{"x":8,"y":{y},"z":5,"heading":0}}],
        "checkpoints":[{{"x":0,"y":{},"z":5,"radius":12}},{{"x":100,"y":{},"z":5,"radius":12}},{{"x":60,"y":{y},"z":5,"radius":12}}]}}"#,
        y + 100.0,
        y + 100.0
    )
}

/// Which of the two races in `resources/street-race` runs.
#[derive(Clone, Copy, PartialEq)]
enum Language {
    Lua,
    JavaScript,
}

/// The manifest with the `--` moved to the other pair of lines, as docs/sixm/race.md tells hosts to do.
fn switched(manifest: &str) -> String {
    let mut moved = 0;
    let lines = manifest.lines().map(|l| {
        let script = |l: &str| l.starts_with("server_scripts") || l.starts_with("client_script");
        match l.strip_prefix("-- ") {
            Some(js) if script(js) => (moved += 1, js.to_owned()).1,
            None if script(l) => (moved += 1, format!("-- {l}")).1,
            _ => l.to_owned(),
        }
    });
    let out = lines.collect::<Vec<_>>().join("\n");
    assert_eq!(moved, 4, "{out}");
    out
}

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap().map(Result::unwrap) {
        match e.file_type().unwrap().is_dir() {
            true => copy_dir(&e.path(), &to.join(e.file_name())),
            false => std::fs::copy(e.path(), to.join(e.file_name())).map(drop).unwrap(),
        }
    }
}

struct Driver {
    ci: usize,
    name: String,
    seen: usize,
    c: ClientScripts,
    host: Rc<RefCell<MockHost>>,
    /// m/s, once its car may move.
    speed: f64,
    others: BTreeMap<u8, PlayerState>,
    /// What its race page was told, oldest first.
    page: Vec<Value>,
    view: Option<sixm_nui::ViewId>,
    answers: Vec<Value>,
    gone: bool,
}

impl Driver {
    fn told(&self, kind: &str) -> Vec<&Value> {
        self.page.iter().filter(|m| m["type"] == kind).collect()
    }
    fn pos(&self) -> [f64; 3] {
        self.host.borrow().player.unwrap().pos
    }
    fn blips(&self) -> Vec<String> {
        self.host.borrow().blips.values().map(|b| b.name.clone()).collect()
    }
    fn cars(&self) -> usize {
        self.host.borrow().entities.values().filter(|e| e.kind == EntityKind::Vehicle).count()
    }
}

struct Course {
    w: World,
    console: Console<LuaRuntime>,
    s: Scripting,
    d: Vec<Driver>,
    log: Vec<String>,
    root: PathBuf,
    /// Whether a resource called `faulty` may throw.
    faulty: bool,
    _dir: Tmp,
}

impl Course {
    fn new(language: Language) -> Self {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = Tmp(std::env::temp_dir().join(format!("sixm-race-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed))));
        let _ = std::fs::remove_dir_all(&dir.0);
        let root = dir.0.join("resources");
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../resources");
        copy_dir(&repo.join("street-race"), &root.join("street-race"));
        if language == Language::JavaScript {
            let manifest = root.join("street-race/fxmanifest.lua");
            std::fs::write(&manifest, switched(&std::fs::read_to_string(&manifest).unwrap())).unwrap();
        }
        for r in ["spawnmanager", "baseevents"] {
            copy_dir(&repo.join("[sixm]").join(r), &root.join(r));
        }
        std::fs::create_dir_all(root.join("tracks")).unwrap();
        for (f, t) in [("fxmanifest.lua", TRACKS), ("s.lua", WATCH), ("a.json", &track("alpha", 0.0, 1)), ("b.json", &track("beta", 0.0, 1))] {
            std::fs::write(root.join("tracks").join(f), t).unwrap();
        }
        // The budget counts real time, and a busy test machine can pause this thread for that long.
        let mut rt = LuaRuntime::new(&root, Limits { call: std::time::Duration::from_secs(2), ..Limits::default() });
        rt.set_kvp_dir(Some(dir.0.join("sixm-kvp")));
        let mut console = Console::new(Perms::new(RolesConfig::default()), Some(Manager::new(&root, rt)), &dir.0);
        for r in ["spawnmanager", "baseevents", "street-race", "tracks"] {
            assert_eq!(console.run(Source::Console, &format!("ensure {r}")), [format!("started {r}")]);
        }
        let mut w = World::new(Config { max_players: 8, ..Config::default() });
        w.loss = 0.2;
        w.reorder = true;
        let s = Scripting::attach(&mut w.server);
        Course { w, console, s, d: Vec::new(), log: Vec::new(), root, faulty: false, _dir: dir }
    }

    fn resource(&self, name: &str, manifest: &str, files: &[(&str, &str)]) {
        let dir = self.root.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        for (f, t) in [("fxmanifest.lua", &*format!("fx_version 'cerulean'\ngame 'gta6'\n{manifest}\n"))].iter().chain(files) {
            std::fs::write(dir.join(f), t).unwrap();
        }
    }

    fn join(&mut self, name: &str, pos: [f64; 3], speed: f64) -> usize {
        let ci = self.w.add(cfg(name, ""));
        let mut m = MockHost { player: Some(PlayerState { pos, health: 200, ..Default::default() }), travel_frames: 10, lag: 2, ..Default::default() };
        m.models.insert(CAR, EntityKind::Vehicle);
        let host = Rc::new(RefCell::new(m));
        let mut c = ClientScripts::new(Limits::default(), Box::new(host.clone()), None);
        let mut snap = Snapshot::default();
        snap.files.entry("street-race".into()).or_default().insert("html/index.html".into(), "/cache/race".into());
        snap.ui.entries.push(sixm_assets::UiEntry {
            resource: "street-race".into(),
            source: sixm_assets::PageSource::File("html/index.html".into()),
            loadscreen: false,
            manual_shutdown: false,
        });
        c.nui_snapshot(snap);
        self.d.push(Driver { ci, name: name.into(), seen: 0, c, host, speed, others: BTreeMap::new(), page: vec![], view: None, answers: vec![], gone: false });
        self.d.len() - 1
    }

    fn step(&mut self) {
        let dt = TICK_US as f64 / 1e6;
        for d in &mut self.d {
            let mut h = d.host.borrow_mut();
            let following = h.following.clone();
            h.motions.iter_mut().filter(|(e, _)| !following.contains_key(e)).for_each(|(_, m)| m.1 = [0.0; 3]);
            let car = h.local_vehicle;
            let state = h.entities.get(&car).copied().map(|mut i| {
                let to = h.blips.values().find(|b| b.flashes).and_then(|b| if let BlipAt::Coord(p) = b.at { Some(p) } else { None });
                let still = h.frozen.contains(&car) || h.player.unwrap().has(flags::DEAD) || i.health <= 0;
                let mut vel = [0.0; 3];
                if let Some(to) = to.filter(|_| !still) {
                    let (dx, dy) = (to[0] - i.pos[0], to[1] - i.pos[1]);
                    let len = dx.hypot(dy).max(0.01);
                    let go = d.speed.min(len / dt);
                    vel = [dx / len * go, dy / len * go, 0.0];
                    i.pos = [i.pos[0] + vel[0] * dt, i.pos[1] + vel[1] * dt, i.pos[2]];
                    h.entities.get_mut(&car).unwrap().pos = i.pos;
                }
                let m = Motion { vel: vel.map(|v| v as f32), ..Motion::still(i.pos, i.heading) };
                h.motions.insert(car, (m.rot, m.vel));
                VehicleState { model: CAR as u32, seat: 0, pos: i.pos, rot: m.rot, vel: m.vel, ..Default::default() }
            });
            let me = h.player.as_mut().unwrap();
            me.set_vehicle(state);
            if let Some(s) = state {
                me.pos = s.pos;
            }
        }
        let states: Vec<(usize, PlayerState)> = self
            .d
            .iter()
            .map(|d| {
                let mut s = d.host.borrow().player.unwrap();
                if let Some(v) = d.c.vitals() {
                    v.fill(&mut s);
                }
                (d.ci, s)
            })
            .collect();
        self.w.step(|ci, _| states.iter().find(|s| s.0 == ci).map(|s| s.1));
        for l in std::mem::take(&mut self.w.server.log) {
            self.s.player_event(&mut self.console, &l);
        }
        let new = self.s.pump(&mut self.console, &mut self.w.server, Some(self.w.now / 1000));
        assert!(!new.iter().any(|l| l.contains("script error") && !(self.faulty && l.contains("faulty"))), "{new:?}");
        self.log.extend(new);
        for d in self.d.iter_mut().filter(|d| !d.gone) {
            let evs: Vec<LinkEvent> = self.w.clients[d.ci].events[d.seen..].to_vec();
            d.seen = self.w.clients[d.ci].events.len();
            for e in &evs {
                d.c.on_link_event(e);
                match e {
                    LinkEvent::Snapshot { players, .. } => d.others.extend(players.iter().map(|p| (p.id, p.state))),
                    LinkEvent::Event(Event::Leave { id }) => drop(d.others.remove(id)),
                    _ => {}
                }
            }
            let cars = d.others.iter().filter_map(|(id, s)| s.vehicle.map(|v| RemoteVehicle { player: *id, model: v.model, seat: v.seat, pos: v.pos, vel: v.vel }));
            d.c.set_remote_vehicles(cars.collect());
            d.c.set_remote_players(d.others.clone());
            let link = &mut self.w.clients[d.ci].link;
            d.c.set_latent_room(link.bulk_room(self.w.now));
            for e in d.c.tick(self.w.now / 1000) {
                link.send_event(e);
            }
            if let Some(v) = d.c.vitals() {
                link.health_applied(v.rev);
            }
            link.orders_done(d.c.orders_done());
            for cmd in d.c.nui_commands() {
                match cmd {
                    Command::Open { view, .. } => {
                        d.view = Some(view.clone());
                        d.c.nui_event(sixm_nui::Event::Loaded(view));
                    }
                    Command::Respond { response, .. } => d.answers.push(serde_json::from_slice(&response.body).unwrap()),
                    Command::Post { json, .. } => d.page.push(serde_json::from_str(&json).unwrap()),
                    _ => {}
                }
            }
            let writes = d.c.take_entity_writes();
            let addr = self.w.clients[d.ci].addr;
            for q in self.w.clients[d.ci].link.send_entities(&writes, self.w.now) {
                self.w.put(None, addr, q);
            }
            for l in d.c.take_log() {
                assert!(!l.contains("error") && !l.contains("unsupported") || self.faulty && l.contains("faulty"), "{}: {l}", d.name);
                self.log.push(l);
            }
        }
    }

    fn run(&mut self, steps: usize) {
        for _ in 0..steps {
            self.step();
        }
    }

    /// Until `done`, for at most `secs` of the race's own time.
    fn until(&mut self, what: &str, secs: usize, done: impl Fn(&Course) -> bool) {
        for _ in 0..secs * 20 {
            if done(self) {
                return;
            }
            self.step();
        }
        let d: Vec<_> = self.d.iter().map(|d| (&d.name, d.pos(), d.page.last(), d.host.borrow().notifications.clone())).collect();
        panic!("{what}: not in {secs} s. {:#?} {d:#?}", self.log.iter().rev().take(8).collect::<Vec<_>>());
    }

    fn id(&self, i: usize) -> u8 {
        id_of(&self.w.clients[self.d[i].ci])
    }

    fn says(&mut self, i: usize, line: &str) {
        let (id, name) = (self.id(i), self.d[i].name.clone());
        let out = self.console.run(Source::Player(id, &name), line);
        assert!(out.is_empty(), "{out:?}");
    }

    fn told(&self, i: usize, kind: &str) -> usize {
        self.d[i].told(kind).len()
    }

    /// A line the watcher prints: its first value, read as JSON.
    fn ask(&mut self, line: &str) -> Vec<Value> {
        let kind = line.split(' ').next().unwrap();
        let mut out = self.console.run(Source::Console, line);
        for _ in 0..3 {
            self.log.clear();
            self.step();
            out.append(&mut self.log);
        }
        let l = out.iter().find_map(|l| l.strip_prefix(&format!("[tracks] {kind}\t"))).unwrap_or_else(|| panic!("{out:?}"));
        l.split('\t').map(|v| serde_json::from_str(v).unwrap()).collect()
    }

    fn bucket(&self, i: usize) -> u8 {
        self.w.server.world_of(self.id(i)).unwrap()
    }

    /// Nobody is in a race: everyone stands at `homes` in bucket 0 without a car, and the server has none left.
    fn all_home(&self, homes: &[[f64; 3]]) {
        for (i, home) in homes.iter().enumerate() {
            let d = &self.d[i];
            assert_eq!((self.bucket(i), d.pos(), d.cars()), (0, *home, 0), "{}", d.name);
            assert!(!d.blips().iter().any(|b| b == "Checkpoint" || b == "Finish"), "{:?}", d.blips());
            assert_eq!(d.page.last().unwrap()["type"], "over");
            assert!(d.host.borrow().frozen.is_empty());
        }
        assert_eq!(self.w.server.net.len(), 0);
    }
}

/// The route SixM ships, two laps, from the key at the marker to the saved result.
fn a_whole_race_from_the_marker_to_the_results(l: Language) {
    let mut r = Course::new(l);
    // A local endpoint that takes the results.
    let web = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    r.console.run(Source::Console, "set sixm_httpAllowPrivate true");
    r.console.run(Source::Console, &format!("set race_results_url http://{}/results", web.local_addr().unwrap()));
    let posted = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut s, _) = web.accept().unwrap();
        s.set_read_timeout(Some(std::time::Duration::from_secs(10))).unwrap();
        let (mut got, mut buf) = (Vec::new(), [0; 4096]);
        while !got.ends_with(b"}]}") && !got.ends_with(b"}") {
            let n = s.read(&mut buf).unwrap();
            assert!(n > 0, "{}", String::from_utf8_lossy(&got));
            got.extend(&buf[..n]);
        }
        s.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n").unwrap();
        String::from_utf8(got).unwrap()
    });
    let homes = [MARKER, [MARKER[0] + 2.0, MARKER[1], MARKER[2]], [0.0, 900.0, 5.0]];
    let (ari, bea, cy) = (r.join("Ari", homes[0], SPEED), r.join("Bea", homes[1], SPEED - 6.0), r.join("Cy", homes[2], SPEED - 12.0));
    r.run(100);
    for d in &r.d {
        assert_eq!(d.blips().iter().filter(|b| b.starts_with("Race: ")).count(), 3, "{:?}", d.blips());
    }
    assert!(!r.d[ari].host.borrow().drawn.is_empty(), "the marker");
    assert!(r.d[ari].host.borrow().help.iter().any(|h| h.0.contains("[E]") && h.0.contains("Hamlet Sprint")), "{:?}", r.d[ari].host.borrow().help);

    assert!(r.d[ari].c.run_command("racejoin"));
    r.until("Ari's place", 10, |r| r.told(ari, "lobby") > 0);
    assert!(r.d[bea].c.run_command("racejoin"));
    assert!(r.d[cy].c.run_command("racejoin"), "far from any marker: nothing happens");
    r.run(20);
    assert_eq!((r.told(ari, "lobby") > 0, r.told(bea, "lobby") > 0, r.told(cy, "lobby")), (true, true, 0));
    r.says(cy, "race hamlet-sprint");
    r.until("the countdown", 60, |r| r.told(cy, "countdown") > 0);

    // On the grid: own cars, own places, held.
    r.run(20);
    let grid: Vec<_> = r.d.iter().map(|d| d.pos()).collect();
    assert_eq!(grid, [[-2583.0, -3222.0, 9.8], [-2577.0, -3222.0, 9.8], [-2583.0, -3213.0, 9.8]]);
    assert!(r.d.iter().all(|d| d.host.borrow().frozen.len() == 1 && d.cars() == 3));
    let b = r.bucket(ari);
    assert!(b >= 100 && [ari, bea, cy].iter().all(|i| r.bucket(*i) == b));

    // The first checkpoint in orange with an arrow to the second, which shows in grey.
    let shown = |d: &Driver| {
        let h = d.host.borrow();
        let cylinders: Vec<_> = h.drawn.iter().filter_map(|x| if let Draw::Marker(m) = x { Some((m.rgba, m.pos)) } else { None }).collect();
        (cylinders, h.drawn.iter().filter(|x| matches!(x, Draw::Path { .. })).count())
    };
    r.until("the start", 10, |r| r.told(ari, "go") > 0);
    let (cylinders, arrow) = shown(&r.d[ari]);
    let at = |rgba| cylinders.iter().find(|(c, _)| *c == rgba).unwrap_or_else(|| panic!("{cylinders:?}")).1;
    assert_eq!((cylinders.len(), arrow), (2, 3));
    assert_ne!(at([255, 134, 88, 200]), at([189, 193, 209, 60]));
    r.until("the last stretch", 120, |r| r.d[ari].told("progress").last().unwrap()["passed"] == 13);
    r.run(2);
    let (cylinders, flag) = shown(&r.d[ari]);
    assert_eq!((cylinders.len(), cylinders[0].0, flag), (1, [111, 227, 193, 200], 17), "the finish and its flag");
    r.until("the results", 120, |r| (0..3).all(|i| r.told(i, "results") > 0));
    let rows = r.d[cy].told("results")[0]["rows"].as_array().unwrap().clone();
    let names: Vec<_> = rows.iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Ari", "Bea", "Cy"]);
    let times: Vec<_> = rows.iter().map(|r| r["time"].as_i64().unwrap()).collect();
    // 1.75 km at 45 m/s.
    assert!((33_000..45_000).contains(&times[0]) && times[0] < times[1] && times[1] < times[2], "{times:?}");
    for (i, n) in [(ari, 1), (bea, 2), (cy, 3)] {
        let d = &r.d[i];
        assert_eq!(shown(d), (vec![], 0), "nothing left to drive to");
        assert_eq!(d.told("progress").last().unwrap()["passed"], 14, "every checkpoint, twice");
        assert_eq!(d.told("lap").iter().filter(|m| m["lap"].is_i64()).count(), 2);
        assert!(d.told("standings").len() > 40);
        assert!(d.host.borrow().notifications.iter().any(|l| l == &format!("{} finished in place {n}.", d.name)), "{:?}", d.host.borrow().notifications);
    }
    r.until("the way home", 30, |r| r.d.iter().zip(&homes).all(|(d, h)| d.pos() == *h && d.cars() == 0));
    r.run(40);
    r.all_home(&homes);
    assert!(r.log.iter().any(|l| l.starts_with("[tracks] ended\t")));
    let saved = r.ask("saved hamlet-sprint");
    assert_eq!(saved[0].as_array().unwrap().len(), 1);
    assert_eq!((&saved[0][0]["drivers"][0]["name"], &saved[0][0]["drivers"][0]["time"]), (&Value::from("Ari"), &Value::from(times[0])));
    assert_eq!(saved[1]["name"], "Ari");
    let posted = posted.join().unwrap();
    assert!(posted.starts_with("POST /results HTTP/1.1"), "{posted}");
    let body: Value = serde_json::from_str(posted.split("\r\n\r\n").nth(1).unwrap()).unwrap();
    assert_eq!(body, saved[0][0], "the endpoint got what was saved");
    assert_eq!(r.w.server.take_cheats().len(), 0, "the race's own teleports are no cheat");
    // Results outlive the resource.
    r.console.run(Source::Console, "restart street-race");
    r.run(40);
    assert_eq!(r.ask("saved hamlet-sprint"), saved);
}

/// The same streets at the same time: nobody sees the other race's drivers, cars, places or news.
fn two_races_at_once_dont_see_each_other(l: Language) {
    let mut r = Course::new(l);
    let homes: Vec<[f64; 3]> = (0..4).map(|i| [500.0 + 3.0 * f64::from(i), 0.0, 5.0]).collect();
    for (i, n) in ["Ari", "Bea", "Cy", "Dee"].iter().enumerate() {
        r.join(n, homes[i], 30.0 - i as f64);
    }
    r.run(80);
    r.says(0, "race alpha");
    r.says(1, "race alpha");
    r.says(2, "race beta");
    r.says(3, "race beta");
    r.until("both starts", 40, |r| (0..4).all(|i| r.told(i, "go") > 0));
    assert_eq!((r.bucket(0), r.bucket(2)), (r.bucket(1), r.bucket(3)));
    assert_ne!(r.bucket(0), r.bucket(2));
    let mate = [1usize, 0, 3, 2];
    let races = r.ask("races");
    assert_eq!(races[0].as_array().unwrap().len(), 2);
    // From here on, only what is new counts: they stood together before.
    let from: Vec<usize> = r.d.iter().map(|d| r.w.clients[d.ci].events.len()).collect();
    while r.told(0, "results") == 0 || r.told(2, "results") == 0 {
        r.step();
        for (i, m) in mate.iter().enumerate() {
            assert!(r.d[i].cars() <= 2, "{} sees {} cars", r.d[i].name, r.d[i].cars());
            let seen: Vec<u8> = r.w.clients[r.d[i].ci].events[from[i]..]
                .iter()
                .filter_map(|e| if let LinkEvent::Snapshot { players, .. } = e { Some(players.iter().map(|p| p.id)) } else { None })
                .flatten()
                .collect();
            assert!(seen.iter().all(|s| [r.id(i), r.id(*m)].contains(s)), "{}", r.d[i].name);
        }
        assert!(r.w.now < 200_000_000, "the races never ended");
    }
    for (i, m) in mate.iter().enumerate() {
        let known = [r.d[i].name.clone(), r.d[*m].name.clone()];
        for s in r.d[i].told("standings").iter().chain(&r.d[i].told("results")) {
            assert!(s["rows"].as_array().unwrap().iter().all(|row| known.iter().any(|n| row["name"] == n.as_str())), "{s}");
        }
        let h = r.d[i].host.borrow();
        assert!(!h.notifications.iter().any(|l| l.contains("finished") && !known.iter().any(|n| l.starts_with(n.as_str()))), "{:?}", h.notifications);
    }
    r.until("the way home", 40, |r| (0..4).all(|i| r.d[i].pos() == homes[i]));
    r.run(40);
    r.all_home(&homes);
}

/// Who comes late gets the next race; who leaves, or drops out, takes the car along and leaves the others racing.
fn late_leaving_and_dropped_drivers(l: Language) {
    let mut r = Course::new(l);
    let homes: Vec<[f64; 3]> = (0..4).map(|i| [500.0 + 3.0 * f64::from(i), 0.0, 5.0]).collect();
    for i in 0..3 {
        r.join(["Ari", "Bea", "Cy"][i], homes[i], if i == 0 { 8.0 } else { 20.0 });
        r.run(60);
    }
    for i in 0..3 {
        r.says(i, "race alpha");
    }
    r.until("the start", 40, |r| (0..3).all(|i| r.told(i, "go") > 0));
    let dee = r.join("Dee", homes[3], 20.0);
    r.run(60);
    r.says(dee, "race alpha");
    r.run(20);
    assert_eq!((r.bucket(dee), r.told(dee, "lobby") > 0), (0, true), "a race of its own");
    // Ari's page crashed and loads again in the middle of it: it gets its words and where things stand.
    let view = r.d[0].view.clone().unwrap();
    r.d[0].c.nui_event(sixm_nui::Event::Callback { request: 5, view, name: "ready".into(), body: b"{}".to_vec() });
    r.run(2);
    let ready = r.d[0].answers.pop().unwrap();
    assert_eq!((&ready["language"], &ready["words"]["getReady"]), (&Value::from("en"), &Value::from("Get ready")));
    let kinds: Vec<_> = ready["missed"].as_array().unwrap().iter().map(|m| m["type"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["begin", "progress", "go", "standings"]);
    r.says(1, "race leave");
    r.until("Bea's way home", 10, |r| r.d[1].pos() == homes[1] && r.d[1].cars() == 0);
    r.run(20);
    assert_eq!((r.bucket(1), r.d[1].page.last().unwrap()["type"].as_str()), (0, Some("over")));
    assert!(r.d[0].host.borrow().notifications.iter().any(|l| l == "Bea left the race."));
    // Cy's game is gone without a word.
    r.d[2].gone = true;
    let ci = r.d[2].ci;
    r.w.clients[ci].cut = true;
    r.until("Ari alone", 60, |r| r.d[0].cars() == 1);
    r.until("Ari's result", 90, |r| r.told(0, "results") > 0);
    assert_eq!(r.d[0].told("results")[0]["rows"].as_array().unwrap().len(), 1);
    r.until("Dee's race", 40, |r| r.told(dee, "go") > 0);
}

/// A death, a burned-out car, a car left behind and the reset key: each goes on from the last checkpoint.
fn a_dead_or_wrecked_driver_goes_on_from_the_last_checkpoint(l: Language) {
    let mut r = Course::new(l);
    // A host's own spawnmanager, with FiveM's exports only.
    let path = r.root.join("spawnmanager/client.lua");
    let text = std::fs::read_to_string(&path).unwrap();
    let own: Vec<_> = text.lines().filter(|l| !l.starts_with("exports('getAutoSpawn'")).collect();
    assert_eq!(own.len() + 1, text.lines().count());
    std::fs::write(&path, own.join("\n")).unwrap();
    r.console.run(Source::Console, "restart spawnmanager");
    r.join("Ari", [500.0, 0.0, 5.0], 20.0);
    r.run(80);
    r.says(0, "race alpha");
    r.until("the first checkpoint", 60, |r| r.d[0].told("progress").last().is_some_and(|p| p["passed"] == 1));
    r.run(40);
    let near = |r: &Course| (r.d[0].pos()[0]).hypot(r.d[0].pos()[1] - 100.0) < 12.0;
    assert!(!near(&r));
    let car = |r: &Course| r.d[0].host.borrow().local_vehicle;

    // Dead at the wheel. spawnmanager keeps out of it.
    let old = car(&r);
    r.log.clear();
    {
        let mut h = r.d[0].host.borrow_mut();
        let p = h.player.as_mut().unwrap();
        p.set(flags::DEAD, true);
        p.health = 0;
    }
    r.d[0].speed = 0.0;
    r.until("back after a death", 40, |r| near(r) && car(r) != old && car(r) != 0);
    assert!(!r.d[0].host.borrow().player.unwrap().has(flags::DEAD));
    let id = r.id(0);
    for l in [format!("[tracks] died\t{id}\t-1\t3"), format!("[tracks] left\t{id}\t-1\t0xBC7992D1")] {
        assert_eq!(r.log.iter().filter(|x| **x == l).count(), 1, "{l}: {:?}", r.log);
    }

    // The car burns out: its own game asks for another.
    let old = car(&r);
    r.d[0].host.borrow_mut().entities.get_mut(&old).unwrap().health = 0;
    r.until("back after a wreck", 30, |r| car(r) != old && car(r) != 0);

    // Out of the car and away: told how to go on; the key brings a new one.
    r.run(100);
    let old = car(&r);
    {
        let mut h = r.d[0].host.borrow_mut();
        h.local_vehicle = 0;
        h.player.as_mut().unwrap().pos = [50.0, 50.0, 5.0];
    }
    r.run(40);
    assert!(r.d[0].host.borrow().help.iter().any(|h| h.0.contains("[Home]")), "{:?}", r.d[0].host.borrow().help);
    assert!(r.d[0].c.run_command("racereset"));
    r.until("back after the key", 30, |r| near(r) && car(r) != old && car(r) != 0);
    r.run(20);
    assert_eq!(r.d[0].cars(), 1, "the old ones are gone");

    r.d[0].speed = 20.0;
    r.until("the result", 60, |r| r.told(0, "results") > 0);
    let row = &r.d[0].told("results")[0]["rows"][0];
    assert!(row["time"].as_i64().unwrap() > 15_000 && row["passed"] == 3, "{row}");
    r.until("the way home", 40, |r| r.d[0].pos() == [500.0, 0.0, 5.0]);
    r.run(40);
    r.all_home(&[[500.0, 0.0, 5.0]]);
}

/// Checkpoints are the server's: skipping one, or a jump over them, counts for nothing.
fn a_shortcut_doesnt_count(l: Language) {
    let mut r = Course::new(l);
    r.join("Ari", [500.0, 0.0, 5.0], 0.0);
    r.run(80);
    r.says(0, "race alpha");
    r.until("the start", 40, |r| r.told(0, "go") > 0);
    r.run(20);
    let put = |r: &mut Course, to: [f64; 3]| {
        let mut h = r.d[0].host.borrow_mut();
        let car = h.local_vehicle;
        h.entities.get_mut(&car).unwrap().pos = to;
        drop(h);
        r.run(10);
    };
    // The second and the third first, then through the first from far away in one step.
    for to in [[60.0, 60.0, 5.0], [100.0, 100.0, 5.0], [60.0, 0.0, 5.0], [0.0, -100.0, 5.0], [0.0, 180.0, 5.0]] {
        put(&mut r, to);
        assert_eq!(r.d[0].told("progress").last().unwrap()["passed"], 0, "{to:?}");
    }
    put(&mut r, [0.0, 100.0, 5.0]);
    assert_eq!(r.d[0].told("progress").last().unwrap()["passed"], 1);
}

/// A reload, a stop and another script's hands on a driver, all in the middle of a race.
fn nobody_is_left_on_the_course(l: Language) {
    let mut r = Course::new(l);
    let homes: Vec<[f64; 3]> = (0..2).map(|i| [500.0 + 3.0 * f64::from(i), 0.0, 5.0]).collect();
    r.join("Ari", homes[0], 10.0);
    r.join("Bea", homes[1], 10.0);
    r.run(80);
    for how in ["restart street-race", "stop street-race"] {
        for i in 0..2 {
            r.d[i].page.clear();
            r.says(i, "race beta");
        }
        r.until("the start", 40, |r| (0..2).all(|i| r.told(i, "go") > 0));
        r.run(60);
        r.console.run(Source::Console, how);
        r.until(how, 20, |r| (0..2).all(|i| r.d[i].pos() == homes[i] && r.d[i].cars() == 0));
        let routes = if how.starts_with("stop") { 0 } else { 3 };
        r.until("the routes on the map", 20, |r| r.d.iter().all(|d| d.host.borrow().blips.len() == routes));
        r.run(20);
        for i in 0..2 {
            assert_eq!(r.bucket(i), 0);
            let h = r.d[i].host.borrow();
            assert!(h.frozen.is_empty() && h.blips.values().all(|b| b.name.starts_with("Race: ")), "{:?}", h.blips);
            assert_eq!(h.blips.len(), routes);
        }
        assert_eq!(r.w.server.net.len(), 0);
    }
    r.console.run(Source::Console, "start street-race");
    r.console.run(Source::Console, "restart tracks");
    r.run(60);
    r.says(0, "race beta");
    r.says(1, "race beta");
    r.until("the start", 40, |r| (0..2).all(|i| r.told(i, "go") > 1));
    // An admin takes Bea out of the race's bucket: she isn't pulled back. Ari goes on.
    let bea = r.id(1);
    r.console.run(Source::Console, &format!("take {bea} 7"));
    r.run(40);
    assert_eq!((r.bucket(1), r.d[1].page.last().unwrap()["type"].as_str()), (7, Some("over")));
    // The host drops a route: a race under way ends as it began, and the blips go.
    r.console.run(Source::Console, "stop tracks");
    r.run(40);
    assert_eq!(r.d[1].host.borrow().blips.len(), 1);
    r.until("Ari's result", 90, |r| r.told(0, "results") > 0);
    assert!(r.root.join("street-race/routes/hamlet-sprint.json").exists());
}

/// A route with a mistake is named in the log and left out; one driven in with /racerecord can be raced at once.
fn broken_routes_are_skipped_and_recorded_ones_work(l: Language) {
    let mut r = Course::new(l);
    let broken = [
        ("a.json", track("alpha", 0.0, 1).replace(r#""radius":12},{"x":100"#, r#""radius":90},{"x":100"#), "tracks: skipped a route: checkpoints 1 and 2 overlap"),
        ("a.json", track("alpha", 0.0, 1).replace(r#""laps":1"#, r#""laps":0"#), "tracks: skipped a route: laps must be 1 to 50"),
        ("a.json", track("alpha", 0.0, 1).replace(r#""laps":1"#, r#""laps":"1""#), "tracks: skipped a route: laps must be 1 to 50"),
        ("a.json", track("hamlet-sprint", 0.0, 1), "tracks: route hamlet-sprint is already listed by street-race"),
        ("a.json", "{".into(), "tracks: can't read route file a.json"),
    ];
    for (file, text, why) in broken {
        std::fs::write(r.root.join("tracks").join(file), text).unwrap();
        r.console.run(Source::Console, "restart tracks");
        r.log.clear();
        r.run(3);
        assert!(r.log.iter().any(|l| l.ends_with(why)), "{why}: {:?}", r.log);
    }
    // Nulls are fields left out, and a long label is cut between characters.
    let odd = track("alpha", 0.0, 1).replace(r#""heading":0"#, r#""heading":null"#).replace(r#""radius":12"#, r#""radius":null"#);
    let label = "x".repeat(63) + "\u{1F3C1}";
    std::fs::write(r.root.join("tracks/a.json"), odd.replace("Track alpha", &format!("{label}\u{1F3C1} and more"))).unwrap();
    r.console.run(Source::Console, "restart tracks");
    r.join("Ari", [0.0, 0.0, 5.0], 20.0);
    r.run(80);
    assert_eq!(r.d[0].blips().len(), 3);
    r.says(0, "race alpha");
    r.until("the lobby", 5, |r| r.told(0, "lobby") > 0);
    assert_eq!(r.d[0].told("lobby")[0]["label"], label);
    r.says(0, "race leave");
    r.run(20);
    let id = r.id(0);
    assert!(r.console.run(Source::Player(id, "Ari"), "racerecord start mine")[0].contains("access denied"));
    r.console.run(Source::Console, "add_ace builtin.everyone command.racerecord allow");
    let walk = |r: &mut Course, x: f64, line: &str| {
        let before = r.d[0].host.borrow().notifications.len();
        r.d[0].host.borrow_mut().player.as_mut().unwrap().pos = [x, 0.0, 5.0];
        r.run(12);
        r.says(0, line);
        r.until(line, 5, |r| r.d[0].host.borrow().notifications.len() > before);
    };
    walk(&mut r, 0.0, "racerecord start mine 1");
    walk(&mut r, 5.0, "racerecord grid");
    walk(&mut r, 50.0, "racerecord point 10");
    walk(&mut r, 60.0, "racerecord point 10");
    walk(&mut r, 60.0, "racerecord save");
    assert_eq!(r.d[0].host.borrow().notifications.last().unwrap(), "Not saved: checkpoints 1 and 2 overlap");
    walk(&mut r, 60.0, "racerecord undo");
    walk(&mut r, 150.0, "racerecord point 10");
    walk(&mut r, 0.0, "racerecord save");
    r.until("the route saved", 5, |r| r.d[0].host.borrow().notifications.last().unwrap().starts_with("Saved."));
    r.run(20);
    assert!(r.root.join("street-race/routes/mine.json").exists() && r.d[0].blips().contains(&"Race: mine".into()));
    r.says(0, "race mine");
    r.until("its result", 90, |r| r.told(0, "results") > 0);
    assert!(r.d[0].told("results")[0]["rows"][0]["time"].is_i64());
}

/// A finish counts even if its driver doesn't wait for the results, and a game that never gets into its car (or keeps
/// asking for a new one) doesn't hold up the others.
fn a_finished_time_stays_and_nobody_blocks_the_grid(l: Language) {
    let mut r = Course::new(l);
    let homes: Vec<[f64; 3]> = (0..3).map(|i| [500.0 + 3.0 * f64::from(i), 0.0, 5.0]).collect();
    r.join("Ari", homes[0], 30.0);
    r.join("Bea", homes[1], 20.0);
    let cy = r.join("Cy", homes[2], 20.0);
    r.d[cy].host.borrow_mut().models.clear();
    r.run(80);
    for i in 0..3 {
        r.says(i, "race alpha");
    }
    r.until("the start without Cy", 100, |r| r.told(0, "go") > 0);
    assert_eq!((r.bucket(cy), r.d[cy].page.last().unwrap()["type"].as_str()), (0, Some("over")));
    assert_eq!(r.d[cy].pos(), homes[2]);
    r.until("Ari's finish", 60, |r| r.d[1].host.borrow().notifications.iter().any(|l| l == "Ari finished in place 1."));
    r.says(0, "race leave");
    r.until("Bea's result", 60, |r| r.told(1, "results") > 0);
    let rows = r.d[1].told("results")[0]["rows"].clone();
    assert_eq!((&rows[0]["name"], &rows[1]["name"]), (&Value::from("Ari"), &Value::from("Bea")));
    r.until("Bea's place", 5, |r| r.d[1].host.borrow().notifications.iter().any(|l| l == "Bea finished in place 2."));
    let saved = r.ask("saved alpha");
    assert_eq!(saved[0][0]["drivers"].as_array().unwrap().len(), 2);
}

/// Other resources with faults, before and during a race: a throwing handler, a throwing client script, a dependency
/// that isn't there. None of it reaches the race.
fn faults_of_others_dont_stop_a_race(l: Language) {
    let mut r = Course::new(l);
    r.faulty = true;
    r.resource("faulty", "server_script 's.lua'\nserver_script 's.js'\nclient_script 'c.lua'", &[
        ("s.lua", "AddEventHandler('race:ended', function() error('lua is broken') end)\nerror('broken from the start')"),
        ("s.js", "on('race:ended', () => { throw new Error('js is broken'); });\nlet n = 0; setTick(() => { if (n++ % 50 === 0) throw new Error('tick'); });"),
        ("c.lua", "RegisterNetEvent('race:go', function() error('client is broken') end)"),
    ]);
    r.resource("league", "dependency 'street-race'\ndependency 'not-there'\nserver_script 's.lua'", &[("s.lua", "print('league runs')")]);
    r.resource("cup", "dependency 'street-race'\nserver_script 's.lua'", &[("s.lua", "print('cup runs', #exports['street-race']:getRoutes())")]);
    r.console.run(Source::Console, "refresh");
    r.console.run(Source::Console, "ensure faulty");
    let home = [500.0, 0.0, 5.0];
    r.join("Ari", home, 30.0);
    r.run(80);
    r.says(0, "race alpha");
    r.until("the start", 40, |r| r.told(0, "go") > 0);
    let out = r.console.run(Source::Console, "ensure league").join("\n");
    assert!(out.contains("not-there"), "{out}");
    r.console.run(Source::Console, "ensure cup");
    r.until("the result", 60, |r| r.told(0, "results") > 0);
    r.until("the way home", 40, |r| r.d[0].pos() == home);
    r.run(40);
    r.all_home(&[home]);
    assert!(!r.log.iter().any(|l| l.contains("league runs")), "{:?}", r.log);
    assert!(r.log.iter().any(|l| l.contains("cup runs\t3")), "{:?}", r.log);
    assert!(r.log.iter().any(|l| l.starts_with("[tracks] ended\t")), "the handlers after the broken ones still ran");
    for why in ["broken from the start", "tick", "client is broken", "lua is broken", "js is broken"] {
        assert!(r.log.iter().any(|l| l.contains(why)), "{why}: {:?}", r.log);
    }
    // Stopping the race takes along who needs it, and nobody else.
    let out = r.console.run(Source::Console, "stop street-race").join("\n");
    assert!(out.contains("cup") && !out.contains("tracks"), "{out}");
}

/// A fault inside one race ends that race, says so, and brings its drivers home. The other race goes on.
fn a_fault_in_one_race_leaves_the_other(l: Language) {
    let (file, code) = match l {
        Language::Lua => ("lua/server.lua", "RegisterCommand('sabotage', function() for _, h in pairs(heats) do if h.route.id == 'alpha' then h.route.checkpoints = nil end end end)"),
        Language::JavaScript => ("js/server.js", "RegisterCommand('sabotage', () => { for (const h of heats.values()) if (h.route.id === 'alpha') h.route.checkpoints = null; });"),
    };
    let mut r = Course::new(l);
    let path = r.root.join("street-race").join(file);
    std::fs::write(&path, std::fs::read_to_string(&path).unwrap() + "\n" + code + "\n").unwrap();
    r.console.run(Source::Console, "restart street-race");
    let homes = [[500.0, 0.0, 5.0], [503.0, 0.0, 5.0]];
    r.join("Ari", homes[0], 20.0);
    r.join("Bea", homes[1], 20.0);
    r.run(80);
    r.says(0, "race alpha");
    r.says(1, "race beta");
    r.until("both starts", 40, |r| (0..2).all(|i| r.told(i, "go") > 0));
    r.console.run(Source::Console, "sabotage");
    r.until("Ari's way home", 20, |r| r.d[0].pos() == homes[0] && r.d[0].cars() == 0);
    assert!(r.log.iter().any(|l| l.contains("on alpha was stopped: ")), "{:?}", r.log);
    assert!(r.d[0].host.borrow().notifications.iter().any(|l| l == "The race was stopped."), "{:?}", r.d[0].host.borrow().notifications);
    assert_eq!(r.told(1, "results"), 0);
    r.until("Bea's result", 60, |r| r.told(1, "results") > 0);
}

/// A host who switches the language keeps every result and record, in both directions.
#[test]
fn saved_results_outlive_a_change_of_language() {
    let mut r = Course::new(Language::Lua);
    r.join("Ari", [500.0, 0.0, 5.0], 40.0);
    r.run(80);
    let manifest = r.root.join("street-race/fxmanifest.lua");
    for races in 1..=3 {
        r.d[0].page.clear();
        r.says(0, "race alpha");
        r.until("the result", 60, |r| r.told(0, "results") > 0);
        let saved = r.ask("saved alpha");
        assert_eq!(saved[0].as_array().unwrap().len(), races);
        assert_eq!(saved[1]["name"], "Ari");
        std::fs::write(&manifest, switched(&std::fs::read_to_string(&manifest).unwrap())).unwrap();
        r.console.run(Source::Console, "refresh");
        r.console.run(Source::Console, "restart street-race");
        r.run(80);
        assert_eq!(r.ask("saved alpha"), saved);
    }
}

/// Every test above that takes a language, once for the Lua race and once for the JavaScript one.
macro_rules! in_both_languages {
    ($($name:ident)*) => {
        mod lua {
            $(#[test] fn $name() { super::$name(super::Language::Lua) })*
        }
        mod javascript {
            $(#[test] fn $name() { super::$name(super::Language::JavaScript) })*
        }
    };
}
in_both_languages! {
    a_whole_race_from_the_marker_to_the_results
    two_races_at_once_dont_see_each_other
    late_leaving_and_dropped_drivers
    a_dead_or_wrecked_driver_goes_on_from_the_last_checkpoint
    a_shortcut_doesnt_count
    nobody_is_left_on_the_course
    broken_routes_are_skipped_and_recorded_ones_work
    a_finished_time_stays_and_nobody_blocks_the_grid
    faults_of_others_dont_stop_a_race
    a_fault_in_one_race_leaves_the_other
}
