//! SixM: everything that is sent at all, sent in one routing bucket while two players stand at the same spot in
//! another: they hear nothing of it. What is global by design is the list in `global_by_design`, and in
//! docs/sixm/routing-buckets.md.

use super::*;
use revived_net::proto::sound::SoundAt;
use revived_net::proto::{map, net_kind, veh_class, AmbientEntity, AmbientKind, BagId, EntityRef, EntityWrite, NetId, PlayerOrder, Value};
use revived_server::netevent::EventTarget;
use revived_server::voice::ChannelMode;
use revived_server::weapons::WeaponChange;
use sixm_lua::{PickupChange, PickupReward, PickupSpec};

/// 0 and 1 are in the bucket where things happen, 2 and 3 in the other; all stand together.
struct Pair {
    w: World,
    ids: Vec<u8>,
    bucket: u8,
    seen: Vec<usize>,
}

type Is = fn(&LinkEvent) -> bool;

macro_rules! ev {
    ($($p:pat_param)|+) => { |e: &LinkEvent| matches!(e, $(LinkEvent::Event($p))|+) };
}

impl Pair {
    fn new(config: &str, bucket: u8, other: u8) -> Pair {
        let mut w = World::new(Config::parse(&format!("ambient = true\n{config}")).unwrap());
        for n in ["Ari", "Bea", "Cam", "Dee"] {
            w.add(cfg(n, ""));
        }
        let mut p = Pair { w, ids: Vec::new(), bucket, seen: vec![0; 4] };
        p.steps(10);
        p.ids = p.w.clients.iter().map(id_of).collect();
        for (i, id) in p.ids.clone().into_iter().enumerate() {
            p.w.server.set_player_bucket(id, if i < 2 { bucket } else { other }, p.w.now);
        }
        for i in 0..4 {
            p.send(i, Event::Loadout { rev: 0, current: 0x77, weapons: vec![(0x77, 30)] });
        }
        p.steps(60);
        p.quiet();
        p
    }

    fn steps(&mut self, n: usize) {
        for _ in 0..n {
            self.w.step(|i, _| Some(PlayerState { pos: [i as f64, 0.0, 10.0], ..Default::default() }));
        }
    }

    fn send(&mut self, i: usize, ev: Event) {
        self.w.clients[i].link.send_event(ev);
    }

    fn quiet(&mut self) {
        self.seen = self.w.clients.iter().map(|c| c.events.len()).collect();
    }

    fn news(&self, i: usize) -> &[LinkEvent] {
        &self.w.clients[i].events[self.seen[i]..]
    }

    /// Something happened: player `hears` of the same bucket got what `is` names, and the other bucket nothing but its
    /// own players' movement and the clock.
    fn stays_in(&mut self, what: &str, hears: usize, is: Is) {
        self.steps(8);
        assert!(self.news(hears).iter().any(is), "{what}: not even heard in bucket {}: {:?}", self.bucket, self.news(hears));
        self.nothing_crossed(what);
        self.quiet();
    }

    fn nothing_crossed(&self, what: &str) {
        for i in [2, 3] {
            for e in self.news(i) {
                let fine = match e {
                    LinkEvent::Snapshot { players, .. } => players.iter().all(|p| self.ids[2..].contains(&p.id)),
                    LinkEvent::Event(Event::Clock { .. }) => true,
                    _ => false,
                };
                assert!(fine, "{what} of bucket {} reached another: {e:?}", self.bucket);
            }
        }
    }
}

