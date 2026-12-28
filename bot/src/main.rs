//! revived-bot: a fake player that replays a recorded path, for one-PC tests.
//!
//! ```text
//! revived-bot [--server 127.0.0.1:7777] [--name bot] [--password PW] [--path FILE]
//!             [--circle X,Y,Z] [--offset X,Y,Z] [--exe-sha256 HEX] [--seconds N] [--chat TEXT]
//!             [--latency-ms MS] [--jitter-ms MS] [--loss FRACTION] [--seed N]
//!             [--bandwidth-kbit N [--queue-ms MS]]
//!             [--die-at S] [--respawn-after S] [--vanish-at S [--return-after S]] [--rejoin-after S] [--model HEX32]
//!             [--speed M/S] [--vehicle HEX32 --drive-from S --drive-to S] [--vehicle-shape bot|client|client-0.0.34] [--outfit H:V,H:V,...]
//! `--outfit` (A77): sends that outfit (item hash hex : variant) on join and every 10 s.
//! `--vehicle-class plane|heli|boat|train|...` (SixM v0.2, protocol 11): with `--vehicle`, sends that vehicle class
//! and its state: a plane raises its landing gear 3 s after setting off, a helicopter spins its rotors up over
//! 4 s, a boat drops anchor whenever it stops, a train runs forward on track 0 at `--speed`. Every bot logs the
//! boat, aircraft and train state it sees others send when it changes.
//! `--engine off`, `--lights off|on|high`, `--indicators left|right|hazard`, `--siren on|silent` (SixM v0.2, protocol
//! 25): with `--vehicle`, that vehicle's engine, lights and siren, as a game sends them for any class.
//! `--back-weapons HEX,HEX`: long guns carried on the back, reported on join. Every bot logs what others carry, and
//! who owns a networked entity when that changes.
//! `--wanted N` (SixM v0.2, protocol 17): reports wanted level N (0..6) on join and every 10 s while above 0, as a
//! game does. Every bot takes a level the server sets (`WantedSet`, logged) and reports it back, and logs its bucket's
//! wanted rules and other players' wanted levels when they change.
//! `--stance crouch|cover|sit:HEX|drive-by` (SixM v0.2, protocol 24): crouches, is in cover, sits in that scenario type
//! (said on join and every 10 s) or, with `--vehicle` or `--ride-with`, aims `--weapon` out of the vehicle to its left.
//! `--weapon-look HEX,...`: what is fitted to `--weapon`. Every bot logs others' seats, attachments, cover and drive-bys.
//! `--vehicle-colours P,S,PE,W` (B102): the car's paint indices (primary, secondary, pearlescent, wheel)
//! sent with the vehicle part; without it the bot sends none and receivers keep the car's own colours.
//! `--ambient-host N` (B99): offers to host ambient sync and, once the server picks it, reports N fake
//! cars circling 20-140 m around it at 5 Hz. Every bot logs the ambient host and how many ambient
//! entities it received (needs a server with `ambient = true` / `--ambient`).
//! `--ambient-models HEX,HEX,...` (B118) gives the fake cars real vehicle models, cycled by key (default 0, which
//! a real game can't spawn). `--ambient-paths DIR` (B113): the fake cars follow the path files in DIR instead
//! (bot path format, e.g. B107's `revived-server --record` files from a drive), in world coordinates, looping:
//! car i drives file i % F, started (i / F) * 7 s later, so N cars over F files spread along the same roads. A
//! file's own vehicle model wins over --ambient-models. `--ambient-swap-every S` makes key 0 a different car every S seconds: the next model
//! in the list, on the opposite side of its ring, as when the host's game reuses a handle (A106).
//! `--weapon HEX` (B103/A78): holds that weapon (PlayerState.weapon); `--shoot-every S`: fires a shot along
//! its heading every S seconds (Event::Shot from head height, slightly downward). B112: it aims (flags::AIMING, the
//! body turned to the aim, PlayerState::aim) from 0.5 s before each shot to 0.5 s after, and sets FIRING on the
//! shot's tick. `--shoot-at NAME_OR_ID` aims and shoots at that player's last snapshot position instead.
//! `--hit-target NAME_OR_ID` (B108/A79): reports a hit on that player every `--hit-every S` seconds (default 1)
//! for `--hit-damage N` (default 25, the game's health units; a full bar is ~200), as a shooter's client does.
//! A number is a player id, anything else a name looked up in the roster. The bot logs hits reported on it.
//! `--vehicle` (A70): in a car (seat 0, the driver) from `--drive-from` to `--drive-to` seconds after
//! joining; HEX32 is the car's model (low 32 bits), 0 = any car the receiver has loaded. `--speed`:
//! circle speed (default 1.5 m/s).
//! `--vehicle-shape client` (B101): send the vehicle part the way the real client (RealGame, 0.0.35+) fills it:
//! velocity = the player's position delta, smoothed over ~100 ms (RealGame::track_velocity: jumps over 100 m/s
//! read as 0); angular velocity, steer and pedals 0. `client-0.0.34`: as builds up to 0.0.34 did, every
//! velocity 0. `bot` (default) keeps the path's exact velocity. Applies to `--vehicle` and to path files with
//! vehicle columns.
//! `--ride-with NAME_OR_ID` (B125/A125): rides as a passenger in that player's car. While the player is in a
//! car, the bot reports itself in the same car (model, position, rotation, velocity of the car as the bot last
//! saw it, so it trails the driver by the link's delay as a real passenger's copy does) at `--ride-seat N`
//! (default 2, the front passenger as a client sends it: 0 is the driver, any other seat is its slot + 1, so slot 1
//! is 2; 0 is never reported by a passenger). While the player is
//! on foot or unknown, the bot does what it would do without the flag. `--ride-lag-ms MS` uses the car as seen
//! that long ago instead, like a passenger game whose copy of the car runs behind (A125: the driver's game
//! accepts a passenger within 4 m plus 0.6 s of travel). It logs getting in and out.
//! `--model` reports that player model (low 32 bits of the 64-bit hash, hex) for A77 tests.
//! `--state-every S` (SixM v0.2, protocol 2): every S seconds the bot writes `bot.counter` (1, 2, 3, ...) to its own
//! player state bag. Every bot keeps a state view (revisions, refusals) and its status line lists each player's
//! last `bot.counter` it holds, so bots on a lossy link can be checked for agreement with each other.
//! `--state-count N` stops after writing N (so the others can be checked once everything has arrived).
//! ```
//! `--die-at S` (A74/A75 row 2): S seconds after joining the bot reports DEAD with health 0 and stays
//! where it fell; `--respawn-after S` brings it back alive S seconds later, 8 m from where it died
//! (its path shifted), as a respawn looks to other players.
//! SixM v0.2 (protocol 7): the bot takes its health and armor from the server's Health events (and says it applied
//! them), logs every Health, Death and Respawn, and, once the server has it dead and `--respawn-after` is given, asks
//! to respawn (8 m from where it is) every second until the server agrees (after `respawn_delay_ms`).
//! `--latency-ms`/`--jitter-ms`/`--loss` simulate a bad link (A75 row 6): every packet in either
//! direction is dropped with probability FRACTION (0..1), else held for MS +- jitter before it is
//! sent or handed to the link. `--seed` makes the drops repeatable (default 1). `--bandwidth-kbit` caps each
//! direction at that rate, IP and UDP headers included: packets queue for up to `--queue-ms` (default 100), then drop.
//! `--vanish-at S` (B109): S s after joining, stops sending and reading anything, no Bye, like a crashed larp.
//! `--return-after S`: S s later it comes back from a new port under the same name (B106's takeover).
//! `--rejoin-after S` (SixM): when the server ends the session (shutdown Bye, another Bye or 10 s of silence), waits
//! S s and joins again as a new client from a new port, forgetting the old roster and peers. Without it the bot exits 4.
//! `--cheat KIND` (SixM v0.8): behaves like a cheating client so the anticheat can be checked end to end:
//! `teleport` (jumps 2 km every 2 s), `speed` (runs at 70 m/s on foot), `health` (reports health 255 and armor
//! 250), `events` (sends 40 network events every 50 ms), `entities` (networks 20 vehicles a second). Several are
//! comma-separated.
//! `--mods NAME[=SHA256HEX],...` (SixM v0.5): the client mods the bot reports to a server with a mod policy (default
//! none; without a checksum the bot reports one made from the name). `--mods silent` never answers.
//! `--game-host NAME[/VERSION][@BUILD][+addons]` (protocol 29): what the bot says its game runs on, such as
//! `larp/1.3.1@1.0.2.1` (default `bot`).
//! `--addons MODS_DIR` (SixM v0.5): puts the server's add-on vehicles, maps and clothing in this mods folder before the
//! join, says when the server's change, and takes them out on the way out (docs/sixm/addons.md).
//! `--path` replays a path file (format in revived-net `path`: `t x y z heading move [veh…]`),
//! looping. Without it the bot walks a 10 m circle round `--circle` (default 0,0,0).
//! `--exe-sha256` is the larp.exe hash to present when the server has a build check.
//! `--identity FILE` (SixM v0.3) uses that key file (created when missing) as the bot's identity; without it a
//! bot's key is fixed by its name, so a restarted bot is the same player (test use only: anyone can compute it).
//! `--seconds` stops after N seconds (0 = run until killed). `--chat` says TEXT once joined.
//! `--net-event NAME[=TEXT]` (SixM v0.4, protocol 5) sends TriggerServerEvent NAME (with TEXT as its one argument)
//! once joined; `--listen NAME,...` registers server events the bot logs when they arrive (others are counted and
//! dropped, as a client without a registered handler does).
//! `--client-scripts on|DIR` (SixM v0.4, protocol 6) downloads the server's client scripts and runs them as a
//! player's game would, against a stand-in game whose local player is the bot (keeping downloads in DIR, or in
//! memory with `on`). Script output is logged as `script: ...`.
//! SixM: `--card-answer JSON` fills in the form of a script's `deferrals.presentCard`; given again, the next form.
//!
//! Logs go to stdout. Exit code 0 on a clean stop, 3 if refused, 4 if the server went silent, 5 if its key is not --server-key.

mod addons; // SixM v0.5
mod files; // SixM v0.4

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use revived_net::path::Path;
use revived_net::proto::host::{host_features, HostInfo};
use revived_net::proto::mods::ModEntry;
use revived_net::proto::{parse_hex32, sha256, Event};
use revived_net::secure::Dialed;
use revived_net::{ClientConfig, ClientLink, LinkEvent, Socket};

const USAGE: &str = "usage: revived-bot [--server HOST:PORT] [--relay HOST:PORT] [--server-key HEX] [--card-answer JSON]... [--local-bind IP] [--name NAME] [--password PW] [--path FILE] \
[--identity FILE] [--circle X,Y,Z] [--offset X,Y,Z] [--exe-sha256 HEX] [--seconds N] [--chat TEXT] [--mods NAME[=SHA256],...|silent] [--game-host NAME[/VERSION][@BUILD][+addons]] [--addons MODS_DIR] \
[--latency-ms MS] [--jitter-ms MS] [--loss FRACTION] [--seed N] [--bandwidth-kbit N [--queue-ms MS]] [--die-at S] [--respawn-after S] [--rejoin-after S] [--model HEX32] [--speed M/S] [--vehicle HEX32 --drive-from S --drive-to S] [--vehicle-shape bot|client|client-0.0.34] [--outfit H:V,...] [--weapon HEX --shoot-every S [--shoot-at NAME_OR_ID]] [--hit-target NAME_OR_ID --hit-every S --hit-damage N] [--vehicle-colours P,S,PE,W] [--vehicle-class TYPE] [--engine on|off] [--lights off|on|high] [--indicators left|right|hazard] [--siren on|silent] [--back-weapons HEX,HEX] [--wanted N] [--stance crouch|cover|sit:HEX|drive-by] [--weapon-look HEX,...] [--ambient-host N] [--ambient-models HEX32,...] [--ambient-swap-every S] [--ambient-paths DIR] [--ride-with NAME_OR_ID [--ride-seat N] [--ride-lag-ms MS]] [--state-every S [--state-count N]] [--net-event NAME[=TEXT]] [--listen NAME,...] [--client-scripts on|DIR] [--cheat KIND,...] [--voice-tone HZ [--voice-target N]] [--voice-range M] [--voice-channel N] [--voice-listen on]";
const SEND_EVERY_US: u64 = 50_000;

struct Args {
    server: SocketAddr,
    /// SixM: a relay to try hole punching through, and to join through if the direct path stays silent.
    relay: Option<SocketAddr>,
    /// SixM (protocol 27): the key the server must prove; `None`: any.
    server_key: Option<[u8; 32]>,
    /// SixM: the answers to the server's forms, in turn; the last one again for the rest.
    card_answers: Vec<String>,
    bind: SocketAddr,
    name: String,
    password: String,
    /// SixM v0.3: who the bot is. Fixed by its name unless `--identity FILE` names a key file.
    identity: revived_net::Identity,
    path: Path,
    exe: [u8; 32],
    /// SixM v0.5: the mods to report; `None` = never answer.
    mods: Option<Vec<ModEntry>>,
    game_host: HostInfo,
    /// SixM v0.5: a mods folder to place the server's add-ons in (`addons`).
    addons: Option<std::path::PathBuf>,
    seconds: f64,
    chat: Option<String>,
    /// SixM v0.8: `--cheat` kinds.
    cheat: Vec<String>,
    /// SixM v0.4: a TriggerServerEvent to send once joined (name, optional text argument).
    net_event: Option<(String, Option<String>)>,
    /// SixM v0.4: server events the bot's "scripts" registered.
    listen: Vec<String>,
    /// SixM v0.4: run the server's client scripts (Some(None): downloads in memory; Some(Some(dir)): kept there).
    client_scripts: Option<Option<std::path::PathBuf>>,
    bad: BadLink,
    die_at: Option<f64>,
    /// B109: go silent this long after joining, and come back this long after that.
    vanish_at: Option<f64>,
    return_after: Option<f64>,
    /// SixM: after the server closes the session (shutdown, other Bye or silence), join again this long after.
    rejoin_after: Option<f64>,
    respawn_after: Option<f64>,
    model: u32,
    vehicle: Option<(u32, f64, f64)>,
    /// B101: send the vehicle part as a real client build does.
    shape: Shape,
    outfit: Vec<[u32; 2]>,
    /// SixM v0.2 (protocol 25): (engine off, `light_bits`) of the bot's vehicle, when a flag named them.
    lights: Option<(bool, u8)>,
    back_weapons: Vec<u32>,
    weapon: u32,
    shoot_every: Option<f64>,
    /// B112: aim and shoot at this player (name or id).
    shoot_at: Option<String>,
    /// B108: (target name or id, every s, damage).
    hit: Option<(String, f64, u16)>,
    colours: Option<[u8; 4]>,
    /// SixM v0.2 (protocol 11): `--vehicle-class`, one of `revived_proto::veh_class`.
    veh_class: Option<u8>,
    /// SixM v0.2 (protocol 17): `--wanted`.
    wanted: u8,
    /// SixM v0.2 (protocol 24): `--stance` as state flags and a scenario type (0 = none), and `--weapon-look`.
    stance: (u16, u32),
    weapon_look: Option<Vec<u32>>,
    ambient_host: u16,
    /// SixM v0.2: write `bot.counter` to our player bag this often (seconds, 0 = never).
    state_every: f64,
    state_count: i64,
    /// B118: models for the fake cars (cycled by key), and key 0's swap period in seconds.
    ambient_models: Vec<u32>,
    ambient_swap_every: Option<f64>,
    /// B113: paths for the fake cars (empty = rings round the bot).
    ambient_paths: Vec<Path>,
    /// B125: ride in this player's car (name or id), at this seat, using its car as seen this long ago (us).
    ride: Option<(String, u8, u64)>,
    /// SixM v0.3 (protocol 9): talk a steady tone of this pitch (Hz), to this voice target (0 = proximity), with
    /// this proximity range and legacy channel; and log what voice the bot hears.
    voice_tone: Option<f32>,
    voice_target: u8,
    voice_range: Option<f32>,
    voice_channel: u32,
    voice_listen: bool,
}

