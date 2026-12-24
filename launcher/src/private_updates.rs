//! SixM: opt-in access to private builds through the user's installed GitHub CLI.
//! The launcher never reads or stores a token. Only the numeric asset ID varies.
use crate::update::{parse_releases, Asset, Release, REPO};
use std::path::Path;
use std::process::{Command, Stdio};

fn api(resource: &str, accept: &str) -> Command {
    let mut cmd = Command::new("gh");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.args(["api", "--hostname", "github.com", "-H", accept])
        .arg(format!("repos/{REPO}/releases{resource}"))
        .env("GH_PROMPT_DISABLED", "1")
        .stdin(Stdio::null());
    cmd
}

fn run(cmd: &mut Command) -> Result<Vec<u8>, String> {
    let out = cmd
        .output()
        .map_err(|e| format!("Could not start GitHub CLI. {e}"))?;
    if !out.status.success() {
        return Err("Check GitHub CLI sign-in and access to the SixM repository.".into());
    }
    Ok(out.stdout)
}

pub fn releases() -> Result<Vec<Release>, String> {
    let json = run(&mut api(
        "?per_page=20",
        "Accept: application/vnd.github+json",
    ))?;
    parse_releases(&String::from_utf8_lossy(&json))
}

pub fn download(asset: &Asset, path: &Path) -> Result<(), String> {
    let id = asset.id.ok_or("Missing release asset ID")?;
    let mut cmd = api(&format!("/assets/{id}"), "Accept: application/octet-stream");
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let file = std::fs::File::create(path).map_err(|e| e.to_string())?;
    run(cmd.stdout(file))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{join, sixm_version::SixmVersion, update};
    use std::{env, fs};

    #[test]
    fn private_asset_uses_github_id() {
        let list = parse_releases(r#"[{"assets":[{"name":"SixM.zip","id":27}]}]"#).unwrap();
        assert_eq!(list[0].zip().unwrap().id, Some(27));
    }

    #[test]
    #[ignore = "needs a signed-in GitHub CLI with SixM access"]
    fn signed_in_release_list() {
        releases().unwrap();
    }

    fn windows_asset_name(version: &SixmVersion) -> String {
        let prefix = if version.upstream >= [0, 1, 0] && version.pre.is_empty() && version.sixm == 0 {
            "v"
        } else {
            ""
        };
        format!("SixM-{prefix}{version}.zip")
    }

    #[test]
    fn signed_in_archive_names() {
        for (tag, expected) in [
            ("v0.0.92-sixm.7", "SixM-0.0.92-sixm.7.zip"),
            ("v0.1.0", "SixM-v0.1.0.zip"),
            ("v0.2.1", "SixM-v0.2.1.zip"),
        ] {
            assert_eq!(windows_asset_name(&SixmVersion::parse(tag).unwrap()), expected);
        }
    }

    fn fetch_verified(
        list: &[Release],
        root: &Path,
        tag: &str,
        pin: &str,
    ) -> (SixmVersion, update::Unpacked) {
        let release = list
            .iter()
            .find(|r| r.tag == tag)
            .expect("tag missing from launcher list");
        let version = SixmVersion::of_release(release).expect("unrecognized version");
        let asset = release.zip().expect("no Windows archive");
        assert_eq!(asset.name, windows_asset_name(&version));
        assert!(asset.id.is_some_and(|id| id > 0) && asset.size > 0);
        let expected = pin.trim().to_ascii_lowercase();
        assert_eq!(asset.sha256.as_deref(), Some(expected.as_str()));
        let zip = root.join("download.zip");
        download(asset, &zip).unwrap();
        assert_eq!(fs::metadata(&zip).unwrap().len(), asset.size);
        assert_eq!(update::sha256_file(&zip).unwrap(), expected);
        let unpacked = update::unpack(&zip).unwrap();
        (version, unpacked)
    }

    fn launcher_bytes(package: &update::Unpacked) -> &[u8] {
        let launcher = package.verified(update::is_launcher_file).unwrap();
        assert_eq!(launcher.len(), 1);
        assert_eq!(launcher[0].0, crate::brand::LAUNCHER_EXE);
        assert!(launcher[0].1.starts_with(b"MZ"));
        launcher[0].1
    }

    fn check_mod(home: &Path, version: SixmVersion, files: &[(&str, &[u8])]) {
        for (name, bytes) in files {
            assert_eq!(
                update::sha256_file(&home.join(name)).unwrap(),
                update::sha256_bytes(bytes),
                "{name}"
            );
        }
        let mods = home.join("mods");
        let dll = join::find_dll(&mods).expect("no installed client");
        assert_eq!(SixmVersion::of_dll(Some(&dll)), version);
        assert_eq!(
            fs::read_dir(mods)
                .unwrap()
                .filter(|e| {
                    join::is_client_dll(&e.as_ref().unwrap().file_name().to_string_lossy())
                })
                .count(),
            1
        );
        for binary in [dll, home.join("server/sixm-server.exe")] {
            assert!(fs::read(binary).unwrap().starts_with(b"MZ"));
        }
    }

    // Set SIXM_TEST_TAG and SIXM_TEST_SHA256 to an independently pinned release.
    // Optionally set SIXM_TEST_NEXT_TAG and SIXM_TEST_NEXT_SHA256 to exercise mod rollback.
    // Verify launcher bytes without calling stage_launcher, which writes to real AppData.
    #[test]
    #[ignore = "downloads private SixM builds with the signed-in GitHub CLI"]
    fn signed_in_install() {
        let temp = tempfile::tempdir().unwrap();
        let home = temp.path().join("home");
        let versions = temp.path().join("versions");
        let tag = env::var("SIXM_TEST_TAG").expect("set SIXM_TEST_TAG");
        let pin = env::var("SIXM_TEST_SHA256").expect("set SIXM_TEST_SHA256");
        let list = releases().unwrap();
        let (old, first) = fetch_verified(&list, temp.path(), &tag, &pin);
        let original = first.verified(update::is_mod_file).unwrap();
        fs::create_dir(&home).unwrap();
        let exe = home.join(crate::brand::LAUNCHER_EXE);
        let launcher = launcher_bytes(&first);
        fs::write(&exe, launcher).unwrap();
        update::install_mod(&home, &original).unwrap();
        check_mod(&home, old.clone(), &original);
        assert_eq!(
            update::sha256_file(&exe).unwrap(),
            update::sha256_bytes(launcher)
        );

        let next_tag = env::var("SIXM_TEST_NEXT_TAG");
        let next_pin = env::var("SIXM_TEST_NEXT_SHA256");
        if next_tag == Err(env::VarError::NotPresent) && next_pin == Err(env::VarError::NotPresent)
        {
            return;
        }
        let (new, second) = fetch_verified(
            &list,
            temp.path(),
            &next_tag.expect("set SIXM_TEST_NEXT_TAG"),
            &next_pin.expect("set SIXM_TEST_NEXT_SHA256"),
        );
        assert!(new > old, "expected a newer release");
        launcher_bytes(&second);
        let upgrade = second.verified(update::is_mod_file).unwrap();
        let config = home.join("server/sixm-server.toml");
        fs::write(&config, "port = 7788").unwrap();
        update::back_up(
            &home,
            &versions,
            "mod",
            &old.to_string(),
            &update::is_mod_file,
        )
        .unwrap();
        update::install_mod(&home, &upgrade).unwrap();
        check_mod(&home, new.clone(), &upgrade);
        assert_eq!(fs::read_to_string(&config).unwrap(), "port = 7788");
        fs::write(&config, "port = 7789").unwrap();
        let keep = update::kept(&versions, "mod").pop().unwrap();
        assert_eq!(keep.version, old.to_string());
        update::roll_back_mod(&home, &versions, &new.to_string(), &keep).unwrap();
        check_mod(&home, old, &original);
        assert_eq!(fs::read_to_string(&config).unwrap(), "port = 7789");
        assert_eq!(
            update::sha256_file(&exe).unwrap(),
            update::sha256_bytes(launcher)
        );
    }
}
