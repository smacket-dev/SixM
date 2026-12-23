//! SixM v0.5: add-on vehicles, maps and clothing from a real server process to players (docs/sixm/addons.md): a clean
//! player gets them, a clash is reported and left out, changes reach players, and a player who leaves has none.
use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader, Write},
    net::SocketAddr,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant},
};

use sixm_assets::addons::{sample_resource, status, Plan, Staged, Staging, Status};
use sixm_assets::{cache::server_key, Cache, HttpFetch, SyncOptions, SyncReport};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct Server {
    child: Child,
    out: mpsc::Receiver<String>,
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Server {
    fn start(dir: &Path) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_revived-server"))
            .current_dir(dir)
            .args(["--config", "server.toml"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let lines = BufReader::new(child.stdout.take().unwrap());
        let (send, out) = mpsc::channel();
        std::thread::spawn(move || lines.lines().map_while(Result::ok).all(|l| send.send(l).is_ok()));
        Self { child, out }
    }

    fn say(&mut self, command: &str) {
        writeln!(self.child.stdin.as_mut().unwrap(), "{command}").unwrap();
    }

    /// Every line up to and including the first with `needle`.
    fn until(&self, needle: &str) -> Vec<String> {
        let end = Instant::now() + Duration::from_secs(20);
        let mut seen = Vec::new();
        loop {
            match self.out.recv_timeout(end.saturating_duration_since(Instant::now())) {
                Ok(l) => seen.push(l),
                Err(e) => panic!("{e} waiting for {needle:?} after {seen:#?}"),
            }
            if seen.last().unwrap().contains(needle) {
                return seen;
            }
        }
    }
}

/// A player's mods folder and what a launcher does with it.
struct Player {
    staging: Staging,
    cache: Cache,
    server: SocketAddr,
}

impl Player {
    fn new(dir: &Path, server: SocketAddr) -> Self {
        let staging = Staging::new(dir);
        let cache = Cache::open(&staging.cache_dir(), 64 << 20).unwrap();
        Self { staging, cache, server }
    }
    fn sync(&self) -> SyncReport {
        self.cache.sync(&HttpFetch::new(self.server), &server_key(&self.server), &SyncOptions::default(), &mut |_| {}).unwrap()
    }
    fn offered(&self) -> Plan {
        Plan::of(&self.cache.active(&server_key(&self.server)).unwrap().manifest)
    }
    fn join(&self) -> (SyncReport, Staged) {
        let r = self.sync();
        let key = server_key(&self.server);
        (r, self.staging.stage(&self.cache.active(&key).unwrap(), &key).unwrap())
    }
    /// What the game would find when it starts.
    fn placed(&self) -> BTreeMap<String, Vec<u8>> {
        fs::read_dir(self.staging.folder().join("stream"))
            .into_iter()
            .flatten()
            .map(|e| e.unwrap())
            .map(|e| (e.file_name().into_string().unwrap(), fs::read(e.path()).unwrap()))
            .collect()
    }
}

fn resource(root: &Path, name: &str, extra: &str, files: &[(&str, Vec<u8>)]) {
    let d = root.join("resources").join(name);
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("fxmanifest.lua"), format!("fx_version 'cerulean'\ngame 'gta6'\n{extra}\n")).unwrap();
    for (path, data) in files {
        let p = d.join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, data).unwrap();
    }
}

