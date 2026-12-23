//! Asset delivery end to end over real HTTP on loopback: first download and cache hit, an interrupted
//! download resumed, corrupt bytes and a corrupt cache, oversized sets, atomic activation, rollback,
//! eviction, busy answers and requests the server must refuse.

use std::cell::Cell;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use sixm_assets::cache::server_key;
use sixm_assets::{build, hex, serve, AssetServer, Cache, DigestMemo, Digest, Fetch, HttpFetch, Limits, Progress, ServeConfig, SyncError, SyncOptions};
use sixm_resources::Resource;

fn base(name: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!("sixm-delivery-{name}-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A resources folder with one resource `race`: a UI page, a config and two streamed files.
fn resources(dir: &Path, car: &[u8]) -> PathBuf {
    let root = dir.join("resources");
    let r = root.join("race");
    std::fs::create_dir_all(r.join("html")).unwrap();
    std::fs::create_dir_all(r.join("stream/cars")).unwrap();
    std::fs::write(r.join("fxmanifest.lua"), "fx_version 'cerulean'\ngame 'gta6'\nfiles { 'html/index.html', 'config.json' }\nui_page 'html/index.html'\n").unwrap();
    std::fs::write(r.join("html/index.html"), "<h1>race</h1>").unwrap();
    std::fs::write(r.join("config.json"), "{\"laps\":3}").unwrap();
    std::fs::write(r.join("stream/cars/car.bin"), car).unwrap();
    std::fs::write(r.join("stream/track.bin"), vec![7u8; 4096]).unwrap();
    root
}

fn publish(server: &AssetServer, root: &Path) {
    let found = sixm_resources::discover(root);
    let rs: Vec<&Resource> = found.resources.iter().collect();
    let (p, problems) = build(root, &rs, &Limits::default(), &mut DigestMemo::default());
    assert!(problems.is_empty(), "{problems:?}");
    server.publish(p);
}

fn big(n: usize, seed: u8) -> Vec<u8> {
    (0..n).map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed)).collect()
}

fn start(root: &Path, cfg: ServeConfig) -> AssetServer {
    let s = serve("127.0.0.1:0".parse().unwrap(), cfg).unwrap();
    publish(&s, root);
    s
}

fn no_progress() -> impl FnMut(&Progress) {
    |_| {}
}

#[test]
fn offline_finish_activation_requires_middle_phase_and_expected_generation() {
    let path = base("finish-activation");
    let root = resources(&path, &big(20_000, 7));
    let server = start(&root, ServeConfig::default());
    let addr = server.addr;
    let alternate: SocketAddr = if addr.port() == 9 { "127.0.0.1:10" } else { "127.0.0.1:9" }.parse().unwrap();
    let key = server_key(&addr);
    let other = server_key(&alternate);
    let cache = Cache::open(&path.join("cache"), 64 << 20).unwrap();
    let http = HttpFetch::new(addr);
    let sync = |key: &str| cache.sync(&http, key, &SyncOptions::default(), &mut no_progress()).unwrap().id;
    let a_id = sync(&key);
    assert_eq!(sync(&other), a_id);
    std::fs::write(root.join("race/config.json"), b"{\"laps\":5}").unwrap();
    publish(&server, &root);
    let b_id = sync(&key);
    assert_ne!(a_id, b_id);
    drop(server);

    let slot = cache.dir().join("servers").join(&key);
    let other = cache.dir().join("servers").join(&other).join("current");
    let current = slot.join("current");
    let previous = slot.join("previous");
    let next = slot.join("next");
    let a = std::fs::read(&previous).unwrap();
    let b = std::fs::read(&current).unwrap();
    let other_bytes = std::fs::read(&other).unwrap();
    let finish = |id| Cache::finish_activation(cache.dir(), addr, id);

    assert!(finish(b_id).is_err()); // No interrupted activation in a clean cache.
    assert_eq!(std::fs::read(&current).unwrap(), b);
    std::fs::rename(&current, &next).unwrap();
    std::fs::rename(&previous, &current).unwrap();
    assert!(finish(b_id).is_err()); // Staged, but current is still occupied.
    assert_eq!(std::fs::read(&current).unwrap(), a);
    assert_eq!(std::fs::read(&next).unwrap(), b);
    std::fs::rename(&current, &previous).unwrap();
    assert!(finish(a_id).is_err()); // Ordinary middle phase, but wrong digest.
    assert!(!current.exists());
    assert_eq!(std::fs::read(&previous).unwrap(), a);
    assert_eq!(std::fs::read(&next).unwrap(), b);
    assert_eq!(Cache::verify_active(cache.dir(), addr).unwrap().unwrap().id, a_id);

    assert_eq!(finish(b_id).unwrap(), b_id);
    assert!(!next.exists());
    assert_eq!(std::fs::read(&current).unwrap(), b);
    assert_eq!(std::fs::read(&previous).unwrap(), a);
    let active = Cache::verify_active(cache.dir(), addr).unwrap().unwrap();
    assert_eq!(active.id, b_id);
    assert_eq!(std::fs::read(&active.files_of("race")["config.json"]).unwrap(), b"{\"laps\":5}");
    let restored = cache.rollback(&key).unwrap();
    assert_eq!(restored.id, a_id);
    assert_eq!(std::fs::read(&restored.files_of("race")["config.json"]).unwrap(), b"{\"laps\":3}");
    assert_eq!(std::fs::read(&other).unwrap(), other_bytes);
}

