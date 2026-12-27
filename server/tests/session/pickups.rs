//! SixM v0.2 (protocol 26): the server's pickups over the encoded wire: one player gets each, whatever the link
//! does, and everyone in the routing bucket, late joiners and players who move in ends up seeing the same ones.

use super::*;
use revived_net::proto::pickup::{Pickups, MAX_PICKUPS};
use revived_net::proto::VehicleState;
use revived_server::pickups::PickupError;
use revived_server::weapons::{WeaponChange, MAX_ARMOR, MAX_HEALTH};
use sixm_lua::{PickupChange, PickupReward, PickupSpec};

const FAR: [f64; 3] = [5000.0, 0.0, 0.0];

fn spec(x: f32, reward: PickupReward) -> PickupSpec {
    PickupSpec { hash: 1, model: 0xB0C5, pos: [x, 0.0, 10.0], heading: 45.0, reward, radius: 2.0, regen_ms: 0, once: false }
}

fn put(w: &mut World, bucket: u8, id: u32, s: PickupSpec) {
    assert_eq!(w.server.change_pickup(bucket, id, PickupChange::Create(s)), Ok(()));
}

/// Everyone stands at its place in `at` (x), or far away.
fn stand(w: &mut World, at: &[Option<f64>], steps: usize) {
    for _ in 0..steps {
        w.step(|ci, _| {
            let pos = at.get(ci).copied().flatten().map_or(FAR, |x| [x, 0.0, 10.0]);
            Some(PlayerState { pos, ..Default::default() })
        });
    }
}

fn seen(c: &Client) -> Pickups {
    let mut v = Pickups::default();
    for e in &c.events {
        if let LinkEvent::Event(ev) = e {
            v.apply(ev);
        }
    }
    v
}

/// What lies in `bucket`, as its players should see it.
fn lying(w: &World, bucket: u8) -> Vec<u32> {
    w.server.all_pickups().filter(|(b, _, p)| *b == bucket && p.taken_us.is_none()).map(|(_, id, _)| id).collect()
}

fn ids(c: &Client) -> Vec<u32> {
    seen(c).0.into_keys().collect()
}

fn ammo(w: &World, ci: usize, weapon: u32) -> Option<u16> {
    w.server.fighter(id_of(&w.clients[ci]))?.loadout.as_ref()?.weapons.get(&weapon).copied()
}

/// The newest loadout client `ci` was sent.
fn told_ammo(w: &World, ci: usize, weapon: u32) -> Option<u16> {
    w.clients[ci].events.iter().rev().find_map(|e| match e {
        LinkEvent::Event(Event::Loadout { weapons, .. }) => Some(weapons.iter().find(|(h, _)| *h == weapon).map(|(_, a)| *a)),
        _ => None,
    })?
}

fn vitals(w: &World, ci: usize) -> (u8, u8) {
    let f = w.server.fighter(id_of(&w.clients[ci])).unwrap();
    (f.health, f.armor)
}

#[test]
fn a_contested_pickup_goes_to_one_player_at_20_percent_loss_and_reordering() {
    let mut w = World::new(Config::default());
    w.loss = 0.2;
    w.reorder = true;
    for n in ["A", "B", "C", "D"] {
        w.add(cfg(n, ""));
    }
    stand(&mut w, &[], 60);
    for c in &mut w.clients {
        c.link.send_event(Event::Loadout { rev: 0, current: 0, weapons: vec![] });
    }
    stand(&mut w, &[], 10);
    // 40 pickups 10 m apart, each of its own weapon; all four players stand at each in turn.
    for i in 0..40u32 {
        put(&mut w, 0, i + 1, spec(i as f32 * 10.0, PickupReward::Weapon { weapon: 1000 + i, ammo: 12 }));
    }
    for i in 0..40 {
        stand(&mut w, &[Some(f64::from(i) * 10.0); 4], 4);
    }
    let late = w.add(cfg("Late", ""));
    // Collected ones come back for nobody.
    stand(&mut w, &[Some(0.0); 4], 200);
    let mut winners = std::collections::BTreeSet::new();
    for i in 0..40u32 {
        let got: Vec<usize> = (0..4).filter(|ci| ammo(&w, *ci, 1000 + i).is_some()).collect();
        assert_eq!(got.len(), 1, "pickup {i} went to {got:?}");
        assert_eq!(ammo(&w, got[0], 1000 + i), Some(12), "once");
        assert_eq!(told_ammo(&w, got[0], 1000 + i), Some(12), "its game heard");
        winners.extend(got);
    }
    assert!(winners.len() > 1, "the same player won every race: {winners:?}");
    assert_eq!(w.server.pickup_stats.collected, 40);
    for c in &w.clients {
        assert!(ids(c).is_empty());
    }
    let named = w.clients[late].events.iter().filter(|e| matches!(e, LinkEvent::Event(Event::Pickup { .. }))).count();
    assert_eq!(named, 0, "a late joiner doesn't hear of what is gone");
}

