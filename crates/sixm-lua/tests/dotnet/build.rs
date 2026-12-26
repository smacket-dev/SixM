//! Building the .NET host and a C# resource for tests. Shared with the server's session tests.

use std::path::{Path, PathBuf};
use std::process::Command;

/// Builds the host and `project` (a folder in `repo`) under `target/<name>`: the host's dll and the project's output
/// folder, or `None` without the .NET 10 SDK. Points the C# runtime at that host.
pub fn build(repo: &Path, project: &str, name: &str) -> Option<(PathBuf, PathBuf)> {
    let dotnet = std::env::var_os("SIXM_DOTNET").map(PathBuf::from).unwrap_or_else(|| "dotnet".into());
    let have = Command::new(&dotnet).arg("--list-sdks").output().ok().filter(|o| o.status.success());
    if have.as_ref().is_none_or(|o| !String::from_utf8_lossy(&o.stdout).lines().any(|l| l.starts_with("10."))) {
        assert!(std::env::var_os("SIXM_REQUIRE_DOTNET").is_none(), "SIXM_REQUIRE_DOTNET is set but no .NET 10 SDK was found");
        eprintln!("skipping C# tests: no .NET 10 SDK (dotnet --list-sdks)");
        return None;
    }
    let out = repo.join("target").join(name);
    let build = |project: &str, to: &str| {
        let o = Command::new(&dotnet)
            .args(["build", "-c", "Release", "--nologo", "-v", "q", "-o"])
            .arg(out.join(to))
            .arg(repo.join(project))
            .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
            .env("DOTNET_NOLOGO", "1")
            .output()
            .expect("dotnet build");
        assert!(o.status.success(), "dotnet build {project}:\n{}{}", String::from_utf8_lossy(&o.stdout), String::from_utf8_lossy(&o.stderr));
    };
    build("dotnet/SixM.DotNetHost", "host");
    build(project, "fixture");
    let host = out.join("host").join(sixm_dotnet::HOST_DLL);
    // The runtime finds its host and the dotnet executable through these.
    std::env::set_var("SIXM_DOTNET_HOST", &host);
    std::env::set_var("SIXM_DOTNET", &dotnet);
    Some((host, out.join("fixture")))
}