/// Simulated bad link: drop, delay and jitter, both directions.
struct BadLink {
    latency_us: u64,
    jitter_us: u64,
    loss: f64,
    rng: u64,
    dropped: u64,
    /// Bits a second each way (0: no limit), the longest queue, and when each direction (out, in) is free again.
    bps: u64,
    queue_us: u64,
    free_us: [u64; 2],
}

impl BadLink {
    fn active(&self) -> bool {
        self.latency_us > 0 || self.jitter_us > 0 || self.loss > 0.0 || self.bps > 0
    }
    fn next(&mut self) -> f64 {
        // xorshift64*
        self.rng ^= self.rng >> 12;
        self.rng ^= self.rng << 25;
        self.rng ^= self.rng >> 27;
        (self.rng.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 11) as f64 / (1u64 << 53) as f64
    }
    /// None = dropped, Some(when) = deliver at that time.
    fn due(&mut self, now_us: u64, incoming: bool, p: &revived_net::proto::Packet) -> Option<u64> {
        let mut now_us = now_us;
        if self.bps > 0 {
            let free = &mut self.free_us[usize::from(incoming)];
            let start = now_us.max(*free);
            if start - now_us > self.queue_us {
                self.dropped += 1;
                return None;
            }
            let bytes = p.encode().map_or(0, |b| b.len() + 28) as u64;
            *free = start + bytes * 8_000_000 / self.bps;
            now_us = *free;
        }
        if self.loss > 0.0 && self.next() < self.loss {
            self.dropped += 1;
            return None;
        }
        let j = if self.jitter_us > 0 { ((self.next() * 2.0 - 1.0) * self.jitter_us as f64) as i64 } else { 0 };
        Some(now_us + (self.latency_us as i64 + j).max(0) as u64)
    }
}

/// Packets held by the bad link, delivered once due.
struct Held(Vec<(u64, revived_net::proto::Packet)>);

impl Held {
    fn take_due(&mut self, now_us: u64) -> Vec<revived_net::proto::Packet> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.0.len() {
            if self.0[i].0 <= now_us {
                out.push(self.0.swap_remove(i).1);
            } else {
                i += 1;
            }
        }
        out
    }
}

fn xyz(s: &str) -> Result<[f64; 3], String> {
    let v: Vec<f64> = s.split(',').map(|x| x.trim().parse::<f64>()).collect::<Result<_, _>>().map_err(|_| format!("{s:?}: expected X,Y,Z"))?;
    v.try_into().map_err(|_| format!("{s:?}: expected X,Y,Z"))
}

fn parse_args(argv: &[String]) -> Result<Args, String> {
    let mut server = "127.0.0.1:7777".to_string();
    let mut relay: Option<String> = None;
    let mut server_key = None;
    let mut card_answers = Vec::new();
    let mut local_bind = None;
    let (mut name, mut password) = ("bot".to_string(), String::new());
    let (mut path_file, mut circle, mut offset) = (None, [0.0; 3], [0.0; 3]);
    let mut mods = Some(Vec::new());
    let mut game_host = HostInfo::new("bot", "", "", 0);
    let mut addons = None;
    let (mut exe, mut seconds, mut chat) = ([0u8; 32], 0.0, None);
    let (mut die_at, mut respawn_after, mut model) = (None, None, 0u32);
    let (mut vanish_at, mut return_after, mut rejoin_after) = (None, None, None);
    let (mut speed, mut veh, mut drive_from, mut drive_to) = (1.5f64, None, 0.0f64, f64::MAX);
    let mut outfit: Vec<[u32; 2]> = Vec::new();
    let (mut weapon, mut shoot_every, mut shoot_at) = (0u32, None, None);
    let (mut hit_target, mut hit_every, mut hit_damage) = (None, 1.0f64, 25u16);
    let mut colours = None;
    let mut veh_class = None;
    let mut lights: Option<(bool, u8)> = None;
    let mut back_weapons = Vec::new();
    let mut wanted = 0u8;
    let mut stance = (0u16, 0u32);
    let mut weapon_look = None;
    let mut ambient_host = 0u16;
    let mut state_every = 0.0f64;
    let mut state_count = i64::MAX;
    let (mut ambient_models, mut ambient_swap_every) = (Vec::new(), None);
    let mut ambient_paths = Vec::new();
    let (mut ride_with, mut ride_seat, mut ride_lag_us) = (None, 2u8, 0u64);
    let mut shape = Shape::Bot;
    let mut identity_file = None;
    let (mut net_event, mut listen) = (None, Vec::new());
    let mut cheat: Vec<String> = Vec::new();
    let mut client_scripts = None;
    let (mut voice_tone, mut voice_target, mut voice_range, mut voice_channel, mut voice_listen) = (None, 0u8, None, 0u32, false);
    let mut bad = BadLink { latency_us: 0, jitter_us: 0, loss: 0.0, rng: 1, dropped: 0, bps: 0, queue_us: 100_000, free_us: [0; 2] };
    let ms = |f: &str, v: &str| -> Result<u64, String> {
        let x: f64 = v.parse().map_err(|_| format!("{f}: {v:?} is not a number"))?;
        if x < 0.0 { return Err(format!("{f}: must be >= 0")); }
        Ok((x * 1000.0) as u64)
    };
    let mut i = 0;
    while i < argv.len() {
        let flag = argv[i].as_str();
        if flag == "-h" || flag == "--help" {
            return Err(USAGE.into());
        }
        let v = argv.get(i + 1).ok_or(format!("{flag} needs a value\n{USAGE}"))?.clone();
        match flag {
            "--server" => server = v,
            "--relay" => relay = Some(v),
            "--card-answer" => card_answers.push(v),
            "--server-key" => server_key = Some(revived_net::proto::parse_hex32(&v).ok_or("--server-key: expected 64 hex digits")?),
            "--local-bind" => local_bind = Some(v.parse::<IpAddr>().map_err(|_| "--local-bind: expected a numeric IP address")?),
            "--name" => name = v,
            "--password" => password = v,
            // SixM v0.3: a key file (created when missing), like a player's; default: a key fixed by the name.
            "--identity" => identity_file = Some(v),
            "--path" => path_file = Some(v),
            "--circle" => circle = xyz(&v)?,
            "--offset" => offset = xyz(&v)?,
            "--exe-sha256" => exe = parse_hex32(&v).ok_or("--exe-sha256: expected 64 hex digits")?,
            "--seconds" => seconds = v.parse().map_err(|_| format!("--seconds: {v:?} is not a number"))?,
            "--game-host" => game_host = parse_game_host(&v)?,
            "--mods" => mods = if v == "silent" { None } else { Some(parse_mods(&v)?) },
            "--addons" => addons = Some(std::path::PathBuf::from(v)),
            "--chat" => chat = Some(v),
            "--net-event" => {
                net_event = Some(match v.split_once('=') {
                    Some((n, t)) => (n.to_string(), Some(t.to_string())),
                    None => (v.clone(), None),
                })
            }
            "--cheat" => {
                cheat = v.split(',').map(|k| k.trim().to_ascii_lowercase()).filter(|k| !k.is_empty()).collect();
                if let Some(k) = cheat.iter().find(|k| !["teleport", "speed", "health", "events", "entities"].contains(&k.as_str())) {
                    return Err(format!("--cheat: unknown kind {k:?} (teleport, speed, health, events, entities)"));
                }
            }
            "--listen" => listen = v.split(',').map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).collect(),
            "--voice-tone" => voice_tone = Some(v.parse::<f32>().ok().filter(|h| (50.0..=8000.0).contains(h)).ok_or_else(|| format!("--voice-tone: {v:?} is not 50-8000 Hz"))?),
            "--voice-target" => voice_target = v.parse().ok().filter(|t| *t <= 30).ok_or_else(|| format!("--voice-target: {v:?} is not 0-30"))?,
            "--voice-range" => voice_range = Some(v.parse::<f32>().ok().filter(|r| (0.0..=1000.0).contains(r)).ok_or_else(|| format!("--voice-range: {v:?} is not 0-1000 m"))?),
            "--voice-channel" => voice_channel = v.parse().map_err(|_| format!("--voice-channel: {v:?} is not a channel number"))?,
            "--voice-listen" => voice_listen = v == "on" || v == "true" || v == "1",
            "--client-scripts" => client_scripts = Some(if v == "on" { None } else { Some(std::path::PathBuf::from(&v)) }),
            "--latency-ms" => bad.latency_us = ms(flag, &v)?,
            "--jitter-ms" => bad.jitter_us = ms(flag, &v)?,
            "--bandwidth-kbit" => bad.bps = v.parse::<u64>().map_err(|_| format!("--bandwidth-kbit: {v:?} is not a number"))? * 1000,
            "--queue-ms" => bad.queue_us = v.parse::<u64>().map_err(|_| format!("--queue-ms: {v:?} is not a number"))? * 1000,
            "--loss" => {
                bad.loss = v.parse().map_err(|_| format!("--loss: {v:?} is not a number"))?;
                if !(0.0..=1.0).contains(&bad.loss) {
                    return Err("--loss: expected a fraction from 0 to 1".into());
                }
            }
            "--weapon" => weapon = u32::from_str_radix(v.trim_start_matches("0x"), 16).map_err(|_| format!("--weapon: {v:?} is not hex"))?,
            "--shoot-every" => shoot_every = Some(v.parse::<f64>().map_err(|_| format!("--shoot-every: {v:?} is not a number"))?.max(0.1)),
            "--shoot-at" => shoot_at = Some(v),
            "--hit-target" => hit_target = Some(v),
            "--hit-every" => hit_every = v.parse::<f64>().map_err(|_| format!("--hit-every: {v:?} is not a number"))?.max(0.05),
            "--hit-damage" => hit_damage = v.parse().map_err(|_| format!("--hit-damage: {v:?} is not 0-65535"))?,
            "--vehicle-colours" => colours = Some(parse_colours(&v)?),
            "--vehicle-class" => {
                veh_class = Some(revived_net::proto::veh_class::from_fivem_name(&v).ok_or_else(|| format!("--vehicle-class: {v:?} is not automobile, bike, boat, heli, plane, submarine, trailer or train"))?)
            }
            "--engine" | "--lights" | "--indicators" | "--siren" => {
                use revived_net::proto::light_bits as l;
                let (engine_off, bits) = lights.get_or_insert((false, 0));
                match (flag, v.as_str()) {
                    ("--engine", "on") => *engine_off = false,
                    ("--engine", "off") => *engine_off = true,
                    ("--lights", "off") => *bits |= l::OFF,
                    ("--lights", "on") => *bits |= l::ON,
                    ("--lights", "high") => *bits |= l::ON | l::FULLBEAM,
                    ("--indicators", "left") => *bits |= l::LEFT,
                    ("--indicators", "right") => *bits |= l::RIGHT,
                    ("--indicators", "hazard") => *bits |= l::LEFT | l::RIGHT,
                    ("--siren", "on") => *bits |= l::SIREN,
                    ("--siren", "silent") => *bits |= l::SIREN | l::SIREN_MUTED,
                    _ => return Err(format!("{flag}: {v:?} is not one of its values (see the usage line)")),
                }
            }
            "--back-weapons" => {
                for w in v.split(',').filter(|x| !x.trim().is_empty()) {
                    back_weapons.push(u32::from_str_radix(w.trim().trim_start_matches("0x"), 16).map_err(|_| format!("--back-weapons: {w:?} is not hex"))?);
                }
                if back_weapons.len() > revived_net::proto::MAX_BACK_WEAPONS {
                    return Err(format!("--back-weapons: at most {}", revived_net::proto::MAX_BACK_WEAPONS));
                }
            }
            "--stance" => {
                use revived_net::proto::flags;
                stance = match v.split_once(':') {
                    None if v == "crouch" => (flags::CROUCHING, 0),
                    None if v == "cover" => (flags::IN_COVER, 0),
                    None if v == "drive-by" => (flags::DRIVE_BY, 0),
                    Some(("sit", h)) => (0, hex32(h).filter(|h| *h != 0).ok_or_else(|| format!("--stance: {h:?} is not a hex scenario type"))?),
                    _ => return Err(format!("--stance: {v:?} is not crouch, cover, sit:HEX or drive-by")),
                }
            }
            "--weapon-look" => {
                let items: Option<Vec<u32>> = v.split(',').filter(|h| !h.is_empty()).map(hex32).collect();
                weapon_look = Some(items.filter(|i| i.len() <= revived_net::proto::MAX_WEAPON_LOOK).ok_or_else(|| format!("--weapon-look: {v:?} is not up to 16 hex hashes"))?);
            }
            "--wanted" => {
                wanted = v.parse().ok().filter(|l| *l <= revived_net::proto::MAX_WANTED_LEVEL).ok_or_else(|| format!("--wanted: {v:?} is not 0-6"))?
            }
            "--state-every" => state_every = v.parse().ok().filter(|s: &f64| *s > 0.0).ok_or_else(|| format!("--state-every: {v:?} is not a positive number of seconds"))?,
            "--state-count" => state_count = v.parse().map_err(|_| format!("--state-count: {v:?} is not a count"))?,
            "--ambient-host" => ambient_host = v.parse().map_err(|_| format!("--ambient-host: {v:?} is not a count"))?,
            "--ambient-models" => {
                for m in v.split(',').filter(|x| !x.trim().is_empty()) {
                    ambient_models.push(u32::from_str_radix(m.trim().trim_start_matches("0x"), 16).map_err(|_| format!("--ambient-models: {m:?} is not hex"))?);
                }
            }
            "--ambient-paths" => ambient_paths = load_paths(std::path::Path::new(&v))?,
            "--ambient-swap-every" => {
                ambient_swap_every = Some(v.parse::<f64>().map_err(|_| format!("--ambient-swap-every: {v:?} is not a number"))?.max(0.2))
            }
            "--ride-with" => ride_with = Some(v),
            "--ride-seat" => {
                ride_seat = v.parse().map_err(|_| format!("--ride-seat: {v:?} is not a seat number"))?;
                if ride_seat == 0 || ride_seat == 0xff {
                    return Err("--ride-seat: 0 is the driver's seat; a passenger seat is 1..=254".into());
                }
            }
            "--ride-lag-ms" => ride_lag_us = ms(flag, &v)?,
            "--outfit" => {
                for item in v.split(',').filter(|x| !x.trim().is_empty()) {
                    let (h, var) = item.trim().split_once(':').ok_or(format!("--outfit: {item:?} is not HASH:VARIANT"))?;
                    let h = u32::from_str_radix(h.trim_start_matches("0x"), 16).map_err(|_| format!("--outfit: {h:?} is not hex"))?;
                    let var = var.parse::<u32>().map_err(|_| format!("--outfit: {var:?} is not a number"))?;
                    outfit.push([h, var]);
                }
            }
            "--speed" => speed = v.parse().map_err(|_| format!("--speed: {v:?} is not a number"))?,
            "--vehicle" => veh = Some(u32::from_str_radix(v.trim_start_matches("0x"), 16).map_err(|_| format!("--vehicle: {v:?} is not hex"))?),
            "--vehicle-shape" => {
                shape = match v.as_str() {
                    "client" => Shape::Client,
                    "client-0.0.34" => Shape::Client034,
                    "bot" => Shape::Bot,
                    _ => return Err(format!("--vehicle-shape: expected bot, client or client-0.0.34, got {v:?}")),
                }
            }
            "--drive-from" => drive_from = v.parse().map_err(|_| format!("--drive-from: {v:?} is not a number"))?,
            "--drive-to" => drive_to = v.parse().map_err(|_| format!("--drive-to: {v:?} is not a number"))?,
            "--model" => model = u32::from_str_radix(v.trim_start_matches("0x"), 16).map_err(|_| format!("--model: {v:?} is not hex"))?,
            "--vanish-at" => vanish_at = Some(v.parse::<f64>().map_err(|_| format!("--vanish-at: {v:?} is not a number"))?.max(0.0)),
            "--return-after" => return_after = Some(v.parse::<f64>().map_err(|_| format!("--return-after: {v:?} is not a number"))?.max(0.0)),
            "--rejoin-after" => rejoin_after = Some(v.parse::<f64>().map_err(|_| format!("--rejoin-after: {v:?} is not a number"))?.max(0.0)),
            "--die-at" => die_at = Some(v.parse::<f64>().map_err(|_| format!("--die-at: {v:?} is not a number"))?),
            "--respawn-after" => {
                respawn_after = Some(v.parse::<f64>().map_err(|_| format!("--respawn-after: {v:?} is not a number"))?)
            }
            "--seed" => bad.rng = v.parse::<u64>().map_err(|_| format!("--seed: {v:?} is not a whole number"))?.max(1),
            _ => return Err(format!("unknown argument {flag:?}\n{USAGE}")),
        }
        i += 2;
    }
    let server = server.to_socket_addrs().map_err(|e| format!("--server {server}: {e}"))?.next().ok_or("--server: no address")?;
    let relay = match relay {
        Some(r) => Some(r.to_socket_addrs().map_err(|e| format!("--relay {r}: {e}"))?.find(|a| a.is_ipv4() == server.is_ipv4()).ok_or("--relay: no address of --server's family")?),
        None => None,
    };
    let bind = SocketAddr::new(local_bind.unwrap_or_else(|| match server {
        SocketAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        SocketAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    }), 0);
    if bind.is_ipv4() != server.is_ipv4() {
        return Err("--local-bind: address family must match --server".into());
    }
    let mut path = match path_file {
        Some(f) => {
            let text = std::fs::read_to_string(&f).map_err(|e| format!("can't read {f}: {e}"))?;
            Path::parse(&text).map_err(|e| format!("{f}: {e}"))?
        }
        None => Path::circle(circle, if veh.is_some() { 25.0 } else { 10.0 }, speed),
    };
    path.offset(offset);
    let identity = match identity_file {
        Some(f) => revived_net::Identity::load_or_create(std::path::Path::new(&f)).map_err(|e| format!("--identity {f}: {e}"))?.0,
        None => revived_net::Identity::for_bot(&name),
    };
    Ok(Args { server, relay, server_key, card_answers, bind, name, password, identity, path, exe, mods, game_host, addons, seconds, chat, cheat, net_event, listen, client_scripts, bad, die_at, vanish_at, return_after, rejoin_after, respawn_after, model, vehicle: veh.map(|m| (m, drive_from, drive_to)), shape, outfit, lights, back_weapons, weapon, shoot_every, shoot_at, hit: hit_target.map(|t| (t, hit_every, hit_damage)), colours, veh_class, wanted, stance, weapon_look, ambient_host, state_every, state_count, ambient_models, ambient_swap_every, ambient_paths, ride: ride_with.map(|r| (r, ride_seat, ride_lag_us)), voice_tone, voice_target, voice_range, voice_channel, voice_listen })
}