#[test]
fn first_download_then_cache_hit() {
    let d = base("hit");
    let root = resources(&d, &big(300_000, 1));
    let server = start(&root, ServeConfig::default());
    let cache = Cache::open(&d.join("cache"), 64 << 20).unwrap();
    let key = server_key(&server.addr);
    let fetch = HttpFetch::new(server.addr);

    let mut seen = Vec::new();
    let r1 = cache.sync(&fetch, &key, &SyncOptions::default(), &mut |p| seen.push(p.clone())).unwrap();
    assert!(r1.activated);
    assert_eq!((r1.files, r1.blobs, r1.hits), (4, 4, 0));
    assert_eq!(r1.downloaded_bytes, 300_000 + 4096 + 13 + 10);
    let last = seen.last().unwrap();
    assert_eq!((last.done_bytes, last.total_bytes, last.files_done, last.files_total), (r1.downloaded_bytes, r1.downloaded_bytes, 4, 4));
    assert!(seen.windows(2).all(|w| w[0].done_bytes <= w[1].done_bytes), "progress only goes up");

    let r2 = cache.sync(&fetch, &key, &SyncOptions::default(), &mut no_progress()).unwrap();
    assert!(!r2.activated, "the same manifest stays active");
    assert_eq!((r2.hits, r2.downloaded_bytes), (4, 0));

    let set = cache.active(&key).unwrap();
    assert_eq!(set.id, server.current().id);
    let files = set.files_of("race");
    assert_eq!(std::fs::read(&files["config.json"]).unwrap(), b"{\"laps\":3}");
    assert_eq!(std::fs::read(&files["stream/cars/car.bin"]).unwrap(), big(300_000, 1));
    assert_eq!(set.streamed().len(), 2);
}

/// Wraps a fetch and cuts the first blob download after `cut` bytes, as a dropped connection would.
struct Cutting<'a> {
    inner: &'a dyn Fetch,
    cut: Cell<Option<u64>>,
    ranges: Cell<u32>,
}

impl Fetch for Cutting<'_> {
    fn manifest(&self) -> Result<Vec<u8>, SyncError> {
        self.inner.manifest()
    }
    fn blob(&self, d: &Digest, size: u64, from: u64, sink: &mut dyn FnMut(&[u8]) -> io::Result<()>) -> Result<u64, SyncError> {
        if from > 0 {
            self.ranges.set(self.ranges.get() + 1);
        }
        let Some(cut) = self.cut.get().filter(|&c| c < size) else { return self.inner.blob(d, size, from, sink) };
        self.cut.set(None);
        let mut got = 0u64;
        self.inner.blob(d, size, from, &mut |b| {
            let take = (cut - got).min(b.len() as u64) as usize;
            sink(&b[..take])?;
            got += take as u64;
            if got >= cut {
                return Err(io::Error::new(io::ErrorKind::ConnectionReset, "cut"));
            }
            Ok(())
        })
    }
}

