//! Player records: what is stored survives a crash at any byte, 50,000 of them are searched in time, and only the
//! player who was shown a warning can confirm it.

use super::*;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const DAY: u64 = 86_400;

fn dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("sixm-records-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn ids(n: u32) -> Vec<String> {
    vec![format!("sixm:{:040x}", u128::from(n) * 0x9e37_79b9_7f4a_7c15), "ip:25.1.2.3".into()]
}

fn who(n: u32) -> Who {
    Who::parse(&ids(n)[0]).unwrap()
}

fn open(dir: &Path, days: u32, t: &Arc<AtomicU64>) -> Records {
    let t = t.clone();
    let (r, log) = Records::open(dir, Settings { on: true, days });
    assert!(!log.iter().any(|l| l.contains("WARNING")), "{log:?}");
    r.with_clock(move || t.load(Ordering::Relaxed))
}

fn clock(at: u64) -> Arc<AtomicU64> {
    Arc::new(AtomicU64::new(at))
}

fn ban(n: u32, until: Option<u64>, at: u64) -> Ban {
    Ban { identifier: ids(n)[0].clone(), until, at, by: "Mo".into(), reason: "griefing".into() }
}

/// Passes `secs` one tick a second, as the server does.
fn pass(r: &mut Records, t: &Arc<AtomicU64>, secs: u64) -> Vec<Tell> {
    (0..secs).flat_map(|_| {
        t.fetch_add(1, Ordering::Relaxed);
        r.tick()
    }).collect()
}

#[test]
fn a_player_is_read_as_they_were_written_and_nothing_less() {
    let act = |kind, until, undone, seen, address| Action { id: "W-7K3F9Q".into(), kind, at: 5, by: "Mö".into(), reason: "a\"b".into(), until, address, undone, seen };
    let p = Player {
        first: 1,
        last: u64::MAX,
        played: 3,
        visits: 4,
        names: vec!["Ari".into(), "ари".into()],
        actions: vec![act(Kind::Note, None, None, None, false), act(Kind::Warn, None, Some((9, "x".into())), Some(8), false), act(Kind::Ban, Some(77), None, None, true)],
    };
    let b = p.encode();
    assert_eq!(Player::decode(&b), Some(p));
    assert!((0..b.len()).all(|n| Player::decode(&b[..n]).is_none()));
    assert!(Player::decode(&[&b[..], &[0]].concat()).is_none());
    // Nothing in it makes the reader panic.
    for i in 0..b.len() {
        for v in [0, 1, 0x7f, 0xff] {
            let mut c = b.clone();
            c[i] = v;
            let _ = Player::decode(&c);
        }
    }
}

#[test]
fn visits_names_and_time_played_add_up_and_come_back_after_a_restart() {
    let (d, t) = (dir("visits"), clock(1_000_000));
    let mut r = open(&d, 0, &t);
    r.tick();
    r.joined(3, "Ari", &ids(1));
    pass(&mut r, &t, 400);
    // The machine slept for a day: nobody played that long.
    t.fetch_add(DAY, Ordering::Relaxed);
    r.tick();
    pass(&mut r, &t, 100);
    r.left(3);
    t.fetch_add(50, Ordering::Relaxed);
    r.joined(5, "Bea", &ids(1));
    r.joined(6, "Cam", &ids(2));
    r.left(5);
    r.joined(5, "Ari", &ids(1));
    let lines = r.finish();
    assert!(lines.is_empty(), "{lines:?}");

    let r = open(&d, 0, &t);
    let p = r.get(who(1)).unwrap();
    assert_eq!((p.first, p.last, p.played, p.visits), (1_000_000, 1_000_550 + DAY, 500, 3));
    assert_eq!(p.names, ["Bea", "Ari"], "the newest last, each once");
    assert_eq!(r.len(), 2);
    // No address, anywhere.
    drop(r);
    let bytes = std::fs::read(d.join(FILE)).unwrap();
    assert!(!bytes.windows(8).any(|w| w == b"25.1.2.3"));
}

