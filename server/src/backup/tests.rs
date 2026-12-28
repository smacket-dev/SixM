//! Backups and restores on a small server in a temporary folder.

use super::*;
use crate::dashboard::auth::hex;
use revived_net::identity::Identity;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;

const NOW: u64 = 1_798_026_301; // 2026-12-23 11:45:01 UTC
const FILES: &[(&str, &str)] = &[
    ("sixm-server.toml", "# mine\nname = \"Old\"\npassword = \"hunter2\"\nresources = \"resources\"\nserver_cfg = \"server.cfg\"\n"),
    ("server.cfg", "ensure chat\n"),
    ("resources/[sixm]/chat/fxmanifest.lua", "fx_version 'cerulean'\n"),
    ("resources/mine/server.lua", "print('old')\n"),
    ("sixm-bans.txt", "ip:25.1.2.3\tperm\t1\tkim\told\n"),
    ("sixm-allowlist-requests.txt", "R7K3F9\tsixm:abababababababababababababababababababab\t1\topen\tAri\n"),
    ("sixm-server.identity", "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff\n"),
    ("sixm-convars.cfg", "seta motd \"Old\"\n"),
    // Never in a backup.
    ("sixm-operators.txt", "alex\thost\tsecret-hash\n"),
    ("sixm-audit.log", "1\talex\tlogin\tok\thost\n"),
];

fn put(dir: &Path, file: &str, text: impl AsRef<[u8]>) {
    let p = dir.join(file);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

fn kvp(dir: &Path, value: &str) {
    let (mut s, _) = sixm_lua::kvp::KvpStore::open(&dir.join(KVP_DIR), "mine", Default::default()).unwrap();
    s.write(b"score", Some(sixm_lua::KvpValue::Str(value.into())), true).unwrap();
}

fn server(tag: &str) -> Sources {
    let dir = std::env::temp_dir().join(format!("sixm-backup-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    for (f, t) in FILES {
        put(&dir, f, t);
    }
    kvp(&dir, "old");
    let (mut players, _) = crate::records::Records::open(&dir.join(KVP_DIR), Default::default());
    players.joined(1, "Ari", &[format!("sixm:{}", "ab".repeat(20))]);
    players.finish();
    Identity::load_or_create(&dir.join("sixm-server.key")).unwrap();
    Sources { config: dir.join("sixm-server.toml"), dir }
}

/// What the server changed since the backup.
fn change(src: &Sources) {
    put(&src.dir, "sixm-server.toml", "name = \"New\"\npassword = \"other\"\nresources = \"resources\"\nserver_cfg = \"server.cfg\"\n");
    put(&src.dir, "server.cfg", "ensure mine\n");
    put(&src.dir, "sixm-convars.cfg", "seta motd \"New\"\n");
    put(&src.dir, "resources/mine/server.lua", "print('new')\n");
    put(&src.dir, "resources/added/server.lua", "print('added')\n");
    fs::remove_file(src.dir.join("sixm-bans.txt")).unwrap();
    put(&src.dir, "sixm-allowlist.txt", "ip:25.1.2.4\n");
    kvp(&src.dir, "new");
}

/// Every file but the backups, the lock and the staging folders, with its content.
fn state(src: &Sources) -> BTreeMap<String, Vec<u8>> {
    fn walk(at: &Path, base: &Path, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in fs::read_dir(at).unwrap().flatten() {
            let rel = e.path().strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
            if rel == DIR || rel == restore::LOCK_FILE {
                continue;
            }
            if e.path().is_dir() { walk(&e.path(), base, out) } else { drop(out.insert(rel, fs::read(e.path()).unwrap())) }
        }
    }
    let mut out = BTreeMap::new();
    walk(&src.dir, &src.dir, &mut out);
    out
}

fn make(src: &Sources) -> String {
    archive::create(src, &Settings::default(), Kind::Manual, NOW).unwrap().file
}

// ---------- making ----------

#[test]
fn a_backup_holds_the_server_and_nothing_else() {
    let src = server("make");
    let made = archive::create(&src, &Settings::default(), Kind::Manual, NOW).unwrap();
    assert_eq!(made.file, "sixm-backup-20261223-114501Z-manual.zip");
    assert!(made.summary().contains("holds this server's key") && made.notes.is_empty(), "{made:?}");
    let path = archive::find(&src.dir, &made.file).unwrap();
    let c = archive::read(&path, &Settings::default(), None).unwrap();
    let names: Vec<_> = c.files.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "bans/sixm-allowlist-requests.txt",
            "bans/sixm-bans.txt",
            "cfg/server.cfg",
            "cfg/sixm-convars.cfg",
            "config.toml",
            "key/sixm-server.identity",
            "key/sixm-server.key",
            "kvp/mine.kvp",
            "kvp/sixm%2Fplayers.kvp",
            "resources/[sixm]/chat/fxmanifest.lua",
            "resources/mine/server.lua"
        ]
    );
    assert_eq!(c.parts, Part::ALL);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::metadata(src.dir.join(DIR)).unwrap().permissions().mode() & 0o777, 0o700);
    }
    // Two in one second don't replace each other.
    assert_eq!(make(&src), "sixm-backup-20261223-114501Z-manual-2.zip");
    fs::remove_dir_all(&src.dir).unwrap();
}

