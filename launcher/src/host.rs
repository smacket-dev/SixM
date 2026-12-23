//! Hosting a session: `tools/sixm/kit/Host-Server.ps1` in a window. Writes `server\revived-server.toml`
//! (the same keys) and runs `revived-server.exe --config <it>`, its output kept in `server\server-<time>.log`.

use std::io;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct HostSettings {
    /// The address to host on: this PC's Radmin VPN or Hamachi IPv4 (or 0.0.0.0 for every network).
    pub bind: String,
    pub port: u16,
    pub max_players: u8,
    pub motd: String,
    /// World sync: the first player's game supplies traffic and pedestrians for everyone.
    pub world_sync: bool,
    /// A139: the server list entry: name (48 characters), description (200), tags (up to 5, comma-separated).
    pub name: String,
    pub description: String,
    pub tags: String,
    /// A139: "local" (address / VPN), "private" (join code), "public" (listed). SixM v0.3: "private" and "public"
    /// register with the server directory set in Settings (docs/sixm/directory.md).
    pub lobby: String,
    /// B129: "off", "opt-in", "on" or "teams".
    pub pvp: String,
    /// The Splitscreen card: a second player on this PC plays too (two games), on a controller. Launcher only,
    /// not in the server's file; saved with presets.
    pub splitscreen: bool,
    pub split_layout: crate::split::Layout,
    /// Not saved: typed each time.
    #[serde(skip)]
    pub password: String,
}

impl Default for HostSettings {
    fn default() -> Self {
        Self {
            bind: String::new(),
            port: crate::join::DEFAULT_PORT,
            max_players: 16,
            motd: "SixM session".into(), // SixM: name
            world_sync: true,
            name: String::new(),
            description: String::new(),
            tags: String::new(),
            lobby: "local".into(),
            pvp: "on".into(),
            splitscreen: false,
            split_layout: crate::split::Layout::SideBySide,
            password: String::new(),
        }
    }
}

