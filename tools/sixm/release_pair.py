"""Resolve a release request, then check both platforms against that exact label."""
import hashlib
import os
from pathlib import Path
import re
import sys
import tomllib
import zipfile


def plan(request, workspace, publish):
    fields = workspace.split(".")
    if (len(fields) != 3 or not all(re.fullmatch(r"0|[1-9][0-9]{0,4}", s) for s in fields)
            or max(map(int, fields)) > 65535):
        raise ValueError("Expected a canonical X.Y.Z workspace version with u16 components")
    if fields[:2] == ["0", "0"]:
        if not re.fullmatch(r"[1-9][0-9]{0,4}", request) or int(request) > 65535:
            raise ValueError("Legacy workspaces require a revision from 1 to 65535")
        return dict(revision=request, stable="", label=f"{workspace}-sixm.{request}")
    if request != workspace:
        raise ValueError("Stable candidate must match the workspace version")
    if publish:
        raise ValueError("Stable publication awaits signed-in migration and rollback verification")
    return dict(revision="", stable=request, label=f"v{request}")


def verify(folder, label):
    version = label.removeprefix("v")
    windows = f"SixM-{label}"
    linux = f"{windows}-linux-x86_64"
    notes = f"{windows}-release-notes.md"
    expected = {windows + ".zip", linux + ".zip", notes}
    if {p.name for p in folder.iterdir()} != expected:
        raise ValueError("Expected exactly two matching archives and Windows notes")
    digests = {}
    for stem in (windows, linux):
        path = folder / (stem + ".zip")
        with zipfile.ZipFile(path) as z:
            key = f"{stem}/server/BUILD.txt"
            if z.namelist().count(key) != 1 or z.getinfo(key).file_size > 64:
                raise ValueError(f"Invalid version entry in {path.name}")
            if z.read(key) != (version + "\n").encode("ascii"):
                raise ValueError(f"Server version mismatch in {path.name}")
        with path.open("rb") as f:
            digests[path.name] = hashlib.file_digest(f, "sha256").hexdigest()
    lines = (folder / notes).read_text(encoding="utf-8-sig").splitlines()
    if not lines or not lines[0].startswith(f"SixM {version} - Launcher "):
        raise ValueError("Unexpected Windows release title")
    if [s for s in lines if s.startswith("SHA-256 of the zip:")] != [
            f"SHA-256 of the zip: `{digests[windows + '.zip']}`"]:
        raise ValueError("Windows release digest mismatch")
    return digests


if __name__ == "__main__":
    if len(sys.argv) == 1:
        with open("Cargo.toml", "rb") as f:
            workspace = tomllib.load(f)["workspace"]["package"]["version"]
        for key, value in plan(os.environ["REQUEST"], workspace, os.environ["PUBLISH"] != "false").items():
            print(f"{key}={value}")
    else:
        for name, digest in verify(Path(sys.argv[1]), sys.argv[2]).items():
            print(f"- `{name}` SHA-256 `{digest}`")