/// A crash can cut the file at any byte: every player is then as of some write, and whoever was there before is whole.
#[test]
fn a_crash_in_the_middle_of_a_write_costs_at_most_the_newest_change() {
    let (d, t) = (dir("crash"), clock(1_000));
    let file = d.join(FILE);
    let mut r = open(&d, 0, &t);
    r.joined(1, "Ari", &ids(1));
    r.warn(who(1), "Mo", "first").unwrap();
    r.wait_written();
    let before = std::fs::metadata(&file).unwrap().len() as usize;
    r.warn(who(1), "Mo", "second").unwrap();
    r.wait_written();
    // The process is gone without a goodbye.
    r.writer.as_mut().unwrap().abandon();
    drop(r);
    let whole = std::fs::read(&file).unwrap();
    assert!(whole.len() > before);
    for cut in before..=whole.len() {
        let d = dir("crash-cut");
        std::fs::write(d.join(FILE), &whole[..cut]).unwrap();
        let (r, log) = Records::open(&d, Settings { on: true, days: 0 });
        let reasons: Vec<&str> = r.get(who(1)).unwrap().actions.iter().map(|a| a.reason.as_str()).collect();
        let want: &[&str] = if cut == whole.len() { &["first", "second"] } else { &["first"] };
        assert_eq!(reasons, want, "cut at {cut}: {log:?}");
    }
    // Damage in the middle: said, and what came before it is read.
    let mut bad = whole.clone();
    bad[before + 20] ^= 0xff;
    let d = dir("crash-bad");
    std::fs::write(d.join(FILE), &bad).unwrap();
    let (mut r, _) = Records::open(&d, Settings { on: true, days: 0 });
    assert_eq!(r.get(who(1)).unwrap().actions.len(), 1);
    // It goes on from there.
    r.note(who(1), "Mo", "third").unwrap();
    r.finish();
    assert_eq!(Records::open(&d, Settings { on: true, days: 0 }).0.get(who(1)).unwrap().actions.len(), 2);
}

/// Prints the times; the limits are far above them, for slow and busy machines.
#[test]
fn fifty_thousand_records_are_opened_searched_and_changed_in_time() {
    const N: u32 = 50_000;
    let (d, t) = (dir("many"), clock(10_000_000));
    {
        let mut store = KvpStore::open_salvaged(&d, STORE, LIMITS).unwrap().0;
        for n in 0..N {
            let by = Action { id: format!("N-{n:06}"), kind: Kind::Note, at: 5, by: "Mo".into(), reason: "said hello in the chat".into(), until: None, address: false, undone: None, seen: None };
            let p = Player { first: 1, last: u64::from(n), played: 60, visits: 2, names: vec![format!("Player {n}"), format!("Nick{}", n % 977)], actions: if n % 10 == 0 { vec![by] } else { vec![] } };
            store.write(&who(n).0, Some(KvpValue::Str(p.encode())), false).unwrap();
        }
        store.flush().unwrap();
    }
    let start = Instant::now();
    let mut r = open(&d, 0, &t);
    let opened = start.elapsed();
    assert_eq!(r.len(), N as usize);
    for i in 0..100u32 {
        r.joined(i as u8, "Nick", &ids(i));
    }
    let mut slowest = Duration::ZERO;
    let mut timed = |q: &str, total: usize, first: Who| {
        let start = Instant::now();
        let (n, found) = r.find(q, 50);
        let took = start.elapsed();
        assert_eq!((n, found[0].who), (total, first), "{q}");
        println!("search {q:?}: {n} found in {took:?}");
        slowest = slowest.max(took);
    };
    timed("", 50_000, who(99).max(*(0..100).map(who).collect::<Vec<_>>().iter().max().unwrap()));
    timed("player 49999", 1, who(49_999));
    timed(&ids(41_234)[0], 1, who(41_234));
    timed(&ids(41_234)[0][..45], 1, who(41_234));
    timed("n-000120", 1, who(120));
    assert_eq!(r.find("no such name", 50), (0, vec![]));
    let start = Instant::now();
    let id = r.warn(who(5), "Mo", "x").unwrap();
    let warned = start.elapsed();
    let start = Instant::now();
    r.wait_written();
    println!("opened {N} in {opened:?} ({} KiB), slowest search {slowest:?}, a warning {warned:?}, on the disk {:?} later", r.bytes / 1024, start.elapsed());
    assert!(r.of_action(&id).is_some());
    assert!(opened < Duration::from_secs(20) && slowest < Duration::from_millis(1000) && warned < Duration::from_millis(500));
}