#[test]
fn the_database_password_stays_out_and_comes_back() {
    let src = server("database");
    let line = |v: &str| format!("ensure chat\nset mysql_connection_string \"mysql://sixm:{v}@localhost/city\"\n");
    put(&src.dir, "server.cfg", line("s3cret"));
    put(&src.dir, "resources/mine/db.cfg", line("s3cret"));
    let file = make(&src);
    let path = archive::find(&src.dir, &file).unwrap();
    let mut zip = zip::ZipArchive::new(fs::File::open(&path).unwrap()).unwrap();
    for i in 0..zip.len() {
        let mut text = Vec::new();
        std::io::Read::read_to_end(&mut zip.by_index(i).unwrap(), &mut text).unwrap();
        assert!(!String::from_utf8_lossy(&text).contains("s3cret"), "file {i}");
    }
    // The password changed since: the restored files get the current one. The link makes the server keep the old files.
    put(&src.dir, "server.cfg", format!("# mine\n{}", line("n3w")));
    put(&src.dir, "resources/mine/db.cfg", "");
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc/passwd", src.dir.join("resources/mine/link.txt")).unwrap();
    let (_, notes) = restore::stage(&src, &Settings::default(), &file, &Part::ALL, "kim").unwrap();
    assert!(!notes.iter().any(|n| n.contains("mysql")), "{notes:?}");
    assert!(restore::apply_pending(&src, &Settings::default(), NOW + 60).unwrap().last.ok);
    for f in ["server.cfg", "resources/mine/db.cfg"] {
        assert_eq!(fs::read_to_string(src.dir.join(f)).unwrap(), line("n3w"), "{f}");
    }
    let mut kept = 0;
    for e in fs::read_dir(src.dir.join(DIR)).unwrap().flatten().filter(|e| e.path().is_dir()) {
        for f in fs::read_dir(e.path()).unwrap().flatten().filter(|f| f.path().is_file()) {
            kept += 1;
            assert!(!String::from_utf8_lossy(&fs::read(f.path()).unwrap()).contains("n3w"), "{:?}", f.path());
        }
    }
    assert_eq!(kept > 0, cfg!(unix));
    // On a server without one, and into a backup from before there was one.
    put(&src.dir, "server.cfg", "ensure chat\n");
    put(&src.dir, "resources/mine/db.cfg", "");
    let (_, notes) = restore::stage(&src, &Settings::default(), &file, &[Part::Config], "kim").unwrap();
    assert!(notes.iter().any(|n| n.contains("set it again")), "{notes:?}");
    let file = archive::create(&src, &Settings::default(), Kind::Manual, NOW + 120).unwrap().file;
    put(&src.dir, "server.cfg", line("n3w"));
    let (_, notes) = restore::stage(&src, &Settings::default(), &file, &[Part::Config], "kim").unwrap();
    assert!(notes.iter().any(|n| n.contains("copy that line")), "{notes:?}");
    fs::remove_dir_all(&src.dir).unwrap();
}

#[cfg(unix)]
#[test]
fn links_are_left_out_and_said() {
    let src = server("links");
    std::os::unix::fs::symlink("/etc/passwd", src.dir.join("resources/mine/link.txt")).unwrap();
    let made = archive::create(&src, &Settings::default(), Kind::Manual, NOW).unwrap();
    assert_eq!(made.notes, ["left out: resources/mine/link.txt is a link or a special file"]);
    fs::remove_dir_all(&src.dir).unwrap();
}