/// B113: every readable path file directly in `dir`, by file name. Errors if there is none.
fn load_paths(dir: &std::path::Path) -> Result<Vec<Path>, String> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .map_err(|e| format!("--ambient-paths {}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    let mut out = Vec::new();
    for f in files {
        let Ok(text) = std::fs::read_to_string(&f) else { continue };
        match Path::parse(&text) {
            Ok(p) if p.len() >= 2 => out.push(p),
            Ok(_) => {}
            Err(e) => return Err(format!("--ambient-paths {}: {e}", f.display())),
        }
    }
    if out.is_empty() {
        return Err(format!("--ambient-paths {}: no path files with 2+ keyframes", dir.display()));
    }
    Ok(out)
}

/// B113: N cars along `paths` (see `--ambient-paths`), `t` seconds in.
fn path_traffic(paths: &[Path], n: u16, t: f64, models: &[u32]) -> Vec<revived_net::proto::AmbientEntity> {
    use revived_net::proto::{ambient_flags, AmbientEntity, AmbientKind};
    if paths.is_empty() {
        return Vec::new();
    }
    (0..n)
        .map(|i| {
            let f = i as usize % paths.len();
            let s = paths[f].sample(t + (i as usize / paths.len()) as f64 * 7.0);
            let (pos, rot, vel, model) = match s.vehicle {
                Some(v) => (v.pos, v.rot, v.vel, v.model),
                None => {
                    let h = s.heading;
                    (s.pos, [0.0, 0.0, (h / 2.0).sin(), (h / 2.0).cos()], s.vel, 0)
                }
            };
            let model = if model != 0 || models.is_empty() { model } else { models[i as usize % models.len()] };
            AmbientEntity { key: i, kind: AmbientKind::Vehicle, model, pos, rot, vel, flags: ambient_flags::DRIVEN }
        })
        .collect()
}

/// B99 `--ambient-host N`: N cars on rings 20-140 m around `centre`, driving round at 8-15 m/s. B118: models
/// cycled by key from `models` (0 if empty); with `swap_every`, key 0 becomes another car every so many seconds.
fn fake_traffic(centre: [f64; 3], n: u16, t: f64, models: &[u32], swap_every: Option<f64>) -> Vec<revived_net::proto::AmbientEntity> {
    use revived_net::proto::{ambient_flags, AmbientEntity, AmbientKind};
    (0..n)
        .map(|i| {
            let r = 20.0 + (i % 7) as f64 * 20.0;
            let speed = 8.0 + (i % 8) as f64;
            let swaps = match swap_every {
                Some(s) if i == 0 => (t / s).floor() as usize,
                _ => 0,
            };
            let model = if models.is_empty() { 0 } else { models[(i as usize + swaps) % models.len()] };
            let a = i as f64 * 2.399 + t * speed / r + swaps as f64 * std::f64::consts::PI;
            let (sa, ca) = a.sin_cos();
            let h = (a + std::f64::consts::FRAC_PI_2) as f32;
            AmbientEntity {
                key: i,
                kind: AmbientKind::Vehicle,
                model,
                pos: [centre[0] + r * ca, centre[1] + r * sa, centre[2]],
                rot: [0.0, 0.0, (h / 2.0).sin(), (h / 2.0).cos()],
                vel: [(-sa * speed) as f32, (ca * speed) as f32, 0.0],
                flags: ambient_flags::DRIVEN,
            }
        })
        .collect()
}

/// SixM v0.2 (protocol 25): `bot_ext` with the engine and lights of `--engine`, `--lights`, `--indicators` and `--siren`.
fn bot_lit(mut x: revived_net::proto::VehicleExt, lights: Option<(bool, u8)>) -> revived_net::proto::VehicleExt {
    if let Some((engine_off, bits)) = lights {
        x.set(revived_net::proto::ext_bits::ENGINE_ON, !engine_off);
        x.lights = bits;
    }
    x
}

/// SixM v0.2 (protocol 11): what `--vehicle-class` sends `secs` after setting off at velocity `vel`.
fn bot_ext(class: u8, secs: f64, vel: [f32; 3]) -> revived_net::proto::VehicleExt {
    use revived_net::proto::{ext_bits, gear, veh_class, VehicleExt};
    let speed = vel[0].hypot(vel[1]);
    let mut x = VehicleExt::default();
    x.set(ext_bits::ENGINE_ON, true);
    if class == veh_class::PLANE {
        x.gear = if secs < 3.0 { gear::DEPLOYED } else if secs < 5.0 { gear::CLOSING } else { gear::RETRACTED };
        x.set_rotor_speed(1.0);
    } else if veh_class::is_rotorcraft(class) {
        x.set_rotor_speed((secs / 4.0) as f32);
        x.main_rotor = 250;
        x.tail_rotor = 250;
    } else if veh_class::is_boat(class) {
        x.set(ext_bits::ANCHORED, speed < 0.1);
    } else if veh_class::is_train(class) {
        x.track = 0;
        x.carriage = 0;
        x.cruise = speed.min(revived_net::proto::MAX_TRAIN_SPEED);
        x.set(ext_bits::TRAIN_FORWARD, true);
    }
    x
}

/// SixM v0.2 (protocol 11): a log line's words for a vehicle's state.
fn describe_ext(class: u8, x: &revived_net::proto::VehicleExt) -> String {
    use revived_net::proto::{ext_bits, veh_class};
    use revived_net::proto::light_bits;
    let name = veh_class::fivem_name(class).unwrap_or("vehicle");
    let mut s = format!("{name}: gear {} rotor {:.2} engine {}", if x.gear == 0xff { "-".to_string() } else { x.gear.to_string() }, x.rotor_speed(), if x.has(ext_bits::ENGINE_ON) { "on" } else { "off" });
    if x.has(ext_bits::ANCHORED) {
        s += " anchored";
    }
    if x.carriage != 0xff {
        s += &format!(" track {} carriage {} cruise {:.1}", x.track, x.carriage, x.cruise);
    }
    s += match x.headlights() {
        light_bits::OFF => " lights off",
        light_bits::ON => " lights on",
        _ => "",
    };
    for (bit, word) in [(light_bits::FULLBEAM, " high beams"), (light_bits::LEFT, " left indicator"), (light_bits::RIGHT, " right indicator"), (light_bits::SIREN, " siren"), (light_bits::SIREN_MUTED, " (muted)")] {
        if x.lit(bit) {
            s += word;
        }
    }
    s
}

/// SixM (protocol 29): `--game-host larp/1.3.1@1.0.2.1+addons`; everything after the name is optional.
fn parse_game_host(v: &str) -> Result<HostInfo, String> {
    let (rest, features) = v.strip_suffix("+addons").map_or((v, 0), |r| (r, host_features::ADDONS));
    let (rest, build) = rest.split_once('@').unwrap_or((rest, ""));
    let (name, version) = rest.split_once('/').unwrap_or((rest, ""));
    let h = HostInfo::new(name, version, build, features);
    if name.is_empty() || (h.name.as_str(), h.version.as_str(), h.build.as_str()) != (name, version, build) {
        return Err(format!("--game-host: expected NAME[/VERSION][@BUILD][+addons] in lower case, got {v:?}"));
    }
    Ok(h)
}

/// SixM v0.5: `--mods a.dll,b.asi=<64 hex digits>`.
fn parse_mods(v: &str) -> Result<Vec<ModEntry>, String> {
    v.split(',')
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(|m| {
            let (name, hash) = match m.split_once('=') {
                Some((n, h)) => (n, parse_hex32(h).ok_or_else(|| format!("--mods: {n}: expected 64 hex digits"))?),
                None => (m, sha256(m.as_bytes())),
            };
            Ok(ModEntry { name: name.into(), sha256: hash })
        })
        .collect()
}

/// `--vehicle-colours P,S,PE,W`: four paint indices, 0..=255 each.
fn parse_colours(v: &str) -> Result<[u8; 4], String> {
    let parts: Vec<&str> = v.split(',').map(str::trim).collect();
    if parts.len() != 4 {
        return Err(format!("--vehicle-colours: {v:?} needs 4 numbers (primary,secondary,pearl,wheel)"));
    }
    let mut c = [0u8; 4];
    for (out, p) in c.iter_mut().zip(&parts) {
        *out = p.parse().map_err(|_| format!("--vehicle-colours: {p:?} is not 0..255"))?;
    }
    Ok(c)
}

/// Server authority from precisely one ClientLink. A new link has no last health,
/// death or respawn request, even if the remote address and player ID are reused.
#[derive(Default)]
struct SessionHealth {
    last: Option<(u8, u8)>,
    dead: bool,
    last_respawn_ask: u64,
}

impl SessionHealth {
    fn reset(&mut self) {
        *self = Self::default();
    }

    fn apply(&self, state: &mut revived_net::proto::PlayerState) {
        use revived_net::proto::flags::DEAD;
        if !state.has(DEAD) {
            if let Some((health, armor)) = self.last {
                state.health = health;
                state.armor = armor;
            }
            if self.dead {
                state.health = 0;
                state.set(DEAD, true);
            }
        }
    }
}

/// SixM v0.4 (protocol 31): what server scripts had this bot do (docs/sixm/player-control.md), laid over the state its
/// path gives. It teleports, turns, freezes and changes its model; the rest it refuses, as a game without it would.
#[derive(Default)]
struct Orders {
    done: u16,
    /// Added to the path since a teleport.
    shift: [f64; 3],
    goto: Option<[f64; 3]>,
    heading: Option<f32>,
    freeze: bool,
    held: Option<[f64; 3]>,
    model: Option<u32>,
}

impl Orders {
    /// The refusal to send, if any.
    fn take(&mut self, rev: u16, order: revived_net::proto::PlayerOrder) -> Option<Event> {
        use revived_net::proto::{order::refuse, PlayerOrder as O};
        self.done = rev;
        match order {
            O::Coords { pos } => (self.goto, self.held) = (Some(pos), None),
            O::Heading { degrees } => self.heading = Some(degrees.to_radians()),
            // Let go, it walks on from where it stood.
            O::Freeze { on } => (self.freeze, self.goto) = (on, self.goto.or(self.held.take())),
            O::Model { model } => self.model = Some(model),
            O::ForgetWarps => {}
            _ => return Some(Event::PlayerOrderRefused { rev, why: refuse::OFF, text: "a bot can't do this".into() }),
        }
        None
    }

    fn apply(&mut self, s: &mut revived_net::proto::PlayerState) {
        let path = s.pos;
        if let Some(to) = self.goto.take() {
            self.shift = std::array::from_fn(|i| to[i] - path[i]);
        }
        let mut at: [f64; 3] = std::array::from_fn(|i| path[i] + self.shift[i]);
        if self.freeze {
            at = *self.held.get_or_insert(at);
            s.vel = [0.0; 3];
        }
        s.pos = at;
        if let Some(v) = &mut s.vehicle {
            v.pos = std::array::from_fn(|i| v.pos[i] + at[i] - path[i]);
        }
        s.heading = self.heading.unwrap_or(s.heading);
        s.model = self.model.unwrap_or(s.model);
    }
}

/// Where the bot is in its scripted death and respawn.
#[derive(Default)]
struct Life {
    /// State at the moment of death (position frozen there while dead).
    fell: Option<revived_net::proto::PlayerState>,
    logged_death: bool,
    logged_respawn: bool,
}

/// The path's state at `since` s after joining, with `--die-at` / `--respawn-after` applied.
fn life_state(path: &Path, die_at: Option<f64>, respawn_after: Option<f64>, since: f64, life: &mut Life) -> revived_net::proto::PlayerState {
    use revived_net::proto::flags;
    let mut s = path.sample(since);
    s.health = 200; // SixM v0.2: a full bar, as the server starts every player
    let Some(die) = die_at else { return s };
    let back = respawn_after.map(|r| die + r);
    if since >= die && back.is_none_or(|b| since < b) {
        let mut dead = *life.fell.get_or_insert(s);
        dead.vel = [0.0; 3];
        dead.health = 0;
        dead.set(flags::DEAD, true);
        if !life.logged_death {
            life.logged_death = true;
            println!("died at ({:.1}, {:.1}, {:.1})", dead.pos[0], dead.pos[1], dead.pos[2]);
        }
        return dead;
    }
    if back.is_some_and(|b| since >= b) {
        s.pos[0] += 8.0;
        if !life.logged_respawn {
            life.logged_respawn = true;
            println!("respawned at ({:.1}, {:.1}, {:.1})", s.pos[0], s.pos[1], s.pos[2]);
        }
    }
    s
}

/// Which vehicle part the bot sends (B101).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    /// The path's exact velocity.
    Bot,
    /// RealGame from 0.0.35 (57cba8e): vel = the player's smoothed position delta, the rest 0.
    Client,
    /// RealGame up to 0.0.34: every velocity 0.
    Client034,
}