#[test]
fn a_warning_is_confirmed_only_by_the_player_it_was_shown_to() {
    let t = clock(1_000);
    let mut r = Records::default().with_clock({
        let t = t.clone();
        move || t.load(Ordering::Relaxed)
    });
    r.joined(1, "Ari", &ids(1));
    r.joined(2, "Bea", &ids(2));
    let a = r.warn(who(1), "Mo (dashboard)", "No ramming").unwrap();
    let b = r.warn(who(1), "console", "No spam").unwrap();
    // Not sent yet.
    assert!(r.confirm(1, &a).is_err());
    assert_eq!(r.tick(), [Tell::Warning { id: 1, action: a.clone(), by: "Mo".into(), reason: "No ramming".into() }]);
    // Too soon, someone else, another warning, nonsense.
    assert!(r.confirm(1, &a).is_err());
    assert!(pass(&mut r, &t, 10).is_empty(), "said once");
    for (id, action) in [(2, &a), (3, &a), (1, &b), (1, &"W-XXXXXX".to_string()), (1, &String::new())] {
        assert!(r.confirm(id, action).is_err(), "{id} {action}");
    }
    assert!(r.get(who(1)).unwrap().actions.iter().all(|a| a.seen.is_none()));
    // Once more after a while, in case the game was restarted.
    assert_eq!(pass(&mut r, &t, 25).len(), 1);
    r.confirm(1, &a).unwrap();
    assert!(r.confirm(1, &a).is_err(), "once");
    assert_eq!(r.get(who(1)).unwrap().actions[0].state(t.load(Ordering::Relaxed)), "confirmed");
    // The next one; undone, it goes away and can't be confirmed.
    assert_eq!(r.tick(), [Tell::Warning { id: 1, action: b.clone(), by: String::new(), reason: "No spam".into() }]);
    r.undo(&b, "Ada").unwrap();
    assert!(r.undo(&b, "Ada").unwrap_err().contains("already undone by Ada"));
    assert_eq!(r.tick(), [Tell::Gone { id: 1, action: b.clone() }]);
    pass(&mut r, &t, 5);
    assert!(r.confirm(1, &b).is_err());
}

#[test]
fn a_warning_waits_for_the_next_visit_also_over_a_restart() {
    let (d, t) = (dir("away"), clock(1_000));
    let mut r = open(&d, 0, &t);
    r.joined(1, "Ari", &ids(1));
    r.left(1);
    let a = r.warn(who(1), "Mo", "No ramming").unwrap();
    assert!(pass(&mut r, &t, 60).is_empty());
    r.finish();
    let mut r = open(&d, 0, &t);
    r.joined(9, "Ari again", &ids(1));
    assert!(matches!(&r.tick()[..], [Tell::Warning { id: 9, action, .. }] if *action == a));
    // Left before reading it: it waits again.
    r.left(9);
    r.joined(9, "Bea", &ids(2));
    assert!(pass(&mut r, &t, 40).is_empty(), "the slot's next player isn't asked");
    assert!(r.confirm(9, &a).is_err());
}

#[test]
fn records_go_after_their_time_unless_a_ban_is_in_force() {
    let (d, t) = (dir("days"), clock(1_000 * DAY));
    let mut r = open(&d, 30, &t);
    for n in 1..=4 {
        r.joined(n as u8, &format!("P{n}"), &ids(n));
    }
    r.banned(who(2), &ban(2, None, t.load(Ordering::Relaxed)), "perm", "").unwrap();
    r.banned(who(3), &ban(3, Some(1_010 * DAY), t.load(Ordering::Relaxed)), "10d", "").unwrap();
    (1..=3).for_each(|n| r.left(n));
    let kept = |r: &Records| (1..=4).filter(|n| r.get(who(*n)).is_some()).collect::<Vec<u32>>();
    t.fetch_add(29 * DAY, Ordering::Relaxed);
    r.tick();
    assert_eq!(kept(&r), [1, 2, 3, 4]);
    t.fetch_add(2 * DAY, Ordering::Relaxed);
    r.tick();
    assert_eq!(kept(&r), [1, 2, 3, 4], "the clock may have jumped by mistake");
    pass(&mut r, &t, SETTLE_S);
    assert_eq!(kept(&r), [2, 4], "the permanent ban, and one who is still here");
    assert!(r.take_log().iter().any(|l| l.contains("2 deleted, 30 days")));
    // Lifted, it goes at the next look.
    r.lifted(&ban(2, None, 0), "Ada", true);
    pass(&mut r, &t, SWEEP_EVERY_S);
    r.finish();
    let bytes = std::fs::read(d.join(FILE)).unwrap();
    assert!(!bytes.windows(20).any(|w| w == who(1).0), "gone from the file, not only from its index");
    assert_eq!(kept(&open(&d, 30, &t)), [4]);
}

