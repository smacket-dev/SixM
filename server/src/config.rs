//! `revived-server.toml`: flat `key = value` lines (a small TOML subset, no tables or arrays).
//!
//! ```toml
//! port = 7777                 # UDP port
//! bind = "0.0.0.0"            # address to listen on; "127.0.0.1" for loopback tests
//! password = ""               # empty = no password
//! max_players = 16           # 1..128 (SixM v0.3, protocol 30)
//! scoped_sync = false        # SixM: reduce distant updates and scope ambient appearances
//! stream_radius = 1000        # SixM v0.2: with scoped_sync, players stream in at this many metres or closer
//! stream_hysteresis = 100     #   and stream out beyond radius + hysteresis
//! distant_interval_ms = 200   #   a streamed-out player is sampled this often (0 = never; else 50..1000)
//! bucket.1 = "Ari, Bea"      # SixM: named players in an independent world (unlisted = 0)
//! bucket.1.stream_radius = 300   # SixM v0.2: per-bucket overrides of the three settings above
//! motd = "Welcome to ReVIved"
//! exe_sha256 = ""             # if set, only games whose vodka.exe or larp.exe has this SHA-256 may join (so only one host)
//! clock_start = 720           # game clock at server start, minutes since midnight
//! seconds_per_minute = 2.0    # real seconds per game minute
//! weather = 0                 # weather type hash sent to joiners; 0 = leave the weather alone
//! ambient = false             # B99/A80: share one player's traffic and pedestrians with everyone
//! record = ""                 # B107: folder to record every player's path into ("" = off)
//! pvp = "on"                  # B129: "off", "opt-in", "on" or "teams" (see pvp.rs)
//! name = "My server"          # A139: shown in the launcher's server list (48 characters)
//! description = ""            # A139: 200 characters
//! tags = "freeroam, pvp"      # A139: up to 5 tags of 20 characters, comma-separated
//! lobby = "local"             # A139: "local" (address / VPN), "private" (code), "public" (listed)
//! host = ""                   # B127 (P3.1): roles and permission nodes, see perms.rs:
//! admins = ""                 #   host, admins, moderators, guests = comma-separated names
//! default_role = "player"     #   everyone not named; nodes.<role> = "+node, -node.*" changes a role's nodes
//! ace = "add_ace group.vip trainer.self.god allow"   # v0.3: FiveM-style ACE lines, repeatable, see ace.rs
//! movement_rate = 32          # SixM v0.3: KiB a second of other players' movement each player gets at most (nearest first)
//! download_rate = 256         # SixM v0.4: KiB a second each player gets of client scripts and latent events at most
//!                             # (16..2048); a slower connection gets what it can carry
//! perf_every = 0              # SixM: log tick time and traffic every N seconds (0 = off)
//! resources = ""              # SixM: resources folder ("" = no resources); see docs/sixm/resources.md
//! server_cfg = ""             # SixM: console lines run at boot (convars, ACE, exec, ensure); see docs/sixm/console.md
//! state_bag_strict = false    # SixM v0.2: true = clients may write no state bag (sv_stateBagStrictMode)
//! respawn_delay_ms = 5000     # SixM v0.2: a dead player may respawn this long after dying (0..600000)
//! health_strict = false       # SixM v0.2: true = players' own healing is capped at regeneration (weapons.rs)
//! anticheat = true            # SixM v0.8: cheat checks (docs/sixm/anticheat.md); each is "off", "log", "kick" or "ban":
//! ac_speed = "log"            #   ac_speed, ac_teleport, ac_health, ac_entities, ac_events, ac_explosions ("log"), ac_weapons ("off")
//! ac_blocked_explosions = ""  #   SixM v0.2: explosion types players may never cause ("38, 59"); always refused
//! ac_strikes = 3              #   findings of one check within ac_window seconds (60) before kick or ban act
//! ac_ban = "7d"               #   how long an anticheat ban lasts ("perm" = forever)
//! identity_scope = ""         # SixM v0.3: 64 hex digits naming this server for players' `sixm:` identifiers
//!                             #   ("" = sixm-server.identity, created on first start; share it to keep ids across hosts)
//! directory = ""              # SixM v0.3: a sixm-directory "host:port" to register with ("" = none). Only with
//!                             #   lobby "public" (listed) or "private" (join code only); see docs/sixm/directory.md
//! health_port = 0             # SixM v0.6: answer /health and /metrics on 127.0.0.1:N only (0 = off); see docs/sixm/monitoring.md
//! http_handlers = false       # SixM v0.4: also serve resources' SetHttpHandler under /<resource>/ on that port; see docs/sixm/http.md
//! dashboard_port = 0          # SixM v0.6: the web admin dashboard on 127.0.0.1:N only (0 = off); see docs/sixm/dashboard.md
//! restart_times = ""          # SixM v0.6: daily restarts at local times, "06:00, 18:00" ("" = none)
//! update_source = ""          # SixM v0.6: an https address or folder with signed server builds ("" = no updates); see docs/sixm/updates.md
//! update_key = ""             # SixM v0.6: the public key (64 hex digits) the release list must be signed with
//! update_mode = "notify"      # SixM v0.6: "notify", "restart" (at the next planned restart) or "empty" (once nobody is on)
//! update_check_hours = 6      # SixM v0.6: hours between checks, 1..168
//! update_protocol_changes = false  # SixM v0.6: also install builds players need a new client for
//! restart_warnings = "30, 15, 10, 5, 4, 3, 2, 1"  # SixM v0.6: chat warnings, minutes before a restart
//! queue_size = 0              # SixM v0.3: players who may wait for a slot on a full server (0 = refuse them)
//! queue_priority = ""         # SixM v0.3: "group.admin = 100, group.vip = 10": ACE principals that go first
//! mods_default = "allow"      # SixM v0.5: client mods no list names: "allow", "warn" or "refuse" (mods.rs)
//! mods_allow = ""             #   file names (* = anything) or sha256:<hex>, comma-separated
//! mods_warn = ""
//! mods_refuse = ""            #   such as "trainer*.asi, sha256:<64 hex digits>"
//! deferral_timeout = 120      # SixM v0.3: seconds scripts may take to check a join before it is refused
//! assets = true               # SixM v0.4: send resources' files and stream/ folders over HTTP (TCP, same port); see docs/sixm/assets.md
//! files_address = ""          # SixM: "https://files.example.com" when a proxy there passes on the files; see docs/sixm/proxies.md
//! info_pages = true           # SixM: /info.json, /players.json and /dynamic.json for tools and server lists, on assets' port; see docs/sixm/server-info.md
//! assets_connections = 64     # SixM v0.4: most asset downloads at once
//! assets_per_address = 4      # SixM v0.4: most asset downloads at once from one address
//! assets_rate_kib = 0         # SixM v0.4: pace each download to N KiB/s (0 = unpaced)
//! assets_max_file_mib = 256   # SixM v0.4: largest delivered file
//! assets_max_total_mib = 4096 # SixM v0.4: largest sum of delivered files
//! screenshot_keep = 200       # SixM v0.6: moderation screenshots kept in screenshots/ (newest first); see docs/sixm/screenshots.md
//! screenshot_days = 30        # SixM v0.6: delete screenshots older than this many days (0 = no age limit)
//! screenshot_max_kib = 2048   # SixM v0.6: largest screenshot a player's game may send
//! screenshot_total_mib = 512  # SixM v0.6: most disk the kept screenshots may use
//! client_crash_keep = 100     # SixM v0.6: players' crash reports kept in crash-reports/clients/
//! player_records = true       # SixM v0.6: remember players: visits, names, notes, warnings, kicks and bans; see docs/sixm/player-records.md
//! player_records_days = 365   # SixM v0.6: delete a player's record this many days after their last visit (0 = never)
//! voice = true                # SixM v0.3: relay players' voice (protocol 9); see docs/sixm/voice.md
//! voice_proximity = true      # SixM v0.3: players hear each other by distance (off: only targets and channels)
//! voice_client_channels = false # SixM v0.3: clients may choose and listen to legacy channels (FiveM's sv_mumble)
//! max_wanted_level = 6        # SixM v0.2: highest wanted level players' games may give (0..6; scripts change it per bucket)
//! police = true               # SixM v0.2: police respond to wanted players (false: law dispatch services off in every bucket)
//! backup_hours = 0            # SixM v0.6: hours between automatic backups (0 = none); see docs/sixm/backups.md
//! backup_keep = 10            # SixM v0.6: newest backups kept of each kind, 1..1000
//! backup_max_mib = 2048       # SixM v0.6: most data one backup may hold, 1..1048576
//! ```

