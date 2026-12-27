use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use sixm_resources::{discover, Discovery, ScriptKind, Severity};

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A temporary resources folder, removed on drop.
struct Root(PathBuf);

impl Root {
    fn new() -> Self {
        let p = std::env::temp_dir().join(format!(
            "sixm-resources-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        Root(p)
    }

    fn file(&self, rel: &str, text: &str) -> &Self {
        let p = self.0.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
        self
    }

    /// A resource with a minimal manifest plus `extra` lines.
    fn res(&self, rel: &str, extra: &str) -> &Self {
        self.file(&format!("{rel}/fxmanifest.lua"), &format!("fx_version 'cerulean'\ngame 'gta6'\n{extra}\n"))
    }

    fn discover(&self) -> Discovery {
        discover(&self.0)
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn messages(d: &Discovery) -> Vec<String> {
    d.diagnostics.iter().map(|d| d.to_string()).collect()
}

fn has(d: &Discovery, needle: &str) -> bool {
    messages(d).iter().any(|m| m.contains(needle))
}

#[test]
fn categories_and_deterministic_order() {
    let r = Root::new();
    r.res("[gameplay]/[races]/race", "dependency 'chat'\nserver_script 'sv.lua'")
        .file("[gameplay]/[races]/race/sv.lua", "")
        .res("chat", "")
        .res("zeta", "")
        .res("[admin]/alpha", "dependency 'zeta'")
        .file("notes.txt", "not a resource")
        .file(".git/config", "")
        .file("empty/readme.md", "");
    let d = r.discover();
    let names: Vec<&str> = d.resources.iter().map(|r| r.name.as_str()).collect();
    // Byte order: '[' sorts after upper case and before lower case letters.
    assert_eq!(names, vec!["alpha", "race", "chat", "zeta"]);
    assert_eq!(d.get("race").unwrap().categories, vec!["[gameplay]", "[races]"]);
    assert_eq!(d.get("race").unwrap().path, Path::new("[gameplay]/[races]/race"));
    assert_eq!(d.errors().count(), 0, "{:?}", messages(&d));
    assert!(has(&d, "warning [empty] empty: folder has no `fxmanifest.lua`"), "{:?}", messages(&d));
    let plan = d.activation_plan();
    assert_eq!(plan.order, vec!["chat", "race", "zeta", "alpha"]);
    assert!(plan.blocked.is_empty());
    // Same input, same output.
    assert_eq!(r.discover(), d);
}

#[test]
fn scripts_files_and_globs_resolve() {
    let r = Root::new();
    r.res(
        "shop",
        "client_scripts { 'client/*.lua', 'ui.js' }\nshared_script '**/cfg_*.lua'\nfiles { 'html/**' }\nui_page 'html/index.html'",
    )
    .file("shop/client/a.lua", "")
    .file("shop/client/b.lua", "")
    .file("shop/client/deep/c.lua", "")
    .file("shop/ui.js", "")
    .file("shop/cfg_main.lua", "")
    .file("shop/data/cfg_items.lua", "")
    .file("shop/html/index.html", "")
    .file("shop/html/css/style.css", "");
    let d = r.discover();
    assert_eq!(d.errors().count(), 0, "{:?}", messages(&d));
    let s = d.get("shop").unwrap();
    assert_eq!(s.scripts(ScriptKind::Client), ["client/a.lua", "client/b.lua", "ui.js"]);
    assert_eq!(s.scripts(ScriptKind::Shared), ["cfg_main.lua", "data/cfg_items.lua"]);
    assert_eq!(s.files, ["html/css/style.css", "html/index.html"]);
    assert_eq!(d.activation_plan().order, vec!["shop"]);
}

#[test]
fn missing_files_and_bad_script_types() {
    let r = Root::new();
    r.res("a", "client_script 'nope.lua'\nclient_script 'lib.net.dll'\nshared_script 'cfg.json'\nfile 'none/*.png'")
        .file("a/lib.net.dll", "")
        .file("a/cfg.json", "");
    let d = r.discover();
    let m = messages(&d);
    assert!(has(&d, "error [a] a/fxmanifest.lua:3: file `nope.lua` does not exist"), "{m:?}");
    assert!(has(&d, "client script `lib.net.dll` is a C# assembly; SixM runs C# on the server only"), "{m:?}");
    assert!(has(&d, "`cfg.json` is not a .lua or .js file"), "{m:?}");
    assert!(d.diagnostics.iter().any(|x| x.severity == Severity::Warning && x.message.contains("matches no files")));
    assert!(d.get("a").unwrap().has_errors);
    assert_eq!(d.activation_plan().blocked[0].name, "a");
    assert!(d.activation_plan().order.is_empty());
}

#[test]
fn ui_page_must_be_in_files() {
    let r = Root::new();
    r.res("ui", "ui_page 'index.html'").file("ui/index.html", "");
    let d = r.discover();
    assert!(has(&d, "ui_page `index.html` must also be listed in `files`"), "{:?}", messages(&d));
}

#[test]
fn duplicate_names_block_every_copy() {
    let r = Root::new();
    r.res("[a]/chat", "").res("[b]/Chat", "").res("user", "dependency 'chat'");
    let d = r.discover();
    assert_eq!(d.errors().filter(|e| e.message.contains("used more than once")).count(), 2);
    let plan = d.activation_plan();
    assert!(plan.order.is_empty(), "{plan:?}");
    let user = plan.blocked.iter().find(|b| b.name == "user").unwrap();
    assert_eq!(user.reason, "dependency `chat` cannot start");
}

#[test]
fn missing_dependencies_and_cycles() {
    let r = Root::new();
    r.res("a", "dependency 'b'")
        .res("b", "dependencies { 'c' }")
        .res("c", "dependency 'a'")
        .res("self", "dependency 'self'")
        .res("needs_a", "dependency 'a'")
        .res("lonely", "dependency 'ghost'")
        .res("fine", "");
    let d = r.discover();
    let m = messages(&d);
    assert!(has(&d, "error [a] a/fxmanifest.lua: dependency cycle: a -> b -> c -> a"), "{m:?}");
    assert!(has(&d, "error [self] self/fxmanifest.lua: dependency cycle: self -> self"), "{m:?}");
    assert!(has(&d, "error [lonely] lonely/fxmanifest.lua: depends on `ghost`, which was not found"), "{m:?}");
    let plan = d.activation_plan();
    assert_eq!(plan.order, vec!["fine"]);
    let blocked: Vec<&str> = plan.blocked.iter().map(|b| b.name.as_str()).collect();
    assert_eq!(blocked, vec!["a", "b", "c", "lonely", "needs_a", "self"]);
}

#[test]
fn legacy_manifest_and_parse_errors_are_reported() {
    let r = Root::new();
    r.file("old/__resource.lua", "resource_manifest_version '44febabe-d386-4d18-afbe-5e627f4af937'")
        .file("broken/fxmanifest.lua", "fx_version 'cerulean'\ngame 'gta6'\nlocal x = = 1\n")
        .file("gta5/fxmanifest.lua", "fx_version 'cerulean'\ngame 'gta5'\n");
    let d = r.discover();
    let m = messages(&d);
    assert!(has(&d, "error [old] old/__resource.lua: uses the old `__resource.lua`"), "{m:?}");
    assert!(has(&d, "error [broken] broken/fxmanifest.lua:3: unexpected symbol near '='"), "{m:?}");
    assert!(has(&d, "error [gta5] gta5/fxmanifest.lua:2: this resource is for `gta5`"), "{m:?}");
    assert_eq!(d.activation_plan().blocked.len(), 3);
}

#[test]
fn missing_root_is_an_error() {
    let d = discover(Path::new("/definitely/not/here/sixm-resources"));
    assert!(d.diagnostics[0].message.contains("does not exist"));
    assert!(d.resources.is_empty());
}

#[test]
fn oversized_manifest_is_refused() {
    let r = Root::new();
    let big = format!("fx_version 'cerulean'\ngame 'gta6'\n-- {}\n", "x".repeat(1024 * 1024));
    r.file("big/fxmanifest.lua", &big);
    let d = r.discover();
    assert!(has(&d, "manifest is larger than"), "{:?}", messages(&d));
}

#[cfg(unix)]
#[test]
fn links_outside_are_refused() {
    use std::os::unix::fs::symlink;
    let outside = Root::new();
    outside.file("secret.lua", "").res("elsewhere", "");
    let r = Root::new();
    r.res("res", "client_script 'leak.lua'\nfiles { 'linked/*' }").file("res/linked/ok.txt", "");
    symlink(outside.0.join("secret.lua"), r.0.join("res/leak.lua")).unwrap();
    symlink(outside.0.join("secret.lua"), r.0.join("res/linked/leak.txt")).unwrap();
    symlink(outside.0.join("elsewhere"), r.0.join("elsewhere")).unwrap();
    // A link back into the root must not load a resource twice or loop.
    symlink(r.0.join("res"), r.0.join("res_again")).unwrap();
    let d = r.discover();
    let m = messages(&d);
    assert!(has(&d, "error elsewhere: links outside the resources folder"), "{m:?}");
    assert!(has(&d, "file `leak.lua` links outside the resource folder"), "{m:?}");
    assert!(has(&d, "`linked/leak.txt` (matched by `linked/*`) links outside"), "{m:?}");
    assert!(has(&d, "res_again: is a link to a folder that was already loaded"), "{m:?}");
    assert_eq!(d.resources.len(), 1);
}

#[test]
fn scripts_are_borrowed_from_other_resources() {
    let r = Root::new();
    r.res("[libs]/lib", "").file("[libs]/lib/imports.lua", "x = 1").file("[libs]/lib/dir.lua/y.txt", "");
    r.res("zeta", "shared_script '@lib/imports.lua'\nserver_scripts { '@lib/imports.lua', 'own.lua' }").file("zeta/own.lua", "y = 1");
    r.res("gone", "server_script '@nowhere/a.lua'");
    r.res("missing", "server_script '@lib/b.lua'");
    r.res("folder", "server_script '@lib/dir.lua'");
    let d = r.discover();
    let z = d.get("zeta").unwrap();
    assert!(!z.has_errors, "{:?}", messages(&d));
    assert_eq!((z.shared_scripts.as_slice(), z.server_scripts.as_slice()), (&["@lib/imports.lua".to_string()][..], &["@lib/imports.lua".to_string(), "own.lua".into()][..]));
    assert_eq!(z.read_script(&r.0, "@lib/imports.lua", 100).unwrap(), b"x = 1");
    assert_eq!(z.read_script(&r.0, "own.lua", 100).unwrap(), b"y = 1");
    assert!(z.read_script(&r.0, "@lib/fxmanifest.lua", 100).is_err() && z.read_script(&r.0, "../lib/imports.lua", 100).is_err());
    let m = messages(&d);
    for (name, why) in [("gone", "there is no resource `nowhere`"), ("missing", "`@lib/b.lua` does not exist"), ("folder", "`@lib/dir.lua` does not exist")] {
        assert!(d.get(name).unwrap().has_errors);
        assert!(m.iter().any(|l| l.contains(name) && l.contains(why)), "{m:?}");
    }
}

#[cfg(unix)]
#[test]
fn a_borrowed_script_cant_link_out_of_its_resource() {
    let r = Root::new();
    r.res("lib", "").res("user", "server_script '@lib/out.lua'").file("secret/x.lua", "");
    std::os::unix::fs::symlink(r.0.join("secret/x.lua"), r.0.join("lib/out.lua")).unwrap();
    assert!(r.discover().get("user").unwrap().has_errors);
}

/// `provide`: a resource stands in for one that isn't there, for dependencies and borrowed scripts.
#[test]
fn a_resource_stands_in_for_a_missing_one() {
    let r = Root::new();
    r.res("shop", "dependency 'mysql-async'\nserver_script '@mysql-async/lib/MySQL.lua'")
        .res("oxmysql", "provide 'mysql-async'")
        .file("oxmysql/lib/MySQL.lua", "")
        .res("zsql", "provide 'mysql-async'")
        .res("late", "dependencies { 'mysql-async', 'oxmysql' }")
        .res("self", "provide 'old-self'\ndependency 'old-self'");
    let d = r.discover();
    assert!(d.errors().next().is_none(), "{:?}", messages(&d));
    assert_eq!(d.activation_plan().order, ["oxmysql", "late", "self", "shop", "zsql"]);
    assert_eq!(d.get("late").unwrap().manifest.as_ref().unwrap().dependencies, ["oxmysql"]);
    assert_eq!(d.get("shop").unwrap().read_script(&r.0, "@mysql-async/lib/MySQL.lua", 100).unwrap(), b"");
    assert_eq!((d.provider("mysql-async"), d.provider("oxmysql")), (Some("oxmysql"), None));
    assert!(has(&d, "[zsql] zsql/fxmanifest.lua: provides `mysql-async`, but oxmysql does already"));
    // The real one is used once it is there.
    r.res("mysql-async", "").file("mysql-async/lib/MySQL.lua", "real");
    let d = r.discover();
    assert_eq!(d.get("shop").unwrap().manifest.as_ref().unwrap().dependencies, ["mysql-async"]);
    assert_eq!(d.provider("mysql-async"), None);
    assert!(has(&d, "there is a resource of that name, which is used"));
}

#[test]
fn a_manifest_that_needs_lua_is_checked_like_any_other() {
    let r = Root::new();
    r.res("made", "local n = 2\nfor i = 1, n do server_script('sv' .. i .. '.lua') end\nif n > 1 then dependency 'base' end")
        .file("made/sv1.lua", "")
        .file("made/sv2.lua", "")
        .res("base", "")
        .res("missing", "local f = 'gone'\nserver_script(f .. '.lua')")
        .res("endless", "while true do end")
        .res("nosy", "local t = os.time()");
    let d = r.discover();
    assert_eq!(d.activation_plan().order, ["base", "made"]);
    assert_eq!(d.get("made").unwrap().server_scripts, ["sv1.lua", "sv2.lua"]);
    assert!(has(&d, "missing/fxmanifest.lua:4: file `gone.lua` does not exist"), "{:?}", messages(&d));
    assert!(has(&d, "the manifest runs too long"));
    assert!(has(&d, "nosy/fxmanifest.lua:3: `os` is not available in a manifest"));
    // Checks that may run nothing refuse it.
    let offline = sixm_resources::discover_host_layout(&r.0).unwrap();
    assert!(has(&offline, "runs no Lua"), "{:?}", messages(&offline));
}
