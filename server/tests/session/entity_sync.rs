//! SixM v0.2: entities a server script makes, all the way into players' (mock) games over the encoded wire at 20%
//! loss with reordering: they appear, drive, change owner, and go with their resource; a late joiner finds them where
//! they are. Mock games on one machine: not verified play.

use std::cell::RefCell;
use std::rc::Rc;

use super::client_scripts::{setup_as, Setup};
use super::*;
use revived_net::proto::{NetId, VehicleState};
use revived_server::console::Source;
use sixm_lua::Limits;
use sixm_lua_client::{ClientScripts, EntityKind, MockHost, Motion, RemoteVehicle};

const CAR: u64 = 0x0000_0002_8888_0002;
const PED: u64 = 0x0000_0003_9999_0003;
const BOX: u64 = 0x0000_0001_7777_0001;

const MANIFEST: &str = "fx_version 'cerulean'\ngame 'gta6'\nclient_script 'client.lua'\nserver_script 'server.lua'\n";

const SERVER: &str = r#"
local car
RegisterCommand('garage', function()
    car = CreateVehicle(0x88880002, 10.0, 0.0, 0.0, 90.0, true, false)
    CreatePed(4, 0x99990003, 14.0, 0.0, 0.0, 180.0, true, false)
    CreateObject(0x77770001, 18.0, 0.0, 0.0, true, false, false)
    while not DoesEntityExist(car) do Wait(0) end
    Entity(car).state.fuel = 40
    print('car', NetworkGetNetworkIdFromEntity(car))
end)
RegisterCommand('tow', function(_, a) SetEntityCoords(car, tonumber(a[1]), 0.0, 0.0) SetEntityHeading(car, 0.0) end)
RegisterCommand('seat', function(_, a) TaskWarpPedIntoVehicle(GetPlayerPed(a[1]), car, -1) end)
RegisterCommand('bucket', function(_, a) SetPlayerRoutingBucket(a[1], tonumber(a[2])) end)
"#;

const CLIENT: &str = r#"
RegisterCommand('fuel', function(_, a)
    local v = NetToVeh(tonumber(a[1]))
    print('fuel', Entity(v).state.fuel, NetworkHasControlOfEntity(v))
end)
"#;

struct Player {
    ci: usize,
    seen: usize,
    c: ClientScripts,
    host: Rc<RefCell<MockHost>>,
    /// Drives at this many m/s along x, in this vehicle.
    drives: Option<(NetId, f64)>,
    /// The vehicles others say they sit in.
    others: std::collections::BTreeMap<u8, Option<RemoteVehicle>>,
}

struct Town {
    st: Setup,
    p: Vec<Player>,
}

impl Town {
    fn new() -> Self {
        let mut st = setup_as(&[("fxmanifest.lua", MANIFEST), ("server.lua", SERVER), ("client.lua", CLIENT)], Config::default());
        st.w.loss = 0.2;
        st.w.reorder = true;
        Town { st, p: Vec::new() }
    }

    fn join(&mut self, name: &str, x: f64) -> usize {
        let ci = self.st.w.add(cfg(name, ""));
        let mut m = MockHost { player: Some(PlayerState { pos: [x, 0.0, 0.0], ..Default::default() }), ..Default::default() };
        m.models.insert(BOX, EntityKind::Object);
        m.models.insert(PED, EntityKind::Ped);
        m.models.insert(CAR, EntityKind::Vehicle);
        let host = Rc::new(RefCell::new(m));
        self.p.push(Player { ci, seen: 0, c: ClientScripts::new(Limits::default(), Box::new(host.clone()), None), host, drives: None, others: Default::default() });
        self.p.len() - 1
    }