fn everything_stays_in(bucket: u8, other: u8, config: &str) {
    let mut p = Pair::new(config, bucket, other);
    let (ari, bea, at) = (p.ids[0], p.ids[1], [1.0f32, 0.0, 10.0]);
    let place = at.map(f64::from);

    // Script and latent events.
    let to = EventTarget::Bucket(bucket);
    assert_eq!(p.w.server.trigger_client_event(to, "sixm:here", &[0x90]), Ok(2));
    p.stays_in("a script event", 1, ev!(Event::ScriptEvent { .. }));
    assert_eq!(p.w.server.trigger_client_event(EventTarget::Player(bea), "sixm:you", &[0x90]), Ok(1));
    p.stays_in("a script event for one player", 1, ev!(Event::ScriptEvent { .. }));
    assert_eq!(p.w.server.trigger_latent_client_event(to, 1, "sixm:slow", vec![0x90; 3000], 100_000), Ok(2));
    p.stays_in("a latent event", 1, ev!(Event::Latent { .. }));

    // Entities, their state, and players' state.
    let car = p.w.server.create_entity_in(bucket, net_kind::VEHICLE, 7, place, 0.0, p.w.now).unwrap();
    p.stays_in("an entity", 1, ev!(Event::NetSpawn { .. }));
    p.w.server.set_state(bucket, BagId::Entity(car), "fuel", Some(Value::Int(1)), true).unwrap();
    p.stays_in("entity state", 1, ev!(Event::StateSet { .. }));
    p.w.server.set_state(0, BagId::Player(ari), "job", Some(Value::Int(1)), true).unwrap();
    p.stays_in("player state", 1, ev!(Event::StateSet { .. }));
    p.send(0, Event::StateWrite { bag: BagId::Player(ari), key: "mood".into(), value: Some(Value::Int(1)) });
    p.stays_in("state a player writes", 1, ev!(Event::StateSet { .. }));
    p.w.server.move_entity_in(bucket, car, Some([5.0, 0.0, 10.0]), None, p.w.now);
    p.stays_in("an entity's move", 1, |e| matches!(e, LinkEvent::Entities { .. }));
    let e = p.w.server.entity_in(bucket, car).unwrap();
    let (epoch, owner) = (e.epoch, p.ids.iter().position(|i| *i == e.owner).unwrap());
    let write = EntityWrite { net: car, epoch, pos: [6.0, 0.0, 10.0], rot: [0.0, 0.0, 0.0, 1.0], ..Default::default() };
    for q in p.w.clients[owner].link.send_entities(&[write], p.w.now) {
        let a = p.w.clients[owner].addr;
        p.w.put(None, a, q);
    }
    p.stays_in("an owner's write", 1 - owner, |e| matches!(e, LinkEvent::Entities { .. }));
    p.w.server.set_vehicle_in(bucket, car, revived_server::netid::VehicleInfo { class: veh_class::HELI, ext: Default::default(), engine: NetId::NONE });
    p.stays_in("vehicle state", 1, ev!(Event::NetVehicle { .. }));
    // SixM v0.2 (protocol 38): damage, parts, plates and dents, by scripts and by players.
    use revived_net::proto::car::{CarRef, Change, Dents, Plate};
    use revived_server::cars::CarEdit;
    let bent = Dents { groups: vec![1], points: vec![[1.0; 3]] }.pack().unwrap();
    assert!(p.w.server.edit_car(bucket, car, CarEdit::Change(Change::DoorBroken(1))));
    p.stays_in("a car's damage", 1 - owner, ev!(Event::CarCondition { .. }));
    assert!(p.w.server.edit_car(bucket, car, CarEdit::Change(Change::Fix)));
    p.stays_in("what an owner is to do", owner, ev!(Event::CarSet { .. }));
    assert!(p.w.server.edit_car(bucket, car, CarEdit::Parts(vec![4])));
    p.stays_in("a car's parts", 1, ev!(Event::CarParts { .. }));
    assert!(p.w.server.edit_car(bucket, car, CarEdit::Dents(bent.clone())));
    p.stays_in("a car's dents", 1, ev!(Event::CarDents { .. }));
    p.send(0, Event::CarPlate { car: CarRef::Player { id: 0, model: 5 }, rev: 0, plate: Plate::new("ARI") });
    p.stays_in("a player's number plate", 1, ev!(Event::CarPlate { .. }));
    p.send(0, Event::CarDents { car: CarRef::Player { id: 0, model: 5 }, rev: 0, part: 0, parts: 1, data: bent });
    p.stays_in("a player's dents", 1, ev!(Event::CarDents { .. }));
    p.send(0, Event::NetCreate { req: 3, kind: net_kind::OBJECT, model: 9, pos: at });
    p.stays_in("a player's entity", 1, ev!(Event::NetSpawn { .. }));

    // Animations, scenarios and attachments, by players and by scripts.
    let me = EntityRef::Player(ari);
    let anim = |ped| Event::Anim { id: 0, ped, dict: "d".into(), name: "n".into(), blend_in: 8.0, blend_out: 8.0, duration_ms: -1, flags: 1, rate: 0.0 };
    p.send(0, anim(me));
    p.stays_in("a player's animation", 1, ev!(Event::Anim { .. }));
    assert!(p.w.server.script_anim(bucket, Event::Scenario { id: 0, ped: me, name: "SMOKE".into(), pos: at, heading: 0.0, flags: 0 }, p.w.now));
    p.stays_in("a scenario", 1, ev!(Event::Scenario { .. }));
    assert!(p.w.server.script_anim(bucket, Event::Attach { id: 0, entity: EntityRef::Net(car), to: me, bone: 0, offset: [0.0; 3], rot: [0.0; 3], flags: 0 }, p.w.now));
    p.stays_in("an attachment", 1, ev!(Event::Attach { .. }));
    assert!(p.w.server.delete_entity_in(bucket, car, p.w.now));
    p.stays_in("a deletion", 1, ev!(Event::NetDelete { .. }));

    // Chat and voice, also over a channel that players of both are in.
    p.send(0, Event::Chat { id: 0, text: "hello".into() });
    p.stays_in("chat", 1, ev!(Event::Chat { .. }));
    let chans = p.w.server.voice_channels();
    let flat = chans.lock().unwrap().create(ChannelMode::NonSpatial, 0.0);
    p.ids.iter().for_each(|id| assert!(chans.lock().unwrap().add(flat, *id)));
    p.steps(4);
    p.quiet(); // each hears that it is on a channel now
    for seq in 1..4 {
        let (a, q) = (p.w.clients[0].addr, p.w.clients[0].link.send_voice(0, seq, vec![1, 2]).expect("joined"));
        p.w.put(None, a, q);
    }
    p.stays_in("voice", 1, |e| matches!(e, LinkEvent::Voice { .. }));

    // Weapons, wounds and deaths.
    p.send(0, Event::Shot { id: 0, origin: [0.0, 0.0, 11.0], dir: [1.0, 0.0, 0.0], weapon: 0x77 });
    p.stays_in("a shot", 1, ev!(Event::Shot { .. }));
    p.send(0, Event::Hit { id: 0, target: bea, damage: 20, weapon: 0x77, component: 0, flags: 0, time_ms: 0 });
    p.stays_in("a wound", 0, ev!(Event::Health { .. }));
    p.send(0, Event::Projectile { id: 0, weapon: 9, model: 10, origin: [0.0, 0.0, 11.0], vel: [0.0, 20.0, 5.0] });
    p.stays_in("a projectile", 1, ev!(Event::Projectile { .. }));
    p.w.server.change_weapons(ari, WeaponChange::SetArmor { armor: 50 });
    p.stays_in("armor", 1, ev!(Event::Health { .. }));
    p.send(0, Event::WeaponLook { id: 0, weapon: 0x77, items: vec![1] });
    p.stays_in("a weapon's looks", 1, ev!(Event::WeaponLook { .. }));
    p.send(0, Event::BackWeapons { id: 0, weapons: vec![0x77] });
    p.stays_in("guns on the back", 1, ev!(Event::BackWeapons { .. }));

    // Effects and sounds.
    p.send(0, Event::Explosion { id: 0, kind: 2, pos: place, scale: 1.0, shake: 0.5, flags: 1, owner: 0 });
    p.stays_in("a player's explosion", 1, ev!(Event::Explosion { .. }));
    assert!(p.w.server.add_explosion(bucket, 2, place, 1.0, 0.0, true, false, 0));
    p.stays_in("a script's explosion", 1, ev!(Event::Explosion { .. }));
    p.send(0, Event::Fire { id: 0, fire: 0, handle: 5, pos: place, children: 0, gas: false });
    p.stays_in("a player's fire", 1, ev!(Event::Fire { .. }));
    let fire = p.w.server.start_fire(bucket, place, 0, false, p.w.now).unwrap();
    p.stays_in("a script's fire", 1, ev!(Event::Fire { .. }));
    p.w.server.remove_fire(bucket, fire);
    p.stays_in("a fire put out", 1, ev!(Event::FireOut { .. }));
    p.w.server.clear_fires(bucket, place, 100.0);
    p.stays_in("fires cleared", 1, ev!(Event::FireClear { .. }));
    p.send(0, Event::Ptfx { id: 0, handle: 1, asset: 1, effect: 2, pos: place, rot: [0.0; 3], scale: 1.0, entity: 0, axis: 0, flags: 0 });
    p.stays_in("a particle effect", 1, ev!(Event::Ptfx { .. }));
    p.send(0, Event::SoundPlay { id: 0, sound: 1, at: SoundAt::Coord(at), name: "beep".into(), set: "set".into(), range: 50.0 });
    p.stays_in("a sound", 1, ev!(Event::SoundPlay { .. }));

    // Pickups, map state, wanted levels, orders.
    let pickup = PickupSpec { hash: 1, radius: 2.0, regen_ms: 0, once: false, model: 5, pos: at, heading: 0.0, reward: PickupReward::Health { amount: 10 } };
    p.w.server.change_pickup(bucket, 900, PickupChange::Create(pickup)).unwrap();
    p.stays_in("a pickup", 1, ev!(Event::Pickup { .. } | Event::PickupOut { .. }));
    p.w.server.set_map_ipl(bucket, "some_ipl", map::map_state::ACTIVE).unwrap();
    p.w.server.set_map_entity_set(bucket, at, "some_set", map::map_state::ACTIVE).unwrap();
    p.w.server.add_map_door(bucket, 77, 8, at).unwrap();
    p.stays_in("map state", 1, ev!(Event::MapIpl { .. } | Event::MapEntitySet { .. } | Event::MapDoor { .. }));
    assert!(p.w.server.set_player_wanted(ari, 3));
    p.stays_in("a wanted level", 1, ev!(Event::Wanted { .. }));
    p.w.server.set_max_wanted(bucket, 2);
    p.w.server.set_dispatch(bucket, 1, false);
    p.stays_in("wanted rules", 1, ev!(Event::WantedRules { .. }));
    assert!(p.w.server.order_player(bea, PlayerOrder::Freeze { on: true }, "test", p.w.now));
    p.stays_in("an order", 1, ev!(Event::PlayerOrder { .. }));

    // The rest of what players' games tell each other.
    p.send(0, Event::Outfit { id: 0, items: vec![[1, 2]] });
    p.stays_in("clothes", 1, ev!(Event::Outfit { .. }));
    p.send(0, Event::Sit { id: 0, scenario: 5 });
    p.stays_in("sitting", 1, ev!(Event::Sit { .. }));
    p.send(0, Event::WorldObject { id: 0, model: 3, pos: at, state: 1 });
    p.stays_in("a world object", 1, ev!(Event::WorldObject { .. }));
    // NPCs and traffic of the bucket's own host, and its weather.
    p.send(0, Event::AmbientOffer { on: true });
    p.stays_in("the ambient host", 1, ev!(Event::AmbientHost { .. }));
    p.send(0, Event::WorldWeather { prev: 1, next: 2, blend: 0.5 });
    p.stays_in("weather", 1, ev!(Event::WorldWeather { .. }));
    let npc = AmbientEntity { key: 4, model: 6, kind: AmbientKind::Vehicle, pos: place, rot: [0.0, 0.0, 0.0, 1.0], ..Default::default() };
    for _ in 0..3 {
        for q in p.w.clients[0].link.send_ambient(&[npc.clone()], p.w.now) {
            let a = p.w.clients[0].addr;
            p.w.put(None, a, q);
        }
        p.steps(1);
    }
    p.stays_in("traffic", 1, |e| matches!(e, LinkEvent::Ambient { .. }));

    // Someone who arrives in the other bucket afterwards hears none of all that.
    let dee = p.ids[3];
    p.w.server.set_player_bucket(dee, 200, p.w.now);
    p.steps(5);
    p.w.server.set_player_bucket(dee, other, p.w.now);
    p.steps(40);
    for e in p.news(3) {
        let own = |id: &u8| p.ids[2..].contains(id) || *id == 0;
        let fine = match e {
            LinkEvent::Snapshot { players, .. } => players.iter().all(|s| own(&s.id)),
            LinkEvent::Event(ev) => match ev {
                Event::Join { id, .. } | Event::Leave { id } | Event::StreamIn { id } | Event::StreamOut { id } | Event::Health { id, .. } | Event::PvpState { id, .. } | Event::Outfit { id, .. } | Event::BackWeapons { id, .. } | Event::AmbientHost { id } | Event::VoiceEnd { id, .. } => own(id),
                Event::Clock { .. } | Event::MapReset | Event::WantedSet { level: 0 } | Event::Loadout { .. } | Event::PlayerOrder { .. } | Event::StreamPolicy { .. } => true,
                Event::WantedRules { max, dispatch_off } => (*max, *dispatch_off) == (revived_net::proto::MAX_WANTED_LEVEL, 0),
                _ => false,
            },
            _ => false,
        };
        assert!(fine, "a late arrival was told of bucket {bucket}: {e:?}");
    }

    // Leaving is heard where the player was, and nowhere else.
    p.quiet();
    p.w.server.set_player_bucket(bea, 201, p.w.now);
    p.stays_in("a player who leaves", 0, ev!(Event::Leave { .. }));
}