#[test]
fn too_large_a_server_makes_no_backup() {
    let src = server("large");
    put(&src.dir, "resources/mine/big.bin", vec![0u8; 2 << 20]);
    let set = Settings { max_mib: 1, ..Default::default() };
    let e = archive::create(&src, &set, Kind::Manual, NOW).unwrap_err();
    assert!(e.contains("more than 1 MiB (backup_max_mib)"), "{e}");
    assert_eq!(fs::read_dir(src.dir.join(DIR)).unwrap().count(), 0, "nothing half made stays");
    fs::remove_dir_all(&src.dir).unwrap();
}

#[test]
fn each_kind_keeps_its_newest() {
    let src = server("keep");
    put(&src.dir, "sixm-backups/from-a-friend.zip", "x");
    put(&src.dir, "sixm-backups/notes.txt", "x");
    let set = Settings { keep: 2, ..Default::default() };
    archive::create(&src, &set, Kind::Manual, NOW - 9_000).unwrap();
    for i in 0..4 {
        archive::create(&src, &set, Kind::Scheduled, NOW + i * 60).unwrap();
    }
    let have: Vec<_> = archive::list(&src.dir).into_iter().filter(|l| l.kind != Kind::Other).map(|l| (l.kind, l.at)).collect();
    assert_eq!(have, [(Kind::Scheduled, NOW + 180), (Kind::Scheduled, NOW + 120), (Kind::Manual, NOW - 9_000)]);
    assert!(src.dir.join("sixm-backups/from-a-friend.zip").exists());
    assert_eq!(archive::newest(&src.dir, Kind::Scheduled, NOW + 200), Some(NOW + 180));
    for bad in ["notes.txt", "../server.cfg", "..", "", "a/b.zip", ".hidden.zip"] {
        assert!(archive::delete(&src.dir, bad).is_err(), "{bad}");
    }
    archive::delete(&src.dir, "from-a-friend.zip").unwrap();
    fs::remove_dir_all(&src.dir).unwrap();
}

#[test]
fn the_schedule_counts_from_the_last_one() {
    assert!(due(None, 24, NOW));
    assert!(!due(Some(NOW - 23 * 3600), 24, NOW));
    assert!(due(Some(NOW - 24 * 3600), 24, NOW));
}

#[test]
fn a_backup_from_a_wrong_clock_neither_stops_the_schedule_nor_pushes_out_good_ones() {
    let src = server("clock");
    let set = Settings { keep: 2, ..Default::default() };
    archive::create(&src, &set, Kind::Scheduled, NOW - 86_400).unwrap();
    archive::create(&src, &set, Kind::Scheduled, NOW + 30 * 86_400).unwrap();
    assert_eq!(archive::newest(&src.dir, Kind::Scheduled, NOW), Some(NOW - 86_400));
    archive::create(&src, &set, Kind::Scheduled, NOW).unwrap();
    assert!(!due(archive::newest(&src.dir, Kind::Scheduled, NOW), 24, NOW));
    let have: Vec<_> = archive::list(&src.dir).iter().map(|l| l.at).collect();
    assert_eq!(have, [NOW, NOW - 86_400], "the one from the future went");
    fs::remove_dir_all(&src.dir).unwrap();
}

// ---------- hostile archives ----------

/// An archive with these files, listed truthfully, then changed by `edit` on its list.
fn forged(src: &Sources, files: &[(&str, &[u8])], edit: impl Fn(String) -> String) -> String {
    let mut list = String::from("sixm-backup 1\ncreated 1\nserver 0.0.1\nparts config resources bans kvp\n");
    for (n, d) in files {
        list.push_str(&format!("file {} {} {n}\n", hex(&Sha256::digest(d)), d.len()));
    }
    raw_zip(src, files, &edit(list))
}

fn raw_zip(src: &Sources, files: &[(&str, &[u8])], list: &str) -> String {
    let dir = src.dir.join(DIR);
    fs::create_dir_all(&dir).unwrap();
    let mut z = zip::ZipWriter::new(fs::File::create(dir.join("evil.zip")).unwrap());
    let o = zip::write::SimpleFileOptions::default();
    for (n, d) in files {
        z.start_file(*n, o).unwrap();
        z.write_all(d).unwrap();
    }
    z.start_file(archive::MANIFEST, o).unwrap();
    z.write_all(list.as_bytes()).unwrap();
    z.finish().unwrap();
    "evil.zip".into()
}

const CONFIG: (&str, &[u8]) = ("config.toml", b"name = \"x\"\nresources = \"resources\"\n");

