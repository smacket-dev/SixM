//! SixM v0.3: a player's persistent identity (docs/protocol.md "Player identity").
//!
//! One 32-byte secret seed per player, kept in a small text file in the client data folder
//! ([`IDENTITY_FILE`]). For each server the seed gives a separate Ed25519 key (`revived_proto::sign_join`), so the
//! file is the player's identity everywhere while no two servers see the same public key.
//!
//! Losing the file means a new identity (servers see a new `sixm:` identifier); copying it to another PC moves the
//! identity there. [`Identity::load_or_create`] never overwrites a file it can't read, so a damaged file is
//! reported instead of silently replaced.

use std::io::{self, Write as _};
use std::path::Path;

use revived_proto::{hex32, parse_hex32, scoped_public_key, sign_join, sixm_identifier};

/// File name of the identity in the client data folder (`%APPDATA%\SixM` on Windows).
pub const IDENTITY_FILE: &str = "sixm-identity.key";
/// First line of the file: format and version.
const HEADER: &str = "sixm-identity-v1";

/// `n` bytes from the operating system's random source.
pub fn random_bytes<const N: usize>() -> io::Result<[u8; N]> {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).map_err(|e| io::Error::other(format!("no OS randomness: {e}")))?;
    Ok(b)
}

/// SixM v0.5: lets only this account (and on Windows the system and administrators) read a secret file. Called on
/// every start, so files made by older builds or copied from elsewhere are covered too.
#[cfg(unix)]
pub fn restrict(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if std::fs::metadata(path)?.permissions().mode() & 0o077 != 0 {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}

#[cfg(windows)]
pub fn restrict(path: &Path) -> io::Result<()> {
    let var = |k: &str| std::env::var(k).map_err(|_| io::Error::other(format!("{k} isn't set")));
    // Its full path, so no other icacls is run. SYSTEM and Administrators by SID: their names are translated.
    let out = std::process::Command::new(Path::new(&var("SystemRoot")?).join("System32").join("icacls.exe"))
        .arg(path)
        .args(["/inheritance:r", "/grant:r"])
        .arg(format!("{}\\{}:F", var("USERDOMAIN")?, var("USERNAME")?))
        .args(["*S-1-5-18:F", "*S-1-5-32-544:F"])
        .output()?;
    if !out.status.success() {
        return Err(io::Error::other(format!("icacls: {}", String::from_utf8_lossy(&out.stderr).trim())));
    }
    Ok(())
}

#[derive(Clone, PartialEq, Eq)]
pub struct Identity {
    seed: [u8; 32],
}

/// Never print the seed: it is the player's identity.
impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Identity(..)")
    }
}

impl Identity {
    /// A new random identity.
    pub fn generate() -> io::Result<Self> {
        Ok(Self { seed: random_bytes()? })
    }

    /// An identity from a known seed: tests, and bots that derive one from their name.
    pub fn from_seed(seed: [u8; 32]) -> Self {
        Self { seed }
    }

    /// A test bot's identity, fixed by its name (so a restarted bot is the same player). Anyone who knows the
    /// name can compute it: never use this for a real player.
    pub fn for_bot(name: &str) -> Self {
        let mut b = b"SixM test bot\0".to_vec();
        b.extend_from_slice(name.as_bytes());
        Self { seed: revived_proto::sha256(&b) }
    }

