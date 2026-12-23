//! Hosting a session: `tools/sixm/kit/Host-Server.ps1` in a window. Changes its own keys in `server\sixm-server.toml`
//! and runs `sixm-server.exe --config <it>`, its output kept in `server\server-<time>.log`.
//!
//! SixM v0.6: the dashboard's Setup page changes the same file, so the launcher keeps every line it doesn't own
//! ([`merge`]) and takes changes to the ones it does back into its form ([`adopt`]).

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
    /// SixM v0.6: run the web dashboard, with the setup wizard, on this PC (docs/sixm/dashboard.md).
    pub dashboard: bool,
    /// Only in the server's own file, not in the launcher's settings or presets.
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
            dashboard: false,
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

/// SixM v0.6: where the launcher turns the dashboard on, as `sixm-server --setup` does.
pub const DASHBOARD_PORT: u16 = 40120;

/// SixM v0.6: the server's file `old` with the launcher's settings in it. Every other line stays: the setup wizard's,
/// the host's own and comments.
pub fn merge(old: &str, s: &HostSettings, directory: &str) -> String {
    let new = server_toml_with(s, directory);
    let mut t = if old.trim().is_empty() { new.lines().next().map(|l| format!("{l}\n")).unwrap_or_default() } else { old.to_string() };
    for l in new.lines() {
        if let Some((key, at)) = sixm_config::setting(l) {
            t = sixm_config::set(&t, key, &l[at]);
        }
    }
    // A local server never contacts a directory.
    if sixm_config::get(&new, "directory").is_none() && sixm_config::raw(&t, "directory").is_some() {
        t = sixm_config::set(&t, "directory", "\"\"");
    }
    let port = dashboard_port(&t);
    if s.dashboard && port == 0 {
        t = sixm_config::set(&t, "dashboard_port", &DASHBOARD_PORT.to_string());
    } else if !s.dashboard && port != 0 {
        t = sixm_config::set(&t, "dashboard_port", "0");
    }
    t
}

/// The dashboard's port in a server's file (0: off).
pub fn dashboard_port(text: &str) -> u16 {
    sixm_config::get(text, "dashboard_port").and_then(|v| v.parse().ok()).unwrap_or(0)
}

/// SixM v0.6: takes the launcher's settings from the server's file, after the dashboard may have changed them. What
/// the file doesn't say stays. Returns the directory it names, if any.
pub fn adopt(s: &mut HostSettings, text: &str) -> Option<String> {
    let get = |k: &str| sixm_config::get(text, k);
    for (key, to) in [
        ("bind", &mut s.bind),
        ("motd", &mut s.motd),
        ("name", &mut s.name),
        ("description", &mut s.description),
        ("tags", &mut s.tags),
        ("password", &mut s.password),
        ("lobby", &mut s.lobby),
        ("pvp", &mut s.pvp),
    ] {
        if let Some(v) = get(key) {
            *to = v;
        }
    }
    if let Some(p) = get("port").and_then(|v| v.parse().ok()) {
        s.port = p;
    }
    if let Some(n) = get("max_players").and_then(|v| v.parse().ok()) {
        s.max_players = n;
    }
    if let Some(a) = get("ambient").and_then(|v| v.parse().ok()) {
        s.world_sync = a;
    }
    s.dashboard = dashboard_port(text) != 0;
    get("directory").filter(|d| !d.is_empty())
}

/// SixM v0.6: the server's file beside `exe`, if it is there.
pub fn read_config(exe: &Path) -> Option<String> {
    std::fs::read_to_string(exe.parent()?.join(crate::brand::SERVER_CONFIG)).ok()
}

/// SixM v0.6: names a version of the server's file.
pub fn fingerprint(text: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// SixM v0.6: the newest setup PIN in a server's log lines, until the host account is made with it.
pub fn setup_pin(lines: &[String]) -> Option<String> {
    let rest = lines.iter().rev().find_map(|l| l.split_once("dashboard: setup PIN ").map(|x| x.1))?;
    let pin: String = rest.chars().take_while(char::is_ascii_digit).collect();
    (!pin.is_empty()).then_some(pin)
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
    /// SixM v0.6: its dashboard's port on this PC (0: off).
    pub dashboard: u16,
    exe: PathBuf,
}

/// SixM v0.6: the server's exit code for a restart it planned (docs/sixm/monitoring.md).
pub const RESTART: i32 = 3;

/// Replaces the file in one step, so a crash never leaves half a config.
fn write(path: &Path, text: &str) -> io::Result<()> {
    let tmp = path.with_extension("toml.new");
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, path)
}