/// Restoring it is refused with `why`, and changes nothing.
fn refused(src: &Sources, file: &str, why: &str) {
    let before = state(src);
    let set = Settings { max_mib: 1, ..Default::default() };
    for e in [restore::check(src, &set, file).unwrap_err(), restore::stage(src, &set, file, &Part::ALL, "alex").unwrap_err()] {
        assert!(e.contains(why), "wanted {why:?}, got {e:?}");
        assert!(!e.contains("hunter2"), "{e}");
    }
    assert_eq!(state(src), before);
    assert!(restore::pending(&src.dir).is_none());
}

#[test]
fn paths_that_could_leave_the_folder_are_refused() {
    let src = server("escape");
    for bad in [
        "resources/../../evil.lua",
        "../evil.lua",
        "/etc/evil",
        "resources//evil.lua",
        "resources/./evil.lua",
        "resources\\..\\..\\evil.lua",
        "C:/evil.lua",
        "resources/a:stream",
        "resources/NUL",
        "resources/com1.lua",
        "resources/trailing. /x",
        "resources/dot./x",
        "sixm-operators.txt",
        "bans/sixm-operators.txt",
        "key/other.key",
        "kvp/../x.kvp",
        "kvp/a/b.kvp",
        "cfg/run.exe",
        "cfg/sixm-updates/x.cfg",
        "extra",
    ] {
        refused(&src, &forged(&src, &[CONFIG, (bad, b"evil")], |l| l), "the archive has ");
        assert!(archive::part_of(bad).is_err(), "{bad}");
    }
    assert!(!src.dir.parent().unwrap().join("evil.lua").exists());
    fs::remove_dir_all(&src.dir).unwrap();
}

#[test]
fn bombs_and_damage_are_refused() {
    let src = server("bomb");
    let zeros = vec![0u8; 3 << 20];
    // Says how large it is: refused from the list.
    refused(&src, &forged(&src, &[CONFIG, ("resources/z", &zeros)], |l| l), "more than 1 MiB");
    // Lies about it: stopped while unpacking.
    refused(&src, &forged(&src, &[CONFIG, ("resources/z", &zeros)], |l| l.replace(&format!(" {} ", 3 << 20), " 10 ")), "larger than its list says");
    // Sizes that add up past 2^64.
    let huge = |l: String| l.replace(" 1 resources/", &format!(" {} resources/", u64::MAX));
    refused(&src, &forged(&src, &[CONFIG, ("resources/a", b"a"), ("resources/b", b"b")], huge), "more than 1 MiB");
    refused(&src, &forged(&src, &[CONFIG, ("resources/a", b"a")], |l| l.replace(&hex(&Sha256::digest(b"a")), &hex(&Sha256::digest(b"b")))), "checksum");
    refused(&src, &forged(&src, &[CONFIG, ("resources/a", b"a")], |l| l.replace(" 1 resources/a", " 2 resources/a")), "checksum");
    // Files the list doesn't have, and listed ones that aren't there.
    refused(&src, &forged(&src, &[CONFIG, ("resources/a", b"a")], |l| l.lines().filter(|x| !x.ends_with("/a")).map(|x| format!("{x}\n")).collect()), "exactly the files");
    let listed = forged(&src, &[CONFIG, ("resources/a", b"a")], |l| l.replace("resources/a", "resources/b"));
    refused(&src, &listed, "exactly the files");
    // A file that is also a folder, and one name twice in the list.
    refused(&src, &forged(&src, &[CONFIG, ("resources/a", b"a"), ("resources/a/b", b"b")], |l| l), "as a file and as a folder");
    refused(&src, &forged(&src, &[CONFIG, ("resources/a", b"a")], |l| format!("{l}{}\n", l.lines().last().unwrap())), "twice");
    // Not a backup at all, one from a newer server, a list that is garbage.
    refused(&src, &raw_zip(&src, &[], "hello\n"), "file list is damaged");
    refused(&src, &raw_zip(&src, &[], "sixm-backup 2\n"), "newer SixM server");
    refused(&src, &forged(&src, &[CONFIG], |l| l + "run rm\n"), "file list is damaged");
    put(&src.dir, "sixm-backups/evil.zip", "not a zip");
    refused(&src, "evil.zip", "not a zip archive");
    let mut z = zip::ZipWriter::new(fs::File::create(src.dir.join("sixm-backups/evil.zip")).unwrap());
    z.start_file("readme.txt", zip::write::SimpleFileOptions::default()).unwrap();
    z.finish().unwrap();
    refused(&src, "evil.zip", "isn't a SixM backup");
    // A real one cut short, or with a byte changed.
    let good = fs::read(archive::find(&src.dir, &make(&src)).unwrap()).unwrap();
    put(&src.dir, "sixm-backups/evil.zip", &good[..good.len() / 2]);
    refused(&src, "evil.zip", "can't be used");
    let mut bent = good.clone();
    bent[60] ^= 0xff;
    put(&src.dir, "sixm-backups/evil.zip", bent);
    refused(&src, "evil.zip", "can't be used");
    fs::remove_dir_all(&src.dir).unwrap();
}

