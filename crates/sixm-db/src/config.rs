//! `mysql_connection_string`: an address (`mysql://user:password@host:port/database?ssl=true`) or
//! `user=...;password=...;host=...;port=...;database=...`, as oxmysql's documentation describes them.
//!
//! No error or `Debug` output here holds any part of the string but names of its options.

use std::fmt;
use std::path::PathBuf;

/// How the connection is encrypted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Tls {
    #[default]
    Off,
    /// The server must show a certificate for its name, signed by a public authority or by the one in the file.
    Verified { ca: Option<PathBuf> },
    /// Encrypted, but anybody could be at the other end.
    Unverified,
}

/// Where the database is and who to be there.
#[derive(Clone, PartialEq, Eq)]
pub struct Target {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub password: String,
    pub database: Option<String>,
    pub tls: Tls,
    /// `connectionLimit`, if the string has one.
    pub pool: Option<usize>,
    /// Options in the string that do nothing here, by name.
    pub ignored: Vec<String>,
}

impl fmt::Debug for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Target(<hidden>, tls: {:?})", self.tls)
    }
}

const DEFAULT_PORT: u16 = 3306;

fn hex(b: u8) -> Option<u8> {
    char::from(b).to_digit(16).map(|d| d as u8)
}

/// Undoes `%40` and the like. A `%` that starts no code stays one, as people paste passwords in as they are.
fn decode(s: &str) -> Result<String, String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match (b[i], b.get(i + 1).copied().and_then(hex), b.get(i + 2).copied().and_then(hex)) {
            (b'%', Some(h), Some(l)) => {
                out.push(h << 4 | l);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| "a %-code in it doesn't make text".to_string())
}

/// Options of Node.js drivers that SixM has no use for.
const HARMLESS: &[&str] = &[
    "acquiretimeout", "bignumberstrings", "charset", "compress", "connecttimeout", "datestrings", "debug", "decimalnumbers", "enablekeepalive",
    "flags", "idletimeout", "insecureauth", "keepaliveinitialdelay", "maxidle", "multiplestatements", "namedplaceholders", "queuelimit",
    "rowsasarray", "stringifyobjects", "supportbignumbers", "timezone", "trace", "typecast", "waitforconnections",
];

impl Target {
    /// Reads a connection string. The error says what is wrong with it without repeating it.
    pub fn parse(s: &str) -> Result<Self, String> {
        let s = s.trim();
        let mut t = Target {
            host: String::new(), port: DEFAULT_PORT, user: String::new(), password: String::new(),
            database: None, tls: Tls::Off, pool: None, ignored: Vec::new(),
        };
        let lower = s.to_ascii_lowercase();
        if let Some(scheme) = ["mysql://", "mariadb://"].iter().find(|p| lower.starts_with(**p)) {
            t.address(&s[scheme.len()..])?;
        } else if s.contains("://") {
            return Err("it must start with mysql:// or mariadb://".into());
        } else if s.contains('=') {
            for part in s.split(';').filter(|p| !p.trim().is_empty()) {
                let (key, value) = part.split_once('=').ok_or("a part between two ; has no = (a password can't hold a ; in this form: use mysql://, with %3B)")?;
                t.option(key, value.trim())?;
            }
        } else {
            return Err("write it as mysql://user:password@host/database or as user=...;password=...;host=...;database=...".into());
        }
        if t.host.is_empty() {
            t.host = "localhost".into();
        }
        if t.user.is_empty() {
            return Err("it has no user name".into());
        }
        Ok(t)
    }

