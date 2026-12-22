//! Reading a release list and its archives from an https address or a folder. Nothing in a list is used before
//! its signature is checked, and an archive that differs from the signed size or SHA-256 is deleted.

use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use ed25519_dalek::{Signature, VerifyingKey};
use sha2::{Digest, Sha256};

use super::{unhex, Archive, Manifest, DOMAIN, MANIFEST, MAX_MANIFEST, SIGNATURE};

/// The longest an archive download may take in all; a stalled one ends after [`READ_TIMEOUT`].
const DOWNLOAD_LIMIT: Duration = Duration::from_secs(3600);
const READ_TIMEOUT: Duration = Duration::from_secs(30);

fn is_url(s: &str) -> bool {
    s.contains("://")
}

/// `http://` is accepted for this machine only.
fn loopback_http(s: &str) -> bool {
    s.strip_prefix("http://").is_some_and(|r| crate::health::loopback_host(r.split('/').next().unwrap_or_default()))
}

/// Checks `update_source`. Messages leave the address out: it could hold a secret.
pub fn check_source(s: &str) -> Result<(), String> {
    if !is_url(s) {
        return Ok(());
    }
    if !s.starts_with("https://") && !loopback_http(s) {
        return Err("update_source: expected an https:// address or a folder".into());
    }
    if s.contains(['@', '?', '#', ' ', '\\']) || s.split("://").nth(1).is_none_or(|r| r.trim_matches('/').is_empty()) {
        return Err("update_source: expected a plain https:// address, without a user name, password or query".into());
    }
    Ok(())
}

/// The longest a release list may take in all.
const LIST_LIMIT: Duration = Duration::from_secs(60);

/// Opens `name` in the source, for at most `limit`. `name` is one of ours or a checked plain name from a signed list.
fn open(source: &str, name: &str, limit: Duration) -> Result<Box<dyn Read>, String> {
    if !is_url(source) {
        let f = File::open(Path::new(source).join(name)).map_err(|e| format!("can't read {name} from the update folder: {e}"))?;
        if !f.metadata().is_ok_and(|m| m.is_file()) {
            return Err(format!("{name} in the update folder is not a file"));
        }
        return Ok(Box::new(f));
    }
    let agent = ureq::AgentBuilder::new()
        .https_only(!loopback_http(source)) // redirects too
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(READ_TIMEOUT)
        .timeout_write(READ_TIMEOUT)
        .user_agent("sixm-server")
        .build();
    match agent.get(&format!("{source}/{name}")).timeout(limit).call() {
        Ok(r) if r.status() == 200 => Ok(r.into_reader()),
        Ok(r) => Err(format!("{name}: the update address answered {}", r.status())),
        Err(ureq::Error::Status(code, _)) => Err(format!("{name}: the update address answered {code}")),
        // A transport error's text can hold the redirected address with its access token: name only the kind.
        Err(ureq::Error::Transport(t)) => Err(format!("{name}: can't reach the update address ({})", t.kind())),
    }
}

fn read_small(source: &str, name: &str, max: u64) -> Result<Vec<u8>, String> {
    let mut b = Vec::new();
    open(source, name, LIST_LIMIT)?.take(max + 1).read_to_end(&mut b).map_err(|e| format!("{name}: {e}"))?;
    if b.len() as u64 > max {
        return Err(format!("{name} is too large"));
    }
    Ok(b)
}

/// The list's bytes signed by one of `keys`.
pub fn verify(list: &[u8], signature: &[u8], keys: &[[u8; 32]]) -> Result<(), String> {
    let sig = std::str::from_utf8(signature).ok().and_then(|s| unhex::<64>(s.trim())).ok_or_else(|| format!("{SIGNATURE} is not a signature"))?;
    let sig = Signature::from_bytes(&sig);
    let signed = [DOMAIN, list].concat();
    let good = keys.iter().filter_map(|k| VerifyingKey::from_bytes(k).ok()).any(|k| k.verify_strict(&signed, &sig).is_ok());
    if good { Ok(()) } else { Err("the release list's signature does not match update_key: not used".into()) }
}

/// Reads and verifies the release list.
pub fn check(source: &str, keys: &[[u8; 32]]) -> Result<Manifest, String> {
    let list = read_small(source, MANIFEST, MAX_MANIFEST)?;
    let sig = read_small(source, SIGNATURE, 1024)?;
    verify(&list, &sig, keys)?;
    Manifest::parse(std::str::from_utf8(&list).map_err(|_| "the release list is not UTF-8")?)
}

/// Copies `a` from the source to `to`, checking its size and SHA-256. On an error `to` is removed.
pub fn fetch(source: &str, a: &Archive, to: &Path) -> Result<(), String> {
    let r = fetch_to(source, a, to);
    if r.is_err() {
        let _ = std::fs::remove_file(to);
    }
    r
}

fn fetch_to(source: &str, a: &Archive, to: &Path) -> Result<(), String> {
    let begun = Instant::now();
    let mut from = open(source, &a.file, DOWNLOAD_LIMIT)?;
    let mut out = File::create(to).map_err(|e| format!("can't write {}: {e}", to.display()))?;
    let (mut hash, mut size, mut buf) = (Sha256::new(), 0u64, vec![0u8; 64 * 1024]);
    loop {
        let n = from.read(&mut buf).map_err(|e| format!("{}: the download stopped: {e}", a.file))?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > a.size {
            return Err(format!("{} is larger than the signed list says: not used", a.file));
        }
        if begun.elapsed() > DOWNLOAD_LIMIT {
            return Err(format!("{}: the download took over an hour", a.file));
        }
        hash.update(&buf[..n]);
        out.write_all(&buf[..n]).map_err(|e| format!("can't write {}: {e}", to.display()))?;
    }
    if size != a.size || <[u8; 32]>::from(hash.finalize()) != a.sha256 {
        return Err(format!("{} does not match the size and SHA-256 in the signed list: not used", a.file));
    }
    out.sync_all().map_err(|e| format!("can't write {}: {e}", to.display()))
}
