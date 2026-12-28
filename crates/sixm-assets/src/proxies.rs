//! SixM: who is asking when a proxy stands in front of the web port (docs/sixm/proxies.md).
//!
//! A proxy says whom it speaks for in `X-Real-IP` or `X-Forwarded-For`. Anyone can write those, so they count only from
//! addresses the owner named (`sv_proxyIPRanges`), and only when what they say is beyond doubt.

use std::net::{IpAddr, SocketAddr};

use crate::http::Head;

/// Address ranges, as `10.0.0.0/8` or a single address.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IpRanges(Vec<(IpAddr, u8)>);

/// Most ranges.
pub const MAX_RANGES: usize = 256;

fn bits(ip: IpAddr) -> (u128, u8) {
    match ip.to_canonical() {
        IpAddr::V4(v4) => (u128::from(u32::from(v4)) << 96, 32),
        IpAddr::V6(v6) => (u128::from(v6), 128),
    }
}

impl IpRanges {
    /// This machine only.
    pub fn local() -> Self {
        Self::parse("127.0.0.0/8 ::1").expect("two good ranges")
    }

    /// Reads ranges separated by spaces or commas.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut out = Vec::new();
        for part in text.split([' ', ',', '\t']).filter(|p| !p.is_empty()) {
            let (ip, len) = part.split_once('/').map_or((part, None), |(a, b)| (a, Some(b)));
            let ip: IpAddr = ip.parse().map_err(|_| format!("{part:?} is no address or range like 10.0.0.0/8"))?;
            let most = bits(ip).1;
            let len = match len {
                None => most,
                // Everyone being a proxy would let anyone claim any address.
                Some(l) => l.parse().ok().filter(|l| (1..=most).contains(l)).ok_or_else(|| format!("{part:?}: the number after / goes from 1 to {most}"))?,
            };
            out.push((ip.to_canonical(), len));
        }
        if out.len() > MAX_RANGES {
            return Err(format!("at most {MAX_RANGES} ranges"));
        }
        Ok(Self(out))
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        let (ip, kind) = bits(ip);
        self.0.iter().any(|(net, len)| {
            let (net, of) = bits(*net);
            of == kind && (net ^ ip) >> (128 - u32::from(*len)) == 0
        })
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Who a request is from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caller {
    /// Itself: the connection's own address.
    Direct(IpAddr),
    /// Someone behind a trusted proxy.
    Behind(IpAddr),
    /// A trusted proxy for itself, such as a cache filling up.
    Proxy(IpAddr),
}

impl Caller {
    pub fn ip(self) -> IpAddr {
        let (Self::Direct(ip) | Self::Behind(ip) | Self::Proxy(ip)) = self;
        ip
    }
}

fn address(text: &str) -> Option<IpAddr> {
    let text = text.trim();
    let bare = text.strip_prefix('[').and_then(|t| t.strip_suffix(']')).unwrap_or(text);
    bare.parse::<IpAddr>().ok().or_else(|| text.parse::<SocketAddr>().ok().map(|a| a.ip())).map(|ip| ip.to_canonical())
}

/// Who `head`, received from `peer`, is from. The error says why a trusted proxy's word can't be used.
///
/// Many proxies pass on the header they don't set themselves as the caller wrote it. So when both headers are there they
/// have to agree: otherwise one of them may be forged, and nothing says which.
pub fn caller(peer: IpAddr, head: &Head, trusted: &IpRanges) -> Result<Caller, &'static str> {
    let peer = peer.to_canonical();
    if !trusted.contains(peer) {
        return Ok(Caller::Direct(peer));
    }
    let real = head.all("x-real-ip").map(address).collect::<Option<Vec<_>>>().ok_or("X-Real-IP is no address")?;
    if real.windows(2).any(|w| w[0] != w[1]) {
        return Err("there are two different X-Real-IP headers");
    }
    // The nearest proxy adds at the end: from there, the first address that isn't a trusted proxy's is the caller's.
    let list: Vec<&str> = head.all("x-forwarded-for").flat_map(|v| v.split(',')).filter(|v| !v.trim().is_empty()).collect();
    let mut forwarded = None;
    for part in list.into_iter().rev() {
        let ip = address(part).ok_or("X-Forwarded-For has something that is no address")?;
        forwarded = Some(ip);
        if !trusted.contains(ip) {
            break;
        }
    }
    let ip = match (real.first().copied(), forwarded) {
        (None, None) => return Ok(Caller::Proxy(peer)),
        (Some(a), Some(b)) if a != b => return Err("X-Real-IP and X-Forwarded-For name different addresses"),
        (Some(ip), _) | (None, Some(ip)) => ip,
    };
    if !believable(ip, peer) {
        return Err("the address it names can't be a caller's");
    }
    Ok(Caller::Behind(ip))
}

