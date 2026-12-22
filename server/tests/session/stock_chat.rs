//! SixM v0.4: the stock chat resource on a live server. Players' typed lines go to it instead of the native
//! relay while it runs, come back to every player as `chat:addMessage`, and a line it cancels reaches nobody.
//! Without it the server relays lines itself.

use super::*;
use revived_net::netevent::ClientEvents;
use revived_net::proto::netevent::Arg;
use revived_server::config::perms::{Perms, RolesConfig};
use revived_server::console::{Console, Source};
use revived_server::scripting::Scripting;
use sixm_lua::{Limits, LuaRuntime};
use sixm_resources::Manager;
use std::path::Path;

struct Fixture(std::path::PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.file_type().unwrap().is_dir() {
            copy_dir(&e.path(), &to.join(e.file_name()));
        } else {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

fn run(w: &mut World, console: &mut Console<LuaRuntime>, s: &mut Scripting, steps: usize) -> Vec<String> {
    let mut out = Vec::new();
    for _ in 0..steps {
        w.step(|_, _| Some(PlayerState::default()));
        for l in std::mem::take(&mut w.server.log) {
            s.player_event(console, &l);
        }
        out.extend(s.pump(console, &mut w.server, Some(w.now / 1000)));
    }
    out
}

/// The `chat:addMessage` args (author, text) client `c` got so far.
fn script_chat(c: &Client) -> Vec<Vec<Arg>> {
    let mut d = ClientEvents::default();
    d.register("chat:addMessage");
    c.events.iter().filter_map(|e| d.on_link_event(e)).map(|got| {
        let Some(Arg::Map(m)) = got.args.first() else { panic!("{got:?}") };
        let args = m.iter().find(|(k, _)| *k == Arg::Str(b"args".to_vec())).map(|(_, v)| v.clone());
        let Some(Arg::Array(a)) = args else { panic!("{m:?}") };
        a
    }).collect()
}

#[test]
fn stock_chat_takes_typed_lines_while_it_runs() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = Fixture(std::env::temp_dir().join(format!("sixm-stock-chat-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed))));
    let root = dir.0.join("resources");
    copy_dir(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../resources/[sixm]"), &root.join("[sixm]"));
    let filter = root.join("filter");
    std::fs::create_dir_all(&filter).unwrap();
    std::fs::write(filter.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n").unwrap();
    std::fs::write(filter.join("server.lua"), "AddEventHandler('chatMessage', function(src, author, text) if text:find('spoiler') then CancelEvent() end end)\n").unwrap();
    let m = Manager::new(&root, LuaRuntime::new(&root, Limits::default()));
    let mut console = Console::new(Perms::new(RolesConfig::default()), Some(m), &dir.0);
    assert_eq!(console.run(Source::Console, "ensure chat"), ["started chat"]);
    assert_eq!(console.run(Source::Console, "ensure filter"), ["started filter"]);
    let mut w = World::new(Config::default());
    let mut s = Scripting::attach(&mut w.server);
    let a = w.add(cfg("Ari", ""));
    let b = w.add(cfg("Bea", ""));
    run(&mut w, &mut console, &mut s, 12);

    w.clients[a].link.send_event(Event::Chat { id: 0, text: "hello there".into() });
    w.clients[a].link.send_event(Event::Chat { id: 0, text: "big spoiler".into() });
    run(&mut w, &mut console, &mut s, 8);
    let line = vec![Arg::Str(b"Ari".to_vec()), Arg::Str(b"hello there".to_vec())];
    assert_eq!(script_chat(&w.clients[b]), [line.clone()], "Bea gets the chat resource's message");
    assert_eq!(script_chat(&w.clients[a]), [line], "and so does Ari, as in FiveM");
    assert!(chat(&w.clients[b]).iter().all(|(id, _)| *id == 0), "no native relay of Ari's lines: {:?}", chat(&w.clients[b]));

    // Without the chat resource the server relays lines itself again.
    assert_eq!(console.run(Source::Console, "stop chat"), ["stopped chat"]);
    run(&mut w, &mut console, &mut s, 2);
    w.clients[a].link.send_event(Event::Chat { id: 0, text: "native again".into() });
    run(&mut w, &mut console, &mut s, 8);
    let ida = w.clients[a].link.player_id().unwrap();
    assert!(chat(&w.clients[b]).contains(&(ida, "native again".into())), "{:?}", chat(&w.clients[b]));
    assert_eq!(script_chat(&w.clients[b]).len(), 1);
}
