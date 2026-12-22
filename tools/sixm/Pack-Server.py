#!/usr/bin/env python3
"""Pack a built Linux server as a SixM update archive (docs/sixm/updates.md).

    cargo build --release --locked -p revived-server -p sixm-directory -p sixm-relay
    python3 tools/sixm/Pack-Server.py --revision 3 --out out

writes out/server/ and out/SixM-<version>-sixm.<revision>-linux-<arch>.zip (here sixm.3) with the same server/ folder. Sign it with
`sixm-server --sign-update`. The Windows archive comes from Build-Release.ps1.
"""
import argparse
import platform
import re
import shutil
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--bin", type=Path, default=ROOT / "target/release", help="folder with the built programs")
    ap.add_argument("--revision", type=int, help="the N of -sixm.N, 1 or more; without it only the server/ folder is made, no archive")
    ap.add_argument("--out", type=Path, required=True)
    ap.add_argument("--dotnet", type=Path, help="published SixM.DotNetHost folder, for C# resources")
    a = ap.parse_args()
    if a.revision is not None and not 1 <= a.revision <= 65535:
        ap.error("--revision must be 1 to 65535")
    if not sys.platform.startswith("linux"):
        ap.error("this packs Linux servers; use Build-Release.ps1 on Windows")
    core = re.search(r'^\[workspace\.package\]\s*^version\s*=\s*"([^"]+)"', (ROOT / "Cargo.toml").read_text(), re.M)
    if not core:
        ap.error("no workspace version in Cargo.toml")
    version = core[1] + (f"-sixm.{a.revision}" if a.revision else "")
    name = f"SixM-{version}-linux-{platform.machine()}"
    server, archive = a.out / "server", a.out / f"{name}.zip"
    if server.exists() or archive.exists():
        ap.error("the output already exists; choose a new folder")
    server.mkdir(parents=True)
    for built, shipped in (("revived-server", "sixm-server"), ("sixm-directory", "sixm-directory"),
                           ("sixm-relay", "sixm-relay")):
        shutil.copyfile(a.bin / built, server / shipped)
        (server / shipped).chmod(0o755)
    for f in ("LICENSE", "LEGAL.md", "tools/sixm/sixm-server.example.toml"):
        shutil.copyfile(ROOT / f, server / Path(f).name)
    # Editor typings for script authors (docs/sixm/scripting.md#editor-typings).
    shutil.copytree(ROOT / "crates/sixm-lua-core/types", server / "types/lua")
    shutil.copytree(ROOT / "crates/sixm-js/types", server / "types/js")
    if a.dotnet:
        shutil.copytree(a.dotnet, server / "dotnet", ignore=shutil.ignore_patterns("*.pdb"))
    (server / "BUILD.txt").write_text(version + "\n")
    if not a.revision:
        print(server)
        return 0
    with zipfile.ZipFile(archive, "x", zipfile.ZIP_DEFLATED) as z:
        for p in sorted(server.rglob("*")):
            if p.is_file():
                z.write(p, f"{name}/server/{p.relative_to(server).as_posix()}")
    print(archive)
    return 0


if __name__ == "__main__":
    sys.exit(main())
