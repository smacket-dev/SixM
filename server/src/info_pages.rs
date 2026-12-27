//! SixM: what `/info.json`, `/players.json` and `/dynamic.json` say (docs/sixm/server-info.md), in the shape tools and
//! server lists know from FiveM. `crates/sixm-assets` serves them on the game's port number over TCP.
//!
//! They are for anyone who asks, so they hold only what is public already: what the server list shows, the names of
//! running resources and players (unless `discovery_player_names` is off or players have fixed routing buckets), and the
//! convars set with `sets`. Never an address, an identifier or another convar.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use sixm_assets::pages::{Content, Paranoia, PATHS};
use sixm_lua::LuaRuntime;

use crate::console::Console;
use crate::health::json_str;
use crate::limiters;
use crate::Server;

/// The bodies are written this often.
pub const EVERY_US: u64 = 1_000_000;

fn list(items: impl Iterator<Item = String>) -> String {
    format!("[{}]", items.collect::<Vec<_>>().join(","))
}

/// What the asset server's pages say and allow now.
pub fn content(server: &mut Server, console: &Console<LuaRuntime>, now_us: u64) -> Content {
    let number = |name| console.convars.value(name).and_then(|v| v.trim().parse().ok());
    Content {
        bodies: server.config().info_pages.then(|| bodies(server, console, now_us)),
        rates: PATHS.map(|path| {
            let r = limiters::rate(&console.convars, &format!("http_{}", path.trim_start_matches('/').trim_end_matches(".json")));
            sixm_assets::pages::Rate { rate: r.rate, burst: r.burst }
        }),
        paranoia: Paranoia(number(limiters::PARANOIA).unwrap_or(0)),
    }
}

fn bodies(server: &mut Server, console: &Console<LuaRuntime>, now_us: u64) -> [Arc<str>; 3] {
    let public = server.info(now_us);
    let mut vars: Vec<(&str, &str)> = console.convars.server_info().map(|c| (c.name.as_str(), c.value.as_str())).collect();
    vars.sort_unstable();
    let var = |name: &str| json_str(vars.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map_or("", |(_, v)| v));

    let mut resources: Vec<String> = console.resources.as_ref().map(|m| m.runtime().resources()).unwrap_or_default();
    resources.sort_unstable();
    let info = format!(
        "\"enhancedHostSupport\":true,\"resources\":{},\"server\":{},\"vars\":{{{}}}",
        list(resources.iter().map(|r| json_str(r))),
        json_str(&format!("SixM {}", env!("CARGO_PKG_VERSION"))),
        vars.iter().map(|(k, v)| format!("{}:{}", json_str(k), json_str(v))).collect::<Vec<_>>().join(",")
    );
    // Tools read the rest again only when this number changed.
    let mut h = DefaultHasher::new();
    info.hash(&mut h);
    let version = (h.finish() >> 33) as u32;

    let mut players = server.public_players();
    players.sort_unstable();
    // Tools expect every field. SixM's server measures no ping.
    let players = list(players.into_iter().map(|(id, name)| {
        format!("{{\"endpoint\":\"127.0.0.1\",\"id\":{id},\"identifiers\":[],\"name\":{},\"ping\":0}}", json_str(&name))
    }));
    let dynamic = format!(
        "{{\"clients\":{},\"gametype\":{},\"hostname\":{},\"iv\":\"{version}\",\"mapname\":{},\"sv_maxclients\":\"{}\"}}",
        public.players,
        var("gametype"),
        json_str(&public.name),
        var("mapname"),
        public.max_players
    );
    [format!("{{{info},\"version\":{version}}}").into(), players.into(), dynamic.into()]
}
