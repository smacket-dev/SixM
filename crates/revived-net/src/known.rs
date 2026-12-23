//! SixM (protocol 27): the servers a player has joined and the key each one had (docs/sixm/server-identity.md).
//!
//! A server is the address the player joined it by: `host:port`, lower-case. The key is remembered on the first join and
//! must be the same from then on, unless the player accepts another. The launcher and the game share one text file,
//! [`KNOWN_FILE`], in the client data folder. A file that can't be read is an error, never an empty list: that would
//! accept any key for every server.

use std::collections::BTreeMap;
use std::io::{self, Write as _};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use revived_proto::{fingerprint, hex32, parse_hex32};

/// File name in the client data folder (`%APPDATA%\SixM` on Windows).
pub const KNOWN_FILE: &str = "known-servers.txt";
const HEADER: &str = "sixm-known-servers-v1";
/// Before an entry: the key a server showed instead of the one remembered, which the player hasn't decided on.
const OFFERED: &str = "?";

/// How a server is remembered.
pub fn server_name(host: &str, port: u16) -> String {
    format!("{}:{port}", host.trim().to_ascii_lowercase())
}

/// The keys, as last read. Every change reads the file again first, so the launcher and the game don't undo each other.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KnownServers {
    path: PathBuf,
    keys: BTreeMap<String, [u8; 32]>,
    offered: BTreeMap<String, [u8; 32]>,
}

impl KnownServers {
    pub fn load(path: &Path) -> io::Result<Self> {
        let mut out = Self { path: path.into(), ..Default::default() };
        let text = match std::fs::read_to_string(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(out),
            r => r?,
        };
        let bad = |n: usize| io::Error::new(io::ErrorKind::InvalidData, format!("{} can't be read (line {n}): fix or delete it", path.display()));
        let mut lines = text.lines().enumerate().map(|(i, l)| (i + 1, l.trim())).filter(|(_, l)| !l.is_empty() && !l.starts_with('#'));
        if lines.next().is_none_or(|(_, l)| l != HEADER) {
            return Err(bad(1));
        }
        for (n, l) in lines {
            let words: Vec<&str> = l.split_whitespace().collect();
            let (list, name, key) = match words[..] {
                [OFFERED, name, key] => (&mut out.offered, name, key),
                [name, key] if name != OFFERED => (&mut out.keys, name, key),
                _ => return Err(bad(n)),
            };
            list.insert(name.into(), parse_hex32(key).ok_or_else(|| bad(n))?);
        }
        Ok(out)
    }

    pub fn key(&self, name: &str) -> Option<[u8; 32]> {
        self.keys.get(name).copied()
    }

    /// The key the server showed the game instead of the one remembered, still undecided.
    pub fn offered(&self, name: &str) -> Option<[u8; 32]> {
        self.offered.get(name).copied()
    }

    /// Another address the player knows this same server by.
    pub fn also(&self, name: &str, key: &[u8; 32]) -> Option<&str> {
        self.keys.iter().find(|(n, k)| *k == key && *n != name).map(|(n, _)| n.as_str())
    }

    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// Remembers `key` for the server: its first join, or the player accepted it.
    pub fn accept(&mut self, name: &str, key: [u8; 32]) -> io::Result<()> {
        self.change(|s| {
            s.offered.remove(name);
            s.keys.insert(name.into(), key);
        })
    }

    /// The server showed `key`, which isn't the one remembered: kept for the launcher to ask about.
    pub fn offer(&mut self, name: &str, key: [u8; 32]) -> io::Result<()> {
        self.change(|s| {
            s.offered.insert(name.into(), key);
        })
    }

    /// Forgets every server.
    pub fn clear(&mut self) -> io::Result<()> {
        self.change(|s| (s.keys, s.offered) = Default::default())
    }

    fn change(&mut self, f: impl FnOnce(&mut Self)) -> io::Result<()> {
        let mut new = Self::load(&self.path)?;
        f(&mut new);
        if new != Self::load(&self.path)? {
            new.save()?;
        }
        *self = new;
        Ok(())
    }

    fn save(&self) -> io::Result<()> {
        let mut text = format!("{HEADER}\n# Servers you joined and the key each one had. Delete a server's line to accept whatever key it has next time.\n");
        for (mark, list) in [("", &self.keys), ("? ", &self.offered)] {
            list.iter().for_each(|(name, key)| text += &format!("{mark}{name} {}\n", hex32(key)));
        }
        if let Some(dir) = self.path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        // Written beside it and moved over it, so a crash never leaves half a file.
        let temp = self.path.with_extension(format!("{}.tmp", std::process::id()));
        let mut f = std::fs::File::create(&temp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&temp, &self.path).inspect_err(|_| drop(std::fs::remove_file(&temp)))
    }
}

/// Which key a join expects, and what to do with the one it finds.
#[derive(Clone, Debug, Default)]
pub struct Trust {
    /// `None`: any key; it is remembered.
    pub expected: Option<[u8; 32]>,
    at: Option<(PathBuf, String)>,
}

