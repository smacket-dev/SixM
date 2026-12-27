use super::*;

fn empty(tag: &str) -> Files {
    let dir = std::env::temp_dir().join(format!("sixm-setup-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    Files::new(&dir, dir.join("sixm-server.toml"), Vec::new(), true)
}

fn read(f: &Files, name: &str) -> String {
    fs::read_to_string(f.dir.join(name)).unwrap()
}

/// Plans and applies `change` on what the wizard shows.
fn run(f: &Files, change: impl Fn(&mut Answers)) -> Plan {
    let now = current(f).unwrap();
    let mut a = now.answers.clone();
    change(&mut a);
    let p = plan(f, &a, &now.base).unwrap();
    assert!(p.ok(), "{:?} {:?}", p.config.findings, p.startup.findings);
    apply(f, &p).unwrap();
    p
}

#[test]
fn the_built_in_resources_are_the_ones_in_the_repository() {
    fn walk(at: &Path, base: &Path, out: &mut BTreeSet<String>) {
        for e in fs::read_dir(at).unwrap().flatten() {
            if e.path().is_dir() { walk(&e.path(), base, out) } else { out.insert(e.path().strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/")); }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../resources/[sixm]");
    let mut disk = BTreeSet::new();
    walk(&root, &root, &mut disk);
    let built: BTreeSet<String> = STOCK.iter().flat_map(|s| s.files.iter().map(move |(f, _)| format!("{}/{f}", s.name))).collect();
    let docs = |f: &String| f.to_ascii_lowercase().ends_with(".md");
    assert_eq!(built, disk.into_iter().filter(|f| !docs(f)).collect());
}

#[test]
fn a_fresh_server_is_set_up_in_one_go() {
    let f = empty("fresh");
    turn_on(&f.config).unwrap();
    let now = current(&f).unwrap();
    assert!(now.fresh && !now.has_password && now.answers.template == Template::FreeRoam && now.answers.stock.contains("chat"));
    let p = run(&f, |a| {
        a.name = "Vice \"Nights\"".into();
        a.password = Password::New("hunter2 # x".into());
        a.max_players = 32;
        a.stock.remove("adminmenu");
    });
    assert!(p.startup_new && p.adds.contains(&"resources/freeroam".to_string()) && !p.adds.iter().any(|a| a.contains("adminmenu")), "{:?}", p.adds);
    assert!(!format!("{:?}{:?}", p.config.diff, p.config.touched).contains("hunter2"));
    let c = Config::parse(&read(&f, "sixm-server.toml")).unwrap();
    assert_eq!((c.name.as_str(), c.password.as_str(), c.max_players, c.dashboard_port), ("Vice \"Nights\"", "hunter2 # x", 32, DASHBOARD_PORT));
    assert!(c.ambient);
    // The files are the repository's, and everything the startup file starts is there.
    assert!(read(&f, "resources/[sixm]/chat/server.lua") == STOCK.iter().find(|s| s.name == "chat").unwrap().files[2].1);
    let findings = f.check_startup(&read(&f, "server.cfg"), &read(&f, "sixm-server.toml"), &[]);
    assert_eq!(findings, Default::default());
    assert!(!f.dir.join("sixm-setup.part").exists());

    let after = current(&f).unwrap();
    assert!(!after.fresh && after.has_password && !after.answers.stock.contains("adminmenu") && after.answers.template == Template::FreeRoam);
    // Saving the same answers again changes nothing.
    let same = plan(&f, &after.answers, &after.base).unwrap();
    assert!(same.config.diff.is_empty() && same.startup.diff.is_empty() && same.adds.is_empty(), "{same:?}");
    fs::remove_dir_all(&f.dir).unwrap();
}

#[test]
fn a_server_that_is_set_up_keeps_its_own_lines() {
    let f = empty("own");
    fs::write(&f.config, "# mine\nname = \"Old\"  # the name\nresources = \"res\"\nserver_cfg = \"start.cfg\"\n# future = 1\npassword = \"p\"\n").unwrap();
    let cfg = "# my file\nset sv_hostname \"Old\"\nensure [sixm]\nensure mine\n# last\n";
    fs::write(f.dir.join("start.cfg"), cfg).unwrap();
    fs::create_dir_all(f.dir.join("res/chat")).unwrap();
    fs::write(f.dir.join("res/chat/fxmanifest.lua"), "fx_version 'cerulean'\n-- mine\n").unwrap();
    let now = current(&f).unwrap();
    assert!(!now.fresh && now.answers.stock.len() == STOCK.len() && now.answers.template == Template::Empty);
    let p = run(&f, |a| {
        a.name = "New".into();
        a.stock = ["chat", "mapmanager"].map(String::from).into();
    });
    assert_eq!(p.adds, ["res/[sixm]/mapmanager"], "the operator's own chat stays");
    assert_eq!(read(&f, "sixm-server.toml"), "# mine\nname = \"New\"  # the name\nresources = \"res\"\nserver_cfg = \"start.cfg\"\n# future = 1\npassword = \"p\"\n");
    assert_eq!(read(&f, "start.cfg"), "# my file\nset sv_hostname \"New\"\nensure chat\nensure mapmanager\nensure mine\n# last\n");
    assert!(read(&f, "res/chat/fxmanifest.lua").contains("-- mine"));
    // Taking one out leaves its line as a comment, and it comes back in place.
    run(&f, |a| { a.stock.remove("chat"); });
    assert!(read(&f, "start.cfg").contains("# ensure chat\nensure mapmanager\n"));
    run(&f, |a| { a.stock.insert("chat".into()); });
    assert!(read(&f, "start.cfg").contains("\"New\"\nensure chat\nensure mapmanager\n"));
    fs::remove_dir_all(&f.dir).unwrap();
}

#[test]
fn wrong_answers_and_stale_forms_are_refused() {
    let f = empty("wrong");
    let now = current(&f).unwrap();
    let ask = |change: &dyn Fn(&mut Answers)| {
        let mut a = Answers { name: "x".into(), ..now.answers.clone() };
        change(&mut a);
        plan(&f, &a, &now.base).map(drop).unwrap_err().to_string()
    };
    assert!(ask(&|a| a.name = " \u{7} ".into()).contains("name"));
    assert!(ask(&|a| a.max_players = 0).contains("player limit"));
    assert!(ask(&|a| a.password = Password::New("a\nb".into())).contains("password"));
    assert!(ask(&|a| a.password = Password::New(String::new())).contains("password"));
    assert!(ask(&|a| a.lobby = "public".into()).contains("directory"));
    assert!(ask(&|a| { a.stock.insert("../evil".into()); }).contains("not a stock resource"));
    // Something that is no resource is in the way.
    fs::create_dir_all(f.dir.join("resources/freeroam")).unwrap();
    assert!(ask(&|_| {}).contains("move it away first"));
    fs::write(&f.config, "name = \"by hand\"\n").unwrap();
    assert_eq!(plan(&f, &Answers { name: "x".into(), ..now.answers.clone() }, &now.base).unwrap_err(), Refused::Changed);
    assert_eq!(fs::read_dir(&f.dir).unwrap().count(), 2, "nothing was written");
    fs::remove_dir_all(&f.dir).unwrap();
}

#[test]
fn turning_the_dashboard_on_changes_one_line() {
    let f = empty("on");
    fs::write(&f.config, "# mine\nhealth_port = 40120\ndashboard_port = 0  # off\n").unwrap();
    assert!(turn_on(&f.config).unwrap().contains("http://127.0.0.1:40121/"));
    assert_eq!(read(&f, "sixm-server.toml"), "# mine\nhealth_port = 40120\ndashboard_port = 40121  # off\n");
    assert!(turn_on(&f.config).unwrap().contains("already on"));
    fs::write(&f.config, "nonsense\n").unwrap();
    assert!(turn_on(&f.config).is_err());
    fs::remove_dir_all(&f.dir).unwrap();
}

#[test]
fn a_startup_file_in_fivems_style_is_changed_in_place() {
    let cfg = "sv_hostname \"Old\" # the name\nensure chat # talk\nset sv_maxclients 8 # few\n";
    assert_eq!(convar(cfg, "sv_hostname").as_deref(), Some("Old"));
    assert_eq!(convar(cfg, "sv_maxClients").as_deref(), Some("8"));
    let new = set_convar(&set_convar(cfg, "sv_hostname", "New"), "sv_maxclients", "32");
    assert_eq!(new, "set sv_hostname \"New\" # the name\nensure chat # talk\nset sv_maxclients \"32\" # few\n");
    assert_eq!(started(cfg).into_iter().collect::<Vec<_>>(), ["chat"]);
}