#[test]
fn interrupted_download_resumes_where_it_stopped() {
    let d = base("resume");
    let car = big(1_000_000, 2);
    let root = resources(&d, &car);
    // Paced so the cut lands mid-transfer on a real connection.
    let server = start(&root, ServeConfig { bytes_per_second: 8 << 20, ..ServeConfig::default() });
    let cache = Cache::open(&d.join("cache"), 64 << 20).unwrap();
    let key = server_key(&server.addr);
    let http = HttpFetch::new(server.addr);
    let cutting = Cutting { inner: &http, cut: Cell::new(Some(250_000)), ranges: Cell::new(0) };

    let no_retry = SyncOptions { retries: 0, ..SyncOptions::default() };
    let err = cache.sync(&cutting, &key, &no_retry, &mut no_progress()).unwrap_err();
    assert!(matches!(err, SyncError::Interrupted(ref f) if f == "race/stream/cars/car.bin"), "{err}");
    assert!(cache.active(&key).is_none(), "nothing is activated by a failed sync");
    let parts: Vec<_> = std::fs::read_dir(cache.dir().join("partial")).unwrap().flatten().collect();
    assert_eq!(parts.len(), 1);
    assert_eq!(parts[0].metadata().unwrap().len(), 250_000);

    let r = cache.sync(&cutting, &key, &no_retry, &mut no_progress()).unwrap();
    assert!(r.activated);
    assert_eq!(r.resumed_bytes, 250_000);
    assert_eq!(cutting.ranges.get(), 1, "the second try asked for a range");
    assert_eq!(std::fs::read(&cache.active(&key).unwrap().files_of("race")["stream/cars/car.bin"]).unwrap(), car);
    assert_eq!(std::fs::read_dir(cache.dir().join("partial")).unwrap().count(), 0);

    // With retries, a cut inside one sync is resumed at once.
    let d2 = base("resume2");
    let cache2 = Cache::open(&d2.join("cache"), 64 << 20).unwrap();
    let cutting2 = Cutting { inner: &http, cut: Cell::new(Some(100_000)), ranges: Cell::new(0) };
    let r = cache2.sync(&cutting2, &key, &SyncOptions::default(), &mut no_progress()).unwrap();
    assert_eq!((r.resumed_bytes, cutting2.ranges.get()), (100_000, 1));
}

/// SixM (protocol 27): what is kept for an address is used only while the server there has the same key.
#[test]
fn kept_files_of_another_server_are_forgotten() {
    let d = base("signer");
    let root = resources(&d, &big(50_000, 6));
    let server = start(&root, ServeConfig::default());
    let cache = Cache::open(&d.join("cache"), 64 << 20).unwrap();
    let key = server_key(&server.addr);
    let sync = || cache.sync(&HttpFetch::new(server.addr), &key, &SyncOptions::default(), &mut no_progress()).unwrap();
    // Kept by a build that didn't check who the files came from.
    assert!(sync().activated && cache.active(&key).is_some());
    cache.only_from(&key, &[1; 32]).unwrap();
    assert!(cache.active(&key).is_none());
    let r = sync();
    assert_eq!((r.activated, r.downloaded_bytes), (true, 0), "the files themselves were still there");
    cache.only_from(&key, &[1; 32]).unwrap();
    assert!(cache.active(&key).is_some(), "the same server again");
    cache.only_from(&key, &[2; 32]).unwrap();
    assert!(cache.active(&key).is_none(), "another one at that address");
}

/// Flips one byte of every blob.
struct Flipping<'a>(&'a dyn Fetch);

impl Fetch for Flipping<'_> {
    fn manifest(&self) -> Result<Vec<u8>, SyncError> {
        self.0.manifest()
    }
    fn blob(&self, d: &Digest, size: u64, from: u64, sink: &mut dyn FnMut(&[u8]) -> io::Result<()>) -> Result<u64, SyncError> {
        let mut first = true;
        self.0.blob(d, size, from, &mut |b| {
            let mut v = b.to_vec();
            if first && !v.is_empty() {
                v[0] ^= 0xff;
                first = false;
            }
            sink(&v)
        })
    }
}

