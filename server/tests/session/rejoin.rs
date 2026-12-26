//! Coming back by itself (`revived_net::rejoin`, docs/sixm/monitoring.md): what the server does for it.

use revived_net::rejoin::{End, Next, Rejoin, Stop, ANSWER_US};

use super::*;

/// A player whose goodbye was lost hears it again, or its game would take the kick for a lost connection and come back.
#[test]
fn a_kick_is_said_again_when_its_goodbye_was_lost() {
    for config in ["", "bucket.1 = \"Ada\""] {
        let mut w = World::new(Config::parse(config).unwrap());
        let a = w.add(cfg("Ada", ""));
        w.run(10);
        let id = id_of(&w.clients[a]);
        assert!(w.server.drop_player(id, "bye now", "kicked", w.now));
        w.clients[a].cut = true;
        w.run(4);
        assert!(matches!(w.clients[a].link.state(), LinkState::Joined { .. }), "it missed the goodbye");
        w.clients[a].cut = false;
        w.run(4);
        assert!(w.clients[a].events.contains(&LinkEvent::Closed(CloseReason::Removed)), "{config:?}: {:?}", w.clients[a].link.state());
        assert!(chat(&w.clients[a]).iter().any(|(id, t)| *id == 0 && t.contains("bye now")));
        assert_eq!(w.server.player_count(), 0);
    }
}

/// The goodbye is for the session that was removed: a new join from the same address isn't touched.
#[test]
fn a_kicked_player_may_join_again_by_hand() {
    let mut w = World::new(Config::default());
    let a = w.add(cfg("Ada", ""));
    w.run(10);
    let id = id_of(&w.clients[a]);
    assert!(w.server.drop_player(id, "", "kicked", w.now));
    w.run(4);
    w.clients[a].link = ClientLink::new(cfg("Ada", ""));
    w.clients[a].events.clear();
    w.run(100);
    assert!(matches!(w.clients[a].link.state(), LinkState::Joined { .. }), "{:?}", w.clients[a].link.state());
}

/// Players that follow the rules, as the game's net thread does, on the test's own clock.
struct Back {
    w: World,
    rules: Vec<Rejoin>,
    /// Waiting until then, trying since then, or in.
    plan: Vec<Plan>,
    /// The server process is gone: nothing answers.
    down: bool,
    next_port: u16,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Plan {
    Joining { since: u64, answered: bool },
    In,
    Waiting(u64),
    Over(Stop),
}

impl Back {
    fn new(config: Config, names: &[String]) -> Self {
        let mut w = World::new(config);
        for n in names {
            w.add(cfg(n, ""));
        }
        let now = w.now;
        let n = names.len();
        Self { w, rules: (0..n as u64).map(Rejoin::new).collect(), plan: vec![Plan::Joining { since: now, answered: true }; n], down: false, next_port: n as u16 }
    }

    fn step(&mut self) {
        for i in 0..self.plan.len() {
            let now = self.w.now;
            match self.plan[i] {
                Plan::Waiting(at) if now >= at => {
                    // A new socket: another port, and nothing left of the old session.
                    let c = &mut self.w.clients[i];
                    let config = cfg(&format!("p{i}"), "");
                    (c.link, c.addr, c.cut) = (ClientLink::new(config), addr(self.next_port), self.down);
                    c.events.clear();
                    self.next_port += 1;
                    self.plan[i] = Plan::Joining { since: now, answered: false };
                }
                Plan::Waiting(_) | Plan::Over(_) => self.w.clients[i].cut = true,
                _ => self.w.clients[i].cut = self.down,
            }
        }
        // A state a second each is enough here and keeps a full server quick to simulate.
        self.w.step(|ci, t| (t / TICK_US % 20 == ci as u64 % 20).then(|| walker(ci, t)));
        let now = self.w.now;
        for i in 0..self.plan.len() {
            if matches!(self.plan[i], Plan::Waiting(_) | Plan::Over(_)) {
                continue;
            }
            let c = &self.w.clients[i];
            let mut end = None;
            for e in &c.events {
                match e {
                    LinkEvent::Joined { .. } if self.plan[i] != Plan::In => {
                        self.rules[i].joined(now);
                        self.plan[i] = Plan::In;
                    }
                    LinkEvent::Connecting { .. } => {
                        self.rules[i].answered(now);
                        self.plan[i] = Plan::Joining { since: now, answered: true };
                    }
                    LinkEvent::Closed(why) => end = Some(End::Closed(*why)),
                    LinkEvent::Refused { .. } => end = Some(End::Refused),
                    _ => {}
                }
            }
            if let Plan::Joining { since, answered: false } = self.plan[i] {
                if self.down && now - since > ANSWER_US {
                    end = Some(End::Closed(CloseReason::Silent));
                }
            }
            if let Some(end) = end {
                self.plan[i] = match self.rules[i].ended(end, now) {
                    Next::Retry { at_us, .. } => Plan::Waiting(at_us),
                    Next::Stop(why) => Plan::Over(why),
                };
            }
        }
    }

