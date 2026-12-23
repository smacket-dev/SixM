//! A139/P2.6 groundwork: the server status query. A datagram of 8 bytes, `RVQ1` + a u32 nonce, sent to a
//! server's game port (or broadcast on the local network) is answered with `RVI1` + the nonce + a
//! [`ServerInfo`]: what the Launcher 3.0 server list shows (name, description, tags, players / max, uptime,
//! version, lobby type, password, PvP rule, world sync, player names). The same record is what a server will send
//! to the list service in its heartbeat (P2.6).
//!
//! Additive: servers before 0.0.79 drop anything that isn't a game packet (`Socket::recv`), so the query simply
//! goes unanswered; game packets start with `RVV0` and never with these magics.

use crate::codec::{Error, Reader, Result, Writer};

pub const QUERY_MAGIC: [u8; 4] = *b"RVQ1";
pub const INFO_MAGIC: [u8; 4] = *b"RVI1";
pub const MAX_SERVER_NAME: usize = 48;
pub const MAX_DESCRIPTION: usize = 200;
pub const MAX_TAGS: usize = 5;
pub const MAX_TAG: usize = 20;
/// Player names listed in an answer (the count is always exact).
pub const MAX_LISTED: usize = 32;
/// SixM v0.4: server info convars (`sets`) in an answer: how many, the longest value and all of them together, in
/// bytes. One that doesn't fit is left out, never cut.
pub const MAX_VARS: usize = 24;
pub const MAX_VAR_VALUE: usize = 128;
pub const MAX_VARS_BYTES: usize = 512;
/// The convars never take an answer past this, so it stays one unfragmented datagram.
const MAX_ANSWER: usize = 1200;

