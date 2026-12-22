//! Test real 127.0.0.1 server console command provenance and reload.
use std::{
    collections::VecDeque,
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}
const OUTPUT_LIMIT: Duration = Duration::from_secs(5);

struct Running(Child);
impl Running {
    fn wait_until(&mut self, timeout: Duration) -> std::io::Result<Option<ExitStatus>> {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.0.try_wait()? {
                return Ok(Some(status));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            std::thread::sleep(left.min(Duration::from_millis(10)));
        }
    }
}
impl Drop for Running {
    fn drop(&mut self) {
        // This guard owns only the directly spawned, unsupervised server child.
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = self.0.kill();
            let _ = self.wait_until(OUTPUT_LIMIT);
        }
    }
}

fn write_resource(dir: &Path, name: &str) {
    let resource = dir.join("resources").join(name);
    fs::create_dir_all(&resource).unwrap();
    fs::write(resource.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n").unwrap();
    fs::write(resource.join("server.lua"), format!("print('{name}-boot')\n")).unwrap();
}

fn boot(dir: &Path, file: &str) -> (Running, mpsc::Receiver<String>) {
    let mut child = Running(Command::new(env!("CARGO_BIN_EXE_revived-server"))
        .current_dir(dir)
        .args(["--config", file])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // The fixture checks stdout; do not leave an unread stderr pipe.
        .stderr(Stdio::null())
        .spawn()
        .unwrap());
    let out = child.0.stdout.take().unwrap();
    let (send, recv) = mpsc::sync_channel(64);
    std::thread::spawn(move || {
        for line in BufReader::new(out).lines() {
            let Ok(line) = line else { break };
            if send.send(line).is_err() {
                break;
            }
        }
    });
    (child, recv)
}

fn send(child: &mut Running, command: &str) {
    writeln!(child.0.stdin.as_mut().unwrap(), "{command}").unwrap();
}

fn await_line(out: &mpsc::Receiver<String>, expected: &str, matches_line: impl Fn(&str) -> bool) -> String {
    let deadline = Instant::now() + OUTPUT_LIMIT;
    let mut recent = VecDeque::with_capacity(6);
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "timed out waiting for {expected}: recent output {recent:?}");
        let line = out.recv_timeout(left)
            .unwrap_or_else(|e| panic!("{e} waiting for {expected}: recent output {recent:?}"));
        if matches_line(&line) {
            return line;
        }
        if recent.len() == 6 {
            recent.pop_front();
        }
        recent.push_back(line.chars().take(160).collect::<String>());
    }
}

fn until(out: &mpsc::Receiver<String>, contains: &str) -> String {
    await_line(out, contains, |line| line.contains(contains))
}

fn next_inventory_row(out: &mpsc::Receiver<String>) -> String {
    // Skip unrelated log lines, but still assert relative order of inventory rows.
    await_line(out, "next command inventory row", |line| line.starts_with("console:   "))
}

