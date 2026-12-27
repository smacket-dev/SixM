//! What resources may run and ask: `ExecuteCommand` through `resource.<name>`, the access list changed and read by
//! server scripts, and players' roles from chat. Bot-free, one machine: not verified play.

use super::client_scripts::{run, setup_with, Setup};
use super::*;
use revived_server::console::Source;

const MANIFEST: &str = "fx_version 'cerulean'\ngame 'gta6'\nserver_scripts { 'server.lua', 'server.js' }\n";

const SERVER: &str = r#"
RegisterCommand('open', function() print('open ran') end, false)
RegisterCommand('closed', function() print('closed ran') end, true)
RegisterCommand('try', function(_, args) ExecuteCommand(table.concat(args, ' ')) end, true)
RegisterCommand('promote', function(_, args)
    local who = args[1]
    print('before', IsPlayerAceAllowed(who, 'jobs.police'))
    ExecuteCommand('add_ace jobs.police jobs.police allow')
    ExecuteCommand(('add_principal player.%s jobs.police'):format(who))
    print('after', IsPlayerAceAllowed(who, 'jobs.police'), IsPrincipalAceAllowed('player.' .. who, 'jobs.police'))
end, true)
RegisterCommand('ask', function(_, args)
    print(IsAceAllowed('command.closed'), IsPrincipalAceAllowed('resource.demo', 'command.closed'), IsPrincipalAceAllowed('system.console', 'anything'),
        IsPrincipalAceAllowed('group.admin', 'adminmenu.ban'), IsPrincipalAceAllowed('group.player', 'adminmenu.ban'), IsPrincipalAceAllowed('not a principal!', 'x'))
end, true)
RegisterCommand('again', function() print(StopResource('serveronly'), StartResource('serveronly'), StartResource('nobody')) end, true)
"#;

const SERVER_JS: &str = r#"
RegisterCommand('js', (_, args) => {
    console.log('js', IsPlayerAceAllowed(args[0], 'jobs.police'), IsPrincipalAceAllowed('jobs.police', 'jobs.police'), IsAceAllowed('command.closed'));
    ExecuteCommand('closed');
}, true);
"#;

fn setup() -> Setup {
    setup_with(&[("fxmanifest.lua", MANIFEST), ("server.lua", SERVER), ("server.js", SERVER_JS)])
}

fn say(st: &mut Setup, line: &str) -> Vec<String> {
    let mut out = st.console.run(Source::Console, line);
    out.extend(run(st, &mut [], 2).0);
    out
}

/// A player who is in, for the console too (the server's main loop tells it).
fn join(st: &mut Setup, name: &str) -> (usize, u8) {
    let i = st.w.add(cfg(name, ""));
    run(st, &mut [], 60);
    let id = id_of(&st.w.clients[i]);
    st.console.joined(id, name, "25.1.2.3:1", &[], &Default::default());
    (i, id)
}

#[test]
fn a_resource_runs_only_the_commands_it_was_let() {
    let mut st = setup();
    // Open to everyone; the rest names the line that would allow it, and has not run.
    assert_eq!(say(&mut st, "try open"), ["[demo] open ran"]);
    for (line, word) in [("closed", "closed"), ("set secret_token hunter2", "set"), ("add_ace resource.demo command allow", "add_ace"), ("add_principal resource.demo group.admin", "add_principal"), ("ban 1 perm", "ban"), ("exec x.cfg", "exec"), ("stop serveronly", "stop")] {
        let out = say(&mut st, &format!("try {line}"));
        assert_eq!(out.len(), 1, "{out:?}");
        assert!(out[0].contains(&format!("Error: demo may not run `{word}`. To allow it, put this in server.cfg: add_ace resource.demo command.{word} allow")), "{out:?}");
        assert!(!out[0].contains("hunter2"));
    }
    assert!(st.console.convars.get("secret_token").is_none());
    assert_eq!(say(&mut st, "ask"), ["[demo] false\tfalse\ttrue\ttrue\tfalse\tfalse"]);
    // StartResource and StopResource need nothing, as in FiveM.
    assert_eq!(say(&mut st, "again"), ["[demo] StopResource \"serveronly\": stopped serveronly", "[demo] StartResource \"serveronly\": started serveronly", "[demo] true\ttrue\tfalse"]);

    // One command, then through a group, then taken away by a deny.
    say(&mut st, "add_ace resource.demo command.closed allow");
    assert_eq!(say(&mut st, "try CLOSED"), ["[demo] closed ran"]);
    assert_eq!(say(&mut st, "js 9")[1..], ["[demo] closed ran"]);
    say(&mut st, "add_ace group.scripts command allow");
    say(&mut st, "add_principal resource.demo group.scripts");
    assert!(say(&mut st, "try set plain 1").is_empty());
    assert_eq!(st.console.convars.value("plain"), Some("1"));
    // What only the operator may do stays that way, in files too.
    std::fs::write(st.console.base.join("x.cfg"), "set from_file yes\nset sixm_httpAllowPrivate true\nquit\n").unwrap();
    let out = say(&mut st, "try exec x.cfg");
    assert!(out.len() == 2 && out[0].contains("x.cfg:2: Error: sixm_http*") && out[1].contains("quit works only"), "{out:?}");
    assert_eq!(st.console.convars.value("from_file"), Some("yes"));
    say(&mut st, "add_ace resource.demo command.exec deny");
    assert!(say(&mut st, "try exec x.cfg")[0].contains("may not run `exec`"));
}