#[test]
fn everyone_sees_the_same_pickups_after_changes_loss_and_a_late_join() {
    let mut w = World::new(Config::default());
    w.loss = 0.2;
    w.reorder = true;
    for i in 0..MAX_PICKUPS as u32 {
        put(&mut w, 0, i + 1, spec(i as f32 * 10.0, PickupReward::Custom));
    }
    assert_eq!(w.server.change_pickup(0, 9999, PickupChange::Create(spec(0.0, PickupReward::Custom))), Err(PickupError::Full));
    let a = w.add(cfg("A", ""));
    stand(&mut w, &[], 40);
    let b = w.add(cfg("B", ""));
    stand(&mut w, &[], 15);
    // B's backlog is still on its way: some go, some go and come back.
    for i in 0..300u32 {
        w.server.change_pickup(0, i + 1, PickupChange::Remove).unwrap();
        if i % 3 == 0 {
            put(&mut w, 0, i + 1, spec(i as f32, PickupReward::Custom));
        }
    }
    stand(&mut w, &[Some(5110.0)], 600);
    let want = lying(&w, 0);
    assert_eq!(want.len(), MAX_PICKUPS - 200 - 1, "A took the last one");
    assert_eq!(ids(&w.clients[a]), want);
    assert_eq!(seen(&w.clients[a]), seen(&w.clients[b]));
    let one = seen(&w.clients[b]).0[&1];
    assert_eq!((one.model, one.pos, one.heading), (0xB0C5, [0.0, 0.0, 10.0], 45.0));
}

#[test]
fn a_collected_pickup_comes_back_on_time_and_an_ambient_one_never() {
    let mut w = World::new(Config::default());
    let a = w.add(cfg("A", ""));
    stand(&mut w, &[], 10);
    put(&mut w, 0, 1, PickupSpec { regen_ms: 2000, ..spec(0.0, PickupReward::Weapon { weapon: 7, ammo: 10 }) });
    put(&mut w, 0, 2, spec(0.0, PickupReward::Custom));
    put(&mut w, 0, 3, PickupSpec { once: true, regen_ms: 100, ..spec(0.0, PickupReward::Custom) });
    stand(&mut w, &[Some(0.5)], 3);
    assert_eq!(ammo(&w, a, 7), Some(10));
    assert!(lying(&w, 0).is_empty());
    assert_eq!(w.server.all_pickups().map(|p| p.1).collect::<Vec<_>>(), [1, 2], "the ambient one is gone for good");
    stand(&mut w, &[], 30); // 1.5 s
    assert!(ids(&w.clients[a]).is_empty());
    stand(&mut w, &[], 12); // 2.1 s
    assert_eq!(ids(&w.clients[a]), [1]);
    stand(&mut w, &[Some(0.5)], 3);
    assert_eq!(ammo(&w, a, 7), Some(20), "the same weapon again is more ammo");
    // A script brings one back at once.
    w.server.change_pickup(0, 2, PickupChange::Regenerate).unwrap();
    stand(&mut w, &[], 3);
    assert_eq!(ids(&w.clients[a]), [2]);
}