#[test]
fn corrupt_bytes_are_refused_and_a_corrupt_cache_is_repaired() {
    let d = base("corrupt");
    let root = resources(&d, &big(50_000, 3));
    let server = start(&root, ServeConfig::default());
    let cache = Cache::open(&d.join("cache"), 64 << 20).unwrap();
    let key = server_key(&server.addr);
    let http = HttpFetch::new(server.addr);

    let err = cache.sync(&Flipping(&http), &key, &SyncOptions::default(), &mut no_progress()).unwrap_err();
    assert!(matches!(err, SyncError::Corrupt(_)), "{err}");
    assert!(cache.active(&key).is_none());
    assert_eq!(std::fs::read_dir(cache.dir().join("partial")).unwrap().count(), 0, "the bad part is deleted");
    assert_eq!(std::fs::read_dir(cache.dir().join("blobs")).unwrap().count(), 0, "no bad blob is kept");

    cache.sync(&http, &key, &SyncOptions::default(), &mut no_progress()).unwrap();
    // Damage a cached file: the next sync notices and fetches it again.
    let car = cache.active(&key).unwrap().files_of("race")["stream/cars/car.bin"].clone();
    let mut bytes = std::fs::read(&car).unwrap();
    bytes[100] ^= 1;
    std::fs::write(&car, &bytes).unwrap();
    let r = cache.sync(&http, &key, &SyncOptions::default(), &mut no_progress()).unwrap();
    assert_eq!((r.repaired, r.hits, r.downloaded_bytes), (1, 3, 50_000));
    assert_eq!(std::fs::read(&car).unwrap(), big(50_000, 3));
}

#[test]
fn a_file_changed_on_the_server_is_not_served() {
    let d = base("changed");
    let root = resources(&d, &big(10_000, 4));
    let server = start(&root, ServeConfig::default());
    std::thread::sleep(Duration::from_millis(20));
    std::fs::write(root.join("race/stream/cars/car.bin"), big(10_001, 5)).unwrap();
    let cache = Cache::open(&d.join("cache"), 64 << 20).unwrap();
    let err = cache.sync(&HttpFetch::new(server.addr), "s", &SyncOptions::default(), &mut no_progress()).unwrap_err();
    assert!(matches!(err, SyncError::Status(404)), "{err}");
    assert_eq!(server.stats.changed.load(Ordering::Relaxed), 1);
}

#[test]
fn oversized_sets_and_overlong_blobs_are_refused() {
    let d = base("oversize");
    let root = resources(&d, &big(100_000, 6));
    let server = start(&root, ServeConfig::default());
    let http = HttpFetch::new(server.addr);
    let small = Cache::open(&d.join("small"), 50_000).unwrap();
    assert!(matches!(small.sync(&http, "s", &SyncOptions::default(), &mut no_progress()), Err(SyncError::Oversized { .. })));
    let tight = SyncOptions { limits: Limits { max_file: 10_000, ..Limits::default() }, ..SyncOptions::default() };
    let cache = Cache::open(&d.join("cache"), 64 << 20).unwrap();
    assert!(matches!(cache.sync(&http, "s", &tight, &mut no_progress()), Err(SyncError::Manifest(_))));

    /// Sends twice what was asked.
    struct Long<'a>(&'a dyn Fetch);
    impl Fetch for Long<'_> {
        fn manifest(&self) -> Result<Vec<u8>, SyncError> {
            self.0.manifest()
        }
        fn blob(&self, _: &Digest, size: u64, _: u64, sink: &mut dyn FnMut(&[u8]) -> io::Result<()>) -> Result<u64, SyncError> {
            sink(&vec![0u8; size as usize * 2 + 1]).map_err(SyncError::Network)?;
            Ok(0)
        }
    }
    assert!(matches!(cache.sync(&Long(&http), "s", &SyncOptions::default(), &mut no_progress()), Err(SyncError::TooLong(_))));
    assert!(cache.active("s").is_none());
}

