//! SixM: FiveM's `playerEnteredScope` and `playerLeftScope` in Lua, JavaScript and C#: with and without `scoped_sync`,
//! over a lossy network that reorders, through joins, leaves, timeouts, bucket moves and reused IDs.

use super::script_world::{run_with, setup_configured, setup_files};
use super::*;
use revived_server::console::{Console, Source};
use revived_server::scripting::Scripting;
use sixm_lua::LuaRuntime;
use std::collections::BTreeSet;

#[path = "../../../crates/sixm-lua/tests/dotnet/build.rs"]
mod build;

const LUA: &str = r#"
AddEventHandler('playerEnteredScope', function(data)
    print('lua in ' .. data['player'] .. ' ' .. data['for'] .. (type(data.player) == 'string' and source == '' and '' or ' WRONG'))
end)
AddEventHandler('playerLeftScope', function(data) print('lua out ' .. data['player'] .. ' ' .. data['for']) end)
AddEventHandler('playerJoining', function() print('lua join ' .. source) end)
AddEventHandler('playerDropped', function() print('lua drop ' .. source) end)
AddEventHandler('onPlayerBucketChange', function(p, to) print('lua bucket ' .. p .. ' ' .. to) end)
"#;
const JS: &str = r#"
on('playerEnteredScope', (data) => console.log(`js in ${data.player} ${data.for}`));
on('playerLeftScope', (data) => console.log(`js out ${data.player} ${data.for}`));
"#;

type Pairs = BTreeSet<(u8, u8)>;

/// What one language's script knows after its lines, checking that nothing came twice or for nobody.
struct Heard {
    prefix: &'static str,
    pairs: Pairs,
}

impl Heard {
    fn new(prefix: &'static str) -> Self {
        Self { prefix, pairs: Pairs::new() }
    }

    fn hear(&mut self, lines: &[String]) {
        for l in lines {
            let Some((_, rest)) = l.split_once(&format!("{} ", self.prefix)) else { continue };
            let words: Vec<&str> = rest.split(' ').collect();
            let id = |i: usize| words[i].parse::<u8>().unwrap_or_else(|_| panic!("{l}"));
            match words[0] {
                "in" => assert!(words.len() == 3 && self.pairs.insert((id(1), id(2))), "twice in: {l}"),
                "out" => assert!(words.len() == 3 && self.pairs.remove(&(id(1), id(2))), "out, but never in: {l}"),
                // By the time a player joins, is dropped or changed buckets, it is in no scope.
                "join" | "drop" | "bucket" => assert!(!self.pairs.iter().any(|(p, f)| [*p, *f].contains(&id(1))), "{l}: {:?}", self.pairs),
                _ => {}
            }
        }
    }
}

struct Play {
    w: World,
    console: Console<LuaRuntime>,
    s: Scripting,
    heard: Vec<Heard>,
}

impl Play {
    fn new(name: &str, config: &str) -> Self {
        let (w, console, s) = setup_configured(name, LUA, Some(JS), Config::parse(config).unwrap());
        Self { w, console, s, heard: vec![Heard::new("lua"), Heard::new("js")] }
    }

    fn run(&mut self, steps: usize, at: impl Fn(usize) -> Option<f64>) -> Vec<String> {
        let lines = run_with(&mut self.w, &mut self.console, &mut self.s, steps, |ci, _| {
            at(ci).map(|x| PlayerState { pos: [x, 0.0, 0.0], ..Default::default() })
        });
        self.heard.iter_mut().for_each(|h| h.hear(&lines));
        lines
    }

    fn id(&self, ci: usize) -> u8 {
        self.w.clients[ci].link.player_id().unwrap()
    }

    fn leave(&mut self, ci: usize) {
        let bye = self.w.clients[ci].link.bye();
        let from = self.w.clients[ci].addr;
        self.w.put(None, from, bye);
        self.w.deliver();
        self.w.clients[ci].cut = true;
    }