/// RealGame::track_velocity (client/src/game/real.rs) on the bot's own sent positions: the position delta
/// per second, eased over ~100 ms; a jump over 100 m/s (teleport, respawn) reads as 0.
#[derive(Default)]
struct VelTrack {
    last: Option<([f64; 3], u64)>,
    vel: [f32; 3],
}

impl VelTrack {
    fn update(&mut self, pos: [f64; 3], t_us: u64) -> [f32; 3] {
        match self.last {
            Some((p, t)) => {
                let dt = t_us.saturating_sub(t) as f64 / 1e6;
                if dt > 0.004 {
                    let d = [(pos[0] - p[0]) / dt, (pos[1] - p[1]) / dt, (pos[2] - p[2]) / dt];
                    self.vel = if d.iter().any(|c| c.abs() > 100.0) {
                        [0.0; 3]
                    } else {
                        let a = (dt / 0.1).min(1.0) as f32;
                        std::array::from_fn(|i| self.vel[i] + a * (d[i] as f32 - self.vel[i]))
                    };
                    self.last = Some((pos, t_us));
                }
            }
            None => self.last = Some((pos, t_us)),
        }
        self.vel
    }
}

/// B101: the vehicle part as RealGame fills it (client/src/game/vehicle.rs `vehicle_state` + real.rs):
/// model, type, seat, position and rotation; velocity per `shape` (`vel` = the tracked player velocity);
/// angular velocity, steer and pedals stay 0. `Shape::Bot` leaves the state as it is.
fn client_shaped(state: &mut revived_net::proto::PlayerState, shape: Shape, vel: [f32; 3]) {
    if shape == Shape::Bot {
        return;
    }
    if let Some(v) = state.vehicle.as_mut() {
        v.vel = if shape == Shape::Client { vel } else { [0.0; 3] };
        v.angvel = [0.0; 3];
        v.steer = 0.0;
        v.throttle = 0;
        v.brake = 0;
    }
}

