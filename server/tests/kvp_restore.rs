#![cfg(unix)]
//! Offline single-file validation, publication and readback by the actual local server.

use sixm_lua::{kvp::{self, KvpStore}, KvpLimits, KvpValue};
use std::{
    fs::{self, File},
    io::{BufRead, BufReader, Read, Write},
    os::unix::fs::{symlink, MetadataExt},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    sync::mpsc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const RESOURCE: &str = "Fixture";
const PRIVATE_MARKER: &str = "synthetic-private-restore-marker";
const WAIT: Duration = Duration::from_secs(10);

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().canonicalize().unwrap()
            .join(format!("sixm-kvp-restore-{}-{now}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
}

fn source(dir: &Path) -> PathBuf {
    fs::create_dir(dir).unwrap();
    let (mut store, _) = KvpStore::open(dir, RESOURCE, KvpLimits::default()).unwrap();
    store.write(b"label", Some(KvpValue::Str(PRIVATE_MARKER.as_bytes().to_vec())), true).unwrap();
    store.write(b"count", Some(KvpValue::Int(7)), true).unwrap();
    store.write(b"ratio", Some(KvpValue::Float(1.25)), true).unwrap();
    dir.join(kvp::file_name(RESOURCE))
}

fn restore(root: &Path, name: &str, input: &Path, output: &Path) -> Output {
    let result = Command::new(env!("CARGO_BIN_EXE_revived-server"))
        .current_dir(root).arg("--restore-resource-kvp").arg(name).arg(input).arg(output).output().unwrap();
    for bytes in [&result.stdout, &result.stderr] {
        let text = String::from_utf8_lossy(bytes);
        assert!(!text.contains(PRIVATE_MARKER));
        assert!(!text.contains("listening on"));
    }
    result
}

struct OwnedChild(Child);
impl Drop for OwnedChild {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(None)) {
            let _ = self.0.kill();
            let expires = Instant::now() + WAIT;
            while Instant::now() < expires && matches!(self.0.try_wait(), Ok(None)) {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

fn local_read(root: &Path, cfg: &Path) {
    let mut server = OwnedChild(Command::new(env!("CARGO_BIN_EXE_revived-server"))
        .current_dir(root).args(["--config"]).arg(cfg)
        .args(["--bind", "127.0.0.1", "--port", "0"])
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
        .spawn().unwrap());
    let pipe = server.0.stdout.take().unwrap();
    let (tx, rx) = mpsc::sync_channel(4);
    let reader = std::thread::spawn(move || {
        let mut stream = BufReader::new(pipe);
        let mut sent = 0u8;
        loop {
            let mut bytes = Vec::new();
            let Ok(size) = (&mut stream).take(4097).read_until(b'\n', &mut bytes) else { break };
            if size == 0 { break; }
            if size > 4096 || bytes.last() != Some(&b'\n') {
                let _ = tx.try_send(8u8);
                break;
            }
            let line = String::from_utf8_lossy(&bytes);
            let flag = if line.contains("listening on udp 127.0.0.1:") { 1 }
                else if line.split_ascii_whitespace().last() == Some("RESTORE_PRIMARY_OK") { 2 }
                else if line.split_ascii_whitespace().last() == Some("RESTORE_OTHER_MISSING") { 4 }
                else { 0 };
            if flag != 0 && sent & flag == 0 {
                sent |= flag;
                if tx.try_send(flag).is_err() { break; }
            }
        }
    });

    let deadline = Instant::now() + WAIT;
    let mut seen = 0u8;
    while seen != 7 {
        let left = deadline.saturating_duration_since(Instant::now());
        assert!(!left.is_zero(), "local readiness and both resource reads were not confirmed");
        let flag = rx.recv_timeout(left).expect("local readiness and both resource reads");
        assert!(matches!(flag, 1 | 2 | 4), "incomplete or oversized owned server output");
        seen |= flag;
    }
    writeln!(server.0.stdin.as_mut().unwrap(), "quit").unwrap();
    let end = Instant::now() + WAIT;
    loop {
        if let Some(result) = server.0.try_wait().unwrap() {
            assert!(result.success());
            break;
        }
        assert!(Instant::now() < end, "owned server did not exit normally");
        std::thread::sleep(Duration::from_millis(10));
    }
    reader.join().unwrap();
}

#[test]
fn one_private_copy_is_read_by_its_exact_resource_after_two_ordinary_starts() {
    let root = Scratch::new();
    let cold = source(&root.0.join(PRIVATE_MARKER));
    let bytes = fs::read(&cold).unwrap();
    let recovered = root.0.join("isolated");
    fs::create_dir(&recovered).unwrap();
    let kvp_dir = recovered.join("sixm-kvp");
    assert!(restore(&root.0, RESOURCE, &cold, &kvp_dir).status.success());
    let file = kvp_dir.join(kvp::file_name(RESOURCE));
    assert_eq!(fs::read(&file).unwrap(), bytes);
    let dir_meta = fs::metadata(&kvp_dir).unwrap();
    let file_meta = fs::metadata(&file).unwrap();
    assert_eq!((dir_meta.mode() & 0o7777, file_meta.mode() & 0o7777), (0o700, 0o600));
    assert_eq!((dir_meta.uid(), file_meta.nlink()), (file_meta.uid(), 1));
    assert_eq!(fs::read_dir(&kvp_dir).unwrap().count(), 1);

    let cfg = recovered.join("explicit.toml");
    fs::write(&cfg, concat!(
        "bind = \"127.0.0.1\"\nport = 0\nlobby = \"local\"\ndirectory = \"\"\n",
        "assets = false\nhttp_handlers = false\nhealth_port = 0\ndashboard_port = 0\n",
        "resources = \"resources\"\nserver_cfg = \"server.cfg\"\nrecord = \"\"\nrequired_resource = \"Fixture\"\n",
    )).unwrap();
    fs::write(recovered.join("server.cfg"), "ensure Fixture\nensure Other\n").unwrap();
    for (name, script) in [
        (RESOURCE, format!(r#"
if GetResourceKvpString('label') == '{PRIVATE_MARKER}' and GetResourceKvpInt('count') == 7
   and GetResourceKvpFloat('ratio') == 1.25 then
    print('RESTORE_PRIMARY_OK')
end
"#)),
        ("Other", concat!(
            "if GetResourceKvpString('label') == nil and GetResourceKvpInt('count') == 0 then\n",
            "  print('RESTORE_OTHER_MISSING')\nend\n",
        ).to_string()),
    ] {
        let res = recovered.join("resources").join(name);
        fs::create_dir_all(&res).unwrap();
        fs::write(res.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n").unwrap();
        fs::write(res.join("server.lua"), script).unwrap();
    }

    for _ in 0..2 {
        local_read(&recovered, &cfg);
        assert_eq!(fs::read(&file).unwrap(), bytes);
        assert_eq!(fs::read(&cold).unwrap(), bytes);
        assert_eq!(fs::read_dir(&kvp_dir).unwrap().count(), 1);
    }
}

#[test]
fn mismatches_bad_tails_large_inputs_links_and_occupied_destinations_do_not_publish() {
    let root = Scratch::new();
    let valid = source(&root.0.join(PRIVATE_MARKER));
    let original = fs::read(&valid).unwrap();
    let filename = kvp::file_name(RESOURCE);
    let mk = |name: &str| {
        let dir = root.0.join(name);
        fs::create_dir(&dir).unwrap();
        dir.join(&filename)
    };
    let torn = mk("torn");
    fs::write(&torn, &original[..original.len() - 1]).unwrap();
    let crc = mk("crc");
    let mut bad_crc = original.clone();
    bad_crc[12] ^= 1; // ordinary damaged checksum on a small, owned valid V1 journal
    fs::write(&crc, &bad_crc).unwrap();
    let quota = mk("quota");
    {
        let limits = KvpLimits { key: 2048, ..Default::default() };
        let (mut store, _) = KvpStore::open(quota.parent().unwrap(), RESOURCE, limits).unwrap();
        store.write(&[b'a'; 1025], Some(KvpValue::Int(1)), true).unwrap();
    }
    let exceeds_default = fs::read(&quota).unwrap();
    let large = mk("large");
    File::create(&large).unwrap().set_len(kvp::RESTORE_MAX_BYTES + 1).unwrap();
    let leaf_link = mk("leaf-link");
    symlink(&valid, &leaf_link).unwrap();
    let leaf_hard = mk("leaf-hard");
    let private_copy = mk("separate-regular");
    fs::write(&private_copy, &original).unwrap();
    fs::hard_link(&private_copy, &leaf_hard).unwrap();
    let parent_link = root.0.join("parent-link");
    symlink(valid.parent().unwrap(), &parent_link).unwrap();

    let dest = root.0.join("fresh");
    for (name, input, diagnostic) in [
        ("fixture", valid.clone(), "filename does not match"),
        ("../Fixture", valid.clone(), "resource name must be"),
        (RESOURCE, torn.clone(), "torn, malformed or unsupported"),
        (RESOURCE, crc.clone(), "torn, malformed or unsupported"),
        (RESOURCE, quota.clone(), "exceeds supported key or storage limits"),
        (RESOURCE, large.clone(), "exceeds 32 MiB"),
        (RESOURCE, leaf_link, "regular file without links"),
        (RESOURCE, leaf_hard, "regular file without links"),
        (RESOURCE, parent_link.join(&filename), "directories without links"),
    ] {
        let out = restore(&root.0, name, &input, &dest);
        assert!(!out.status.success());
        assert!(String::from_utf8_lossy(&out.stderr).contains(diagnostic), "unexpected diagnosis for owned fixture: {}", String::from_utf8_lossy(&out.stderr));
        assert!(fs::symlink_metadata(&dest).is_err());
    }
    let occupied = root.0.join("occupied");
    fs::create_dir(&occupied).unwrap();
    fs::write(occupied.join(&filename), b"keep sentinel").unwrap();
    let out_link = root.0.join("out-link");
    symlink(&occupied, &out_link).unwrap();
    for target in [&occupied, &out_link] {
        assert!(!restore(&root.0, RESOURCE, &valid, target).status.success());
    }
    assert_eq!(fs::read(occupied.join(&filename)).unwrap(), b"keep sentinel");
    assert_eq!(fs::read(&valid).unwrap(), original);
    assert_eq!(fs::read(&torn).unwrap(), &original[..original.len() - 1]);
    assert_eq!(fs::read(&crc).unwrap(), bad_crc);
    assert_eq!(fs::read(&quota).unwrap(), exceeds_default);
    assert_eq!(fs::metadata(&large).unwrap().len(), kvp::RESTORE_MAX_BYTES + 1);

    let mixed = Command::new(env!("CARGO_BIN_EXE_revived-server"))
        .current_dir(&root.0).args(["--supervise", "--restore-resource-kvp", RESOURCE])
        .arg(&valid).arg(&dest).output().unwrap();
    assert_eq!(mixed.status.code(), Some(2));
    assert!(!dest.exists());

    let private = Command::new("sh").current_dir(&root.0)
        .args(["-c", "umask 0777; exec \"$@\"", "sixm-test", env!("CARGO_BIN_EXE_revived-server"),
            "--restore-resource-kvp", RESOURCE])
        .arg(&valid).arg(&dest).output().unwrap();
    assert!(!private.status.success());
    assert!(!dest.exists());
}