#[test]
fn a_link_in_an_archive_is_refused() {
    let src = server("ziplink");
    fs::create_dir_all(src.dir.join(DIR)).unwrap();
    let o = zip::write::SimpleFileOptions::default();
    let mut z = zip::ZipWriter::new(fs::File::create(src.dir.join("sixm-backups/evil.zip")).unwrap());
    z.start_file(CONFIG.0, o).unwrap();
    z.write_all(CONFIG.1).unwrap();
    z.add_symlink("resources/out", "/etc", o).unwrap();
    z.start_file(archive::MANIFEST, o).unwrap();
    let list = format!(
        "sixm-backup 1\nparts config resources\nfile {} {} config.toml\nfile {} 4 resources/out\n",
        hex(&Sha256::digest(CONFIG.1)),
        CONFIG.1.len(),
        hex(&Sha256::digest(b"/etc"))
    );
    z.write_all(list.as_bytes()).unwrap();
    z.finish().unwrap();
    refused(&src, "evil.zip", "is a link");
    fs::remove_dir_all(&src.dir).unwrap();
}

#[test]
fn files_the_server_could_not_start_with_are_refused() {
    let src = server("content");
    refused(&src, &forged(&src, &[("config.toml", b"port = 1\npassword = \"hunter2\nx")], |l| l), "mistake in line 2");
    refused(&src, &forged(&src, &[CONFIG, ("bans/sixm-bans.txt", b"what is this")], |l| l), "ban list or allowlist is damaged");
    refused(&src, &forged(&src, &[CONFIG, ("kvp/a.kvp", b"what is this")], |l| l), "not a key-value store");
    let keyed = |l: String| l.replace("parts config resources", "parts key config resources");
    refused(&src, &forged(&src, &[CONFIG, ("key/sixm-server.key", b"nonsense")], keyed), "server key can't be read");
    // A config that sends the resources somewhere a restore must not touch.
    for bad in ["..", "/etc", "sixm-backups", "a/../../b", "screenshots"] {
        let c = format!("resources = \"{bad}\"\n");
        refused_stage(&src, &forged(&src, &[("config.toml", c.as_bytes()), ("resources/a", b"a")], |l| l));
    }
    fs::remove_dir_all(&src.dir).unwrap();
}

/// Checking may pass, but laying it out is refused and changes nothing.
fn refused_stage(src: &Sources, file: &str) {
    let before = state(src);
    let e = restore::stage(src, &Settings::default(), file, &[Part::Config, Part::Resources], "alex").unwrap_err();
    assert!(e.contains("resources folder"), "{e}");
    assert_eq!(state(src), before);
}

// ---------- restoring ----------

#[test]
fn a_restore_the_server_could_not_start_with_is_refused() {
    let src = server("nostart");
    let set = Settings::default();
    // A startup file that can't be in a backup, as the backup said.
    put(&src.dir, "sixm-server.toml", "resources = \"./resources/\"\nserver_cfg = \"sixm-start.cfg\"\n");
    put(&src.dir, "sixm-start.cfg", "ensure chat\n");
    let made = archive::create(&src, &set, Kind::Manual, NOW).unwrap();
    assert!(made.notes.iter().any(|n| n.contains("server_cfg")), "{made:?}");
    assert!(made.files > 5, "./resources/ is the resources folder: {made:?}");
    // Here it is still there. On a new computer it isn't.
    let (_, notes) = restore::stage(&src, &set, &made.file, &Part::ALL, "alex").unwrap();
    assert_eq!(notes, made.notes, "a restore says what the backup left out");
    restore::cancel(&src.dir).unwrap();
    fs::remove_file(src.dir.join("sixm-start.cfg")).unwrap();
    let e = restore::stage(&src, &set, &made.file, &Part::ALL, "alex").unwrap_err();
    assert!(e.contains("startup file \"sixm-start.cfg\" would be missing"), "{e}");
    assert!(restore::check(&src, &set, &made.file).unwrap().1.iter().any(|n| n.contains("would be refused")));
    // The startup file may be in the resources folder, which is replaced.
    put(&src.dir, "sixm-server.toml", "resources = \"resources\"\nserver_cfg = \"resources/start.cfg\"\n");
    let without = make(&src);
    put(&src.dir, "resources/start.cfg", "");
    let with = make(&src);
    assert!(restore::stage(&src, &set, &without, &[Part::Resources], "alex").unwrap_err().contains("would be missing"));
    restore::stage(&src, &set, &with, &[Part::Resources], "alex").unwrap();
    let bad = forged(&src, &[("config.toml", b"required_resource = \"chat\"\n")], |l| l);
    assert!(restore::stage(&src, &set, &bad, &[Part::Config], "alex").unwrap_err().contains("would not start with its config (line 1)"));
    fs::remove_dir_all(&src.dir).unwrap();
}

