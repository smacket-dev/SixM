//! SixM (protocol 27): whether the server about to be joined is the one it was before (docs/sixm/server-identity.md).
//!
//! LAUNCH asks the server for its key over the game port, without saying who asks, and compares it with the one
//! remembered for this address, or on a first join with the one the directory lists. A different key stops the launch
//! until the player accepts it. The key that passed goes to the game, which refuses any other.

use std::net::{SocketAddr, ToSocketAddrs};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use revived_net::known::{server_name, KnownServers};
pub use revived_net::known::KNOWN_FILE;
pub use revived_proto::fingerprint;

/// Tells the game the key the server must prove.
pub const KEY_SETTING: &str = "REVIVED_SERVER_KEY";
/// How long a server gets to answer. Twice this when it may be behind a relay.
const WAIT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, Default)]
pub struct Target {
    pub host: String,
    pub port: u16,
    /// `host:port`, or empty.
    pub relay: String,
    /// The key the directory lists for this server.
    pub listed: Option<[u8; 32]>,
    /// The remembered keys, shared with the game.
    pub file: PathBuf,
}

/// A server that proved another key than expected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub before: [u8; 32],
    pub now: [u8; 32],
    /// `before` is what the directory says, not what the player joined with earlier.
    pub listed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The key it always had.
    Same([u8; 32]),
    /// The first join of this address. `also`: another address the player knows this same server by.
    First { key: [u8; 32], also: Option<String> },
    Changed(Change),
    /// It didn't answer; the game checks it, against this key if there is one.
    Silent(Option<[u8; 32]>),
    /// A server on this PC: nobody is in between.
    Local,
    /// The remembered keys can't be read, so nothing can be told.
    Unreadable(String),
}

impl Verdict {
    /// The key the game must insist on.
    pub fn key(&self) -> Option<[u8; 32]> {
        match self {
            Self::Same(k) | Self::First { key: k, .. } => Some(*k),
            Self::Silent(k) => *k,
            _ => None,
        }
    }
}

fn addresses(t: &Target) -> Option<(SocketAddr, Option<SocketAddr>)> {
    let all: Vec<SocketAddr> = (t.host.as_str(), t.port).to_socket_addrs().ok()?.collect();
    let server = *all.iter().find(|a| a.is_ipv4()).or(all.first())?;
    let relay = t.relay.to_socket_addrs().ok().and_then(|mut a| a.find(|a| a.is_ipv4() == server.is_ipv4()));
    Some((server, relay))
}

pub fn check(t: &Target) -> Verdict {
    check_within(t, if t.relay.is_empty() { WAIT } else { WAIT * 2 })
}

fn check_within(t: &Target, wait: Duration) -> Verdict {
    let at = addresses(t);
    if at.is_some_and(|(a, _)| a.ip().to_canonical().is_loopback()) {
        return Verdict::Local;
    }
    let shown = at.and_then(|(server, relay)| revived_net::secure::ask_key(server, relay, wait).ok().flatten());
    judge(t, shown)
}

fn judge(t: &Target, shown: Option<[u8; 32]>) -> Verdict {
    let known = match KnownServers::load(&t.file) {
        Ok(k) => k,
        Err(e) => return Verdict::Unreadable(e.to_string()),
    };
    let name = server_name(&t.host, t.port);
    let before = known.key(&name).or(t.listed);
    // A server only the game could reach, which showed it another key: that one is still to be decided. Without a key to
    // compare it with, it says nothing: it must not pass for the first one.
    match (shown.or(known.offered(&name).filter(|_| before.is_some())), before) {
        (None, before) => Verdict::Silent(before),
        (Some(key), Some(before)) if key != before => Verdict::Changed(Change { before, now: key, listed: known.key(&name).is_none() }),
        (Some(key), _) if known.key(&name).is_some() => Verdict::Same(key),
        (Some(key), _) => Verdict::First { also: known.also(&name, &key).map(str::to_string), key },
    }
}

/// The player accepts `key` for this server.
pub fn accept(t: &Target, key: [u8; 32]) -> std::io::Result<()> {
    KnownServers::load(&t.file)?.accept(&server_name(&t.host, t.port), key)
}

/// [`check`] on a thread of its own, for the window.
pub struct Job(mpsc::Receiver<Verdict>);