impl Server {
    /// Writes the config beside the exe and starts it, its output going to a new log there. `directory`: the
    /// server directory for public and private lobbies ("" = none).
    pub fn start(exe: &Path, s: &HostSettings, directory: &str) -> io::Result<Server> {
        let config = exe.with_file_name(crate::brand::SERVER_CONFIG); // SixM: name
        let old = match std::fs::read_to_string(&config) {
            Ok(t) => t,
            Err(e) if e.kind() == io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e), // unreadable: not ours to replace
        };
        let new = merge(&old, s, directory);
        if new != old {
            write(&config, &new)?;
        }
        Self::run(exe, config)
    }

    /// SixM v0.6: the server for a split screen game. It has a file of its own, so the host's stays as it is.
    pub fn start_split(exe: &Path, s: &HostSettings) -> io::Result<Server> {
        let config = exe.with_file_name(crate::brand::SPLIT_CONFIG);
        write(&config, &server_toml(s))?;
        Self::run(exe, config)
    }

    /// SixM v0.6: starts it again after a planned restart, with its file as it is now.
    pub fn again(&self) -> io::Result<Server> {
        Self::run(&self.exe, self.config.clone())
    }

    fn run(exe: &Path, config: PathBuf) -> io::Result<Server> {
        let dir = exe.parent().ok_or_else(|| io::Error::other("no folder"))?;
        let dashboard = std::fs::read_to_string(&config).map_or(0, |t| dashboard_port(&t));
        let stamp = crate::join::stamp();
        let log = (1..).map(|n| dir.join(if n == 1 { format!("server-{stamp}.log") } else { format!("server-{stamp}-{n}.log") })).find(|p| !p.exists()).expect("a free name");
        let out = std::fs::File::create(&log)?;
        let err = out.try_clone()?;
        let mut cmd = std::process::Command::new(exe);
        cmd.arg("--config").arg(&config).current_dir(dir).stdin(std::process::Stdio::piped()).stdout(out).stderr(err);
        cmd.env("SIXM_SUPERVISED", "1"); // SixM v0.6: the launcher starts it again after a planned restart
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x0800_0000); // no console window: the launcher shows the output
        }
        let mut child = cmd.spawn()?;
        let stdin = child.stdin.take();
        Ok(Server { child, stdin, log, config, dashboard, exe: exe.to_path_buf() })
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
    fn the_launcher_keeps_what_the_setup_page_wrote() {
        let s = HostSettings { bind: "25.1.2.3".into(), name: "Old name".into(), password: "one".into(), lobby: "private".into(), ..Default::default() };
        let first = merge("", &s, "dir.example:7790");
        assert!(first.starts_with("# Written by the SixM Launcher"), "{first}");
        assert!(!first.contains("dashboard_port"));
        assert_eq!(merge(&first, &s, "dir.example:7790"), first, "nothing changed, so nothing is written");

        // The wizard and the host's own hand.
        let mut file = sixm_config::set(&first, "name", "\"Vice Nights\"");
        file = sixm_config::set(&file, "password", "\"two\"");
        file = sixm_config::set(&file, "max_players", "40");
        file.push_str("# my note\nserver_cfg = \"server.cfg\"  # stock\nunknown_key = 1\ndashboard_port = 40125\n");
        let mut back = s.clone();
        assert_eq!(adopt(&mut back, &file).as_deref(), Some("dir.example:7790"));
        assert_eq!((back.name.as_str(), back.password.as_str(), back.max_players, back.dashboard), ("Vice Nights", "two", 40, true));
        assert_eq!(merge(&file, &back, "dir.example:7790"), file, "starting it again changes nothing");

        // Local again, dashboard off: the rest of the file stays.
        back.lobby = "local".into();
        back.dashboard = false;
        let local = merge(&file, &back, "dir.example:7790");
        assert_eq!(sixm_config::get(&local, "directory").as_deref(), Some(""));
        assert_eq!(dashboard_port(&local), 0);
        assert!(local.contains("# my note\nserver_cfg = \"server.cfg\"  # stock\nunknown_key = 1\n"), "{local}");
        back.dashboard = true;
        assert_eq!(dashboard_port(&merge(&local, &back, "")), DASHBOARD_PORT);
    }

    #[test]
    fn the_setup_pin_comes_from_the_log() {
        let l = |s: &str| s.to_string();
        assert_eq!(setup_pin(&[l("[    0.001] dashboard: http://127.0.0.1:40120/ (this machine only)")]), None);
        let lines = [l("[    0.001] dashboard: setup PIN 11112222 (good for 15 minutes): open"), l("[    9.001] dashboard: setup PIN 33334444 (good for 15 minutes)")];
        assert_eq!(setup_pin(&lines).as_deref(), Some("33334444"));
    }

    #[cfg(unix)]
    #[test]
    fn a_planned_restart_starts_the_same_file_again() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().unwrap();
        let exe = t.path().join("sixm-server.exe");
        // A stand-in that notes how it was started and asks for a restart, as the server does.
        std::fs::write(&exe, "#!/bin/sh\necho \"$SIXM_SUPERVISED $2\"\nexit 3\n").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
        let ended = |s: &mut Server| {
            for _ in 0..500 {
                if let Some(c) = s.exited() {
                    return c;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            panic!("still running");
        };
        let mut a = Server::start(&exe, &HostSettings::default(), "").unwrap();
        assert_eq!(ended(&mut a), RESTART);
        let edited = sixm_config::set(&read_config(&exe).unwrap(), "name", "\"From the wizard\"");
        std::fs::write(&a.config, &edited).unwrap();
        let mut b = a.again().unwrap();
        ended(&mut b);
        assert_eq!(read_config(&exe).unwrap(), edited, "a restart doesn't write the form over it");
        assert_ne!(a.log, b.log);
        assert_eq!(tail(&b.log, 1), vec![format!("1 {}", a.config.display())]);
        // A split screen server leaves the host's file alone.
        let mut c = Server::start_split(&exe, &HostSettings::default()).unwrap();
        ended(&mut c);
        assert_eq!(read_config(&exe).unwrap(), edited);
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
