//! SixM relay (docs/sixm/hosting.md): easy hosting without any outside service.
//!
//! A server behind a home router that can't take players directly registers with a relay that someone runs on a
//! cheap VPS or a friend's machine. The relay gives it a public UDP port; players join that port, and the relay
//! forwards their datagrams to the server over the server's own outbound flow, and the server's answers back.
//! The relay also introduces the two sides so they can try a direct path first (UDP hole punching).
//!
//! - [`wire`]: the relay's datagrams (its own version, separate from the game protocol).
//! - [`relay::Relay`]: the relay itself, with per-address rate limits, a session cap and an optional shared secret.
//! - [`link::Link`]: the game server's side, which `revived_net::Socket` uses to make relayed players look like
//!   any other (their real address, so `ip:` identifiers and bans keep working).
//!
//! [`forward::Forwarder`] is something else: a proxy in front of a server that hides its address.
//!
//! There is no SixM-operated relay network: operators run their own, or use one a friend runs.

pub mod forward;
pub mod link;
pub mod relay;
pub mod wire;

/// The relay's default control port (servers register here).
pub const DEFAULT_PORT: u16 = 7800;
/// How far a registration's timestamp may be from the relay's clock.
pub const MAX_SKEW_S: u64 = 300;

/// HMAC-SHA-256 (RFC 2104) over `parts`, keyed by `key`.
pub fn hmac_sha256(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut k = [0u8; 64];
    if key.len() > 64 {
        k[..32].copy_from_slice(&revived_proto::sha256(key));
    } else {
        k[..key.len()].copy_from_slice(key);
    }
    let mut inner: Vec<u8> = k.iter().map(|b| b ^ 0x36).collect();
    for p in parts {
        inner.extend_from_slice(p);
    }
    let ih = revived_proto::sha256(&inner);
    let mut outer: Vec<u8> = k.iter().map(|b| b ^ 0x5c).collect();
    outer.extend_from_slice(&ih);
    revived_proto::sha256(&outer)
}

/// The MAC a registration carries: all zeros with no secret, else HMAC-SHA-256 of the nonce, time and wanted port.
pub fn register_mac(secret: Option<&[u8]>, nonce: &[u8; 16], time: u64, want_port: u16) -> [u8; 32] {
    match secret {
        None => [0; 32],
        Some(s) => hmac_sha256(s, &[b"SixM relay register v1\0", nonce, &time.to_be_bytes(), &want_port.to_be_bytes()]),
    }
}

/// Constant-time comparison, so a wrong MAC can't be found byte by byte from timing.
pub fn same(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Unix seconds now.
pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// `n` random bytes from the OS.
pub fn random<const N: usize>() -> std::io::Result<[u8; N]> {
    let mut b = [0u8; N];
    getrandom::getrandom(&mut b).map_err(|e| std::io::Error::other(format!("no OS randomness: {e}")))?;
    Ok(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hmac_matches_rfc_4231_case_2() {
        let mac = hmac_sha256(b"Jefe", &[b"what do ya want ", b"for nothing?"]);
        let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
    }

    #[test]
    fn hmac_long_key_matches_rfc_4231_case_6() {
        let mac = hmac_sha256(&[0xaa; 131], &[b"Test Using Larger Than Block-Size Key - Hash Key First"]);
        let hex: String = mac.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
    }

    #[test]
    fn macs_bind_every_field() {
        let m = register_mac(Some(b"s"), &[1; 16], 5, 7801);
        assert!(same(&m, &register_mac(Some(b"s"), &[1; 16], 5, 7801)));
        assert!(!same(&m, &register_mac(Some(b"t"), &[1; 16], 5, 7801)));
        assert!(!same(&m, &register_mac(Some(b"s"), &[2; 16], 5, 7801)));
        assert!(!same(&m, &register_mac(Some(b"s"), &[1; 16], 6, 7801)));
        assert!(!same(&m, &register_mac(Some(b"s"), &[1; 16], 5, 7802)));
        assert_eq!(register_mac(None, &[1; 16], 5, 0), [0; 32]);
    }
}