use std::collections::BTreeMap;
use std::fmt;

use revived_net::proto::{info, parse_hex32};
use sixm_config::{strip_comment, unquote};

use crate::mods::Level;
use crate::pvp::Rule;

// B127: declared here, not in lib.rs.
#[path = "perms.rs"]
pub mod perms;

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub port: u16,
    pub bind: String,
    pub password: String,
    pub max_players: u8,
    pub scoped_sync: bool, // SixM: opt in per server
    pub buckets: crate::routing::Assignments, // SixM: name-based routing
    /// SixM v0.2: interest radii and distant sampling for `scoped_sync` (the root world's, and every bucket's
    /// unless `bucket_streaming` overrides a setting).
    pub streaming: Streaming,
    pub bucket_streaming: BTreeMap<u8, StreamingOverride>,
    pub motd: String,
    pub exe_sha256: Option<[u8; 32]>,
    pub clock_start: u16,
    pub seconds_per_minute: f64,
    pub weather: u32,
    /// B99/A80: ambient world sync on (host-authoritative traffic and peds). Off by default.
    pub ambient: bool,
    /// B107: record each player's path into this folder (empty = off).
    pub record: String,
    /// B129: who may hurt whom (players' passive mode works under every rule but `off`).
    pub pvp: Rule,
    /// A139: how the launcher lists this server (see `revived_proto::info`).
    pub name: String,
    pub description: String,
    pub tags: Vec<String>,
    pub lobby: u8,
    /// Include player names in unauthenticated single-world UDP discovery replies.
    pub discovery_player_names: bool,
    /// B127 (P3.1): who has which role, and each role's permission nodes.
    pub roles: perms::RolesConfig,
    /// SixM v0.4 (protocol 23): the most KiB a second of client scripts and latent events sent to one player.
    pub download_rate: u16,
    /// SixM v0.3: the most KiB a second of other players' movement sent to one player (see `snapshot`).
    pub movement_rate: u16,
    /// SixM: log tick timing and traffic every this many seconds (0 = off).
    pub perf_every: u16,
    /// SixM: resources folder; empty means the resource manager is off.
    pub resources: String,
    /// Optional resource that must already be running after server.cfg at startup.
    pub required_resource: String,
    /// Bounded opt-in conjunction of independent, exact resource names.
    pub required_resources: Vec<String>,
    /// SixM: `server.cfg`-style file of resource commands run at boot (empty = none).
    pub server_cfg: String,
    /// SixM v0.2: FiveM's `sv_stateBagStrictMode`: clients may not write any state bag.
    pub state_bag_strict: bool,
    /// SixM v0.3: the scope players' keys and `sixm:` identifiers are derived under. `None`: the server binary
    /// loads or creates `sixm-server.identity` (main.rs); a [`crate::Server`] built without one uses all zeros.
    pub identity_scope: Option<[u8; 32]>,
    /// SixM v0.2 (protocol 7): how long a dead player waits before the server lets it respawn.
    pub respawn_delay_ms: u32,
    /// SixM v0.2 (protocol 7): players' own healing past natural regeneration is refused (weapons.rs).
    pub health_strict: bool,
    /// SixM v0.3 (protocol 9): `voice`, `voice_proximity`, `voice_client_channels`.
    pub voice: crate::voice::Rules,
    /// SixM v0.2 (protocol 17): `max_wanted_level` (0..6) and `police`, every bucket's starting wanted rules.
    pub max_wanted_level: u8,
    pub police: bool,
    /// SixM v0.8: the cheat checks and what they do (`anticheat`, `ac_*`; anticheat.rs).
    pub anticheat: crate::anticheat::Settings,
    /// SixM v0.3: the directory to register with (`host:port`, empty = none). Used only when `lobby` is public or
    /// private (docs/sixm/directory.md).
    pub directory: String,
    /// SixM: easy hosting (docs/sixm/hosting.md). `upnp`: ask the home router to forward the game port (UPnP IGD,
    /// then NAT-PMP) while the server runs. `relay`: a relay (`host:port`) players can join through when a direct
    /// path fails; `relay_secret`: the relay's shared secret, if it wants one.
    pub upnp: bool,
    pub relay: String,
    pub relay_secret: String,
    /// SixM v0.6: the local-only health endpoint's port on 127.0.0.1 (0 = off).
    pub health_port: u16,
    /// SixM v0.4: serve resources' `SetHttpHandler` handlers on the health port too (off by default).
    pub http_handlers: bool,
    /// SixM v0.6: the web admin dashboard's port on 127.0.0.1 (0 = off).
    pub dashboard_port: u16,
    /// SixM v0.6: daily restart times, minutes after local midnight ([`crate::restart::parse_times`]).
    pub restart_times: Vec<u16>,
    /// SixM v0.6: restart warning lead times in minutes, longest first.
    pub restart_warnings: Vec<u32>,
    /// SixM v0.6: `update_source`, `update_key`, `update_mode`, ... ([`crate::update`]).
    pub update: crate::update::Settings,
    /// SixM v0.3 (protocol 8): joins that may wait for a slot on a full server (0: refused at once).
    pub queue_size: u16,
    /// SixM v0.3: queue priority by ACE principal (higher first), as configured; the host checks membership.
    pub queue_priority: Vec<(String, i32)>,
    /// SixM v0.3: seconds scripts' deferrals may take before the join is refused.
    pub deferral_timeout_s: u32,
    /// SixM v0.5 (protocol 19): which client mods may join (`mods_default`, `mods_allow`, `mods_warn`, `mods_refuse`).
    pub mods: crate::mods::Policy,
    /// SixM v0.4: the asset server (docs/sixm/assets.md).
    pub assets: bool,
    /// SixM: the public JSON pages on the asset server (docs/sixm/server-info.md).
    pub info_pages: bool,
    /// SixM: where players get files, when it isn't the game's own address and port (docs/sixm/proxies.md). Empty: it is.
    pub files_address: String,
    pub assets_connections: usize,
    pub assets_per_address: usize,
    pub assets_rate_kib: u64,
    pub assets_max_file_mib: u64,
    pub assets_max_total_mib: u64,
    /// SixM v0.6: screenshot and client crash report retention (docs/sixm/screenshots.md).
    pub captures: crate::captures::Limits,
    /// SixM v0.6: `player_records`, `player_records_days` (docs/sixm/player-records.md).
    pub records: crate::records::Settings,
    /// SixM v0.6: `backup_hours`, `backup_keep`, `backup_max_mib` (docs/sixm/backups.md).
    pub backup: crate::backup::Settings,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            port: 7777,
            bind: "0.0.0.0".into(),
            password: String::new(),
            max_players: 16,
            scoped_sync: false, // SixM: preserve upstream relay by default
            buckets: Default::default(), // SixM: one shared world
            streaming: Streaming::default(),
            bucket_streaming: BTreeMap::new(),
            motd: String::new(),
            exe_sha256: None,
            clock_start: 720,
            seconds_per_minute: 2.0,
            weather: 0,
            ambient: false,
            record: String::new(),
            pvp: Rule::On,
            name: String::new(),
            description: String::new(),
            tags: Vec::new(),
            lobby: 0,
            discovery_player_names: true,
            roles: perms::RolesConfig::default(),
            download_rate: (revived_net::bulk::DEFAULT_RATE / 1024) as u16,
            movement_rate: 32,
            perf_every: 0,
            resources: String::new(),
            required_resource: String::new(),
            required_resources: Vec::new(),
            server_cfg: String::new(),
            state_bag_strict: false,
            identity_scope: None,
            respawn_delay_ms: crate::weapons::RESPAWN_DELAY_MS,
            health_strict: false,
            voice: Default::default(),
            max_wanted_level: revived_net::proto::MAX_WANTED_LEVEL,
            police: true,
            anticheat: Default::default(),
            directory: String::new(),
            upnp: false,
            relay: String::new(),
            relay_secret: String::new(),
            health_port: 0,
            http_handlers: false,
            dashboard_port: 0,
            restart_times: Vec::new(),
            restart_warnings: crate::restart::DEFAULT_WARNINGS.to_vec(),
            update: Default::default(),
            queue_size: 0,
            queue_priority: Vec::new(),
            deferral_timeout_s: crate::connecting::DEFAULT_DEFERRAL_TIMEOUT_S,
            mods: Default::default(),
            assets: true,
            info_pages: true,
            files_address: String::new(),
            assets_connections: 64,
            assets_per_address: 4,
            assets_rate_kib: 0,
            assets_max_file_mib: 256,
            captures: crate::captures::Limits::default(),
            records: Default::default(),
            assets_max_total_mib: 4096,
            backup: Default::default(),
        }
    }
}