impl Job {
    pub fn start(t: Target) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new().name("sixm-key".into()).spawn(move || drop(tx.send(check(&t))))?;
        Ok(Self(rx))
    }

    /// The verdict, once.
    pub fn poll(&mut self) -> Option<Verdict> {
        match self.0.try_recv() {
            Ok(v) => Some(v),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => Some(Verdict::Unreadable("the check failed".into())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use revived_net::{Identity, Socket};

    fn target(dir: &tempfile::TempDir) -> Target {
        Target { host: "Play.Example".into(), port: 7777, file: dir.path().join(KNOWN_FILE), ..Default::default() }
    }

    #[test]
    fn a_first_join_the_same_key_a_changed_one_and_a_yes() {
        let d = tempfile::tempdir().unwrap();
        let t = target(&d);
        let (a, b) = ([1; 32], [2; 32]);
        assert_eq!(judge(&t, Some(a)), Verdict::First { key: a, also: None });
        assert_eq!(judge(&t, None), Verdict::Silent(None));
        assert!(!t.file.exists(), "looking changes nothing");
        accept(&t, a).unwrap();
        assert_eq!(judge(&t, Some(a)), Verdict::Same(a));
        assert_eq!(judge(&t, None), Verdict::Silent(Some(a)));
        let changed = Verdict::Changed(Change { before: a, now: b, listed: false });
        assert_eq!(judge(&t, Some(b)), changed);
        assert_eq!(changed.key(), None, "the game isn't started with it");
        // Only the game reached it, and refused: the launcher asks about the key it showed.
        KnownServers::load(&t.file).unwrap().offer(&server_name(&t.host, t.port), b).unwrap();
        assert_eq!(judge(&t, None), changed);
        assert_eq!(judge(&t, Some(a)), Verdict::Same(a), "it is itself again");
        accept(&t, b).unwrap();
        assert_eq!(judge(&t, None), Verdict::Silent(Some(b)));
        assert_eq!(judge(&t, Some(b)).key(), Some(b));
        // Refused against the directory's key, which isn't at hand this time.
        let typed = Target { host: "25.9.9.9".into(), ..t.clone() };
        KnownServers::load(&t.file).unwrap().offer(&server_name(&typed.host, typed.port), a).unwrap();
        assert_eq!(judge(&typed, None), Verdict::Silent(None));
        let moved = Target { host: "25.1.2.3".into(), ..t.clone() };
        assert_eq!(judge(&moved, Some(b)), Verdict::First { key: b, also: Some("play.example:7777".into()) });
    }

    #[test]
    fn the_directory_vouches_for_a_first_join_only() {
        let d = tempfile::tempdir().unwrap();
        let t = Target { listed: Some([1; 32]), ..target(&d) };
        assert_eq!(judge(&t, Some([1; 32])), Verdict::First { key: [1; 32], also: None });
        assert_eq!(judge(&t, Some([2; 32])), Verdict::Changed(Change { before: [1; 32], now: [2; 32], listed: true }));
        assert_eq!(judge(&t, None), Verdict::Silent(Some([1; 32])), "the game insists on it");
        // A directory can't talk the player out of the key they know.
        accept(&t, [3; 32]).unwrap();
        assert_eq!(judge(&t, Some([1; 32])), Verdict::Changed(Change { before: [3; 32], now: [1; 32], listed: false }));
    }

    #[test]
    fn a_damaged_list_stops_the_launch() {
        let d = tempfile::tempdir().unwrap();
        let t = target(&d);
        std::fs::write(&t.file, "?").unwrap();
        assert!(matches!(judge(&t, Some([1; 32])), Verdict::Unreadable(_)));
    }

    #[test]
    fn a_real_server_proves_its_key_and_a_silent_one_does_not() {
        let mut s = Socket::bind("127.0.0.1:0").unwrap();
        s.serve(Identity::from_seed([1; 32]));
        let at = s.local_addr().unwrap();
        let ask = std::thread::spawn(move || revived_net::secure::ask_key(at, None, Duration::from_secs(5)));
        while !ask.is_finished() {
            assert!(s.recv().unwrap().is_none());
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(ask.join().unwrap().unwrap(), Some(Identity::from_seed([1; 32]).server_key()));
        let quiet = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        // Only the relay's port leads to the server, as from outside a home router.
        let ask = std::thread::spawn(move || {
            let direct = quiet.local_addr().unwrap();
            [None, Some(at)].map(|relay| revived_net::secure::ask_key(direct, relay, Duration::from_millis(600)).unwrap())
        });
        while !ask.is_finished() {
            let _ = s.recv();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(ask.join().unwrap(), [None, Some(Identity::from_seed([1; 32]).server_key())]);
        let local = Target { host: "127.0.0.1".into(), port: at.port(), ..target(&tempfile::tempdir().unwrap()) };
        assert_eq!(check_within(&local, Duration::from_millis(10)), Verdict::Local);
    }
}