#[test]
fn a_deleted_player_is_gone_from_the_disk_and_starts_anew() {
    let (d, t) = (dir("delete"), clock(5_000));
    let mut r = open(&d, 0, &t);
    r.joined(1, "Secretname", &ids(1));
    r.joined(2, "Bea", &ids(2));
    let a = r.warn(who(1), "Mo", "Secretreason").unwrap();
    r.tick();
    r.left(2);
    let has = |s: &str| std::fs::read(d.join(FILE)).unwrap().windows(s.len()).any(|w| w == s.as_bytes());
    r.wait_written();
    assert!(has("Secretreason") && has("Bea"));
    let json = r.json(who(1)).unwrap();
    assert!(json.contains("\"Secretreason\"") && json.contains(&ids(1)[0]) && !json.contains("25.1.2.3"), "{json}");
    assert!(r.delete(who(1)) && r.delete(who(2)) && !r.delete(who(2)));
    r.wait_written();
    assert!(!has("Secretreason") && !has("Bea"));
    // Still here: a new record, and the old one's warning goes from the screen.
    let p = r.get(who(1)).unwrap();
    assert_eq!((p.visits, p.actions.len(), p.name()), (1, 0, "Secretname"));
    assert!(r.of_action(&a).is_none());
    assert_eq!(r.tick(), [Tell::Gone { id: 1, action: a }]);
}

#[test]
fn turned_off_nothing_is_stored_and_a_player_is_forgotten_as_they_leave() {
    let (d, t) = (dir("off"), clock(5_000));
    let mut r = open(&d, 0, &t);
    r.joined(1, "Ari", &ids(1));
    r.finish();
    let stored = std::fs::read(d.join(FILE)).unwrap();
    let (mut r, log) = Records::open(&d, Settings { on: false, days: 0 });
    assert!(log.iter().any(|l| l.contains("off")) && log.iter().any(|l| l.contains("still holds earlier ones")), "{log:?}");
    assert!(r.is_empty() && !r.on());
    r.joined(1, "Bea", &ids(2));
    assert!(r.warn(who(2), "Mo", "x").is_some());
    assert_eq!(r.tick().len(), 1, "warnings work while they are here");
    r.left(1);
    assert!(r.is_empty() && r.of_action("W").is_none() && r.warn(who(2), "Mo", "x").is_none());
    r.finish();
    assert_eq!(std::fs::read(d.join(FILE)).unwrap(), stored);
}

#[test]
fn a_ban_on_an_address_is_undone_without_the_record_naming_it() {
    let t = clock(9_000);
    let mut r = Records::default().with_clock(move || t.load(Ordering::Relaxed));
    r.joined(1, "Ari", &ids(1));
    r.joined(2, "Bea", &ids(2));
    let b = Ban { identifier: "ip:25.1.2.3".into(), ..ban(1, None, 8_999) };
    let one = r.banned(who(1), &b, "perm", "").unwrap();
    r.banned(who(2), &ban(2, None, 8_999), "perm", "").unwrap();
    assert!(!r.json(who(1)).unwrap().contains("25.1") && r.find("ari", 1).1[0].banned);
    r.lifted(&Ban { at: 1, ..b.clone() }, "Ada", true);
    assert!(r.of_action(&one).unwrap().1.undone.is_none(), "another ban of that address");
    r.lifted(&b, "Ada", true);
    assert_eq!(r.of_action(&one).unwrap().1.undone, Some((9_000, "Ada".into())));
    assert!(r.find("bea", 1).1[0].banned);
}

#[test]
fn a_history_keeps_its_newest_and_what_still_counts() {
    let t = clock(9_000);
    let mut r = Records::default().with_clock(move || t.load(Ordering::Relaxed));
    r.joined(1, "Ari", &ids(1));
    let first = r.warn(who(1), "Mo", "still unread").unwrap();
    let old = r.note(who(1), "Mo", "old").unwrap();
    for _ in 0..MAX_ACTIONS {
        r.note(who(1), "Mo", &"n".repeat(MAX_NOTE + 10)).unwrap();
    }
    let p = r.get(who(1)).unwrap();
    assert_eq!((p.actions.len(), p.actions[0].id.as_str(), p.actions[1].reason.len()), (MAX_ACTIONS, first.as_str(), MAX_NOTE));
    assert!(r.of_action(&old).is_none());
    let w = [r.get(who(1)).unwrap().encode().len()];
    assert!(w[0] < LIMITS.value);
}

/// Nobody can make room: who is in the file stays up to date, and who is new isn't stored.
#[test]
fn a_full_store_still_saves_what_happens_to_players_it_has() {
    let (d, t) = (dir("full"), clock(5_000));
    let mut r = open(&d, 0, &t);
    r.joined(1, "Ari", &ids(1));
    r.note(who(1), "Mo", "x").unwrap();
    r.bytes = MAX_BYTES;
    r.warn(who(1), "Mo", "no ramming").unwrap();
    r.joined(2, "Bea", &ids(2));
    assert!(r.take_log().iter().any(|l| l.contains("full, and every player has a history")));
    r.finish();
    let r = open(&d, 0, &t);
    assert_eq!(r.get(who(1)).unwrap().count(Kind::Warn), 1);
    assert_eq!(r.len(), 1);
}
