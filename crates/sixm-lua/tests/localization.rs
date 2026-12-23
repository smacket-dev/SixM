//! Production server translation resource, exercised through Lua and QuickJS consumers.
use sixm_lua::{Limits, LuaRuntime, ScriptValue};
use sixm_resources::{Manager, Runtime};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

const DIR: &str = "localization";
struct Fixture(PathBuf);
impl Drop for Fixture {
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); }
}
fn fixture() -> Fixture {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    loop {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let p = std::env::temp_dir().join(format!("sixm-localization-{}-{n}", std::process::id()));
        match std::fs::create_dir(&p) {
            Ok(()) => return Fixture(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => panic!("create fixture: {e}"),
        }
    }
}
fn write(root: &Path, path: &str, text: &str) {
    let p = root.join(path);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}
fn command(m: &mut Manager<LuaRuntime>, line: &str) {
    let outcome = m.run_line(line).unwrap().unwrap();
    assert!(outcome.ok(), "{:?}", outcome.events);
}
fn logs(m: &mut Manager<LuaRuntime>) -> Vec<String> {
    m.runtime_mut().take_log().into_iter().map(|l| {
        assert!(!l.error, "{l}");
        l.text
    }).collect()
}
#[test]
fn production_locales_fall_back_and_reload_in_lua_and_quickjs() {
    let Fixture(root) = &fixture();
    for (path, data) in [
        ("localization/fxmanifest.lua", include_str!("../../../resources/localization/fxmanifest.lua")),
        ("localization/shared.lua", include_str!("../../../resources/localization/shared.lua")),
        ("localization/client.lua", include_str!("../../../resources/localization/client.lua")),
        ("localization/server.lua", include_str!("../../../resources/localization/server.lua")),
        ("localization/locales/en.json", include_str!("../../../resources/localization/locales/en.json")),
        ("localization/locales/es.json", include_str!("../../../resources/localization/locales/es.json")),
    ] { write(root, path, data); }
    write(root, "probe/fxmanifest.lua",
        "fx_version 'cerulean'\ngame 'gta6'\ndependency 'localization'\nserver_scripts {'probe.lua','probe.js'}");
    write(root, "probe/probe.lua", r#"
        AddEventHandler('translationFixture', function(expected_notice)
            local function t(...) return exports.localization:translate(...) end
            assert(t('missing', 'es', 'Caller ✓') == 'Caller ✓')
            assert(t('missing', 'es', string.rep('x', 257)) == 'missing')
            assert(t('missing', 'es', 'bad\nline') == 'missing')
            assert(t('invalid key', 'es') == nil)
            assert(t('restart_notice', '../es') == expected_notice)
            print('lua:' .. t('welcome', 'ES-MX') .. '|' .. t('help', 'es-MX') .. '|' .. t('welcome', 'fr'))
        end)
    "#);
    write(root, "probe/probe.js", r#"
        on('translationFixture', expectedNotice => {
            const t = (...args) => exports.localization.translate(...args);
            if (t('missing', 'es', 'Caller ✓') !== 'Caller ✓' ||
                t('missing', 'es', 'x'.repeat(257)) !== 'missing' ||
                t('invalid key', 'es') !== null ||
                t('restart_notice', '../es') !== expectedNotice) throw new Error('invalid fallback');
            console.log('js:' + t('welcome', 'ES-MX') + '|' + t('help', 'es-MX') + '|' + t('welcome', 'fr'));
        });
    "#);
    let mut m = Manager::new(root, LuaRuntime::new(root, Limits::default()));
    let catalog = m.discovery().get(DIR).expect("missing optional bundle does not hide the resource");
    assert!(!catalog.has_errors && catalog.files.len() == 2 && catalog.client_scripts.len() == 1 && catalog.shared_scripts.len() == 1);
    m.runtime_mut().convar("sixm_localeDefault", "es");
    command(&mut m, "ensure probe");
    assert_eq!(logs(&mut m), ["Ignored missing or invalid locale bundle: es-mx"]);
    let sample = |m: &mut Manager<LuaRuntime>, text: &str, notice: &str| {
        m.runtime_mut().trigger_event("translationFixture", vec![ScriptValue::str(notice)]);
        let mut got = logs(m);
        got.sort();
        assert_eq!(got, [format!("js:{text}"), format!("lua:{text}")]);
    };
    sample(&mut m, "Bienvenido a SixM|Pídele ayuda al anfitrión|Bienvenido a SixM", "restart_notice");
    write(root, "localization/locales/es-mx.json", include_str!("../../../resources/localization/locales/es-mx.json"));
    command(&mut m, &format!("restart {DIR}"));
    assert!(logs(&mut m).is_empty());
    sample(&mut m, "Qué gusto verte en SixM|Pídele ayuda al anfitrión|Bienvenido a SixM", "restart_notice");
    let args = ["es".to_string(), "help".to_string()];
    m.runtime_mut().run_command(12, "sixm_translation_preview", &args, "sixm_translation_preview es help").unwrap();
    assert!(logs(&mut m).is_empty());
    m.runtime_mut().run_command(0, "sixm_translation_preview", &args, "sixm_translation_preview es help").unwrap();
    assert_eq!(logs(&mut m), ["Pídele ayuda al anfitrión"]);

    write(root, "localization/locales/es-mx.json", r#"{"welcome":"broken","bad":7}"#);
    write(root, "localization/locales/es.json", &"x".repeat(8193));
    sample(&mut m, "Qué gusto verte en SixM|Pídele ayuda al anfitrión|Bienvenido a SixM", "restart_notice");
    m.runtime_mut().convar("sixm_localeDefault", "unknown");
    command(&mut m, &format!("restart {DIR}"));
    assert_eq!(logs(&mut m), ["Ignored missing or invalid locale bundle: es", "Ignored missing or invalid locale bundle: es-mx"]);
    sample(&mut m, "Welcome to SixM|Ask the host for help|Welcome to SixM", "The session will restart soon");

    std::fs::remove_file(root.join("localization/locales/en.json")).unwrap();
    write(root, "localization/locales/es-mx.json", "{ malformed json");
    write(root, "localization/locales/es.json", r#"{"welcome":"Hola después del reinicio","help":"Ayuda"}"#);
    m.runtime_mut().convar("sixm_localeDefault", "es");
    command(&mut m, &format!("restart {DIR}"));
    assert_eq!(logs(&mut m), ["Ignored missing or invalid locale bundle: en", "Ignored missing or invalid locale bundle: es-mx"]);
    sample(&mut m, "Hola después del reinicio|Ayuda|Hola después del reinicio", "restart_notice");
}
