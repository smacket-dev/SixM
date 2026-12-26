# Public Windows update drill, 2026-12-24

The Windows GNU launcher test built from main `532bf716` plus the accompanying
test and staging changes passed in 112.05 seconds. It used the launcher's
public release list and curl download path. Each ZIP's length, GitHub digest
and downloaded SHA-256 matched. The test pins these Windows archives.

| Release | Launcher | Windows ZIP SHA-256 |
| --- | --- | --- |
| [sixm.5](https://github.com/smacket-dev/SixM/releases/tag/v0.0.92-sixm.5) | 3.0.7 | `10010bd81749e193488b5e52f2ce191b50168fd579d0eeca7bd71a78cfea3305` |
| [sixm.6](https://github.com/smacket-dev/SixM/releases/tag/v0.0.92-sixm.6) | 3.0.8 | `a8fcf0c7d4cebbe022dd996934498d2926e00a5cc45b7d210d266effabab8fa9` |

In a temporary directory the updater installed sixm.5, upgraded to sixm.6,
rolled back to sixm.5 and restored sixm.6 from the backup made during rollback.
Each step verified the mod files against the package and found exactly one
client DLL with the expected version. A custom server port survived the
upgrade. A subsequent edit survived both rollback and undo.

The launcher test saved 3.0.7, staged 3.0.8, saved that version and staged the
original again. It checked the restored and retained executable hashes. The
test moved files itself in a scratch directory. It did not run the restart
script or downloaded programs, sign in to GitHub CLI, or test a clean PC.
The signed-in migration check remains open.

```powershell
cargo test --locked --manifest-path launcher/Cargo.toml --lib private_updates::tests::public_release_rollback -- --ignored --exact
```