/// Whether someone at `ip` can have reached a proxy at `proxy`. This machine's own address only counts from itself: it may do
/// more here than others.
pub fn believable(ip: IpAddr, proxy: IpAddr) -> bool {
    let ip = ip.to_canonical();
    !ip.is_unspecified() && !ip.is_multicast() && (!ip.is_loopback() || proxy.to_canonical().is_loopback()) && !matches!(ip, IpAddr::V4(v4) if v4.is_broadcast())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(peer: &str, headers: &str, trusted: &str) -> Result<Caller, &'static str> {
        let head = Head::parse(format!("GET / HTTP/1.1\r\n{headers}\r\n").as_bytes()).unwrap();
        caller(peer.parse().unwrap(), &head, &IpRanges::parse(trusted).unwrap())
    }

    #[test]
    fn ranges_hold_what_they_say() {
        let r = IpRanges::parse("10.0.0.0/8, 25.1.2.3 2001:db8::/32").unwrap();
        for (ip, is) in [("10.255.0.1", true), ("11.0.0.1", false), ("25.1.2.3", true), ("25.1.2.2", false), ("::ffff:10.0.0.1", true), ("2001:db8:5::1", true), ("2001:db9::1", false), ("a00::", false)] {
            assert_eq!(r.contains(ip.parse().unwrap()), is, "{ip}");
        }
        for bad in ["0.0.0.0/0", "::/0", "10.0.0.0/33", "10.0.0/8", "proxy.example", "10.0.0.0/x"] {
            assert!(IpRanges::parse(bad).is_err(), "{bad}");
        }
        assert!(IpRanges::parse("").unwrap().is_empty());
        assert!(!IpRanges::default().contains("127.0.0.1".parse().unwrap()));
    }

    #[test]
    fn only_a_trusted_proxy_is_believed() {
        let someone: IpAddr = "25.9.9.9".parse().unwrap();
        let forged = "X-Real-IP: 25.9.9.9\r\nX-Forwarded-For: 25.9.9.9\r\n";
        assert_eq!(ask("25.1.2.3", forged, "10.0.0.0/8"), Ok(Caller::Direct("25.1.2.3".parse().unwrap())));
        assert_eq!(ask("10.0.0.1", forged, "10.0.0.0/8"), Ok(Caller::Behind(someone)));
        assert_eq!(ask("::ffff:10.0.0.1", forged, "10.0.0.0/8"), Ok(Caller::Behind(someone)));
        assert_eq!(ask("10.0.0.1", "", "10.0.0.0/8"), Ok(Caller::Proxy("10.0.0.1".parse().unwrap())));
        assert_eq!(ask("10.0.0.1", "X-Real-IP: 25.9.9.9\r\n", "10.0.0.0/8"), Ok(Caller::Behind(someone)));
        assert_eq!(ask("10.0.0.1", "X-Forwarded-For: [2001:db8::1]:50\r\n", "10.0.0.0/8"), Ok(Caller::Behind("2001:db8::1".parse().unwrap())));
    }

    #[test]
    fn what_a_caller_wrote_itself_never_counts() {
        let is = Ok(Caller::Behind("25.9.9.9".parse().unwrap()));
        // The proxy appends the caller; what stands before it is the caller's own invention.
        assert_eq!(ask("10.0.0.1", "X-Forwarded-For: 25.7.7.7, 25.9.9.9\r\n", "10.0.0.0/8"), is);
        assert_eq!(ask("10.0.0.1", "X-Forwarded-For: 25.7.7.7\r\nX-Forwarded-For: 25.9.9.9\r\n", "10.0.0.0/8"), is);
        // Two trusted proxies in a row.
        assert_eq!(ask("10.0.0.1", "X-Forwarded-For: 25.7.7.7, 25.9.9.9, 10.0.0.2\r\n", "10.0.0.0/8"), is);
        // A proxy that sets one header and lets the other through as it came: one of them is forged.
        assert!(ask("10.0.0.1", "X-Real-IP: 25.7.7.7\r\nX-Forwarded-For: 25.9.9.9\r\n", "10.0.0.0/8").is_err());
        assert!(ask("10.0.0.1", "X-Real-IP: 25.7.7.7\r\nX-Real-IP: 25.9.9.9\r\n", "10.0.0.0/8").is_err());
        assert!(ask("10.0.0.1", "X-Forwarded-For: 25.9.9.9, unknown\r\n", "10.0.0.0/8").is_err());
        // Nobody behind a proxy elsewhere is this machine.
        assert!(ask("10.0.0.1", "X-Real-IP: 127.0.0.1\r\n", "10.0.0.0/8").is_err());
        assert!(ask("10.0.0.1", "X-Real-IP: ::ffff:127.0.0.1\r\n", "10.0.0.0/8").is_err());
        assert!(ask("127.0.0.1", "X-Real-IP: 127.0.0.1\r\n", "127.0.0.0/8").is_ok());
    }
}
