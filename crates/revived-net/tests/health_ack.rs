use revived_net::{ClientConfig, ClientLink, Connection, Identity};
use revived_proto::{Message, PlayerState};

#[test]
fn movement_continues_before_health_application_and_restarts_clear_ack() {
    let mut c = ClientLink::new(ClientConfig {
        name: "me".into(),
        password: String::new(),
        version: [0, 0, 0],
        game_host: Default::default(), exe_sha256: [0; 32],
        identity: Identity::for_bot("me"),
    });
    let welcome = |session| {
        Connection::new(session).build(Message::Welcome {
            player_id: 1, tick_rate: 20, server_time_us: 0, players: vec![], max_players: 16, more: 0,
        })
    };
    let mut motion = PlayerState::default();
    motion.pos = [4., 5., 6.];
    assert!(c.send_state(motion, 0).is_none());
    c.receive(welcome(10), 1);
    let expect = |c: &mut ClientLink, t, want| match c.send_state(motion, t).unwrap().msg {
        Message::State { state, health_rev, .. } => {
            assert_eq!(state.pos, motion.pos);
            assert_eq!(health_rev, want);
        }
        other => panic!("expected State, got {other:?}"),
    };
    expect(&mut c, 2, None);
    c.health_applied(255);
    expect(&mut c, 3, Some(255));
    c.health_applied(0);
    expect(&mut c, 4, Some(0));
    c.receive(welcome(11), 5);
    expect(&mut c, 6, None);
    c.health_applied(0);
    expect(&mut c, 7, Some(0));
}