    fn for_s(&mut self, s: u64) {
        for _ in 0..s * 1_000_000 / TICK_US {
            self.step();
        }
    }

    fn inside(&self) -> usize {
        self.plan.iter().filter(|p| **p == Plan::In).count()
    }

    /// The server stops with its goodbye and is gone.
    fn stop(&mut self) {
        for (q, a) in self.w.server.shutdown_with("restarting") {
            if let Some(ci) = self.w.clients.iter().position(|c| c.addr == a) {
                self.w.put(Some(ci), addr(999), q);
            }
        }
        self.w.deliver();
        self.down = true;
    }

    /// A new process: it knows nobody.
    fn start(&mut self, config: Config) {
        self.w.server = Server::new(config, V);
        self.down = false;
    }
}

fn names(n: usize) -> Vec<String> {
    (0..n).map(|i| format!("p{i}")).collect()
}

fn room(n: u8) -> Config {
    Config { max_players: n, ..Config::default() }
}

#[test]
fn many_players_come_back_after_a_restart_spread_out() {
    // Half a full server, to keep this quick; the spread of 128 is checked in `revived_net::rejoin`.
    const N: usize = 64;
    let mut b = Back::new(room(N as u8), &names(N));
    b.for_s(3);
    assert_eq!(b.inside(), N);
    b.stop();
    b.for_s(20);
    assert_eq!(b.inside(), 0);
    b.start(room(N as u8));
    let (mut before, mut most) = (0, 0);
    for _ in 0..40 {
        if b.inside() == N {
            break;
        }
        b.for_s(1);
        most = most.max(b.inside().saturating_sub(before));
        before = b.inside();
    }
    assert_eq!((b.inside(), b.w.server.player_count()), (N, N), "{:?}", b.plan);
    assert!(most < N / 3, "{most} in one second");
}

#[test]
fn players_come_back_through_loss_and_reordering() {
    let mut b = Back::new(room(24), &names(24));
    (b.w.loss, b.w.reorder) = (0.2, true);
    b.for_s(8);
    assert_eq!(b.inside(), 24);
    for _ in 0..3 {
        b.stop();
        b.for_s(6);
        b.start(room(24));
        b.for_s(60);
        assert_eq!((b.inside(), b.w.server.player_count()), (24, 24), "{:?}", b.plan);
    }
}

/// The server never stopped: only this player's connection did. Its old self is still there when it returns.
#[test]
fn a_dropped_connection_comes_back_to_the_running_server() {
    let mut b = Back::new(room(4), &names(2));
    b.for_s(3);
    b.down = true;
    b.for_s(11);
    assert!(matches!(b.plan[0], Plan::Waiting(_)), "{:?}", b.plan);
    b.down = false;
    b.for_s(15);
    assert_eq!((b.inside(), b.w.server.player_count()), (2, 2), "{:?}", b.plan);
}

/// Only what the server says is lost, so it goes on hearing the player until the game gives up.
#[test]
fn an_old_self_the_server_still_hears_does_not_refuse_the_return() {
    let mut w = World::new(Config::default());
    let a = w.add(cfg("p0", ""));
    w.run(20);
    let mut rules = Rejoin::new(0);
    rules.joined(0);
    let Next::Retry { at_us, .. } = rules.ended(End::Closed(CloseReason::Silent), w.now) else { panic!() };
    let least = at_us.min(w.now + 2_000_000);
    // The game went quiet just now, and comes back at the earliest it may.
    let mut other = ClientLink::new(cfg("p0", ""));
    std::mem::swap(&mut w.clients[a].link, &mut other);
    (w.clients[a].addr, w.clients[a].cut) = (addr(50), true);
    while w.now < least {
        w.run(1);
    }
    w.clients[a].cut = false;
    w.run(20);
    assert!(matches!(w.clients[a].link.state(), LinkState::Joined { .. }), "{:?}", w.clients[a].link.state());
    assert_eq!(w.server.player_count(), 1);
}

/// A server that hung reads what the old self sent before it reads the return, so the old self seems to have been there
/// a moment ago. The return waits for that to pass, also when a script had moved the player to another world.
#[test]
fn a_server_that_hung_takes_the_player_back() {
    for moved in [false, true] {
        let mut w = World::new(Config::parse("bucket.3 = \"Someone\"").unwrap());
        let a = w.add(cfg("p0", ""));
        w.run(20);
        let id = id_of(&w.clients[a]);
        assert!(!moved || w.server.set_player_bucket(id, 7, w.now));
        w.run(20);
        // The last of the old self's packets and the new Hello arrive together.
        w.clients[a].link = ClientLink::new(cfg("p0", ""));
        w.clients[a].addr = addr(50);
        w.run(60);
        assert!(matches!(w.clients[a].link.state(), LinkState::Joined { .. }), "moved: {moved}, {:?}", w.clients[a].link.state());
        assert_eq!(w.server.player_count(), 1, "moved: {moved}");
    }
}

/// The same identity, really playing in another world, is still refused, and so is someone else with its name.
#[test]
fn one_who_is_still_playing_keeps_their_place_in_every_world() {
    for moved in [false, true] {
        let mut w = World::new(Config::parse("bucket.3 = \"Someone\"").unwrap());
        let a = w.add(cfg("p0", ""));
        w.run(20);
        let id = id_of(&w.clients[a]);
        assert!(!moved || w.server.set_player_bucket(id, 7, w.now));
        let twin = w.add(cfg("p0", ""));
        let mut c = cfg("p0", "");
        c.identity = revived_net::Identity::for_bot("someone else");
        let thief = w.add(c);
        w.run(80);
        for i in [twin, thief] {
            assert!(matches!(w.clients[i].link.state(), LinkState::Refused { .. }), "moved: {moved}, {:?}", w.clients[i].link.state());
        }
        assert!(matches!(w.clients[a].link.state(), LinkState::Joined { .. }));
        // Gone quiet, its name still isn't free for another identity.
        w.clients[a].cut = true;
        w.run(40);
        w.clients[thief].link = ClientLink::new({ let mut c = cfg("p0", ""); c.identity = revived_net::Identity::for_bot("someone else"); c });
        w.run(40);
        assert!(matches!(w.clients[thief].link.state(), LinkState::Refused { .. }), "moved: {moved}, {:?}", w.clients[thief].link.state());
    }
}

/// The socket keeps a removed player's encrypted channel for as long as the goodbye may have to be repeated.
#[test]
fn a_removed_players_channel_is_kept_for_its_goodbye() {
    let mut w = World::new(Config::default());
    let a = w.add(cfg("p0", ""));
    w.run(10);
    let id = id_of(&w.clients[a]);
    assert!(w.server.drop_player(id, "bye", "kicked", w.now));
    assert_eq!((w.server.player_count(), w.server.channels().len()), (0, 1));
    w.clients[a].cut = true;
    w.run(16 * 20);
    assert!(w.server.channels().is_empty());
}

#[test]
fn a_server_back_after_minutes_still_gets_its_players_and_one_that_stays_away_loses_them() {
    let mut b = Back::new(room(8), &names(8));
    b.for_s(3);
    b.stop();
    b.for_s(480);
    b.start(room(8));
    b.for_s(45);
    assert_eq!(b.inside(), 8, "{:?}", b.plan);
    b.for_s(70);
    b.stop();
    b.for_s(620);
    assert!(b.plan.iter().all(|p| *p == Plan::Over(Stop::GaveUp)), "{:?}", b.plan);
}

#[test]
fn a_kick_a_ban_or_a_full_server_ends_the_return() {
    let mut b = Back::new(room(8), &names(3));
    b.for_s(3);
    b.stop();
    b.for_s(5);
    // Smaller now: two fit.
    b.start(room(2));
    b.for_s(30);
    assert_eq!(b.inside(), 2, "{:?}", b.plan);
    assert_eq!(b.plan.iter().filter(|p| **p == Plan::Over(Stop::Final)).count(), 1, "{:?}", b.plan);
    let id = b.w.server.player_names()[0].0;
    assert!(b.w.server.drop_player(id, "", "kicked", b.w.now));
    b.for_s(60);
    assert_eq!((b.inside(), b.w.server.player_count()), (1, 1), "{:?}", b.plan);
}