/// SixM v0.3: `queue_priority = "group.admin = 100, group.vip = 10"`: ACE principals and their queue priorities.
pub fn parse_priorities(s: &str) -> Result<Vec<(String, i32)>, String> {
    let mut v = Vec::new();
    for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (p, n) = part.split_once('=').ok_or_else(|| format!("queue_priority: expected principal = number, got {part:?}"))?;
        let p = p.trim().to_ascii_lowercase();
        if !perms::ace::valid_principal(&p) {
            return Err(format!("queue_priority: {p:?} is not a principal (group.<name>, identifier.<type>:<value>, ...)"));
        }
        let n: i32 = n.trim().parse().map_err(|_| format!("queue_priority: {:?} is not a whole number", n.trim()))?;
        v.push((p, n));
    }
    Ok(v)
}

/// SixM v0.2: one world's interest settings for `scoped_sync` (docs/sixm/scoped-sync.md).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Streaming {
    /// A player streams in for another at this distance or closer, in metres.
    pub radius_m: u16,
    /// ...and streams out beyond `radius_m + hysteresis_m`.
    pub hysteresis_m: u16,
    /// A streamed-out player is sampled this often (0: never, as FiveM's OneSync culling).
    pub distant_interval_ms: u16,
}

impl Default for Streaming {
    fn default() -> Self {
        Self { radius_m: 1000, hysteresis_m: 100, distant_interval_ms: 200 }
    }
}

