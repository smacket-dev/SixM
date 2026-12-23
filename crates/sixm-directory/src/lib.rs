//! SixM v0.3: a small, self-hostable server directory (docs/sixm/directory.md).
//!
//! - **Opt-in.** A server talks to a directory only when its config names one (`directory = "host:port"`) and its
//!   lobby is `public` (listed) or `private` (join code only). `local` servers never contact one.
//! - **Signed.** Every write (heartbeat, withdrawal, invitation, revocation) is signed with the server's own
//!   directory key ([`revived_proto::sign_directory`], the protocol 3 identity crypto). The signature covers the
//!   request path and the exact body, which carries a timestamp; the directory refuses stale, future and replayed
//!   timestamps, so a captured request can't be replayed or turned into another one.
//! - **Expiring.** A listing lives [`DEFAULT_TTL_S`] after its last heartbeat (servers send one every
//!   [`HEARTBEAT_EVERY_S`]); a withdrawal removes it at once.
//! - **Minimal.** A listing publishes the server's name, description, tags, occupancy, limits, version, password
//!   and PvP flags, its address (the address the directory saw the heartbeat come from, never one the server
//!   claims) and its join code. Never player names, identifiers or the server's key.
//! - **Codes.** Each registered server has a stable join code derived from its key ([`server_code`]); a server can
//!   also issue invitations ([`InviteRequest`]): random codes that expire, can be limited to a number of uses and
//!   can be revoked. Every code resolves to the server's current address while it is registered.
//!
//! The API has its own version ([`API_VERSION`]), separate from the game protocol: every body carries `api`, and a
//! directory refuses other versions with a message naming its own.

pub mod client;
pub mod http;
pub mod service;
pub mod store;

use revived_proto::info::{self, ServerInfo};
use serde::{Deserialize, Serialize};

/// The directory API version. Bump it for any change a version-1 client or directory can't read, and keep
/// refusing other versions explicitly.
pub const API_VERSION: u32 = 1;
/// The directory's default TCP port.
pub const DEFAULT_PORT: u16 = 7790;
/// Seconds between a server's heartbeats.
pub const HEARTBEAT_EVERY_S: u64 = 60;
/// Seconds a listing lives after its last heartbeat (three missed heartbeats).
pub const DEFAULT_TTL_S: u64 = 180;
/// How far a request's timestamp may be from the directory's clock.
pub const MAX_SKEW_S: u64 = 300;
/// The shortest gap the directory accepts between two heartbeats of one server.
pub const MIN_HEARTBEAT_GAP_S: u64 = 15;
/// Servers (keys) one address may register: one host can run a few servers, not flood the list.
pub const MAX_KEYS_PER_IP: usize = 4;
/// Servers the directory holds in all.
pub const MAX_SERVERS: usize = 10_000;
/// Invitations one server may have open.
pub const MAX_INVITES_PER_KEY: usize = 50;
/// The longest an invitation can last (7 days).
pub const MAX_INVITE_MINUTES: u32 = 7 * 24 * 60;
/// Code lookups one address may make a minute (found or not), so codes can't be guessed by trying them all.
pub const MAX_RESOLVES_PER_MINUTE: u32 = 30;
/// The largest request body the directory reads.
pub const MAX_BODY: usize = 4096;

/// What a listing says about a server: the public subset of the status answer ([`ServerInfo`]), without player
/// names or uptime.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Info {
    pub name: String,
    pub description: String,
    pub tags: Vec<String>,
    pub players: u8,
    pub max_players: u8,
    pub version: [u16; 3],
    pub password: bool,
    /// The PvP rule: 0 off, 1 opt-in, 2 on, 3 teams.
    pub pvp: u8,
    pub ambient: bool,
}

impl Info {
    /// The listing part of a status answer.
    pub fn from_status(i: &ServerInfo) -> Self {
        Self {
            name: i.name.clone(),
            description: i.description.clone(),
            tags: i.tags.clone(),
            players: i.players,
            max_players: i.max_players,
            version: i.version,
            password: i.password,
            pvp: i.pvp,
            ambient: i.ambient,
        }
    }

