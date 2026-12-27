//! SixM v0.3: identity proofs on join (docs/protocol.md "Player identity"): forged and replayed proofs, two players
//! with one name, the same key coming back, and identifiers as ACE principals.

use super::*;
use revived_net::proto::{sixm_identifier, Message, AUTH_CHALLENGE_TTL_US};
use revived_server::config::perms::{Perms, Role, RolesConfig};
use revived_server::PLAYER_TIMEOUT_US;

const SCOPE: [u8; 32] = [0x5c; 32];

fn world() -> World {
    World::new(Config { identity_scope: Some(SCOPE), ..Config::default() })
}

/// Sends `p` to the server from `from` and returns its answers to that address.
fn ask(w: &mut World, p: Packet, from: SocketAddr) -> Vec<Packet> {
    w.server.handle(p, from, w.now).into_iter().filter(|(_, a)| *a == from).map(|(p, _)| p).collect()
}

fn hello(name: &str) -> Packet {
    revived_net::raw(Message::Hello { name: name.into(), password_hash: [0; 32], version: V, exe_sha256: [7; 32] })
}

/// The challenge the server answers a Hello from `from` with.
fn challenge(w: &mut World, name: &str, from: SocketAddr) -> [u8; 32] {
    match ask(w, hello(name), from).remove(0).msg {
        Message::AuthChallenge { scope, nonce } => {
            assert_eq!(scope, SCOPE);
            nonce
        }
        m => panic!("expected a challenge, got {m:?}"),
    }
}

fn proof(id: &Identity, nonce: [u8; 32]) -> Packet {
    let (key, signature) = id.sign(&SCOPE, &nonce, &[0; 32]);
    revived_net::raw(Message::AuthProof { nonce, key, signature, game_host: Default::default() })
}

fn refused(answers: &[Packet]) -> Option<RefuseReason> {
    answers.iter().find_map(|p| match p.msg {
        Message::Refuse { reason, .. } => Some(reason),
        _ => None,
    })
}

fn welcomed(answers: &[Packet]) -> bool {
    answers.iter().any(|p| matches!(p.msg, Message::Welcome { .. }))
}

#[test]
fn a_join_without_a_valid_proof_is_never_admitted() {
    let mut w = world();
    let me = Identity::for_bot("mallory");
    let from = addr(50);
    // A flipped bit in the signature.
    let nonce = challenge(&mut w, "mallory", from);
    let mut p = proof(&me, nonce);
    if let Message::AuthProof { signature, .. } = &mut p.msg {
        signature[3] ^= 0x40;
    }
    assert_eq!(refused(&ask(&mut w, p, from)), Some(RefuseReason::Identity));
    // Someone else's public key with my signature: claiming their identity.
    let victim = Identity::for_bot("victim");
    let nonce = challenge(&mut w, "mallory", from);
    let (_, signature) = me.sign(&SCOPE, &nonce, &[0; 32]);
    let p = revived_net::raw(Message::AuthProof { nonce, key: victim.public_key(&SCOPE), signature, game_host: Default::default() });
    assert_eq!(refused(&ask(&mut w, p, from)), Some(RefuseReason::Identity));
    // Signed for another server (scope): useless here.
    let nonce = challenge(&mut w, "mallory", from);
    let (key, signature) = me.sign(&[1; 32], &nonce, &[0; 32]);
    let p = revived_net::raw(Message::AuthProof { nonce, key, signature, game_host: Default::default() });
    assert_eq!(refused(&ask(&mut w, p, from)), Some(RefuseReason::Identity));
    // All zeros, and a proof nobody asked this address for.
    let nonce = challenge(&mut w, "mallory", from);
    let p = revived_net::raw(Message::AuthProof { nonce, key: [0; 32], signature: [0; 64], game_host: Default::default() });
    assert_eq!(refused(&ask(&mut w, p, from)), Some(RefuseReason::Identity));
    assert!(ask(&mut w, proof(&me, [9; 32]), addr(51)).is_empty(), "no challenge out: ignored");
    assert_eq!(w.server.player_count(), 0);
    // Each refusal used its challenge up: the same proof again is no good either.
    let nonce = challenge(&mut w, "mallory", from);
    let good = proof(&me, nonce);
    assert!(welcomed(&ask(&mut w, good, from)));
    assert_eq!(w.server.player_count(), 1);
}