    /// The world, the server's scripts and every player's game, 50 ms at a time.
    fn run(&mut self, steps: usize) -> Vec<String> {
        let mut log = Vec::new();
        for _ in 0..steps {
            let dt = TICK_US as f64 / 1e6;
            for p in &mut self.p {
                let mut h = p.host.borrow_mut();
                // Brakes: what nobody drives here stands.
                let following = h.following.clone();
                h.motions.iter_mut().filter(|(e, _)| !following.contains_key(e)).for_each(|(_, m)| m.1 = [0.0; 3]);
                let e = p.drives.and_then(|(net, v)| p.c.network_entity(net).map(|e| (e, v)));
                h.local_vehicle = e.map_or(0, |(e, _)| e);
                let state = e.and_then(|(e, v)| {
                    let i = h.entities.get_mut(&e)?;
                    i.pos[0] += v * dt;
                    let (pos, heading) = (i.pos, i.heading);
                    let m = Motion { vel: [v as f32, 0.0, 0.0], ..Motion::still(pos, heading) };
                    h.motions.insert(e, (m.rot, m.vel));
                    Some(VehicleState { model: CAR as u32, seat: 0, pos, rot: m.rot, vel: m.vel, ..Default::default() })
                });
                let me = h.player.as_mut().unwrap();
                me.set_vehicle(state);
                if let Some(s) = state {
                    me.pos = s.pos;
                }
            }
            let states: Vec<(usize, PlayerState)> = self.p.iter().map(|p| (p.ci, p.host.borrow().player.unwrap())).collect();
            self.st.w.step(|ci, _| states.iter().find(|s| s.0 == ci).map(|s| s.1));
            log.extend(self.st.pump());
            let w = &mut self.st.w;
            for p in &mut self.p {
                let evs: Vec<LinkEvent> = w.clients[p.ci].events[p.seen..].to_vec();
                p.seen = w.clients[p.ci].events.len();
                for e in &evs {
                    p.c.on_link_event(e);
                }
                for e in evs.iter().filter_map(|e| if let LinkEvent::Snapshot { players, .. } = e { Some(players) } else { None }).flatten() {
                    let v = e.state.vehicle.map(|v| RemoteVehicle { player: e.id, model: v.model, seat: v.seat, pos: v.pos, vel: v.vel });
                    p.others.insert(e.id, v);
                }
                p.c.set_remote_vehicles(p.others.values().flatten().copied().collect());
                for e in p.c.tick(w.now / 1000) {
                    w.clients[p.ci].link.send_event(e);
                }
                w.clients[p.ci].link.orders_done(p.c.orders_done());
                // The game's own doing: a script put the player at the wheel.
                if p.drives.is_none() {
                    let h = p.host.borrow();
                    p.drives = h.net_entities.iter().find(|(_, e)| **e == h.local_vehicle).map(|(net, _)| (*net, 0.0));
                }
                let writes = p.c.take_entity_writes();
                let addr = w.clients[p.ci].addr;
                for q in w.clients[p.ci].link.send_entities(&writes, w.now) {
                    w.put(None, addr, q);
                }
            }
        }
        log
    }

    fn cmd(&mut self, line: &str) -> Vec<String> {
        let mut out = self.st.console.run(Source::Console, line);
        out.extend(self.run(20));
        out
    }

    /// `garage`: a car, a ped and a prop. The car's network ID.
    fn garage(&mut self) -> NetId {
        let log = self.cmd("garage");
        let id = log.iter().find_map(|l| l.strip_prefix("[demo] car\t")).unwrap_or_else(|| panic!("{log:?}"));
        self.run(60);
        NetId::from_script(id.parse().unwrap()).unwrap()
    }

    /// What player `i`'s game has: kind, x and heading, by x.
    fn sees(&self, i: usize) -> Vec<(EntityKind, i64, i64)> {
        let mut v: Vec<_> = self.p[i].host.borrow().entities.values().map(|e| (e.kind, e.pos[0].round() as i64, e.heading.round() as i64)).collect();
        v.sort_by_key(|e| e.1);
        v
    }

    fn x(&self, i: usize, net: NetId) -> f64 {
        self.p[i].host.borrow().entities[&self.p[i].c.network_entity(net).expect("shown")].pos[0]
    }

    fn owner(&self, net: NetId) -> u8 {
        self.st.w.server.net.get(net).unwrap().owner
    }

    fn id(&self, i: usize) -> u8 {
        id_of(&self.st.w.clients[self.p[i].ci])
    }
}

const PARKED: [(EntityKind, i64, i64); 3] = [(EntityKind::Vehicle, 10, 90), (EntityKind::Ped, 14, 180), (EntityKind::Object, 18, 0)];

/// The whole road: `CreateVehicle` on the server, in every game near it with its heading, driven by one player, then by
/// another, moved by a script, and gone with its resource.
#[test]
fn a_servers_vehicle_is_there_to_drive_and_goes_with_its_resource() {
    let mut t = Town::new();
    let (a, b) = (t.join("Ari", 0.0), t.join("Bea", 5.0));
    t.run(60);
    let car = t.garage();
    assert_eq!((t.sees(a), t.sees(b)), (PARKED.to_vec(), PARKED.to_vec()));
    let fuel = |t: &mut Town, i: usize| {
        assert!(t.p[i].c.run_command(&format!("fuel {}", car.to_script())));
        t.p[i].c.take_log().pop().unwrap()
    };
    let nearest = if t.owner(car) == t.id(a) { a } else { b };
    assert_eq!(fuel(&mut t, nearest), "[demo] fuel\t40\ttrue");
    assert_eq!(fuel(&mut t, a + b - nearest), "[demo] fuel\t40\tfalse");

    // One after the other, whoever owned it before.
    for (driver, other) in [(a, b), (b, a)] {
        let from = t.x(driver, car);
        t.p[driver].drives = Some((car, 12.0));
        t.run(60);
        assert_eq!(t.owner(car), t.id(driver));
        let (mine, server) = (t.x(driver, car), t.st.w.server.net.get(car).unwrap().pos[0]);
        assert!(mine - from > 30.0, "nobody pulled it back: {from} to {mine}");
        assert!((mine - server).abs() < 5.0, "{mine} and {server}");
        let e = t.p[other].c.network_entity(car).unwrap();
        assert_eq!(t.p[other].host.borrow().net_drivers.get(&t.id(driver)), Some(&e), "shown in this car, not in one of their own");
        assert_eq!(t.p[other].host.borrow().entities.len(), 3);
        t.p[driver].drives = None;
        t.run(80);
        assert!((t.x(driver, car) - t.x(other, car)).abs() < 0.2);
        assert!((t.x(driver, car) - mine).abs() < 1.0);
    }
    // A script puts it back.
    t.cmd("tow 25");
    t.run(40);
    let back = vec![(EntityKind::Ped, 14, 180), (EntityKind::Object, 18, 0), (EntityKind::Vehicle, 25, 0)];
    assert_eq!((t.sees(a), t.sees(b)), (back.clone(), back));
    assert_eq!(t.st.w.server.net.get(car).unwrap().pos[0], 25.0);

    // Bea sits in it when its resource stops.
    t.p[b].drives = Some((car, 0.0));
    t.run(10);
    t.cmd("stop demo");
    t.run(10);
    assert!(t.sees(a).is_empty() && t.sees(b).is_empty());
    assert_eq!(t.p[b].host.borrow().left.len(), 1, "out of the car first");
    assert_eq!(t.st.w.server.net.len(), 0);
}

