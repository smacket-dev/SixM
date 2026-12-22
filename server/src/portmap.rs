//! SixM: asks the home router to forward the game port while the server runs (`upnp = true`,
//! docs/sixm/hosting.md). UPnP IGD first (SSDP discovery, then the router's WANIPConnection or
//! WANPPPConnection service), then NAT-PMP (RFC 6886). Mappings are renewed while the server runs and removed when
//! it stops. Nothing here is required: when no router answers, the server says so once and runs as before.
//!
//! Written from the UPnP IGD and NAT-PMP specifications with std only (no third-party crate), so no licence beyond
//! SixM's own applies.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

/// The lease asked for. Renewed at half of it; a router that only takes permanent leases gets one, removed on stop.
pub const LEASE_S: u32 = 3600;
const DESCRIPTION: &str = "SixM server";
const NATPMP_PORT: u16 = 5351;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proto {
    Udp,
    Tcp,
}

impl Proto {
    fn upnp(self) -> &'static str {
        match self {
            Proto::Udp => "UDP",
            Proto::Tcp => "TCP",
        }
    }
    fn lower(self) -> &'static str {
        match self {
            Proto::Udp => "udp",
            Proto::Tcp => "tcp",
        }
    }
}

/// Where to look for routers. Real servers use [`Options::default`]; tests point these at fakes on loopback.
#[derive(Clone, Debug)]
pub struct Options {
    pub ssdp: SocketAddr,
    /// The NAT-PMP gateway; `None`: the router SSDP found, else the default gateway, else x.y.z.1 of our address.
    pub natpmp: Option<SocketAddr>,
    pub wait: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self { ssdp: SocketAddr::from(([239, 255, 255, 250], 1900)), natpmp: None, wait: Duration::from_millis(2500) }
    }
}

/// How a mapping was made, to renew and remove it the same way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Method {
    Upnp { control: String, service: String, lease_s: u32 },
    NatPmp { gateway: SocketAddr },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mapping {
    pub proto: Proto,
    pub internal: SocketAddrV4,
    pub external_port: u16,
    pub external_ip: Option<Ipv4Addr>,
    pub method: Method,
}

impl Mapping {
    pub fn describe(&self) -> String {
        let how = match &self.method {
            Method::Upnp { .. } => "UPnP",
            Method::NatPmp { .. } => "NAT-PMP",
        };
        let ext = self.external_ip.map_or(format!("port {}", self.external_port), |ip| format!("{ip}:{}", self.external_port));
        format!("router forwards {} {ext} to {} ({how})", self.proto.lower(), self.internal)
    }
}

// --- HTTP and XML, just enough for a router ---

fn split_url(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("http://")?;
    let (host, path) = rest.split_once('/').map_or((rest, "/".to_string()), |(h, p)| (h, format!("/{p}")));
    Some((host.to_string(), path))
}

fn http(url: &str, method: &str, headers: &[(&str, &str)], body: &str) -> Result<(u16, String), String> {
    let (host, path) = split_url(url).ok_or_else(|| format!("not an http:// address: {url}"))?;
    let addr = host.to_socket_addrs().map_err(|e| format!("{host}: {e}"))?.next().ok_or(format!("{host}: no address"))?;
    let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(3)).map_err(|e| format!("{host}: {e}"))?;
    s.set_read_timeout(Some(Duration::from_secs(5))).ok();
    s.set_write_timeout(Some(Duration::from_secs(5))).ok();
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nContent-Length: {}\r\n", body.len());
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    req.push_str("\r\n");
    req.push_str(body);
    s.write_all(req.as_bytes()).map_err(|e| format!("{host}: {e}"))?;
    // Routers' answers are small: cap what we read so a broken one can't fill memory, and give the whole answer
    // one deadline so a router trickling bytes can't hold the thread.
    let mut raw = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut buf = [0u8; 4096];
    while raw.len() < 256 * 1024 {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            break;
        }
        s.set_read_timeout(Some(left)).ok();
        match s.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => raw.extend_from_slice(&buf[..n]),
        }
    }
    let text = String::from_utf8_lossy(&raw).into_owned();
    let (head, body) = text.split_once("\r\n\r\n").ok_or(format!("{host}: no HTTP answer"))?;
    let status = head.split_whitespace().nth(1).and_then(|c| c.parse().ok()).ok_or(format!("{host}: no HTTP status"))?;
    let body = if head.to_ascii_lowercase().contains("transfer-encoding: chunked") { dechunk(body) } else { body.to_string() };
    Ok((status, body))
}