fn quoted(s: &str) -> String {
    // A TOML basic string; the server's motd and password are plain text.
    let mut out = String::from('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// What the server reads (`server/revived-server.example.toml` documents every key).
pub fn server_toml(s: &HostSettings) -> String {
    server_toml_with(s, "")
}

/// SixM v0.3: the server's config with the directory to register with (written only for public and private
/// lobbies; a local server never contacts one).
pub fn server_toml_with(s: &HostSettings, directory: &str) -> String {
    let mut t = server_toml_base(s);
    let d = directory.trim();
    if !d.is_empty() && matches!(s.lobby.as_str(), "public" | "private") {
        t += &format!("directory = {}\n", quoted(d));
    }
    t
}

/// SixM: what a full server of `players` asks of this PC's line (docs/sixm/CAPACITY.md, "What uplink each size needs").
pub fn upload_note(players: u8) -> String {
    let mbit = match players {
        0..=16 => 4,
        17..=32 => 9,
        33..=48 => 16,
        49..=64 => 25,
        65..=96 => 45,
        _ => 60,
    };
    format!("With all {players} in, this needs about {mbit} Mbit/s of upload. Measured with bots, not real players.")
}

fn server_toml_base(s: &HostSettings) -> String {
    format!(
        "# Written by the SixM Launcher {}\nport = {}\nbind = {}\npassword = {}\nmax_players = {}\nmotd = {}\nambient = {}\nname = {}\ndescription = {}\ntags = {}\nlobby = {}\npvp = {}\n", // SixM: name
        crate::VERSION,
        s.port,
        quoted(s.bind.trim()),
        quoted(&s.password),
        s.max_players.clamp(1, revived_proto::MAX_PLAYERS),
        quoted(&s.motd),
        s.world_sync,
        quoted(&revived_proto::info::clean(&s.name, revived_proto::info::MAX_SERVER_NAME)),
        quoted(&revived_proto::info::clean(&s.description, revived_proto::info::MAX_DESCRIPTION)),
        quoted(&tags(&s.tags).join(", ")),
        quoted(if ["local", "private", "public"].contains(&s.lobby.as_str()) { &s.lobby } else { "local" }),
        quoted(if ["off", "opt-in", "on", "teams"].contains(&s.pvp.as_str()) { &s.pvp } else { "on" }),
    )
}

/// The host's tags as the server keeps them: up to 5, 20 characters each, made up by the host.
pub fn tags(s: &str) -> Vec<String> {
    use revived_proto::info::{clean, MAX_TAG, MAX_TAGS};
    s.split(',').map(|t| clean(t, MAX_TAG)).filter(|t| !t.is_empty()).take(MAX_TAGS).collect()
}

/// A saved Host form (A139 "Save as preset"): everything but the password, which is never saved.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Preset {
    pub name: String,
    pub settings: HostSettings,
}

/// The built-in presets (P3.11): Sandbox, Free-roam PvP, Crime. Bind and port are left as the host has them.
pub fn builtin_presets(base: &HostSettings) -> Vec<Preset> {
    let p = |name: &str, desc: &str, tags: &str, pvp: &str, world: bool| Preset {
        name: name.into(),
        settings: HostSettings {
            name: if base.name.is_empty() { name.into() } else { base.name.clone() },
            description: desc.into(),
            tags: tags.into(),
            pvp: pvp.into(),
            world_sync: world,
            ..base.clone()
        },
    };
    vec![
        p("Sandbox", "Explore together. Nobody can hurt anyone.", "sandbox, chill", "off", true),
        p("Free-roam PvP", "Free roam; PvP is on, /passive to opt out.", "freeroam, pvp", "on", true),
        p("Crime", "Robberies and heists; PvP is your choice.", "crime, robbery", "opt-in", true),
    ]
}

/// What stops hosting.
pub fn check(s: &HostSettings, server_exe: Option<&Path>) -> Vec<String> {
    let mut v = Vec::new();
    match server_exe {
        Some(p) if p.is_file() => {}
        _ => v.push("sixm-server.exe not found: keep the launcher in the unzipped SixM folder (beside server\\).".into()), // SixM: name
    }
    if s.bind.trim().parse::<Ipv4Addr>().is_err() {
        v.push("Choose the address to host on (your Radmin VPN 26.x.x.x or Hamachi 25.x.x.x address).".into());
    }
    if s.port == 0 {
        v.push("The port is 1 to 65535 (SixM's is 7777).".into()); // SixM: name
    }
    v
}

/// Which VPN an address belongs to, by its range: Radmin VPN hands out 26.x.x.x, Hamachi 25.x.x.x.
pub fn vpn_of(ip: Ipv4Addr, adapter: &str) -> Option<&'static str> {
    let a = adapter.to_ascii_lowercase();
    if a.contains("radmin") || ip.octets()[0] == 26 {
        Some("Radmin VPN")
    } else if a.contains("hamachi") || ip.octets()[0] == 25 {
        Some("Hamachi")
    } else {
        None
    }
}

/// This PC's IPv4 addresses (no loopback), VPN ones first: (address, adapter, VPN name).
pub fn addresses() -> Vec<(Ipv4Addr, String, Option<&'static str>)> {
    let mut v: Vec<_> = if_addrs::get_if_addrs()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|i| match i.ip() {
            std::net::IpAddr::V4(ip) if !ip.is_loopback() && !ip.is_link_local() => {
                let vpn = vpn_of(ip, &i.name);
                Some((ip, i.name.clone(), vpn))
            }
            _ => None,
        })
        .collect();
    v.sort_by_key(|(ip, _, vpn)| (vpn.is_none(), *ip));
    v.dedup_by_key(|(ip, _, _)| *ip);
    v
}

/// A running server.
pub struct Server {
    child: std::process::Child,
    /// SixM v0.3: the server's console (`invite`, `quit`).
    stdin: Option<std::process::ChildStdin>,
    pub log: PathBuf,
    pub config: PathBuf,
}

