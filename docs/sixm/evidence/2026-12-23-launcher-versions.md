# Windows launcher version migration

Source archive commit `3d7d717c7307978d03abe1fa357c3c1200523fdf` with local launcher changes. The workspace and launcher versions remain 0.0.92 and 3.0.8.

On Windows x64 with Rust 1.100.1 GNU, LLVM-MinGW tools on PATH and the bundled Rust LLD linker, the launcher library passed 87 tests with five opt-in tests ignored. The binary and documentation targets had no tests. With the default GNU linker the test executable exited before listing tests with status 0xc0000005. The LLD run passed twice.

```powershell
$env:RUSTFLAGS = '-C link-self-contained=yes -C linker-flavor=ld.lld -C linker=rust-lld'
cargo test --manifest-path launcher/Cargo.toml --locked --offline
```

Coverage includes numeric legacy revisions, numeric prereleases, release-channel selection, mixed client folders, independent launcher notes and a temporary RC-to-stable installation followed by rollback with legacy settings preserved. The rollback test uses fixture bytes.

The separate opt-in test `update::tests::release_zip_installs` passed with the locally available SixM-0.0.92-sixm.7.zip, SHA-256 `CBF0525C69FCB6016827CE5256066E344DB46B6E5FFF07E0B4BD922230CC8E35`. It verified the archive manifest and installed mod files in a temporary directory. The digest identifies the local file. Its provenance was not independently verified.

The signed-in release list and installation tests, paired release ZIP test and real log fixture remain outstanding. Gate 14 remains open pending a signed-in update and rollback with two real releases.