#[test]
fn stdin_lists_only_live_deployed_commands_from_the_selected_resource() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let path = std::env::temp_dir().join(format!("sixm-stdin-commands-{}-{now}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let dir = Scratch(path);
    write_resource(&dir.0, "owned");
    write_resource(&dir.0, "unrelated");
    let own = dir.0.join("resources/owned");
    fs::write(own.join("fxmanifest.lua"),
        "fx_version 'cerulean'\ngame 'gta6'\nserver_scripts { 'server.lua', 'server.js' }\n").unwrap();
    fs::write(own.join("server.lua"),
        "RegisterCommand('z_lua', function() print('ran-owned-lua') end, true)\n").unwrap();
    fs::write(own.join("server.js"),
        "RegisterCommand('a_js', () => console.log('ran-owned-js'), false);\n").unwrap();
    fs::write(dir.0.join("resources/unrelated/server.lua"),
        "RegisterCommand('unrelated_command', function() end, false)\n").unwrap();
    fs::write(dir.0.join("server.toml"),
        "bind = \"127.0.0.1\"\nport = 0\nlobby = \"local\"\ndirectory = \"\"\nassets = false\nhealth_port = 0\nhttp_handlers = false\ndashboard_port = 0\nresources = \"resources\"\nserver_cfg = \"server.cfg\"\n").unwrap();
    fs::write(dir.0.join("server.cfg"), "ensure owned\nensure unrelated\n").unwrap();
    let (mut child, out) = boot(&dir.0, "server.toml");
    until(&out, "listening on udp 127.0.0.1:");

    send(&mut child, "cmdlist --resource owned");
    until(&out, "2 registered command(s)");
    assert_eq!(next_inventory_row(&out),
        "console:   \"a_js\" (registered unrestricted)");
    assert_eq!(next_inventory_row(&out),
        "console:   \"z_lua\" (registered restricted)");
    send(&mut child, "cmdlist");
    let flat = until(&out, "commands:");
    assert!(flat.contains("a_js") && flat.contains("z_lua") && flat.contains("unrelated_command"));
    send(&mut child, "z_lua");
    until(&out, "ran-owned-lua");
    send(&mut child, "cmdlist --resource owned extra");
    until(&out, "Error: usage: cmdlist --resource <name>");
    send(&mut child, "cmdlist --resource Owned");
    until(&out, "Error: the selected resource is not running");

    send(&mut child, "stop owned");
    until(&out, "stopped owned");
    send(&mut child, "cmdlist --resource owned");
    until(&out, "Error: the selected resource is not running");
    send(&mut child, "ensure owned");
    until(&out, "started owned");
    fs::write(own.join("server.lua"), "RegisterCommand('b_new_lua', function() end, true)\n").unwrap();
    send(&mut child, "restart owned");
    until(&out, "started owned");
    send(&mut child, "cmdlist --resource owned");
    until(&out, "2 registered command(s)");
    assert_eq!(next_inventory_row(&out),
        "console:   \"a_js\" (registered unrestricted)");
    assert_eq!(next_inventory_row(&out),
        "console:   \"b_new_lua\" (registered restricted)");

    send(&mut child, "quit");
    until(&out, "stopped");
    assert_eq!(child.wait_until(OUTPUT_LIMIT).unwrap().expect("server did not exit after quit").code(), Some(0));
}

fn measurement(out: &mpsc::Receiver<String>) -> [u64; 4] {
    const PREFIX: &str = "console: Runtime measurement: ";
    let report = await_line(out, "private runtime measurement", |line| line.starts_with(PREFIX));
    let fields: Vec<_> = report.strip_prefix(PREFIX).unwrap().split_ascii_whitespace().collect();
    assert_eq!(fields.len(), 4, "the report only carries four numeric fields");
    let [slices, total, max, errors] = std::array::from_fn(|i| {
        let prefix = ["slices=", "total_us=", "max_us=", "error_lines="][i];
        fields[i].strip_prefix(prefix).unwrap().parse::<u64>().unwrap()
    });
    assert!(max <= total);
    [slices, total, max, errors]
}

#[test]
fn stdin_measures_only_the_selected_running_lua_and_js_resource() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let path = std::env::temp_dir().join(format!("sixm-stdin-measurement-{}-{now}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let dir = Scratch(path);
    write_resource(&dir.0, "measured");
    write_resource(&dir.0, "decoy");
    let target = dir.0.join("resources/measured");
    fs::write(target.join("fxmanifest.lua"),
        "fx_version 'cerulean'\ngame 'gta6'\nserver_scripts { 'server.lua', 'server.js' }\n").unwrap();
    fs::write(target.join("server.lua"), r#"
RegisterCommand('measure_lua', function()
    TriggerEvent('measurement:ordinary')
    print('measurement Lua completed')
end, false)
RegisterCommand('measure_error', function() error('synthetic selected callback error') end, false)
"#).unwrap();
    fs::write(target.join("server.js"), r#"
on('measurement:ordinary', () => console.log('measurement nested JS completed'));
RegisterCommand('measure_js', () => console.log('measurement JS completed'), false);
"#).unwrap();
    fs::write(dir.0.join("resources/decoy/server.lua"),
        "RegisterCommand('measure_decoy', function() error('synthetic unrelated callback error') end, false)\n").unwrap();
    fs::write(dir.0.join("server.toml"),
        "bind = \"127.0.0.1\"\nport = 0\nlobby = \"local\"\ndirectory = \"\"\nassets = false\nhealth_port = 0\nhttp_handlers = false\ndashboard_port = 0\nresources = \"resources\"\nserver_cfg = \"server.cfg\"\n").unwrap();
    fs::write(dir.0.join("server.cfg"), "ensure measured\nensure decoy\n").unwrap();
    let (mut child, out) = boot(&dir.0, "server.toml");
    until(&out, "listening on udp 127.0.0.1:");

    send(&mut child, "cmdlist --resource --measure measured");
    until(&out, "console: Runtime measurement started");
    send(&mut child, "cmdlist --resource --measure decoy");
    until(&out, "Error: a runtime measurement is already active");
    send(&mut child, "cmdlist --resource --report decoy");
    until(&out, "Error: no runtime measurement is active for the selected resource");

    send(&mut child, "measure_lua");
    until(&out, "measurement nested JS completed");
    until(&out, "measurement Lua completed");
    send(&mut child, "measure_js");
    until(&out, "measurement JS completed");
    send(&mut child, "measure_error");
    until(&out, "synthetic selected callback error");
    send(&mut child, "measure_decoy");
    until(&out, "synthetic unrelated callback error");
    send(&mut child, "cmdlist --resource --report measured");
    let [slices, _, _, errors] = measurement(&out);
    assert_eq!((slices, errors), (3, 1), "nested/decoy work is not a separate slice or selected error");

    send(&mut child, "measure_js");
    until(&out, "measurement JS completed");
    send(&mut child, "cmdlist --resource --report measured");
    until(&out, "Error: no runtime measurement is active for the selected resource");
    send(&mut child, "cmdlist --resource --measure measured");
    until(&out, "console: Runtime measurement started");
    send(&mut child, "stop measured");
    until(&out, "stopped measured");
    send(&mut child, "cmdlist --resource --report measured");
    until(&out, "Error: the selected resource is not running");
    send(&mut child, "ensure measured");
    until(&out, "started measured");
    send(&mut child, "cmdlist --resource --report measured");
    until(&out, "Error: no runtime measurement is active for the selected resource");
    send(&mut child, "cmdlist --resource --measure measured");
    until(&out, "console: Runtime measurement started");
    send(&mut child, "restart measured");
    until(&out, "started measured");
    send(&mut child, "cmdlist --resource --report measured");
    until(&out, "Error: no runtime measurement is active for the selected resource");
    send(&mut child, "cmdlist --resource --measure measured");
    until(&out, "console: Runtime measurement started");
    send(&mut child, "cmdlist --resource --report measured");
    assert_eq!(measurement(&out), [0; 4]);

    send(&mut child, "quit");
    until(&out, "stopped");
    assert_eq!(child.wait_until(OUTPUT_LIMIT).unwrap().expect("server did not exit after quit").code(), Some(0));
}


#[test]
fn stdin_exportcheck_is_exact_shared_and_does_not_call_exports() {
    let scratch = Scratch(std::env::temp_dir().join(format!("sixm-exportcheck-{}-{}",
        std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos())));
    fs::create_dir(&scratch.0).unwrap();
    let make = |name: &str, ext: &str, script: &str| {
        let dir = scratch.0.join("resources").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("fxmanifest.lua"), format!(
            "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.{ext}'\n")).unwrap();
        let path = dir.join(format!("server.{ext}"));
        fs::write(&path, script).unwrap();
        path
    };
    let lua = make("export_lua", "lua", "exports('Probe', function() print('EXPORTCHECK_CALLED') end)\n");
    make("export_js", "js", "exports('Probe', () => console.log('EXPORTCHECK_CALLED'));\n");
    fs::write(scratch.0.join("startup.cfg"), "ensure export_lua\nensure export_js\n").unwrap();
    fs::write(scratch.0.join("export.toml"),
        "bind = \"127.0.0.1\"\nport = 0\nlobby = \"local\"\nassets = false\nhealth_port = 0\ndashboard_port = 0\nresources = \"resources\"\nserver_cfg = \"startup.cfg\"\n").unwrap();
    let (mut child, out) = boot(&scratch.0, "export.toml");
    let wait = |expected: &str| {
        await_line(&out, expected, |line| {
            assert!(!line.contains("EXPORTCHECK_CALLED"), "{line}");
            line.contains(expected)
        });
    };
    wait("listening on udp 127.0.0.1:");
    let ask = |child: &mut Running, command: &str, expected: &str| {
        send(child, command);
        let exact = format!("console: {expected}");
        await_line(&out, &exact, |line| {
            assert!(!line.contains("EXPORTCHECK_CALLED"), "{line}");
            line == exact
        });
    };
    ask(&mut child, "exportcheck export_lua Probe", "exportcheck: registered");
    ask(&mut child, "exportcheck export_js Probe", "exportcheck: registered");
    ask(&mut child, "exportcheck EXPORT_LUA Probe", "exportcheck: not registered");
    ask(&mut child, "exportcheck export_lua probe", "exportcheck: not registered");
    ask(&mut child, "exportcheck export_lua Probe extra", "usage: exportcheck <exact-resource> <literal-export>");
    ask(&mut child, &format!("exportcheck export_lua {}", "x".repeat(65)), "usage: exportcheck <exact-resource> <literal-export>");
    ask(&mut child, "exportcheck export_lua Próbé", "usage: exportcheck <exact-resource> <literal-export>");
    send(&mut child, "stop export_lua");
    wait("console: stopped export_lua");
    ask(&mut child, "exportcheck export_lua Probe", "exportcheck: not registered");
    ask(&mut child, "exportcheck export_js Probe", "exportcheck: registered");
    fs::write(lua, "exports('Replacement', function() print('EXPORTCHECK_CALLED') end)\n").unwrap();
    send(&mut child, "ensure export_lua");
    wait("console: started export_lua");
    ask(&mut child, "exportcheck export_lua Probe", "exportcheck: not registered");
    ask(&mut child, "exportcheck export_lua Replacement", "exportcheck: registered");
    send(&mut child, "quit");
    assert!(child.wait_until(OUTPUT_LIMIT).unwrap().is_some_and(|s| s.success()));
    for line in out.try_iter() {
        assert!(!line.contains("EXPORTCHECK_CALLED"), "{line}");
    }
}


#[test]
fn provider_restart_checks_running_dependent_lua_before_teardown() {
    let scratch = Scratch(std::env::temp_dir().join(format!("sixm-downstream-{}-{}",
        std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos())));
    fs::create_dir(&scratch.0).unwrap();
    let resource = |name: &str, dependency: &str, version: &str| {
        let dir = scratch.0.join("resources").join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("fxmanifest.lua"), format!(
            "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n{dependency}")).unwrap();
        let path = dir.join("server.lua");
        fs::write(&path, format!("print('BOOT_{name}')\nRegisterCommand('probe_{name}', function() print('{version}') end, true)\n")).unwrap();
        path
    };
    resource("provider", "", "PROVIDER_LIVE");
    let dependent = resource("dependent", "dependency 'provider'\n", "DEPENDENT_OLD");
    resource("unrelated", "", "UNRELATED_LIVE");
    fs::write(scratch.0.join("startup.cfg"), "ensure dependent\nensure unrelated\n").unwrap();
    fs::write(scratch.0.join("test.toml"),
        "bind = \"127.0.0.1\"\nport = 0\nlobby = \"local\"\nassets = false\nhealth_port = 0\ndashboard_port = 0\nresources = \"resources\"\nserver_cfg = \"startup.cfg\"\n").unwrap();
    let (mut child, out) = boot(&scratch.0, "test.toml");
    until(&out, "listening on udp 127.0.0.1:");
    // Drain startup Lua output before observing the refusal and the intended restart.
    send(&mut child, "probe_unrelated");
    until(&out, "UNRELATED_LIVE");
    fs::write(&dependent, "print('BAD_SCRIPT_EXECUTED')\nlocal =\n").unwrap();
    send(&mut child, "refresh");
    until(&out, "refreshed");
    send(&mut child, "restart provider");
    await_line(&out, "dependent syntax refusal", |line| {
        assert!(!line.contains("stopped ") && !line.contains("BOOT_") && !line.contains("BAD_SCRIPT_EXECUTED"), "{line}");
        line.contains("didn't restart provider") && line.contains("dependent")
    });
    for (cmd, marker) in [("probe_provider", "PROVIDER_LIVE"), ("probe_dependent", "DEPENDENT_OLD"),
                          ("probe_unrelated", "UNRELATED_LIVE")] {
        send(&mut child, cmd);
        await_line(&out, marker, |line| {
            assert!(!line.contains("stopped ") && !line.contains("BOOT_") && !line.contains("BAD_SCRIPT_EXECUTED"), "{line}");
            line.contains(marker)
        });
    }
    fs::write(&dependent, "print('BOOT_dependent')\nRegisterCommand('probe_dependent', function() print('DEPENDENT_NEW') end, true)\n").unwrap();
    send(&mut child, "restart provider");
    let stages = std::cell::RefCell::new(Vec::new());
    await_line(&out, "new dependent boot", |line| {
        if ["stopped dependent (it depends on provider)", "stopped provider", "started provider", "started dependent"]
            .iter().any(|stage| line.ends_with(stage)) {
            stages.borrow_mut().push(line.split("console: ").last().unwrap().to_owned());
        }
        assert!(!line.contains("stopped unrelated") && !line.contains("BOOT_unrelated"), "{line}");
        line.contains("BOOT_dependent")
    });
    assert_eq!(stages.into_inner(), ["stopped dependent (it depends on provider)", "stopped provider", "started provider", "started dependent"]);
    send(&mut child, "probe_dependent");
    until(&out, "DEPENDENT_NEW");
    send(&mut child, "probe_unrelated");
    until(&out, "UNRELATED_LIVE");
    send(&mut child, "quit");
    assert!(child.wait_until(OUTPUT_LIMIT).unwrap().is_some_and(|s| s.success()));
}