#[test]
fn upgrade_then_rollback_and_forward_again() {
    let d = base("rollback");
    let root = resources(&d, &big(20_000, 7));
    let server = start(&root, ServeConfig::default());
    let cache = Cache::open(&d.join("cache"), 64 << 20).unwrap();
    let key = server_key(&server.addr);
    let http = HttpFetch::new(server.addr);
    let v1 = cache.sync(&http, &key, &SyncOptions::default(), &mut no_progress()).unwrap().id;

    // An upgrade: new config and car.
    std::fs::write(root.join("race/config.json"), "{\"laps\":5}").unwrap();
    std::fs::write(root.join("race/stream/cars/car.bin"), big(20_000, 8)).unwrap();
    publish(&server, &root);
    // First an interrupted upgrade: the old set stays active.
    let cutting = Cutting { inner: &http, cut: Cell::new(Some(5)), ranges: Cell::new(0) };
    assert!(cache.sync(&cutting, &key, &SyncOptions { retries: 0, ..Default::default() }, &mut no_progress()).is_err());
    assert_eq!(cache.active(&key).unwrap().id, v1, "an interrupted upgrade leaves the old set active");
    let v2 = cache.sync(&http, &key, &SyncOptions::default(), &mut no_progress()).unwrap().id;
    assert_ne!(v1, v2);
    let read = |name: &str| std::fs::read_to_string(&cache.active(&key).unwrap().files_of("race")[name]).unwrap();
    assert_eq!(read("config.json"), "{\"laps\":5}");

    let back = cache.rollback(&key).unwrap();
    assert_eq!(back.id, v1);
    assert_eq!(read("config.json"), "{\"laps\":3}");
    assert_eq!(cache.rollback(&key).unwrap().id, v2, "rolling back again goes forward");

    // A previous set whose files are gone can't be restored, and nothing changes.
    let old_car = cache.active(&key).unwrap();
    let v1_car = sixm_assets::digest(&big(20_000, 7));
    std::fs::remove_file(cache.dir().join("blobs").join(hex(&v1_car))).unwrap();
    assert!(matches!(cache.rollback(&key), Err(SyncError::NoPrevious(_))));
    assert_eq!(cache.active(&key).unwrap().id, old_car.id);
}