/// How a server can be found (P2.5).
pub mod lobby {
    /// Not listed; joined by address or code on the host's own network or a VPN it shares.
    pub const LOCAL: u8 = 0;
    /// Not listed; joined by code only.
    pub const PRIVATE: u8 = 1;
    /// Listed on the server list (through the relay).
    pub const PUBLIC: u8 = 2;
    pub fn name(l: u8) -> &'static str {
        match l {
            PRIVATE => "Private",
            PUBLIC => "Public",
            _ => "Local / VPN",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ServerInfo {
    pub name: String,
    pub description: String,
    pub tags: Vec<String>,
    pub players: u8,
    pub max_players: u8,
    pub uptime_s: u32,
    pub version: [u16; 3],
    pub lobby: u8,
    pub password: bool,
    /// The PvP rule: 0 off, 1 opt-in, 2 on, 3 teams (as `pvp_flags::rule`).
    pub pvp: u8,
    /// Ambient world sync (traffic and people) on.
    pub ambient: bool,
    pub player_names: Vec<String>,
    /// SixM v0.4: what the operator set with `sets`, by name. Last in the answer: launchers before it skip it, and an
    /// answer without it reads as none.
    pub vars: Vec<(String, String)>,
}

/// SixM v0.4: whether one server info convar is small enough for the status answer.
pub fn var_fits(name: &str, value: &str) -> bool {
    !name.is_empty() && name.len() <= crate::convar::MAX_CONVAR_NAME && value.len() <= MAX_VAR_VALUE
}

/// The query datagram.
pub fn query(nonce: u32) -> [u8; 8] {
    let mut q = [0u8; 8];
    q[..4].copy_from_slice(&QUERY_MAGIC);
    q[4..].copy_from_slice(&nonce.to_le_bytes());
    q
}

/// The nonce of a query datagram, if `buf` is one.
pub fn parse_query(buf: &[u8]) -> Option<u32> {
    (buf.len() == 8 && buf[..4] == QUERY_MAGIC).then(|| u32::from_le_bytes([buf[4], buf[5], buf[6], buf[7]]))
}

/// Cuts `s` to at most `max` characters (not bytes), without control characters.
pub fn clean(s: &str, max: usize) -> String {
    s.chars().filter(|c| !c.is_control()).take(max).collect::<String>().trim().to_string()
}

impl ServerInfo {
    /// The answer datagram for a query with `nonce`.
    pub fn answer(&self, nonce: u32) -> Vec<u8> {
        let mut w = Writer::default();
        for b in INFO_MAGIC {
            w.u8(b);
        }
        w.u32(nonce);
        w.str(&clean(&self.name, MAX_SERVER_NAME), MAX_SERVER_NAME * 4);
        w.str(&clean(&self.description, MAX_DESCRIPTION), MAX_DESCRIPTION * 4);
        let tags: Vec<String> = self.tags.iter().map(|t| clean(t, MAX_TAG)).filter(|t| !t.is_empty()).take(MAX_TAGS).collect();
        w.u8(tags.len() as u8);
        for t in &tags {
            w.str(t, MAX_TAG * 4);
        }
        w.u8(self.players);
        w.u8(self.max_players);
        w.u32(self.uptime_s);
        for v in self.version {
            w.u16(v);
        }
        w.u8(self.lobby);
        w.u8(self.password as u8);
        w.u8(self.pvp);
        w.u8(self.ambient as u8);
        let names: Vec<&String> = self.player_names.iter().take(MAX_LISTED).collect();
        w.u8(names.len() as u8);
        for n in names {
            w.str(n, crate::MAX_NAME);
        }
        let mut left = MAX_VARS_BYTES.min(MAX_ANSWER.saturating_sub(w.buf.len() + 1));
        let mut vars: Vec<&(String, String)> = Vec::new();
        for v in self.vars.iter().filter(|(n, v)| var_fits(n, v)) {
            let size = 2 + v.0.len() + v.1.len();
            if vars.len() < MAX_VARS && size <= left {
                left -= size;
                vars.push(v);
            }
        }
        w.u8(vars.len() as u8);
        for (n, v) in vars {
            w.str(n, crate::convar::MAX_CONVAR_NAME);
            w.str(v, MAX_VAR_VALUE);
        }
        w.buf
    }

    /// Reads an answer: (nonce, info). `None` if `buf` isn't one.
    pub fn parse(buf: &[u8]) -> Option<(u32, ServerInfo)> {
        if buf.len() < 8 || buf[..4] != INFO_MAGIC {
            return None;
        }
        let mut r = Reader::new(&buf[4..]);
        let read = |r: &mut Reader| -> Result<(u32, ServerInfo)> {
            let nonce = r.u32()?;
            let name = r.str(MAX_SERVER_NAME * 4)?;
            let description = r.str(MAX_DESCRIPTION * 4)?;
            let n = r.u8()? as usize;
            if n > MAX_TAGS {
                return Err(Error::BadValue("tags"));
            }
            let mut tags = Vec::with_capacity(n);
            for _ in 0..n {
                tags.push(r.str(MAX_TAG * 4)?);
            }
            let (players, max_players, uptime_s) = (r.u8()?, r.u8()?, r.u32()?);
            let version = [r.u16()?, r.u16()?, r.u16()?];
            let (lobby, password, pvp, ambient) = (r.u8()?, r.u8()? != 0, r.u8()?, r.u8()? != 0);
            let n = r.u8()? as usize;
            let mut player_names = Vec::with_capacity(n.min(MAX_LISTED));
            for _ in 0..n.min(MAX_LISTED) {
                player_names.push(r.str(crate::MAX_NAME)?);
            }
            let mut vars = Vec::new();
            if r.remaining() > 0 {
                let n = r.u8()? as usize;
                if n > MAX_VARS {
                    return Err(Error::BadValue("server info convars"));
                }
                for _ in 0..n {
                    let (name, value) = (r.str(crate::convar::MAX_CONVAR_NAME)?, r.str(MAX_VAR_VALUE)?);
                    if !crate::convar::valid_convar_name(&name) || value.chars().any(char::is_control) {
                        return Err(Error::BadValue("server info convar"));
                    }
                    vars.push((name, value));
                }
            }
            Ok((nonce, ServerInfo { name, description, tags, players, max_players, uptime_s, version, lobby, password, pvp, ambient, player_names, vars }))
        };
        read(&mut r).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_and_answer_round_trip() {
        assert_eq!(parse_query(&query(77)), Some(77));
        assert_eq!(parse_query(b"RVV0abcd"), None);
        let info = ServerInfo {
            name: "Vice City nights".into(),
            description: "Free roam, PvP on, be nice".into(),
            tags: vec!["freeroam".into(), "pvp".into()],
            players: 3,
            max_players: 16,
            uptime_s: 3600,
            version: [0, 0, 79],
            lobby: lobby::LOCAL,
            password: true,
            pvp: 2,
            ambient: true,
            player_names: vec!["choccy".into(), "snot".into(), "inky".into()],
            vars: vec![("sv_projectName".into(), "Drift night".into()), ("empty".into(), String::new())],
        };
        let bytes = info.answer(9);
        assert_eq!(ServerInfo::parse(&bytes), Some((9, info)));
        assert_eq!(ServerInfo::parse(&query(1)), None);
    }

    #[test]
    fn server_info_convars_are_optional_and_bounded() {
        let mut info = ServerInfo { name: "Vice".into(), ..Default::default() };
        let mut bytes = info.answer(1);
        assert_eq!(bytes.pop(), Some(0), "the list comes last");
        assert_eq!(ServerInfo::parse(&bytes), Some((1, info.clone())), "an older server's answer has no list");

        info.vars = vec![("long".into(), "x".repeat(MAX_VAR_VALUE + 1)), ("fits".into(), "x".repeat(MAX_VAR_VALUE))];
        assert_eq!(ServerInfo::parse(&info.answer(1)).unwrap().1.vars, [("fits".to_string(), "x".repeat(MAX_VAR_VALUE))]);
        info.vars = (0..40).map(|i| (format!("v{i}"), "1".into())).collect();
        assert_eq!(ServerInfo::parse(&info.answer(1)).unwrap().1.vars.len(), MAX_VARS);
        info.vars = (0..40).map(|i| (format!("v{i}"), "x".repeat(100))).collect();
        assert_eq!(ServerInfo::parse(&info.answer(1)).unwrap().1.vars.len(), MAX_VARS_BYTES / 104);
        // A server with much else to say leaves them out rather than grow the answer.
        info.description = "d".repeat(MAX_DESCRIPTION);
        info.player_names = vec!["n".repeat(crate::MAX_NAME); MAX_LISTED];
        let bytes = info.answer(1);
        assert!(bytes.len() <= MAX_ANSWER, "{}", bytes.len());
        assert!(ServerInfo::parse(&bytes).unwrap().1.vars.len() < MAX_VARS_BYTES / 104);

        let bad = ServerInfo { vars: vec![("a b".into(), "1".into())], ..Default::default() };
        assert_eq!(ServerInfo::parse(&bad.answer(1)), None);
    }

    #[test]
    fn long_fields_are_cut_not_refused() {
        let info = ServerInfo { name: "x".repeat(100), tags: (0..9).map(|i| format!("tag{i}-{}", "y".repeat(30))).collect(), ..Default::default() };
        let (_, back) = ServerInfo::parse(&info.answer(1)).unwrap();
        assert_eq!(back.name.chars().count(), MAX_SERVER_NAME);
        assert_eq!(back.tags.len(), MAX_TAGS);
        assert!(back.tags.iter().all(|t| t.chars().count() <= MAX_TAG));
    }
}