fn version() -> [u16; 3] {
    let v: Vec<u16> = env!("CARGO_PKG_VERSION").split('.').map(|x| x.parse().unwrap_or(0)).collect();
    [v[0], v[1], v[2]]
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = match parse_args(&argv) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            return ExitCode::from(2);
        }
    };
    // Rejoins and simulated reconnects use the same selected local interface.
    let bind = args.bind;
    let mut sock = match Socket::bind(bind) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("can't open a udp socket: {e}");
            return ExitCode::from(1);
        }
    };
    let start = Instant::now();
    // SixM v0.5: the server's add-ons go in place before the join, as the launcher does it.
    let _addons = match &args.addons {
        None => None,
        Some(dir) => match addons::Addons::join(dir, args.server) {
            Ok((a, lines)) => {
                for l in lines {
                    println!("[{:9.3}] {l}", start.elapsed().as_secs_f64());
                }
                Some(a.watch(move |l| println!("[{:9.3}] {l}", start.elapsed().as_secs_f64())))
            }
            Err(e) => {
                eprintln!("--addons: {e}");
                return ExitCode::from(1);
            }
        },
    };
    let now_us = || start.elapsed().as_micros() as u64;
    let log = |msg: String| println!("[{:9.3}] {msg}", start.elapsed().as_secs_f64());
    log(format!(
        "revived-bot {} as {:?} -> {} ({} keyframes, {:.1} s loop)",
        env!("CARGO_PKG_VERSION"),
        args.name,
        args.server,
        args.path.len(),
        args.path.duration()
    ));
    if args.bad.active() {
        log(format!(
            "bad link: {:.0} ms +- {:.0} ms, {:.1}% loss, seed {}",
            args.bad.latency_us as f64 / 1000.0,
            args.bad.jitter_us as f64 / 1000.0,
            args.bad.loss * 100.0,
            args.bad.rng
        ));
    }
    // SixM (protocol 27): the server proves its key before anything about the bot goes out.
    let dial = |sock: &mut Socket| {
        if let Err(e) = sock.dial(args.server_key, version()) {
            println!("can't open an encrypted channel: {e}");
        }
    };
    dial(&mut sock);
    let new_link = || {
        let mut link = ClientLink::new(ClientConfig {
            name: args.name.clone(),
            password: args.password.clone(),
            version: version(),
            exe_sha256: args.exe,
            identity: args.identity.clone(),
            game_host: args.game_host.clone(),
        });
        if let Some(mods) = &args.mods {
            link.set_mods(mods.clone()); // nothing to send yet: a new link has no request waiting
        }
        link
    };
    let mut link = new_link();
    // SixM: direct, hole punched or relayed (docs/sixm/hosting.md).
    let route = std::cell::RefCell::new(revived_net::route::Route::new(args.server, args.relay));
    let mut cards_answered = 0; // SixM: forms filled in while joining
    let mut files_url: Option<sixm_assets::Url> = None; // SixM: where the server says its files are
    let mut warned: Option<String> = None; // SixM v0.6: the warning last logged
    let mut path_logged = None;
    let send = |sock: &Socket, p: &revived_net::proto::Packet| {
        let to = route.borrow_mut().target(now_us());
        if let Err(e) = sock.send(p, to) {
            println!("[{:9.3}] send failed: {e}", start.elapsed().as_secs_f64());
        }
    };
    let mut bad = args.bad;
    let (mut outq, mut inq) = (Held(Vec::new()), Held(Vec::new()));
    // Sends now, or holds/drops the packet when a bad link is simulated.
    macro_rules! xmit {
        ($p:expr) => {{
            let p = $p;
            if bad.active() {
                if let Some(d) = bad.due(now_us(), false, &p) {
                    outq.0.push((d, p));
                }
            } else {
                send(&sock, &p);
            }
        }};
    }
    let mut life = Life::default();
    let mut vel_track = VelTrack::default();
    let mut joined_at: Option<u64> = None;
    // B109: when we went silent (None = not now), and whether we already did.
    let (mut vanished, mut vanish_done): (Option<u64>, bool) = (None, false);
    let mut next_send = 0u64;
    let mut next_status = 5_000_000u64;
    let mut next_outfit = 0u64;
    // SixM v0.4 (protocol 35): the outfit a server script holds on us; our own is `args.outfit`.
    let mut dressed: Option<Vec<[u32; 2]>> = None;
    let mut back_sent = false;
    // SixM v0.2 (protocol 17): our wanted level and when to report it next; others' as last logged.
    let (mut my_wanted, mut next_wanted) = (args.wanted, 0u64);
    // SixM v0.2 (protocol 24): when to say how we sit and what our gun has.
    let mut next_stance = 0u64;
    let mut others_wanted: std::collections::HashMap<u8, u8> = std::collections::HashMap::new();
    let (mut next_shot, mut shots) = (0u64, 0u64);
    // B112: aiming lasts until this time; each peer's last position (for --shoot-at).
    let mut aim_until = 0u64;
    let mut peer_pos: std::collections::HashMap<u8, [f64; 3]> = std::collections::HashMap::new();
    // SixM v0.4: each peer's last state, for client scripts (GetEntityCoords(GetPlayerPed(player))).
    let mut peer_states: std::collections::BTreeMap<u8, revived_net::proto::PlayerState> = std::collections::BTreeMap::new();
    let mut shoot_at_missing_logged = false;
    // B108: the roster (id -> name) to find --hit-target, hits sent and hits taken (count, damage).
    let mut roster: std::collections::HashMap<u8, String> = std::collections::HashMap::new();
    let (mut next_hit, mut hits_sent, mut hits_taken, mut damage_taken) = (0u64, 0u64, 0u64, 0u64);
    let mut hit_missing_logged = false;
    // B99: ambient host id (0 = nobody), our reports, and what we received.
    let (mut ambient_host, mut next_ambient, mut ambient_sent, mut ambient_got) = (0u8, 0u64, 0u64, 0u64);
    // SixM v0.2: the world's network entities as this bot sees them.
    let mut net_view = revived_net::netview::NetView::default();
    // SixM v0.2: state bags as this bot holds them, and our counter.
    let mut state_view = revived_net::statebag::StateView::default();
    // SixM v0.2 (protocol 12): the server's map state for our routing bucket, applied to a stand-in game (every
    // point is in an interior there), logged once per change as the server's view and the game's result.
    let mut map_sync = sixm_lua_client::MapSync::default();
    let mut map_game = sixm_lua_client::MockHost { interiors_everywhere: true, ..Default::default() };
    let mut map_dirty = false;
    // SixM v0.2 (protocol 26): the pickups lying in our routing bucket, summed up once per change.
    let mut pickups = revived_net::proto::pickup::Pickups::default();
    let mut pickups_said = 0;
    // SixM v0.4: network events.
    let mut script_events = revived_net::netevent::ClientEvents::default();
    for n in &args.listen {
        script_events.register(n);
    }
    // SixM v0.4 (protocol 6): the server's client scripts, against a stand-in game whose player is this bot.
    let bot_game = std::rc::Rc::new(std::cell::RefCell::new(sixm_lua_client::MockHost::default()));
    // SixM v0.3 (protocol 9): --voice-tone talks, --voice-listen logs what is heard.
    let mut voice = (args.voice_tone.is_some() || args.voice_listen).then(|| {
        let v = sixm_voice::VoiceEngine::default();
        {
            let mut c = v.control.lock();
            c.input_mode = sixm_voice::InputMode::VoiceActivity;
            c.vad_threshold = 0.0;
            c.target = args.voice_target;
            if let Some(r) = args.voice_range {
                c.set_range(r);
            }
            c.channel = args.voice_channel;
        }
        v
    });
    let (mut voice_tone_samples, mut voice_heard_samples) = (0u64, 0u64);
    let mut voice_heard: std::collections::BTreeMap<u8, u64> = Default::default();
    let (mut voice_level, mut voice_level_n, mut next_voice_log) = (0f32, 0u32, 0u64);
    let mut script_files = args.client_scripts.as_ref().map(|cache| files::Files::new(cache.as_deref(), args.server));
    let mut client_scripts = args.client_scripts.clone().map(|cache| {
        let kvp = cache.as_ref().map(|dir| dir.join("kvp"));
        let scripts = sixm_lua_client::ClientScripts::new(sixm_lua_client::Limits::default(), Box::new(bot_game.clone()), cache);
        match kvp {
            Some(dir) => scripts.with_kvp(dir),
            None => scripts,
        }
    });
    let (mut next_state, mut counter) = (0u64, 0i64);
    let mut snaps = 0u64;
    // Distinct players heard from, by id -> last time seen (snapshots come in batches of 7).
    let mut seen: std::collections::HashMap<u8, u64> = std::collections::HashMap::new();
    let mut worst_age_ms = 0u16;
    // SixM: when a snapshot of each peer last arrived, and the longest wait since the last status line.
    let mut last_snap: std::collections::HashMap<u8, u64> = std::collections::HashMap::new();
    let mut worst_gap_us = 0u64;
    let mut dead_seen: std::collections::HashMap<u8, bool> = std::collections::HashMap::new();
    // B114: each peer's last (weapon, flags), to log weapon and aiming/climbing/crouching changes.
    let mut gear_seen: std::collections::HashMap<u8, (u32, u16)> = std::collections::HashMap::new();
    // SixM v0.2 (protocol 11): the boat, aircraft or train state last logged for each peer.
    let mut ext_seen: std::collections::HashMap<u8, Option<(u8, revived_net::proto::VehicleExt)>> = std::collections::HashMap::new();
    // B125: the ride target's id and its car sightings (time, car or None on foot); whether we're in it now.
    let mut ride_hist: std::collections::VecDeque<(u64, Option<revived_net::proto::VehicleState>)> = std::collections::VecDeque::new();
    let (mut ride_id, mut riding, mut ride_missing_logged) = (None::<u8>, false, false);
    // The position last sent (the status line's "at"; B125: the car's when riding).
    let mut sent_pos = args.path.sample(0.0).pos;
    // SixM --rejoin-after: when to join again (None = not waiting), and how many times we have.
    let (mut rejoin_at, mut rejoins) = (None::<u64>, 0u32);
    // SixM: whether this session has logged its "full view" line.
    let mut full_view = false;
    // SixM v0.2 (protocol 7): our health and armor as the server holds them, whether it has us dead, and when we
    // last asked to respawn.
    let mut session_health = SessionHealth::default();
    let mut orders = Orders::default();
    let mut cheat_req: u16 = 0; // SixM v0.8: --cheat entities
    // Both transports start a fresh ClientLink. Clear saved session authority and
    // observations without restarting the run clock or load/diagnostic counters.
    macro_rules! begin_session {
        () => {{
            link = new_link();
            dial(&mut sock);
            *route.borrow_mut() = revived_net::route::Route::new(args.server, args.relay);
            path_logged = None;
            (outq.0, inq.0) = (Vec::new(), Vec::new());
            joined_at = None;
            life = Life::default();
            session_health.reset();
            orders = Orders::default();
            vel_track = VelTrack::default();
            roster.clear();
            peer_pos.clear();
            peer_states.clear();
            seen.clear();
            dead_seen.clear();
            gear_seen.clear();
            last_snap.clear();
            ambient_host = 0;
            ride_hist.clear();
            (ride_id, riding) = (None, false);
            full_view = false;
            aim_until = 0;
        }};
    }
    let code = loop {
        let t = now_us();
        if args.seconds > 0.0 && t as f64 / 1e6 >= args.seconds {
            if sock.dialed() {
                send(&sock, &link.bye());
            }
            log("done (--seconds reached)".into());
            break ExitCode::SUCCESS;
        }
        // B109: silent (crashed) from --vanish-at until --return-after, then a new client from a new port.
        if let (Some(j), Some(v), None) = (joined_at, args.vanish_at, vanished) {
            if !vanish_done && t >= j + (v * 1e6) as u64 {
                vanished = Some(t);
                vanish_done = true;
                log("vanished (--vanish-at): sending nothing, no Bye".into());
            }
        }
        if let Some(since) = vanished {
            while let Ok(Some(_)) = sock.recv() {}
            match args.return_after {
                Some(r) if t >= since + (r * 1e6) as u64 => {
                    match Socket::bind(bind) {
                        Ok(s) => sock = s,
                        Err(e) => log(format!("--return-after: can't open a new udp socket ({e}), reusing the old one")),
                    }
                    begin_session!();
                    vanished = None;
                    log("back (--return-after): joining again from a new port".into());
                }
                _ => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                    continue;
                }
            }
        }
        // SixM: after the server closed the session, wait, then join as a new client. A restarted
        // server has no memory of us, so everything learned in the old session is dropped.
        if let Some(at) = rejoin_at {
            while let Ok(Some(_)) = sock.recv() {}
            if t < at {
                std::thread::sleep(std::time::Duration::from_millis(10));
                continue;
            }
            match Socket::bind(bind) {
                Ok(s) => sock = s,
                Err(e) => log(format!("--rejoin-after: can't open a new udp socket ({e}), reusing the old one")),
            }
            begin_session!();
            rejoin_at = None;
            rejoins += 1;
            log(format!("rejoining (--rejoin-after), attempt {rejoins}"));
        }
        for p in outq.take_due(t) {
            send(&sock, &p);
        }
        for (b, to) in route.borrow_mut().extra(t) {
            let _ = sock.send_raw(&b, to);
        }
        let mut events = Vec::new();
        let to = route.borrow_mut().target(t);
        match sock.dial_poll(to) {
            Some(Dialed::Ready { key, from, files }) => {
                route.borrow_mut().answered(from);
                if let Some(s) = client_scripts.as_mut() {
                    s.set_server(Some(key));
                    if let Some(f) = &script_files {
                        f.fetch(key, &files, s);
                    }
                }
                files_url = sixm_assets::Url::parse(&files).ok();
                if let Some(u) = &files_url {
                    log(format!("the server's files are at {u}"));
                }
                log(format!("server key {} ({})", revived_net::proto::fingerprint(&key), revived_net::proto::hex32(&key)));
            }
            Some(Dialed::Changed { expected, key }) => {
                let f = revived_net::proto::fingerprint;
                log(format!("the server's key is {}, not {} (--server-key): not joining", f(&key), f(&expected)));
                break ExitCode::from(5);
            }
            Some(Dialed::Silent) => events.push(LinkEvent::Closed(revived_net::CloseReason::Silent)),
            None => {}
        }
        if sock.dialed() {
            let (out, ev) = link.poll(t);
            for p in out {
                xmit!(p);
            }
            events.extend(ev);
        }
        let mut arrived = Vec::new();
        loop {
            match sock.recv() {
                Ok(Some((p, from))) if route.borrow_mut().heard(from) => {
                    if bad.active() {
                        if let Some(d) = bad.due(now_us(), true, &p) {
                            inq.0.push((d, p));
                        }
                    } else {
                        arrived.push(p);
                    }
                }
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(e) => {
                    log(format!("recv error: {e}"));
                    break;
                }
            }
        }
        for (b, from) in std::mem::take(&mut sock.relay_msgs) {
            route.borrow_mut().relay_datagram(&b, from);
        }
        if args.relay.is_some() {
            let p = route.borrow().path();
            if p != revived_net::route::Path::Trying && path_logged != Some(p) {
                path_logged = Some(p);
                log(match p {
                    revived_net::route::Path::Direct => "path: direct (hole punching or an open port worked)".to_string(),
                    _ => format!("path: through the relay {} (the direct path stayed silent)", args.relay.map(|r| r.to_string()).unwrap_or_default()),
                });
            }
        }
        arrived.extend(inq.take_due(now_us()));
        for p in arrived {
            let (out, ev) = link.receive(p, now_us());
            for p in out {
                xmit!(p);
            }
            events.extend(ev);
        }
        let mut stop = None;
        if let Some(cs) = &mut client_scripts {
            if let Some(line) = script_files.as_mut().and_then(|f| f.poll(cs)) {
                log(line);
            }
            for e in &events {
                if !matches!(e, LinkEvent::Event(Event::PlayerOrder { .. })) {
                    cs.on_link_event(e); // the bot itself carries orders out
                }
            }
            cs.set_remote_players(peer_states.clone());
            cs.set_latent_room(link.bulk_room(now_us()));
            for ev in cs.tick(now_us() / 1000) {
                link.send_event(ev);
            }
            for l in cs.take_log() {
                log(format!("script: {l}"));
            }
            // SixM v0.6: a bot confirms a moderator's warning as a player would: it lets go of the key and holds it.
            if let Some((w, held)) = cs.warning() {
                if warned.as_ref() != Some(&w.id) {
                    log(format!("warning {} from {:?}: {}", w.id, w.by, w.reason));
                }
                let press = warned.as_ref() == Some(&w.id) || held > 0.0;
                warned = Some(w.id.clone());
                cs.hold_warning(press, now_us());
            }
            // SixM v0.6: a screenshot the server asked for (the mock game's picture), sent off the bot's loop.
            for u in cs.take_uploads() {
                let (to, files) = (args.server, files_url.clone());
                let t0 = start;
                let _ = std::thread::Builder::new().name("bot-upload".into()).spawn(move || {
                    let r = sixm_assets::post(to, files.as_ref(), &u.path, u.content_type, &u.body, std::time::Duration::from_secs(10));
                    let r = r.map_or_else(|e| format!("failed: {e}"), |s| s.to_string());
                    println!("[{:9.3}] upload: {} bytes ({}): {r}", t0.elapsed().as_secs_f64(), u.body.len(), u.content_type);
                });
            }
            // A script's SetEntityCoords is taken in (the bot keeps walking its path from there).
            bot_game.borrow_mut().teleports.clear();
            for l in std::mem::take(&mut bot_game.borrow_mut().chat) {
                log(format!("script chat: {l}"));
            }
            // SixM v0.2: the server's scripts canceled one of our ambient spawns (entityCreating).
            for (kind, key) in std::mem::take(&mut bot_game.borrow_mut().ambient_removed) {
                log(format!("ambient {} {key:#06x} removed by the server's scripts", if kind == 1 { "ped" } else { "vehicle" }));
            }
        }
        for e in events {
            if let Some(v) = &mut voice {
                v.on_link_event(&e);
            }
            if let Some(d) = script_events.on_link_event(&e) {
                log(format!("net event {}: {:?}", d.name, d.args));
            }
            match e {
                LinkEvent::Joined { player_id, players } => {
                    joined_at = Some(now_us());
                    back_sent = false;
                    map_sync.reset(&mut map_game); // SixM v0.2 (protocol 12): the server sends its state again
                    pickups = Default::default();
                    net_view.clear();
                    state_view.clear();
                    state_view.me = Some(player_id);
                    log(format!("joined as #{player_id}; already in: {players:?}"));
                    if link.roster_pending() > 0 {
                        // SixM v0.3 (protocol 22): the rest of a full roster follows as reliable Joins.
                        log(format!("roster: {} more players already in follow as Joins (limit {})", link.roster_pending(), link.max_players()));
                    }
                    if let Some(id) = link.server_identifier() {
                        log(format!("identifier on this server: {id}")); // SixM v0.3
                    }
                    roster = players.iter().cloned().collect();
                    if let Some(text) = &args.chat {
                        link.send_event(Event::Chat { id: 0, text: text.clone() });
                    }
                    // As the game does: the server sends its weapons only after a first report.
                    let held = (args.weapon != 0).then_some((args.weapon, 9999));
                    link.send_event(Event::Loadout { rev: 0, current: args.weapon, weapons: held.into_iter().collect() });
                    if args.ambient_host > 0 {
                        link.send_event(Event::AmbientOffer { on: true });
                    }
                    if let Some((name, text)) = &args.net_event {
                        let a: Vec<revived_net::proto::netevent::Arg> =
                            text.iter().map(|t| revived_net::proto::netevent::Arg::Str(t.as_bytes().to_vec())).collect();
                        match link.trigger_server_event(name, &a) {
                            Ok(()) => log(format!("sent net event {name}")),
                            Err(e) => log(format!("net event {name} not sent: {e}")),
                        }
                    }
                }
                // SixM v0.3 (protocol 8): deferral progress and queue place while the server decides.
                LinkEvent::Card(None) => log("the server took its card away".into()),
                LinkEvent::Card(Some((id, json))) => {
                    log(format!("card {id}: {} bytes: {}", json.len(), json.chars().take(200).collect::<String>()));
                    if let Some(answer) = args.card_answers.get(cards_answered.min(args.card_answers.len().max(1) - 1)) {
                        cards_answered += 1;
                        log(format!("card {id}: answered: {}", link.answer_card(id, answer)));
                    }
                }
                LinkEvent::Connecting { text, position, queued } => {
                    if position == 0 {
                        log(format!("connecting: {text}"));
                    } else {
                        log(format!("connecting: {text} (queue {position} of {queued})"));
                    }
                }
                LinkEvent::ModsWanted => log("the server asks for our mods; not answering (--mods silent)".into()), // SixM v0.5
                LinkEvent::Refused { reason, text } => {
                    log(format!("refused: {reason:?}: {text}"));
                    stop = Some(ExitCode::from(3));
                }
                LinkEvent::Snapshot { players, .. } => {
                    snaps += 1;
                    let t = now_us();
                    for p in &players {
                        let dead = p.state.has(revived_net::proto::flags::DEAD);
                        if dead_seen.insert(p.id, dead).is_none_or(|was| was != dead) && (dead || dead_seen.len() > 0) {
                            log(format!("peer #{} {} (health {})", p.id, if dead { "is dead" } else { "is alive" }, p.state.health));
                        }
                        let now = (p.state.weapon, p.state.flags);
                        for line in peer_changes(p.id, gear_seen.insert(p.id, now), now) {
                            log(line);
                        }
                        // SixM v0.2 (protocol 11): the engine, lights and class state of what others drive, when it changes.
                        let ext = p.state.vehicle.and_then(|v| v.ext.map(|x| (v.veh_type, x)));
                        let old = ext_seen.get(&p.id).copied().flatten();
                        let news = match (old, ext) {
                            (None, None) => false,
                            (Some((c, x)), Some((nc, nx))) => c != nc || x.differs(&nx),
                            _ => true,
                        };
                        if news {
                            ext_seen.insert(p.id, ext);
                            log(match ext {
                                Some((c, x)) => format!("peer #{} {}", p.id, describe_ext(c, &x)),
                                None => format!("peer #{} left its vehicle", p.id),
                            });
                        }
                        seen.insert(p.id, t);
                        peer_states.insert(p.id, p.state);
                        peer_pos.insert(p.id, p.state.vehicle.as_ref().map_or(p.state.pos, |v| v.pos));
                        if ride_id == Some(p.id) {
                            ride_hist.push_back((t, p.state.vehicle));
                        }
                        worst_age_ms = worst_age_ms.max(p.age_ms);
                        if let Some(prev) = last_snap.insert(p.id, t) {
                            worst_gap_us = worst_gap_us.max(t - prev);
                        }
                    }
                    // SixM: recovery time, once per session: every player on the roster has been seen.
                    if let (false, Some(j)) = (full_view, joined_at) {
                        if !roster.is_empty() && roster.keys().all(|id| seen.contains_key(id)) {
                            full_view = true;
                            log(format!("full view of {} others {:.0} ms after joining", roster.len(), (t - j) as f64 / 1000.0));
                        }
                    }
                }
                LinkEvent::Event(Event::AmbientHost { id }) => {
                    ambient_host = id;
                    if id == revived_net::proto::AMBIENT_POPULATION_OFF {
                        log("ambient: the server turned population off in our routing bucket".to_string());
                    } else {
                        log(format!("ambient host is #{id}{}", if Some(id) == link.player_id() { " (us)" } else { "" }));
                    }
                }
                // SixM v0.2 (protocol 17): the server's word on our wanted level, our bucket's rules, others' levels.
                LinkEvent::Event(Event::Sit { id, scenario }) => {
                    log(if scenario == 0 { format!("#{id} got up") } else { format!("#{id} sits in scenario {scenario:#010x}") });
                }
                LinkEvent::Event(Event::WeaponLook { id, weapon, items }) => {
                    log(format!("#{id} weapon {weapon:#010x} has {items:08x?}"));
                }
                LinkEvent::Event(Event::WantedSet { level }) => {
                    log(format!("wanted: the server set our level to {level}"));
                    my_wanted = level;
                    next_wanted = 0;
                }
                LinkEvent::Event(Event::WantedRules { max, dispatch_off }) => {
                    log(format!("wanted rules: max {max}, dispatch services off {dispatch_off:#06x}{}", if revived_net::proto::dispatch::police_off(dispatch_off) { " (no police)" } else { "" }));
                }
                LinkEvent::Event(Event::Wanted { id, level }) => {
                    if others_wanted.insert(id, level).unwrap_or(0) != level {
                        log(format!("#{id} wanted level {level}"));
                    }
                }
                LinkEvent::Event(Event::BackWeapons { id, weapons }) => {
                    let list: Vec<String> = weapons.iter().map(|w| format!("{w:08x}")).collect();
                    log(format!("peer #{id} carries on its back: {}", if list.is_empty() { "nothing".into() } else { list.join(", ") }));
                }
                LinkEvent::Event(Event::NetOwner { net, owner, .. }) => {
                    log(format!("network entity {} now belongs to {}", net.to_script(), if owner == 0 { "the server".to_string() } else { format!("#{owner}") }));
                }
                LinkEvent::Event(Event::Hit { id, damage, .. }) => {
                    hits_taken += 1;
                    damage_taken += u64::from(damage);
                    log(format!("hit by #{id} for {damage} (taken {hits_taken}, damage {damage_taken})"));
                }
                LinkEvent::Event(Event::ScriptEvent { .. } | Event::Latent { .. }) => {}
                // SixM v0.2 (protocol 7): the server's health is ours; say we applied it.
                LinkEvent::Event(Event::Health { id, health, armor, rev }) if Some(id) == link.player_id() => {
                    session_health.last = Some((health, armor));
                    link.health_applied(rev);
                    log(format!("health {health} armor {armor} (rev {rev})"));
                }
                LinkEvent::Event(Event::Health { .. }) => {}
                // SixM v0.4 (protocol 31): a server script's order. The next state is made after it.
                LinkEvent::Event(Event::PlayerOrder { rev, order }) => {
                    log(format!("order {rev}: {order:?}"));
                    if let Some(refusal) = orders.take(rev, order) {
                        link.send_event(refusal);
                    }
                    link.orders_done(rev);
                }
                // SixM v0.4 (protocol 35): a server script's outfit, worn at once and reported as a game would.
                LinkEvent::Event(Event::Dress { rev, items }) => {
                    log(format!("outfit {rev}: {items:x?}"));
                    if items.is_some() {
                        link.send_event(Event::Dressed { rev, why: revived_net::proto::outfit::dressed::WORN, refused: vec![], text: String::new() });
                    }
                    dressed = items;
                    next_outfit = 0;
                }
                LinkEvent::Event(Event::Death { id, killer, weapon }) => {
                    if Some(id) == link.player_id() {
                        session_health.dead = true;
                    }
                    let by = if killer == 0 { String::new() } else { format!(" by #{killer}") };
                    log(format!("#{id} was killed{by} (weapon {weapon:#010x})"));
                }
                LinkEvent::Event(Event::Respawn { id, pos, .. }) => {
                    if Some(id) == link.player_id() {
                        session_health.dead = false;
                    }
                    log(format!("#{id} respawned at ({:.1}, {:.1}, {:.1})", pos[0], pos[1], pos[2]));
                }
                // SixM v0.2 (protocols 12 and 26): map and pickup events are summed up once per pass, below.
                LinkEvent::Event(ev @ (Event::Pickup { .. } | Event::PickupOut { .. })) => {
                    pickups.apply(&ev);
                }
                LinkEvent::Event(ev) if map_sync.apply(&ev, &mut map_game) => {
                    pickups.apply(&ev); // a MapReset
                    map_dirty = true;
                }
                LinkEvent::Event(ev) => {
                    net_view.apply_event(&ev);
                    // SixM v0.2: state sets are counted in the status line, not logged one by one.
                    if state_view.apply_event(&ev) && matches!(ev, Event::StateSet { .. }) {
                        continue;
                    }
                    match &ev {
                        Event::Join { id, name } => {
                            roster.insert(*id, name.clone());
                        }
                        Event::Leave { id } => {
                            roster.remove(id);
                            others_wanted.remove(id);
                            // A reused slot is a new peer, even if its first life
                            // and gear values happen to match the last occupant's.
                            peer_pos.remove(id);
                            peer_states.remove(id);
                            seen.remove(id);
                            dead_seen.remove(id);
                            gear_seen.remove(id);
                            last_snap.remove(id);
                            if ride_id == Some(*id) {
                                ride_hist.clear();
                                (ride_id, riding) = (None, false);
                            }
                        }
                        _ => {}
                    }
                    // A download or latent event would fill the log.
                    if !revived_net::proto::bulk::is_bulk(&ev) {
                        log(format!("event: {ev:?}"))
                    }
                }
                LinkEvent::Ambient { entities, .. } => ambient_got += entities.len() as u64,
                LinkEvent::Voice { speaker, .. } => *voice_heard.entry(speaker).or_default() += 1,
                LinkEvent::Entities { server_time_us, writes } => {
                    for w in &writes {
                        net_view.apply_write(server_time_us, w);
                    }
                }
                LinkEvent::Closed(why) => {
                    log(format!("session closed: {why}"));
                    match args.rejoin_after {
                        Some(r) => (rejoin_at, joined_at) = (Some(now_us() + (r * 1e6) as u64), None),
                        None => stop = Some(ExitCode::from(4)),
                    }
                }
            }
        }
        map_sync.tick(&mut map_game);
        if std::mem::take(&mut map_dirty) {
            for l in std::mem::take(&mut map_sync.log) {
                log(l);
            }
            let g = &map_game;
            log(format!(
                "map: {} | game: {} ipls on, {} entity sets on, {} doors ({} locked)",
                map_sync.view.summary(),
                g.ipls.len(),
                g.entity_sets.len(),
                g.doors.len(),
                g.doors.values().filter(|d| d.2 == revived_net::proto::map::door_state::LOCKED).count()
            ));
        }
        if pickups.0.len() != pickups_said {
            pickups_said = pickups.0.len();
            log(format!("pickups: {pickups_said} to collect: {:?}", pickups.0.keys().take(8).collect::<Vec<_>>()));
        }
        if let Some(c) = stop {
            break c;
        }
        // SixM v0.3: the tone goes out in real time, and what is heard plays into a virtual speaker.
        if let (Some(v), Some(j)) = (&mut voice, joined_at) {
            let due = (now_us().saturating_sub(j)) * 48 / 1000;
            if let Some(hz) = args.voice_tone {
                let n = due.saturating_sub(voice_tone_samples).min(48_000) as usize;
                let tone: Vec<f32> = (0..n)
                    .map(|i| {
                        let k = (voice_tone_samples + i as u64) as f32 / 48_000.0;
                        0.25 * (2.0 * std::f32::consts::PI * hz * k).sin()
                    })
                    .collect();
                voice_tone_samples += n as u64;
                v.capture.push(&tone);
            }
            let out = v.poll(now_us() / 1000);
            for ev in out.events {
                link.send_event(ev);
            }
            for (target, seq, frame) in out.frames {
                if let Some(p) = link.send_voice(target, seq, frame) {
                    xmit!(p);
                }
            }
            if args.voice_listen {
                let n = due.saturating_sub(voice_heard_samples).min(48_000) as usize;
                if n > 0 {
                    let mut buf = vec![[0f32; 2]; n];
                    let mut ctl = v.control.lock().clone();
                    v.mixer.lock().render(&mut ctl, &mut buf);
                    voice_heard_samples += n as u64;
                    voice_level += (buf.iter().flatten().map(|s| s * s).sum::<f32>() / (2 * n) as f32).sqrt();
                    voice_level_n += 1;
                }
                if now_us() >= next_voice_log {
                    next_voice_log = now_us() + 2_000_000;
                    if !voice_heard.is_empty() || voice_level_n > 0 {
                        let level = if voice_level_n > 0 { voice_level / voice_level_n as f32 } else { 0.0 };
                        log(format!("voice: heard frames {voice_heard:?}, level {level:.3}, stale dropped {}", link.voice_stale));
                    }
                    voice_heard.clear();
                    (voice_level, voice_level_n) = (0.0, 0);
                }
            }
        }
        if let Some(j) = joined_at {
            let t = now_us();
            if t >= next_send {
                next_send = t + SEND_EVERY_US;
                let since = (t - j) as f64 / 1e6;
                let mut state = life_state(&args.path, args.die_at, args.respawn_after, since, &mut life);
                // SixM v0.2 (protocol 7): the server decides our health and life. Dead in its eyes, we stay down until
                // our script says we are back, then ask it (once a second until it answers).
                let scripted_dead = state.has(revived_net::proto::flags::DEAD);
                if session_health.dead && !scripted_dead
                    && args.respawn_after.is_some()
                    && t.saturating_sub(session_health.last_respawn_ask) >= 1_000_000
                {
                    session_health.last_respawn_ask = t;
                    let p = state.pos;
                    link.send_event(Event::Respawn { id: 0, pos: [p[0] as f32 + 8.0, p[1] as f32, p[2] as f32], heading: state.heading });
                }
                session_health.apply(&mut state);
                // SixM v0.8: --cheat, for checking the anticheat.
                let cheating = |k: &str| args.cheat.iter().any(|c| c == k);
                if cheating("teleport") && (since as u64 / 2) % 2 == 1 {
                    state.pos[0] += 2000.0;
                }
                if cheating("speed") {
                    state.pos[0] += since * 70.0;
                    state.set_vehicle(None);
                }
                if cheating("health") && !state.has(revived_net::proto::flags::DEAD) {
                    (state.health, state.armor) = (255, 250);
                }
                if cheating("events") {
                    for _ in 0..40 {
                        let _ = link.trigger_server_event("money:add", &[]);
                    }
                }
                if cheating("entities") {
                    cheat_req = cheat_req.wrapping_add(1);
                    let p = state.pos;
                    link.send_event(Event::NetCreate { req: cheat_req, kind: revived_net::proto::net_kind::VEHICLE, model: 0xb779a091, pos: [p[0] as f32, p[1] as f32, p[2] as f32] });
                }
                state.model = args.model;
                state.weapon = args.weapon;
                if let Some(every) = args.shoot_every {
                    let origin = [state.pos[0], state.pos[1], state.pos[2] + 1.4];
                    // B112: at the --shoot-at player's chest (1 m above its position), else along our heading.
                    let target = args.shoot_at.as_deref().and_then(|n| hit_target(n, &roster, link.player_id())).and_then(|id| peer_pos.get(&id).copied());
                    if args.shoot_at.is_some() && target.is_none() && !shoot_at_missing_logged {
                        shoot_at_missing_logged = true;
                        log(format!("--shoot-at {:?}: no position for it yet, shooting along the heading", args.shoot_at.as_deref().unwrap_or("")));
                    }
                    let (yaw, pitch, dir) = aim_at(origin, target.map(|p| [p[0], p[1], p[2] + 1.0]), state.heading);
                    let aiming = t + 500_000 >= next_shot || t < aim_until;
                    if aiming {
                        state.set(revived_net::proto::flags::AIMING, true);
                        state.heading = yaw;
                        state.aim = Some([yaw, pitch]);
                    }
                    if t >= next_shot {
                        next_shot = t + (every * 1e6) as u64;
                        aim_until = t + 500_000;
                        state.set(revived_net::proto::flags::FIRING, true);
                        link.send_event(Event::Shot { id: 0, origin, dir, weapon: args.weapon });
                        shots += 1;
                    }
                }
                if let Some((target, every, damage)) = &args.hit {
                    if t >= next_hit {
                        next_hit = t + (every * 1e6) as u64;
                        match hit_target(target, &roster, link.player_id()) {
                            Some(id) => {
                                link.send_event(Event::Hit { id: 0, target: id, damage: *damage, weapon: args.weapon, component: 0, flags: 0, time_ms: 0 });
                                hits_sent += 1;
                            }
                            None if !hit_missing_logged => {
                                hit_missing_logged = true;
                                log(format!("--hit-target {target:?}: not in the roster (yet)"));
                            }
                            None => {}
                        }
                    }
                }
                if let Some((m, from, to)) = args.vehicle {
                    if since >= from && since < to && state.vehicle.is_none() {
                        let h = state.heading;
                        let (sh, ch) = ((h / 2.0).sin(), (h / 2.0).cos());
                        let class = args.veh_class.unwrap_or(revived_net::proto::veh_class::CAR);
                        state.set_vehicle(Some(revived_net::proto::VehicleState {
                            model: m,
                            veh_type: class,
                            seat: 0,
                            pos: state.pos,
                            rot: [0.0, 0.0, sh, ch],
                            vel: state.vel,
                            colours: args.colours,
                            ext: (args.veh_class.is_some() || args.lights.is_some()).then(|| bot_lit(bot_ext(class, since - from, state.vel), args.lights)),
                            ..Default::default()
                        }));
                    }
                }
                if let Some((target, seat, lag)) = &args.ride {
                    let id = hit_target(target, &roster, link.player_id());
                    if id != ride_id {
                        ride_id = id;
                        ride_hist.clear();
                    }
                    if id.is_none() && !ride_missing_logged {
                        ride_missing_logged = true;
                        log(format!("--ride-with {target:?}: not in the roster (yet)"));
                    }
                    let car = car_seen_at(&mut ride_hist, t, *lag);
                    if let (Some(id), Some(car)) = (id, car.as_ref()) {
                        state = ride_state(state, car, *seat);
                        if !riding {
                            log(format!("riding in #{id}'s car (model {:#x}, seat {seat}) at ({:.1}, {:.1}, {:.1})", car.model, car.pos[0], car.pos[1], car.pos[2]));
                        }
                    } else if riding {
                        log(format!("out of the car: --ride-with {target:?} is on foot or gone"));
                    }
                    riding = id.is_some() && car.is_some();
                }
                // SixM v0.2 (protocol 24): a drive-by takes a vehicle, cover and crouching don't.
                let driving_by = args.stance.0 & revived_net::proto::flags::DRIVE_BY != 0;
                if driving_by == state.has(revived_net::proto::flags::IN_VEHICLE) {
                    state.flags |= args.stance.0;
                    if driving_by {
                        state.aim = state.aim.or(Some([state.heading + std::f32::consts::FRAC_PI_2, 0.0]));
                    }
                }
                // RealGame tracks the player's position every call, on foot too.
                orders.apply(&mut state); // SixM v0.4 (protocol 31)
                sent_pos = state.pos;
                bot_game.borrow_mut().player = Some(state); // SixM v0.4: what client scripts see as the local player
                let tracked = vel_track.update(state.pos, t);
                client_shaped(&mut state, args.shape, tracked);
                if let Some(v) = &mut voice {
                    v.set_own_position(state.pos);
                }
                if let Some(p) = link.send_state(state, t) {
                    xmit!(p);
                }
                if args.ambient_host > 0 && ambient_host != 0 && Some(ambient_host) == link.player_id() && t >= next_ambient {
                    next_ambient = t + 200_000;
                    let secs = (t - j) as f64 / 1e6;
                    let cars = if args.ambient_paths.is_empty() {
                        fake_traffic(state.pos, args.ambient_host, secs, &args.ambient_models, args.ambient_swap_every)
                    } else {
                        path_traffic(&args.ambient_paths, args.ambient_host, secs, &args.ambient_models)
                    };
                    ambient_sent += cars.len() as u64;
                    for p in link.send_ambient(&cars, t) {
                        xmit!(p);
                    }
                }
            }
            if args.state_every > 0.0 && counter < args.state_count && joined_at.is_some() && t >= next_state {
                next_state = t + (args.state_every * 1e6) as u64;
                counter += 1;
                if let Some(me) = link.player_id() {
                    let bag = revived_net::proto::BagId::Player(me);
                    if let Some(ev) = state_view.set(bag, "bot.counter", Some(revived_net::proto::Value::Int(counter)), true) {
                        link.send_event(ev);
                    }
                }
            }
            if t >= next_wanted && (my_wanted > 0 || next_wanted == 0) {
                next_wanted = t + 10_000_000;
                link.send_event(Event::Wanted { id: 0, level: my_wanted });
            }
            if !args.back_weapons.is_empty() && !back_sent {
                back_sent = true;
                link.send_event(Event::BackWeapons { id: 0, weapons: args.back_weapons.clone() });
            }
            if t >= next_stance {
                next_stance = t + 10_000_000;
                if args.stance.1 != 0 {
                    link.send_event(Event::Sit { id: 0, scenario: args.stance.1 });
                }
                if let Some(items) = args.weapon_look.clone().filter(|_| args.weapon != 0) {
                    link.send_event(Event::WeaponLook { id: 0, weapon: args.weapon, items });
                }
            }
            let wears = dressed.as_ref().unwrap_or(&args.outfit);
            if !wears.is_empty() && t >= next_outfit {
                next_outfit = t + 10_000_000;
                link.send_event(Event::Outfit { id: 0, items: wears.clone() });
            }
            if t >= next_status {
                next_status = t + 5_000_000;
                let s = sent_pos;
                seen.retain(|_, last| t.saturating_sub(*last) < 1_000_000);
                let others = seen.len();
                let age = std::mem::take(&mut worst_age_ms);
                let gap = std::mem::take(&mut worst_gap_us) / 1000;
                let rtt = link.clock().best().map(|s| format!("{:.1} ms", s.rtt_us as f64 / 1000.0)).unwrap_or("-".into());
                log(format!(
                    "at ({:.1}, {:.1}, {:.1}); {snaps} snapshots, {others} others (last 1 s), worst state age {age} ms, worst snapshot gap {gap} ms, rtt {rtt}, {} packets unacked, {} dropped by --loss, {} shots sent, hits sent {hits_sent} taken {hits_taken} (damage {damage_taken}), ambient host #{ambient_host} sent {ambient_sent} got {ambient_got}, net entities {} ({} stale writes ignored), state {}{}",
                    s[0],
                    s[1],
                    s[2],
                    link.conn().stats.sent.saturating_sub(link.conn().stats.acked),
                    bad.dropped,
                    shots,
                    net_view.len(),
                    net_view.ignored,
                    state_summary(&state_view),
                    match (args.ride.is_some(), riding, ride_id) {
                        (false, ..) => String::new(),
                        (true, true, Some(id)) => format!(", riding in #{id}'s car"),
                        (true, ..) => ", not riding".to_string(),
                    }
                ));
            }
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    code
}