/// Someone who joins when the vehicles have long stood still, the last writes about them lost to nobody else.
#[test]
fn a_late_joiner_finds_everything_where_it_is() {
    let mut t = Town::new();
    let a = t.join("Ari", 0.0);
    t.run(60);
    let car = t.garage();
    t.p[a].drives = Some((car, 15.0));
    t.run(100);
    t.p[a].drives = None;
    t.run(60);
    let at = t.sees(a);
    assert!(at.iter().any(|e| e.0 == EntityKind::Vehicle && e.1 > 60 && e.2 == 90), "{at:?}");
    let b = t.join("Bea", 5.0);
    t.run(100);
    assert_eq!(t.sees(b), at);
    // The first player leaves: what the server made stays, and is the newcomer's to move.
    let gone = t.p.remove(a);
    t.st.w.clients[gone.ci].cut = true;
    t.run(400);
    let b = b - 1;
    assert_eq!((t.sees(b), t.owner(car)), (at, t.id(b)));
    t.p[b].drives = Some((car, 10.0));
    let from = t.x(b, car);
    t.run(40);
    assert!((t.st.w.server.net.get(car).unwrap().pos[0] - from) > 15.0);
}

/// Its owner is far away and its copy long gone; the player beside it takes over.
#[test]
fn a_far_owner_doesnt_leave_a_vehicle_dead_for_who_is_near() {
    let mut t = Town::new();
    let (a, b) = (t.join("Ari", 9.0), t.join("Bea", 0.0));
    t.run(60);
    let car = t.garage();
    let net = &mut t.st.w.server;
    net.set_entity_owner(car, id_of(&t.st.w.clients[t.p[a].ci]));
    t.run(10);
    t.p[a].host.borrow_mut().player.as_mut().unwrap().pos = [2_000.0, 0.0, 0.0];
    t.run(60);
    assert!(t.sees(a).is_empty());
    assert_eq!((t.owner(car), t.sees(b)), (t.id(b), PARKED.to_vec()));
}

/// `SetPlayerRoutingBucket`: another bucket's entities may have the very same IDs.
#[test]
fn moving_between_buckets_swaps_one_set_for_the_other() {
    let mut t = Town::new();
    let (a, b) = (t.join("Ari", 0.0), t.join("Bea", 5.0));
    t.run(60);
    t.garage();
    let id = t.id(b);
    t.cmd(&format!("bucket {id} 7"));
    t.run(20);
    assert_eq!((t.sees(a), t.sees(b)), (PARKED.to_vec(), Vec::new()));
    let now = t.st.w.now;
    t.st.w.server.create_entity_in(7, revived_net::proto::net_kind::OBJECT, BOX as u32, [40.0, 0.0, 0.0], 45.0, now).unwrap();
    t.run(40);
    assert_eq!((t.sees(a), t.sees(b)), (PARKED.to_vec(), vec![(EntityKind::Object, 40, 45)]));
    t.cmd(&format!("bucket {id} 0"));
    t.run(60);
    assert_eq!((t.sees(a), t.sees(b)), (PARKED.to_vec(), PARKED.to_vec()));
}

#[test]
fn a_script_puts_a_player_at_the_wheel() {
    let mut t = Town::new();
    let (a, b) = (t.join("Ari", 0.0), t.join("Bea", 5.0));
    t.run(60);
    let car = t.garage();
    let other = if t.owner(car) == t.id(a) { b } else { a };
    t.cmd(&format!("seat {}", t.id(other)));
    t.run(40);
    assert_eq!(t.p[other].drives, Some((car, 0.0)), "in the seat");
    assert_eq!(t.owner(car), t.id(other), "and it is theirs");
    let e = t.p[a + b - other].c.network_entity(car).unwrap();
    assert_eq!(t.p[a + b - other].host.borrow().net_drivers.get(&t.id(other)), Some(&e));
}