    /// As a status answer (for the launcher's list), with the lobby it was found in.
    pub fn to_status(&self, lobby: u8) -> ServerInfo {
        ServerInfo {
            name: self.name.clone(),
            description: self.description.clone(),
            tags: self.tags.clone(),
            players: self.players,
            max_players: self.max_players,
            uptime_s: 0,
            version: self.version,
            lobby,
            password: self.password,
            pvp: self.pvp,
            ambient: self.ambient,
            player_names: Vec::new(),
            vars: Vec::new(),
        }
    }

    /// The same limits as the status answer: no control characters, names and tags cut to length.
    pub fn cleaned(&self) -> Self {
        let name = info::clean(&self.name, info::MAX_SERVER_NAME);
        Self {
            name: if name.is_empty() { "SixM server".into() } else { name },
            description: info::clean(&self.description, info::MAX_DESCRIPTION),
            tags: self.tags.iter().map(|t| info::clean(t, info::MAX_TAG)).filter(|t| !t.is_empty()).take(info::MAX_TAGS).collect(),
            players: self.players,
            max_players: self.max_players,
            version: self.version,
            password: self.password,
            pvp: self.pvp.min(3),
            ambient: self.ambient,
        }
    }
}

/// `POST /v1/heartbeat`: register or refresh. `listed: false` keeps the server off the list (join code only).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Heartbeat {
    pub api: u32,
    /// Unix seconds; must be newer than this key's last request.
    pub time: u64,
    /// The server's UDP game port.
    pub port: u16,
    pub listed: bool,
    pub info: Info,
    /// SixM: a relay players can join through when a direct path fails (`host:port` of the server's public port on
    /// the relay, docs/sixm/hosting.md). Empty: none. Claimed by the server, so clients only try it after the
    /// direct address.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub relay: String,
    /// SixM (protocol 27): the key the server proves on join (64 hex digits, docs/sixm/server-identity.md), so a player's
    /// first join is checked too. Empty: not said.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub server_key: String,
}

/// `POST /v1/withdraw`: leave the directory now (the listing and its invitations go).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Withdraw {
    pub api: u32,
    pub time: u64,
}

/// `POST /v1/invite`: a new invitation code for this server.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct InviteRequest {
    pub api: u32,
    pub time: u64,
    /// Minutes until it expires: 1 to [`MAX_INVITE_MINUTES`].
    pub minutes: u32,
    /// How many joins it allows; 0 = any number until it expires.
    #[serde(default)]
    pub uses: u32,
}

/// `POST /v1/revoke`: end one of this server's invitations now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RevokeRequest {
    pub api: u32,
    pub time: u64,
    pub code: String,
}

/// The answer to a heartbeat.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Registered {
    pub api: u32,
    /// The server's join code (`ABCD-EFGH`).
    pub code: String,
    pub listed: bool,
    /// Seconds until the listing expires without another heartbeat.
    pub expires_in: u64,
}

/// The answer to an invitation request.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Invite {
    pub api: u32,
    pub code: String,
    /// Unix seconds.
    pub expires_at: u64,
    /// 0 = any number.
    pub uses: u32,
}

/// One server on the list (`GET /v1/servers`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Listing {
    /// `ip:port` as the directory saw the server.
    pub address: String,
    pub code: String,
    pub info: Info,
    /// SixM: a relay players can join through when a direct path fails (`host:port` of the server's public port on
    /// the relay, docs/sixm/hosting.md). Empty: none. Claimed by the server, so clients only try it after the
    /// direct address.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub relay: String,
    /// SixM (protocol 27): the key the server proves on join (64 hex digits, docs/sixm/server-identity.md), so a player's
    /// first join is checked too. Empty: not said.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub server_key: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct List {
    pub api: u32,
    pub servers: Vec<Listing>,
}

/// `GET /v1/resolve/<code>`: where a join code or an invitation leads.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Resolved {
    pub api: u32,
    pub address: String,
    /// The server's own join code (the same as the one asked for, unless that was an invitation).
    pub code: String,
    /// "server" (a server's join code) or "invite".
    pub kind: String,
    pub name: String,
    pub password: bool,
    /// SixM: a relay players can join through when a direct path fails (`host:port` of the server's public port on
    /// the relay, docs/sixm/hosting.md). Empty: none. Claimed by the server, so clients only try it after the
    /// direct address.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub relay: String,
    /// SixM (protocol 27): the key the server proves on join (64 hex digits, docs/sixm/server-identity.md), so a player's
    /// first join is checked too. Empty: not said.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub server_key: String,
}

