//! The generated files are up to date, and the native data keeps its rules.

use sixm_natives::{database, declared, fivem, lua, parity};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn check(path: &str, want: &str) {
    let file = root().join(path);
    if std::env::var_os("SIXM_UPDATE_GENERATED").is_some() {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, want).unwrap();
    }
    let have = std::fs::read_to_string(&file).unwrap_or_default().replace("\r\n", "\n");
    assert!(have == want.replace("\r\n", "\n"), "{path} is out of date: run SIXM_UPDATE_GENERATED=1 cargo test -p sixm-natives");
}

fn client_calls() -> Vec<parity::Call> {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<parity::Call>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                walk(&p, base, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let name = p.strip_prefix(base).unwrap().to_string_lossy().replace('\\', "/");
                out.extend(parity::calls(&name, &std::fs::read_to_string(&p).unwrap()));
            }
        }
    }
    let src = root().join("client/src");
    let mut out = Vec::new();
    walk(&src, &src, &mut out);
    out.sort();
    out
}

#[test]
fn lua_typings_are_up_to_date() {
    for side in &lua::SIDES {
        check(&format!("crates/sixm-lua-core/types/{}.lua", side.name), &lua::generate(side));
    }
}

#[test]
fn the_parity_list_is_up_to_date() {
    let calls = client_calls();
    assert!(calls.len() > 100, "{}", calls.len());
    check("docs/sixm/natives.md", &parity::generate(&database(), &fivem(), &calls));
}

#[test]
fn natives_have_one_name_and_no_address() {
    let db = database();
    assert!(db.attribution.contains("CC BY 4.0"));
    let (mut ids, mut names) = (BTreeSet::new(), BTreeSet::new());
    for n in &db.natives {
        assert_eq!(n.id, format!("0x{:016X}", n.hash()), "{}", n.name);
        assert!(ids.insert(n.hash()), "{} is there twice", n.id);
        assert!(names.insert(sixm_natives::plain(&n.name)), "{} is there twice", n.name);
    }
    // Addresses belong to one build of the game: the data must not carry any.
    assert!(!include_str!("../data/gta6-natives.json").contains("rva"));
}

#[test]
fn functions_that_are_off_exist() {
    let client: BTreeSet<String> = declared(sixm_natives::CLIENT);
    for f in parity::OFF.iter().flat_map(|o| o.functions) {
        assert!(client.contains(*f), "{f} is not a client function");
    }
}
