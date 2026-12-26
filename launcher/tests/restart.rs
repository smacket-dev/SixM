//! The only test in this binary. The two child launches run this same test
//! from a disposable installation and never touch the user's launcher.
#![cfg(windows)]

use revived_launcher::update;
use std::{env, fs, process::Command, thread, time::{Duration, Instant}};

#[test]
fn restart_from_a_localized_folder() {
    let exe = env::current_exe().unwrap();
    let filename = "SixM restart fixture.exe";
    if exe.file_name().unwrap() == filename {
        let dir = exe.parent().unwrap();
        assert_eq!(env::var_os("APPDATA").unwrap(), dir.join("test profile"));
        if dir.join("waiting").is_file() {
            assert!(!dir.join("SixM-Launcher.new.exe").exists());
            fs::write(dir.join("restarted"), "ok").unwrap();
            return;
        }
        let script = update::stage_launcher(&exe, &fs::read(&exe).unwrap()).unwrap();
        fs::write(dir.join("waiting"), "ready").unwrap();
        update::run_swap(&script).unwrap();
        thread::sleep(Duration::from_millis(500));
        assert!(!dir.join("restarted").exists());
        return;
    }

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("SixM Málaga & 東京 %TEMP% !");
    fs::create_dir(&dir).unwrap();
    let copy = dir.join(filename);
    fs::copy(exe, &copy).unwrap();
    assert!(Command::new(&copy).env("APPDATA", dir.join("test profile")).status().unwrap().success());
    let started = Instant::now();
    while !dir.join("restarted").exists() {
        assert!(started.elapsed() < Duration::from_secs(30), "replacement did not start");
        thread::sleep(Duration::from_millis(100));
    }
    // Allow the replacement test harness to exit and release its executable.
    while fs::remove_file(&copy).is_err() {
        assert!(started.elapsed() < Duration::from_secs(35), "replacement did not exit");
        thread::sleep(Duration::from_millis(100));
    }
}
