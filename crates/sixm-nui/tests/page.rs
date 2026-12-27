//! The scripts pages get, run by a real browser: a loading screen reads `window.nuiHandoverData` as its first own script
//! runs, hears messages, and a frame inside it sees none of it. Needs Chromium: the program `SIXM_CHROMIUM` names, or
//! one in a usual place. Without one the test is skipped, unless `SIXM_REQUIRE_CHROMIUM=1` says that it must run.

use std::path::PathBuf;
use std::process::Command;

use sixm_nui::shim::{handover_script, init_script};

fn chromium() -> Option<PathBuf> {
    let found = match std::env::var_os("SIXM_CHROMIUM") {
        Some(p) => Some(PathBuf::from(p)),
        None => ["/opt/pw-browsers/chromium", "/usr/bin/chromium", "/usr/bin/chromium-browser", "/usr/bin/google-chrome"].into_iter().map(PathBuf::from).find(|p| p.exists()),
    };
    if found.is_none() {
        assert!(std::env::var("SIXM_REQUIRE_CHROMIUM").map_or(true, |v| v != "1"), "SIXM_REQUIRE_CHROMIUM=1 but there is no Chromium");
        eprintln!("skipped: no Chromium found");
    }
    found
}

const PAGE: &str = r#"
<h1>Welcome, <span id="name"></span></h1>
<p id="address"></p><p id="tag"></p><p id="proto"></p><p id="progress"></p><p id="frame"></p>
<script>
  const put = (id, text) => { document.getElementById(id).textContent = text; };
  const data = window.nuiHandoverData;
  put('name', data.name);
  put('address', data.serverAddress);
  put('tag', data.tag);
  put('proto', `${Object.keys(data).includes('__proto__')} ${data.stolen}`);
  window.addEventListener('message', (e) => {
    if (e.data.eventName === 'loadProgress') put('progress', Math.round(e.data.loadFraction * 100) + '%');
    if (e.data.frame) put('frame', e.data.frame);
  });
  window.__sixmNuiDeliver({ eventName: 'loadProgress', loadFraction: 0.42 });
</script>
"#;

#[test]
fn a_loading_screen_reads_its_handover_data() {
    let Some(browser) = chromium() else { return };
    let data = serde_json::json!({
        "name": "<b>Ann</b> \"\\ \u{2028}é",
        "tag": "</script><script>document.title = 'broken'</script>",
        "__proto__": { "stolen": 1 },
        "serverAddress": "25.1.2.3:4200",
    });
    // The browser runs the script in every frame, before the page's own; here that is its first script element.
    let script = init_script("welcome") + &handover_script(data.as_object().unwrap());
    let inner = format!("<script>{script}</script><script>parent.postMessage({{ frame: typeof window.nuiHandoverData }}, '*')</script>");
    let inner = inner.replace('&', "&amp;").replace('"', "&quot;");
    let html = format!("<!DOCTYPE html><meta charset=utf-8><title>fine</title><script>{script}</script>{PAGE}<iframe srcdoc=\"{inner}\"></iframe>");
    let dir = std::env::temp_dir().join(format!("sixm-page-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("load.html");
    std::fs::write(&file, html).unwrap();
    let out = Command::new(browser)
        .args(["--headless", "--no-sandbox", "--disable-gpu", "--virtual-time-budget=2000", "--dump-dom"])
        .arg(format!("--user-data-dir={}", dir.join("profile").display()))
        .arg(format!("file://{}", file.display()))
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let dom = String::from_utf8_lossy(&out.stdout);
    for part in [
        "<title>fine</title>",
        "<span id=\"name\">&lt;b&gt;Ann&lt;/b&gt; \"\\ \u{2028}é</span>",
        "<p id=\"address\">25.1.2.3:4200</p>",
        "<p id=\"tag\">&lt;/script&gt;&lt;script&gt;document.title = 'broken'&lt;/script&gt;</p>",
        "<p id=\"proto\">true undefined</p>",
        "<p id=\"progress\">42%</p>",
        "<p id=\"frame\">undefined</p>",
    ] {
        assert!(dom.contains(part), "{part} is missing in:\n{dom}\n{}", String::from_utf8_lossy(&out.stderr));
    }
}