    /// What follows `mysql://`.
    fn address(&mut self, rest: &str) -> Result<(), String> {
        // The last @, so that one in the password needs no code.
        let (login, rest) = rest.rsplit_once('@').ok_or("it has no user name (mysql://user:password@host/database)")?;
        let (user, password) = login.split_once(':').unwrap_or((login, ""));
        (self.user, self.password) = (decode(user)?, decode(password)?);
        let (place, options) = rest.split_once('?').unwrap_or((rest, ""));
        let (host, database) = place.split_once('/').unwrap_or((place, ""));
        let (host, port) = match host.strip_prefix('[').and_then(|h| h.split_once(']')) {
            Some((six, after)) => (six, after.strip_prefix(':')),
            None => host.split_once(':').map_or((host, None), |(h, p)| (h, Some(p))),
        };
        self.host = decode(host)?;
        if let Some(p) = port {
            self.option("port", p)?;
        }
        self.option("database", &decode(database)?)?;
        for o in options.split('&').filter(|o| !o.is_empty()) {
            let (key, value) = o.split_once('=').unwrap_or((o, ""));
            self.option(key, &decode(value)?)?;
        }
        Ok(())
    }

    fn option(&mut self, key: &str, value: &str) -> Result<(), String> {
        let name: String = key.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_ascii_lowercase();
        match name.as_str() {
            "user" | "username" | "userid" | "uid" => self.user = value.into(),
            "password" | "pass" | "pwd" => self.password = value.into(),
            "host" | "server" | "address" | "addr" | "datasource" => self.host = value.into(),
            "port" => self.port = value.parse().ok().filter(|p| *p != 0).ok_or("the port is not a number from 1 to 65535")?,
            "database" | "db" | "initialcatalog" => self.database = Some(value.to_string()).filter(|d| !d.is_empty()),
            "connectionlimit" => self.pool = Some(value.parse().ok().filter(|n| *n > 0).ok_or("connectionLimit is not a number above 0")?),
            "ssl" | "tls" => self.tls = self.ssl(value)?,
            "sslca" => self.tls = Tls::Verified { ca: Some(PathBuf::from(value)) },
            "sslmode" => {
                self.tls = match value.to_ascii_lowercase().replace('-', "_").as_str() {
                    "disabled" | "disable" | "none" => Tls::Off,
                    "required" | "require" => self.at_least_unverified(),
                    "verify_ca" | "verify_identity" | "verify_full" => self.verified(),
                    _ => return Err("sslmode is not disabled, required or verify_identity".into()),
                }
            }
            // SixM talks utf8mb4 anyway.
            "charset" if value.to_ascii_lowercase().starts_with("utf8mb4") => {}
            // Only known names are shown: a ; or & in a password makes an "option" of its second half.
            n => self.ignored.push(if HARMLESS.contains(&n) { key.into() } else { "one that SixM doesn't know".into() }),
        }
        Ok(())
    }

    fn verified(&self) -> Tls {
        match &self.tls {
            Tls::Verified { ca } => Tls::Verified { ca: ca.clone() },
            _ => Tls::Verified { ca: None },
        }
    }

    fn at_least_unverified(&self) -> Tls {
        if self.tls == Tls::Off { Tls::Unverified } else { self.tls.clone() }
    }

    /// `ssl=true`, `false`, `skip-verify`, or the JSON that Node.js drivers take, of which only
    /// `rejectUnauthorized` counts.
    fn ssl(&self, value: &str) -> Result<Tls, String> {
        let v: String = value.to_ascii_lowercase().chars().filter(|c| !c.is_whitespace() && !matches!(c, '"' | '\'')).collect();
        Ok(match v.as_str() {
            "true" | "1" | "on" | "yes" | "" => self.verified(),
            "false" | "0" | "off" | "no" => Tls::Off,
            "skip-verify" => Tls::Unverified,
            _ if v.starts_with('{') => {
                if v.contains("rejectunauthorized:false") { Tls::Unverified } else { self.verified() }
            }
            _ => return Err("ssl is not true, false or skip-verify".into()),
        })
    }

    /// Whether the connection stays on this PC.
    pub fn is_local(&self) -> bool {
        self.host.eq_ignore_ascii_case("localhost") || self.host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
    }

    /// What scripts read in place of the string: its form and the database's name, which some FiveM resources look up,
    /// and nothing to log in with.
    pub fn for_scripts(&self) -> String {
        let db: String = self.database.iter().flat_map(|d| d.chars()).filter(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '$')).collect();
        format!("mysql://hidden/{db}")
    }
}

