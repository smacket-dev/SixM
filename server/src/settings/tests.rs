use super::*;

const CONFIG: &str = "# my server\nname = \"Vice\"   # shown in the list\npassword = \"hunter2 # x\"  # friends only\nresources = \"resources\"\nserver_cfg = \"server.cfg\"\n";
const CFG: &str = "# start\nensure chat\nset sv_password \"hunter2\"\nset api_url \"https://bob:pa55@db.example/x\"\nset motd2 \"hello there\"\n";

fn files(tag: &str) -> Files {
    let dir = std::env::temp_dir().join(format!("sixm-settings-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("resources/chat")).unwrap();
    fs::write(dir.join("resources/chat/fxmanifest.lua"), "fx_version 'cerulean'\n").unwrap();
    fs::write(dir.join("sixm-server.toml"), CONFIG).unwrap();
    fs::write(dir.join("server.cfg"), CFG).unwrap();
    Files::new(&dir, dir.join("sixm-server.toml"), Vec::new(), true)
}

fn errors(r: &Review) -> Vec<usize> {
    r.findings.errors.iter().map(|(n, _)| *n).collect()
}

#[test]
fn secrets_are_hidden_and_come_back_only_to_their_own_line() {
    let (shown, h) = hide(Which::Config, CONFIG);
    assert_eq!(shown, CONFIG.replace("\"hunter2 # x\"  # friends only", "\"<hidden 1>\""));
    assert_eq!(h.fill(Which::Config, &shown).unwrap(), CONFIG);
    assert_eq!(h.fill(Which::Config, "password = \"<hidden 1>\" # new\n").unwrap(), "password = \"hunter2 # x\"  # friends only # new\n");
    // Moved to a setting everybody sees, renumbered, or copied into a comment: refused.
    for bad in ["motd = \"<hidden 1>\"\n", "password = \"<hidden 2>\"\n", "# <hidden 1>\n", "password = \"x<hidden 1>\"\n"] {
        assert!(h.fill(Which::Config, bad).is_err(), "{bad}");
    }
    let (shown, h) = hide(Which::Startup, CFG);
    assert!(!shown.contains("hunter2") && !shown.contains("pa55"), "{shown}");
    assert!(shown.contains("set motd2 \"hello there\""));
    assert_eq!(h.fill(Which::Startup, &shown).unwrap(), CFG);
    for line in ["  SET  Rcon_Password hunter2", "# set sv_licenseKey \"hunter2\"", "sets steam_webApiKey hunter2", "rcon_password hunter2", "//set my_token hunter2 # old", "set sv_tebexKey hunter2", "set db \"server=127.0.0.1;uid=root;password=hunter2\""] {
        assert!(!hide(Which::Startup, line).0.contains("hunter2"), "{line}");
    }
    for line in ["#password = \"hunter2\"", "password=\"hunter2", "PASSWORD = hunter2", "password = \"new\" # was hunter2", "port = 1 # password = hunter2"] {
        assert!(!hide(Which::Config, line).0.contains("hunter2"), "{line}");
    }
    assert!(!hide(Which::Startup, "set x 0123456789abcdef0123456789abcdef01234567").0.contains("0123"));
    for line in ["update_key = \"ab\"", "name = \"Key West\"  # port = 1"] {
        assert_eq!(hide(Which::Config, line).0, line);
    }
}

#[test]
fn a_diff_shows_the_lines_around_a_change_but_no_secret() {
    let old = "a = 1\nb = 2\nc = 3\nd = 4\ne = 5\npassword = \"one\"\n";
    let new = "a = 1\nb = 2\nc = 3\nd = 4\ne = 6\npassword = \"two\"\n";
    let d: Vec<String> = diff(Which::Config, old, new).into_iter().map(|(o, l)| format!("{}{l}", o.mark())).collect();
    assert_eq!(d, ["~", " c = 3", " d = 4", "-e = 5", "-password = \"<hidden>\"", "+e = 6", "+password = \"<hidden>\""]);
    assert!(diff(Which::Config, old, old).is_empty());
    assert_eq!(touched(Which::Config, old, new), "e, password");
    assert_eq!(touched(Which::Startup, "", "set sv_password \"x\"\n# c\nensure chat\n"), "set sv_password, comments, ensure chat");
}

#[test]
fn an_edit_keeps_every_other_line_and_can_be_undone() {
    let f = files("save");
    let s = f.show(Which::Config).unwrap();
    assert!(!s.can_undo && !s.text.contains("hunter2"));
    let edited = s.text.replace("\"Vice\"", "\"Night\"") + "# from me\nport = 7000\n";
    let r = f.review(Which::Config, &s.base, &edited).unwrap();
    assert!(r.findings.ok() && r.restart, "{:?}", r.findings);
    assert!(!f.restart_needed());
    f.save(Which::Config, &s.base, &r).unwrap();
    assert!(f.restart_needed());
    let want = CONFIG.replace("\"Vice\"", "\"Night\"") + "# from me\nport = 7000\n";
    assert_eq!(fs::read_to_string(&f.config).unwrap(), want);

    let (base, back) = f.review_undo(Which::Config).unwrap();
    f.save(Which::Config, &base, &back).unwrap();
    assert_eq!(fs::read_to_string(&f.config).unwrap(), CONFIG);
    assert!(!f.restart_needed(), "as it started");
    // Undoing the undo.
    let (base, again) = f.review_undo(Which::Config).unwrap();
    f.save(Which::Config, &base, &again).unwrap();
    assert_eq!(fs::read_to_string(&f.config).unwrap(), want);
    fs::remove_dir_all(&f.dir).unwrap();
}

#[test]
fn somebody_elses_edit_is_never_overwritten() {
    let f = files("changed");
    let s = f.show(Which::Startup).unwrap();
    let r = f.review(Which::Startup, &s.base, &(s.text.clone() + "ensure chat\n")).unwrap();
    fs::write(f.dir.join("server.cfg"), "# by hand\n").unwrap();
    assert_eq!(f.review(Which::Startup, &s.base, &s.text).unwrap_err(), Refused::Changed);
    assert_eq!(f.save(Which::Startup, &s.base, &r), Err(Refused::Changed));
    assert_eq!(fs::read_to_string(f.dir.join("server.cfg")).unwrap(), "# by hand\n");
    fs::remove_dir_all(&f.dir).unwrap();
}

#[test]
fn a_config_that_would_not_start_is_refused() {
    let f = files("badconfig");
    let base = f.show(Which::Config).unwrap().base;
    let try_ = |add: &str| f.review(Which::Config, &base, &(CONFIG.to_string() + add)).unwrap();
    for bad in [
        "max_players = lots\n",
        "max_players = 0\n",
        "port = 99999\n",
        "just words\n",
        "from_the_future = 1\n",
        "bind = \"not an address\"\n",
        "server_cfg = \"gone.cfg\"\n",
        "backup_keep = 0\n",
        "dashboard_port = 5\nhealth_port = 5\n",
    ] {
        let r = try_(bad);
        assert!(!r.findings.ok(), "{bad}");
        assert!(errors(&r)[0] >= 6, "{bad}: {:?}", r.findings);
        assert!(f.save(Which::Config, &base, &r).is_err());
    }
    // A mistake on the password's line doesn't show the password.
    let r = f.review(Which::Config, &base, &CONFIG.replace("\"hunter2 # x\"", "hunter3 \"x")).unwrap();
    assert!(!format!("{:?}{:?}", r.findings, r.diff).contains("hunter3"), "{:?} {:?}", r.findings, r.diff);
    for good in ["bind = \"localhost\"\n", "bind = \"[::]\"\n", "server_cfg = \"./server.cfg\"\n"] {
        assert!(try_(good).findings.ok(), "{good}: {:?}", try_(good).findings);
    }
    // Things to know, not mistakes.
    for (odd, says) in [("lobby = \"public\"\n", "listed nowhere"), ("resources = \"gone\"\n", "no folder")] {
        let r = try_(odd);
        assert!(r.findings.ok() && r.findings.warnings.iter().any(|(_, w)| w.contains(says)), "{odd}: {:?}", r.findings);
    }
    assert!(!f.review(Which::Config, &base, &"#".repeat(MAX_BYTES + 1)).unwrap().findings.ok());
    assert_eq!(fs::read_to_string(&f.config).unwrap(), CONFIG);
    fs::remove_dir_all(&f.dir).unwrap();
}

#[test]
fn a_startup_file_is_checked_line_by_line() {
    let f = files("badcfg");
    let found = |t: &str| f.check_startup(t, CONFIG, &[]);
    for bad in ["ensure\n", "ensure chat #my chat\n", "set \"open\n", "add_ace group.admin\n", "exec\n", "quit\n"] {
        let r = found(&format!("# one\n{bad}"));
        assert_eq!(r.errors.first().map(|e| e.0), Some(2), "{bad:?}: {r:?}");
    }
    for odd in ["ensure nothere\n", "exec nothere.cfg\n", "my_command 1\n", "sv_licenseKey changeme\n", "endpoint_add_udp \"0.0.0.0:30120\"\n"] {
        let r = found(odd);
        assert!(r.ok() && r.warnings.len() == 1, "{odd:?}: {r:?}");
    }
    let r = found("# a comment\n// another\n\nensure chat\nset a \"b # c\"\nadd_ace group.admin command allow\nadd_principal identifier.ip:25.1.2.3 group.admin\nstatus\n\
        ensure chat # my chat\nadd_ace group.admin command.quit deny # no\nsv_maxclients 48 # slots\nset mood calm\nmood wild\n");
    assert_eq!(r, Findings::default());
    assert!(!found("sv_maxclients 900\n").ok());
    assert!(f.check_startup("ensure soon\n", CONFIG, &["soon".into()]).warnings.is_empty());
    fs::remove_dir_all(&f.dir).unwrap();
}

#[test]
fn the_example_startup_file_has_no_mistakes() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let f = Files::new(&root, root.join("none.toml"), Vec::new(), false);
    let text = fs::read_to_string(root.join("tools/sixm/server.example.cfg")).unwrap();
    assert_eq!(f.check_startup(&text, "resources = \"resources\"\n", &[]), Findings::default());
}

#[test]
fn only_a_cfg_file_in_the_servers_folder_is_edited() {
    let f = files("where");
    for bad in ["../other.cfg", "/etc/passwd", "sixm-operators.txt", ""] {
        fs::write(&f.config, format!("server_cfg = \"{bad}\"\n")).unwrap();
        assert!(f.show(Which::Startup).is_err(), "{bad}");
    }
    fs::remove_dir_all(&f.dir).unwrap();
}

#[test]
fn windows_line_ends_stay() {
    let f = files("crlf");
    fs::write(&f.config, CONFIG.replace('\n', "\r\n")).unwrap();
    let s = f.show(Which::Config).unwrap();
    // As a browser's text area sends it.
    let r = f.review(Which::Config, &s.base, &s.text.replace("\r\n", "\n").replace("Vice", "Night")).unwrap();
    assert_eq!(r.diff.iter().filter(|(o, _)| *o == Op::Added).count(), 1);
    f.save(Which::Config, &s.base, &r).unwrap();
    assert_eq!(fs::read_to_string(&f.config).unwrap(), CONFIG.replace("Vice", "Night").replace('\n', "\r\n"));
    fs::remove_dir_all(&f.dir).unwrap();
}

#[cfg(unix)]
#[test]
fn a_saved_file_keeps_its_mode_and_a_link_stays_a_link() {
    use std::os::unix::fs::PermissionsExt;
    let f = files("mode");
    let real = f.dir.join("real.toml");
    fs::rename(&f.config, &real).unwrap();
    fs::set_permissions(&real, fs::Permissions::from_mode(0o640)).unwrap();
    std::os::unix::fs::symlink("real.toml", &f.config).unwrap();
    f.replace(&f.config, &fingerprint(CONFIG), "name = \"x\"\n").unwrap();
    assert!(fs::symlink_metadata(&f.config).unwrap().is_symlink());
    assert_eq!(fs::read_to_string(&real).unwrap(), "name = \"x\"\n");
    assert_eq!(fs::metadata(&real).unwrap().permissions().mode() & 0o777, 0o640);
    assert_eq!(fs::metadata(undo_path(&f.config)).unwrap().permissions().mode() & 0o777, 0o640);
    fs::remove_dir_all(&f.dir).unwrap();
}

#[test]
fn a_secret_in_a_bare_line_is_hidden() {
    let (shown, h) = hide(Which::Startup, "db_url mysql://u:hunter2@db/x\nensure chat\nsv_hostname \"My city\"\n");
    assert_eq!(shown, "db_url \"<hidden 1>\"\nensure chat\nsv_hostname \"My city\"\n");
    assert!(h.fill(Which::Startup, &shown).unwrap().contains("hunter2"));
}
