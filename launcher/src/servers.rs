//! A139 (Launcher 3.0, Servers): the server list. Servers come from the player's favourites and recent servers,
//! every server that answers on the local network (a broadcast of the status query on the game port) and, when the
//! player set one, a SixM server directory (SixM v0.3, docs/sixm/directory.md). Each is asked for its status
//! ([`revived_proto::info`]) and timed, in a background thread; the window reads the results. Quick Join picks the
//! best match. Without the directory (none set, or offline) everything else works as before: directory servers
//! seen earlier are still asked directly and stay while they answer.

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, ToSocketAddrs, UdpSocket};
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub use revived_proto::info::{lobby, ServerInfo};

/// Where a listed server came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Source {
    Favourite,
    Recent,
    /// SixM v0.3: listed by the server directory.
    Directory,
    Network,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Listed {
    pub addr: SocketAddr,
    /// What the player typed (a name or an address), for joining and favourites.
    pub host: String,
    pub port: u16,
    pub source: Source,
    /// The server's answer, `None` until it answers (or if it never does: offline or older than 0.0.79).
    pub info: Option<ServerInfo>,
    pub ping_ms: Option<u32>,
    pub ping_low: Option<u32>,
    pub ping_high: Option<u32>,
    /// SixM v0.3: the server's join code, when the directory lists it.
    pub code: Option<String>,
    /// SixM: a relay the directory says this server is reachable through (`host:port`), when it names one.
    pub relay: Option<String>,
    /// SixM (protocol 27): the key the directory lists for this server.
    pub key: Option<[u8; 32]>,
}

/// One round of queries: every target once, plus a broadcast on `port` to each local network, answers collected
/// for `wait`. Runs on the caller's thread (the GUI runs it in a background thread).
pub fn query_round(targets: &[(String, u16, Source)], broadcast_port: Option<u16>, wait: Duration) -> Vec<Listed> {
    let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else {
        return Vec::new();
    };
    let _ = sock.set_broadcast(true);
    let _ = sock.set_read_timeout(Some(Duration::from_millis(50)));
    let mut sent: BTreeMap<u32, (SocketAddr, Instant)> = BTreeMap::new();
    let mut out: Vec<Listed> = Vec::new();
    let mut nonce = (std::process::id() << 16) ^ (Instant::now().elapsed().subsec_nanos() & 0xffff);
    for (host, port, source) in targets {
        let Some(addr) = (host.as_str(), *port).to_socket_addrs().ok().and_then(|mut a| a.find(|a| a.is_ipv4())) else {
            continue;
        };
        if out.iter().any(|l| l.addr == addr) {
            continue;
        }
        nonce = nonce.wrapping_add(1);
        let _ = sock.send_to(&revived_proto::info::query(nonce), addr);
        sent.insert(nonce, (addr, Instant::now()));
        out.push(Listed { addr, host: host.clone(), port: *port, source: *source, info: None, ping_ms: None, ping_low: None, ping_high: None, code: None, relay: None, key: None });
    }
    let mut broadcast_nonces: BTreeMap<u32, Instant> = BTreeMap::new();
    if let Some(port) = broadcast_port {
        for b in broadcast_addresses() {
            nonce = nonce.wrapping_add(1);
            let _ = sock.send_to(&revived_proto::info::query(nonce), SocketAddrV4::new(b, port));
            broadcast_nonces.insert(nonce, Instant::now());
        }
    }
    let end = Instant::now() + wait;
    let mut buf = [0u8; 2048];
    while Instant::now() < end {
        let Ok((n, from)) = sock.recv_from(&mut buf) else {
            continue;
        };
        let Some((got, info)) = ServerInfo::parse(&buf[..n]) else {
            continue;
        };
        let ms = |t: Instant| t.elapsed().as_millis().min(9999) as u32;
        if let Some((addr, t)) = sent.get(&got).copied() {
            if let Some(l) = out.iter_mut().find(|l| l.addr == addr) {
                l.ping_ms = Some(ms(t));
                l.info = Some(info);
            }
        } else if let Some(t) = broadcast_nonces.get(&got).copied() {
            match out.iter_mut().find(|l| l.addr == from) {
                Some(l) if l.info.is_none() => {
                    l.ping_ms = Some(ms(t));
                    l.info = Some(info);
                }
                Some(_) => {}
                None => out.push(Listed {
                    addr: from,
                    host: from.ip().to_string(),
                    port: from.port(),
                    source: Source::Network,
                    info: Some(info),
                    ping_ms: Some(ms(t)),
                    ping_low: None,
                    ping_high: None,
                    code: None,
                    relay: None,
                    key: None,
                }),
            }
        }
    }
    out
}