impl Trust {
    /// For a join of `name` at `addr`. `accepted`: the key the launcher checked, which the server must have now. A server
    /// on this PC isn't remembered: nobody is in between, and hosts reinstall theirs often.
    pub fn new(file: &Path, name: &str, addr: SocketAddr, accepted: Option<[u8; 32]>) -> io::Result<Self> {
        if addr.ip().to_canonical().is_loopback() {
            return Ok(Self { expected: accepted, at: None });
        }
        let expected = match accepted {
            Some(k) => Some(k),
            None => KnownServers::load(file)?.key(name),
        };
        Ok(Self { expected, at: Some((file.into(), name.into())) })
    }

    /// The server proved `key`, the expected one or its first. Returns a line for the log.
    pub fn joined(&self, key: [u8; 32]) -> String {
        let print = fingerprint(&key);
        let Some((file, name)) = &self.at else { return format!("server key {print}") };
        let known = KnownServers::load(file).and_then(|mut k| {
            let before = k.key(name);
            k.accept(name, key).map(|()| before)
        });
        match known {
            Ok(Some(k)) if k == key => format!("server key {print}, the same as before"),
            Ok(_) => format!("server key {print}, now remembered for {name}"),
            Err(e) => format!("server key {print}; it can't be remembered: {e}"),
        }
    }

    /// The server proved another key than `expected`: what the player reads. Nothing about them was sent.
    pub fn refused(&self, expected: [u8; 32], key: [u8; 32]) -> String {
        if let Some((file, name)) = &self.at {
            // The launcher asks about it even if it can't reach the server itself. Failing to note it changes nothing.
            let _ = KnownServers::load(file).and_then(|mut k| k.offer(name, key));
        }
        format!(
            "This server's key has changed, so it may be an impostor. It was {}, now it is {}. Nothing about you was sent. Ask the host, then join from the SixM launcher to accept the new key.",
            fingerprint(&expected),
            fingerprint(&key)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sixm-known-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d.join("sub").join(KNOWN_FILE)
    }

    const FAR: ([u8; 4], u16) = ([25, 1, 2, 3], 7777);

    #[test]
    fn a_key_is_remembered_on_the_first_join_and_changes_only_when_accepted() {
        let f = file("flow");
        let name = server_name(" Play.Example ", 7777);
        assert_eq!(name, "play.example:7777");
        let join = |accepted| Trust::new(&f, &name, FAR.into(), accepted).unwrap();
        let t = join(None);
        assert_eq!(t.expected, None);
        assert!(t.joined([1; 32]).contains("now remembered"));
        let t = join(None);
        assert_eq!(t.expected, Some([1; 32]));
        assert!(t.joined([1; 32]).ends_with("the same as before"));
        let said = t.refused([1; 32], [2; 32]);
        assert!(said.contains(&fingerprint(&[1; 32])) && said.contains(&fingerprint(&[2; 32])), "{said}");
        let k = KnownServers::load(&f).unwrap();
        assert_eq!((k.key(&name), k.offered(&name)), (Some([1; 32]), Some([2; 32])), "refused, not replaced");
        // The player accepts it in the launcher, which hands it to the game.
        KnownServers::load(&f).unwrap().accept(&name, [2; 32]).unwrap();
        assert_eq!(join(None).expected, Some([2; 32]));
        assert_eq!(join(Some([3; 32])).expected, Some([3; 32]));
        let mut k = KnownServers::load(&f).unwrap();
        assert_eq!((k.len(), k.offered(&name)), (1, None));
        k.accept("25.9.9.9:1", [2; 32]).unwrap();
        assert_eq!(k.also(&name, &[2; 32]), Some("25.9.9.9:1"));
        k.clear().unwrap();
        assert!(KnownServers::load(&f).unwrap().is_empty());
        std::fs::remove_dir_all(f.parent().unwrap().parent().unwrap()).unwrap();
    }

    #[test]
    fn a_damaged_file_is_an_error_and_kept() {
        let f = file("bad");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        for text in ["", "something else\n", "sixm-known-servers-v1\na:1 zz\n", "sixm-known-servers-v1\na:1\n", "sixm-known-servers-v1\n? a:1\n"] {
            std::fs::write(&f, text).unwrap();
            assert!(KnownServers::load(&f).is_err(), "{text:?}");
            assert!(Trust::new(&f, "a:1", FAR.into(), None).is_err());
            assert!(KnownServers { path: f.clone(), ..Default::default() }.accept("a:1", [1; 32]).is_err());
            assert_eq!(std::fs::read_to_string(&f).unwrap(), text);
        }
        std::fs::remove_dir_all(f.parent().unwrap().parent().unwrap()).unwrap();
    }

    #[test]
    fn a_server_on_this_pc_is_not_remembered() {
        let f = file("local");
        let t = Trust::new(&f, "127.0.0.1:7777", ([127, 0, 0, 1], 7777).into(), None).unwrap();
        assert_eq!(t.expected, None);
        t.joined([1; 32]);
        t.refused([1; 32], [2; 32]);
        assert!(!f.exists());
    }
}
