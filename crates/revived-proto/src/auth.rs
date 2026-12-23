//! Password hash for Hello (docs/protocol.md kind 1/2), and SixM v0.3 player identity proofs (kinds 13/14).

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use sha2::{Digest, Sha256};

/// SHA-256 of the session password's UTF-8 bytes, the server's 16-byte salt and (SixM, protocol 27) the channel it is
/// sent on, so a server that relays another one's salt gets a hash that is good only between it and the player.
pub fn password_hash(password: &str, salt: &[u8; 16], channel: &ChannelId) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(password.as_bytes());
    h.update(salt);
    h.update(channel);
    h.finalize().into()
}

/// SHA-256 of any bytes (the title exe's hash for the build check).
pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

/// Lower-case hex of a 32-byte hash.
pub fn hex32(h: &[u8; 32]) -> String {
    h.iter().map(|b| format!("{b:02x}")).collect()
}

/// Parses 64 hex digits (either case) into a 32-byte hash.
pub fn parse_hex32(s: &str) -> Option<[u8; 32]> {
    let s = s.trim();
    if s.len() != 64 || !s.is_ascii() {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, b) in out.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

// SixM v0.3: authenticated player identifiers (docs/protocol.md "Player identity").
//
// A player has one 32-byte secret (its master seed, kept in the client data folder). For each server it derives
// a separate Ed25519 key from the seed and the server's public `scope`, so two servers never see the same public
// key and can't link a player across servers by it. Joining, the client signs the server's fresh nonce with that
// key; the server checks the signature and derives the player's identifier from the key.

/// SixM (protocol 27): names one encrypted channel between a client and a server: the hash of the server's key and
/// both sides' one-time keys (docs/protocol.md "Encrypted channel"). All zeros: no channel (an in-process transport).
pub type ChannelId = [u8; 32];

/// What a join proof signs before the scope, the nonce and the channel (domain separation).
pub const JOIN_PROOF_CONTEXT: &[u8] = b"SixM join proof v2\0";
const SCOPED_KEY_CONTEXT: &[u8] = b"SixM scoped key v1\0";
const IDENTIFIER_CONTEXT: &[u8] = b"SixM identifier v1\0";
/// Hex digits of a `sixm:` identifier: 160 bits, the length of FiveM's `license:` values.
pub const IDENTIFIER_HEX: usize = 40;

/// The bytes a join proof signs: context, the server's scope, the server's nonce, the channel. The channel covers the
/// server's key and both one-time keys, so the proof is worth nothing to another server or on another connection.
pub fn join_proof_message(scope: &[u8; 32], nonce: &[u8; 32], channel: &ChannelId) -> Vec<u8> {
    [JOIN_PROOF_CONTEXT, scope, nonce, channel].concat()
}

fn scoped_key(master: &[u8; 32], scope: &[u8; 32]) -> SigningKey {
    let mut h = Sha256::new();
    h.update(SCOPED_KEY_CONTEXT);
    h.update(master);
    h.update(scope);
    SigningKey::from_bytes(&h.finalize().into())
}

/// The public key a player with master seed `master` shows the server whose scope is `scope`.
pub fn scoped_public_key(master: &[u8; 32], scope: &[u8; 32]) -> [u8; 32] {
    scoped_key(master, scope).verifying_key().to_bytes()
}

/// Client side: (public key, signature) answering the server's `nonce` on `channel`.
pub fn sign_join(master: &[u8; 32], scope: &[u8; 32], nonce: &[u8; 32], channel: &ChannelId) -> ([u8; 32], [u8; 64]) {
    let key = scoped_key(master, scope);
    let sig = key.sign(&join_proof_message(scope, nonce, channel));
    (key.verifying_key().to_bytes(), sig.to_bytes())
}

/// Server side: whether `signature` is `key`'s signature of this scope, nonce and channel. Strict verification: weak
/// (small-order) keys and non-canonical signatures are refused, so one key can't hide behind another encoding.
pub fn verify_join(key: &[u8; 32], signature: &[u8; 64], scope: &[u8; 32], nonce: &[u8; 32], channel: &ChannelId) -> bool {
    verify_strict(key, signature, &join_proof_message(scope, nonce, channel))
}

fn verify_strict(key: &[u8; 32], signature: &[u8; 64], message: &[u8]) -> bool {
    let Ok(vk) = VerifyingKey::from_bytes(key) else { return false };
    if vk.is_weak() {
        return false;
    }
    vk.verify_strict(message, &Signature::from_bytes(signature)).is_ok()
}

// SixM v0.3: server directory requests (docs/sixm/directory.md). A server signs each request to a directory with a
// key derived from its own secret seed the same way a player's per-server key is (above), under a fixed directory
// scope, so the directory key is unrelated to any key a player shows. The signature covers a context, the request
// path and the exact body bytes, so a heartbeat can't be replayed as a withdrawal or an invitation.

/// What every directory request signature starts with (domain separation from join proofs).
pub const DIRECTORY_CONTEXT: &[u8] = b"SixM directory request v1\0";
const DIRECTORY_SCOPE_LABEL: &[u8] = b"SixM directory scope v1";

fn directory_scope() -> [u8; 32] {
    sha256(DIRECTORY_SCOPE_LABEL)
}

/// The bytes a directory request signature covers: context, path length (u16 LE), path, body.
pub fn directory_message(path: &str, body: &[u8]) -> Vec<u8> {
    let mut m = Vec::with_capacity(DIRECTORY_CONTEXT.len() + 2 + path.len() + body.len());
    m.extend_from_slice(DIRECTORY_CONTEXT);
    m.extend_from_slice(&(path.len().min(u16::MAX as usize) as u16).to_le_bytes());
    m.extend_from_slice(path.as_bytes());
    m.extend_from_slice(body);
    m
}

/// The public key a server with secret seed `master` uses with directories.
pub fn directory_public_key(master: &[u8; 32]) -> [u8; 32] {
    scoped_key(master, &directory_scope()).verifying_key().to_bytes()
}

/// Server side: (public key, signature) for a directory request to `path` with this body.
pub fn sign_directory(master: &[u8; 32], path: &str, body: &[u8]) -> ([u8; 32], [u8; 64]) {
    let key = scoped_key(master, &directory_scope());
    (key.verifying_key().to_bytes(), key.sign(&directory_message(path, body)).to_bytes())
}

/// Directory side: whether `signature` is `key`'s signature of a request to `path` with this body. Strict, as
/// [`verify_join`].
pub fn verify_directory(key: &[u8; 32], signature: &[u8; 64], path: &str, body: &[u8]) -> bool {
    verify_strict(key, signature, &directory_message(path, body))
}

// SixM (protocol 27): the key players know a server by (docs/sixm/server-identity.md). Derived from the server's own
// secret seed under a fixed scope, so it is unrelated to its directory key. It signs the server's half of every
// encrypted channel and its asset manifests, each under its own context.

/// What a server's signature of a channel starts with.
pub const SERVER_PROOF_CONTEXT: &[u8] = b"SixM server proof v1\0";
const SERVER_SCOPE_LABEL: &[u8] = b"SixM server scope v1";

fn server_key(master: &[u8; 32]) -> SigningKey {
    scoped_key(master, &sha256(SERVER_SCOPE_LABEL))
}

/// The public key players know a server with secret seed `master` by.
pub fn server_public_key(master: &[u8; 32]) -> [u8; 32] {
    server_key(master).verifying_key().to_bytes()
}

/// Server side: its signature of `channel`.
pub fn sign_channel(master: &[u8; 32], channel: &ChannelId) -> [u8; 64] {
    server_key(master).sign(&[SERVER_PROOF_CONTEXT, channel].concat()).to_bytes()
}

/// Client side: whether `signature` is `key`'s signature of `channel`. Strict, as [`verify_join`].
pub fn verify_channel(key: &[u8; 32], signature: &[u8; 64], channel: &ChannelId) -> bool {
    verify_strict(key, signature, &[SERVER_PROOF_CONTEXT, channel].concat())
}

/// A server's key as people compare it: the first 20 hex digits of its SHA-256, in fours.
pub fn fingerprint(key: &[u8; 32]) -> String {
    let h = hex32(&sha256(key));
    (0..5).map(|i| &h[i * 4..i * 4 + 4]).collect::<Vec<_>>().join(" ")
}

// SixM v0.5: signed asset manifests (docs/sixm/assets.md "Signature"), with the same server key.
// The client's fresh nonce is signed too, so an old manifest can't be passed off as today's.

/// What every manifest signature starts with.
pub const ASSETS_CONTEXT: &[u8] = b"SixM asset manifest v1\0";

fn assets_message(nonce: &[u8; 32], digest: &[u8; 32]) -> Vec<u8> {
    [ASSETS_CONTEXT, nonce, digest].concat()
}

/// Server side: (public key, signature) for the manifest whose SHA-256 is `digest`, asked for with `nonce`.
pub fn sign_assets(master: &[u8; 32], nonce: &[u8; 32], digest: &[u8; 32]) -> ([u8; 32], [u8; 64]) {
    let key = server_key(master);
    (key.verifying_key().to_bytes(), key.sign(&assets_message(nonce, digest)).to_bytes())
}

/// Client side: whether `signature` is `key`'s signature of this manifest for this nonce. Strict, as [`verify_join`].
pub fn verify_assets(key: &[u8; 32], signature: &[u8; 64], nonce: &[u8; 32], digest: &[u8; 32]) -> bool {
    verify_strict(key, signature, &assets_message(nonce, digest))
}

/// The player's `sixm:` identifier on the server whose scope is `scope` (FiveM's `type:value` form): 40 hex
/// digits of SHA-256(context ‖ scope ‖ key).
pub fn sixm_identifier(scope: &[u8; 32], key: &[u8; 32]) -> String {
    let mut h = Sha256::new();
    h.update(IDENTIFIER_CONTEXT);
    h.update(scope);
    h.update(key);
    let d: [u8; 32] = h.finalize().into();
    format!("sixm:{}", &hex32(&d)[..IDENTIFIER_HEX])
}

#[cfg(test)]
mod tests {
    use super::*;

    const CH: ChannelId = [0xC4; 32];

    #[test]
    fn join_proofs_verify_only_for_their_scope_nonce_and_key() {
        let (m, scope, nonce) = ([1u8; 32], [2u8; 32], [3u8; 32]);
        let (key, sig) = sign_join(&m, &scope, &nonce, &CH);
        assert_eq!(key, scoped_public_key(&m, &scope));
        assert!(verify_join(&key, &sig, &scope, &nonce, &CH));
        assert!(!verify_join(&key, &sig, &scope, &[4; 32], &CH), "another nonce");
        assert!(!verify_join(&key, &sig, &scope, &nonce, &[8; 32]), "another channel");
        assert!(!verify_join(&key, &sig, &scope, &nonce, &[0; 32]), "no channel");
        assert!(!verify_join(&key, &sig, &[5; 32], &nonce, &CH), "another server");
        let (other, _) = sign_join(&[9; 32], &scope, &nonce, &CH);
        assert!(!verify_join(&other, &sig, &scope, &nonce, &CH), "another key");
        let mut bad = sig;
        bad[10] ^= 1;
        assert!(!verify_join(&key, &bad, &scope, &nonce, &CH), "a flipped bit");
        assert!(!verify_join(&[0; 32], &[0; 64], &scope, &nonce, &CH), "zero key and signature");
        // The identity key (small order) with a matching all-zero R/S style forgery must not pass.
        let mut ident = [0u8; 32];
        ident[0] = 1;
        assert!(!verify_join(&ident, &[0; 64], &scope, &nonce, &CH));
    }

    #[test]
    fn keys_and_identifiers_are_per_server_and_stable() {
        let m = [7u8; 32];
        let (a, b) = (scoped_public_key(&m, &[1; 32]), scoped_public_key(&m, &[2; 32]));
        assert_ne!(a, b, "two servers see two keys");
        assert_eq!(a, scoped_public_key(&m, &[1; 32]), "same seed, same server, same key");
        let id = sixm_identifier(&[1; 32], &a);
        assert!(id.starts_with("sixm:") && id.len() == 5 + IDENTIFIER_HEX, "{id}");
        assert!(id[5..].bytes().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        assert_eq!(id, sixm_identifier(&[1; 32], &a));
        assert_ne!(id, sixm_identifier(&[2; 32], &a));
    }

    #[test]
    fn directory_signatures_bind_key_path_and_body() {
        let m = [3u8; 32];
        let (key, sig) = sign_directory(&m, "/v1/heartbeat", b"{\"time\":1}");
        assert_eq!(key, directory_public_key(&m));
        assert!(verify_directory(&key, &sig, "/v1/heartbeat", b"{\"time\":1}"));
        assert!(!verify_directory(&key, &sig, "/v1/withdraw", b"{\"time\":1}"), "another request");
        assert!(!verify_directory(&key, &sig, "/v1/heartbeat", b"{\"time\":2}"), "another body");
        assert!(!verify_directory(&directory_public_key(&[4; 32]), &sig, "/v1/heartbeat", b"{\"time\":1}"), "another key");
        assert_ne!(key, scoped_public_key(&m, &[0; 32]), "not a key players see");
        // A join proof never passes as a directory request, whatever the bytes.
        let (jk, js) = sign_join(&m, &directory_scope(), &[0; 32], &CH);
        assert!(!verify_directory(&jk, &js, "", &[0; 32]));
    }

    #[test]
    fn channel_signatures_bind_the_server_key_and_the_channel() {
        let m = [3u8; 32];
        let (key, sig) = (server_public_key(&m), sign_channel(&m, &CH));
        assert!(verify_channel(&key, &sig, &CH));
        assert!(!verify_channel(&key, &sig, &[1; 32]), "another channel");
        assert!(!verify_channel(&server_public_key(&[4; 32]), &sig, &CH), "another server");
        assert!(!verify_channel(&[0; 32], &[0; 64], &CH), "a weak key");
        assert_eq!(key, sign_assets(&m, &[0; 32], &[0; 32]).0, "one key per server");
        assert_ne!(key, directory_public_key(&m));
        assert_eq!(fingerprint(&key).len(), 24);
        assert_ne!(fingerprint(&key), fingerprint(&server_public_key(&[4; 32])));
    }

    #[test]
    fn asset_signatures_bind_key_nonce_and_manifest() {
        let (m, nonce, digest) = ([3u8; 32], [5u8; 32], [6u8; 32]);
        let (key, sig) = sign_assets(&m, &nonce, &digest);
        assert!(verify_assets(&key, &sig, &nonce, &digest));
        assert!(!verify_assets(&key, &sig, &[7; 32], &digest), "an old answer");
        assert!(!verify_assets(&key, &sig, &nonce, &[7; 32]), "another manifest");
        assert!(!verify_assets(&sign_assets(&[4; 32], &nonce, &digest).0, &sig, &nonce, &digest), "another key");
        assert!(!verify_assets(&[0; 32], &[0; 64], &nonce, &digest), "a weak key");
        assert_ne!(key, directory_public_key(&m));
        let (jk, js) = sign_join(&m, &nonce, &digest, &CH);
        assert!(!verify_assets(&jk, &js, &nonce, &digest), "a join proof");
    }

    #[test]
    fn known_vector_and_salt_matters() {
        // SHA-256("abc")
        assert_eq!(hex32(&sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        let a = password_hash("pw", &[0; 16], &CH);
        assert_ne!(a, password_hash("pw", &[1; 16], &CH));
        assert_ne!(a, password_hash("px", &[0; 16], &CH));
        assert_ne!(a, password_hash("pw", &[0; 16], &[0; 32]));
        let mut joined = b"pw".to_vec();
        joined.extend_from_slice(&[0; 16]);
        joined.extend_from_slice(&CH);
        assert_eq!(a, sha256(&joined));
    }

    #[test]
    fn hex_round_trip() {
        let h = sha256(b"x");
        assert_eq!(parse_hex32(&hex32(&h)), Some(h));
        assert_eq!(parse_hex32(&hex32(&h).to_uppercase()), Some(h));
        assert_eq!(parse_hex32("12"), None);
        assert_eq!(parse_hex32(&"zz".repeat(32)), None);
    }
}
