//! SixM client streaming. Keep identity and interpolation independent of
//! physical actor lifetime, even when connected to a full-rate legacy relay.
//!
//! Protocol 4: a server running `scoped_sync` streams players itself (`StreamPolicy`, `StreamIn`,
//! `StreamOut`). Its word decides which players have bodies, whatever `stream_players` says. Without
//! it, `stream_players` releases bodies by the client's own distance check (1,000/1,100 m).

use std::collections::BTreeSet;

use crate::core::session::GhostView;
use revived_net::stream::StreamView;

#[derive(Default)]
pub struct BodyScope {
    pub enabled: bool,
    active: BTreeSet<u8>,
    /// SixM v0.2: what the server streamed in and out for us (protocol 4).
    pub server: StreamView,
}

impl BodyScope {
    pub fn contains(&self, id: u8) -> bool {
        if self.server.server_driven() {
            return self.server.streamed_in(id);
        }
        !self.enabled || self.active.contains(&id)
    }

    /// Whether the status JSON lists `body_scope`.
    pub fn reported(&self) -> bool {
        self.enabled || self.server.server_driven()
    }

    pub fn clear(&mut self) {
        self.active.clear();
        self.server.clear();
    }

    pub fn forget(&mut self, id: u8) {
        self.active.remove(&id);
    }

    pub fn refresh(&mut self, observer: Option<[f64; 3]>, views: &[GhostView]) {
        if !self.enabled || self.server.server_driven() {
            return;
        }
        // A missed local read must neither despawn the world nor admit new bodies.
        let Some(origin) = observer.filter(|p| p.iter().all(|v| v.is_finite())) else {
            return;
        };
        for view in views {
            let id = view.id;
            if revived_net::focus::in_focus(self.active.contains(&id), origin, view.state.pos) {
                self.active.insert(id);
            } else {
                self.active.remove(&id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::core::config::Config;
    use crate::core::mock::{Call, MockGame};
    use crate::core::session::{FromNet, Session};
    use revived_proto::{Event, PlayerState};

    #[test]
    fn stream_setting_is_opt_in_and_accepts_overrides() {
        let mut cfg = Config::default();
        assert!(!cfg.stream_players);
        cfg = Config::parse("stream_players = true").unwrap();
        assert!(cfg.stream_players);
        cfg.apply_env(|key| (key == "REVIVED_STREAM_PLAYERS").then(|| "0".into()))
            .unwrap();
        assert!(!cfg.stream_players);
        assert!(Config::parse("stream_players = invalid").is_err());
    }

    fn joined() -> Session {
        let mut s = Session::new();
        s.body_scope.enabled = true;
        s.puppets_on = true;
        s.on_net(FromNet::Joined {
            player_id: 1,
            players: vec![(2, "peer".into())],
        });
        s.on_net(FromNet::Clock {
            offset_us: 0,
            rtt_us: 1,
        });
        s.on_net(FromNet::Snapshot(vec![(2, 0, PlayerState::default())]));
        s
    }

    fn at(x: f64) -> PlayerState {
        PlayerState {
            pos: [x, 0.0, 0.0],
            ..Default::default()
        }
    }

    #[test]
    fn body_reenters_without_a_second_join_or_snapshot() {
        let mut s = joined();
        let mut g = MockGame::new();
        // The camera stays at the origin as the local player moves.
        for (i, (x, count)) in [
            (1500., 0),
            (1000., 1),
            (1050., 1),
            (1101., 0),
            (1050., 0),
            (990., 1),
        ]
        .into_iter()
        .enumerate()
        {
            g.local = Some(at(x));
            s.tick(&mut g, i as u64 * 50_000);
            assert_eq!(s.puppet_count(), count, "at {x}");
            assert_eq!(g.puppets.len(), count);
            assert_eq!(s.views.len(), 1);
            assert_eq!(s.views[0].name, "peer");
        }
        let calls = g.take_calls();
        assert_eq!(
            calls
                .iter()
                .filter(|c| matches!(c, Call::PuppetCreate { .. }))
                .count(),
            2
        );
        assert_eq!(
            calls
                .iter()
                .filter(|c| matches!(c, Call::PuppetRemove { .. }))
                .count(),
            1
        );
    }

    #[test]
    fn missing_focus_preserves_bodies_but_reused_ids_start_fresh() {
        let mut s = joined();
        let mut g = MockGame::new();
        s.tick(&mut g, 0);
        g.local = None;
        s.on_net(FromNet::Snapshot(vec![(3, 0, at(0.0))]));
        s.tick(&mut g, 50_000);
        assert!(s.body_scope.contains(2));
        assert!(!s.body_scope.contains(3));
        s.on_net(FromNet::Event(Event::Leave { id: 2 }));
        s.on_net(FromNet::Event(Event::Join {
            id: 2,
            name: "new".into(),
        }));
        s.on_net(FromNet::Snapshot(vec![(2, 100_000, at(1050.0))]));
        g.local = Some(at(0.0));
        s.tick(&mut g, 200_000);
        assert!(!s.body_scope.contains(2));
        assert!(s.body_scope.contains(3));
        s.on_net(FromNet::Closed(Some(revived_net::CloseReason::Shutdown)));
        s.tick(&mut g, 250_000);
        assert!(g.puppets.is_empty());
        assert!(!s.body_scope.contains(3));
    }

    /// Protocol 4: the server's stream-out releases the body even with `stream_players` off and the player
    /// close by, keeps the player on the roster, and its stream-in brings the body back without a Join.
    #[test]
    fn server_stream_events_decide_bodies() {
        let mut s = joined();
        s.body_scope.enabled = false;
        let mut g = MockGame::new();
        g.local = Some(at(0.0));
        s.on_net(FromNet::Event(Event::StreamPolicy { enter_m: 300, exit_m: 330, interval_ms: 200 }));
        s.tick(&mut g, 0);
        assert_eq!(s.puppet_count(), 1);
        s.on_net(FromNet::Event(Event::StreamOut { id: 2 }));
        s.tick(&mut g, 50_000);
        assert_eq!(s.puppet_count(), 0);
        assert_eq!(s.views.len(), 1, "still on the roster and map");
        s.on_net(FromNet::Event(Event::StreamIn { id: 2 }));
        s.tick(&mut g, 100_000);
        assert_eq!(s.puppet_count(), 1);
        // Streamed out, then left: gone. The reused slot starts streamed in.
        s.on_net(FromNet::Event(Event::StreamOut { id: 2 }));
        s.on_net(FromNet::Event(Event::Leave { id: 2 }));
        s.tick(&mut g, 150_000);
        assert_eq!(s.puppet_count(), 0);
        assert!(s.views.is_empty());
        s.on_net(FromNet::Event(Event::Join { id: 2, name: "next".into() }));
        assert!(s.body_scope.contains(2));
        // A new session forgets the old server's policy.
        s.on_net(FromNet::Joined { player_id: 1, players: vec![] });
        assert!(!s.body_scope.server.server_driven());
    }
}