#[test]
fn a_replayed_proof_never_joins() {
    let mut w = world();
    let alice = Identity::for_bot("alice");
    let (a, eve) = (addr(60), addr(61));
    let nonce = challenge(&mut w, "alice", a);
    let captured = proof(&alice, nonce);
    assert!(welcomed(&ask(&mut w, captured.clone(), a)));
    // From another address, while alice plays: nobody challenged that address.
    assert!(ask(&mut w, captured.clone(), eve).is_empty());
    // eve asks for a challenge of her own and answers it with alice's old proof: asked again, not let in.
    let fresh = challenge(&mut w, "alice", eve);
    let again = ask(&mut w, captured.clone(), eve);
    assert!(matches!(again[0].msg, Message::AuthChallenge { nonce, .. } if nonce == fresh), "{again:?}");
    // alice leaves (times out); the captured proof from her own address doesn't bring "her" back.
    w.now += PLAYER_TIMEOUT_US + TICK_US;
    w.server.tick(w.now);
    assert_eq!(w.server.player_count(), 0);
    assert!(ask(&mut w, captured.clone(), a).is_empty(), "its challenge was used once");
    // Even with a challenge out for that address, the old nonce is not the current one.
    let current = challenge(&mut w, "alice", a);
    assert_ne!(current, nonce, "every challenge is fresh");
    let r = ask(&mut w, captured, a);
    assert!(!welcomed(&r) && w.server.player_count() == 0, "{r:?}");
}

#[test]
fn a_challenge_expires() {
    let mut w = world();
    let me = Identity::for_bot("slow");
    let from = addr(70);
    let nonce = challenge(&mut w, "slow", from);
    // A resent Hello within the time gets the same challenge (it was lost, not refused).
    assert_eq!(challenge(&mut w, "slow", from), nonce);
    w.now += AUTH_CHALLENGE_TTL_US;
    assert_eq!(refused(&ask(&mut w, proof(&me, nonce), from)), Some(RefuseReason::Identity));
    assert_eq!(w.server.player_count(), 0);
}

#[test]
fn two_players_with_one_name_are_two_identities() {
    let mut w = world();
    let a = w.add(cfg("sam", ""));
    w.run(5);
    let first = w.server.identifiers(1).unwrap().to_vec();
    assert_eq!(first[0], Identity::for_bot("sam").identifier(&SCOPE));
    assert_eq!(first[0], sixm_identifier(&SCOPE, &Identity::for_bot("sam").public_key(&SCOPE)));
    assert_eq!(first[1], "ip:127.0.0.1");
    assert_eq!(first[2], first[0].replace("sixm:", "license:"), "the type FiveM scripts ask for");
    // Another key under the same name, live sam: refused.
    let other = ClientConfig { identity: Identity::for_bot("someone else"), ..cfg("Sam", "") };
    let b = w.add(other.clone());
    w.run(5);
    assert!(matches!(w.clients[b].link.state(), LinkState::Refused { reason: RefuseReason::NameTaken, .. }));
    // sam has gone silent for a while (a crash): a different key still doesn't take his place.
    w.clients[a].cut = true;
    w.run(30);
    let c = w.add(other.clone());
    w.run(5);
    assert!(matches!(w.clients[c].link.state(), LinkState::Refused { reason: RefuseReason::NameTaken, .. }));
    // Once sam is gone the name is free, but it is someone else: another identifier.
    w.run(200);
    assert_eq!(w.server.player_count(), 0);
    let d = w.add(other);
    w.run(5);
    let id = w.clients[d].link.player_id().expect("joined");
    let second = w.server.identifiers(id).unwrap();
    assert_ne!(second[0], first[0]);

    // Roles bound to the identifier follow the key, not the name.
    let mut roles = RolesConfig::default();
    roles.set("ace", &format!("add_principal identifier.{} group.admin", first[0])).unwrap();
    let mut perms = Perms::new(roles);
    perms.bind("Sam", second);
    assert_eq!(perms.role("sam"), Role::Player, "the second Sam is not the admin");
    perms.leave("Sam");
    perms.bind("sam", &first);
    assert_eq!(perms.role("sam"), Role::Admin);
    assert!(perms.principals("sam").contains(&format!("identifier.{}", first[0])));
    assert!(perms.has("sam", "players.kick"));
    perms.leave("sam");
    assert_eq!(perms.role("sam"), Role::Player, "unbound on leave: the name alone is nobody");
}