/// The game takes only signed lists, so a server without resources signs its empty one too.
#[test]
fn a_server_without_resources_signs_its_empty_list() {
    let base = std::env::temp_dir().join(format!("sixm-unsigned-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    fs::create_dir_all(&base).unwrap();
    let dir = Scratch(base.clone());
    fs::write(
        base.join("server.toml"),
        "bind = \"127.0.0.1\"\nport = 0\nlobby = \"local\"\ndirectory = \"\"\nhealth_port = 0\nhttp_handlers = false\ndashboard_port = 0\nresources = \"\"\n",
    )
    .unwrap();
    let server = Server::start(&base);
    let line = server.until("assets: serving resources' files on tcp ").pop().unwrap();
    let addr: SocketAddr = line.split("on tcp ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    server.until("assets: signed; server key ");
    let (_, key) = HttpFetch::new(addr).signed_manifest().unwrap();
    let cache = Cache::open(&base.join("cache"), 1 << 20).unwrap();
    let r = cache.sync(&HttpFetch::signed_by(addr, key), &server_key(&addr), &SyncOptions::default(), &mut |_| {}).unwrap();
    assert_eq!(r.files, 0);
    drop(server); // before its folder goes
    drop(dir);
}

#[test]
fn players_get_add_ons_clashes_are_reported_and_leaving_unloads_them() {
    let base = std::env::temp_dir().join(format!("sixm-addons-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let dir = Scratch(base.clone());
    let (car, other_car, tex, map, shirt) =
        (sample_resource(1, 300_000), sample_resource(2, 5_000), sample_resource(3, 9_000), sample_resource(4, 700), sample_resource(5, 2_000));
    resource(&base, "cars", "", &[("stream/banshee/banshee.zft", car.clone()), ("stream/banshee/banshee.ztd", tex.clone()), ("stream/notes.txt", b"hi".to_vec())]);
    resource(&base, "morecars", "", &[("stream/Banshee.zft", other_car.clone()), ("stream/same.ztd", tex.clone())]);
    resource(&base, "island", "this_is_a_map 'yes'", &[("stream/island.zmap", map.clone()), ("stream/old.ymap", b"RSC7".to_vec()), ("stream/packed.ztyp", b"RSC8\x11\x1f\0\0packed-too-short".to_vec())]);
    resource(&base, "clothes", "", &[("stream/shirt_01.zdd", shirt.clone()), ("stream/patch.dll", b"MZ".to_vec()), ("stream/run.zscript", shirt.clone())]);
    fs::write(
        base.join("server.toml"),
        "bind = \"127.0.0.1\"\nport = 0\nlobby = \"local\"\ndirectory = \"\"\nhealth_port = 0\nhttp_handlers = false\ndashboard_port = 0\nresources = \"resources\"\nserver_cfg = \"server.cfg\"\n",
    )
    .unwrap();
    fs::write(base.join("server.cfg"), "ensure cars\nensure morecars\nensure island\nensure clothes\n").unwrap();
    let mut server = Server::start(&base);
    let line = server.until("assets: serving resources' files on tcp ").pop().unwrap();
    let addr: SocketAddr = line.split("on tcp ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();

    // The server signs its file list with a key it keeps.
    let signed = server.until("assets: signed; server key ").pop().unwrap();
    let (_, key) = HttpFetch::new(addr).signed_manifest().unwrap();
    assert!(signed.contains(&sixm_assets::fingerprint(&key)), "{signed}");
    assert!(base.join("sixm-server.key").is_file());

    // The host reads what clashes and what can't be used.
    let log = server.until("add-ons: ").join("\n");
    for part in [
        "[morecars] not delivered to players: stream/Banshee.zft: conflict: cars/stream/banshee/banshee.zft has the same name and came first",
        "[island] not delivered to players: stream/old.ymap: it is a GTA V file",
        "[island] not delivered to players: stream/packed.ztyp: its RSC8 header",
        "[clothes] not delivered to players: stream/patch.dll: programs and code",
        "[clothes] not delivered to players: stream/run.zscript: programs and code",
        "add-ons: 2 models, 2 texture files, 1 map file for the game to load, from cars, clothes, island, morecars",
    ] {
        assert!(log.contains(part), "missing {part:?} in\n{log}");
    }

    // A clean player gets exactly the files in use, under the names the game knows.
    let a = Player::new(&base.join("player-a"), addr);
    let (r, staged) = a.join();
    assert_eq!(r.hits, 0);
    assert!(staged.plan.conflicts.is_empty() && staged.plan.skipped.is_empty(), "the server already left them out");
    let want: BTreeMap<String, Vec<u8>> = [
        ("banshee.zft", &car), ("banshee.ztd", &tex), ("same.ztd", &tex), ("island.zmap", &map), ("shirt_01.zdd", &shirt),
    ].map(|(n, d)| (n.to_string(), d.clone())).into();
    assert_eq!(a.placed(), want);
    let at_start = a.staging.staged();
    assert!(matches!(status(&a.offered(), at_start.as_ref(), &[]), Status::Loaded { offered: 5, .. }));

    // `cars` stops: the other banshee is free to be used. The player still in game learns that its set is old.
    server.say("stop morecars");
    server.say("stop cars");
    server.say("start morecars");
    let log = server.until("add-ons: 2 models, 1 texture file").join("\n");
    assert!(!log.contains("conflict"), "{log}");
    // The last of the three changes may still be on its way.
    let end = Instant::now() + Duration::from_secs(10);
    while a.offered().contents().get("banshee.zft") != Some(&sixm_assets::digest(&other_car)) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(50));
        a.sync();
    }
    assert_eq!(status(&a.offered(), at_start.as_ref(), &[]), Status::Different { offered: 4 });
    assert_eq!(a.placed(), want, "nothing changes under a running game");

    // The next start gets the new set; a second player too, and what both share isn't downloaded again.
    let (r, _) = a.join();
    assert_eq!(r.downloaded_bytes, 0);
    assert_eq!(a.placed()["banshee.zft"], other_car);
    assert!(!a.placed().contains_key("banshee.ztd"));
    let b = Player::new(&base.join("player-b"), addr);
    b.join();
    assert_eq!(a.placed(), b.placed());

    // One player leaves: nothing is loaded for them next time; the other keeps playing.
    assert!(a.staging.clear().unwrap());
    assert!(a.placed().is_empty() && !a.staging.folder().exists());
    assert_eq!(status(&Plan::default(), a.staging.staged().as_ref(), &[]), Status::None);
    assert_eq!(b.placed().len(), 4);

    // Every add-on resource stops: the next join clears what was there.
    for r in ["morecars", "island", "clothes"] {
        server.say(&format!("stop {r}"));
    }
    server.until("assets: 0 files");
    b.join();
    assert!(!b.staging.folder().exists());
    drop(server);
    drop(dir);
}
