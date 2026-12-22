//! For whoever publishes builds: making a signing key and signing a release list. Runs offline, starts no server.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

use ed25519_dalek::{Signer, SigningKey};
use sha2::{Digest, Sha256};

use super::{hex, plain_name, store, unhex, Archive, Build, Manifest, DOMAIN, MANIFEST, SIGNATURE};

/// Makes a new key in `file` (never over an existing one) and returns the public key for `update_key`.
pub fn make_key(file: &Path) -> Result<String, String> {
    let mut seed = [0u8; 32];
    getrandom::getrandom(&mut seed).map_err(|e| format!("no random numbers: {e}"))?;
    let mut o = OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        o.mode(0o600);
    }
    let mut f = o.open(file).map_err(|e| format!("can't create the key file: {e}"))?;
    f.write_all(format!("{}\n", hex(&seed)).as_bytes()).and_then(|()| f.sync_all()).map_err(|e| format!("can't write the key file: {e}"))?;
    Ok(hex(SigningKey::from_bytes(&seed).verifying_key().as_bytes()))
}

/// Signs `list` with the key in `file`.
pub fn sign(list: &[u8], file: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(file).map_err(|e| format!("can't read the key file: {e}"))?;
    let seed = unhex::<32>(text.trim()).ok_or("the key file is not a SixM update key")?;
    Ok(hex(&SigningKey::from_bytes(&seed).sign(&[DOMAIN, list].concat()).to_bytes()))
}

/// What [`publish`] puts in a list besides its archives.
pub struct Terms {
    /// Unix seconds.
    pub now: u64,
    pub valid_days: u64,
    pub revoked: Vec<Build>,
}

/// Writes the signed release list for `archives` (`platform`, file name in `dir`) into `dir`.
pub fn publish(key: &Path, dir: &Path, version: Build, archives: &[(String, String)], terms: Terms) -> Result<Manifest, String> {
    if !(1..=3650).contains(&terms.valid_days) {
        return Err("--valid-days: expected 1 to 3650".into());
    }
    let old = std::fs::read_to_string(dir.join(MANIFEST)).ok().and_then(|t| Manifest::parse(&t).ok());
    if let Some(old) = &old {
        // Signing one platform after another must not drop the first one.
        if let Some(a) = old.archives.iter().find(|a| old.version == version && !archives.iter().any(|(p, _)| *p == a.platform)) {
            return Err(format!("{MANIFEST} already lists {}={} for {version}: name every platform's archive in one go", a.platform, a.file));
        }
        if old.issued > terms.now {
            return Err(format!("{MANIFEST} was signed later than this machine's clock says it is: servers would refuse a new one"));
        }
    }
    let mut m = Manifest { version, issued: terms.now, expires: terms.now + terms.valid_days * 86_400, revoked: terms.revoked, archives: Vec::new() };
    // A withdrawn build stays withdrawn.
    for r in old.into_iter().flat_map(|o| o.revoked) {
        if r != version && !m.revoked.contains(&r) {
            m.revoked.push(r);
        }
    }
    for (platform, file) in archives {
        if !plain_name(platform) || !plain_name(file) {
            return Err(format!("{platform}={file}: expected a platform such as linux-x86_64 and a plain file name in the folder"));
        }
        let path = dir.join(file);
        let exe = if platform.starts_with("windows") { "sixm-server.exe" } else { "sixm-server" };
        store::check_archive(&path, exe).map_err(|e| format!("{file}: {e}"))?;
        let (mut f, mut hash, mut size, mut buf) = (File::open(&path).map_err(|e| format!("{file}: {e}"))?, Sha256::new(), 0u64, vec![0u8; 64 * 1024]);
        loop {
            let n = f.read(&mut buf).map_err(|e| format!("{file}: {e}"))?;
            if n == 0 {
                break;
            }
            hash.update(&buf[..n]);
            size += n as u64;
        }
        m.archives.push(Archive { platform: platform.clone(), file: file.clone(), size, sha256: hash.finalize().into() });
    }
    // What a server will read must parse (sizes, repeated platforms).
    let text = m.to_text();
    Manifest::parse(&text)?;
    let sig = sign(text.as_bytes(), key)?;
    std::fs::write(dir.join(MANIFEST), &text).map_err(|e| format!("can't write {MANIFEST}: {e}"))?;
    std::fs::write(dir.join(SIGNATURE), format!("{sig}\n")).map_err(|e| format!("can't write {SIGNATURE}: {e}"))?;
    Ok(m)
}