    /// Every language knows exactly these pairs, given by client index, both ways.
    fn expect(&self, pairs: &[(usize, usize)]) {
        let want: Pairs = pairs.iter().flat_map(|&(a, b)| [(self.id(a), self.id(b)), (self.id(b), self.id(a))]).collect();
        for h in &self.heard {
            assert_eq!(h.pairs, want, "{}", h.prefix);
        }
    }
}

#[test]
fn scope_events_follow_the_stream_distance() {
    let mut p = Play::new("scope-events", "scoped_sync = true");
    for name in ["alice", "bob", "carol"] {
        p.w.add(cfg(name, ""));
    }
    // Nobody is in a scope before the games said where they are.
    assert!(!p.run(10, |_| None).iter().any(|l| l.contains(" in ")));
    p.expect(&[]);
    p.run(10, |ci| (ci != 2).then_some(0.0));
    p.expect(&[(0, 1)]);
    p.run(10, |ci| Some(if ci == 2 { 5000.0 } else { 0.0 }));
    p.expect(&[(0, 1)]);
    p.run(10, |ci| Some(if ci == 1 { 5000.0 } else if ci == 2 { 5010.0 } else { 0.0 }));
    p.expect(&[(1, 2)]);
    // Between the two radii nothing flips.
    p.run(10, |ci| Some([0.0, 990.0, 5000.0][ci]));
    p.expect(&[(0, 1)]);
    for i in 0..20 {
        let lines = p.run(2, |ci| Some([0.0, if i % 2 == 0 { 1050.0 } else { 1010.0 }, 5000.0][ci]));
        assert!(!lines.iter().any(|l| l.contains("lua in") || l.contains("lua out")), "{lines:?}");
    }
    assert_eq!(p.w.server.players_in_scope(p.id(0)), [p.id(1)]);
}

#[test]
fn without_scoped_sync_everyone_in_the_bucket_is_in_scope() {
    let mut p = Play::new("scope-events-off", "");
    for name in ["alice", "bob", "carol"] {
        p.w.add(cfg(name, ""));
    }
    let far = |ci: usize| Some(ci as f64 * 9000.0);
    p.run(12, far);
    p.expect(&[(0, 1), (0, 2), (1, 2)]);
    let (bob, now) = (p.id(1), p.w.now);
    assert!(p.w.server.set_player_bucket(bob, 4, now));
    p.run(12, far);
    p.expect(&[(0, 2)]);
    let (carol, now) = (p.id(2), p.w.now);
    assert!(p.w.server.set_player_bucket(carol, 4, now));
    p.run(12, far);
    p.expect(&[(1, 2)]);
    // Out of one bucket and into the next before anything ticks.
    let now = p.w.now;
    assert!(p.w.server.set_player_bucket(bob, 5, now) && p.w.server.set_player_bucket(bob, 0, now));
    p.run(12, far);
    p.expect(&[(0, 1)]);
}

#[test]
fn a_reused_id_starts_in_no_scope() {
    let mut p = Play::new("scope-events-reuse", "scoped_sync = true");
    p.w.add(cfg("alice", ""));
    p.w.add(cfg("bob", ""));
    p.run(10, |_| Some(0.0));
    p.expect(&[(0, 1)]);
    let id = p.id(1);
    // Bob leaves and Carol takes the ID in one step, far away.
    p.leave(1);
    p.w.add(cfg("carol", ""));
    p.run(10, |ci| Some(if ci == 2 { 9000.0 } else { 0.0 }));
    assert_eq!(p.id(2), id);
    p.expect(&[]);
    p.run(10, |_| Some(0.0));
    p.expect(&[(0, 2)]);
    // A game that falls silent leaves when it times out.
    p.w.clients[2].cut = true;
    p.run(260, |_| Some(0.0));
    p.expect(&[]);
}