impl Streaming {
    pub const RADIUS_M: std::ops::RangeInclusive<u16> = 10..=20_000;
    pub const HYSTERESIS_M: std::ops::RangeInclusive<u16> = 0..=5_000;
    pub const INTERVAL_MS: std::ops::RangeInclusive<u16> = 50..=1_000;

    pub fn interest(&self) -> revived_net::focus::Interest {
        revived_net::focus::Interest { enter_m: f64::from(self.radius_m), exit_m: f64::from(self.exit_m()) }
    }

    pub fn exit_m(&self) -> u16 {
        self.radius_m.saturating_add(self.hysteresis_m)
    }

    /// What a client hears after its Welcome.
    pub fn policy(&self) -> revived_net::proto::Event {
        revived_net::proto::Event::StreamPolicy { enter_m: self.radius_m, exit_m: self.exit_m(), interval_ms: self.distant_interval_ms }
    }

    /// Sets one of the three keys (without any `bucket.N.` prefix) after checking its range.
    fn set(&mut self, key: &str, v: &str) -> Result<bool, String> {
        let n: u16 = v.parse().map_err(|_| format!("{key}: {v:?} is not a whole number"))?;
        match key {
            "stream_radius" if Self::RADIUS_M.contains(&n) => self.radius_m = n,
            "stream_radius" => return Err(format!("stream_radius must be {}..{} metres", Self::RADIUS_M.start(), Self::RADIUS_M.end())),
            "stream_hysteresis" if Self::HYSTERESIS_M.contains(&n) => self.hysteresis_m = n,
            "stream_hysteresis" => return Err(format!("stream_hysteresis must be 0..{} metres", Self::HYSTERESIS_M.end())),
            "distant_interval_ms" if n == 0 || Self::INTERVAL_MS.contains(&n) => self.distant_interval_ms = n,
            "distant_interval_ms" => {
                return Err(format!("distant_interval_ms must be 0 (none) or {}..{}", Self::INTERVAL_MS.start(), Self::INTERVAL_MS.end()))
            }
            _ => return Ok(false),
        }
        Ok(true)
    }
}

/// SixM v0.2: a bucket's own values for some of the [`Streaming`] settings (the rest follow the root's).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StreamingOverride {
    pub radius_m: Option<u16>,
    pub hysteresis_m: Option<u16>,
    pub distant_interval_ms: Option<u16>,
}

impl StreamingOverride {
    pub fn over(&self, root: Streaming) -> Streaming {
        Streaming {
            radius_m: self.radius_m.unwrap_or(root.radius_m),
            hysteresis_m: self.hysteresis_m.unwrap_or(root.hysteresis_m),
            distant_interval_ms: self.distant_interval_ms.unwrap_or(root.distant_interval_ms),
        }
    }
}

impl Config {
    /// SixM v0.2: the streaming settings of bucket `id` (0: the root world).
    pub fn streaming_for(&self, id: u8) -> Streaming {
        self.bucket_streaming.get(&id).map_or(self.streaming, |o| o.over(self.streaming))
    }
}

