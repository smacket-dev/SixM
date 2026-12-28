//! The client's net thread: owns the UDP socket and the `ClientLink`,
//! and talks to the tick through two mailboxes (std channels used single-producer,
//! single-consumer). No game memory is touched here.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use revived_net::known::Trust;
use revived_net::proto::netevent::{pack, split, Arg, QUIT_EVENT};
use revived_net::proto::{Event, Packet, RefuseReason};
use revived_net::rejoin::{self, End, Next, Rejoin, Stop};
use revived_net::secure::Dialed;
use revived_net::{ClientConfig, ClientLink, CloseReason, LinkEvent, Socket};

use super::session::{FromNet, Leave, RejoinNews, ToNet};

/// One server: joins, and joins again by itself when the server restarted or went silent, as
/// `revived_net::rejoin` says and until the player stops it (docs/sixm/monitoring.md). Every try is a new socket,
/// channel and link with the same identity, and only the key this server proved first will do.
/// `epoch` is the clock both threads count µs from. `log` gets one line per event worth one.
/// With `parting`, a ready Bye is kept in `core::parting` while joined, for `DllMain` to send when
/// the process ends (B92 clean leave); only the DLL's one net thread sets it.
/// SixM: with `relay`, the link first tries a hole-punched direct path to `server` and joins through the relay
/// if that stays silent (`revived_net::route`, docs/sixm/hosting.md).
/// SixM (protocol 27): `trust` says which key the server must prove before anything about the player is sent; an error
/// (the remembered keys can't be read) refuses the join. `proven` runs with that key and where the server says its files are, on every join; nothing else of the
/// client may talk to the server before the first. Returns how the player left, or `None` when it ended by itself.
#[allow(clippy::too_many_arguments)]
pub fn run(
    server: SocketAddr,
    relay: Option<SocketAddr>,
    trust: Result<Trust, String>,
    cfg: ClientConfig,
    epoch: Instant,
    to_tick: &Sender<FromNet>,
    from_tick: &Receiver<ToNet>,
    stop: &AtomicBool,
    parting: bool,
    mut proven: impl FnMut([u8; 32], &str),
    log: impl Fn(String),
) -> Option<Leave> {
    let now = || epoch.elapsed().as_micros() as u64;
    let mut trust = match trust {
        Ok(t) => t,
        Err(e) => {
            let text = format!("SixM can't tell whether this is the server you joined before: {e}");
            log(format!("net: not joining: {text}"));
            let _ = to_tick.send(FromNet::Refused { reason: RefuseReason::Identity, text });
            return None;
        }
    };
    let mut rules = Rejoin::new(revived_net::identity::random_bytes().map_or_else(|_| now(), u64::from_le_bytes));
    let mut again = false;
    loop {
        let mut key = None;
        let mut proven = |k, files: &str| {
            key = Some(k);
            proven(k, files);
        };
        let end = session(server, relay, &trust, cfg.clone(), epoch, to_tick, from_tick, stop, parting, &mut rules, again, &mut proven, &log);
        trust.expected = key.or(trust.expected);
        let end = match end {
            Over::Ended(end) => end,
            Over::Left(leave) => return Some(leave),
            Over::Gone => return None,
        };
        let (attempt, at_us) = match rules.ended(end, now()) {
            Next::Retry { attempt, at_us } => (attempt, at_us),
            // Closed or Refused already told the tick side, unless tries failed quietly until time ran out.
            Next::Stop(why) => {
                if why == Stop::GaveUp {
                    let text = format!("the server didn't come back within {} minutes", rejoin::GIVE_UP_US / 60_000_000);
                    let _ = to_tick.send(FromNet::Rejoin(RejoinNews::Over(text)));
                }
                return None;
            }
        };
        again = true;
        if to_tick.send(FromNet::Rejoin(RejoinNews::Waiting { attempt, at_us })).is_err() {
            return None;
        }
        while now() < at_us {
            if stop.load(Ordering::Relaxed) {
                return None;
            }
            // What the tick still sends is about the session that ended.
            loop {
                match from_tick.try_recv() {
                    Ok(ToNet::StopRejoin) => {
                        stopped(to_tick);
                        return None;
                    }
                    Ok(ToNet::Leave(l)) => return Some(l),
                    Ok(_) => {}
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => return None,
                }
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        if to_tick.send(FromNet::Rejoin(RejoinNews::Trying { attempt })).is_err() {
            return None;
        }
    }
}

/// How a connection ended.
enum Over {
    Ended(End),
    /// The player left it.
    Left(Leave),
    /// The game is closing.
    Gone,
}

/// SixM v0.4: a server to be on.
pub struct Target {
    pub server: SocketAddr,
    pub relay: Option<SocketAddr>,
    pub trust: Result<Trust, String>,
    pub password: String,
}

/// SixM v0.4: the net thread for as long as the game runs: on `first`, then wherever the player's `connect` leads, and
/// waiting for one after `disconnect`, a refusal or a lost server. `cfg` holds no password: each server gets only its own.
/// `at` runs with the server and the key it proved on every join, and with `None` once the player has left it. `quit` ends
/// the game.
#[allow(clippy::too_many_arguments)]
pub fn serve(
    first: Target,
    cfg: ClientConfig,
    epoch: Instant,
    to_tick: Sender<FromNet>,
    from_tick: Receiver<ToNet>,
    stop: Arc<AtomicBool>,
    parting: bool,
    mut at: impl FnMut(Option<(SocketAddr, [u8; 32], String)>),
    quit: impl FnOnce(),
    log: impl Fn(String),
) {
    let mut target = Some(first);
    loop {
        let left = target.take().and_then(|t| {
            let cfg = ClientConfig { password: t.password, ..cfg.clone() };
            run(t.server, t.relay, t.trust, cfg, epoch, &to_tick, &from_tick, &stop, parting, |key, files| at(Some((t.server, key, files.to_string()))), &log)
        });
        let leave = match left {
            Some(l) => l,
            None => loop {
                if stop.load(Ordering::Relaxed) {
                    return;
                }
                match from_tick.recv_timeout(Duration::from_millis(50)) {
                    Ok(ToNet::Leave(l)) => break l,
                    Ok(_) | Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            },
        };
        at(None);
        let next = match leave {
            Leave::Quit(_) => {
                log("net: left (the player quit)".into());
                return quit();
            }
            Leave::Disconnect => None,
            Leave::Connect(j) => {
                let name = j.name.clone();
                target = Some(Target { server: j.server, relay: None, trust: Ok(j.trust), password: j.password });
                Some(name)
            }
        };
        if to_tick.send(FromNet::Left { next }).is_err() {
            return;
        }
    }
}

/// How long the server gets to take in why the player quits.
const QUIT_WAIT_US: u64 = 300_000;

/// The player doesn't want to go back.
fn stopped(to_tick: &Sender<FromNet>) {
    let _ = to_tick.send(FromNet::Rejoin(RejoinNews::Over("you stopped rejoining".into())));
}

/// One connection, from the first datagram to its end. With `again` it is a try to come back: it ends
/// early if nothing answers, and its failing isn't news for the tick side.
#[allow(clippy::too_many_arguments)]
fn session(
    server: SocketAddr,
    relay: Option<SocketAddr>,
    trust: &Trust,
    cfg: ClientConfig,
    epoch: Instant,
    to_tick: &Sender<FromNet>,
    from_tick: &Receiver<ToNet>,
    stop: &AtomicBool,
    parting: bool,
    rules: &mut Rejoin,
    again: bool,
    proven: &mut dyn FnMut([u8; 32], &str),
    log: &impl Fn(String),
) -> Over {
    let now = || epoch.elapsed().as_micros() as u64;
    let silent = Over::Ended(End::Closed(CloseReason::Silent));
    let bind = if server.is_ipv6() { "[::]:0" } else { "0.0.0.0:0" };
    let mut sock = match Socket::bind(bind) {
        Ok(s) => s,
        Err(e) => {
            log(format!("net: can't open a UDP socket: {e}"));
            if !again {
                let _ = to_tick.send(FromNet::Closed(None));
            }
            return silent;
        }
    };
    log(match relay {
        Some(r) => format!("net: connecting to {server} as {:?} (relay {r} if the direct path stays silent)", cfg.name),
        None => format!("net: connecting to {server} as {:?}", cfg.name),
    });
    let refuse = |text: String| {
        log(format!("net: not joining: {text}"));
        let _ = to_tick.send(FromNet::Refused { reason: RefuseReason::Identity, text });
        Over::Ended(End::Refused)
    };
    if let Err(e) = sock.dial(trust.expected, cfg.version) {
        return refuse(format!("no encrypted channel: {e}"));
    }
    let mut link = ClientLink::new(cfg);
    let route = std::cell::RefCell::new(revived_net::route::Route::new(server, relay));
    let mut path_logged = None;
    let send = |sock: &Socket, p: &Packet| {
        let to = route.borrow_mut().target(now());
        if let Err(e) = sock.send(p, to) {
            log(format!("net: send failed: {e}"));
        }
    };
    // A try ends early if the server doesn't answer at all, and is quiet about failing until it is in.
    let answer_by = now() + if relay.is_some() { rejoin::ANSWER_RELAY_US } else { rejoin::ANSWER_US };
    let mut quiet = again;
    let mut last_clock: Option<(i64, u64)> = None;
    // SixM v0.3: state bags as this player holds them, logged so a player can see server state arrive.
    let mut state = revived_net::statebag::StateLog::default();
    let mut armed = false;
    let mut mods = crate::sixm::mods::Reporter::default(); // SixM v0.5 (protocol 19)
    let mut next_refresh = Instant::now();
    // SixM v0.3 (protocol 9): proximity voice (sixm/voice.rs), unless SIXM_VOICE=0.
    let mut voice = (!crate::sixm::voice::disabled()).then(crate::sixm::voice::NetVoice::new);
    let leave = |sock: &Socket, link: &mut ClientLink, armed: bool| {
        if armed {
            super::parting::disarm();
        }
        let bye = link.bye();
        if sock.dialed() {
            send(sock, &bye);
        }
    };
    let mut leaving: Option<(Leave, u64)> = None;
    let mut meter = crate::sixm::perf::NetMeter::default();
    loop {
        if let Some((l, _)) = leaving.take_if(|(_, until)| link.unacked_events() == 0 || now() >= *until) {
            leave(&sock, &mut link, armed);
            meter.end();
            if let Some(v) = &mut voice {
                v.engine.on_link_event(&LinkEvent::Closed(super::session::LEFT)); // the microphone closes with it
            }
            log("net: left (the player's console)".into());
            return Over::Left(l);
        }
        meter.poll(now(), || {
            let s = link.conn().stats;
            (sock.traffic(), (link.conn().due(), s.received - s.duplicates), link.clock().best().map(|b| b.rtt_us))
        });
        if stop.load(Ordering::Relaxed) {
            leave(&sock, &mut link, armed);
            log("net: left (shutting down)".into());
            return Over::Gone;
        }
        for (b, to) in route.borrow_mut().extra(now()) {
            let _ = sock.send_raw(&b, to);
        }
        let mut events = Vec::new();
        let to = route.borrow_mut().target(now());
        match sock.dial_poll(to) {
            Some(Dialed::Ready { key, from, files }) => {
                route.borrow_mut().answered(from);
                log(format!("net: {}", trust.joined(key)));
                proven(key, &files);
            }
            Some(Dialed::Changed { expected, key }) => return refuse(trust.refused(expected, key)),
            Some(Dialed::Silent) => events.push(LinkEvent::Closed(CloseReason::Silent)),
            None if again && !sock.dialed() && now() >= answer_by => events.push(LinkEvent::Closed(CloseReason::Silent)),
            None => {}
        }
        if sock.dialed() {
            let (out, ev) = link.poll(now());
            out.iter().for_each(|p| send(&sock, p));
            events.extend(ev);
        }
        loop {
            match sock.recv() {
                Ok(Some((p, from))) if route.borrow_mut().heard(from) => {
                    let (out, ev) = link.receive(p, now());
                    out.iter().for_each(|p| send(&sock, p));
                    events.extend(ev);
                }
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(e) => {
                    log(format!("net: recv error: {e}"));
                    break;
                }
            }
        }
        for (b, from) in std::mem::take(&mut sock.relay_msgs) {
            route.borrow_mut().relay_datagram(&b, from);
        }
        if let Some(r) = relay {
            let p = route.borrow().path();
            if p != revived_net::route::Path::Trying && path_logged != Some(p) {
                path_logged = Some(p);
                log(match p {
                    revived_net::route::Path::Direct => "net: path: direct".to_string(),
                    _ => format!("net: path: through the relay {r}"),
                });
            }
        }
        if let Some(list) = mods.poll() {
            let names: Vec<&str> = list.iter().map(|m| m.name.as_str()).collect();
            log(format!("net: this server checks client mods; told it the names and checksums of {}: {}", names.len(), names.join(", ")));
            link.set_mods(list).iter().for_each(|p| send(&sock, p));
        }
        let mut closed = None;
        for e in events {
            if let Some(v) = &mut voice {
                v.engine.on_link_event(&e);
            }
            let m = match e {
                LinkEvent::Joined { player_id, players } => {
                    last_clock = None;
                    rules.joined(now());
                    quiet = false;
                    // SixM v0.3 (protocol 22): for the session's player count line.
                    crate::core::session::WELCOME_MAX_PLAYERS.store(link.max_players(), std::sync::atomic::Ordering::Relaxed);
                    crate::core::session::WELCOME_MORE.store(link.roster_pending(), std::sync::atomic::Ordering::Relaxed);
                    state.joined(player_id);
                    if let Some(id) = link.server_identifier() {
                        log(format!("net: this server knows you as {id}")); // SixM v0.3: for the owner's role lines
                    }
                    FromNet::Joined { player_id, players }
                }
                LinkEvent::Connecting { text, position, queued } => {
                    rules.answered(now());
                    FromNet::Connecting { text, position, queued }
                }
                LinkEvent::Card(card) => {
                    rules.answered(now());
                    FromNet::Card(card)
                }
                // SixM v0.5 (protocol 19): list our mods in the background; the answer goes out above.
                LinkEvent::ModsWanted => {
                    if !mods.wanted() {
                        continue;
                    }
                    FromNet::Connecting { text: "The server is checking your mods...".into(), position: 0, queued: 0 }
                }
                LinkEvent::Refused { reason, text } => {
                    closed = Some(End::Refused);
                    FromNet::Refused { reason, text }
                }
                LinkEvent::Snapshot { server_time_us, players } => FromNet::Snapshot(
                    players
                        .into_iter()
                        .map(|p| (p.id, server_time_us.saturating_sub(p.age_ms as u64 * 1000), p.state))
                        .collect(),
                ),
                LinkEvent::Event(ev) => {
                    if let Some(line) = state.event(&ev) {
                        log(line);
                    }
                    FromNet::Event(ev)
                }
                LinkEvent::Ambient { server_time_us, entities } => FromNet::Ambient { server_time_us, entities },
                LinkEvent::Entities { server_time_us, writes } => FromNet::Entities { server_time_us, writes },
                // SixM v0.3: voice frames went to the voice engine above.
                LinkEvent::Voice { .. } => continue,
                LinkEvent::Closed(why) => {
                    closed = Some(End::Closed(why));
                    if quiet {
                        log(format!("net: not back yet: {why}"));
                        continue;
                    }
                    FromNet::Closed(Some(why))
                }
            };
            if to_tick.send(m).is_err() {
                if armed {
                    super::parting::disarm();
                }
                return Over::Gone; // the tick side is gone
            }
        }
        if let Some(b) = link.clock().best() {
            if last_clock != Some((b.offset_us, b.rtt_us)) {
                last_clock = Some((b.offset_us, b.rtt_us));
                let _ = to_tick.send(FromNet::Clock { offset_us: b.offset_us, rtt_us: b.rtt_us });
            }
        }
        if let Some(end) = closed {
            meter.end();
            if armed {
                super::parting::disarm();
            }
            // The player asked for something else than to get back in.
            return leaving.map_or(Over::Ended(end), |(l, _)| Over::Left(l));
        }
        if parting && Instant::now() >= next_refresh {
            next_refresh = Instant::now() + Duration::from_millis(250);
            let to = route.borrow_mut().target(now());
            // SixM (protocol 27): sealed now, for whenever the process ends.
            if let Some(bye) = link.parting_bye().and_then(|p| sock.seal(&p, to, true).ok()) {
                if armed {
                    super::parting::refresh(bye);
                } else if let Ok(clone) = sock.try_clone_std() {
                    super::parting::arm(clone, to, bye);
                    armed = true;
                }
            }
        }
        loop {
            match from_tick.try_recv() {
                Ok(ToNet::State(s)) => {
                    if let Some(v) = &mut voice {
                        v.engine.set_own_position(s.pos);
                    }
                    if let Some(p) = link.send_state(s, now()) {
                        send(&sock, &p);
                    }
                }
                Ok(ToNet::StopRejoin) if quiet => {
                    leave(&sock, &mut link, armed);
                    meter.end();
                    stopped(to_tick);
                    return Over::Gone;
                }
                Ok(ToNet::StopRejoin) => {} // just got in
                // SixM v0.4: the console's connect, disconnect and quit.
                Ok(ToNet::Leave(_)) if matches!(leaving, Some((Leave::Quit(_), _))) => {} // nothing comes after quit
                Ok(ToNet::Leave(l)) => {
                    let why = match &l {
                        Leave::Quit(why) if link.player_id().is_some() && !why.is_empty() => split(QUIT_EVENT, &pack(&[Arg::Str(why.clone().into_bytes())])).unwrap_or_default(),
                        _ => Vec::new(),
                    };
                    let until = if why.is_empty() { 0 } else { now() + QUIT_WAIT_US };
                    why.into_iter().for_each(|e| link.send_event(e));
                    leaving = Some((l, until));
                }
                Ok(ToNet::Card(card, json)) => drop(link.answer_card(card, &json)), // the next poll sends it
                Ok(ToNet::Chat(text)) => link.send_event(Event::Chat { id: 0, text }),
                Ok(ToNet::Raw(ev)) => link.send_event(ev), // SixM v0.4: client scripts
                Ok(ToNet::Outfit(items)) => link.send_event(Event::Outfit { id: 0, items }),
                Ok(ToNet::BackWeapons(weapons)) => link.send_event(Event::BackWeapons { id: 0, weapons }),
                Ok(ToNet::Shot { origin, dir, weapon }) => link.send_event(Event::Shot { id: 0, origin, dir, weapon }),
                Ok(ToNet::HealthApplied(rev)) => link.health_applied(rev),
                Ok(ToNet::OrdersDone(rev)) => link.orders_done(rev), // SixM v0.4
                Ok(ToNet::Hit { target, damage, weapon }) => link.send_event(Event::Hit { id: 0, target, damage, weapon, component: 0, flags: 0, time_ms: 0 }),
                Ok(ToNet::AmbientOffer(on)) => link.send_event(Event::AmbientOffer { on }),
                Ok(ToNet::AmbientOutfit { key, items }) => link.send_event(Event::AmbientOutfit { key, items }),
                Ok(ToNet::AmbientKill { key, how }) => link.send_event(Event::AmbientKill { key, how }),
                Ok(ToNet::WorldWeather { prev, next, blend }) => link.send_event(Event::WorldWeather { prev, next, blend }),
                Ok(ToNet::AmbientCombat { key, weapon, target, flags, shots }) => link.send_event(Event::AmbientCombat { key, weapon, target, flags, shots }),
                Ok(ToNet::Wanted(level)) => link.send_event(Event::Wanted { id: 0, level }),
                Ok(ToNet::WorldObject { model, pos, state }) => link.send_event(Event::WorldObject { id: 0, model, pos, state }),
                Ok(ToNet::VehicleLook { key, items }) => link.send_event(Event::VehicleLook { id: 0, key, items }),
                Ok(ToNet::VehicleStatus { key, bits }) => link.send_event(Event::VehicleStatus { id: 0, key, doors_open: bits[0], doors_broken: bits[1], tyres: bits[2], windows: bits[3], body: bits[4], engine: bits[5] }),
                Ok(ToNet::Ambient(entities)) => {
                    for p in link.send_ambient(&entities, now()) {
                        send(&sock, &p);
                    }
                }
                Ok(ToNet::Entities(writes)) => {
                    for p in link.send_entities(&writes, now()) {
                        send(&sock, &p);
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    leave(&sock, &mut link, armed);
                    return Over::Gone;
                }
            }
        }
        // SixM v0.3: voice setup changes and captured frames.
        if let Some(v) = &mut voice {
            let out = v.poll(now() / 1000, &|l| log(l));
            for ev in out.events {
                link.send_event(ev);
            }
            for (target, seq, frame) in out.frames {
                if let Some(p) = link.send_voice(target, seq, frame) {
                    send(&sock, &p);
                }
            }
        }
        crate::sixm::scripts::LATENT_ROOM.store(link.bulk_room(now()), Ordering::Relaxed);
        std::thread::sleep(Duration::from_millis(2));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::mock::MockGame;
    use crate::core::session::{Phase, Session};
    use revived_net::proto::PlayerState;
    use std::sync::mpsc::channel;

    /// The client (mock game + session + net thread) against the real server and a bot-like
    /// second client, all on loopback: the bot shows up as a projected ghost, and the server sees
    /// our state.
    #[test]
    fn mock_game_sees_a_second_player_through_the_real_server() {
        let mut srv_sock = Socket::bind("127.0.0.1:0").unwrap();
        srv_sock.serve(revived_net::Identity::from_seed([1; 32]), "");
        let addr = srv_sock.local_addr().unwrap();
        let mut server = revived_server::Server::new(revived_server::Config::default(), [0, 0, 1]);
        let stop = Arc::new(AtomicBool::new(false));
        let srv_stop = stop.clone();
        let srv = std::thread::spawn(move || {
            let start = Instant::now();
            let mut next_tick = 0;
            let mut max_seen = 0;
            while !srv_stop.load(Ordering::Relaxed) {
                let t = start.elapsed().as_micros() as u64;
                while let Ok(Some((p, from))) = srv_sock.recv() {
                    for (q, to) in server.handle(p, from, t) {
                        let _ = srv_sock.send(&q, to);
                    }
                }
                if t >= next_tick {
                    next_tick = t + revived_server::TICK_US;
                    for (q, to) in server.tick(t) {
                        let _ = srv_sock.send(&q, to);
                    }
                }
                max_seen = max_seen.max(server.player_count());
                std::thread::sleep(Duration::from_millis(1));
            }
            max_seen
        });
        let epoch = Instant::now();
        let cfg = |name: &str| ClientConfig { name: name.into(), password: String::new(), version: [0, 0, 1], game_host: Default::default(), exe_sha256: [0; 32], identity: revived_net::Identity::for_bot(name) };
        // The "bot": a second net thread whose tick side sends a fixed state 10 m ahead of the mock player.
        let (bot_in_tx, _bot_in_rx) = channel();
        let (bot_out_tx, bot_out_rx) = channel();
        let bstop = stop.clone();
        let bot = std::thread::spawn(move || run(addr, None, Ok(Trust::default()), cfg("bot"), epoch, &bot_in_tx, &bot_out_rx, &bstop, false, |_, _| {}, |_| {}));
        // Our client.
        let (in_tx, in_rx) = channel();
        let (out_tx, out_rx) = channel();
        let nstop = stop.clone();
        let net = std::thread::spawn(move || run(addr, None, Ok(Trust::default()), cfg("me"), epoch, &in_tx, &out_rx, &nstop, false, |_, _| {}, |_| {}));
        let mut s = Session::new();
        let mut g = MockGame::new();
        let mut seen = false;
        for _ in 0..300 {
            std::thread::sleep(Duration::from_millis(10));
            let _ = bot_out_tx.send(ToNet::State(PlayerState { pos: [0.0, 10.0, 0.0], ..Default::default() }));
            while let Ok(m) = in_rx.try_recv() {
                s.on_net(m);
            }
            for m in s.tick(&mut g, epoch.elapsed().as_micros() as u64) {
                out_tx.send(m).unwrap();
            }
            if s.views.iter().any(|v| v.name == "bot" && v.screen.is_some_and(|p| (p[0] - 0.5).abs() < 0.01)) {
                seen = true;
                break;
            }
        }
        stop.store(true, Ordering::Relaxed);
        net.join().unwrap();
        bot.join().unwrap();
        let max_players = srv.join().unwrap();
        assert_eq!(s.phase, Phase::Joined);
        assert!(seen, "no ghost: {}", s.summary());
        assert_eq!(max_players, 2);
        assert!(s.states_sent > 0 && s.rtt_us.is_some());
    }

    /// SixM v0.5 (protocol 19): the net thread answers a server with a mod policy, and says so in the log.
    #[test]
    fn a_server_with_a_mod_policy_gets_our_mod_list() {
        let mut srv_sock = Socket::bind("127.0.0.1:0").unwrap();
        srv_sock.serve(revived_net::Identity::from_seed([1; 32]), "");
        let addr = srv_sock.local_addr().unwrap();
        let config = revived_server::Config::parse("mods_refuse = \"trainer.asi\"").unwrap();
        let mut server = revived_server::Server::new(config, [0, 0, 1]);
        let stop = Arc::new(AtomicBool::new(false));
        let cfg = ClientConfig { name: "me".into(), password: String::new(), version: [0, 0, 1], game_host: Default::default(), exe_sha256: [0; 32], identity: revived_net::Identity::for_bot("me") };
        let (in_tx, in_rx) = channel();
        let (_out_tx, out_rx) = channel();
        let (log_tx, log_rx) = channel();
        let nstop = stop.clone();
        let net = std::thread::spawn(move || run(addr, None, Ok(Trust::default()), cfg, Instant::now(), &in_tx, &out_rx, &nstop, false, |_, _| {}, move |l| drop(log_tx.send(l))));
        let start = Instant::now();
        while server.player_count() == 0 && start.elapsed() < Duration::from_secs(5) {
            let t = start.elapsed().as_micros() as u64;
            while let Ok(Some((p, from))) = srv_sock.recv() {
                for (q, to) in server.handle(p, from, t) {
                    let _ = srv_sock.send(&q, to);
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(server.player_count(), 1);
        stop.store(true, Ordering::Relaxed);
        net.join().unwrap();
        assert!(in_rx.try_iter().any(|m| matches!(m, FromNet::Connecting { text, .. } if text.contains("checking your mods"))));
        assert!(log_rx.try_iter().any(|l| l.contains("this server checks client mods")));
    }

    /// SixM (protocol 27): a server with another key than the one remembered hears nothing of us, and nothing else of the
    /// client (its files and pages) starts for it.
    #[test]
    fn only_a_server_with_the_right_key_is_talked_to() {
        for (seed, right) in [(1, true), (2, false)] {
            let mut srv = Socket::bind("127.0.0.1:0").unwrap();
            srv.serve(revived_net::Identity::from_seed([seed; 32]), "");
            let addr = srv.local_addr().unwrap();
            let expected = revived_net::Identity::from_seed([1; 32]).server_key();
            let trust = Trust::new(std::path::Path::new("unused"), "local", addr, Some(expected)).unwrap();
            let cfg = ClientConfig { name: "me".into(), password: String::new(), version: [0, 0, 1], game_host: Default::default(), exe_sha256: [0; 32], identity: revived_net::Identity::for_bot("me") };
            let stop = Arc::new(AtomicBool::new(false));
            let ((in_tx, in_rx), (_out_tx, out_rx), (key_tx, key_rx)) = (channel(), channel(), channel());
            let nstop = stop.clone();
            let net = std::thread::spawn(move || run(addr, None, Ok(trust), cfg, Instant::now(), &in_tx, &out_rx, &nstop, false, move |k, _| key_tx.send(k).unwrap(), |_| {}));
            let (start, mut hellos) = (Instant::now(), 0);
            while start.elapsed() < Duration::from_secs(5) && hellos == 0 && !net.is_finished() {
                while let Ok(Some(_)) = srv.recv() {
                    hellos += 1;
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            stop.store(true, Ordering::Relaxed);
            net.join().unwrap();
            assert_eq!((hellos > 0, key_rx.try_iter().collect::<Vec<_>>()), (right, if right { vec![expected] } else { vec![] }));
            assert_eq!(in_rx.try_iter().any(|m| matches!(m, FromNet::Refused { .. })), !right);
        }
    }

    /// A server process: `key` and `port` survive it, nothing else does.
    struct Process {
        stop: Arc<AtomicBool>,
        kick: Arc<AtomicBool>,
        thread: std::thread::JoinHandle<Vec<String>>,
        addr: SocketAddr,
    }

    impl Process {
        fn start(addr: SocketAddr, key: u8, config: &str) -> Self {
            let mut sock = Socket::bind(addr).unwrap();
            sock.serve(revived_net::Identity::from_seed([key; 32]), "");
            let addr = sock.local_addr().unwrap();
            let (stop, kick) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
            let mut server = revived_server::Server::new(revived_server::Config::parse(config).unwrap(), [0, 0, 1]);
            let (sstop, skick) = (stop.clone(), kick.clone());
            let thread = std::thread::spawn(move || {
                let (start, mut next_tick, mut joined) = (Instant::now(), 0, Vec::new());
                loop {
                    let t = start.elapsed().as_micros() as u64;
                    while let Ok(Some((p, from))) = sock.recv() {
                        for (q, to) in server.handle(p, from, t) {
                            let _ = sock.send(&q, to);
                        }
                    }
                    if t >= next_tick {
                        next_tick = t + revived_server::TICK_US;
                        sock.keep(&server.channels());
                        for (id, name) in server.player_names() {
                            if !joined.contains(&name) {
                                joined.push(name);
                            }
                            if skick.load(Ordering::Relaxed) {
                                server.drop_player(id, "enough", "kicked", t);
                            }
                        }
                        for (q, to) in server.tick(t) {
                            let _ = sock.send(&q, to);
                        }
                    }
                    if sstop.load(Ordering::Relaxed) {
                        for (q, to) in server.shutdown_with("restarting") {
                            let _ = sock.send(&q, to);
                        }
                        return joined;
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            });
            Self { stop, kick, thread, addr }
        }

        /// Who was in.
        fn stop(self) -> Vec<String> {
            self.stop.store(true, Ordering::Relaxed);
            self.thread.join().unwrap()
        }
    }

    /// The game's side: a session ticking against the mock game, and the real net thread.
    struct Game {
        s: Session,
        g: MockGame,
        rx: Receiver<FromNet>,
        tx: Sender<ToNet>,
        epoch: Instant,
        net: std::thread::JoinHandle<()>,
        proofs: Receiver<[u8; 32]>,
        /// Every phase it went through.
        phases: Vec<Phase>,
    }

    impl Game {
        fn join(addr: SocketAddr, name: &str) -> Self {
            Self::join_with(addr, name, false)
        }

        fn join_with(addr: SocketAddr, name: &str, parting: bool) -> Self {
            let cfg = ClientConfig { name: name.into(), password: String::new(), version: [0, 0, 1], game_host: Default::default(), exe_sha256: [0; 32], identity: revived_net::Identity::for_bot(name) };
            let ((in_tx, rx), (tx, out_rx), (key_tx, proofs)) = (channel(), channel(), channel());
            let epoch = Instant::now();
            let stop = Arc::new(AtomicBool::new(false));
            let net = std::thread::spawn(move || {
                run(addr, None, Ok(Trust::default()), cfg, epoch, &in_tx, &out_rx, &stop, parting, move |k, _| key_tx.send(k).unwrap_or(()), |_| {});
            });
            Self { s: Session::new(), g: MockGame::new(), rx, tx, epoch, net, proofs, phases: Vec::new() }
        }

        /// Ticks until `done` says so; panics after `limit_s`.
        fn until(&mut self, limit_s: u64, what: &str, done: impl Fn(&Session) -> bool) {
            let start = Instant::now();
            while !done(&self.s) {
                assert!(start.elapsed() < Duration::from_secs(limit_s), "{what}: {} {:?}", self.s.hud("v"), self.s.rejoin);
                while let Ok(m) = self.rx.try_recv() {
                    self.s.on_net(m);
                    if self.phases.last() != Some(&self.s.phase) {
                        self.phases.push(self.s.phase);
                    }
                }
                for m in self.s.tick(&mut self.g, self.epoch.elapsed().as_micros() as u64) {
                    let _ = self.tx.send(m);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn ended(self) {
            let start = Instant::now();
            while !self.net.is_finished() {
                assert!(start.elapsed() < Duration::from_secs(5), "the net thread goes on");
                std::thread::sleep(Duration::from_millis(5));
            }
            self.net.join().unwrap();
        }
    }

    const ANY: ([u8; 4], u16) = ([127, 0, 0, 1], 0);

    #[test]
    fn a_restarted_server_gets_its_player_back_without_the_old_session() {
        let _l = crate::core::parting::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let armed = crate::core::parting::is_armed;
        let first = Process::start(ANY.into(), 1, "");
        let addr = first.addr;
        // Another player who doesn't come back.
        let mut old = Game::join(addr, "old");
        old.until(5, "old joins", |s| s.phase == Phase::Joined);
        let mut me = Game::join_with(addr, "me", true);
        me.until(5, "join", |s| s.phase == Phase::Joined && armed() && s.views.iter().any(|v| v.name == "old"));
        assert_eq!(first.stop(), ["old", "me"]);
        me.until(5, "hears the shutdown", |s| s.phase == Phase::Rejoining);
        assert!(!armed(), "no goodbye for a session that is over");
        assert!(me.s.views.is_empty());
        let panel = me.s.rejoin_panel().unwrap();
        assert_eq!(panel.title, "The server shut down");
        assert!(panel.line.starts_with("Rejoining in "), "{panel:?}");
        old.tx.send(ToNet::StopRejoin).unwrap();
        old.until(5, "old stops", |s| s.phase == Phase::Closed);
        old.ended();
        // The first try may meet nobody.
        std::thread::sleep(Duration::from_secs(3));
        let second = Process::start(addr, 1, "");
        me.until(40, "comes back", |s| s.phase == Phase::Joined);
        me.until(5, "sends states again", |s| s.rtt_us.is_some() && armed());
        assert!(me.s.views.is_empty() && me.s.rejoin_panel().is_none() && me.s.closed.is_none());
        assert_eq!(me.proofs.try_iter().count(), 2, "the server proves its key every time");
        second.kick.store(true, Ordering::Relaxed);
        me.until(5, "is kicked", |s| s.phase == Phase::Closed);
        assert!(me.s.closed.as_deref().is_some_and(|c| c.contains("removed you")), "{:?}", me.s.closed);
        me.ended();
        assert_eq!(second.stop(), ["me"]);
    }

    #[test]
    fn a_server_that_says_no_or_has_another_key_ends_the_return() {
        for (key, config, want) in [(1, "password = \"new\"", "Password"), (2, "", "key has changed")] {
            let first = Process::start(ANY.into(), 1, "");
            let addr = first.addr;
            let mut me = Game::join(addr, "me");
            me.until(5, "join", |s| s.phase == Phase::Joined);
            first.stop();
            let second = Process::start(addr, key, config);
            me.until(20, "refused", |s| s.phase == Phase::Refused);
            assert!(me.s.refused.as_deref().is_some_and(|r| r.contains(want)), "{:?}", me.s.refused);
            assert!(me.s.rejoin_panel().is_none());
            me.ended();
            assert!(second.stop().is_empty());
        }
    }

    #[test]
    fn the_player_can_stop_a_try_that_waits_in_the_queue() {
        let first = Process::start(ANY.into(), 1, "");
        let addr = first.addr;
        let mut me = Game::join(addr, "me");
        me.until(5, "join", |s| s.phase == Phase::Joined);
        first.stop();
        // The default limit, as `WELCOME_MAX_PLAYERS` is shared with the other tests.
        let second = Process::start(addr, 1, "max_players = 16\nqueue_size = 5");
        let mut others: Vec<Game> = (0..16).map(|i| Game::join(addr, &format!("other{i}"))).collect();
        others.iter_mut().for_each(|o| o.until(5, "takes a slot", |s| s.phase == Phase::Joined));
        me.until(20, "queued", |s| s.rejoin_panel().is_some_and(|p| p.line.contains("in the queue: 1 of 1")));
        me.tx.send(ToNet::StopRejoin).unwrap();
        me.until(5, "stops", |s| s.phase == Phase::Closed);
        assert!(me.s.closed.as_deref().is_some_and(|c| c.contains("you stopped rejoining")), "{:?}", me.s.closed);
        me.ended();
        assert!(!second.stop().contains(&"me".to_string()));
    }

    /// What the DLL's entry hears from the net thread: which server it is on, and whether the game was ended.
    #[derive(Clone, Debug, PartialEq)]
    enum Said {
        At(Option<SocketAddr>),
        Quit,
        Log(String),
    }

    fn serve_from(first: SocketAddr, password: &str) -> (Game, Receiver<Said>) {
        let cfg = ClientConfig { name: "me".into(), password: String::new(), version: [0, 0, 1], game_host: Default::default(), exe_sha256: [0; 32], identity: revived_net::Identity::for_bot("me") };
        let ((in_tx, rx), (tx, out_rx), (said, heard), (_, proofs)) = (channel(), channel(), channel(), channel());
        let epoch = Instant::now();
        let first = Target { server: first, relay: None, trust: Ok(Trust::default()), password: password.into() };
        let (at, log) = (said.clone(), said.clone());
        let net = std::thread::spawn(move || {
            serve(first, cfg, epoch, in_tx, out_rx, Default::default(), false, move |s| at.send(Said::At(s.map(|(a, ..)| a))).unwrap_or(()), move || said.send(Said::Quit).unwrap_or(()), move |l| log.send(Said::Log(l)).unwrap_or(()))
        });
        let mut s = Session::new();
        s.console.resolve = Some(Arc::new(|name, password| crate::sixm::console::resolve(std::path::Path::new("unused"), name, password)));
        (Game { s, g: MockGame::new(), rx, tx, epoch, net, proofs, phases: Vec::new() }, heard)
    }

    #[test]
    fn the_console_leaves_and_joins_servers_and_quits() {
        let first = Process::start(ANY.into(), 1, "password = \"one\"");
        let second = Process::start(ANY.into(), 2, "password = \"two\"");
        let (a, b) = (first.addr, second.addr);
        let (mut me, heard) = serve_from(a, "one");
        me.until(5, "joins the first", |s| s.phase == Phase::Joined);
        me.s.console.screen.submit("disconnect");
        me.until(5, "leaves", |s| s.phase == Phase::Closed);
        assert_eq!(me.s.closed.as_deref(), Some("you disconnected"));
        // Without its password, the second says no, and the first one's isn't tried on it.
        me.s.console.screen.submit(&format!("connect {b}"));
        me.until(5, "is refused", |s| s.phase == Phase::Refused);
        me.s.console.screen.submit(&format!("connect {b} two"));
        me.until(5, "joins the second", |s| s.phase == Phase::Joined);
        // Straight from one to the other.
        me.s.console.screen.submit(&format!("connect {a} one"));
        me.until(5, "leaves the second", |s| s.phase == Phase::Connecting);
        assert!(me.s.views.is_empty() && me.s.rejoin.is_none());
        me.until(5, "is back on the first", |s| s.phase == Phase::Joined);
        assert!(!me.phases.contains(&Phase::Rejoining));
        // A lost server: the player goes elsewhere instead of waiting for it.
        first.stop();
        me.until(5, "waits for the first", |s| s.phase == Phase::Rejoining);
        me.s.console.screen.submit(&format!("connect {b} two"));
        me.until(5, "joins the second instead", |s| s.phase == Phase::Joined);
        assert!(me.s.rejoin.is_none() && me.s.rejoin_panel().is_none());
        me.s.console.screen.submit("quit dinner");
        for m in me.s.tick(&mut me.g, me.epoch.elapsed().as_micros() as u64) {
            let _ = me.tx.send(m);
        }
        let said = {
            me.ended();
            heard.try_iter().collect::<Vec<_>>()
        };
        let told: Vec<&Said> = said.iter().filter(|s| !matches!(s, Said::Log(_))).collect();
        let at = |s| Said::At(s);
        assert_eq!(told, [&at(Some(a)), &at(None), &at(None), &at(Some(b)), &at(None), &at(Some(b)), &at(None), &at(Some(a)), &at(None), &at(Some(b)), &at(None), &Said::Quit], "{said:?}");
        assert!(!format!("{said:?}").contains("two"), "no password in the log");
        assert_eq!(second.stop(), ["me"]);
    }

    #[test]
    fn a_first_join_nobody_answers_is_not_tried_again() {
        let nobody = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let mut me = Game::join(nobody.local_addr().unwrap(), "me");
        me.until(15, "gives up", |s| s.phase == Phase::Closed);
        assert!(!me.phases.contains(&Phase::Rejoining));
        me.ended();
    }

    /// B92 clean leave, end to end on loopback: our net thread (parting on) joins the real server;
    /// then, as if the process ended, only `parting::send` speaks for us. The other player gets
    /// Leave right away instead of after the server's 10 s timeout.
    #[test]
    fn the_parting_bye_from_detach_makes_the_server_send_leave() {
        let _l = crate::core::parting::TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        crate::core::parting::disarm();
        let mut srv_sock = Socket::bind("127.0.0.1:0").unwrap();
        srv_sock.serve(revived_net::Identity::from_seed([1; 32]), "");
        let addr = srv_sock.local_addr().unwrap();
        let mut server = revived_server::Server::new(revived_server::Config::default(), [0, 0, 1]);
        let stop = Arc::new(AtomicBool::new(false));
        let srv_stop = stop.clone();
        let srv = std::thread::spawn(move || {
            let start = Instant::now();
            let mut next_tick = 0;
            let mut left = Vec::new();
            while !srv_stop.load(Ordering::Relaxed) {
                let t = start.elapsed().as_micros() as u64;
                while let Ok(Some((p, from))) = srv_sock.recv() {
                    for (q, to) in server.handle(p, from, t) {
                        let _ = srv_sock.send(&q, to);
                    }
                }
                if t >= next_tick {
                    next_tick = t + revived_server::TICK_US;
                    for (q, to) in server.tick(t) {
                        let _ = srv_sock.send(&q, to);
                    }
                }
                for l in server.log.drain(..) {
                    if let revived_server::LogLine::Left { name, why, .. } = l {
                        left.push(format!("{name} {why}"));
                    }
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            left
        });
        let epoch = Instant::now();
        let cfg = |name: &str| ClientConfig { name: name.into(), password: String::new(), version: [0, 0, 1], game_host: Default::default(), exe_sha256: [0; 32], identity: revived_net::Identity::for_bot(name) };
        let (other_tx, other_rx) = channel();
        let (_other_out, other_out_rx) = channel::<ToNet>();
        let ostop = stop.clone();
        let other = std::thread::spawn(move || run(addr, None, Ok(Trust::default()), cfg("other"), epoch, &other_tx, &other_out_rx, &ostop, false, |_, _| {}, |_| {}));
        let (me_tx, _me_rx) = channel();
        let (me_out, me_out_rx) = channel::<ToNet>();
        let mstop = stop.clone();
        let me = std::thread::spawn(move || run(addr, None, Ok(Trust::default()), cfg("me"), epoch, &me_tx, &me_out_rx, &mstop, true, |_, _| {}, |_| {}));
        let wait = Instant::now();
        while !crate::core::parting::is_armed() && wait.elapsed() < Duration::from_secs(3) {
            let _ = me_out.send(ToNet::State(PlayerState::default()));
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(crate::core::parting::is_armed(), "the net thread never armed a parting Bye");
        // Some traffic after it was armed, so the ready Bye isn't the very next packet.
        for _ in 0..10 {
            let _ = me_out.send(ToNet::State(PlayerState::default()));
            std::thread::sleep(Duration::from_millis(20));
        }
        let sent_at = Instant::now();
        assert!(crate::core::parting::send());
        let mut leave_after = None;
        while sent_at.elapsed() < Duration::from_secs(3) {
            if let Ok(FromNet::Event(Event::Leave { .. })) = other_rx.recv_timeout(Duration::from_millis(50)) {
                leave_after = Some(sent_at.elapsed());
                break;
            }
        }
        stop.store(true, Ordering::Relaxed);
        me.join().unwrap();
        other.join().unwrap();
        let left = srv.join().unwrap();
        let after = leave_after.expect("no Leave within 3 s of the parting Bye");
        assert!(after < Duration::from_secs(1), "Leave took {after:?}");
        assert_eq!(left.first().map(String::as_str), Some("me bye"), "server log: {left:?}");
        assert!(!crate::core::parting::is_armed(), "stopping disarms");
    }
}
