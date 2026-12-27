//! SixM: `/info.json`, `/players.json` and `/dynamic.json` of a live server over real connections: what they say, what
//! they never say, the owner's switches, and a flood.

use super::script_world::{run_with, setup_configured};
use super::*;
use revived_server::console::{Console, Source};
use revived_server::scripting::Scripting;
use sixm_lua::LuaRuntime;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

const PAGES: [&str; 3] = ["/info.json", "/players.json", "/dynamic.json"];

struct Site {
    w: World,
    console: Console<LuaRuntime>,
    s: Scripting,
    at: SocketAddr,
}

/// (status, body); status 0: the server closed the connection without an answer.
fn get(at: SocketAddr, path: &str, extra: &str) -> (u16, String) {
    let mut s = TcpStream::connect(at).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let _ = write!(s, "GET {path} HTTP/1.1\r\nHost: localhost\r\n{extra}\r\n");
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    let Some((head, body)) = out.split_once("\r\n\r\n") else { return (0, out) };
    (head.split(' ').nth(1).unwrap().parse().unwrap(), body.to_string())
}

impl Site {
    fn new(name: &str, config: &str) -> Self {
        let config = Config::parse(config).unwrap();
        let (w, console, mut s) = setup_configured(name, "SetGameType('Race') SetMapName('Leonida')", None, config);
        let a = revived_server::assets::Assets::start("127.0.0.1:0".parse().unwrap(), Default::default(), Default::default()).unwrap();
        let at = a.addr();
        s.assets = Some(a);
        Self { w, console, s, at }
    }

    fn say(&mut self, line: &str) -> String {
        self.console.run(Source::Console, line).join("\n")
    }

    /// Runs the server for more than the time between two writes of the pages.
    fn run(&mut self) {
        run_with(&mut self.w, &mut self.console, &mut self.s, 25, |ci, t| Some(walker(ci, t)));
    }

    /// The page as JSON, with the budget of this machine refilled first.
    fn json(&mut self, path: &str) -> serde_json::Value {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            match get(self.at, path, "") {
                (200, body) => return serde_json::from_str(&body).unwrap_or_else(|e| panic!("{e}: {body}")),
                (429, _) if Instant::now() < end => std::thread::sleep(Duration::from_millis(100)),
                other => panic!("{path}: {other:?}"),
            }
        }
    }
}

#[test]
fn the_pages_say_what_is_public_and_nothing_else() {
    let mut p = Site::new("server-info", "name = \"Vice \\\"Nights\\\"\"\npassword = \"door-Password-77\"\nmax_players = 24");
    for line in [
        "sets tags \"race, drift\"",
        "sets sv_projectName Nights",
        "set hidden_plain value-plain-1",
        "setr hidden_replicated value-replicated-2",
        "seta hidden_archived value-archived-3",
        "set rcon_password Blue-Heron7-crate",
        "sets sixm_apiKey value-key-4",
        "sets steam_webApiKey value-steam-5",
    ] {
        p.say(line);
    }
    p.w.add(cfg("Ari \"Q\"", "door-Password-77"));
    p.w.add(cfg("Bea", "door-Password-77"));
    p.run();

    let info = p.json("/info.json");
    assert_eq!(info["resources"], serde_json::json!(["garage"]));
    assert!(info["server"].as_str().unwrap().starts_with("SixM "));
    assert_eq!(info["vars"], serde_json::json!({ "gametype": "Race", "mapname": "Leonida", "tags": "race, drift", "sv_projectName": "Nights" }));
    let players = p.json("/players.json");
    assert_eq!(
        players,
        serde_json::json!([
            { "endpoint": "127.0.0.1", "id": 1, "identifiers": [], "name": "Ari \"Q\"", "ping": 0 },
            { "endpoint": "127.0.0.1", "id": 2, "identifiers": [], "name": "Bea", "ping": 0 },
        ])
    );
    let dynamic = p.json("/dynamic.json");
    assert_eq!(
        dynamic,
        serde_json::json!({ "clients": 2, "gametype": "Race", "hostname": "Vice \"Nights\"", "iv": info["version"].to_string(), "mapname": "Leonida", "sv_maxclients": "24" })
    );

    // No secret, address, identifier or other convar, in any page.
    let all = PAGES.map(|page| p.json(page).to_string()).concat();
    let ids: Vec<String> = p.w.server.identifiers(1).unwrap().iter().chain(p.w.server.identifiers(2).unwrap()).cloned().collect();
    assert!(ids.iter().any(|i| i.starts_with("ip:")) && ids.iter().any(|i| i.starts_with("sixm:")));
    for secret in ["value-", "hidden_", "door-Password", "Blue-Heron", "api", "Api", "rcon"].into_iter().chain(ids.iter().map(|i| i.split_once(':').unwrap().1)).filter(|s| *s != "127.0.0.1") {
        assert!(!all.contains(secret), "{secret} in {all}");
    }

    // The version changes with what info.json says, and only then.
    p.run();
    assert_eq!(p.json("/info.json"), info);
    p.say("sets tags drift");
    p.run();
    assert_ne!(p.json("/info.json")["version"], info["version"]);
    // A player who left, or changed buckets, and a convar that is no longer public.
    let now = p.w.now;
    p.w.server.set_player_bucket(1, 7, now);
    p.say("set tags drift");
    p.run();
    assert_eq!(p.json("/players.json").as_array().unwrap().len(), 2);
    assert!(!p.json("/info.json").to_string().contains("drift"));
}