fn dechunk(mut s: &str) -> String {
    let mut out = String::new();
    while let Some((size, rest)) = s.split_once("\r\n") {
        let Ok(n) = usize::from_str_radix(size.split(';').next().unwrap_or("").trim(), 16) else { break };
        // `get`, not slicing: a router's bytes need not fall on character boundaries.
        let (Some(chunk), Some(after)) = (rest.get(..n), rest.get(n..)) else { break };
        if n == 0 {
            break;
        }
        out.push_str(chunk);
        s = after.strip_prefix("\r\n").unwrap_or(after);
    }
    out
}

/// The text of the first `<tag>` (any namespace prefix) in `xml`.
fn tag<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    let mut at = 0;
    while let Some(i) = xml[at..].find('<') {
        let start = at + i + 1;
        let end = start + xml[start..].find('>')?;
        let open = &xml[start..end];
        let bare = open.rsplit(':').next().unwrap_or(open);
        if !open.starts_with('/') && bare.split_whitespace().next() == Some(name) {
            let body_start = end + 1;
            let close = xml[body_start..].find("</")?;
            return Some(xml[body_start..body_start + close].trim());
        }
        at = end;
    }
    None
}

/// The router's WAN connection service in a device description: (service type, absolute control URL).
fn wan_service(xml: &str, location: &str) -> Option<(String, String)> {
    let (loc_host, _) = split_url(location).unwrap_or_default();
    // A URLBase elsewhere than the router that answered is ignored, like an off-router control URL.
    let base = tag(xml, "URLBase")
        .filter(|b| split_url(b).is_some_and(|(h, _)| h == loc_host))
        .map(str::to_string)
        .unwrap_or_else(|| format!("http://{loc_host}"));
    for kind in ["WANIPConnection", "WANPPPConnection"] {
        for block in xml.split("<service>").skip(1) {
            let Some(st) = tag(block, "serviceType") else { continue };
            if st.contains(kind) {
                let Some(ctl) = tag(block, "controlURL") else { continue };
                let url = if ctl.starts_with("http://") {
                    // An absolute control URL must stay on the router that described it.
                    if split_url(ctl).map(|(h, _)| h) != split_url(location).map(|(h, _)| h) {
                        continue;
                    }
                    ctl.to_string()
                } else {
                    format!("{}/{}", base.trim_end_matches('/'), ctl.trim_start_matches('/'))
                };
                return Some((st.to_string(), url));
            }
        }
    }
    None
}

fn soap(control: &str, service: &str, action: &str, args: &[(&str, String)]) -> Result<String, String> {
    let mut inner = String::new();
    for (k, v) in args {
        inner.push_str(&format!("<{k}>{v}</{k}>"));
    }
    let body = format!(
        "<?xml version=\"1.0\"?><s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" \
         s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:{action} xmlns:u=\"{service}\">{inner}</u:{action}></s:Body></s:Envelope>"
    );
    let action_header = format!("\"{service}#{action}\"");
    let (status, answer) = http(control, "POST", &[("Content-Type", "text/xml; charset=\"utf-8\""), ("SOAPAction", &action_header)], &body)?;
    if status == 200 {
        return Ok(answer);
    }
    let code = tag(&answer, "errorCode").unwrap_or("?");
    let text = tag(&answer, "errorDescription").unwrap_or("");
    Err(format!("{action} failed: UPnP error {code} {text}").trim().to_string())
}

// --- discovery ---