impl Server {
    /// Writes the config beside the exe and starts it, its output going to a new log there. `directory`: the
    /// server directory for public and private lobbies ("" = none).
    pub fn start(exe: &Path, s: &HostSettings, directory: &str) -> io::Result<Server> {
        let dir = exe.parent().ok_or_else(|| io::Error::other("no folder"))?;
        let config = dir.join(crate::brand::SERVER_CONFIG); // SixM: name
        std::fs::write(&config, server_toml_with(s, directory))?;
        let log = dir.join(format!("server-{}.log", crate::join::stamp()));
        let out = std::fs::File::create(&log)?;
        let err = out.try_clone()?;
        let mut cmd = std::process::Command::new(exe);
        cmd.arg("--config").arg(&config).current_dir(dir).stdin(std::process::Stdio::piped()).stdout(out).stderr(err);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // no console window: the launcher shows the output
        }
        let mut child = cmd.spawn()?;
        let stdin = child.stdin.take();
        Ok(Server { child, stdin, log, config })
    }

    /// SixM v0.3: types a line into the server's console.
    pub fn command(&mut self, line: &str) -> io::Result<()> {
        use std::io::Write;
        let s = self.stdin.as_mut().ok_or_else(|| io::Error::other("no console"))?;
        s.write_all(format!("{line}\n").as_bytes())?;
        s.flush()
    }

    /// None while it runs; its exit code (or -1) once it stopped.
    pub fn exited(&mut self) -> Option<i32> {
        self.child.try_wait().ok().flatten().map(|s| s.code().unwrap_or(-1))
    }

    /// Asks the server to quit (it says goodbye to players and withdraws from the directory), then kills it if it
    /// hasn't stopped within 4 seconds.
    pub fn stop(&mut self) {
        if self.command("quit").is_ok() {
            let end = std::time::Instant::now() + std::time::Duration::from_secs(4);
            while std::time::Instant::now() < end {
                if self.exited().is_some() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if self.exited().is_none() {
            self.stop();
        }
    }
}

/// SixM v0.3: the join code and newest invitation in a server's log lines (`directory: registered ..., join code
/// X` and `directory: invitation Y ...`); a later withdrawal or revocation clears them.
pub fn codes_in_log(lines: &[String]) -> (Option<String>, Option<String>) {
    let (mut code, mut invite) = (None, None);
    for l in lines {
        let Some(m) = l.split_once("directory: ").map(|x| x.1) else { continue };
        if m.starts_with("registered") {
            code = m.rsplit(' ').next().map(str::to_string);
        } else if let Some(rest) = m.strip_prefix("invitation ") {
            match rest.split_once(' ') {
                Some((c, "revoked")) if invite.as_deref() == Some(c) => invite = None,
                Some((c, _)) if !c.ends_with(':') => invite = Some(c.to_string()),
                _ => {}
            }
        } else if m.starts_with("withdrawn") {
            (code, invite) = (None, None);
        }
    }
    (code, invite)
}

/// The last `n` lines of a log.
pub fn tail(path: &Path, n: usize) -> Vec<String> {
    let text = std::fs::read(path).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(n)..].iter().map(|s| s.to_string()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_big_server_is_written_as_asked_and_says_what_it_needs() {
        for (asked, written) in [(48, 48), (128, 128), (200, 128)] {
            let v: toml::Value = toml::from_str(&server_toml(&HostSettings { max_players: asked, ..Default::default() })).unwrap();
            assert_eq!(v["max_players"].as_integer(), Some(written));
        }
        assert!(upload_note(16).contains("4 Mbit/s") && upload_note(128).contains("60 Mbit/s"));
    }

    #[test]
    fn config_matches_host_server_ps1() {
        let s = HostSettings { bind: "26.5.6.7".into(), password: "a\"b\\c".into(), world_sync: false, ..Default::default() };
        let t = server_toml(&s);
        let v: toml::Value = toml::from_str(&t).unwrap();
        assert_eq!(v["port"].as_integer(), Some(7777));
        assert_eq!(v["bind"].as_str(), Some("26.5.6.7"));
        assert_eq!(v["password"].as_str(), Some("a\"b\\c"));
        assert_eq!(v["max_players"].as_integer(), Some(16));
        assert_eq!(v["ambient"].as_bool(), Some(false));
        assert_eq!(v["motd"].as_str(), Some("SixM session")); // SixM: name
        assert_eq!(v["lobby"].as_str(), Some("local"));
        assert_eq!(v["pvp"].as_str(), Some("on"));
        let s = HostSettings { tags: "a, ,b,c,d,e,f".into(), lobby: "weird".into(), ..Default::default() };
        let v: toml::Value = toml::from_str(&server_toml(&s)).unwrap();
        assert_eq!(v["tags"].as_str(), Some("a, b, c, d, e"));
        assert_eq!(v["lobby"].as_str(), Some("local"));
    }

    #[test]
    fn directory_goes_in_only_for_public_and_private() {
        let s = HostSettings::default();
        assert!(!server_toml_with(&s, "dir.example:7790").contains("directory"), "local never contacts one");
        let p = HostSettings { lobby: "private".into(), ..Default::default() };
        let v: toml::Value = toml::from_str(&server_toml_with(&p, " dir.example:7790 ")).unwrap();
        assert_eq!(v["directory"].as_str(), Some("dir.example:7790"));
        assert!(!server_toml_with(&p, "").contains("directory"));
    }

    #[test]
    fn codes_come_from_the_server_log() {
        let l = |s: &str| format!("[    1.000] {s}");
        let lines = vec![
            l("directory: registered with d:7790 (listed), join code ABCD-EFGH"),
            l("directory: invitation WXYZ-1234 for 60 min (revoke with `uninvite WXYZ-1234`)"),
        ];
        assert_eq!(codes_in_log(&lines), (Some("ABCD-EFGH".into()), Some("WXYZ-1234".into())));
        let mut more = lines.clone();
        more.push(l("directory: invitation WXYZ-1234 revoked"));
        assert_eq!(codes_in_log(&more).1, None);
        more.push(l("directory: invitation failed: offline"));
        assert_eq!(codes_in_log(&more).1, None);
        more.push(l("directory: withdrawn from d:7790"));
        assert_eq!(codes_in_log(&more), (None, None));
    }

    #[test]
    fn vpn_ranges() {
        assert_eq!(vpn_of("26.10.0.1".parse().unwrap(), "Ethernet 3"), Some("Radmin VPN"));
        assert_eq!(vpn_of("25.1.2.3".parse().unwrap(), "x"), Some("Hamachi"));
        assert_eq!(vpn_of("192.168.1.5".parse().unwrap(), "Wi-Fi"), None);
        assert_eq!(vpn_of("10.0.0.2".parse().unwrap(), "Radmin VPN"), Some("Radmin VPN"));
    }

    #[test]
    fn splitscreen_is_launcher_only() {
        let s = HostSettings { splitscreen: true, split_layout: crate::split::Layout::TopBottom, ..Default::default() };
        let t = server_toml(&s);
        assert!(!t.contains("split"));
        // Saved with a preset and read back; older presets without the fields load with it off.
        let p = Preset { name: "Couch".into(), settings: s.clone() };
        let back: Preset = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back.settings.split_layout, crate::split::Layout::TopBottom);
        assert!(back.settings.splitscreen);
        let old: HostSettings = serde_json::from_str(r#"{"name":"x"}"#).unwrap();
        assert!(!old.splitscreen);
    }

    #[test]
    fn checks() {
        assert_eq!(check(&HostSettings::default(), None).len(), 2);
        let t = tempfile::tempdir().unwrap();
        let exe = t.path().join("revived-server.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        let s = HostSettings { bind: "26.1.1.1".into(), ..Default::default() };
        assert!(check(&s, Some(&exe)).is_empty());
    }
}