#[test]
fn a_store_with_nothing_in_it_yet_or_a_damaged_one_does_not_spoil_a_backup() {
    let src = server("stores");
    let set = Settings::default();
    put(&src.dir, "sixm-kvp/new.kvp", "");
    let made = archive::create(&src, &set, Kind::Manual, NOW).unwrap();
    assert!(made.notes.is_empty(), "{made:?}");
    restore::stage(&src, &set, &made.file, &Part::ALL, "alex").unwrap();
    put(&src.dir, "sixm-kvp/bad.kvp", "what is this");
    let made = archive::create(&src, &set, Kind::Manual, NOW).unwrap();
    assert!(made.notes.iter().any(|n| n.contains("sixm-kvp/bad.kvp is damaged")), "{made:?}");
    assert!(restore::stage(&src, &set, &made.file, &Part::ALL, "alex").is_err());
    restore::stage(&src, &set, &made.file, &[Part::Config, Part::Bans], "alex").unwrap();
    fs::remove_dir_all(&src.dir).unwrap();
}

/// Entities scripts saved are in a store of their own beside the resources'.
#[test]
fn saved_entities_are_in_a_backup_and_come_back() {
    use crate::saved_entities::{SavedEntities, FILE};
    let src = server("entities");
    let set = Settings::default();
    let mut live = crate::Server::new(crate::Config::default(), [0, 0, 0]);
    let car = live.create_entity_in(3, revived_net::proto::net_kind::VEHICLE, 7, [1.0, 2.0, 3.0], 0.0, 0).unwrap();
    let (mut saved, _) = SavedEntities::open(&src.dir.join(KVP_DIR));
    saved.save(1, "mine", "car", &live, 3, car);
    saved.finish();
    let made = archive::create(&src, &set, Kind::Manual, NOW).unwrap();
    let c = archive::read(&archive::find(&src.dir, &made.file).unwrap(), &set, None).unwrap();
    assert!(c.files.contains_key(&format!("kvp/{FILE}")) && made.notes.is_empty(), "{made:?}");
    fs::write(src.dir.join(KVP_DIR).join(FILE), "gone").unwrap();
    restore::stage(&src, &set, &made.file, &[Part::Kvp], "alex").unwrap();
    assert!(restore::apply_pending(&src, &set, NOW + 60).unwrap().last.ok);
    let (saved, log) = SavedEntities::open(&src.dir.join(KVP_DIR));
    let e = saved.entity("mine", "car").unwrap();
    assert!(log.is_empty() && (e.model, e.bucket) == (7, 3), "{e:?} {log:?}");
    fs::remove_dir_all(&src.dir).unwrap();
}

#[test]
fn a_finished_restore_that_could_not_be_cleaned_up_never_runs_again() {
    for ended in ["done", "undone"] {
        let src = server("ended");
        let set = Settings::default();
        let file = make(&src);
        change(&src);
        restore::stage(&src, &set, &file, &Part::ALL, "alex").unwrap();
        let before: BTreeMap<_, _> = state(&src).into_iter().filter(|(k, _)| !k.starts_with("sixm-restore/")).collect();
        put(&src.dir, "sixm-restore/begun.txt", "drop");
        put(&src.dir, "sixm-restore/ended.txt", ended);
        assert!(restore::pending(&src.dir).is_none());
        assert_eq!(restore::apply_pending(&src, &set, NOW), None);
        assert_eq!(state(&src), before);
        fs::remove_dir_all(&src.dir).unwrap();
    }
}