/// SixM v0.2: the status line's state part: each player's `bot.counter` as this bot holds it, and the view's counters.
fn state_summary(v: &revived_net::statebag::StateView) -> String {
    use revived_net::proto::{BagId, Value};
    let counters: Vec<String> = v
        .bags()
        .filter_map(|b| match (b, v.get(b, "bot.counter")) {
            (BagId::Player(id), Some(Value::Int(n))) => Some(format!("#{id}={n}")),
            _ => None,
        })
        .collect();
    let s = v.stats;
    format!("counters [{}] (applied {}, stale {}, unknown bag {}, refused {})", counters.join(" "), s.applied, s.stale, s.unknown_bag, s.refused)
}

/// B108: `--hit-target` as a player id (a number) or a name in the roster; never ourselves.
/// B114: log lines for a peer whose held weapon or aiming/climbing/crouching flags changed since `prev`
/// (None = first snapshot of it: only what's set is logged).
fn peer_changes(id: u8, prev: Option<(u32, u16)>, now: (u32, u16)) -> Vec<String> {
    use revived_net::proto::flags;
    let mut out = Vec::new();
    let (was_weapon, was_flags) = prev.unwrap_or((0, 0));
    if now.0 != was_weapon {
        out.push(format!("peer #{id} weapon {was_weapon:#x} -> {:#x}", now.0));
    }
    for (bit, name) in [(flags::AIMING, "aiming"), (flags::CLIMBING, "climbing"), (flags::CROUCHING, "crouching"), (flags::IN_COVER, "in cover"), (flags::DRIVE_BY, "drive-by")] {
        let (was, is) = (was_flags & bit != 0, now.1 & bit != 0);
        if was != is {
            out.push(format!("peer #{id} {name} {}", if is { "on" } else { "off" }));
        }
    }
    out
}

