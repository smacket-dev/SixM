//! SixM: the limits an owner sets with FiveM's names: `rateLimiter_<name>_rate` and `_burst`, `sv_requestParanoia` and
//! `sv_clientConnectedTimeoutMilliseconds` (docs/sixm/console.md "Limits"). A name of FiveM's that has nothing to limit
//! here says so when it is set.

use crate::convar::Convars;

/// FiveM's `sv_requestParanoia`, in lower case.
pub const PARANOIA: &str = "sv_requestparanoia";
/// FiveM's `sv_clientConnectedTimeoutMilliseconds`, in lower case.
pub const TIMEOUT: &str = "sv_clientconnectedtimeoutmilliseconds";
/// Seconds a player's game may be silent, unless [`TIMEOUT`] says otherwise, and what that may say.
pub const TIMEOUT_MS: u64 = 10_000;
const TIMEOUT_RANGE_MS: std::ops::RangeInclusive<u64> = 5_000..=600_000;
/// Commands a player may send at once: FiveM's default.
pub const COMMAND_BURST: f64 = 14.0;
const PREFIX: &str = "ratelimiter_";
const MAX_RATE: f64 = 1e9;

/// `rate` a second on average, with bursts up to `burst`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rate {
    pub rate: f64,
    pub burst: f64,
}

/// A limiter SixM has.
struct Limiter {
    name: &'static str,
    default: Rate,
    /// The smallest burst: below it the largest thing allowed would never get through.
    least: f64,
}

const fn limiter(name: &'static str, rate: f64, burst: f64, least: f64) -> Limiter {
    Limiter { name, default: Rate { rate, burst }, least }
}

const LIMITERS: &[Limiter] = &[
    limiter("http_info", 4.0, 10.0, 1.0),
    limiter("http_players", 4.0, 10.0, 1.0),
    limiter("http_dynamic", 4.0, 10.0, 1.0),
    limiter("netCommand", 7.0, COMMAND_BURST, 1.0),
    limiter("netEvent", crate::netevent::EVENT_RATE, crate::netevent::EVENT_BURST, 1.0),
    limiter("netEventSize", crate::netevent::BYTE_RATE, crate::netevent::BYTE_BURST, revived_net::proto::netevent::MAX_EVENT_PAYLOAD as f64),
    limiter("rcon", crate::rcon::RATE, crate::rcon::BURST, 1.0),
    limiter("stateBag", crate::statebag::WRITE_RATE, crate::statebag::WRITE_BURST, 1.0),
    limiter("stateBagSize", crate::statebag::WRITE_BYTE_RATE, crate::statebag::WRITE_BYTE_BURST, revived_net::proto::MAX_STATE_PACKED as f64),
];

/// FiveM's other limiters, and why each does nothing here.
const UNUSED: &[(&str, &str)] = &[
    ("neteventflood", "a player over rateLimiter_netEvent is not dropped; ac_events in sixm-server.toml says what happens to it"),
    ("statebagflood", "a player over rateLimiter_stateBag is not dropped; the writes over it are"),
    ("netcommandflood", "a player over rateLimiter_netCommand is not dropped; the commands over it are"),
    ("netcommandsize", "a command is a chat line, which is short already"),
    ("netgameevent", GAME_EVENTS),
    ("netgameeventflood", GAME_EVENTS),
    ("res_http_handler", "resources' HTTP handlers answer this machine only, or a proxy there, which can limit requests"),
    ("resourcelist", "assets_per_address and assets_connections in sixm-server.toml limit downloads"),
];
const GAME_EVENTS: &str = "each kind of game event has a fixed limit of its own (docs/sixm/anticheat.md)";

/// `ratelimiter_<name>_rate` or `_burst` in lower case: the name, and whether it is the burst.
fn parts(key: &str) -> Option<(&str, bool)> {
    let rest = key.strip_prefix(PREFIX)?;
    rest.strip_suffix("_rate").map(|n| (n, false)).or_else(|| rest.strip_suffix("_burst").map(|n| (n, true)))
}

/// Whether `key` (lower case) is written like one of FiveM's limiter settings, with or without a use here.
pub fn is_limiter(key: &str) -> bool {
    parts(key).is_some()
}

fn find(name: &str) -> Option<&'static Limiter> {
    LIMITERS.iter().find(|l| l.name.eq_ignore_ascii_case(name))
}