#[test]
fn interrupted_manual_rollback_recovers_two_exact_retained_sets_offline() {
    use sixm_assets::cache::RollbackRecovery;
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    let d = Scratch(base("rollback-recovery"));
    let root = resources(&d.0, &big(20_000, 7));
    let server = start(&root, ServeConfig::default());
    let addr = server.addr;
    let alternate_addr: SocketAddr = if addr.port() == 9 { "127.0.0.1:10" } else { "127.0.0.1:9" }.parse().unwrap();
    let key = server_key(&addr);
    let other = server_key(&alternate_addr);
    let cache = Cache::open(&d.0.join("cache"), 64 << 20).unwrap();
    let clean_cache = Cache::open(&d.0.join("clean"), 64 << 20).unwrap();
    let http = HttpFetch::new(addr);
    let sync = |cache: &Cache, key: &str| cache.sync(&http, key, &SyncOptions::default(), &mut no_progress());
    let v1 = sync(&cache, &key).unwrap().id;
    sync(&cache, &other).unwrap();
    let unrelated = cache.dir().join("servers").join(&other);
    let unrelated_bytes = std::fs::read(unrelated.join("current")).unwrap();
    std::fs::write(root.join("race/config.json"), "{\"laps\":5}").unwrap();
    std::fs::write(root.join("race/stream/cars/car.bin"), big(20_000, 8)).unwrap();
    publish(&server, &root);
    let v2 = sync(&cache, &key).unwrap().id;
    assert_ne!(v1, v2);

    let sdir = cache.dir().join("servers").join(&key);
    let (current, previous, swap) = (sdir.join("current"), sdir.join("previous"), sdir.join("swap"));
    let a = std::fs::read(&previous).unwrap();
    let b = std::fs::read(&current).unwrap();
    let first_blob = cache.dir().join("blobs").join(hex(&sixm_assets::digest(&big(20_000, 7))));
    let second_blob = cache.dir().join("blobs").join(hex(&sixm_assets::digest(&big(20_000, 8))));
    let retained = || {
        assert_eq!(std::fs::read(&first_blob).unwrap(), big(20_000, 7));
        assert_eq!(std::fs::read(&second_blob).unwrap(), big(20_000, 8));
        assert_eq!(std::fs::read(unrelated.join("current")).unwrap(), unrelated_bytes);
    };
    let recover = || Cache::recover_rollback(cache.dir(), addr);
    let stop_after_first_rename = || std::fs::rename(&current, &swap).unwrap();
    assert_eq!(recover().unwrap(), RollbackRecovery::NothingToRecover);

    // Stage the ordinary on-disk transition without killing a process or touching any live cache.
    stop_after_first_rename();
    assert!(matches!(sync(&cache, &key), Err(SyncError::RollbackPending)));
    assert!(matches!(sync(&cache, &other), Err(SyncError::RollbackPending)));
    assert!(matches!(cache.rollback(&other), Err(SyncError::RollbackPending)));
    // Many historical namespaces in a normal cache must not prevent later syncs.
    for n in 0..4097 {
        std::fs::create_dir(clean_cache.dir().join("servers").join(format!("historical_{n}"))).unwrap();
    }
    assert_eq!(sync(&clean_cache, &key).unwrap().id, v2);
    assert!(!sync(&clean_cache, &key).unwrap().activated);
    assert!(!clean_cache.evict().deferred);
    let small_view = Cache::open(cache.dir(), 1).unwrap();
    assert!(small_view.evict().deferred);
    assert_eq!(std::fs::read(&previous).unwrap(), a);
    assert_eq!(std::fs::read(&swap).unwrap(), b);
    assert!(!current.exists());
    retained();
    assert_eq!(recover().unwrap(), RollbackRecovery::RestoredCurrent);
    assert_eq!(std::fs::read(&current).unwrap(), b);
    assert_eq!(std::fs::read(&previous).unwrap(), a);
    assert!(!swap.exists());
    assert_eq!(cache.active(&key).unwrap().id, v2);

    stop_after_first_rename();
    std::fs::rename(&previous, &current).unwrap();
    assert_eq!(recover().unwrap(), RollbackRecovery::RestoredPrevious);
    assert_eq!(std::fs::read(&current).unwrap(), a);
    assert_eq!(std::fs::read(&previous).unwrap(), b);
    assert!(!swap.exists());
    assert_eq!(cache.active(&key).unwrap().id, v1);
    assert_eq!(cache.rollback(&key).unwrap().id, v2);
    assert_eq!(cache.rollback(&key).unwrap().id, v1);
    assert_eq!(sync(&cache, &key).unwrap().id, v2);
    assert!(!cache.evict().deferred);
    retained();

    // Refused state is not rewritten, cleaned up, or handed to the mutating verifier.
    stop_after_first_rename();
    let good = std::fs::read(&swap).unwrap();
    let other_good = std::fs::read(&previous).unwrap();
    for invalid in [b"not a manifest".to_vec(), vec![b'x'; (512 << 10) + 1]] {
        std::fs::write(&swap, &invalid).unwrap();
        assert!(recover().is_err());
        assert_eq!(std::fs::read(&swap).unwrap(), invalid);
        assert_eq!(std::fs::read(&previous).unwrap(), other_good);
        assert!(!current.exists());
    }
    std::fs::write(&swap, &good).unwrap();
    std::fs::write(sdir.join("next"), b"unfinished activation").unwrap();
    assert!(recover().is_err());
    assert_eq!(std::fs::read(sdir.join("next")).unwrap(), b"unfinished activation");
    std::fs::remove_file(sdir.join("next")).unwrap(); // Only fixture-owned synthetic marker.
    std::fs::write(&current, &good).unwrap();
    assert!(recover().is_err());
    assert_eq!(std::fs::read(&current).unwrap(), good);
    std::fs::remove_file(&current).unwrap(); // Only fixture-owned synthetic marker.
    let damaged = big(20_000, 9); // Same length, wrong bytes.
    std::fs::write(&second_blob, &damaged).unwrap();
    assert!(recover().is_err());
    assert_eq!(std::fs::read(&second_blob).unwrap(), damaged);
    assert_eq!(std::fs::read(&swap).unwrap(), good);
    assert_eq!(std::fs::read(&previous).unwrap(), other_good);
    assert!(!current.exists());
    assert_eq!(std::fs::read(unrelated.join("current")).unwrap(), unrelated_bytes);
}

