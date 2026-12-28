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

/// What the page is once it ran for a while.
fn run(browser: PathBuf, name: &str, html: &str) -> String {
    let dir = std::env::temp_dir().join(format!("sixm-page-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("page.html");
    std::fs::write(&file, html).unwrap();
    let out = Command::new(browser)
        .args(["--headless", "--no-sandbox", "--disable-gpu", "--virtual-time-budget=9000", "--dump-dom"])
        .arg(format!("--user-data-dir={}", dir.join("profile").display()))
        .arg(format!("file://{}", file.display()))
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let dom = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(!dom.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
    dom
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
    let dom = run(browser, "load", &html);
    for part in [
        "<title>fine</title>",
        "<span id=\"name\">&lt;b&gt;Ann&lt;/b&gt; \"\\ \u{2028}é</span>",
        "<p id=\"address\">25.1.2.3:4200</p>",
        "<p id=\"tag\">&lt;/script&gt;&lt;script&gt;document.title = 'broken'&lt;/script&gt;</p>",
        "<p id=\"proto\">true undefined</p>",
        "<p id=\"progress\">42%</p>",
        "<p id=\"frame\">undefined</p>",
    ] {
        assert!(dom.contains(part), "{part} is missing in:\n{dom}");
    }
}

/// The browser's made-up clock doesn't wait for workers. This one answers at once, and never when a pattern would take for ever.
const WORKER: &str = "window.Worker = class { postMessage(asked) { if (!asked.some(([p]) => p === '^(a+)+$')) queueMicrotask(() => this.onmessage({ data: asked.map(([p, v]) => { try { return !new RegExp(p).test(v); } catch (x) { return false; } }) })); } terminate() {} };";

/// Runs `script` in the join card's page, with `tell(line)` for what to check and the page's requests in it.
fn card_page(browser: PathBuf, name: &str, script: &str) -> Vec<String> {
    let before = format!(
        "<script>{}</script><script>const said = []; const tell = (...a) => said.push(a.join(' ')); window.fetch = (url, o) => {{ tell('CALL', url, o.body); return Promise.resolve(); }}; window.onerror = (m) => tell('ERROR', m); {WORKER}</script>",
        init_script(sixm_nui::card::VIEW)
    );
    let page = sixm_nui::card::PAGE.replacen("<script>", &format!("{before}<script>"), 1);
    let after = format!(
        "<script>const card = (id, c) => window.__sixmNuiDeliver({{ type: 'card', id, card: c }});\nconst later = (ms) => new Promise(r => setTimeout(r, ms));\n(async () => {{\n{script}\n}})().catch(e => tell('ERROR', e)).then(() => {{ const out = document.createElement('script'); out.type = 'text/plain'; out.id = 'said'; out.textContent = JSON.stringify(said).replaceAll('<', '\\\\u003c'); document.documentElement.append(out); }});</script>"
    );
    let dom = run(browser, name, &(page + &after));
    let said = dom.split_once("id=\"said\">").unwrap_or_else(|| panic!("{dom}")).1.split_once("</script>").unwrap().0;
    serde_json::from_str(said).unwrap_or_else(|e| panic!("{e}: {said}"))
}

#[test]
fn a_card_is_filled_in_and_sent() {
    let Some(browser) = chromium() else { return };
    let said = card_page(browser, "card", r#"
        const $$ = s => [...document.querySelectorAll(s)];
        const press = t => { const b = $$('#card button').find(b => b.textContent === t); if (!b) tell('no button', t); else b.click(); };
        card(7, { type: 'AdaptiveCard', body: [
            { type: 'TextBlock', text: 'Welcome **back**' },
            { type: 'Image', url: 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==' },
            { type: 'Input.Text', id: 'code', label: 'Code', isRequired: true, regex: '^[0-9]+$', errorMessage: 'Digits only' },
            { type: 'Input.Number', id: 'age', min: 18, value: 20 },
            { type: 'Input.Toggle', id: 'rules', title: 'I agree', valueOn: 'yes', valueOff: 'no' },
            { type: 'Input.ChoiceSet', id: 'job', choices: [{ title: 'Police', value: 'pd' }, { title: 'Medic', value: 'ems' }] },
            { type: 'Input.ChoiceSet', id: 'likes', isMultiSelect: true, value: 'a,c', choices: [{ title: 'A', value: 'a' }, { title: 'B', value: 'b' }, { title: 'C', value: 'c' }] },
            { type: 'Input.Date', id: 'born', value: '2000-02-29' },
            { type: 'Input.Time', id: 'at', value: '20:15' },
        ], actions: [{ type: 'Action.Submit', title: 'Join', id: 'go', data: { from: 'card', code: 'overwritten' } }] });
        tell('shown', !document.getElementById('screen').hidden, $$('#card b').length, $$('#card img').length);
        press('Join');
        tell('wrong', $$('.why').filter(w => !w.hidden).map(w => w.textContent));
        const code = $$('#card input')[0];
        code.value = 'abc'; press('Join'); await later(700);
        tell('wrong', $$('.why').filter(w => !w.hidden).map(w => w.textContent));
        code.value = '42';
        $$('#card input[type=checkbox]')[0].click();
        press('Choose'); press('Medic');
        press('Join'); press('Join'); await later(700);
        tell('waits', $$('#card .go')[0].disabled);
        card(8, { type: 'AdaptiveCard', body: [{ type: 'TextBlock', text: 'Again' }], actions: [{ type: 'Action.Submit', title: 'Join' }] });
        press('Join');
        window.__sixmNuiDeliver({ type: 'hide' });
        tell('hidden', document.getElementById('screen').hidden, $$('#card *').length);
        document.getElementById('leave').click();
    "#);
    assert_eq!(
        said,
        [
            "shown true 1 1",
            "wrong Digits only",
            "wrong Digits only",
            r#"CALL /submit 7 {"from":"card","code":"42","age":"20","rules":"yes","job":"ems","likes":"a,c","born":"2000-02-29","at":"20:15","submitId":"go"}"#,
            "waits true",
            "CALL /submit 8 {}",
            "hidden true 0",
            "CALL /leave ",
        ]
    );
}

#[test]
fn a_hostile_card_does_nothing_but_look_odd() {
    let Some(browser) = chromium() else { return };
    let said = card_page(browser, "hostile", r#"
        window.hit = () => tell('RAN');
        const html = '<img src=x onerror=hit()><script>hit()<\/script>';
        let deep = { type: 'TextBlock', text: 'deep' };
        for (let i = 0; i < 400; i++) deep = { type: 'Container', items: [deep] };
        card(1, { type: 'AdaptiveCard', backgroundImage: 'https://x.example/a");color:red;x:url("', body: [
            { type: 'TextBlock', text: html }, { type: html, fallback: { type: 'TextBlock', text: 'instead' } }, { type: 'Media', sources: [] },
            { type: 'constructor' }, { type: '__proto__' }, { type: 'Image', url: 'file:///C:/secret.png' }, { type: 'Image', url: 'javascript:hit()' },
            { type: 'TextBlock', text: '[a](javascript:hit()) [b](file:///x) [c](https://example.com/c)', size: '"><b>', color: {} },
            { type: 'Input.Text', id: '__proto__', value: 'p' }, { type: 'Input.Text', id: 'constructor', value: 'c', regex: '(' },
            { type: 'Input.ChoiceSet', choices: 7 }, { type: 'FactSet', facts: [null, 1, { title: html }] }, { type: 'Table', rows: [null, { cells: [null, {}] }], columns: 'x' },
            { type: 'ColumnSet', columns: [null, {}, { width: 'expression(1)', items: [null, 3, 'x'] }] }, deep, null, 5, 'text', [],
        ], actions: [null, { type: 'Action.Run', title: 'x' }, { type: 'Action.OpenUrl', title: 'file', url: 'file:///C:/x.exe' }, { type: 'Action.OpenUrl', title: 'web', url: 'https://example.com/' }, { type: 'Action.Submit', title: 'Send', data: 'text' }] });
        const press = t => [...document.querySelectorAll('button')].find(b => b.textContent === t).click();
        const asking = () => !document.getElementById('ask').hidden;
        tell('scripts', document.querySelectorAll('#card script').length, 'pictures', document.querySelectorAll('#card img').length, 'links', document.querySelectorAll('#card .link').length);
        press('file'); tell('file', asking());
        press('web'); tell('web', asking(), document.getElementById('where').textContent);
        press('Cancel'); tell('stays', asking());
        press('web'); press('Open');
        press('Send'); await later(700);
        card(2, { body: Array.from({ length: 20000 }, () => ({ type: 'TextBlock', text: 'x' })) });
        tell('parts', document.querySelectorAll('#card p').length);
        card(3, null); tell(document.getElementById('card').textContent);
        card(4, { type: 'AdaptiveCard', actions: [{ type: 'Action.Submit', title: 'Big', data: { x: 'y'.repeat(20000) } }] });
        press('Big'); tell(document.getElementById('say').textContent);
        // Text and patterns made to take for ever.
        const began = performance.now();
        const slow = ['[', '[a](', '**a', '_a', '*a', '[a', '[a](b'].map(s => ({ type: 'TextBlock', text: s.repeat(36000 / s.length) }));
        card(5, { type: 'AdaptiveCard', body: [...slow, { type: 'Input.Text', id: 'x', regex: '^(a+)+$', value: 'a'.repeat(40) + '!' }], actions: [{ type: 'Action.Submit', title: 'Go' }] });
        tell('drawn soon', performance.now() - began < 3000);
        press('Go'); await later(1500);
    "#);
    assert_eq!(
        said,
        [
            r#"CALL /unknown ["<img src=x onerror=hit()><script>hit()</script>","Media","constructor","__proto__","a picture that is not https or data","Action.Run"]"#,
            "scripts 0 pictures 0 links 1",
            "file false",
            "web true https://example.com/",
            "stays false",
            "CALL /open https://example.com/",
            r#"CALL /submit 1 {"__proto__":"p","constructor":"c"}"#,
            r#"CALL /unknown ["more than 3000 parts"]"#,
            "parts 3000",
            "The server sent a form that SixM cannot show.",
            "That is too long to send.",
            "drawn soon true",
            r#"CALL /submit 5 {"x":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa!"}"#,
        ]
    );
}