/// `text` from a database server or driver without who logs in from where: `'user'@'host'` becomes `<user>`.
pub fn scrub(text: &str) -> String {
    let mut out = text.to_string();
    let mut from = 0;
    while let Some(at) = out[from..].find("'@'").map(|i| i + from) {
        let start = out[..at].rfind('\'').unwrap_or(at);
        let end = out[at + 3..].find('\'').map_or(out.len(), |i| at + 3 + i + 1);
        out.replace_range(start..end, "<user>");
        from = start + "<user>".len();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_both_forms() {
        let a = Target::parse("mysql://root:12345@localhost:3307/fivem?ssl=true&charset=utf8mb4&timezone=Z&connectionLimit=6").unwrap();
        assert_eq!((a.host.as_str(), a.port, a.user.as_str(), a.password.as_str(), a.database.as_deref()), ("localhost", 3307, "root", "12345", Some("fivem")));
        assert_eq!((a.tls.clone(), a.pool, a.ignored.clone()), (Tls::Verified { ca: None }, Some(6), vec!["timezone".to_string()]));
        let b = Target::parse(" user=root; password=a=b@c ;Server=25.1.2.3;port=3306;database=fivem; ").unwrap();
        assert_eq!((b.host.as_str(), b.port, b.password.as_str(), b.tls.clone()), ("25.1.2.3", 3306, "a=b@c", Tls::Off));
        assert!(a.is_local() && !b.is_local());
        assert_eq!(b.for_scripts(), "mysql://hidden/fivem");
        let bare = Target::parse("mysql://me@[::1]").unwrap();
        assert_eq!((bare.host.as_str(), bare.port, bare.password.as_str(), bare.database), ("::1", 3306, "", None));
    }

    #[test]
    fn passwords_with_signs_in_them() {
        for (written, meant) in [("p%40ss%2Fw", "p@ss/w"), ("p@s/s:w", "p@s/s:w"), ("100%", "100%"), ("a%zz", "a%zz")] {
            assert_eq!(Target::parse(&format!("mysql://u:{written}@h/d")).unwrap().password, meant);
        }
    }

    #[test]
    fn tls_forms() {
        for (o, want) in [
            ("ssl=false", Tls::Off),
            ("ssl=skip-verify", Tls::Unverified),
            ("ssl={\"rejectUnauthorized\": false}", Tls::Unverified),
            ("ssl={%22rejectUnauthorized%22:true}", Tls::Verified { ca: None }),
            ("sslmode=REQUIRED", Tls::Unverified),
            ("sslca=ca.pem&ssl=true", Tls::Verified { ca: Some("ca.pem".into()) }),
            ("sslca=ca.pem&sslmode=required", Tls::Verified { ca: Some("ca.pem".into()) }),
        ] {
            assert_eq!(Target::parse(&format!("mysql://u:p@h/d?{o}")).unwrap().tls, want, "{o}");
        }
        assert!(Target::parse("mysql://u:p@h/d?ssl=perhaps").is_err());
    }

    #[test]
    fn nothing_tells_the_secret() {
        for s in ["mysql://bob:hunter2@h:99999/d", "user=bob;hunter2;host=h", "postgres://bob:hunter2@h/d", "hunter2", "password=hunter2", "mysql://bob:hunter2@h/d?ssl=hunter2", "mysql://bob:hunter2%ff@h/d"] {
            let e = Target::parse(s).unwrap_err();
            assert!(!e.contains("hunter2") && !e.contains("bob"), "{e}");
        }
        assert!(!format!("{:?}", Target::parse("mysql://bob:hunter2@h/d").unwrap()).contains("hunter2"));
        assert_eq!(scrub("SELECT command denied to user 'bob'@'10.0.0.4' for table 'x'"), "SELECT command denied to user <user> for table 'x'");
        assert_eq!(scrub("Access denied for user 'bob'@'10.0.0.4"), "Access denied for user <user>");
    }
}