fn hex32(s: &str) -> Option<u32> {
    u32::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok()
}

/// B112: yaw (as `heading`), pitch and unit direction from `origin` to `target`; with no target (or one on top
/// of us), along `heading` slightly downward, as before B112.
fn aim_at(origin: [f64; 3], target: Option<[f64; 3]>, heading: f32) -> (f32, f32, [f32; 3]) {
    let (yaw, pitch) = match target {
        Some(p) => {
            let d = [p[0] - origin[0], p[1] - origin[1], p[2] - origin[2]];
            let flat = (d[0] * d[0] + d[1] * d[1]).sqrt();
            if flat < 0.1 {
                (heading, -0.1)
            } else {
                ((-d[0]).atan2(d[1]) as f32, d[2].atan2(flat) as f32)
            }
        }
        None => (heading, -0.1),
    };
    let (sy, cy) = yaw.sin_cos();
    let (sp, cp) = pitch.sin_cos();
    (yaw, pitch, [-sy * cp, cy * cp, sp])
}

/// B125: the passenger's state: `own` moved into `car` (the driver's vehicle part as the bot saw it) at `seat`.
/// Position, velocity and heading follow the car; health, model, weapon and the other flags stay the bot's own.
fn ride_state(own: revived_net::proto::PlayerState, car: &revived_net::proto::VehicleState, seat: u8) -> revived_net::proto::PlayerState {
    let mut s = own;
    s.pos = car.pos;
    s.vel = car.vel;
    s.heading = 2.0 * car.rot[2].atan2(car.rot[3]);
    s.set_vehicle(Some(revived_net::proto::VehicleState { seat, ..*car }));
    s
}

/// B125: the driver's car as seen `lag_us` before `now` (the newest sighting at or before then), from a history
/// of (time seen, car or None on foot), oldest first. Drops sightings older than the one returned.
fn car_seen_at(hist: &mut std::collections::VecDeque<(u64, Option<revived_net::proto::VehicleState>)>, now: u64, lag_us: u64) -> Option<revived_net::proto::VehicleState> {
    let when = now.saturating_sub(lag_us);
    while hist.len() > 1 && hist[1].0 <= when {
        hist.pop_front();
    }
    match hist.front() {
        Some((t, car)) if *t <= when => *car,
        _ => None,
    }
}

fn hit_target(target: &str, roster: &std::collections::HashMap<u8, String>, me: Option<u8>) -> Option<u8> {
    let id = match target.parse::<u8>() {
        Ok(id) => Some(id),
        Err(_) => roster.iter().filter(|(_, n)| n.as_str() == target).map(|(&id, _)| id).min(),
    };
    id.filter(|&id| id != 0 && Some(id) != me)
}

#[cfg(test)]
mod tests {
    #[test]
    fn explicit_local_address_keeps_ephemeral_port() {
        fn args(v: &[&str]) -> Result<super::Args, String> {
            super::parse_args(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>())
        }
        assert_eq!(args(&[]).unwrap_or_else(|e| panic!("{e}")).bind.to_string(), "0.0.0.0:0");
        assert_eq!(args(&["--local-bind", "127.0.0.1"]).unwrap_or_else(|e| panic!("{e}")).bind.to_string(), "127.0.0.1:0");
        assert_eq!(args(&["--server", "[::1]:7777", "--local-bind", "::1"]).unwrap_or_else(|e| panic!("{e}")).bind.to_string(), "[::1]:0");
        assert!(args(&["--local-bind", "::1"]).err().unwrap().contains("family"));
        assert!(args(&["--local-bind", "localhost"]).err().unwrap().contains("numeric IP"));
    }

    use super::*;
    use revived_net::proto::{PlayerState, VehicleState};

    #[test]
    fn fresh_link_does_not_send_previous_session_health_or_death() {
        use revived_net::proto::flags::DEAD;
        let mut stale = SessionHealth { last: Some((27, 11)), dead: true, last_respawn_ask: 8_000_000 };
        let fresh_state = PlayerState { health: 100, armor: 0, ..Default::default() };
        let mut old = fresh_state.clone();
        stale.apply(&mut old);
        assert_eq!((old.health, old.armor, old.has(DEAD)), (0, 11, true));
        let mut new = fresh_state;
        stale.reset();
        stale.apply(&mut new);
        assert_eq!((new.health, new.armor, new.has(DEAD), stale.last_respawn_ask), (100, 0, false, 0));
    }

    fn driving(vel: [f32; 3]) -> PlayerState {
        let mut s = PlayerState { pos: [10.0, 0.0, 0.0], vel, ..Default::default() };
        s.set_vehicle(Some(VehicleState { model: 7, seat: 0, pos: s.pos, rot: [0.0, 0.0, 0.0, 1.0], vel, ..Default::default() }));
        s
    }

    #[test]
    fn ride_state_puts_the_bot_in_the_drivers_car_at_its_seat() {
        let car = driving([25.0, 0.0, 0.0]).vehicle.unwrap();
        let mut car = VehicleState { rot: [0.0, 0.0, (0.5f32).sin(), (0.5f32).cos()], colours: Some([1, 2, 3, 4]), ..car };
        car.pos = [100.0, 50.0, 3.0];
        let own = PlayerState { pos: [0.0; 3], health: 100, model: 9, weapon: 5, ..Default::default() };
        let s = ride_state(own, &car, 1);
        let v = s.vehicle.unwrap();
        assert_eq!((v.model, v.seat, v.pos, v.vel, v.colours), (7, 1, [100.0, 50.0, 3.0], [25.0, 0.0, 0.0], Some([1, 2, 3, 4])));
        assert!(s.in_vehicle() && s.has(revived_net::proto::flags::IN_VEHICLE));
        assert_eq!((s.pos, s.vel, s.health, s.model, s.weapon), ([100.0, 50.0, 3.0], [25.0, 0.0, 0.0], 100, 9, 5));
        assert!((s.heading - 1.0).abs() < 1e-5, "heading {}", s.heading);
    }

