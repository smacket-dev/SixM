//! SixM v0.6: sends what client scripts' runtime queued for the server (a screenshot an operator asked for, crash
//! reports the player agreed to send) to the server's asset port, on short-lived threads so the game never waits.
//!
//! Each upload carries a one-time token the server issued for this player (`sixm_assets::upload`); a crash report
//! is marked sent (kept, not offered again) once the server answers 200.

use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::Duration;

use sixm_lua_client::captures::Upload;

/// The server this session talks to (the asset port has its number). Set once it proved its key.
pub static SERVER: Mutex<Option<SocketAddr>> = Mutex::new(None);

/// Where that server says its files are, if not at [`SERVER`].
pub static FILES: Mutex<Option<sixm_assets::Url>> = Mutex::new(None);

/// How long one upload may take.
pub const TIMEOUT: Duration = Duration::from_secs(20);

/// Sends `u` in the background; `reports` marks a crash report sent. Logs the outcome with `log`.
pub fn send(u: Upload, reports: Option<sixm_crash::Reports>, log: impl Fn(String) + Send + 'static) {
    let Some(to) = SERVER.lock().ok().and_then(|s| *s) else {
        log("upload: no server address; dropped".into());
        return;
    };
    let files = FILES.lock().ok().and_then(|f| f.clone());
    let spawned = std::thread::Builder::new().name("sixm-upload".into()).spawn(move || {
        let what = if u.report.is_some() { "crash report" } else { "screenshot" };
        match sixm_assets::post(to, files.as_ref(), &u.path, u.content_type, &u.body, TIMEOUT) {
            Ok(200) => {
                log(format!("upload: {what} sent ({} KiB)", u.body.len().div_ceil(1024)));
                if let (Some(r), Some(name)) = (reports, &u.report) {
                    if let Err(e) = r.mark_sent(name) {
                        log(format!("upload: couldn't mark {name} sent: {e}"));
                    }
                }
            }
            Ok(status) => log(format!("upload: the server refused the {what} ({status})")),
            Err(e) => log(format!("upload: couldn't send the {what}: {e}")),
        }
    });
    if spawned.is_err() {
        // Nothing to do: the request times out on the server.
    }
}