#[test]
fn a_restore_waits_for_the_start_and_can_be_undone() {
    let src = server("restore");
    let set = Settings::default();
    let old = state(&src);
    let file = make(&src);
    change(&src);
    let new = state(&src);
    let (said, notes) = restore::stage(&src, &set, &file, &Part::ALL, "alex").unwrap();
    assert!(said.contains("is checked and ready (config, resources, bans, kvp, key)") && notes.is_empty(), "{said} {notes:?}");
    let live: BTreeMap<_, _> = state(&src).into_iter().filter(|(k, _)| !k.starts_with("sixm-restore/")).collect();
    assert_eq!(live, new, "nothing live changed yet");
    assert_eq!(restore::pending(&src.dir).unwrap().archive, file);

    let done = restore::apply_pending(&src, &set, NOW + 60).unwrap();
    assert!(done.last.ok && !done.stuck && done.by == "alex", "{done:?}");
    assert_eq!(state(&src), old, "also what was added since is gone");
    assert_eq!(restore::apply_pending(&src, &set, NOW + 61), None, "once");

    // The state from before is a backup itself.
    let before = archive::list(&src.dir).into_iter().find(|l| l.kind == Kind::BeforeRestore).unwrap();
    restore::stage(&src, &set, &before.file, &Part::ALL, "alex").unwrap();
    assert!(restore::apply_pending(&src, &set, NOW + 120).unwrap().last.ok);
    assert_eq!(state(&src), new);
    fs::remove_dir_all(&src.dir).unwrap();
}

#[test]
fn only_the_chosen_parts_change() {
    let src = server("parts");
    let file = make(&src);
    change(&src);
    let mut want = state(&src);
    restore::stage(&src, &Settings::default(), &file, &[Part::Bans], "alex").unwrap();
    restore::apply_pending(&src, &Settings::default(), NOW).unwrap();
    want.insert("sixm-bans.txt".into(), FILES[4].1.into());
    want.remove("sixm-allowlist.txt");
    assert_eq!(state(&src), want);
    assert!(restore::stage(&src, &Settings::default(), &file, &[], "alex").is_err());
    fs::remove_dir_all(&src.dir).unwrap();
}

#[test]
fn a_restore_cut_short_anywhere_is_finished_by_the_next_start() {
    let set = Settings::default();
    let mut steps = 0;
    loop {
        let src = server("cut");
        let old = state(&src);
        let file = make(&src);
        change(&src);
        restore::stage(&src, &set, &file, &Part::ALL, "alex").unwrap();
        let cut = restore::apply_cut_short(&src, &set, NOW + 60, steps);
        let done = restore::apply_pending(&src, &set, NOW + 90).unwrap();
        assert!(done.last.ok, "after {steps} steps: {done:?}");
        assert!(done.last.notes.iter().any(|n| n.contains("cut short")), "{done:?}");
        assert_eq!(state(&src), old, "after {steps} steps");
        assert!(archive::list(&src.dir).iter().filter(|l| l.kind == Kind::BeforeRestore).count() == 1, "the first state from before is the one that counts");
        fs::remove_dir_all(&src.dir).unwrap();
        if !cut {
            break;
        }
        steps += 1;
    }
    assert!(steps >= 10, "only {steps} steps were tried");
}

#[test]
fn a_restore_that_fails_leaves_the_server_as_it_was() {
    let src = server("fail");
    let set = Settings::default();
    let file = make(&src);
    change(&src);
    restore::stage(&src, &set, &file, &Part::ALL, "alex").unwrap();
    // One of the staged items can't be put in place: its folder became a file.
    let plan = src.dir.join("sixm-restore/plan.txt");
    fs::write(&plan, fs::read_to_string(&plan).unwrap().replace("item new server.cfg", "item new resources/mine/server.lua/x.cfg")).unwrap();
    let before: BTreeMap<_, _> = state(&src).into_iter().filter(|(k, _)| !k.starts_with("sixm-restore/")).collect();
    let done = restore::apply_pending(&src, &set, NOW + 60).unwrap();
    assert!(!done.last.ok && !done.stuck && done.last.text.contains("The server has what it had before"), "{done:?}");
    assert_eq!(state(&src), before);
    // A plan that points out of the folder, or that is garbage, moves nothing.
    for (from, to) in [("item new server.cfg", "item new ../evil.cfg"), ("sixm-restore 1", "what")] {
        restore::stage(&src, &set, &file, &Part::ALL, "alex").unwrap();
        fs::write(&plan, fs::read_to_string(&plan).unwrap().replace(from, to)).unwrap();
        assert!(!restore::apply_pending(&src, &set, NOW + 60).unwrap().last.ok);
        assert_eq!(state(&src), before);
        assert!(!src.dir.parent().unwrap().join("evil.cfg").exists());
    }
    fs::remove_dir_all(&src.dir).unwrap();
}