/// The broadcast address of each IPv4 network this PC is on (VPN adapters included), and 255.255.255.255.
pub fn broadcast_addresses() -> Vec<Ipv4Addr> {
    let mut v = vec![Ipv4Addr::BROADCAST];
    if let Ok(ifs) = if_addrs::get_if_addrs() {
        for i in ifs {
            if let if_addrs::IfAddr::V4(a) = i.addr {
                if a.ip.is_loopback() {
                    continue;
                }
                let b = a.broadcast.unwrap_or_else(|| Ipv4Addr::from(u32::from(a.ip) | !u32::from(a.netmask)));
                if !v.contains(&b) {
                    v.push(b);
                }
            }
        }
    }
    v
}

/// The list the window shows, kept across rounds: lowest and highest ping seen, servers that stopped answering
/// kept (greyed) while they are favourites or recent.
#[derive(Default)]
pub struct ServerList {
    pub entries: Vec<Listed>,
    pub updated: Option<Instant>,
    /// SixM v0.3: how the last round went with the directory.
    pub directory: DirectoryState,
    /// Directory servers from the last time it answered, asked directly while it is offline.
    cache: Vec<DirEntry>,
    rx: Option<mpsc::Receiver<Round>>,
}

/// SixM v0.3: the directory in the last round.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum DirectoryState {
    /// None set.
    #[default]
    Off,
    /// It answered with this many servers.
    Listed(usize),
    /// It didn't answer (or refused): the list is favourites, recent, the local network and cached entries.
    Offline(String),
}

/// A server the directory listed: where, its code, what the directory said.
#[derive(Clone, Debug, PartialEq)]
pub struct DirEntry {
    pub addr: SocketAddr,
    pub code: String,
    pub info: sixm_directory::Info,
    /// SixM: the relay the listing names (empty: none).
    pub relay: String,
    /// The key it lists (empty: none).
    pub server_key: String,
}

/// SixM: what a directory says about joining a server besides its address.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Via {
    /// `host:port` (empty: none), tried by the game only when the direct address stays silent (docs/sixm/hosting.md).
    pub relay: String,
    /// The key the server must prove (docs/sixm/server-identity.md).
    pub key: Option<[u8; 32]>,
}

struct Round {
    listed: Vec<Listed>,
    directory: DirectoryState,
    cache: Vec<DirEntry>,
}

/// The directory's answer as entries and a state. Offline: the cache, so known servers are still asked directly.
pub fn directory_entries(answer: Option<Result<Vec<sixm_directory::Listing>, sixm_directory::client::Error>>, cache: &[DirEntry]) -> (Vec<DirEntry>, DirectoryState) {
    match answer {
        None => (Vec::new(), DirectoryState::Off),
        Some(Ok(ls)) => {
            let e: Vec<DirEntry> =
                ls.into_iter().filter_map(|l| Some(DirEntry { addr: l.address.parse().ok()?, code: l.code, info: l.info, relay: l.relay, server_key: l.server_key })).collect();
            let n = e.len();
            (e, DirectoryState::Listed(n))
        }
        Some(Err(e)) => (cache.to_vec(), DirectoryState::Offline(e.to_string())),
    }
}

/// Adds directory facts to a round: each entry's join code and, while the directory is online, its listing for a
/// server that didn't answer the status query (shown without a ping).
pub fn fill_from_directory(round: &mut [Listed], entries: &[DirEntry], online: bool) {
    for l in round.iter_mut() {
        if let Some(e) = entries.iter().find(|e| e.addr == l.addr) {
            l.code = Some(e.code.clone());
            l.relay = (!e.relay.is_empty()).then(|| e.relay.clone());
            // Servers can share a public address, and any of them can claim any port of it. If they differ, none counts.
            l.key = revived_proto::parse_hex32(&e.server_key).filter(|_| entries.iter().all(|o| o.addr != e.addr || o.server_key.is_empty() || o.server_key == e.server_key));
            if l.info.is_none() && online && l.source == Source::Directory {
                l.info = Some(e.info.to_status(lobby::PUBLIC));
            }
        }
    }
}

