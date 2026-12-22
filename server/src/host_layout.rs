//! Static, offline checks for one explicitly selected dedicated host layout.

use std::{ffi::OsString, path::Path, process::ExitCode};

pub fn run(args: &[OsString]) -> ExitCode {
    const USAGE: &str = "usage: sixm-server --check-host-layout CONFIG WORKDIR (no other options)";
    let [flag, config, root] = args else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    if flag != "--check-host-layout"
        || [config, root].iter().any(|p| p.is_empty() || p.to_str().is_some_and(|s| s.starts_with("--")))
    {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    match check(Path::new(config), Path::new(root)) {
        Ok(true) => println!("static host layout and required resource declarations passed; startup not tested"),
        Ok(false) => println!("static host layout passed; no required resource selected; startup not tested"),
        Err(reason) => {
            eprintln!("{reason}");
            return ExitCode::from(1);
        }
    }
    ExitCode::SUCCESS
}

#[cfg(not(unix))]
fn check(_: &Path, _: &Path) -> Result<bool, &'static str> {
    Err("offline host layout checks are unavailable on this platform")
}

#[cfg(unix)]
fn check(config: &Path, root: &Path) -> Result<bool, &'static str> {
    use std::{fs::{self, File, OpenOptions}, io::Read, os::unix::fs::{MetadataExt, OpenOptionsExt}, path::{Component, PathBuf}};
    use revived_server::Config;
    use sixm_resources::{discover_host_layout, files::clean_path, LayoutScanError};

    fn plain(path: &Path) -> Result<PathBuf, &'static str> {
        let full = if path.is_absolute() { path.to_path_buf() } else {
            std::env::current_dir().map_err(|_| "offline layout could not resolve the current directory")?.join(path)
        };
        if full.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err("offline layout does not support parent path components");
        }
        let mut prefix = PathBuf::new();
        for part in full.components() {
            prefix.push(part);
            let meta = match fs::symlink_metadata(&prefix) {
                Ok(meta) => meta,
                Err(_) => return Err("a required offline layout path does not exist or cannot be inspected"),
            };
            if meta.file_type().is_symlink() {
                return Err("offline layout does not support symbolic links");
            }
        }
        Ok(full)
    }

    fn read_only_file(path: &Path) -> Result<File, &'static str> {
        let before = fs::symlink_metadata(path).map_err(|_| "offline layout source could not be inspected")?;
        if !before.is_file() || before.nlink() != 1 {
            return Err("offline layout requires single-link regular files");
        }
        let file = OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path).map_err(|_| "offline layout source is not readable")?;
        let post = file.metadata().map_err(|_| "offline layout source could not be inspected")?;
        if !post.is_file() || post.nlink() != 1 || (post.dev(), post.ino()) != (before.dev(), before.ino()) {
            return Err("offline layout source changed or is not a single-link regular file");
        }
        Ok(file)
    }

    fn contained(root: &Path, value: &str, missing: &'static str) -> Result<PathBuf, &'static str> {
        let clean = clean_path(value).map_err(|_| "offline layout only supports plain relative config references inside WORKDIR")?;
        if clean != value || Path::new(&clean).components().count() > 16 {
            return Err("offline layout only supports plain relative config references inside WORKDIR");
        }
        let path = root.join(clean);
        match plain(&path) {
            Err("a required offline layout path does not exist or cannot be inspected") => Err(missing),
            result => result,
        }
    }

    let root = plain(root)?;
    if !fs::metadata(&root).is_ok_and(|m| m.is_dir()) {
        return Err("WORKDIR must be an existing plain directory");
    }
    let mut text = Vec::new();
    const CONFIG_LIMIT: u64 = 64 * 1024;
    let file = read_only_file(&plain(config)?)?;
    if file.metadata().map_err(|_| "configuration file could not be inspected")?.len() > CONFIG_LIMIT {
        return Err("configuration file exceeds 64 KiB");
    }
    file.take(CONFIG_LIMIT + 1).read_to_end(&mut text).map_err(|_| "configuration file could not be read")?;
    if text.len() as u64 > CONFIG_LIMIT { return Err("configuration file exceeds 64 KiB"); }
    let text = std::str::from_utf8(&text).map_err(|_| "configuration file is not UTF-8")?;
    let cfg = Config::parse(text).map_err(|_| "configuration file did not pass static checks; use --check-config for a line number")?;
    let required = cfg.required_names().next().is_some();
    let singular = cfg.required_resources.is_empty();
    if required && (cfg.server_cfg.is_empty() || cfg.resources.is_empty()) {
        return Err(if singular {
            "required_resource cannot start with server_cfg or resources disabled"
        } else {
            "required_resources cannot start with server_cfg or resources disabled"
        });
    }
    if !cfg.server_cfg.is_empty() {
        let recipe = contained(&root, &cfg.server_cfg, "declared server_cfg was not found inside WORKDIR")?;
        // Check that it can be opened, but never read or parse commands.
        read_only_file(&recipe)?;
    }
    if !cfg.resources.is_empty() {
        let resources = contained(&root, &cfg.resources, "declared resources folder was not found inside WORKDIR")?;
        if !fs::metadata(&resources).is_ok_and(|m| m.is_dir()) {
            return Err("declared resources path is not a directory inside WORKDIR");
        }
        if required {
            let found = discover_host_layout(&resources).map_err(|e| match e {
                LayoutScanError::Budget => "offline resource discovery exceeded a layout scan budget",
                LayoutScanError::Unsupported => "offline resource discovery does not support links or manifest globs",
                LayoutScanError::Unreadable => "offline resource discovery could not inspect the complete layout",
            })?;
            let plan = found.activation_plan();
            for required_name in cfg.required_names() {
                if plan.order.iter().any(|name| name == required_name) {
                    continue;
                }
                return Err(match (singular, found.get(required_name).is_some()) {
                    (true, true) => "required_resource is blocked by manifest or dependency declarations",
                    (true, false) => "required_resource was not found in the declared resources folder",
                    (false, true) => "a required resource is blocked by manifest or dependency declarations",
                    (false, false) => "a required resource was not found in the declared resources folder",
                });
            }
        }
    }
    Ok(required)
}