    #[test]
    fn car_seen_at_uses_the_sighting_lag_ago_and_follows_the_driver_out() {
        use std::collections::VecDeque;
        let at = |x: f64| Some(VehicleState { pos: [x, 0.0, 0.0], ..Default::default() });
        let mut h: VecDeque<_> = [(0, at(0.0)), (100_000, at(2.5)), (200_000, at(5.0)), (300_000, None)].into();
        // No lag: the newest sighting, which is "on foot".
        assert_eq!(car_seen_at(&mut h.clone(), 300_000, 0), None);
        // 150 ms lag at 300 ms: the 100 ms sighting; older ones are dropped, the rest kept.
        assert_eq!(car_seen_at(&mut h, 300_000, 150_000).unwrap().pos[0], 2.5);
        assert_eq!(h.len(), 3);
        // Nothing seen that long ago yet.
        let mut fresh: VecDeque<_> = [(500_000, at(1.0))].into();
        assert_eq!(car_seen_at(&mut fresh, 600_000, 200_000), None);
        assert_eq!(car_seen_at(&mut fresh, 700_000, 200_000).unwrap().pos[0], 1.0);
        assert_eq!(car_seen_at(&mut VecDeque::new(), 1, 0), None);
    }

    #[test]
    fn ride_flags_parse_and_refuse_the_drivers_seat() {
        let a = |v: &[&str]| parse_args(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let r = a(&["--ride-with", "choccy"]).unwrap().ride.unwrap();
        assert_eq!(r, ("choccy".to_string(), 2, 0));
        let r = a(&["--ride-with", "3", "--ride-seat", "2", "--ride-lag-ms", "250"]).unwrap().ride.unwrap();
        assert_eq!(r, ("3".to_string(), 2, 250_000));
        assert!(a(&["--ride-with", "x", "--ride-seat", "0"]).is_err());
        assert!(a(&[]).unwrap().ride.is_none());
    }

    #[test]
    fn peer_changes_logs_weapon_and_flag_edges_only() {
        use revived_net::proto::flags;
        assert!(peer_changes(1, None, (0, 0)).is_empty());
        assert_eq!(peer_changes(1, None, (0x39e0_c0cd, 0)), ["peer #1 weapon 0x0 -> 0x39e0c0cd"]);
        assert_eq!(
            peer_changes(1, Some((0x39e0_c0cd, 0)), (0xd5dc_4865, flags::AIMING)),
            ["peer #1 weapon 0x39e0c0cd -> 0xd5dc4865", "peer #1 aiming on"]
        );
        assert!(peer_changes(1, Some((7, flags::AIMING | flags::RAGDOLL)), (7, flags::AIMING)).is_empty());
        assert_eq!(
            peer_changes(2, Some((7, flags::AIMING)), (7, flags::CROUCHING | flags::CLIMBING)),
            ["peer #2 aiming off", "peer #2 climbing on", "peer #2 crouching on"]
        );
    }

    #[test]
    fn hit_target_takes_an_id_or_a_roster_name_but_never_us() {
        let roster: std::collections::HashMap<u8, String> = [(2, "alice".to_string()), (3, "bot2".to_string())].into();
        assert_eq!(hit_target("alice", &roster, Some(1)), Some(2));
        assert_eq!(hit_target("3", &roster, Some(1)), Some(3));
        assert_eq!(hit_target("9", &roster, Some(1)), Some(9), "an id needn't be in the roster");
        assert_eq!(hit_target("nobody", &roster, Some(1)), None);
        assert_eq!(hit_target("1", &roster, Some(1)), None, "not ourselves");
        assert_eq!(hit_target("0", &roster, Some(1)), None);
        let a = parse_args(&["--hit-target".into(), "alice".into(), "--hit-damage".into(), "40".into()]).unwrap();
        assert_eq!(a.hit, Some(("alice".to_string(), 1.0, 40)));
    }

    #[test]
    fn client_shape_keeps_transform_and_sets_velocity_by_build() {
        for (shape, want) in [(Shape::Bot, [15.0, 0.0, 0.0]), (Shape::Client, [14.0, 1.0, 0.0]), (Shape::Client034, [0.0; 3])] {
            let mut s = driving([15.0, 0.0, 0.0]);
            s.vehicle.as_mut().unwrap().angvel = [0.0, 0.0, 0.5];
            let before = s.vehicle.unwrap();
            client_shaped(&mut s, shape, [14.0, 1.0, 0.0]);
            let v = s.vehicle.unwrap();
            assert_eq!((v.model, v.seat, v.pos, v.rot), (before.model, before.seat, before.pos, before.rot));
            assert_eq!(v.vel, want, "{shape:?}");
            assert_eq!(v.angvel, if shape == Shape::Bot { [0.0, 0.0, 0.5] } else { [0.0; 3] }, "{shape:?}");
        }
        // On foot nothing changes.
        let mut foot = PlayerState { vel: [3.0, 0.0, 0.0], ..Default::default() };
        client_shaped(&mut foot, Shape::Client, [9.0, 0.0, 0.0]);
        assert_eq!(foot.vel, [3.0, 0.0, 0.0]);
    }

    /// RealGame::track_velocity on a straight 15 m/s drive sent every 50 ms: settles on 15 m/s within ~0.3 s;
    /// a teleport reads as 0, then it recovers.
    #[test]
    fn vel_track_follows_position_deltas() {
        let mut tr = VelTrack::default();
        let mut x = 0.0;
        let mut v = [0.0; 3];
        for k in 0..20u64 {
            v = tr.update([x, 5.0, 0.0], k * SEND_EVERY_US);
            x += 15.0 * 0.05;
            if k == 6 {
                assert!((v[0] - 15.0).abs() < 0.5, "after 0.3 s: {v:?}");
            }
        }
        assert!((v[0] - 15.0).abs() < 0.01 && v[1].abs() < 1e-6, "{v:?}");
        // Teleport 500 m in one step.
        assert_eq!(tr.update([x + 500.0, 5.0, 0.0], 20 * SEND_EVERY_US), [0.0; 3]);
        // Same time stamp twice: no division by ~0, the last value stands.
        assert_eq!(tr.update([x + 501.0, 5.0, 0.0], 20 * SEND_EVERY_US), [0.0; 3]);
    }

    /// B101: the receiver's InterpBuffer extrapolates a car along `vehicle.vel`. A 0.0.34-shaped car (vel 0)
    /// stands still past the newest snapshot; bot- and 0.0.35-client-shaped ones keep moving.
    #[test]
    fn client_shaped_car_in_extrapolation() {
        for (shape, moved) in [(Shape::Bot, true), (Shape::Client, true), (Shape::Client034, false)] {
            let mut b = revived_net::InterpBuffer::new();
            let mut s = driving([15.0, 0.0, 0.0]);
            client_shaped(&mut s, shape, [15.0, 0.0, 0.0]);
            b.push(1_000_000, s);
            let (out, _) = b.sample(1_000_000 + 100_000 + 200_000).unwrap(); // 200 ms past it
            let x = out.vehicle.unwrap().pos[0];
            assert_eq!(x > 12.0, moved, "{shape:?}: x={x}");
        }
    }

    #[test]
    fn vehicle_shape_flag() {
        let a = |v: &[&str]| parse_args(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(a(&[]).unwrap().shape, Shape::Bot);
        assert_eq!(a(&["--vehicle-shape", "client"]).unwrap().shape, Shape::Client);
        assert_eq!(a(&["--vehicle-shape", "client-0.0.34"]).unwrap().shape, Shape::Client034);
        assert!(a(&["--vehicle-shape", "real"]).is_err());
    }

    #[test]
    fn vehicle_class_flag_and_states() {
        use revived_net::proto::{gear, light_bits, veh_class};
        let a = |v: &[&str]| parse_args(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(a(&["--vehicle-class", "plane"]).unwrap().veh_class, Some(veh_class::PLANE));
        assert_eq!(a(&["--wanted", "3"]).unwrap().wanted, 3);
        assert!(a(&["--wanted", "7"]).is_err());
        assert_eq!(a(&["--stance", "sit:5EA70001"]).unwrap().stance, (0, 0x5EA7_0001));
        assert_eq!(a(&["--stance", "cover"]).unwrap().stance.0, revived_net::proto::flags::IN_COVER);
        assert!(a(&["--stance", "sit:0"]).is_err() && a(&["--stance", "nap"]).is_err());
        assert_eq!(a(&["--weapon-look", "a,0x0b"]).unwrap().weapon_look, Some(vec![10, 11]));
        assert!(a(&["--vehicle-class", "zeppelin"]).is_err());
        assert_eq!(bot_ext(veh_class::PLANE, 1.0, [50.0, 0.0, 0.0]).gear, gear::DEPLOYED);
        assert_eq!(bot_ext(veh_class::PLANE, 9.0, [50.0, 0.0, 0.0]).gear, gear::RETRACTED);
        assert_eq!(bot_ext(veh_class::HELI, 2.0, [0.0; 3]).rotor, 128);
        assert!(bot_ext(veh_class::BOAT, 2.0, [0.0; 3]).has(revived_net::proto::ext_bits::ANCHORED));
        assert_eq!(bot_ext(veh_class::TRAIN, 2.0, [12.0, 0.0, 0.0]).cruise, 12.0);
        let car = a(&["--siren", "silent", "--lights", "high", "--indicators", "hazard", "--engine", "off", "--back-weapons", "0xA,B"]).unwrap();
        assert_eq!(car.lights, Some((true, light_bits::SIREN | light_bits::SIREN_MUTED | light_bits::ON | light_bits::FULLBEAM | light_bits::LEFT | light_bits::RIGHT)));
        assert_eq!(car.back_weapons, [0xA, 0xB]);
        assert!(a(&["--siren", "loud"]).is_err() && a(&["--back-weapons", "A,B,C"]).is_err());
        let ext = bot_lit(bot_ext(veh_class::CAR, 2.0, [12.0, 0.0, 0.0]), car.lights);
        assert_eq!(describe_ext(veh_class::CAR, &ext), "automobile: gear - rotor 0.00 engine off lights on high beams left indicator right indicator siren (muted)");
        assert!(a(&[]).unwrap().lights.is_none() && bot_lit(bot_ext(veh_class::CAR, 2.0, [0.0; 3]), None).has(revived_net::proto::ext_bits::ENGINE_ON));
        assert_eq!(describe_ext(veh_class::PLANE, &bot_ext(veh_class::PLANE, 9.0, [1.0; 3])), "plane: gear 3 rotor 1.00 engine on");
    }

    #[test]
    fn vehicle_colours_flag() {
        let a = |v: &[&str]| parse_args(&v.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert_eq!(a(&[]).unwrap().colours, None);
        assert_eq!(a(&["--vehicle-colours", "12, 0,111,156"]).unwrap().colours, Some([12, 0, 111, 156]));
        assert!(a(&["--vehicle-colours", "1,2,3"]).is_err());
        assert!(a(&["--vehicle-colours", "1,2,3,256"]).is_err());
    }

    #[test]
    fn fake_traffic_models_cycle_and_key_0_swaps() {
        let models = [0xA, 0xB, 0xC];
        let at = |t: f64| fake_traffic([0.0; 3], 4, t, &models, Some(2.0));
        let (a, b) = (at(1.9), at(2.1));
        assert_eq!(a.iter().map(|e| e.model).collect::<Vec<_>>(), vec![0xA, 0xB, 0xC, 0xA]);
        assert_eq!((b[0].key, b[0].model), (0, 0xB), "key 0 is now another model");
        let d = ((a[0].pos[0] - b[0].pos[0]).powi(2) + (a[0].pos[1] - b[0].pos[1]).powi(2)).sqrt();
        assert!(d > 30.0, "and somewhere else on its ring: {d}");
        assert_eq!(b[1].model, 0xB, "other keys keep theirs");
        assert!(fake_traffic([0.0; 3], 2, 5.0, &[], None).iter().all(|e| e.model == 0));
    }

    #[test]
    fn aim_at_points_at_the_target_or_along_the_heading() {
        // Target due west (-x), 10 m away and 1 m lower: heading +90 degrees, pitch slightly down.
        let (yaw, pitch, dir) = aim_at([0.0, 0.0, 1.4], Some([-10.0, 0.0, 0.4]), 0.0);
        assert!((yaw - std::f32::consts::FRAC_PI_2).abs() < 1e-5, "{yaw}");
        assert!((pitch - (-1.0f32).atan2(10.0)).abs() < 1e-5);
        assert!((dir[0] + pitch.cos()).abs() < 1e-5 && dir[1].abs() < 1e-5 && dir[2] < 0.0, "{dir:?}");
        // No target: the old shot (heading, slightly down).
        let (yaw, pitch, dir) = aim_at([0.0; 3], None, 1.0);
        assert_eq!((yaw, pitch), (1.0, -0.1));
        let n = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
        assert!((n - 1.0).abs() < 1e-5);
        assert_eq!(aim_at([0.0; 3], Some([0.0, 0.0, 5.0]), 2.0).0, 2.0, "straight above us: keep the heading");
    }

    #[test]
    fn path_traffic_follows_the_files_spread_out() {
        let road = Path::parse("0 0 0 5 0 0 1234 0 0 0 0 0 1\n10 100 0 5 0 0 1234 0 0 0 0 0 1\n").unwrap();
        let walk = Path::parse("0 50 50 5 0 1\n10 50 60 5 0 1\n").unwrap();
        let paths = [road, walk];
        let cars = path_traffic(&paths, 4, 1.0, &[0xAB]);
        assert_eq!(cars.iter().map(|e| e.key).collect::<Vec<_>>(), vec![0, 1, 2, 3]);
        assert_eq!((cars[0].pos[0], cars[0].model), (10.0, 1234), "1 s along the road, the file's car");
        assert!((cars[0].vel[0] - 10.0).abs() < 1e-4);
        assert_eq!((cars[1].pos[1], cars[1].model), (51.0, 0xAB), "walk file: --ambient-models");
        assert_eq!(cars[2].pos[0], 80.0, "second car on the road starts 7 s later");
        assert!(path_traffic(&[], 3, 0.0, &[]).is_empty());
    }

    #[test]
    fn load_paths_reads_a_folder_and_refuses_an_empty_one() {
        let d = std::env::temp_dir().join(format!("revived-b113-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        assert!(load_paths(&d).is_err());
        std::fs::write(d.join("b.txt"), "0 0 0 0 0 0\n1 1 0 0 0 0\n").unwrap();
        std::fs::write(d.join("a.txt"), "0 5 0 0 0 0\n1 6 0 0 0 0\n").unwrap();
        let p = load_paths(&d).unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].sample(0.0).pos[0], 5.0, "sorted by name");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