/// The routers that answer SSDP: their description URLs, and the address each answered from.
fn ssdp(opts: &Options) -> Vec<(String, IpAddr)> {
    let Ok(s) = UdpSocket::bind("0.0.0.0:0") else { return Vec::new() };
    let _ = s.set_read_timeout(Some(Duration::from_millis(200)));
    let _ = s.set_multicast_ttl_v4(2);
    for st in ["urn:schemas-upnp-org:device:InternetGatewayDevice:1", "urn:schemas-upnp-org:device:InternetGatewayDevice:2", "urn:schemas-upnp-org:service:WANIPConnection:1"] {
        let msg = format!("M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\nST: {st}\r\n\r\n");
        let _ = s.send_to(msg.as_bytes(), opts.ssdp);
    }
    let until = Instant::now() + opts.wait;
    let mut found: Vec<(String, IpAddr)> = Vec::new();
    let mut buf = [0u8; 2048];
    while Instant::now() < until {
        if let Ok((n, from)) = s.recv_from(&mut buf) {
            let text = String::from_utf8_lossy(&buf[..n]);
            for line in text.lines() {
                if let Some((k, v)) = line.split_once(':') {
                    if k.trim().eq_ignore_ascii_case("location") {
                        let loc = v.trim().to_string();
                        // Only a description on the device that answered, so another host can't aim us elsewhere.
                        let same_host = split_url(&loc).and_then(|(h, _)| h.rsplit_once(':').map(|(ip, _)| ip.to_string()).or(Some(h)))
                            .is_some_and(|ip| ip.parse::<IpAddr>().ok() == Some(from.ip()));
                        if same_host && !found.iter().any(|(l, _)| *l == loc) {
                            found.push((loc, from.ip()));
                        }
                    }
                }
            }
            if !found.is_empty() {
                // One router is the usual case; give a second a moment to answer, then stop.
                let _ = s.set_read_timeout(Some(Duration::from_millis(100)));
            }
        } else if !found.is_empty() {
            break;
        }
    }
    found
}

/// Our address on the network that reaches `toward` (no packet is sent).
fn local_ip_toward(toward: IpAddr) -> Option<Ipv4Addr> {
    let s = UdpSocket::bind("0.0.0.0:0").ok()?;
    s.connect(SocketAddr::new(toward, 9)).ok()?;
    match s.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

/// The default gateway from the routing table, where the OS shows it simply (Linux).
fn default_gateway() -> Option<Ipv4Addr> {
    let table = std::fs::read_to_string("/proc/net/route").ok()?;
    table.lines().skip(1).find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.get(1) == Some(&"00000000")).then(|| u32::from_str_radix(f.get(2)?, 16).ok().map(|g| Ipv4Addr::from(g.to_le_bytes()))).flatten()
    })
}

// --- UPnP ---

struct Igd {
    control: String,
    service: String,
    local: Ipv4Addr,
}

