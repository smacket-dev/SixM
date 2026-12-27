//! Client resource KVP: kept on the player's PC per server and per resource, with limits.

use revived_net::proto::resource::{self, FileList};
use revived_net::proto::Event;
use revived_net::{CloseReason, LinkEvent};
use sixm_lua_client::{ClientScripts, Limits, MockHost};
use std::path::{Path, PathBuf};

fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sixm-client-kvp-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// A session with server `key` that runs these resources, and what they logged.
fn play(dir: &Path, key: Option<u8>, resources: &[(&str, &str, &str)]) -> Vec<String> {
    let mut c = ClientScripts::new(Limits::default(), Box::new(MockHost::default()), None).with_kvp(dir.to_path_buf());
    c.set_server(key.map(|k| [k; 32]));
    c.on_link_event(&LinkEvent::Joined { player_id: 1, players: vec![] });
    for (name, file, code) in resources {
        let files = vec![(file.to_string(), code.as_bytes().to_vec())];
        let list = FileList::of(&files).encode();
        c.on_link_event(&LinkEvent::Event(Event::ResourceStart { name: (*name).into(), list: resource::digest(&list), size: list.len() as u32, more: false }));
        for ev in [&list, &files[0].1].into_iter().flat_map(|b| resource::split(b)) {
            c.on_link_event(&LinkEvent::Event(ev));
        }
    }
    c.tick(1000);
    let log = c.take_log();
    c.on_link_event(&LinkEvent::Closed(CloseReason::Silent));
    log.into_iter().filter(|l| l.starts_with('[')).collect()
}

const COUNT: &str = "SetResourceKvpInt('visits', GetResourceKvpInt('visits') + 1) print(GetResourceKvpInt('visits'))";

#[test]
fn each_server_and_resource_has_its_own_store() {
    let dir = folder("own");
    assert_eq!(play(&dir, Some(1), &[("a", "c.lua", COUNT), ("b", "c.lua", COUNT)]), ["[a] 1", "[b] 1"]);
    assert_eq!(play(&dir, Some(1), &[("a", "c.lua", COUNT)]), ["[a] 2"]);
    assert_eq!(play(&dir, Some(2), &[("a", "c.lua", COUNT)]), ["[a] 1"]);
    let js = "SetResourceKvp('name', JSON.stringify({ job: 'taxi' })); console.log(GetResourceKvpInt('visits'), JSON.parse(GetResourceKvpString('name')).job);";
    assert_eq!(play(&dir, Some(1), &[("a", "c.js", js)]), ["[a] 2 taxi"]);
    // A server that proved no key gets no storage, as nothing says whose it would be.
    let l = play(&dir, None, &[("a", "c.lua", COUNT)]);
    assert!(l.len() == 1 && l[0].contains("resource KVP storage is off on this client"), "{l:?}");
}

#[test]
fn a_resource_and_a_server_can_only_fill_so_much() {
    let dir = folder("limits");
    let fill = r#"
        local n = 0
        while pcall(SetResourceKvp, 'k' .. n, ('x'):rep(100000)) do n = n + 1 end
        print(n, tostring(select(2, pcall(SetResourceKvp, 'more', ('x'):rep(100000)))):match('[^\n]*'))
        DeleteResourceKvp('k0')
        print(pcall(SetResourceKvp, 'small', 'fits'))
    "#;
    let one = play(&dir, Some(1), &[("a", "c.lua", fill)]);
    assert!(one[0].starts_with("[a] 10\t"), "{one:?}");
    assert_eq!(one[1], "[a] true");
    let names: Vec<String> = (0..20).map(|i| format!("r{i}")).collect();
    let many: Vec<(&str, &str, &str)> = names.iter().map(|n| (n.as_str(), "c.lua", fill)).collect();
    let l = play(&dir, Some(1), &many);
    assert!(l.iter().any(|l| l.contains("this server's resources already keep")), "{l:?}");
    let used: u64 = std::fs::read_dir(std::fs::read_dir(&dir).unwrap().next().unwrap().unwrap().path()).unwrap().map(|f| f.unwrap().metadata().unwrap().len()).sum();
    assert!(used <= 16 * 1024 * 1024, "{used}");
    // Another server still has room.
    assert_eq!(play(&dir, Some(2), &[("a", "c.lua", COUNT)]), ["[a] 1"]);
}
