//! SixM: where files are when they aren't at the game's own address: a server's `files_address` and its download mirrors
//! (docs/sixm/proxies.md).

use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};

/// The longest address. It has to fit the server's first answer to a player (`revived_proto::MAX_FILES_ADDRESS`).
pub const MAX_URL: usize = revived_proto::MAX_FILES_ADDRESS;

/// `http://` or `https://`, a host, a port and the folder things are in.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Url {
    pub https: bool,
    /// Lower case; an IPv6 address without its brackets.
    pub host: String,
    pub port: u16,
    /// Empty, or `/a/b` without a slash at the end.
    pub path: String,
}

impl Url {
    /// Reads an address. `host:port` alone means `http://`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let text = text.trim();
        if text.is_empty() || text.len() > MAX_URL {
            return Err(format!("an address has 1 to {MAX_URL} characters"));
        }
        if !text.bytes().all(|b| b.is_ascii_graphic()) || text.contains(['"', '<', '>', '\\', '^', '`', '{', '|', '}']) {
            return Err("an address has only plain letters, digits and marks (write others as %XX)".into());
        }
        let lower = text.to_ascii_lowercase();
        let (https, rest) = if lower.starts_with("https://") {
            (true, &text[8..])
        } else if lower.starts_with("http://") {
            (false, &text[7..])
        } else if text.contains("://") {
            return Err("an address starts with https:// or http://".into());
        } else {
            (false, text)
        };
        if rest.contains(['?', '#', '@']) {
            return Err("an address has no name, password, ? or #".into());
        }
        let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let usual = if https { 443 } else { 80 };
        let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
            let (ip, after) = v6.split_once(']').ok_or("an IPv6 address ends with ]")?;
            let ip: Ipv6Addr = ip.parse().map_err(|_| format!("{ip:?} is no IPv6 address"))?;
            (ip.to_string(), if after.is_empty() { None } else { Some(after.strip_prefix(':').ok_or("after ] comes : and the port")?) })
        } else {
            let (host, port) = authority.split_once(':').map_or((authority, None), |(h, p)| (h, Some(p)));
            let label = |l: &str| !l.is_empty() && l.len() <= 63 && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
            if !host.strip_suffix('.').unwrap_or(host).split('.').all(label) {
                return Err(format!("{host:?} is no host name"));
            }
            (host.to_ascii_lowercase(), port)
        };
        let port = match port {
            None => usual,
            Some(p) => p.parse().ok().filter(|p| *p != 0).ok_or_else(|| format!("{p:?} is no port"))?,
        };
        let path = path.trim_end_matches('/');
        if path.split('/').any(|p| p == "." || p == "..") || path.contains("//") {
            return Err("the folder in an address has no empty part, . or ..".into());
        }
        Ok(Self { https, host, port, path: path.to_string() })
    }

    /// The host as a URL and the `Host` header have it, with the port unless it is the usual one.
    pub fn authority(&self) -> String {
        let host = if self.host.contains(':') { format!("[{}]", self.host) } else { self.host.clone() };
        if self.port == if self.https { 443 } else { 80 } { host } else { format!("{host}:{}", self.port) }
    }

    /// Where to connect, for a player whose server is at `server`: up to four addresses, the ones of its kind (IPv4 or
    /// IPv6) first. An address inside the player's own network counts only if the server is in there too, so a server
    /// can't make players' games knock on their routers.
    pub fn resolve(&self, server: SocketAddr) -> io::Result<Vec<SocketAddr>> {
        let mut all: Vec<SocketAddr> = (self.host.as_str(), self.port).to_socket_addrs()?.collect();
        if !inside(server.ip()) {
            all.retain(|a| !inside(a.ip()));
            if all.is_empty() {
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{} is inside a private network", self.host)));
            }
        }
        let v4 = |a: &SocketAddr| a.ip().to_canonical().is_ipv4();
        all.sort_by_key(|a| v4(a) != v4(&server));
        all.dedup();
        all.truncate(4);
        if all.is_empty() {
            return Err(io::Error::new(io::ErrorKind::NotFound, format!("{} has no address", self.host)));
        }
        Ok(all)
    }
}

impl std::fmt::Display for Url {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "http{}://{}{}", if self.https { "s" } else { "" }, self.authority(), self.path)
    }
}

/// Whether an address is this computer's or belongs to a private network.
pub fn inside(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            v4.is_loopback() || v4.is_private() || v4.is_link_local() || v4.is_multicast() || v4.is_broadcast() || a == 0 || (a == 100 && b & 0xC0 == 64)
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            // IPv4 inside IPv6: mapped, compatible (`::1` and `::` too) and through NAT64.
            let low = Ipv4Addr::from(u32::from(s[6]) << 16 | u32::from(s[7]));
            if s[..5] == [0; 5] && (s[5] == 0 || s[5] == 0xFFFF) || s[..6] == [0x64, 0xFF9B, 0, 0, 0, 0] {
                return inside(low.into());
            }
            // Unique local, link-local and the old site-local.
            v6.is_multicast() || s[0] & 0xFE00 == 0xFC00 || s[0] & 0xFFC0 == 0xFE80 || s[0] & 0xFFC0 == 0xFEC0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_read_and_written_the_same_way() {
        for (text, back) in [
            ("https://Files.Example.com/", "https://files.example.com"),
            ("https://files.example.com:443/a/b/", "https://files.example.com/a/b"),
            ("http://25.1.2.3:7777", "http://25.1.2.3:7777"),
            ("25.1.2.3:7777", "http://25.1.2.3:7777"),
            ("https://[2001:DB8::1]:8443/x", "https://[2001:db8::1]:8443/x"),
        ] {
            let u = Url::parse(text).unwrap();
            assert_eq!(u.to_string(), back);
            assert_eq!(Url::parse(back).unwrap(), u);
        }
    }

    #[test]
    fn anything_that_could_smuggle_something_in_is_refused() {
        for bad in [
            "", "ftp://a", "https://user:pw@a.example", "https://a.example/?key=1", "https://a.example/#x", "https://a.example/a b", "https://a.example/\r\nX: y",
            "https://", "https://a..b", "https://a.example:0", "https://a.example:99999", "https://a.example/../x", "https://a.example//x", "https://[::1", "https://ä.example",
        ] {
            assert!(Url::parse(bad).is_err(), "{bad:?}");
        }
        assert!(Url::parse(&format!("https://a.example/{}", "x".repeat(MAX_URL))).is_err());
    }

    #[test]
    fn a_public_server_cant_send_players_into_their_own_network() {
        let (public, home) = ("25.1.2.3:7777".parse().unwrap(), "192.168.1.5:7777".parse().unwrap());
        for host in ["http://127.0.0.1:80", "http://192.168.1.1", "http://[::1]", "http://[::ffff:10.0.0.1]", "http://169.254.169.254"] {
            let u = Url::parse(host).unwrap();
            assert_eq!(u.resolve(public).unwrap_err().kind(), io::ErrorKind::PermissionDenied, "{host}");
            assert_eq!(u.resolve(home).unwrap().len(), 1, "{host}");
        }
        assert!(Url::parse("http://25.1.2.4").unwrap().resolve(public).is_ok());
    }
}