#[test]
fn cold_selected_set_is_verified_without_fallback_on_blob_damage() {
    struct Scratch(PathBuf);
    impl Drop for Scratch {
        fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
    }
    let d = Scratch(base("cold-verified-active"));
    let root = resources(&d.0, &big(20_000, 11));
    let server = start(&root, ServeConfig::default());
    let addr = server.addr;
    let key = server_key(&addr);
    let fetch = HttpFetch::new(addr);
    let cache = Cache::open(&d.0.join("cache"), 64 << 20).unwrap();
    let absent = d.0.join("absent-cache");
    assert!(Cache::verify_active(&absent, addr).is_err());
    assert!(!absent.exists());
    let sync = || cache.sync(&fetch, &key, &SyncOptions::default(), &mut no_progress()).unwrap();
    let verify = || Cache::verify_active(cache.dir(), addr);
    let v1 = sync().id;
    let m1 = verify().unwrap().unwrap();
    assert_eq!(m1.id, v1);
    assert_eq!(std::fs::read(m1.files_of("race")["config.json"].clone()).unwrap(), b"{\"laps\":3}");
    let other_addr: SocketAddr = if addr.port() == 9 { "127.0.0.1:10" } else { "127.0.0.1:9" }.parse().unwrap();
    assert!(Cache::verify_active(cache.dir(), other_addr).unwrap().is_none());
    assert!(!cache.dir().join("servers").join(server_key(&other_addr)).exists());

    std::fs::write(root.join("race/config.json"), "{\"laps\":9}").unwrap();
    std::fs::write(root.join("race/stream/cars/car.bin"), big(20_000, 12)).unwrap();
    publish(&server, &root);
    let v2 = sync().id;
    let m2 = verify().unwrap().unwrap();
    assert_eq!(m2.id, v2);
    assert_ne!(v1, v2);
    let sdir = cache.dir().join("servers").join(&key);
    let current = sdir.join("current");
    let previous = sdir.join("previous");
    let p1 = std::fs::read(&previous).unwrap();
    let p2 = std::fs::read(&current).unwrap();
    std::fs::remove_file(&current).unwrap(); // Simulate only a missing retained control file.
    assert_eq!(verify().unwrap().unwrap().id, v1);
    assert!(!current.exists());
    std::fs::write(&current, b"not a manifest").unwrap();
    assert_eq!(verify().unwrap().unwrap().id, v1);
    assert_eq!(std::fs::read(&current).unwrap(), b"not a manifest");
    let over = vec![b'x'; (512 << 10) + 1];
    std::fs::write(&current, &over).unwrap();
    assert!(verify().is_err(), "bounds are refusal, not fallback");
    assert_eq!(std::fs::read(&current).unwrap(), over);
    std::fs::write(&current, &p2).unwrap();

    let cold_blob = m2.files_of("race")["stream/cars/car.bin"].clone();
    let old_blob = m1.files_of("race")["stream/cars/car.bin"].clone();
    let damaged = big(20_000, 13);
    std::fs::write(&cold_blob, &damaged).unwrap();
    assert!(verify().is_err(), "selected current has same-size damaged blob; no fallback");
    assert_eq!(std::fs::read(&cold_blob).unwrap(), damaged);
    assert_eq!(std::fs::read(&old_blob).unwrap(), big(20_000, 11));
    let fresh = Cache::open(cache.dir(), 64 << 20).unwrap();
    let repaired = fresh.sync(&fetch, &key, &SyncOptions::default(), &mut no_progress()).unwrap();
    assert_eq!(repaired.id, v2);
    assert!(!repaired.activated);
    assert_eq!(repaired.repaired, 1);
    assert_eq!(verify().unwrap().unwrap().id, v2);
    assert_eq!(std::fs::read(&cold_blob).unwrap(), big(20_000, 12));

    std::fs::remove_file(&cold_blob).unwrap();
    assert!(verify().is_err(), "selected blob missing; no fallback or automatic repair");
    assert!(!cold_blob.exists());
    let repair = sync();
    assert!(!repair.activated);
    assert_eq!(verify().unwrap().unwrap().id, v2);
    assert_eq!(std::fs::read(&current).unwrap(), p2);
    assert_eq!(std::fs::read(&previous).unwrap(), p1);

    // An unsuccessful ordinary upgrade does not hide the previously verified set.
    std::fs::write(root.join("race/stream/cars/car.bin"), big(20_000, 14)).unwrap();
    publish(&server, &root);
    let cutting = Cutting { inner: &fetch, cut: Cell::new(Some(5)), ranges: Cell::new(0) };
    let aborted = cache.sync(&cutting, &key, &SyncOptions { retries: 0, ..Default::default() }, &mut no_progress());
    assert!(aborted.is_err());
    assert_eq!(verify().unwrap().unwrap().id, v2);
    assert_eq!(std::fs::read(cold_blob).unwrap(), big(20_000, 12));
}