/// Whether `key` (lower case) may have this value. Names this module doesn't know pass.
pub fn check(key: &str, value: &str) -> Result<(), String> {
    let value = value.trim();
    match key {
        PARANOIA => match value.parse::<u8>() {
            Ok(0..=3) => Ok(()),
            _ => Err(format!("sv_requestParanoia must be 0, 1, 2 or 3, not {value:?}")),
        },
        TIMEOUT => match value.parse::<u64>() {
            Ok(ms) if TIMEOUT_RANGE_MS.contains(&ms) => Ok(()),
            _ => Err(format!("sv_clientConnectedTimeoutMilliseconds must be a whole number from {} to {}, not {value:?}", TIMEOUT_RANGE_MS.start(), TIMEOUT_RANGE_MS.end())),
        },
        _ => {
            let Some((l, burst)) = parts(key).and_then(|(n, burst)| Some((find(n)?, burst))) else { return Ok(()) };
            // A rate of 0 would let nothing through once the burst is spent.
            let least = if burst { l.least } else { 0.1 };
            match value.parse::<f64>() {
                Ok(n) if (least..=MAX_RATE).contains(&n) => Ok(()),
                _ => Err(format!("rateLimiter_{}_{} must be a number from {least} to {MAX_RATE}, not {value:?}", l.name, if burst { "burst" } else { "rate" })),
            }
        }
    }
}

/// What to say when `name` is set and does nothing here.
pub fn note(name: &str) -> Option<String> {
    let key = name.to_ascii_lowercase();
    if !key.starts_with(PREFIX) {
        return None;
    }
    let why = match parts(&key) {
        None => "its name must end in _rate or _burst",
        Some((n, _)) if find(n).is_some() => return None,
        Some((n, _)) => UNUSED.iter().find(|(u, _)| *u == n).map_or("SixM has no limiter with this name (docs/sixm/console.md)", |(_, why)| why),
    };
    Some(format!("Note: {name} does nothing here: {why}."))
}

/// The limiter called `name` as the convars have it now.
pub fn rate(vars: &Convars, name: &str) -> Rate {
    let Some(l) = find(name) else { unreachable!("{name} is not in LIMITERS") };
    let read = |what: &str, default| vars.value(&format!("{PREFIX}{name}_{what}")).and_then(|v| v.trim().parse().ok()).unwrap_or(default);
    Rate { rate: read("rate", l.default.rate), burst: read("burst", l.default.burst) }
}

/// Kinds of game event `block_net_game_event` turns away, under FiveM's names. Those from server scripts still work.
const EVENTS: [&str; 7] = [
    "WEAPON_DAMAGE_EVENT",
    "EXPLOSION_EVENT",
    "START_PROJECTILE_EVENT",
    "FIRE_EVENT",
    "NETWORK_PTFX_EVENT",
    "NETWORK_PLAY_SOUND_EVENT",
    "REQUEST_PICKUP_EVENT",
];

/// One of [`EVENTS`], by its place there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum GameEventKind {
    Damage,
    Explosion,
    Projectile,
    Fire,
    Ptfx,
    Sound,
    Pickup,
}

/// The kinds of game event players may not cause.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Blocked(u8);

impl Blocked {
    pub fn has(self, kind: GameEventKind) -> bool {
        self.0 & (1 << kind as u8) != 0
    }

    /// `block_net_game_event <name>` (`on`) and `unblock_net_game_event <name>`. `Err`: SixM can't block it.
    pub fn set(&mut self, name: &str, on: bool) -> Result<(), String> {
        let Some(i) = EVENTS.iter().position(|e| e.eq_ignore_ascii_case(name)) else {
            return Err(format!("SixM can't block {name:?}, only {}", EVENTS.join(", ")));
        };
        if on { self.0 |= 1 << i } else { self.0 &= !(1 << i) }
        Ok(())
    }
}

/// The limits the game server itself keeps, in every world.
#[derive(Clone, Debug, PartialEq)]
pub struct Limits {
    pub net_command: Rate,
    pub net_event: Rate,
    pub net_event_size: Rate,
    pub state_bag: Rate,
    pub state_bag_size: Rate,
    pub timeout_us: u64,
    pub blocked: Blocked,
}

impl Limits {
    pub fn of(vars: &Convars, blocked: Blocked) -> Self {
        Self {
            net_command: rate(vars, "netCommand"),
            net_event: rate(vars, "netEvent"),
            net_event_size: rate(vars, "netEventSize"),
            state_bag: rate(vars, "stateBag"),
            state_bag_size: rate(vars, "stateBagSize"),
            timeout_us: vars.value(TIMEOUT).and_then(|v| v.trim().parse().ok()).unwrap_or(TIMEOUT_MS) * 1000,
            blocked,
        }
    }
}

impl Default for Limits {
    fn default() -> Self {
        Self::of(&Convars::default(), Blocked::default())
    }
}