/// SixM v0.3: where a join code leads, as (host, port, server name, how to join it), or a message for the player.
pub fn resolve_code(directory: &str, code: &str) -> Result<(String, u16, String, Via), String> {
    use sixm_directory::client::{resolve, Error};
    match resolve(directory, code) {
        Ok(r) => match r.address.parse::<SocketAddr>() {
            Ok(a) => {
                let key = revived_proto::parse_hex32(&r.server_key);
                Ok((a.ip().to_string(), a.port(), r.name, Via { relay: if sixm_directory::valid_relay(&r.relay) { r.relay } else { String::new() }, key }))
            }
            Err(_) => Err("The directory gave an address this launcher can't read.".into()),
        },
        Err(Error::Offline(_)) => Err(format!("The server directory ({directory}) isn't answering. Ask your friend for their address instead.")),
        Err(Error::Refused(_, why)) => Err(format!("Code {}: {why}.", sixm_directory::display_code(&sixm_directory::normalize_code(code).unwrap_or_else(|| code.into())))),
    }
}

impl ServerList {
    pub fn busy(&self) -> bool {
        self.rx.is_some()
    }

    /// Starts a round in the background (no-op while one runs). `directory`: the directory to ask first, if any.
    pub fn refresh(&mut self, mut targets: Vec<(String, u16, Source)>, broadcast_port: Option<u16>, directory: Option<String>) {
        if self.rx.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        let cache = self.cache.clone();
        std::thread::spawn(move || {
            let answer = directory.as_deref().map(sixm_directory::client::list);
            let (entries, state) = directory_entries(answer, &cache);
            for e in &entries {
                targets.push((e.addr.ip().to_string(), e.addr.port(), Source::Directory));
            }
            let mut listed = query_round(&targets, broadcast_port, Duration::from_millis(900));
            fill_from_directory(&mut listed, &entries, matches!(state, DirectoryState::Listed(_)));
            let _ = tx.send(Round { listed, directory: state, cache: entries });
        });
    }

    /// Takes a finished round in. True if the list changed.
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.rx else { return false };
        match rx.try_recv() {
            Ok(round) => {
                self.rx = None;
                self.directory = round.directory;
                self.cache = round.cache;
                self.merge(round.listed);
                self.updated = Some(Instant::now());
                true
            }
            Err(mpsc::TryRecvError::Empty) => false,
            Err(mpsc::TryRecvError::Disconnected) => {
                self.rx = None;
                false
            }
        }
    }

    pub fn merge(&mut self, round: Vec<Listed>) {
        let old = std::mem::take(&mut self.entries);
        for mut l in round {
            if l.info.is_none() && matches!(l.source, Source::Network | Source::Directory) {
                continue; // a network or directory server that isn't answering (only favourites and recent stay greyed)
            }
            if let Some(o) = old.iter().find(|o| o.addr == l.addr) {
                l.ping_low = min_opt(o.ping_low, l.ping_ms).or(o.ping_low);
                l.ping_high = max_opt(o.ping_high, l.ping_ms).or(o.ping_high);
            } else {
                l.ping_low = l.ping_ms;
                l.ping_high = l.ping_ms;
            }
            self.entries.push(l);
        }
        self.entries
            .sort_by(|a, b| (a.info.is_none(), a.source, a.ping_ms.unwrap_or(u32::MAX)).cmp(&(b.info.is_none(), b.source, b.ping_ms.unwrap_or(u32::MAX))));
    }

    /// Servers answering, and players on them.
    pub fn totals(&self) -> (usize, usize) {
        let up: Vec<&ServerInfo> = self.entries.iter().filter_map(|l| l.info.as_ref()).collect();
        (up.len(), up.iter().map(|i| i.players as usize).sum())
    }
}

fn min_opt(a: Option<u32>, b: Option<u32>) -> Option<u32> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}
fn max_opt(a: Option<u32>, b: Option<u32>) -> Option<u32> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    }
}