fn find_igd(opts: &Options) -> Result<Igd, String> {
    let found = ssdp(opts);
    if found.is_empty() {
        return Err("no UPnP router answered (UPnP may be off in the router's settings)".into());
    }
    let mut last = String::new();
    for (loc, from) in found {
        match http(&loc, "GET", &[], "") {
            Ok((200, xml)) => match wan_service(&xml, &loc) {
                Some((service, control)) => {
                    let local = local_ip_toward(from).ok_or("can't tell this PC's address on the router's network")?;
                    return Ok(Igd { control, service, local });
                }
                None => last = format!("{loc} has no WAN connection service"),
            },
            Ok((s, _)) => last = format!("{loc} answered HTTP {s}"),
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn upnp_add(igd: &Igd, proto: Proto, port: u16, lease_s: u32) -> Result<(), String> {
    let args = |lease: u32| {
        vec![
            ("NewRemoteHost", String::new()),
            ("NewExternalPort", port.to_string()),
            ("NewProtocol", proto.upnp().into()),
            ("NewInternalPort", port.to_string()),
            ("NewInternalClient", igd.local.to_string()),
            ("NewEnabled", "1".into()),
            ("NewPortMappingDescription", DESCRIPTION.into()),
            ("NewLeaseDuration", lease.to_string()),
        ]
    };
    soap(&igd.control, &igd.service, "AddPortMapping", &args(lease_s)).map(|_| ())
}

fn upnp_map(igd: &Igd, proto: Proto, port: u16) -> Result<Mapping, String> {
    let lease_s = match upnp_add(igd, proto, port, LEASE_S) {
        Ok(()) => LEASE_S,
        // 725 OnlyPermanentLeasesSupported: take a permanent one and remove it on stop.
        Err(e) if e.contains("error 725") => upnp_add(igd, proto, port, 0).map(|_| 0)?,
        Err(e) if e.contains("error 718") => {
            return Err(format!("{} {port} is already forwarded to another device on the router (UPnP error 718)", proto.lower()))
        }
        Err(e) => return Err(e),
    };
    let external_ip = soap(&igd.control, &igd.service, "GetExternalIPAddress", &[])
        .ok()
        .and_then(|a| tag(&a, "NewExternalIPAddress").and_then(|ip| ip.parse().ok()));
    Ok(Mapping {
        proto,
        internal: SocketAddrV4::new(igd.local, port),
        external_port: port,
        external_ip,
        method: Method::Upnp { control: igd.control.clone(), service: igd.service.clone(), lease_s },
    })
}

// --- NAT-PMP (RFC 6886) ---

fn natpmp_call(gateway: SocketAddr, req: &[u8], want_len: usize) -> Result<Vec<u8>, String> {
    let s = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    // The RFC's retry schedule, shortened: 250 ms doubling, four tries.
    let mut wait = Duration::from_millis(250);
    let mut buf = [0u8; 64];
    for _ in 0..4 {
        s.send_to(req, gateway).map_err(|e| e.to_string())?;
        let _ = s.set_read_timeout(Some(wait));
        let until = Instant::now() + wait;
        while Instant::now() < until {
            match s.recv_from(&mut buf) {
                Ok((n, from)) if from.ip() == gateway.ip() && n >= want_len && buf[1] == req[1] + 128 => {
                    let result = u16::from_be_bytes([buf[2], buf[3]]);
                    if result != 0 {
                        return Err(format!("NAT-PMP result code {result}"));
                    }
                    return Ok(buf[..n].to_vec());
                }
                Ok(_) => continue,
                Err(_) => break,
            }
        }
        wait *= 2;
    }
    Err(format!("no NAT-PMP answer from {}", gateway.ip()))
}

fn natpmp_request(proto: Proto, port: u16, lifetime: u32) -> Vec<u8> {
    let op = if proto == Proto::Udp { 1 } else { 2 };
    let mut r = vec![0, op, 0, 0];
    r.extend_from_slice(&port.to_be_bytes());
    // A removal (lifetime 0) suggests external port 0 (RFC 6886 section 3.4).
    r.extend_from_slice(&if lifetime == 0 { 0u16 } else { port }.to_be_bytes());
    r.extend_from_slice(&lifetime.to_be_bytes());
    r
}

fn natpmp_map(gateway: SocketAddr, proto: Proto, port: u16) -> Result<Mapping, String> {
    let a = natpmp_call(gateway, &natpmp_request(proto, port, LEASE_S), 16)?;
    let external_port = u16::from_be_bytes([a[10], a[11]]);
    let external_ip = natpmp_call(gateway, &[0, 0], 12).ok().map(|b| Ipv4Addr::new(b[8], b[9], b[10], b[11]));
    let local = local_ip_toward(gateway.ip()).unwrap_or(Ipv4Addr::UNSPECIFIED);
    Ok(Mapping { proto, internal: SocketAddrV4::new(local, port), external_port, external_ip, method: Method::NatPmp { gateway } })
}

fn natpmp_gateway(opts: &Options, hint: Option<IpAddr>) -> Option<SocketAddr> {
    if let Some(g) = opts.natpmp {
        return Some(g);
    }
    let ip = hint.and_then(|h| match h {
        IpAddr::V4(v) => Some(v),
        _ => None,
    });
    let ip = ip.or_else(default_gateway).or_else(|| {
        let me = local_ip_toward(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)))?;
        let o = me.octets();
        Some(Ipv4Addr::new(o[0], o[1], o[2], 1))
    })?;
    Some(SocketAddr::new(IpAddr::V4(ip), NATPMP_PORT))
}

/// Maps `port` for each protocol: UPnP first, then NAT-PMP. Errors say why each way failed.
pub fn map_all(opts: &Options, port: u16, protos: &[Proto]) -> Result<Vec<Mapping>, String> {
    let upnp_err = match find_igd(opts) {
        Ok(igd) => {
            let mut out = Vec::new();
            let mut err = None;
            for p in protos {
                match upnp_map(&igd, *p, port) {
                    Ok(m) => out.push(m),
                    Err(e) => err = Some(e),
                }
            }
            match err {
                None => return Ok(out),
                // Keep what worked; the worker says what didn't ([`unmapped`]).
                Some(_) if !out.is_empty() => return Ok(out),
                Some(e) => e,
            }
        }
        Err(e) => e,
    };
    let Some(gw) = natpmp_gateway(opts, None) else { return Err(format!("UPnP: {upnp_err}; NAT-PMP: no gateway known")) };
    let mut out = Vec::new();
    for p in protos {
        match natpmp_map(gw, *p, port) {
            Ok(m) => out.push(m),
            Err(e) => return Err(format!("UPnP: {upnp_err}; NAT-PMP: {e}")),
        }
    }
    Ok(out)
}

/// Renews a mapping (same call as making it).
fn renew(m: &Mapping) -> Result<(), String> {
    match &m.method {
        Method::Upnp { control, service, lease_s } => {
            let igd = Igd { control: control.clone(), service: service.clone(), local: *m.internal.ip() };
            upnp_add(&igd, m.proto, m.internal.port(), *lease_s)
        }
        Method::NatPmp { gateway } => natpmp_call(*gateway, &natpmp_request(m.proto, m.internal.port(), LEASE_S), 16).map(|_| ()),
    }
}

/// Removes a mapping.
pub fn remove(m: &Mapping) -> Result<(), String> {
    match &m.method {
        Method::Upnp { control, service, .. } => soap(
            control,
            service,
            "DeletePortMapping",
            &[("NewRemoteHost", String::new()), ("NewExternalPort", m.external_port.to_string()), ("NewProtocol", m.proto.upnp().into())],
        )
        .map(|_| ()),
        Method::NatPmp { gateway } => natpmp_call(*gateway, &natpmp_request(m.proto, m.internal.port(), 0), 16).map(|_| ()),
    }
}

/// The background worker: maps on start, renews at half the lease, removes on [`PortMapper::stop`].
pub struct PortMapper {
    stop: Sender<Sender<()>>,
    pub log: Receiver<String>,
}

impl PortMapper {
    pub fn start(opts: Options, port: u16, protos: Vec<Proto>) -> Self {
        let (stop, stop_rx) = mpsc::channel::<Sender<()>>();
        let (tx, log) = mpsc::channel();
        std::thread::Builder::new()
            .name("upnp".into())
            .spawn(move || worker(&opts, port, &protos, &stop_rx, &tx))
            .expect("spawn upnp thread");
        Self { stop, log }
    }

    /// Removes the mappings, waiting at most `wait`.
    pub fn stop(self, wait: Duration) -> Vec<String> {
        let (done, finished) = mpsc::channel();
        if self.stop.send(done).is_ok() {
            let _ = finished.recv_timeout(wait);
        }
        self.log.try_iter().collect()
    }
}

fn worker(opts: &Options, port: u16, protos: &[Proto], stop: &Receiver<Sender<()>>, log: &Sender<String>) {
    let say = |m: String| {
        let _ = log.send(format!("upnp: {m}"));
    };
    let mappings = match map_all(opts, port, protos) {
        Ok(ms) => {
            for m in &ms {
                say(m.describe());
            }
            for p in protos.iter().filter(|p| !ms.iter().any(|m| m.proto == **p)) {
                say(format!("the router refused to forward {} {port}; forward it by hand if players need it", p.lower()));
            }
            if let Some(ip) = ms.iter().find_map(|m| m.external_ip.filter(|_| m.proto == Proto::Udp)) {
                let p = ms.iter().find(|m| m.proto == Proto::Udp).map_or(port, |m| m.external_port);
                if ip.is_private() || (ip.octets()[0] == 100 && ip.octets()[1] & 0xc0 == 64) {
                    say(format!(
                        "the router's own address {ip} is private: it sits behind another router or the provider's NAT, so players outside still can't reach you directly; use a relay"
                    ));
                } else {
                    say(format!("players outside your network can join at {ip}:{p}"));
                }
            }
            ms
        }
        Err(e) => {
            say(format!("couldn't open the port automatically ({e}). Forward {} {port} on your router, or use a relay", protos.iter().map(|p| p.lower()).collect::<Vec<_>>().join(" and ")));
            Vec::new()
        }
    };
    let renew_every = Duration::from_secs(u64::from(LEASE_S) / 2);
    loop {
        match stop.recv_timeout(renew_every) {
            Ok(done) => {
                for m in &mappings {
                    match remove(m) {
                        Ok(()) => say(format!("removed the {} {} forward", m.proto.lower(), m.external_port)),
                        Err(e) => say(format!("couldn't remove the {} {} forward ({e}); it lapses on its own", m.proto.lower(), m.external_port)),
                    }
                }
                let _ = done.send(());
                return;
            }
            Err(RecvTimeoutError::Timeout) => {
                for m in &mappings {
                    if let Err(e) = renew(m) {
                        say(format!("renewing the {} {} forward failed ({e}); trying again later", m.proto.lower(), m.external_port));
                    }
                }
            }
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[test]
    fn description_parsing_finds_the_wan_service() {
        let xml = r#"<root><URLBase>http://192.168.1.1:5000/</URLBase><device><serviceList>
            <service><serviceType>urn:schemas-upnp-org:service:Layer3Forwarding:1</serviceType><controlURL>/l3f</controlURL></service>
            <service><serviceType>urn:schemas-upnp-org:service:WANPPPConnection:1</serviceType><controlURL>/ppp</controlURL></service>
            <service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType><controlURL>ctl/IPConn</controlURL></service>
            </serviceList></device></root>"#;
        assert_eq!(
            wan_service(xml, "http://192.168.1.1:5000/desc.xml"),
            Some(("urn:schemas-upnp-org:service:WANIPConnection:1".into(), "http://192.168.1.1:5000/ctl/IPConn".into()))
        );
        let no_base = xml.replace("<URLBase>http://192.168.1.1:5000/</URLBase>", "");
        assert_eq!(wan_service(&no_base, "http://10.0.0.1:1900/d.xml").unwrap().1, "http://10.0.0.1:1900/ctl/IPConn");
        assert_eq!(tag("<s:Body><u:X><NewExternalIPAddress>25.1.2.3</NewExternalIPAddress></u:X>", "NewExternalIPAddress"), Some("25.1.2.3"));
        assert_eq!(dechunk("5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n"), "hello world");
        // A size that lands inside a character, or runs past the end, stops cleanly instead of panicking.
        assert_eq!(dechunk("1\r\né\r\n0\r\n\r\n"), "");
        assert_eq!(dechunk("ff\r\nshort"), "");
        let evil = xml.replace("ctl/IPConn", "http://25.6.6.6/steal");
        assert_eq!(wan_service(&evil, "http://192.168.1.1:5000/desc.xml").unwrap().1, "http://192.168.1.1:5000/ppp", "an off-router control URL is skipped");
        let elsewhere = xml.replace("http://192.168.1.1:5000/", "http://25.6.6.6/");
        assert_eq!(wan_service(&elsewhere, "http://192.168.1.1:5000/desc.xml").unwrap().1, "http://192.168.1.1:5000/ctl/IPConn", "an off-router URLBase is ignored");
    }

    /// A UPnP router on loopback: answers SSDP, serves its description, and takes SOAP actions.
    fn fake_igd(permanent_only: bool) -> (SocketAddr, Arc<Mutex<Vec<String>>>) {
        let http = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = http.local_addr().unwrap().port();
        let ssdp = UdpSocket::bind("127.0.0.1:0").unwrap();
        let ssdp_at = ssdp.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut buf = [0u8; 1024];
            while let Ok((n, from)) = ssdp.recv_from(&mut buf) {
                if String::from_utf8_lossy(&buf[..n]).starts_with("M-SEARCH") {
                    let a = format!("HTTP/1.1 200 OK\r\nST: x\r\nLOCATION: http://127.0.0.1:{port}/desc.xml\r\n\r\n");
                    let _ = ssdp.send_to(a.as_bytes(), from);
                }
            }
        });
        let actions = Arc::new(Mutex::new(Vec::new()));
        let seen = actions.clone();
        std::thread::spawn(move || {
            for s in http.incoming() {
                let mut s = s.unwrap();
                s.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
                let mut req = Vec::new();
                let mut buf = [0u8; 4096];
                while let Ok(n) = s.read(&mut buf) {
                    if n == 0 {
                        break;
                    }
                    req.extend_from_slice(&buf[..n]);
                    let t = String::from_utf8_lossy(&req);
                    if let Some((h, b)) = t.split_once("\r\n\r\n") {
                        let len = h.lines().find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0))).unwrap_or(0);
                        if b.len() >= len {
                            break;
                        }
                    }
                }
                let t = String::from_utf8_lossy(&req).into_owned();
                let (status, body) = if t.starts_with("GET /desc.xml") {
                    (200, "<root><device><serviceList><service><serviceType>urn:schemas-upnp-org:service:WANIPConnection:1</serviceType><controlURL>/ctl</controlURL></service></serviceList></device></root>".to_string())
                } else {
                    let action = ["AddPortMapping", "GetExternalIPAddress", "DeletePortMapping"].into_iter().find(|a| t.contains(&format!("#{a}"))).unwrap_or("?");
                    let lease = tag(&t, "NewLeaseDuration").unwrap_or("").to_string();
                    let proto = tag(&t, "NewProtocol").unwrap_or("").to_string();
                    seen.lock().unwrap().push(format!("{action} {proto} {lease}").trim().to_string());
                    if action == "AddPortMapping" && permanent_only && lease != "0" {
                        (500, "<s:Envelope><s:Body><s:Fault><detail><UPnPError><errorCode>725</errorCode><errorDescription>OnlyPermanentLeasesSupported</errorDescription></UPnPError></detail></s:Fault></s:Body></s:Envelope>".into())
                    } else if action == "GetExternalIPAddress" {
                        (200, "<s:Envelope><s:Body><u:R><NewExternalIPAddress>25.1.2.3</NewExternalIPAddress></u:R></s:Body></s:Envelope>".into())
                    } else {
                        (200, "<s:Envelope><s:Body/></s:Envelope>".into())
                    }
                };
                let _ = s.write_all(format!("HTTP/1.1 {status} X\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes());
            }
        });
        (ssdp_at, actions)
    }

    fn quick(ssdp: SocketAddr, natpmp: Option<SocketAddr>) -> Options {
        Options { ssdp, natpmp, wait: Duration::from_millis(800) }
    }

    #[test]
    fn upnp_maps_udp_and_tcp_and_removes_them_on_stop() {
        let (ssdp, actions) = fake_igd(false);
        let ms = map_all(&quick(ssdp, None), 7777, &[Proto::Udp, Proto::Tcp]).unwrap();
        assert_eq!(ms.len(), 2);
        assert_eq!(ms[0].external_ip, Some(Ipv4Addr::new(25, 1, 2, 3)));
        assert_eq!(ms[0].describe(), "router forwards udp 25.1.2.3:7777 to 127.0.0.1:7777 (UPnP)");
        for m in &ms {
            remove(m).unwrap();
        }
        let a = actions.lock().unwrap().clone();
        assert_eq!(a, ["AddPortMapping UDP 3600", "GetExternalIPAddress", "AddPortMapping TCP 3600", "GetExternalIPAddress", "DeletePortMapping UDP", "DeletePortMapping TCP"]);
    }

    #[test]
    fn a_router_that_only_takes_permanent_leases_gets_one() {
        let (ssdp, actions) = fake_igd(true);
        let ms = map_all(&quick(ssdp, None), 7777, &[Proto::Udp]).unwrap();
        assert!(matches!(ms[0].method, Method::Upnp { lease_s: 0, .. }));
        assert_eq!(actions.lock().unwrap()[..2], ["AddPortMapping UDP 3600", "AddPortMapping UDP 0"]);
    }

    /// A NAT-PMP gateway on loopback that maps every port to `external`.
    fn fake_natpmp(external: u16) -> (SocketAddr, Arc<Mutex<Vec<Vec<u8>>>>) {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        let at = s.local_addr().unwrap();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 64];
            while let Ok((n, from)) = s.recv_from(&mut buf) {
                log.lock().unwrap().push(buf[..n].to_vec());
                let op = buf[1];
                let mut a = vec![0, op + 128, 0, 0, 0, 0, 0, 1];
                if op == 0 {
                    a.extend_from_slice(&[25, 1, 2, 3]);
                } else {
                    a.extend_from_slice(&buf[4..6]);
                    a.extend_from_slice(&external.to_be_bytes());
                    a.extend_from_slice(&buf[8..12]);
                }
                let _ = s.send_to(&a, from);
            }
        });
        (at, seen)
    }

    #[test]
    fn nat_pmp_is_the_fallback_and_reports_the_port_it_got() {
        let nobody = UdpSocket::bind("127.0.0.1:0").unwrap(); // SSDP goes unanswered
        let (gw, seen) = fake_natpmp(40000);
        let ms = map_all(&quick(nobody.local_addr().unwrap(), Some(gw)), 7777, &[Proto::Udp]).unwrap();
        assert_eq!((ms[0].external_port, ms[0].external_ip), (40000, Some(Ipv4Addr::new(25, 1, 2, 3))));
        remove(&ms[0]).unwrap();
        let s = seen.lock().unwrap();
        assert_eq!(s[0], natpmp_request(Proto::Udp, 7777, LEASE_S));
        assert_eq!(s.last().unwrap(), &natpmp_request(Proto::Udp, 7777, 0), "removal is a zero lifetime");
        assert_eq!(&s.last().unwrap()[6..8], &[0, 0], "and suggests external port 0");
    }

    #[test]
    fn when_nothing_answers_the_reason_names_both_ways() {
        let nobody = UdpSocket::bind("127.0.0.1:0").unwrap();
        let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
        let e = map_all(&Options { wait: Duration::from_millis(300), ..quick(nobody.local_addr().unwrap(), Some(silent.local_addr().unwrap())) }, 7777, &[Proto::Udp]).unwrap_err();
        assert!(e.contains("UPnP: no UPnP router answered") && e.contains("NAT-PMP: no NAT-PMP answer"), "{e}");
    }

    #[test]
    fn the_worker_logs_and_cleans_up() {
        let (ssdp, actions) = fake_igd(false);
        let pm = PortMapper::start(quick(ssdp, None), 7777, vec![Proto::Udp]);
        let first = pm.log.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(first.starts_with("upnp: router forwards udp 25.1.2.3:7777"), "{first}");
        let next = pm.log.recv_timeout(Duration::from_secs(1)).unwrap();
        assert_eq!(next, "upnp: players outside your network can join at 25.1.2.3:7777");
        let rest = pm.stop(Duration::from_secs(5));
        assert_eq!(rest, ["upnp: removed the udp 7777 forward"]);
        assert!(actions.lock().unwrap().contains(&"DeletePortMapping UDP".to_string()));
    }
}