/// Any refusal: the HTTP status says which kind, `error` says why in words a player can read.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ApiError {
    pub api: u32,
    pub error: String,
}

// Join codes: 8 symbols of Crockford's base 32 (no I, L, O or U), shown as `ABCD-EFGH`. 40 bits: a server's code
// is the first 40 bits of a hash of its key; an invitation's is random.

const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
/// Symbols in a code (without the dash).
pub const CODE_LEN: usize = 8;

fn encode40(b: &[u8; 5]) -> String {
    let mut v: u64 = 0;
    for x in b {
        v = v << 8 | u64::from(*x);
    }
    (0..CODE_LEN).rev().map(|i| ALPHABET[(v >> (i * 5) & 31) as usize] as char).collect()
}

/// The stable join code of the server whose directory key is `key`.
pub fn server_code(key: &[u8; 32]) -> String {
    let mut b = b"SixM server code v1\0".to_vec();
    b.extend_from_slice(key);
    let h = revived_proto::sha256(&b);
    encode40(&[h[0], h[1], h[2], h[3], h[4]])
}

/// A new random code (invitations).
pub fn random_code() -> std::io::Result<String> {
    let mut b = [0u8; 5];
    getrandom::getrandom(&mut b).map_err(|e| std::io::Error::other(format!("no OS randomness: {e}")))?;
    Ok(encode40(&b))
}

/// A code as typed (any case, with or without the dash or spaces, O for 0, I or L for 1) in its stored form, or
/// `None` if it isn't one.
pub fn normalize_code(s: &str) -> Option<String> {
    let mut out = String::with_capacity(CODE_LEN);
    for c in s.trim().chars() {
        let c = match c.to_ascii_uppercase() {
            '-' | ' ' => continue,
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        };
        if !c.is_ascii() || !ALPHABET.contains(&(c as u8)) {
            return None;
        }
        out.push(c);
    }
    (out.len() == CODE_LEN).then_some(out)
}

/// A stored code as shown: `ABCD-EFGH`.
pub fn display_code(code: &str) -> String {
    if code.len() == CODE_LEN && code.is_ascii() {
        format!("{}-{}", &code[..4], &code[4..])
    } else {
        code.to_string()
    }
}

/// The longest relay address a heartbeat may name.
pub const MAX_RELAY: usize = 255;

/// True if `s` is a relay address a heartbeat may name: `host:port` with a port, no spaces or slashes.
pub fn valid_relay(s: &str) -> bool {
    s.len() <= MAX_RELAY
        && !s.chars().any(|c| c.is_whitespace() || c.is_control() || c == '/' || c == '\\' || c == '@')
        && s.rsplit_once(':').is_some_and(|(h, p)| !h.is_empty() && p.parse::<u16>().is_ok_and(|p| p != 0))
}

/// Unix seconds now.
pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_stable_short_and_forgiving() {
        let a = server_code(&[1; 32]);
        assert_eq!(a.len(), CODE_LEN);
        assert_eq!(a, server_code(&[1; 32]));
        assert_ne!(a, server_code(&[2; 32]));
        let shown = display_code(&a);
        assert_eq!(shown.len(), CODE_LEN + 1);
        assert_eq!(normalize_code(&shown), Some(a.clone()));
        assert_eq!(normalize_code(&shown.to_lowercase()), Some(a.clone()));
        assert_eq!(normalize_code(" o1lI-2345 "), Some("01112345".into()));
        for bad in ["", "ABC", "ABCD-EFGHJ", "ABCD-EFGU", "ABCD:EFGH", "1.2.3.4", "ÀBCD-EFGH"] {
            assert_eq!(normalize_code(bad), None, "{bad:?}");
        }
        let r = random_code().unwrap();
        assert_eq!(normalize_code(&r), Some(r.clone()));
    }

    #[test]
    fn info_is_cleaned_like_the_status_answer() {
        let i = Info {
            name: format!("{}\u{7}", "x".repeat(80)),
            tags: (0..9).map(|n| format!("t{n}")).chain(["".into()]).collect(),
            pvp: 9,
            ..Default::default()
        }
        .cleaned();
        assert_eq!(i.name.chars().count(), info::MAX_SERVER_NAME);
        assert_eq!(i.tags.len(), info::MAX_TAGS);
        assert_eq!(i.pvp, 3);
        assert_eq!(Info::default().cleaned().name, "SixM server");
    }
}