/// Quick Join's filters.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct QuickFilter {
    pub max_ping_ms: u32,
    /// At least this many players already in (0 = empty servers are fine).
    pub min_players: u8,
    pub same_version_only: bool,
    pub no_password: bool,
}

impl Default for QuickFilter {
    fn default() -> Self {
        Self { max_ping_ms: 150, min_players: 0, same_version_only: true, no_password: true }
    }
}

/// The servers Quick Join would pick, best first, each with why it fits.
pub fn quick_join<'a>(list: &'a [Listed], f: &QuickFilter, our_version: [u16; 3]) -> Vec<(&'a Listed, String)> {
    let mut fit: Vec<(&Listed, String, (u32, i32))> = list
        .iter()
        .filter_map(|l| {
            let i = l.info.as_ref()?;
            let ping = l.ping_ms?;
            if ping > f.max_ping_ms || i.players < f.min_players || i.players >= i.max_players {
                return None;
            }
            if f.same_version_only && (i.version[0], i.version[1]) != (our_version[0], our_version[1]) {
                return None;
            }
            if f.no_password && i.password {
                return None;
            }
            let why = format!("{ping} ms, {} of {} players{}", i.players, i.max_players, if i.version == our_version { ", same version" } else { "" });
            // Lower ping first, then fuller (people to play with), as a score.
            Some((l, why, (ping / 25, -(i.players as i32))))
        })
        .collect();
    fit.sort_by_key(|x| x.2);
    fit.into_iter().map(|(l, why, _)| (l, why)).collect()
}

/// "1 h 05 min" for an uptime in seconds.
pub fn uptime(secs: u32) -> String {
    let (h, m) = (secs / 3600, secs / 60 % 60);
    if h > 0 {
        format!("{h} h {m:02} min")
    } else {
        format!("{m} min")
    }
}