#[test]
fn eviction_keeps_active_and_previous_sets() {
    let d = base("evict");
    let root = resources(&d, &big(30_000, 9));
    let server = start(&root, ServeConfig::default());
    let http = HttpFetch::new(server.addr);
    // Room for about two versions.
    let cache = Cache::open(&d.join("cache"), 75_000).unwrap();
    let key = server_key(&server.addr);
    let mut ids = Vec::new();
    for seed in 10..13u8 {
        std::fs::write(root.join("race/stream/cars/car.bin"), big(30_000, seed)).unwrap();
        publish(&server, &root);
        let r = cache.sync(&http, &key, &SyncOptions::default(), &mut no_progress()).unwrap();
        ids.push(r.id);
        std::thread::sleep(Duration::from_millis(20));
    }
    let blobs = |seed| cache.dir().join("blobs").join(hex(&sixm_assets::digest(&big(30_000, seed))));
    assert!(!blobs(10).exists(), "the oldest car, in no kept set, was evicted");
    assert!(blobs(11).exists() && blobs(12).exists(), "previous and current stay");
    assert_eq!(cache.rollback(&key).unwrap().id, ids[1]);
    let r = cache.evict();
    assert!(!r.over_limit && r.kept <= 75_000, "{r:?}");
}

fn raw(addr: SocketAddr, req: &str) -> String {
    let mut s = TcpStream::connect(addr).unwrap();
    s.write_all(req.as_bytes()).unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out
}

#[test]
fn the_server_refuses_what_it_must() {
    let d = base("refuse");
    let root = resources(&d, b"car");
    let server = start(&root, ServeConfig { per_address: 1, ..ServeConfig::default() });
    let a = server.addr;
    assert!(raw(a, "GET /sixm/assets/v1/blob/../../../etc/passwd HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 404"));
    let unknown = hex(&sixm_assets::digest(b"not served"));
    assert!(raw(a, &format!("GET /sixm/assets/v1/blob/{unknown} HTTP/1.1\r\n\r\n")).starts_with("HTTP/1.1 404"));
    assert!(raw(a, "POST /sixm/assets/v1/manifest HTTP/1.1\r\n\r\n").starts_with("HTTP/1.1 405"));
    assert!(raw(a, "nonsense\r\n\r\n").starts_with("HTTP/1.1 400"));
    let car = hex(&sixm_assets::digest(b"car"));
    let r = raw(a, &format!("GET /sixm/assets/v1/blob/{car} HTTP/1.1\r\nRange: bytes=1-\r\n\r\n"));
    assert!(r.starts_with("HTTP/1.1 206") && r.contains("Content-Range: bytes 1-2/3") && r.ends_with("\r\n\r\nar"), "{r}");
    assert!(raw(a, &format!("GET /sixm/assets/v1/blob/{car} HTTP/1.1\r\nRange: bytes=9-\r\n\r\n")).starts_with("HTTP/1.1 416"));
    let m = raw(a, "GET /sixm/assets/v1/manifest HTTP/1.1\r\n\r\n");
    assert!(m.contains(&format!("ETag: \"{}\"", hex(&server.current().id))) && m.contains("sixm-assets 1\nresource race\n"), "{m}");
}

#[test]
fn no_asset_server_is_reported_plainly() {
    // A closed port: an older server or assets off.
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = l.local_addr().unwrap();
    drop(l);
    let d = base("none");
    let cache = Cache::open(&d.join("cache"), 1 << 20).unwrap();
    let mut f = HttpFetch::new(addr);
    f.timeout = Duration::from_millis(500);
    assert!(matches!(cache.sync(&f, "s", &SyncOptions::default(), &mut no_progress()), Err(SyncError::Network(_))));
}

#[test]
fn two_processes_syncing_one_cache_take_turns() {
    let d = base("shared");
    let root = resources(&d, &big(2_000_000, 20));
    let server = start(&root, ServeConfig { bytes_per_second: 16 << 20, ..ServeConfig::default() });
    let dir = d.join("cache");
    let addr = server.addr;
    let runs: Vec<_> = (0..2)
        .map(|_| {
            let dir = dir.clone();
            std::thread::spawn(move || {
                let c = Cache::open(&dir, 64 << 20).unwrap();
                c.sync(&HttpFetch::new(addr), "s", &SyncOptions::default(), &mut |_| {}).unwrap()
            })
        })
        .collect();
    let reports: Vec<_> = runs.into_iter().map(|t| t.join().unwrap()).collect();
    let downloaded: u64 = reports.iter().map(|r| r.downloaded_bytes).sum();
    assert_eq!(downloaded, 2_000_000 + 4096 + 13 + 10, "the second waited and found everything cached");
    assert_eq!(reports.iter().filter(|r| r.activated).count(), 1);
}
