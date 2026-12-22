//! SixM v0.6: the real server binary under `--supervise`: a server that keeps failing is restarted a
//! bounded number of times, each failure leaves a redacted crash report, and a planned restart
//! (`restart_server`) brings it back while `quit` stops it.

use std::io::Write;
use std::process::{Command, Stdio};

fn folder(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("sixm-supervise-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn stops_after_max_failures_with_crash_reports() {
    let dir = folder("fail");
    // The server can't listen on a port that is taken, and exits 1 each time.
    let taken = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    let port = taken.local_addr().unwrap().port().to_string();
    let out = Command::new(env!("CARGO_BIN_EXE_revived-server"))
        .args(["--supervise", "--max-failures", "2", "--port", &port])
        .current_dir(&dir)
        .stdin(Stdio::null())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(1), "{text}");
    assert!(text.contains("failure 1 of 2, starting again in 1 s"), "{text}");
    assert!(text.contains("failed (exit code 1) 2 times in a row; giving up"), "{text}");
    let reports: Vec<_> = std::fs::read_dir(dir.join("crash-reports")).unwrap().flatten().map(|e| e.path()).collect();
    assert_eq!(reports.len(), 2, "{reports:?}");
    let report = std::fs::read_to_string(&reports[0]).unwrap();
    assert!(report.contains("how: exit code 1"), "{report}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn planned_restart_comes_back_and_quit_stops() {
    let dir = folder("restart");
    let mut child = Command::new(env!("CARGO_BIN_EXE_revived-server"))
        .args(["--supervise", "--port", "0"])
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(500));
    writeln!(stdin, "restart_server 1s testing").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(3000));
    writeln!(stdin, "quit").unwrap();
    drop(stdin);
    let out = child.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(0), "{text}");
    assert!(text.contains("stopped for a restart (exit code 3)"), "{text}");
    assert!(text.contains("supervisor: planned restart; starting the server again"), "{text}");
    assert_eq!(text.matches("listening on udp").count(), 2, "{text}");
    assert!(text.contains("supervisor: the server stopped (quit); not restarting"), "{text}");
    assert!(!dir.join("crash-reports").exists(), "a planned restart is not a crash");
    std::fs::remove_dir_all(&dir).unwrap();
}