/// What a server says about itself with `sets` (its server info convars), as (label, value) for its details: without empty
/// values and FiveM's colour codes (`^1`), and with the convars FiveM's servers use under a plain name.
pub fn details(info: &ServerInfo) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (name, value) in &info.vars {
        let mut shown = String::new();
        let mut chars = value.chars().filter(|c| !c.is_control()).peekable();
        while let Some(c) = chars.next() {
            if c == '^' && chars.next_if(char::is_ascii_digit).is_some() {
                continue;
            }
            shown.push(c);
        }
        let shown = shown.trim();
        if shown.is_empty() {
            continue;
        }
        let label = match name.to_ascii_lowercase().as_str() {
            "sv_projectname" => "Project",
            "sv_projectdesc" => "About",
            "tags" => "Tags",
            "locale" => "Language",
            "gametype" => "Game type",
            "mapname" => "Map",
            _ => name,
        };
        out.push((label.to_string(), shown.to_string()));
    }
    // What the server is comes before the rest, which keeps the server's order.
    out.sort_by_key(|(label, _)| ["Project", "About"].iter().position(|l| l == label).unwrap_or(2));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn details_are_what_the_server_set_in_plain_words() {
        let var = |n: &str, v: &str| (n.to_string(), v.to_string());
        let sent = ServerInfo {
            name: "Drift".into(),
            vars: vec![var("sv_projectName", "^1Drift ^7night"), var("discord", "example.org/drift"), var("empty", " ^3 "), var("math", "2^x"), var("Locale", "en-GB")],
            ..Default::default()
        };
        // Through the answer a server really sends.
        let got = ServerInfo::parse(&sent.answer(7)).unwrap().1;
        assert_eq!(details(&got), [var("Project", "Drift night"), var("discord", "example.org/drift"), var("math", "2^x"), var("Language", "en-GB")]);
        assert!(details(&ServerInfo::default()).is_empty());
    }

    fn listed(port: u16, players: u8, ping: u32, password: bool, version: [u16; 3]) -> Listed {
        Listed {
            addr: SocketAddr::from(([127, 0, 0, 1], port)),
            host: "127.0.0.1".into(),
            port,
            source: Source::Recent,
            info: Some(ServerInfo { players, max_players: 16, password, version, ..Default::default() }),
            ping_ms: Some(ping),
            ping_low: None,
            ping_high: None,
            code: None,
            relay: None,
            key: None,
        }
    }

    #[test]
    fn quick_join_prefers_low_ping_then_fuller() {
        let list = vec![
            listed(1, 2, 40, false, [0, 0, 79]),
            listed(2, 6, 45, false, [0, 0, 79]),
            listed(3, 9, 300, false, [0, 0, 79]),
            listed(4, 3, 20, true, [0, 0, 79]),
            listed(5, 3, 20, false, [0, 1, 2]),
        ];
        let picks = quick_join(&list, &QuickFilter::default(), [0, 0, 79]);
        let ports: Vec<u16> = picks.iter().map(|(l, _)| l.port).collect();
        assert_eq!(ports, vec![2, 1], "same 25 ms band: the fuller first; too far, passworded, other version out");
        assert!(picks[0].1.contains("45 ms"));
    }

    #[test]
    fn a_real_server_answers_on_loopback() {
        // A stand-in server: answers one query like revived-server does.
        let srv = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = srv.local_addr().unwrap().port();
        let t = std::thread::spawn(move || {
            let mut buf = [0u8; 64];
            let (n, from) = srv.recv_from(&mut buf).unwrap();
            let nonce = revived_proto::info::parse_query(&buf[..n]).unwrap();
            let info = ServerInfo { name: "Loop".into(), players: 1, max_players: 8, ..Default::default() };
            srv.send_to(&info.answer(nonce), from).unwrap();
        });
        let got = query_round(&[("127.0.0.1".into(), port, Source::Favourite)], None, Duration::from_millis(500));
        t.join().unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].info.as_ref().map(|i| i.name.as_str()), Some("Loop"));
        assert!(got[0].ping_ms.is_some());
        let mut list = ServerList::default();
        list.merge(got);
        assert_eq!(list.totals(), (1, 1));
    }

    fn dir_entry(port: u16, name: &str) -> DirEntry {
        DirEntry {
            addr: SocketAddr::from(([127, 0, 0, 1], port)),
            code: "ABCD-EFGH".into(),
            info: sixm_directory::Info { name: name.into(), max_players: 16, ..Default::default() },
            relay: String::new(),
            server_key: String::new(),
        }
    }

    #[test]
    fn directory_servers_join_the_list_and_survive_it_going_offline() {
        use sixm_directory::client::Error;
        let listing = sixm_directory::Listing { address: "127.0.0.1:9".into(), code: "ABCD-EFGH".into(), info: dir_entry(9, "Dir").info, relay: String::new(), server_key: String::new() };
        let bad = sixm_directory::Listing { address: "not an address".into(), ..listing.clone() };
        let (e, st) = directory_entries(Some(Ok(vec![listing, bad])), &[]);
        assert_eq!((e.len(), st), (1, DirectoryState::Listed(1)));
        assert_eq!(directory_entries(None, &e), (vec![], DirectoryState::Off));
        let (cached, st) = directory_entries(Some(Err(Error::Offline("refused".into()))), &e);
        assert_eq!(cached, e, "offline: the servers seen last time are still asked directly");
        assert!(matches!(st, DirectoryState::Offline(_)));
        // Online: a listed server that didn't answer the query still shows (no ping), with its code.
        let mut round = vec![Listed { source: Source::Directory, info: None, ping_ms: None, ..listed(9, 0, 0, false, [0, 0, 79]) }];
        fill_from_directory(&mut round, &e, true);
        assert_eq!(round[0].code.as_deref(), Some("ABCD-EFGH"));
        assert_eq!(round[0].info.as_ref().map(|i| (i.name.as_str(), i.lobby)), Some(("Dir", lobby::PUBLIC)));
        // Offline: it shows only if it answers itself.
        let mut round = vec![Listed { source: Source::Directory, info: None, ping_ms: None, ..listed(9, 0, 0, false, [0, 0, 79]) }];
        fill_from_directory(&mut round, &e, false);
        assert!(round[0].info.is_none());
        let mut list = ServerList::default();
        list.merge(round);
        assert!(list.entries.is_empty(), "a silent directory server drops out like a network one");
        // A favourite that's also listed keeps its source and gains the code.
        let mut round = vec![listed(9, 1, 10, false, [0, 0, 79])];
        fill_from_directory(&mut round, &e, true);
        assert_eq!((round[0].source, round[0].code.as_deref()), (Source::Recent, Some("ABCD-EFGH")));
        // Two listings of one address: their key counts only if they agree on it.
        let with = |k: u8| DirEntry { server_key: revived_proto::hex32(&[k; 32]), ..e[0].clone() };
        for (second, want) in [(1, Some([1; 32])), (2, None)] {
            fill_from_directory(&mut round, &[with(1), with(second)], true);
            assert_eq!(round[0].key, want);
        }
    }

    /// The whole launcher side against a real directory: the list round, a code, the directory going away.
    #[test]
    fn a_round_with_a_live_then_dead_directory() {
        use sixm_directory::{service, store::Directory, Heartbeat, API_VERSION};
        use std::sync::{Arc, Mutex};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let dir = format!("127.0.0.1:{}", l.local_addr().unwrap().port());
        let shared = Arc::new(Mutex::new(Directory::new(180)));
        let s2 = shared.clone();
        std::thread::spawn(move || service::serve(l, s2, service::Options::default(), Arc::new(|_| {})));
        let seed = [4u8; 32];
        let sign = |p: &str, b: &[u8]| revived_proto::sign_directory(&seed, p, b);
        let hb = Heartbeat { api: API_VERSION, time: sixm_directory::unix_now(), port: 9, listed: true, info: dir_entry(9, "Listed").info, relay: String::new(), server_key: String::new() };
        let reg = sixm_directory::client::heartbeat(&dir, &sign, &hb).unwrap();
        let mut list = ServerList::default();
        list.refresh(vec![], None, Some(dir.clone()));
        while !list.poll() {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(list.directory, DirectoryState::Listed(1));
        assert_eq!(list.entries.len(), 1);
        assert_eq!(list.entries[0].source, Source::Directory);
        assert_eq!(list.entries[0].code.as_deref(), Some(reg.code.as_str()));
        assert_eq!(resolve_code(&dir, &reg.code), Ok(("127.0.0.1".into(), 9, "Listed".into(), Via::default())));
        // A server that names a relay: the code carries it, and so does the list.
        let seed2 = [5u8; 32];
        let sign2 = |p: &str, b: &[u8]| revived_proto::sign_directory(&seed2, p, b);
        let hb2 = Heartbeat { api: API_VERSION, time: sixm_directory::unix_now(), port: 10, listed: true, info: dir_entry(10, "Relayed").info, relay: "relay.example:7801".into(), server_key: "ab".repeat(32) };
        let reg2 = sixm_directory::client::heartbeat(&dir, &sign2, &hb2).unwrap();
        assert_eq!(resolve_code(&dir, &reg2.code), Ok(("127.0.0.1".into(), 10, "Relayed".into(), Via { relay: "relay.example:7801".into(), key: Some([0xab; 32]) })));
        assert!(resolve_code(&dir, "ZZZZ-ZZZZ").unwrap_err().contains("ZZZZ-ZZZZ"));
        // The directory goes away: the round still finishes, says so, and keeps working.
        let gone = { std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port() };
        let dead = format!("127.0.0.1:{gone}");
        list.refresh(vec![], None, Some(dead.clone()));
        while !list.poll() {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(matches!(list.directory, DirectoryState::Offline(_)), "{:?}", list.directory);
        assert!(list.entries.is_empty(), "the cached server doesn't answer its status query here");
        assert!(resolve_code(&dead, &reg.code).unwrap_err().contains("isn't answering"));
    }

    #[test]
    fn silent_network_servers_drop_out_but_favourites_stay() {
        let mut list = ServerList::default();
        let mut net = listed(9, 1, 10, false, [0, 0, 79]);
        net.source = Source::Network;
        list.merge(vec![net.clone(), listed(1, 1, 10, false, [0, 0, 79])]);
        net.info = None;
        let mut fav = listed(1, 1, 10, false, [0, 0, 79]);
        fav.info = None;
        fav.ping_ms = None;
        list.merge(vec![net, fav]);
        assert_eq!(list.entries.len(), 1);
        assert_eq!(list.entries[0].port, 1);
        assert_eq!(list.entries[0].ping_low, Some(10));
    }
}