#[test]
fn another_config_in_the_folder_leaves_the_restore_waiting() {
    let src = server("other");
    let set = Settings::default();
    let old = state(&src);
    let file = make(&src);
    change(&src);
    restore::stage(&src, &set, &file, &Part::ALL, "alex").unwrap();
    let split = Sources { dir: src.dir.clone(), config: src.dir.join("sixm-server-split.toml") };
    assert_eq!(restore::apply_pending(&split, &set, NOW), None);
    assert!(restore::pending(&src.dir).is_some());
    // Half done, that server would start on mixed files: it must not.
    assert!(restore::apply_cut_short(&src, &set, NOW, 3));
    assert!(restore::apply_pending(&split, &set, NOW).unwrap().stuck);
    assert!(restore::apply_pending(&src, &set, NOW).unwrap().last.ok);
    assert_eq!(state(&src), old);
    fs::remove_dir_all(&src.dir).unwrap();
}

#[cfg(unix)]
#[test]
fn files_a_backup_leaves_out_are_kept_when_a_restore_replaces_them() {
    let src = server("kept");
    let set = Settings::default();
    let file = make(&src);
    std::os::unix::fs::symlink("/nowhere", src.dir.join("resources/mine/link")).unwrap();
    restore::stage(&src, &set, &file, &[Part::Resources], "alex").unwrap();
    let done = restore::apply_pending(&src, &set, NOW).unwrap();
    assert!(done.last.ok && done.last.notes.iter().any(|n| n.contains("sixm-backups/replaced-")), "{done:?}");
    let kept = fs::read_dir(src.dir.join(DIR)).unwrap().flatten().find(|e| e.file_name().to_string_lossy().starts_with("replaced-")).unwrap();
    assert!(fs::symlink_metadata(kept.path().join("0/mine/link")).unwrap().is_symlink());
    fs::remove_dir_all(&src.dir).unwrap();
}

#[test]
fn another_servers_key_is_pointed_out() {
    let src = server("key");
    let file = make(&src);
    fs::remove_file(src.dir.join("sixm-server.key")).unwrap();
    Identity::load_or_create(&src.dir.join("sixm-server.key")).unwrap();
    let (_, notes) = restore::check(&src, &Settings::default(), &file).unwrap();
    assert!(notes.iter().any(|n| n.contains("another server key")), "{notes:?}");
    fs::remove_dir_all(&src.dir).unwrap();
}

#[test]
fn one_job_at_a_time_and_each_is_audited() {
    let src = server("service");
    let audit: SharedAudit = std::sync::Arc::new(Mutex::new(crate::dashboard::audit::Audit::new(None)));
    let s = Service::new(src.clone(), Settings::default(), audit.clone(), Box::new(|_| {}));
    s.claim(&Job::Make(Kind::Manual)).unwrap();
    assert!(s.start(Job::Make(Kind::Manual), "alex").unwrap_err().contains("wait until it is done"));
    assert!(s.delete("x.zip").unwrap_err().contains("wait") && s.cancel_restore().is_err());
    assert!(s.run(Job::Make(Kind::Manual), "alex"));
    let file = archive::list(&src.dir)[0].file.clone();
    assert!(!s.run(Job::Check("none.zip".into()), "alex"));
    assert_eq!(s.status().1.unwrap().text, "no such backup");
    assert!(s.run(Job::Restore(file.clone(), vec![Part::Bans]), "alex"));
    assert_eq!((s.cancel_restore(), s.cancel_restore()), (Ok(true), Ok(false)));
    s.delete(&file).unwrap();
    let lines: Vec<_> = audit.lock().unwrap().recent().map(|r| (r.action.clone(), r.outcome)).collect();
    assert_eq!(lines, [("backup.make".into(), Outcome::Ok), ("backup.check".into(), Outcome::Failed), ("backup.restore".into(), Outcome::Ok)]);
    fs::remove_dir_all(&src.dir).unwrap();
}

#[test]
fn a_second_server_in_the_folder_is_noticed() {
    let src = server("lock");
    let first = restore::lock(&src.dir).unwrap();
    assert!(restore::lock(&src.dir).is_none());
    drop(first);
    assert!(restore::lock(&src.dir).is_some());
    fs::remove_dir_all(&src.dir).unwrap();
}
