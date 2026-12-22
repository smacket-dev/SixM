use super::{publish, DESIRED};

#[test]
fn distant_driver_stays_on_map_without_requesting_a_body() {
    use crate::core::{
        mock::MockGame,
        session::{FromNet, Session},
    };
    let mut session = Session::new();
    let mut game = MockGame::new();
    let mut driver = revived_proto::PlayerState {
        pos: [2000.0, 0.0, 0.0],
        ..Default::default()
    };
    driver.set_vehicle(Some(Default::default()));
    session.on_net(FromNet::Joined {
        player_id: 1,
        players: vec![(2, "driver".into())],
    });
    session.on_net(FromNet::Clock {
        offset_us: 0,
        rtt_us: 1,
    });
    session.on_net(FromNet::Snapshot(vec![(2, 0, driver)]));
    for (enabled, x, expected) in [(false, 0.0, true), (true, 0.0, false), (true, 1500.0, true)] {
        session.body_scope.enabled = enabled;
        game.local.as_mut().unwrap().pos[0] = x;
        session.tick(&mut game, 100_000);
        publish(&session.views, None, false, &session.body_scope);
        let mut peers = DESIRED.lock().unwrap();
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].name, "driver");
        assert!(peers[0].vehicle.is_some());
        assert_eq!(peers[0].streamed, expected);
        peers.clear();
    }
}
