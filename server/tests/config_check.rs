//! Exercise the actual offline config mode rather than a substitute parser.
use std::{fs, path::PathBuf, process::Command, time::{SystemTime, UNIX_EPOCH}};

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn checks_static_config_without_startup_or_echoing_values() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let path = std::env::temp_dir().join(format!("sixm-config-check-{}-{now}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let dir = Scratch(path);

    const MARKER: &str = "pretend-secret-config-marker";
    let valid = format!("password = \"{MARKER}\"\nserver_cfg = \"absent.cfg\"\nrecord = \"absent-recording\"\n");
    let invalid = format!("password = \"{MARKER}\"\nport = \"{MARKER}\"\n");
    fs::write(dir.0.join("valid.toml"), &valid).unwrap();
    fs::write(dir.0.join("bad.toml"), &invalid).unwrap();
    for (args, status, message) in [
        (&["--check-config", "valid.toml"][..], 0, "passed static checks"),
        (&["--check-config", "bad.toml"][..], 2, "invalid at line 2"),
        (&["--check-config", "missing.toml"][..], 2, "could not be read"),
        (&["--check-config"][..], 2, "no other options"),
        (&["--supervise", "--check-config", "valid.toml"][..], 2, "no other options"),
        (&["--check-config", "valid.toml", "--password", MARKER][..], 2, "no other options"),
    ] {
        let result = Command::new(env!("CARGO_BIN_EXE_revived-server")).current_dir(&dir.0).args(args).output().unwrap();
        assert_eq!(result.status.code(), Some(status), "{args:?}");
        let output = format!("{}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
        assert!(output.contains(message), "{output}");
        assert!(!output.contains(MARKER), "configuration value was printed");
        assert!(!output.contains("listening"));
    }
    let normal = Command::new(env!("CARGO_BIN_EXE_revived-server")).current_dir(&dir.0).args(["--config", "bad.toml"]).output().unwrap();
    assert_eq!(normal.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&normal.stderr).contains("not a valid number"));

    let mut files: Vec<_> = fs::read_dir(&dir.0).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    files.sort();
    assert_eq!(files, ["bad.toml", "valid.toml"]);
    assert_eq!(fs::read_to_string(dir.0.join("valid.toml")).unwrap(), valid);
    assert_eq!(fs::read_to_string(dir.0.join("bad.toml")).unwrap(), invalid);
}

#[test]
fn checks_a_hypothetical_group_expectation_without_startup_or_echo() {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let path = std::env::temp_dir().join(format!("sixm-config-ace-{}-{now}", std::process::id()));
    fs::create_dir(&path).unwrap();
    let dir = Scratch(path);

    const SECRET: &str = "synthetic-config-value";
    let valid = format!(
        "password = \"{SECRET}\"\nserver_cfg = \"not-a-real-recipe.cfg\"\nresources = \"not-a-real-resource-root\"\n\
         default_role = \"moderator\"\n\
         ace = \"add_ace group.moderator fixture.moderator allow\"\n\
         ace = \"add_ace group.fixture_parent command allow\"\n\
         ace = \"add_principal group.fixture_staff group.fixture_parent\"\n\
         ace = \"add_ace group.fixture_staff command.kick deny\"\n\
         ace = \"add_ace builtin.everyone fixture.read allow\"\n"
    );
    let bad = format!("ace = \"add_ace group.fixture_staff command.ensure {SECRET}\"\n");
    let oversized = vec![b'#'; 64 * 1024 + 1];
    for (p, text) in [
        ("fixture-policy.toml", valid.as_bytes()),
        ("fixture-defaults.toml", b""),
        ("fixture-invalid.toml", bad.as_bytes()),
        ("fixture-oversized.toml", oversized.as_slice()),
        ("fixture-non-utf8.toml", &[0xff]),
    ] {
        fs::write(dir.0.join(p), text).unwrap();
    }

    let run = |args: &[&str], code: i32, message: &str| {
        let result = Command::new(env!("CARGO_BIN_EXE_revived-server")).current_dir(&dir.0).args(args).output().unwrap();
        assert_eq!(result.status.code(), Some(code), "{result:?}");
        let (expected_out, expected_err) = if code == 0 { (message, "") } else { ("", message) };
        assert_eq!(String::from_utf8(result.stdout).unwrap(), expected_out);
        assert_eq!(String::from_utf8(result.stderr).unwrap(), expected_err);
    };
    let query = |config: &str, group: &str, object: &str, expected: &str, code, message| {
        run(&["--check-config-ace", config, group, object, expected], code, message);
    };
    const MATCHED: &str = "static group ACE expectation matched\n";
    const MISMATCH: &str = "static group ACE expectation did not match\n";
    const INVALID: &str = "configuration did not pass static ACE checks\n";
    const FILE: &str = "configuration must be one readable regular UTF-8 file of at most 64 KiB\n";
    const USAGE: &str = "usage: sixm-server --check-config-ace FILE group.NAME OBJECT allow|deny (no other options)\n";

    // A dotted parent allow inherited from another group, a child deny that overrides it,
    // a built-in everyone grant, and the default/no-grant case for an unrelated group.
    query("fixture-policy.toml", "group.fixture_staff", "command.ensure", "allow", 0, MATCHED);
    query("fixture-policy.toml", "group.fixture_staff", "command.kick", "deny", 0, MATCHED);
    query("fixture-policy.toml", "group.fixture_staff", "command.kick.audit", "allow", 1, MISMATCH);
    query("fixture-policy.toml", "group.fixture_staff", "command.ensure", "deny", 1, MISMATCH);
    query("fixture-policy.toml", "group.unconfigured", "fixture.read", "allow", 0, MATCHED);
    query("fixture-policy.toml", "group.unconfigured", "command.ensure", "deny", 0, MATCHED);
    query("fixture-policy.toml", "group.moderator", "fixture.moderator", "allow", 0, MATCHED);
    query("fixture-policy.toml", "group.unconfigured", "fixture.moderator", "deny", 0, MATCHED);
    query("fixture-defaults.toml", "group.unconfigured", "fixture.read", "deny", 0, MATCHED);
    query("fixture-defaults.toml", "group.unconfigured", "fixture.read", "allow", 1, MISMATCH);

    query("fixture-invalid.toml", "group.fixture_staff", "command.ensure", "deny", 2, INVALID);
    for path in ["fixture-missing.toml", "fixture-non-utf8.toml", "fixture-oversized.toml", "."] {
        query(path, "group.fixture_staff", "command.ensure", "deny", 2, FILE);
    }
    for principal in ["name.fixture", "identifier.fixture", "system.console", "group."] {
        query("fixture-policy.toml", principal, "command.ensure", "allow", 2, USAGE);
    }
    query("fixture-policy.toml", "group.fixture_staff", "command.*", "allow", 2, USAGE);
    query("fixture-policy.toml", "group.fixture_staff", "command.ensure", SECRET, 2, USAGE);
    run(&["--supervise", "--check-config-ace", "fixture-policy.toml", "group.fixture_staff", "command.ensure", "allow"], 2, USAGE);

    #[cfg(unix)]
    {
        let link = dir.0.join("fixture-link.toml");
        std::os::unix::fs::symlink("fixture-policy.toml", &link).unwrap();
        query("fixture-link.toml", "group.fixture_staff", "command.ensure", "allow", 2, FILE);
        assert!(fs::symlink_metadata(link).unwrap().file_type().is_symlink());
        // Fixture cleanup removes only the symlink inside its own scratch root.
        fs::remove_file(dir.0.join("fixture-link.toml")).unwrap();
    }

    let mut files: Vec<_> = fs::read_dir(&dir.0).unwrap().map(|e| e.unwrap().file_name()).collect();
    files.sort();
    assert_eq!(files, ["fixture-defaults.toml", "fixture-invalid.toml", "fixture-non-utf8.toml",
        "fixture-oversized.toml", "fixture-policy.toml"]);
    assert_eq!(fs::read_to_string(dir.0.join("fixture-policy.toml")).unwrap(), valid);
    assert_eq!(fs::read_to_string(dir.0.join("fixture-invalid.toml")).unwrap(), bad);
    assert_eq!(fs::read(dir.0.join("fixture-oversized.toml")).unwrap(), oversized);
}
