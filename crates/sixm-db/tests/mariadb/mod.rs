//! A MariaDB server of a test's own, in a temporary folder. Other crates' tests use this file too.
//!
//! Needs `mariadbd` and `mariadb-install-db` (Ubuntu: `apt install mariadb-server`). Without them a test is skipped,
//! unless `SIXM_REQUIRE_MARIADB=1` says that it must run.
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub struct MariaDb {
    dir: PathBuf,
    pub port: u16,
    child: Option<Child>,
    extra: Vec<String>,
}

fn find(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).chain(["/usr/sbin".into(), "/usr/local/sbin".into()]).map(|d| d.join(name)).find(|p| p.is_file())
}

/// Two servers must not think of one port at once: the name of the test makes the folder, the system the port.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

impl MariaDb {
    /// A running server with an empty database `sixm`, and the user `sixm` with the password `s3cret-p@ss`.
    pub fn start(name: &str) -> Option<Self> {
        Self::start_with(name, |_| Vec::new())
    }

    /// The same with more options, made from its folder.
    pub fn start_with(name: &str, extra: impl FnOnce(&Path) -> Vec<String>) -> Option<Self> {
        let (Some(_), Some(install)) = (find("mariadbd"), find("mariadb-install-db")) else {
            assert!(std::env::var("SIXM_REQUIRE_MARIADB").map_or(true, |v| v != "1"), "SIXM_REQUIRE_MARIADB=1 but there is no mariadbd");
            eprintln!("skipped: no mariadbd here (apt install mariadb-server)");
            return None;
        };
        let dir = std::env::temp_dir().join(format!("sixm-mariadb-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let out = Command::new(install)
            .args(["--no-defaults", "--auth-root-authentication-method=normal", "--skip-test-db"])
            .arg(format!("--datadir={}", dir.join("data").display()))
            .arg(format!("--tmpdir={}", dir.display())) // two servers would trip over each other's tables in /tmp
            .args(as_root())
            .output()
            .unwrap();
        assert!(out.status.success(), "mariadb-install-db: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        std::fs::write(
            dir.join("init.sql"),
            "CREATE DATABASE IF NOT EXISTS sixm CHARACTER SET utf8mb4;\n\
             CREATE USER IF NOT EXISTS 'sixm'@'127.0.0.1' IDENTIFIED BY 's3cret-p@ss';\n\
             GRANT ALL ON *.* TO 'sixm'@'127.0.0.1';\n",
        )
        .unwrap();
        let extra = extra(&dir);
        let mut db = Self { dir, port: free_port(), child: None, extra };
        db.up();
        Some(db)
    }

    /// Starts it again on the same port with the same data.
    pub fn up(&mut self) {
        assert!(self.child.is_none());
        let at = |f: &str| self.dir.join(f).display().to_string();
        let child = Command::new(find("mariadbd").unwrap())
            .arg("--no-defaults")
            .arg(format!("--datadir={}", at("data")))
            .arg(format!("--tmpdir={}", self.dir.display()))
            .arg(format!("--socket={}", at("sock")))
            .arg(format!("--pid-file={}", at("pid")))
            .arg(format!("--init-file={}", at("init.sql")))
            .arg(format!("--log-error={}", at("error.log")))
            .arg(format!("--port={}", self.port))
            .args(["--bind-address=127.0.0.1", "--innodb-buffer-pool-size=32M", "--innodb-log-file-size=16M", "--skip-name-resolve"])
            .args(as_root())
            .args(&self.extra)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        self.child = Some(child);
        let end = Instant::now() + Duration::from_secs(60);
        while std::net::TcpStream::connect(("127.0.0.1", self.port)).is_err() {
            let gone = self.child.as_mut().unwrap().try_wait().unwrap();
            assert!(gone.is_none() && Instant::now() < end, "mariadbd didn't start: {}", std::fs::read_to_string(self.dir.join("error.log")).unwrap_or_default());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Ends it as a crash would.
    pub fn down(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }

    pub fn url(&self) -> String {
        format!("mysql://sixm:s3cret-p%40ss@127.0.0.1:{}/sixm", self.port)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }
}

fn as_root() -> Option<String> {
    // mariadbd refuses to run as root unless told to. Containers often are.
    let id = Command::new("id").arg("-u").output().ok()?;
    (id.stdout.trim_ascii() == b"0").then(|| "--user=root".into())
}

impl Drop for MariaDb {
    fn drop(&mut self) {
        self.down();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}