#[test]
fn nothing_crosses_from_a_bucket_to_the_first_one() {
    everything_stays_in(5, 0, "");
}

#[test]
fn nothing_crosses_from_the_first_bucket() {
    everything_stays_in(0, 5, "");
}

#[test]
fn nothing_crosses_between_two_made_buckets_with_scoped_sync() {
    everything_stays_in(5, 6, "scoped_sync = true");
}

/// The whole list of what every bucket hears.
#[test]
fn global_by_design() {
    let mut p = Pair::new("", 5, 0);
    let mut everywhere = |act: &mut dyn FnMut(&mut Server, u64), is: Is, what: &str| {
        let now = p.w.now;
        act(&mut p.w.server, now);
        p.steps(8);
        for i in 0..4 {
            assert!(p.news(i).iter().any(is), "{what}: player {i} hears nothing");
        }
        p.quiet();
    };
    everywhere(&mut |s, _| { let _ = s.set_state(0, BagId::Global, "round", Some(Value::Int(1)), true).unwrap(); }, ev!(Event::StateSet { bag: BagId::Global, .. }), "GlobalState");
    everywhere(&mut |s, _| { let _ = s.trigger_client_event(EventTarget::All, "sixm:all", &[0x90]).unwrap(); }, ev!(Event::ScriptEvent { .. }), "TriggerClientEvent to -1");
    everywhere(&mut |s, _| { let _ = s.trigger_latent_client_event(EventTarget::All, 9, "sixm:all", vec![0x90; 2000], 100_000).unwrap(); }, ev!(Event::Latent { .. }), "TriggerLatentClientEvent to -1");
    everywhere(&mut |s, _| { let _ = s.announce("maintenance at nine"); }, ev!(Event::Chat { id: 0, .. }), "server announcements");
    everywhere(&mut |s, now| s.set_client_convars([("motd", "hi")], now), ev!(Event::Convars { .. }), "replicated convars");
}
