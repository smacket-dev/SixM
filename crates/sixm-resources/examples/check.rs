//! Checks a resources folder and prints problems and the start order.
//!
//! cargo run -p sixm-resources --example check -- path/to/resources
//!
//! Folder mode exits 1 on discovery errors. `--target <name>` checks one activation plan entry.

use sixm_resources::{discover_host_layout, LayoutScanError};
use std::{collections::BTreeSet, ffi::OsStr, path::{Path, PathBuf}};

const ENTRYPOINTS: &str = "--check-server-entrypoints";
const DEPENDENCY_VERSION: &str = "--expect-dependency-version";

fn is_check_option(value: &OsStr) -> bool {
    value == OsStr::new(ENTRYPOINTS) || value == OsStr::new(DEPENDENCY_VERSION)
}

fn usage() -> ! {
    eprintln!("usage: check <resources-folder> --target <name> [--check-server-entrypoints | --expect-dependency-version <dependency> <label>]");
    std::process::exit(2);
}

fn count_server_overlaps(root: &Path, target: &str) -> Result<usize, &'static str> {
    let found = discover_host_layout(root).map_err(|error| match error {
        LayoutScanError::Budget => "offline entrypoint layout exceeded a scan budget",
        LayoutScanError::Unsupported => "offline entrypoint layout is unsupported (use literal paths without links)",
        LayoutScanError::Unreadable => "offline entrypoint layout could not be inspected",
    })?;
    let resource = found.get(target).ok_or("selected target was not found")?;
    if !found.activation_plan().order.iter().any(|name| name == target) {
        return Err("selected target is blocked by its manifest or dependencies");
    }

    // Discover deduplicates within each role. The server subsequently runs
    // both role lists in the same resource, so check only their intersection.
    let shared: BTreeSet<&str> = resource.shared_scripts.iter().map(String::as_str).collect();
    Ok(resource.server_scripts.iter().filter(|path| shared.contains(path.as_str())).count())
}

fn valid_version_label(label: &str) -> bool {
    let Some((first, tail)) = label.as_bytes().split_first() else { return false };
    label.len() <= 64 && first.is_ascii_alphanumeric()
        && tail.iter().all(|byte| byte.is_ascii_alphanumeric() || matches!(*byte, b'.' | b'_' | b'-' | b'+'))
}

fn check_dependency_version(root: &Path, target: &str, dependency: &str, label: &str) -> Result<(), &'static str> {
    let found = discover_host_layout(root).map_err(|error| match error {
        LayoutScanError::Budget => "offline version layout exceeded a scan budget",
        LayoutScanError::Unsupported => "offline version layout is unsupported (use literal paths without links)",
        LayoutScanError::Unreadable => "offline version layout could not be inspected",
    })?;
    let resource = found.get(target).ok_or("selected target was not found")?;
    let manifest = resource.manifest.as_ref().filter(|_| !resource.has_errors)
        .ok_or("selected target is blocked by its manifest or dependencies")?;
    if !manifest.dependencies.iter().any(|name| name == dependency) {
        return Err("requested resource is not a direct declared dependency of the selected target");
    }
    let direct = found.get(dependency).ok_or("declared direct dependency was not found")?;
    let plan = found.activation_plan();
    if !plan.order.iter().any(|name| name == dependency) {
        return Err("declared direct dependency is blocked");
    }
    if !plan.order.iter().any(|name| name == target) {
        return Err("selected target is blocked by its manifest or dependencies");
    }
    let recorded = direct.manifest.as_ref().and_then(|m| m.version.as_deref())
        .filter(|label| !label.is_empty()).ok_or("declared direct dependency has no version label")?;
    if recorded != label {
        return Err("declared direct dependency version label does not match");
    }
    Ok(())
}