fn churn(name: &str, config: &str, scoped: bool, mut seed: u64) {
    let mut p = Play::new(name, config);
    p.w.loss = 0.2;
    p.w.reorder = true;
    let mut next = |n: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % n
    };
    // Each client's place on a line and its bucket; `None`: it left.
    let mut live: Vec<Option<(f64, u8)>> = Vec::new();
    let mut events = 0;
    for round in 0..60 {
        let count = live.iter().flatten().count();
        match next(5) {
            _ if count < 3 => {
                p.w.add(cfg(&format!("p{}", live.len()), ""));
                live.push(Some((0.0, 0)));
            }
            0 if count < 8 => {
                p.w.add(cfg(&format!("p{}", live.len()), ""));
                live.push(Some((next(3) as f64 * 3000.0, 0)));
            }
            1 => {
                let ci = (0..live.len()).filter(|i| live[*i].is_some()).nth(next(count as u64) as usize).unwrap();
                // A goodbye can get lost; then it times out later.
                p.leave(ci);
                live[ci] = None;
            }
            2 | 3 => {
                let ci = (0..live.len()).filter(|i| live[*i].is_some()).nth(next(count as u64) as usize).unwrap();
                if let Some(id) = p.w.clients[ci].link.player_id() {
                    let (to, now) = (next(3) as u8, p.w.now);
                    p.w.server.set_player_bucket(id, to, now);
                    live[ci].as_mut().unwrap().1 = p.w.server.world_of(id).unwrap_or(0);
                }
            }
            _ => live.iter_mut().flatten().for_each(|l| l.0 = next(3) as f64 * 3000.0),
        }
        let at = live.clone();
        let lines = p.run(1 + next(12) as usize, |ci| at[ci].map(|l| l.0));
        events += lines.iter().filter(|l| l.contains("lua in") || l.contains("lua out")).count();
        if round % 10 == 9 {
            // Long enough for lost goodbyes to time out.
            let at = live.clone();
            p.run(300, |ci| at[ci].map(|l| l.0));
            let at: Vec<(usize, (f64, u8))> = live.iter().enumerate().filter_map(|(i, l)| l.map(|l| (i, l))).collect();
            let mut want = Vec::new();
            for (i, a) in &at {
                for (j, b) in at.iter().filter(|(j, _)| j > i) {
                    let bucket = |ci: usize| p.w.server.world_of(p.id(ci));
                    if bucket(*i) == bucket(*j) && (!scoped || (a.0 - b.0).abs() < 1.0) {
                        want.push((*i, *j));
                    }
                }
            }
            p.expect(&want);
        }
    }
    assert!(events > 40, "{events}");
}

#[test]
fn no_scope_event_is_missed_or_doubled_on_a_lossy_network() {
    churn("scope-churn", "scoped_sync = true", true, 0x51C3_77A1);
    churn("scope-churn-2", "scoped_sync = true", true, 0x9_4F1D);
    churn("scope-churn-off", "", false, 0x77_1234);
}

#[test]
fn csharp_hears_scope_events_and_reads_only_permitted_convars() {
    let Some((_, out)) = build::build(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(".."), "server/tests/session/scope_events", "sixm-dotnet-scope-events") else { return };
    let dll = std::fs::read(out.join("Scopes.net.dll")).unwrap();
    let manifest = "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'Scopes.net.dll'\n";
    let (w, console, s) = setup_files("scope-events-cs", &[("fxmanifest.lua", manifest.as_bytes()), ("Scopes.net.dll", &dll)], Config::default());
    let mut p = Play { w, console, s, heard: vec![Heard::new("cs")] };
    p.w.add(cfg("alice", ""));
    p.w.add(cfg("bob", ""));
    p.run(12, |_| Some(0.0));
    p.expect(&[(0, 1)]);
    p.leave(1);
    p.run(12, |_| Some(0.0));
    p.expect(&[]);
    // `add_convar_permission` holds for C# too.
    p.console.run(Source::Console, "set db_url hunter2");
    p.console.run(Source::Console, "cs-read db_url");
    assert!(p.run(4, |_| None).iter().any(|l| l.ends_with("cs reads hunter2")));
    p.console.run(Source::Console, "add_convar_permission other read db_url");
    p.console.run(Source::Console, "cs-read DB_url");
    let lines = p.run(4, |_| None);
    assert!(lines.iter().any(|l| l.ends_with("cs reads nothing")), "{lines:?}");
}