#[test]
fn only_a_living_player_on_foot_with_a_use_for_it_collects() {
    let mut w = World::new(Config::default());
    let a = w.add(cfg("A", ""));
    stand(&mut w, &[], 10);
    let id = id_of(&w.clients[a]);
    put(&mut w, 0, 1, spec(0.0, PickupReward::Health { amount: 50 }));
    put(&mut w, 0, 2, spec(0.0, PickupReward::Armour { amount: 30 }));
    put(&mut w, 0, 3, spec(0.0, PickupReward::Ammo { weapon: 0, ammo: 25 }));
    put(&mut w, 0, 4, spec(100.0, PickupReward::Custom));
    // Full health, full armour, nothing in hand.
    w.server.change_weapons(id, WeaponChange::SetArmor { armor: MAX_ARMOR });
    stand(&mut w, &[Some(0.0)], 5);
    assert_eq!(lying(&w, 0), [1, 2, 3, 4]);
    // Hurt: the health goes up by what the pickup gives, not over the top.
    w.server.change_weapons(id, WeaponChange::SetHealth { health: 180 });
    w.server.change_weapons(id, WeaponChange::SetArmor { armor: 10 });
    w.server.change_weapons(id, WeaponChange::Give { weapon: 7, ammo: 5, in_hand: true });
    stand(&mut w, &[Some(0.0)], 5);
    assert_eq!(vitals(&w, a), (MAX_HEALTH, 40));
    assert_eq!(ammo(&w, a, 7), Some(30));
    assert_eq!(lying(&w, 0), [4]);
    // Just out of reach, and in a car.
    stand(&mut w, &[Some(97.9)], 5);
    for _ in 0..5 {
        w.step(|_, _| Some(PlayerState { pos: [100.0, 0.0, 10.0], vehicle: Some(VehicleState::default()), ..Default::default() }));
    }
    assert_eq!(lying(&w, 0), [4]);
    // Dead, which counts once its game applied the server's newest health.
    let rev = w.server.fighter(id).unwrap().rev;
    w.clients[a].link.health_applied(rev);
    use revived_net::proto::flags;
    for _ in 0..5 {
        w.step(|_, _| {
            let mut s = PlayerState { pos: [100.0, 0.0, 10.0], ..Default::default() };
            s.set(flags::DEAD, true);
            Some(s)
        });
    }
    assert!(!w.server.fighter(id).unwrap().alive());
    assert_eq!(lying(&w, 0), [4]);
    assert!(w.server.change_weapons(id, WeaponChange::Revive));
    stand(&mut w, &[Some(100.0)], 5);
    assert!(lying(&w, 0).is_empty());
}

#[test]
fn pickups_stay_in_their_routing_bucket() {
    let mut w = World::new(Config::default());
    let (mover, stay) = (w.add(cfg("Mover", "")), w.add(cfg("Stay", "")));
    stand(&mut w, &[], 10);
    put(&mut w, 0, 1, spec(0.0, PickupReward::Custom));
    put(&mut w, 0, 2, spec(500.0, PickupReward::Custom));
    put(&mut w, 2, 3, spec(500.0, PickupReward::Custom));
    stand(&mut w, &[], 5);
    assert_eq!(ids(&w.clients[mover]), [1, 2]);
    let id = id_of(&w.clients[mover]);
    assert!(w.server.set_player_bucket(id, 2, w.now));
    stand(&mut w, &[], 10);
    assert_eq!(ids(&w.clients[mover]), [3]);
    // It stands at bucket 0's pickup and takes nothing there.
    stand(&mut w, &[Some(0.0)], 5);
    assert_eq!(lying(&w, 0), [1, 2]);
    // Pickup 2 moves to the mover's bucket, and is no longer in the other.
    assert_eq!(w.server.change_pickup(0, 2, PickupChange::Move(2)), Ok(()));
    assert_eq!(w.server.change_pickup(0, 2, PickupChange::Remove), Err(PickupError::Unknown));
    stand(&mut w, &[], 5);
    assert_eq!(ids(&w.clients[mover]), [2, 3]);
    assert_eq!(ids(&w.clients[stay]), [1]);
    // Collected there; back in bucket 0 it sees that one's.
    stand(&mut w, &[Some(500.0), None], 5);
    assert!(lying(&w, 2).is_empty());
    assert!(w.server.set_player_bucket(id, 0, w.now));
    stand(&mut w, &[], 10);
    assert_eq!(ids(&w.clients[mover]), [1]);
}

