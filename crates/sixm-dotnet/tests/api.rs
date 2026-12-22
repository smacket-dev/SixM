//! The generated C# natives match the JavaScript typings.

#[test]
fn generated_api_is_up_to_date() {
    let path = sixm_dotnet::managed_source_dir().join("SixM.Core/Native/API.g.cs");
    let want = sixm_dotnet::api::generate(&sixm_dotnet::api::server_typings());
    if std::env::var_os("SIXM_UPDATE_GENERATED").is_some() {
        std::fs::write(&path, &want).unwrap();
    }
    let have = std::fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n");
    assert!(have == want, "{} is out of date: run SIXM_UPDATE_GENERATED=1 cargo test -p sixm-dotnet --test api", path.display());
}