#[test]
fn the_same_key_comes_back_as_the_same_player() {
    let mut w = world();
    let a = w.add(cfg("ann", ""));
    w.add(cfg("ben", ""));
    w.run(5);
    let before = w.server.identifiers(1).unwrap().to_vec();
    // A second game with ann's key while she plays: one identity plays once.
    let twin = w.add(ClientConfig { name: "ann2".into(), ..cfg("ann", "") });
    w.run(45); // refused once it is clear that the first one goes on playing
    assert!(matches!(w.clients[twin].link.state(), LinkState::Refused { reason: RefuseReason::Identity, .. }));
    // ann's game crashes and comes back from a new port (and a new name): it replaces her old self at once.
    w.clients[a].cut = true;
    w.clients[twin].cut = true;
    w.run(30);
    let back = w.add(ClientConfig { name: "Ann (again)".into(), ..cfg("ann", "") });
    w.run(5);
    let id = w.clients[back].link.player_id().expect("rejoined");
    assert_eq!(w.server.player_count(), 2);
    assert_eq!(w.server.identifiers(id).unwrap()[0], before[0], "same key, same identifier");
    // The same client restarting at the same address picks its player up with a new session.
    let session = w.clients[back].link.conn().session;
    w.clients[back].link = ClientLink::new(ClientConfig { name: "Ann (again)".into(), ..cfg("ann", "") });
    w.clients[back].events.clear();
    w.run(5);
    assert_eq!(w.clients[back].link.player_id(), Some(id));
    assert_ne!(w.clients[back].link.conn().session, session);
    // Another key from that address is someone else, who can't push out a player still there (protocol 27). Once it has
    // gone quiet the new one joins as itself.
    let stranger = || ClientLink::new(ClientConfig { identity: Identity::for_bot("stranger"), ..cfg("Ann (again)", "") });
    w.clients[back].link = stranger();
    w.run(5);
    assert!(matches!(w.clients[back].link.state(), LinkState::Refused { reason: RefuseReason::Identity, .. }));
    assert_eq!(w.server.identifiers(id).unwrap()[0], before[0], "ann is still in");
    w.run(25);
    w.clients[back].link = stranger();
    w.run(5);
    let id2 = w.clients[back].link.player_id().expect("joined");
    assert_ne!(w.server.identifiers(id2).unwrap()[0], before[0]);
    assert_eq!(w.server.player_count(), 2);
    // Another server (scope) knows the same key by another identifier.
    assert_ne!(Identity::for_bot("ann").identifier(&[1; 32]), before[0]);
}

#[test]
fn joins_with_proofs_survive_heavy_loss() {
    // Whether one join makes it in time is up to the dice: over 200 seeds, 3 of 400 did not.
    let mut late = 0;
    for seed in 1..=20u64 {
        let mut w = World::new(Config { password: "pw".into(), identity_scope: Some(SCOPE), ..Config::default() });
        w.loss = 0.4;
        w.reorder = true;
        w.rng ^= seed.wrapping_mul(0x2545_F491_4F6C_DD1D);
        let a = w.add(cfg("alice", "pw"));
        let b = w.add(cfg("bob", "pw"));
        w.run(190); // just inside the client's 10 s give-up
        let waiting = [a, b].iter().filter(|c| w.clients[**c].link.player_id().is_none()).count();
        if waiting > 0 {
            late += waiting;
            continue;
        }
        assert_eq!(w.server.player_count(), 2);
        assert!(w.clients[a].link.server_identifier().is_some_and(|i| i == Identity::for_bot("alice").identifier(&SCOPE)));
    }
    assert!(late <= 2, "{late} of 40 joins took over 9.5 s");
}

#[test]
fn one_identity_plays_once_across_worlds() {
    let mut w = World::new(Config { identity_scope: Some(SCOPE), ..Config::parse("bucket.1 = \"Ari\"").unwrap() });
    let ari = w.add(cfg("Ari", ""));
    w.run(5);
    assert_eq!(w.server.world_of(w.clients[ari].link.player_id().unwrap()), Some(1));
    let alt = w.add(ClientConfig { name: "Bo".into(), ..cfg("Ari", "") });
    w.run(45); // refused once it is clear that the first one goes on playing
    assert!(matches!(w.clients[alt].link.state(), LinkState::Refused { reason: RefuseReason::Identity, .. }));
    assert_eq!(w.server.player_count(), 1);
}

/// Soak find: a Refuse (Full) for a proof got lost, and the client's resent proof met silence until it gave up.
/// It hears the same Refuse again; a stranger replaying that proof from elsewhere still hears nothing.
#[test]
fn a_lost_refusal_is_said_again() {
    let mut w = World::new(Config { identity_scope: Some(SCOPE), max_players: 1, ..Config::default() });
    w.add(cfg("in", ""));
    w.run(5);
    let me = Identity::for_bot("late");
    let from = addr(80);
    let nonce = challenge(&mut w, "late", from);
    let p = proof(&me, nonce);
    assert_eq!(refused(&ask(&mut w, p.clone(), from)), Some(RefuseReason::Full));
    w.now += 500_000;
    assert_eq!(refused(&ask(&mut w, p.clone(), from)), Some(RefuseReason::Full), "resent proof");
    assert!(ask(&mut w, p, addr(81)).is_empty());
    // And end to end, over a link that drops a third of everything: every refused client learns why.
    for seed in 1..=10u64 {
        let mut w = World::new(Config { identity_scope: Some(SCOPE), max_players: 1, ..Config::default() });
        w.add(cfg("in", ""));
        w.run(5);
        w.loss = 0.35;
        w.rng ^= seed.wrapping_mul(0x2545_F491_4F6C_DD1D);
        let late = w.add(cfg("late", ""));
        w.run(190);
        assert!(matches!(w.clients[late].link.state(), LinkState::Refused { reason: RefuseReason::Full, .. }), "seed {seed}: {:?}", w.clients[late].link.state());
    }
}