#[derive(Debug, PartialEq)]
pub struct ConfigError {
    pub line: usize,
    pub msg: String,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "sixm-server.toml line {}: {}", self.line, self.msg) // SixM: name
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    /// Existing singular names keep their exact bytes. The parser prevents a
    /// nonempty singular value from being combined with a configured list.
    pub fn required_names(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.required_resource.as_str())
            .filter(|name| !name.is_empty())
            .chain(self.required_resources.iter().map(String::as_str))
    }

    /// No configured requirement is different from a configured, satisfied set.
    pub fn required_status(&self, is_running: impl FnMut(&str) -> bool) -> Option<bool> {
        let mut names = self.required_names().peekable();
        names.peek()?;
        Some(names.all(is_running))
    }

    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let mut c = Config::default();
        let mut required_resources_line = None;
        let mut update_line = 0;
        // SixM v0.2: where each bucket's first streaming override is, to point at one without players.
        let mut bucket_lines: BTreeMap<u8, usize> = BTreeMap::new();
        for (i, raw) in text.lines().enumerate() {
            let line = i + 1;
            let err = |msg: String| ConfigError { line, msg };
            let body = strip_comment(raw).trim();
            if body.is_empty() {
                continue;
            }
            let (k, v) = body.split_once('=').ok_or_else(|| err("expected key = value".into()))?;
            let (k, v) = (k.trim(), v.trim());
            let string = || unquote(v).ok_or_else(|| err(format!("{k}: expected a \"quoted string\"")));
            fn num<T: std::str::FromStr>(k: &str, v: &str, line: usize) -> Result<T, ConfigError> {
                v.parse().map_err(|_| {
                    // Only whole numbers get here with a value that is a number after all.
                    let msg = match v.parse::<f64>() {
                        Ok(_) if std::mem::size_of::<T>() <= 4 => {
                            format!("{k}: {v} is not a whole number from 0 to {}", (1u64 << (8 * std::mem::size_of::<T>())) - 1)
                        }
                        Ok(_) => format!("{k}: {v} is not a whole number from 0 up"),
                        Err(_) => format!("{k}: {v:?} is not a number"),
                    };
                    ConfigError { line, msg }
                })
            }
            match k {
                "port" => c.port = num(k, v, line)?,
                // SixM: snapshot scheduling and ambient appearance delivery.
                "scoped_sync" => c.scoped_sync = v.parse().map_err(|_| err("scoped_sync expects true or false".into()))?,
                // SixM v0.2: interest radii and distant sampling.
                "stream_radius" | "stream_hysteresis" | "distant_interval_ms" => {
                    c.streaming.set(k, v).map_err(err)?;
                }
                // SixM v0.2: a bucket's own streaming settings (bucket.N.stream_radius = 300).
                k if k.starts_with("bucket.") && k[7..].contains('.') => {
                    let (id, setting) = k[7..].split_once('.').unwrap();
                    let id = id.parse::<u8>().ok().filter(|id| (1..=15).contains(id)).ok_or_else(|| err(format!("{k}: bucket id must be 1..15")))?;
                    let mut one = Streaming::default();
                    if !one.set(setting, v).map_err(|e| err(format!("bucket.{id}.{e}")))? {
                        return Err(err(format!("unknown key {k:?}")));
                    }
                    let o = c.bucket_streaming.entry(id).or_default();
                    match setting {
                        "stream_radius" => o.radius_m = Some(one.radius_m),
                        "stream_hysteresis" => o.hysteresis_m = Some(one.hysteresis_m),
                        _ => o.distant_interval_ms = Some(one.distant_interval_ms),
                    }
                    bucket_lines.entry(id).or_insert(line);
                }
                // SixM: each configured bucket has independent simulation state.
                k if k.starts_with("bucket.") => c.buckets.add(&k[7..], &string()?).map_err(err)?,
                "bind" => c.bind = string()?,
                // SixM v0.2: FiveM's sv_stateBagStrictMode.
                "state_bag_strict" => c.state_bag_strict = v.parse().map_err(|_| err("state_bag_strict expects true or false".into()))?,
                "password" => c.password = string()?,
                // SixM v0.2 (protocol 7): weapons and damage.
                "respawn_delay_ms" => {
                    c.respawn_delay_ms = num(k, v, line)?;
                    if c.respawn_delay_ms > 600_000 {
                        return Err(err("respawn_delay_ms must be 0..600000".into()));
                    }
                }
                "health_strict" => c.health_strict = v.parse().map_err(|_| err("health_strict expects true or false".into()))?,
                "max_wanted_level" => {
                    c.max_wanted_level = v.parse().ok().filter(|l| *l <= revived_net::proto::MAX_WANTED_LEVEL).ok_or_else(|| err("max_wanted_level must be 0..6".into()))?;
                }
                "police" => c.police = v.parse().map_err(|_| err("police expects true or false".into()))?,
                "voice" => c.voice.on = v.parse().map_err(|_| err("voice expects true or false".into()))?,
                "voice_proximity" => c.voice.proximity = v.parse().map_err(|_| err("voice_proximity expects true or false".into()))?,
                "voice_client_channels" => c.voice.client_channels = v.parse().map_err(|_| err("voice_client_channels expects true or false".into()))?,
                // SixM v0.3: players' identifiers are per scope.
                "identity_scope" => {
                    let v = string()?;
                    c.identity_scope = if v.is_empty() { None } else { Some(parse_hex32(&v).ok_or_else(|| err("identity_scope: expected 64 hex digits".into()))?) };
                }
                "max_players" => {
                    c.max_players = v.parse().unwrap_or(0);
                    if !(1..=revived_net::proto::MAX_PLAYERS).contains(&c.max_players) {
                        return Err(err(format!("max_players: {v} is not a whole number from 1 to {}", revived_net::proto::MAX_PLAYERS)));
                    }
                }
                "motd" => c.motd = string()?,
                "name" => c.name = info::clean(&string()?, info::MAX_SERVER_NAME),
                "description" => c.description = info::clean(&string()?, info::MAX_DESCRIPTION),
                "tags" => {
                    c.tags = string()?.split(',').map(|t| info::clean(t, info::MAX_TAG)).filter(|t| !t.is_empty()).take(info::MAX_TAGS).collect();
                }
                "discovery_player_names" => c.discovery_player_names = v.parse().map_err(|_| err("discovery_player_names expects true or false".into()))?,
                "lobby" => {
                    c.lobby = match string()?.as_str() {
                        "local" => info::lobby::LOCAL,
                        "private" => info::lobby::PRIVATE,
                        "public" => info::lobby::PUBLIC,
                        other => return Err(err(format!("lobby: expected \"local\", \"private\" or \"public\", got {other:?}"))),
                    }
                }
                // SixM v0.3: opt-in directory registration.
                "directory" => {
                    let v = string()?;
                    if !v.is_empty() {
                        sixm_directory::client::parse_address(&v).map_err(|e| err(format!("directory: {e}")))?;
                    }
                    c.directory = v;
                }
                // SixM: easy hosting (docs/sixm/hosting.md).
                "upnp" => c.upnp = v.parse().map_err(|_| err("upnp expects true or false".into()))?,
                "relay" => {
                    let v = string()?;
                    if !v.is_empty() && !v.contains(':') {
                        return Err(err(format!("relay: expected \"host:port\" (the relay's control port, usually {}), got {v:?}", revived_net::relay::DEFAULT_PORT)));
                    }
                    c.relay = v;
                }
                "relay_secret" => c.relay_secret = string()?,
                "record" => c.record = string()?,
                "movement_rate" => {
                    c.movement_rate = num(k, v, line)?;
                    if !(8..=1024).contains(&c.movement_rate) {
                        return Err(err("movement_rate: expected 8..1024 KiB a second".into()));
                    }
                }
                "download_rate" => {
                    c.download_rate = num(k, v, line)?;
                    if !(16..=2048).contains(&c.download_rate) {
                        return Err(err("download_rate: expected 16..2048 KiB a second".into()));
                    }
                }
                "perf_every" => c.perf_every = num(k, v, line)?,
                // SixM v0.6: monitoring and scheduled restarts.
                "health_port" => c.health_port = num(k, v, line)?,
                // SixM v0.3: the join queue and deferral deadline.
                "queue_size" => c.queue_size = num(k, v, line)?,
                "queue_priority" => c.queue_priority = parse_priorities(&string()?).map_err(err)?,
                "deferral_timeout" => {
                    c.deferral_timeout_s = num(k, v, line)?;
                    if !(5..=3600).contains(&c.deferral_timeout_s) {
                        return Err(err("deferral_timeout: expected 5..3600 seconds".into()));
                    }
                }
                // SixM v0.5: the client mod policy.
                "mods_default" => {
                    let v = string()?;
                    c.mods.default = Level::parse(&v).ok_or_else(|| err(format!("mods_default: expected \"allow\", \"warn\" or \"refuse\", got {v:?}")))?;
                }
                "mods_allow" | "mods_warn" | "mods_refuse" => {
                    let level = Level::parse(&k["mods_".len()..]).expect("one of the levels");
                    c.mods.set(level, &string()?).map_err(|e| err(format!("{k}: {e}")))?;
                }
                "http_handlers" => c.http_handlers = v.parse().map_err(|_| err("http_handlers expects true or false".into()))?, // SixM v0.4
                "dashboard_port" => c.dashboard_port = num(k, v, line)?,
                "restart_times" => c.restart_times = crate::restart::parse_times(&string()?).map_err(err)?,
                "restart_warnings" => c.restart_warnings = crate::restart::parse_warnings(&string()?).map_err(err)?,
                // SixM v0.6: signed server updates.
                k if crate::update::Settings::is_key(k) => {
                    let text = matches!(k, "update_source" | "update_key" | "update_mode");
                    c.update.set(k, &if text { string()? } else { v.to_string() }).map_err(err)?;
                    update_line = line;
                }
                // SixM v0.4: asset delivery.
                "player_records" => c.records.on = v.parse().map_err(|_| err("player_records expects true or false".into()))?,
                "player_records_days" => {
                    c.records.days = num(k, v, line)?;
                    if c.records.days > 3650 {
                        return Err(err("player_records_days must be 0 (never) to 3650".into()));
                    }
                }
                // SixM: files at another address than the game's (docs/sixm/proxies.md).
                "files_address" => {
                    let v = string()?;
                    if !v.is_empty() {
                        sixm_assets::Url::parse(&v).map_err(|e| err(format!("files_address: {e}")))?;
                    }
                    c.files_address = v;
                }
                "info_pages" => c.info_pages = v.parse().map_err(|_| err("info_pages expects true or false".into()))?,
                "assets" => c.assets = v.parse().map_err(|_| err("assets expects true or false".into()))?,
                "assets_connections" | "assets_per_address" => {
                    let n: usize = num(k, v, line)?;
                    if n == 0 {
                        return Err(err(format!("{k}: must be at least 1 (set assets = false to turn delivery off)")));
                    }
                    if k == "assets_connections" { c.assets_connections = n } else { c.assets_per_address = n }
                }
                "assets_rate_kib" => c.assets_rate_kib = num(k, v, line)?,
                "assets_max_file_mib" | "assets_max_total_mib" => {
                    let n: u64 = num(k, v, line)?;
                    if n == 0 || n > 1 << 20 {
                        return Err(err(format!("{k}: expected 1 to 1048576")));
                    }
                    if k == "assets_max_file_mib" { c.assets_max_file_mib = n } else { c.assets_max_total_mib = n }
                }
                // SixM v0.6: moderation screenshots and players' crash reports.
                "screenshot_keep" | "client_crash_keep" => {
                    let n: usize = num(k, v, line)?;
                    if !(1..=100_000).contains(&n) {
                        return Err(err(format!("{k}: expected 1 to 100000")));
                    }
                    if k == "screenshot_keep" { c.captures.keep = n } else { c.captures.crash_keep = n }
                }
                "screenshot_days" => c.captures.days = num(k, v, line)?,
                "screenshot_max_kib" => {
                    c.captures.max_kib = num(k, v, line)?;
                    if !(64..=16384).contains(&c.captures.max_kib) {
                        return Err(err("screenshot_max_kib: expected 64 to 16384".into()));
                    }
                }
                "screenshot_total_mib" => {
                    c.captures.total_mib = num(k, v, line)?;
                    if c.captures.total_mib == 0 {
                        return Err(err("screenshot_total_mib: must be at least 1".into()));
                    }
                }
                // SixM v0.6: backups (docs/sixm/backups.md).
                "backup_hours" => c.backup.hours = num(k, v, line)?,
                "backup_keep" => {
                    c.backup.keep = num(k, v, line)?;
                    if !(1..=1000).contains(&c.backup.keep) {
                        return Err(err("backup_keep must be 1..1000".into()));
                    }
                }
                "backup_max_mib" => {
                    c.backup.max_mib = num(k, v, line)?;
                    if !(1..=1 << 20).contains(&c.backup.max_mib) {
                        return Err(err("backup_max_mib must be 1..1048576".into()));
                    }
                }
                "resources" => c.resources = string()?,
                "required_resource" => c.required_resource = string()?,
                "required_resources" => {
                    if required_resources_line.replace(line).is_some() {
                        return Err(err("required_resources: repeated setting".into()));
                    }
                    let value = string()?;
                    for part in value.split(',') {
                        let name = part.trim_matches([' ', '\t']);
                        if c.required_resources.len() == 16 || name.is_empty() || name.len() > 64
                            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
                            || c.required_resources.iter().any(|n| n == name)
                        {
                            return Err(err("required_resources: expected 1 to 16 distinct portable names (1 to 64 bytes each)".into()));
                        }
                        c.required_resources.push(name.to_owned());
                    }
                }
                "server_cfg" => c.server_cfg = string()?,
                "pvp" => {
                    let v = string()?;
                    c.pvp = Rule::parse(&v).ok_or_else(|| err(format!("pvp: expected \"off\", \"opt-in\", \"on\" or \"teams\", got {v:?}")))?;
                }
                "exe_sha256" => {
                    let s = string()?;
                    c.exe_sha256 = if s.is_empty() {
                        None
                    } else {
                        Some(parse_hex32(&s).ok_or_else(|| err("exe_sha256: expected 64 hex digits".into()))?)
                    };
                }
                "clock_start" => {
                    c.clock_start = num(k, v, line)?;
                    if c.clock_start >= 1440 {
                        return Err(err("clock_start must be 0..1439".into()));
                    }
                }
                "seconds_per_minute" => {
                    c.seconds_per_minute = num(k, v, line)?;
                    if c.seconds_per_minute.is_nan() || c.seconds_per_minute <= 0.0 {
                        return Err(err("seconds_per_minute must be above 0".into()));
                    }
                }
                "weather" => c.weather = num(k, v, line)?,
                "ambient" => {
                    c.ambient = match v {
                        "true" => true,
                        "false" => false,
                        _ => return Err(err(format!("ambient: expected true or false, got {v:?}"))),
                    }
                }
                k if perms::RolesConfig::is_key(k) => {
                    c.roles.set(k, &string()?).map_err(err)?;
                }
                // SixM v0.8: cheat detection.
                k if crate::anticheat::Settings::is_key(k) => c.anticheat.set(k, v).map_err(err)?,
                _ => return Err(err(format!("unknown key {k:?}"))),
            }
        }
        if let Some(line) = required_resources_line.filter(|_| !c.required_resource.is_empty()) {
            return Err(ConfigError { line, msg: "required_resources cannot be combined with nonempty required_resource".into() });
        }
        c.update.check().map_err(|msg| ConfigError { line: update_line, msg })?;
        // SixM v0.2: an override for a bucket nobody is assigned to would never apply.
        if let Some((id, line)) = bucket_lines.into_iter().find(|(id, _)| !c.buckets.has(*id)) {
            return Err(ConfigError { line, msg: format!("bucket.{id} has streaming settings but no players (add bucket.{id} = \"names\")") });
        }
        Ok(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_player_names_defaults_to_true_and_accepts_only_booleans() {
        assert!(Config::parse("").unwrap().discovery_player_names);
        assert!(Config::parse("discovery_player_names = true").unwrap().discovery_player_names);
        assert!(!Config::parse("discovery_player_names = false").unwrap().discovery_player_names);
        let err = Config::parse("discovery_player_names = \"false\"").unwrap_err();
        assert_eq!(err.line, 1);
        assert_eq!(err.msg, "discovery_player_names expects true or false");
    }

    #[test]
    fn required_resource_lists_are_exact_and_fail_closed() {
        let cfg = Config::parse("required_resources = \"Base ,\tmaps\"\nrequired_resource = \"\"").unwrap();
        assert_eq!(cfg.required_names().collect::<Vec<_>>(), ["Base", "maps"]);
        assert_eq!(cfg.required_status(|n| matches!(n, "Base" | "maps")), Some(true));
        assert_eq!(cfg.required_status(|n| n == "Base"), Some(false));
        assert_eq!(cfg.required_status(|n| n == "maps"), Some(false));
        assert_eq!(Config::default().required_status(|_| panic!("no configured name")), None);
        let singular = Config::parse("required_resource = \"  legacy,name  \"").unwrap();
        assert_eq!(singular.required_names().collect::<Vec<_>>(), ["  legacy,name  "]);

        let full = (0..16).map(|i| format!("maps-{i}")).collect::<Vec<_>>();
        assert_eq!(Config::parse(&format!("required_resources = \"{}\"", full.join(",")))
            .unwrap().required_names().count(), 16);
        let over = format!("{},extra", full.join(","));
        let long = "a".repeat(65);
        for value in ["", "Base,", ",Base", "Base,,maps", "Base,Base", "Base maps", "../maps",
            "démo", over.as_str(), long.as_str()]
        {
            let err = Config::parse(&format!("required_resources = \"{value}\"")).unwrap_err();
            assert_eq!(err.line, 1);
            assert_eq!(err.msg, "required_resources: expected 1 to 16 distinct portable names (1 to 64 bytes each)");
        }
        for value in [
            "required_resources = \"Base\"\nrequired_resources = \"maps\"",
            "required_resource = \"Base\"\nrequired_resources = \"maps\"",
            "required_resources = \"maps\"\nrequired_resource = \"Base\"",
        ] {
            assert!(Config::parse(value).is_err());
        }
    }

    #[test]
    fn defaults_and_every_key() {
        assert_eq!(Config::parse("").unwrap(), Config::default());
        let c = Config::parse(
            r#"
            # test server
            port = 7001
            bind = "127.0.0.1"
            password = "p#w \"x\""   # hash inside quotes is kept
            max_players = 4
            perf_every = 5
            download_rate = 512
            motd = "hi"
            exe_sha256 = "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD"
            clock_start = 90
            seconds_per_minute = 0.5
            weather = 12345
            ambient = true
            pvp = "teams"
            health_port = 30121
            dashboard_port = 40120
            restart_times = "18:00, 06:00"
            restart_warnings = "5, 1"
            "#,
        )
        .unwrap();
        assert_eq!(c.port, 7001);
        assert_eq!(c.bind, "127.0.0.1");
        assert_eq!(c.password, "p#w \"x\"");
        assert_eq!(c.max_players, 4);
        assert_eq!(c.perf_every, 5);
        assert_eq!(c.download_rate, 512);
        assert_eq!(Config::default().download_rate, 256);
        assert_eq!((Config::default().movement_rate, Config::parse("movement_rate = 8").unwrap().movement_rate), (32, 8));
        assert!(Config::parse("movement_rate = 7").is_err() && Config::parse("movement_rate = 1025").is_err());
        assert!(Config::parse("download_rate = 15").is_err() && Config::parse("download_rate = 2049").is_err());
        assert_eq!(c.exe_sha256.unwrap()[0], 0xba);
        assert_eq!((c.clock_start, c.seconds_per_minute, c.weather), (90, 0.5, 12345));
        assert!(c.ambient);
        assert_eq!(c.pvp, Rule::Teams);
        assert_eq!((c.health_port, c.restart_times.as_slice(), c.restart_warnings.as_slice()), (30121, &[360, 1080][..], &[5, 1][..]));
        assert!(Config::parse("restart_times = \"25:00\"").is_err());
        assert!(Config::parse("restart_warnings = \"0\"").is_err());
        assert!(Config::parse("health_port = 70000").is_err());
        assert_eq!(Config::parse("dashboard_port = 40120").unwrap().dashboard_port, 40120);
        assert_eq!(Config::default().dashboard_port, 0, "off by default");
        // SixM v0.6: screenshot retention.
        let c = Config::parse("screenshot_keep = 5\nscreenshot_days = 0\nscreenshot_max_kib = 512\nscreenshot_total_mib = 9\nclient_crash_keep = 7").unwrap();
        assert_eq!(c.captures, crate::captures::Limits { keep: 5, days: 0, max_kib: 512, total_mib: 9, crash_keep: 7 });
        assert!(Config::parse("screenshot_keep = 0").is_err());
        assert!(Config::parse("screenshot_max_kib = 99999").is_err());
        assert!(Config::parse("ambient = yes").is_err());
        assert!(Config::parse("pvp = \"sometimes\"").is_err());
    }

    #[test]
    fn errors_name_the_line() {
        assert_eq!(Config::parse("port = 7777\nport = x").unwrap_err().line, 2);
        assert_eq!(Config::parse("nope = 1").unwrap_err().line, 1);
        assert_eq!(Config::parse("password = bare").unwrap_err().line, 1);
        assert_eq!(Config::parse("max_players = 0").unwrap_err().line, 1);
        // SixM v0.3 (protocol 22): up to 48.
        assert_eq!(Config::parse("max_players = 128").unwrap().max_players, 128);
        for (text, says) in [
            ("max_players = 500", "max_players: 500 is not a whole number from 1 to 128"),
            ("port = 99999", "port: 99999 is not a whole number from 0 to 65535"),
            ("port = many", "port: \"many\" is not a number"),
        ] {
            assert_eq!(Config::parse(text).unwrap_err().msg, says);
        }
        assert_eq!(Config::parse("exe_sha256 = \"12\"").unwrap_err().line, 1);
        assert_eq!(Config::parse("port").unwrap_err().line, 1);
    }

    #[test]
    fn roles_keys() {
        let c = Config::parse("host = \"Owner\"\nadmins = \"a, b\"\ndefault_role = \"guest\"\nnodes.guest = \"trainer.self.heal\"").unwrap();
        assert_eq!(c.roles.role_of("owner"), perms::Role::Host);
        assert_eq!(c.roles.role_of("B"), perms::Role::Admin);
        assert_eq!(c.roles.role_of("x"), perms::Role::Guest);
        assert!(c.roles.allows(perms::Role::Guest, "trainer.self.heal"));
        assert_eq!(Config::parse("x = 1\nnodes.player = \"trainer.fly\"").unwrap_err().line, 1);
        assert_eq!(Config::parse("nodes.player = \"trainer.fly\"").unwrap_err().line, 1);
        assert!(Config::parse("admins = bare").is_err());
    }

    #[test]
    fn ace_lines() {
        let c = Config::parse("admins = \"sam\"\nace = \"add_ace group.vip trainer.self.god allow\"\nace = \"add_principal name.vera group.vip\"  # repeatable, in order").unwrap();
        assert_eq!(c.roles.aces.len(), 2);
        let p = perms::Perms::new(c.roles);
        assert!(p.has("vera", "trainer.self.god"));
        assert!(p.has("sam", "world.time"));
        assert_eq!(Config::parse("ace = \"add_principal a.b c.d\"\nace = \"add_principal c.d a.b\"").unwrap_err().line, 2);
        assert_eq!(Config::parse("ace = \"say hi\"").unwrap_err().line, 1);
    }

    #[test]
    fn listing_keys() {
        let c = Config::parse("name = \"Vice nights\"\ndescription = \"chill\"\ntags = \"freeroam, pvp ,, crime,a,b,c\"\nlobby = \"private\"").unwrap();
        assert_eq!(c.name, "Vice nights");
        assert_eq!(c.tags, vec!["freeroam", "pvp", "crime", "a", "b"]);
        assert_eq!(c.lobby, info::lobby::PRIVATE);
        assert!(Config::parse("lobby = \"open\"").is_err());
    }

    #[test]
    fn resource_keys() {
        let c = Config::parse("resources = \"resources\"\nserver_cfg = \"server.cfg\"").unwrap();
        assert_eq!((c.resources.as_str(), c.server_cfg.as_str()), ("resources", "server.cfg"));
        // SixM v0.4: server.cfg also holds convars and ACE lines, so it no longer needs resources.
        assert_eq!(Config::parse("port = 1\nserver_cfg = \"server.cfg\"").unwrap().server_cfg, "server.cfg");
        assert!(Config::parse("resources = resources").is_err());
    }

    #[test]
    fn streaming_settings_and_bucket_overrides() {
        let c = Config::parse("stream_radius = 400\ndistant_interval_ms = 0\nbucket.2 = \"Ari\"\nbucket.2.stream_hysteresis = 5").unwrap();
        assert_eq!(c.streaming, Streaming { radius_m: 400, hysteresis_m: 100, distant_interval_ms: 0 });
        // Root settings after the bucket's still apply to it, except the one it overrides.
        assert_eq!(c.streaming_for(2), Streaming { radius_m: 400, hysteresis_m: 5, distant_interval_ms: 0 });
        assert_eq!(c.streaming_for(0).interest().exit_m, 500.0);
        for bad in [
            "stream_radius = 5",
            "stream_radius = 20001",
            "stream_radius = -1",
            "stream_hysteresis = 5001",
            "distant_interval_ms = 20",
            "distant_interval_ms = 1001",
            "bucket.0.stream_radius = 300",
            "bucket.16.stream_radius = 300",
            "bucket.1.stream_speed = 3",
            "bucket.1.stream_radius = 2",
        ] {
            assert!(Config::parse(&format!("bucket.1 = \"Ari\"\n{bad}")).is_err(), "{bad}");
        }
        let e = Config::parse("bucket.3.stream_radius = 300\nbucket.1 = \"Ari\"").unwrap_err();
        assert_eq!(e.line, 1, "{e}");
        assert!(e.msg.contains("no players"), "{e}");
    }
}