#[test]
fn scripts_change_the_list_and_read_it_back_at_once_until_the_player_leaves() {
    let mut st = setup();
    let (a, id) = join(&mut st, "Ari");
    // Not allowed: nothing changes, also not in what the script reads.
    let out = say(&mut st, &format!("promote {id}"));
    assert!(out.contains(&"[demo] after\tfalse\tfalse".to_string()), "{out:?}");
    for c in ["add_ace", "add_principal"] {
        say(&mut st, &format!("add_ace resource.demo command.{c} allow"));
    }
    let out = say(&mut st, &format!("promote {id}"));
    assert!(out.contains(&"[demo] before\tfalse".to_string()) && out.contains(&"[demo] after\ttrue\ttrue".to_string()), "{out:?}");
    assert!(say(&mut st, &format!("js {id}")).contains(&"[demo] js true true false".to_string()));
    assert!(st.console.perms.ace_allowed("Ari", "jobs.police"));

    // `player.<id>` is this player's, not the next one's who gets the number.
    let now = st.w.now;
    st.w.server.drop_player(id, "bye", "test", now);
    st.w.clients[a].cut = true;
    st.console.left(id, "Ari");
    run(&mut st, &mut [], 20);
    assert!(st.console.perms.acl().links().iter().all(|(child, _)| !child.starts_with("player.")));
    assert_eq!(join(&mut st, "Bea").1, id, "the number is used again");
    assert!(say(&mut st, &format!("js {id}")).contains(&"[demo] js false true false".to_string()));
}

#[test]
fn players_ask_for_their_role_and_give_lower_ones_from_chat() {
    let mut st = setup();
    let (a, b) = (join(&mut st, "Ari").1, join(&mut st, "Bea").1);
    say(&mut st, &format!("add_principal player.{a} group.admin"));
    let chat = |st: &mut Setup, id: u8, name: &str, line: &str| st.console.run(Source::Player(id, name), line).join("\n");
    assert!(revived_server::console::routes_chat("/role") && revived_server::console::routes_chat("/perms"));
    assert_eq!(chat(&mut st, a, "Ari", "role"), "Your role: admin.");
    assert_eq!(chat(&mut st, b, "Bea", "role"), "Your role: player.");
    assert!(chat(&mut st, a, "Ari", "perms").contains("adminmenu.ban"));
    // The live server asks for `players.role`, and for a pause between two uses.
    assert_eq!(chat(&mut st, b, "Bea", "role Ari guest"), "You can't change roles.");
    assert_eq!(chat(&mut st, a, "Ari", "role Bea moderator"), "Bea is now a moderator.");
    assert_eq!(chat(&mut st, a, "Ari", "role Bea guest"), "Too fast: try again in a moment.");
    assert!(st.console.perms.has("Bea", "adminmenu.kick"));
    assert_eq!((st.console.perms.stats.granted, st.console.perms.stats.no_node), (1, 1));
    assert!(chat(&mut st, a, "Ari", "role Bea admin").contains("only set roles below"));
    // The role was that player's, not whoever's comes next under the name. Nobody gets one in advance.
    st.console.left(b, "Bea");
    assert!(chat(&mut st, a, "Ari", "role Bea moderator").contains("is not online"));
    st.console.joined(b, "Bea", "25.1.2.3:2", &[], &Default::default());
    assert_eq!(chat(&mut st, b, "Bea", "role"), "Your role: player.");
}