#[test]
fn owners_can_hide_names_or_everything() {
    for (config, players) in [("discovery_player_names = false", Some(0)), ("bucket.1 = \"Bea\"", Some(0)), ("", Some(1)), ("info_pages = false", None)] {
        let mut p = Site::new("server-info-off", config);
        p.w.add(cfg("Bea", ""));
        p.run();
        match players {
            Some(n) => {
                assert_eq!(p.json("/players.json").as_array().unwrap().len(), n, "{config}");
                assert_eq!(p.json("/dynamic.json")["clients"], 1);
            }
            None => PAGES.iter().for_each(|page| assert_eq!(get(p.at, page, "").0, 404)),
        }
    }
}

#[test]
fn a_flood_is_refused_while_the_game_goes_on() {
    let mut p = Site::new("server-info-flood", "");
    p.w.add(cfg("Ari", ""));
    p.run();
    let at = p.at;
    let began = Instant::now();
    let callers: Vec<_> = (0..8)
        .map(|_| {
            std::thread::spawn(move || {
                let mut said = std::collections::BTreeMap::new();
                for _ in 0..150 {
                    *said.entry(get(at, "/players.json", "").0).or_insert(0u32) += 1;
                }
                said
            })
        })
        .collect();
    let mut said = std::collections::BTreeMap::new();
    for c in callers {
        c.join().unwrap().into_iter().for_each(|(k, n)| *said.entry(k).or_insert(0) += n);
    }
    // 10 at once and 4 a second; the rest is 429, or 503 past four connections from one address.
    let most = 10 + (began.elapsed().as_secs_f64() * 4.0).ceil() as u32;
    assert!((10..=most).contains(&said[&200]), "{said:?}");
    assert!(said.keys().all(|k| [0, 200, 429, 503].contains(k)) && said[&429] > 100, "{said:?}");
    // Each page has its own budget, and players' downloads aren't counted at all.
    assert_eq!(get(at, "/info.json", "").0, 200);
    for _ in 0..30 {
        assert_eq!(get(at, "/sixm/assets/v1/manifest", "").0, 200);
    }
    // The owner's own limit.
    assert_eq!(p.say("set rateLimiter_http_info_burst 0"), "Error: rateLimiter_http_info_burst must be a number from 1 to 1000000000, not \"0\"");
    for line in ["set rateLimiter_http_info_burst 40", "set rateLimiter_http_info_rate 100000"] {
        assert!(!p.say(line).contains("Error") && !p.say(line).contains("Note"));
    }
    p.run();
    for _ in 0..30 {
        assert_eq!(get(at, "/info.json", "").0, 200);
    }
}

#[test]
fn request_paranoia_turns_tools_away() {
    let mut p = Site::new("server-info-paranoia", "");
    p.run();
    let (via, browser) = ("Via: 1.1 proxy\r\n", "Upgrade-Insecure-Requests: 1\r\n");
    assert!(p.say("set sv_requestParanoia 4").contains("Error"));
    for (level, plain, proxied, browsed) in [(0, 200, 200, 200), (1, 200, 403, 200), (2, 403, 403, 403), (3, 403, 0, 0)] {
        assert!(!p.say(&format!("set sv_requestParanoia {level}")).contains("Note"));
        p.run();
        std::thread::sleep(Duration::from_millis(600)); // this machine's budget
        assert_eq!([get(p.at, "/info.json", ""), get(p.at, "/info.json", via), get(p.at, "/info.json", browser)].map(|(status, _)| status), [plain, proxied, browsed], "{level}");
    }
    assert_eq!(get(p.at, "/dynamic.json", ""), (403, "Nope.".into()));
    assert_eq!(get(p.at, "/sixm/assets/v1/manifest", "").0, 200, "players still get their files");
}
