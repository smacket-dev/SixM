//! Small original resources in the usual FiveM style (`fivem_style/`: a shop with server callbacks, a garage, a
//! delivery job with markers, and the bank they share), unchanged between Lua, JavaScript and C#, played against the
//! mock game at 20% loss with reordering. Bot-free, one machine: not verified play.

use super::client_scripts::{run, setup_with, Setup};
use super::*;
use sixm_lua::Limits;
use sixm_lua_client::{ClientScripts, EntityKind, MockHost};
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

#[path = "../../../crates/sixm-lua/tests/dotnet/build.rs"]
mod build;

const MODEL: &str = "buffalo";

struct Play {
    st: Setup,
    clients: Vec<(usize, usize, ClientScripts)>,
    host: Rc<RefCell<MockHost>>,
    kvp: std::path::PathBuf,
}

impl Play {
    /// Plays for `steps` server ticks at (`x`, 200) and returns what the client's scripts printed.
    fn at(&mut self, x: f64, steps: usize) -> Vec<String> {
        self.st.at.pos = [x, 200.0, 5.0];
        self.host.borrow_mut().player = Some(self.st.at);
        let (server, mut client) = run(&mut self.st, &mut self.clients, steps);
        assert_eq!(server, Vec::<String>::new());
        client.remove(0).into_iter().filter(|l| l != "started demo").map(|l| l.replace("[demo] ", "")).collect()
    }

    fn command(&mut self, line: &str) -> Vec<String> {
        assert!(self.clients[0].2.run_command(line), "{line}");
        self.at(150.0, 60)
    }

    fn state(&self, key: &str) -> Option<sixm_lua::ScriptValue> {
        let id = self.st.w.clients[self.clients[0].0].link.player_id().unwrap();
        self.st.w.server.state(0, revived_net::proto::BagId::Player(id), key).map(|e| sixm_lua::ScriptValue::from_state(&e.value))
    }
}

fn files(client: &str, server: &str) -> Option<Vec<(String, Vec<u8>)>> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/session/fivem_style");
    let read = |name: &str| std::fs::read(dir.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"));
    let manifest = String::from_utf8(read("fxmanifest.lua")).unwrap();
    let mut all = vec![("fxmanifest.lua".to_string(), manifest.into_bytes())];
    for ext in ["lua", "js"] {
        all.push((format!("config.{ext}"), read(&format!("config.{ext}"))));
    }
    for name in ["shop", "garage", "job"] {
        all.push((format!("client/{name}.{client}"), read(&format!("{name}.client.{client}"))));
    }
    if server == "net.dll" {
        let (_, out) = build::build(&Path::new(env!("CARGO_MANIFEST_DIR")).join(".."), "server/tests/session/fivem_style/City", "sixm-dotnet-city")?;
        all.push(("server/City.net.dll".into(), std::fs::read(out.join("City.net.dll")).unwrap()));
    } else {
        for name in ["bank", "shop", "garage", "job"] {
            all.push((format!("server/{name}.{server}"), read(&format!("{name}.server.{server}"))));
        }
    }
    Some(all)
}

fn play(client: &str, server: &str) {
    let Some(files) = files(client, server) else { return };
    let files: Vec<(&str, &[u8])> = files.iter().map(|(n, b)| (n.as_str(), b.as_slice())).collect();
    let mut st = setup_with(&files);
    let hash = u64::from(sixm_lua_client::hash_key(MODEL.as_bytes()) as u32);
    let host = Rc::new(RefCell::new(MockHost {
        models: [(hash, EntityKind::Vehicle)].into(),
        ..Default::default()
    }));
    let kvp = std::env::temp_dir().join(format!("sixm-city-kvp-{}-{client}-{server}", std::process::id()));
    let _ = std::fs::remove_dir_all(&kvp);
    let mut scripts = ClientScripts::new(Limits::default(), Box::new(host.clone()), None).with_kvp(kvp.clone());
    scripts.set_server(Some([7; 32]));
    let a = st.w.add(cfg("Ari", ""));
    st.w.loss = 0.2;
    st.w.reorder = true;
    let mut p = Play { st, clients: vec![(a, 0, scripts)], host, kvp };

    // The shop: walk up, see the marker, press E.
    assert_eq!(p.at(500.0, 200), Vec::<String>::new());
    assert!(p.host.borrow().drawn.is_empty());
    assert_eq!(p.at(110.0, 40), Vec::<String>::new());
    assert!(!p.host.borrow().drawn.is_empty() && p.host.borrow().help.is_empty());
    p.at(100.0, 10);
    assert!(p.host.borrow().help.last().is_some_and(|h| h.0.contains("to buy water")));
    p.host.borrow_mut().held.insert("KEYBOARD:E".into());
    assert_eq!(p.at(100.0, 5), Vec::<String>::new());
    p.host.borrow_mut().held.clear();
    assert_eq!(p.at(100.0, 80), ["bought true, 90 left, 2 water, at vector3"]);
    let water = |p: &Play| match p.state("inventory") {
        Some(sixm_lua::ScriptValue::Table(t)) => t.into_iter().find(|(k, _)| *k == sixm_lua::ScriptValue::str("water")).map(|(_, v)| v),
        other => panic!("{other:?}"),
    };
    assert_eq!(water(&p), Some(sixm_lua::ScriptValue::Int(2)));

    // The garage: too far, out, and back in.
    p.at(500.0, 40);
    assert!(p.clients[0].2.run_command("garage AB12"));
    assert_eq!(p.at(500.0, 5), ["too far: 350"]);
    p.at(150.0, 40);
    assert_eq!(p.command("garage AB12"), ["out: AB12 150.0, heading 90"]);
    assert_eq!(p.host.borrow().entities.len(), 1);
    assert_eq!(p.command("garage AB12"), Vec::<String>::new());
    assert!(p.host.borrow().entities.is_empty());
    assert_eq!(p.command("garage AB12"), ["out: AB12 150.0, heading 90"]);

    // The job: two stops, paid at each.
    let id = p.st.w.clients[a].link.player_id().unwrap();
    p.st.console.resources.as_mut().unwrap().runtime_mut().trigger_event("job:begin", vec![sixm_lua::ScriptValue::Int(id.into())]);
    let started = p.at(150.0, 60);
    assert!(started.len() == 1 && started[0].starts_with("next stop: Docks "), "{started:?}");
    let mut paid = p.at(300.0, 100);
    paid.sort();
    assert!(paid.len() == 2 && paid[0].starts_with("next stop: Airport ") && paid[1] == "paid 40, now 130", "{paid:?}");
    assert_eq!(p.at(402.0, 100).len(), 0, "10 m from the last stop");
    let _ = std::fs::remove_dir_all(&p.kvp);
}

#[test]
fn a_shop_a_garage_and_a_job_run_in_lua() {
    play("lua", "lua");
}

#[test]
fn a_shop_a_garage_and_a_job_run_in_javascript() {
    play("js", "js");
}

#[test]
fn a_shop_a_garage_and_a_job_run_in_csharp_with_lua_and_javascript_clients() {
    play("lua", "net.dll");
    play("js", "net.dll");
}

/// The other way round needs a server script that knows its clients are Lua: a JavaScript array is a table there, as on
/// FiveM, not a vector.
#[test]
fn a_shop_a_garage_and_a_job_run_with_a_lua_server_and_javascript_clients() {
    play("js", "lua");
}