fn main() {
    let mut args = std::env::args_os().skip(1);
    let root = args.next().map(PathBuf::from).unwrap_or_else(|| PathBuf::from("resources"));
    let option = args.next();
    if is_check_option(root.as_os_str()) {
        usage();
    }
    let target = if option.as_deref() == Some(OsStr::new("--target")) {
        let name = args.next().and_then(|name| name.into_string().ok())
            .filter(|name| !name.is_empty() && !is_check_option(OsStr::new(name))).unwrap_or_else(|| usage());
        match args.next().as_deref() {
            None => {}
            Some(flag) if flag == OsStr::new(ENTRYPOINTS) && args.next().is_none() => {
                match count_server_overlaps(&root, &name) {
                    Ok(0) => println!("no shared/server entrypoint overlaps in the selected target (static only)"),
                    Ok(count) => {
                        eprintln!("selected target has {count} shared/server entrypoint overlap(s); declare each path in only one role");
                        std::process::exit(1);
                    }
                    Err(message) => {
                        eprintln!("{message}");
                        std::process::exit(1);
                    }
                }
                return;
            }
            Some(flag) if flag == OsStr::new(DEPENDENCY_VERSION) => {
                let dependency = args.next().and_then(|v| v.into_string().ok())
                    .filter(|v| !v.is_empty() && v.len() <= 64
                        && !v.chars().any(char::is_control) && !is_check_option(OsStr::new(v)))
                    .unwrap_or_else(|| usage());
                let label = args.next().and_then(|v| v.into_string().ok())
                    .filter(|v| valid_version_label(v)).unwrap_or_else(|| usage());
                if args.next().is_some() {
                    usage();
                }
                match check_dependency_version(&root, &name, &dependency, &label) {
                    Ok(()) => println!("declared direct dependency version label matches (metadata only)"),
                    Err(message) => {
                        eprintln!("{message}");
                        std::process::exit(1);
                    }
                }
                return;
            }
            _ => usage(),
        }
        Some(name)
    } else {
        if option.as_deref().is_some_and(is_check_option) || args.any(|arg| is_check_option(&arg))
        {
            usage();
        }
        None
    };
    let found = sixm_resources::discover(&root);
    for d in &found.diagnostics {
        println!("{d}");
    }
    let plan = found.activation_plan();
    println!("{} resource(s) found, {} can start", found.resources.len(), plan.order.len());
    for (i, name) in plan.order.iter().enumerate() {
        println!("  {:>3}. {name}", i + 1);
    }
    for b in &plan.blocked {
        println!("  blocked {}: {}", b.name, b.reason);
    }
    if let Some(name) = target {
        if plan.order.iter().any(|eligible| eligible == &name) {
            println!("target {name:?} is in the activation plan (manifest discovery only)");
            return;
        }
        if let Some(blocked) = plan.blocked.iter().find(|blocked| blocked.name == name) {
            println!("target {name:?} cannot start: {}", blocked.reason);
        } else {
            println!("target {name:?} is not in the activation plan");
        }
        std::process::exit(1);
    }
    if found.errors().next().is_some() {
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, sync::atomic::{AtomicU64, Ordering}};

    struct Scratch(PathBuf);
    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            for _ in 0..64 {
                let n = NEXT.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir().join(format!("sixm-entrypoint-check-{}-{n}", std::process::id()));
                match fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(e) => panic!("could not create owned fixture directory: {e}"),
                }
            }
            panic!("could not reserve an owned fixture directory");
        }

        fn resource(&self, name: &str, manifest: &str) -> PathBuf {
            let resource = self.0.join(name);
            fs::create_dir_all(&resource).unwrap();
            fs::write(resource.join("fxmanifest.lua"), format!("fx_version 'cerulean'\ngame 'gta6'\n{manifest}")).unwrap();
            fs::write(resource.join("entry.lua"), b"\xff inert bytes").unwrap();
            resource
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn checks_only_resolved_overlap_in_the_selected_resource() {
        let root = Scratch::new();
        root.resource("decoy", "shared_script 'entry.lua'\nserver_script 'entry.lua'\n");
        let target = root.resource("selected", "shared_script './entry.lua'\nserver_script 'entry.lua'\n");
        let ordinary = sixm_resources::discover(&root.0);
        assert!(ordinary.activation_plan().order.iter().any(|name| name == "selected"));
        assert_eq!(count_server_overlaps(&root.0, "selected"), Ok(1));
        assert_eq!(count_server_overlaps(&root.0, "Selected"), Err("selected target was not found"));

        root.resource("selected", "shared_scripts { 'entry.lua', './entry.lua' }\nclient_script 'entry.lua'\n");
        assert_eq!(count_server_overlaps(&root.0, "selected"), Ok(0));
        assert_eq!(count_server_overlaps(&root.0, "decoy"), Ok(1));
        assert_eq!(fs::read(target.join("entry.lua")).unwrap(), b"\xff inert bytes");
    }

    #[test]
    fn blocked_and_unsupported_layouts_do_not_get_a_partial_pass() {
        let root = Scratch::new();
        root.resource("selected", "server_script 'entry.lua'\ndependency 'missing'\n");
        assert_eq!(count_server_overlaps(&root.0, "selected"),
            Err("selected target is blocked by its manifest or dependencies"));
        root.resource("selected", "server_script 'entry.lua'\n");
        root.resource("other", "server_script '*.lua'\n");
        assert!(sixm_resources::discover(&root.0).activation_plan().order.iter().any(|name| name == "other"));
        assert_eq!(count_server_overlaps(&root.0, "selected"),
            Err("offline entrypoint layout is unsupported (use literal paths without links)"));
    }

    #[test]
    fn checks_exact_metadata_of_the_declared_direct_dependency() {
        let root = Scratch::new();
        root.resource("fixture", "dependency 'needed'\n");
        root.resource("needed", "version '1.0'\ndependency 'transitive'\n");
        root.resource("transitive", "version 'V2.0+Local'\n");
        root.resource("decoy", "version 'V2.0+Local'\n");
        assert!(sixm_resources::discover(&root.0).activation_plan().order.iter().any(|name| name == "fixture"));
        assert_eq!(check_dependency_version(&root.0, "fixture", "needed", "V2.0+Local"),
            Err("declared direct dependency version label does not match"));
        for name in ["transitive", "decoy", "Needed"] {
            assert_eq!(check_dependency_version(&root.0, "fixture", name, "V2.0+Local"),
                Err("requested resource is not a direct declared dependency of the selected target"));
        }

        let needed = root.resource("needed", "version 'V2.0+Local'\n");
        assert_eq!(check_dependency_version(&root.0, "fixture", "needed", "v2.0+Local"),
            Err("declared direct dependency version label does not match"));
        assert_eq!(check_dependency_version(&root.0, "fixture", "needed", "V2.0+Local"), Ok(()));
        assert_eq!(fs::read(needed.join("entry.lua")).unwrap(), b"\xff inert bytes");
        root.resource("needed", "");
        assert_eq!(check_dependency_version(&root.0, "fixture", "needed", "V2.0+Local"),
            Err("declared direct dependency has no version label"));
        root.resource("needed", "dependency 'missing'\n");
        assert_eq!(check_dependency_version(&root.0, "fixture", "needed", "V2.0+Local"),
            Err("declared direct dependency is blocked"));
        root.resource("fixture", "dependency 'missing'\n");
        assert_eq!(check_dependency_version(&root.0, "fixture", "missing", "V2.0+Local"),
            Err("declared direct dependency was not found"));
    }

    #[test]
    fn version_label_arguments_are_bounded_literals() {
        assert!(valid_version_label("V2.0+Local-01"));
        assert!(valid_version_label(&"x".repeat(64)));
        for label in ["", ">=2", " 2", "2.*", "v2, v3", "é", &"a".repeat(65)] {
            assert!(!valid_version_label(label), "accepted {label:?}");
        }
    }
}