    /// Reads the identity at `path`, or creates the file with a new one when there is none. `Ok((id, true))`: it
    /// was created now. A file that exists but can't be read or parsed is an error and is left alone.
    pub fn load_or_create(path: &Path) -> io::Result<(Self, bool)> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text).map(|i| (i, false)).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, format!("{} is not a SixM identity file", path.display()))
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let id = Self::generate()?;
                id.save_new(path)?;
                Ok((id, true))
            }
            Err(e) => Err(e),
        }
    }

    fn parse(text: &str) -> Option<Self> {
        let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#'));
        if lines.next()? != HEADER {
            return None;
        }
        let seed = parse_hex32(lines.next()?)?;
        lines.next().is_none().then_some(Self { seed })
    }

    /// Writes a new file (never replaces one): readable by the owner only where the OS has modes.
    fn save_new(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut f = o.open(path)?;
        let text = format!(
            "{HEADER}\n{}\n# Your SixM identity. Servers know you by it: keep it private, back it up, don't share it.\n",
            hex32(&self.seed)
        );
        f.write_all(text.as_bytes())?;
        f.sync_all()
    }

    /// The public key this identity shows the server whose scope is `scope`.
    pub fn public_key(&self, scope: &[u8; 32]) -> [u8; 32] {
        scoped_public_key(&self.seed, scope)
    }

    /// (public key, signature) answering a server's challenge on `channel` (docs/protocol.md "Encrypted channel").
    pub fn sign(&self, scope: &[u8; 32], nonce: &[u8; 32], channel: &revived_proto::ChannelId) -> ([u8; 32], [u8; 64]) {
        sign_join(&self.seed, scope, nonce, channel)
    }

    /// SixM (protocol 27): the public key players know a server holding this identity by (docs/sixm/server-identity.md).
    pub fn server_key(&self) -> [u8; 32] {
        revived_proto::server_public_key(&self.seed)
    }

    /// SixM (protocol 27): a server's signature of an encrypted channel.
    pub fn sign_channel(&self, channel: &revived_proto::ChannelId) -> [u8; 64] {
        revived_proto::sign_channel(&self.seed, channel)
    }

    /// SixM v0.3: the public key a server holding this identity uses with directories (docs/sixm/directory.md).
    pub fn directory_key(&self) -> [u8; 32] {
        revived_proto::directory_public_key(&self.seed)
    }

    /// SixM v0.3: (public key, signature) for a directory request to `path` with this body.
    pub fn sign_directory(&self, path: &str, body: &[u8]) -> ([u8; 32], [u8; 64]) {
        revived_proto::sign_directory(&self.seed, path, body)
    }

    /// SixM v0.5: (public key, signature) of a server holding this identity for its asset manifest (docs/sixm/assets.md).
    pub fn sign_assets(&self, nonce: &[u8; 32], digest: &[u8; 32]) -> ([u8; 32], [u8; 64]) {
        revived_proto::sign_assets(&self.seed, nonce, digest)
    }

    /// The `sixm:` identifier the server whose scope is `scope` knows this player by.
    pub fn identifier(&self, scope: &[u8; 32]) -> String {
        sixm_identifier(scope, &self.public_key(scope))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("sixm-identity-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn a_secret_file_is_closed_to_others() {
        let p = std::env::temp_dir().join(format!("sixm-restrict-{}.key", std::process::id()));
        std::fs::write(&p, "x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
            restrict(&p).unwrap();
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
        #[cfg(windows)]
        {
            restrict(&p).unwrap();
            let sys = Path::new(&std::env::var("SystemRoot").unwrap()).join("System32").join("icacls.exe");
            let acl = String::from_utf8_lossy(&std::process::Command::new(sys).arg(&p).output().unwrap().stdout).into_owned();
            assert_eq!(acl.matches(":(F)").count(), 3, "{acl}");
            assert!(!acl.contains("(I)"), "nothing is inherited: {acl}");
        }
        restrict(&p).unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"x");
        std::fs::remove_file(&p).unwrap();
        assert!(restrict(&p).is_err());
    }

    #[test]
    fn created_once_then_loaded() {
        let d = temp("load");
        let p = d.join("sub").join(IDENTITY_FILE);
        let (a, created) = Identity::load_or_create(&p).unwrap();
        assert!(created);
        let (b, created) = Identity::load_or_create(&p).unwrap();
        assert!(!created);
        assert_eq!(a, b);
        assert_eq!(a.identifier(&[1; 32]), b.identifier(&[1; 32]));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_damaged_file_is_an_error_and_kept() {
        let d = temp("bad");
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join(IDENTITY_FILE);
        std::fs::write(&p, "sixm-identity-v1\nnot hex\n").unwrap();
        assert!(Identity::load_or_create(&p).is_err());
        assert_eq!(std::fs::read_to_string(&p).unwrap(), "sixm-identity-v1\nnot hex\n");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn debug_hides_the_seed_and_random_ids_differ() {
        let a = Identity::generate().unwrap();
        assert_eq!(format!("{a:?}"), "Identity(..)");
        assert_ne!(a, Identity::generate().unwrap());
        assert_eq!(Identity::for_bot("bob"), Identity::for_bot("bob"));
        assert_ne!(Identity::for_bot("bob"), Identity::for_bot("ann"));
    }
}