#[test]
fn clients_cannot_make_or_take_pickups_and_bad_values_are_refused() {
    let mut w = World::new(Config::default());
    let (a, b) = (w.add(cfg("A", "")), w.add(cfg("B", "")));
    stand(&mut w, &[], 10);
    put(&mut w, 0, 1, spec(0.0, PickupReward::Custom));
    let dropped = w.server.dropped_events;
    w.clients[a].link.send_event(Event::PickupOut { id: 1 });
    w.clients[a].link.send_event(Event::Pickup { id: 2, model: 1, pos: [0.0; 3], heading: 0.0 });
    stand(&mut w, &[], 5);
    assert_eq!(w.server.dropped_events, dropped + 2);
    assert_eq!(ids(&w.clients[b]), [1]);
    let mut create = |s: PickupSpec| w.server.change_pickup(0, 5, PickupChange::Create(s));
    let good = spec(0.0, PickupReward::Custom);
    assert_eq!(create(PickupSpec { pos: [f32::NAN, 0.0, 0.0], ..good }), Err(PickupError::BadValue));
    assert_eq!(create(PickupSpec { heading: 360.0, ..good }), Err(PickupError::BadValue));
    assert_eq!(create(PickupSpec { radius: f32::NAN, ..good }), Err(PickupError::BadValue));
    assert_eq!(w.server.change_pickup(0, 1, PickupChange::Create(good)), Err(PickupError::Exists));
    assert_eq!(w.server.change_pickup(0, 1, PickupChange::Radius(0.0)), Err(PickupError::BadValue));
}

/// A joiner still waiting for the pickups gets them all when a script turns the bucket's population off and on.
#[test]
fn a_population_switch_during_a_join_loses_no_pickups() {
    let mut w = World::new(Config::default());
    for i in 1..=200 {
        put(&mut w, 0, i, spec(5000.0, PickupReward::Custom));
    }
    let a = w.add(cfg("A", ""));
    stand(&mut w, &[Some(0.0)], 6);
    assert!(ids(&w.clients[a]).len() < 200, "still on their way");
    assert!(w.server.set_population(0, false) && w.server.set_population(0, true));
    stand(&mut w, &[Some(0.0)], 100);
    assert_eq!(ids(&w.clients[a]).len(), 200);
}

/// Standing in a pile claims a few at a time, and gets them all.
#[test]
fn a_pile_of_pickups_is_collected_over_several_reports() {
    let mut w = World::new(Config::default());
    for i in 1..=30 {
        put(&mut w, 0, i, spec(0.0, PickupReward::Custom));
    }
    w.add(cfg("A", ""));
    let mut left = 30;
    for _ in 0..60 {
        stand(&mut w, &[Some(0.0)], 1);
        let now = lying(&w, 0).len();
        assert!(left - now <= 16, "{left} to {now} in one step");
        left = now;
    }
    assert_eq!(left, 0);
}

/// The real game reports a death with the DEAD flag only, never having taken the server's health.
#[test]
fn a_body_lying_at_a_pickup_collects_nothing() {
    use revived_net::proto::flags;
    let mut w = World::new(Config::default());
    w.add(cfg("A", ""));
    stand(&mut w, &[], 10);
    put(&mut w, 0, 1, spec(0.0, PickupReward::Custom));
    for _ in 0..10 {
        w.step(|_, _| {
            let mut s = PlayerState { pos: [0.0, 0.0, 10.0], ..Default::default() };
            s.set(flags::DEAD, true);
            Some(s)
        });
    }
    assert_eq!(lying(&w, 0), [1]);
    stand(&mut w, &[Some(0.0)], 5);
    assert!(lying(&w, 0).is_empty());
}

/// Ammo goes to the weapon the game shows in the player's hand, if the server knows of it: no game reports a loadout.
#[test]
fn ammo_is_for_the_weapon_the_player_shows_in_hand() {
    let mut w = World::new(Config::default());
    let a = w.add(cfg("A", ""));
    stand(&mut w, &[], 10);
    put(&mut w, 0, 1, spec(0.0, PickupReward::Weapon { weapon: 7, ammo: 5 }));
    stand(&mut w, &[Some(0.0)], 5);
    assert_eq!(ammo(&w, a, 7), Some(5));
    put(&mut w, 0, 2, spec(0.0, PickupReward::Ammo { weapon: 0, ammo: 25 }));
    let hold = |w: &mut World, weapon| {
        for _ in 0..5 {
            w.step(|_, _| Some(PlayerState { pos: [0.0, 0.0, 10.0], weapon, ..Default::default() }));
        }
    };
    hold(&mut w, 0);
    hold(&mut w, 99);
    assert_eq!(lying(&w, 0), [2], "nothing in hand, then a weapon the server never gave");
    hold(&mut w, 7);
    assert!(lying(&w, 0).is_empty());
    assert_eq!(ammo(&w, a, 7), Some(30));
}
