#!/usr/bin/env python3
"""Bridge a generated Lua resource to a separate private Linux loopback host."""

import argparse
import hashlib
import os
from pathlib import Path
import queue
import re
import stat
import subprocess
import sys
import tempfile
import threading
import time
import tomllib

ROOT = Path(__file__).resolve().parents[2]
NAME = "starter_handoff"
MARKER = "SIXM_STARTER_HANDOFF_OK"
DECLARED = {"fxmanifest.lua", "server.lua"}
SAFE_SAMPLE = {
    "bind": "127.0.0.1", "port": 0, "name": "SixM headless staging", "password": "",
    "max_players": 16, "ambient": False, "scoped_sync": False, "record": "",
    "perf_every": 0, "assets": False, "lobby": "local", "directory": "",
    "health_port": 0, "http_handlers": False, "dashboard_port": 0,
    "resources": "", "required_resource": "", "server_cfg": "",
}


def require(condition, reason):
    if not condition:
        raise RuntimeError(reason)


def run(cwd, *argv, expected=0):
    result = subprocess.run(argv, cwd=cwd, capture_output=True, text=True, timeout=20, check=False)
    require(result.returncode == expected, f"{Path(argv[0]).name}: expected exit {expected}, got {result.returncode}: {result.stderr}")
    return result.stdout, result.stderr


def digest(path):
    with path.open("rb") as data:
        return hashlib.file_digest(data, "sha256").hexdigest()


def image(path):
    m = path.lstat()
    require(stat.S_ISREG(m.st_mode) and m.st_nlink == 1 and m.st_size <= 65536, "owned fixture file is not bounded and plain")
    return path.read_bytes(), stat.S_IMODE(m.st_mode)


def private_write(path, data):
    with os.fdopen(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "wb") as out:
        out.write(data)


def start_host(host):
    child = subprocess.Popen(
        [host / "sixm-server", "--config", "starter-host.toml"], cwd=host,
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        text=True, encoding="utf-8", errors="replace",
    )
    lines = queue.Queue()

    def collect():
        with child.stdout as out:
            for line in out:
                lines.put(line.rstrip())
        lines.put(None)

    def wait_for(needle):
        deadline = time.monotonic() + 8
        while True:
            try:
                line = lines.get(timeout=max(0, deadline - time.monotonic()))
            except queue.Empty:
                raise RuntimeError(f"owned host did not report {needle!r}") from None
            require(line is not None, "owned host exited unexpectedly")
            if needle in line:
                return line
            require(time.monotonic() < deadline, "owned host did not report expected output")

    try:
        threading.Thread(target=collect, daemon=True).start()
        wait_for(f"started {NAME}")
        ready = wait_for("listening on udp 127.0.0.1:")
        require(re.search(r"listening on udp 127\.0\.0\.1:[1-9][0-9]* ", ready) is not None,
                "owned host did not report an ephemeral IPv4 loopback port")
        child.stdin.write(f"{NAME}_hello\n")
        child.stdin.flush()
        output = wait_for(f"[{NAME}] {MARKER}")
        require(output.endswith(f"[{NAME}] {MARKER}"), "unexpected trusted command output")
        child.stdin.write("quit\n")
        child.stdin.flush()
        require(child.wait(timeout=6) == 0, "owned staged server did not quit cleanly")
        print(f"fresh staged server: {MARKER}, clean exit 0")
    finally:
        if child.poll() is None:
            child.kill()
            child.wait(timeout=3)
        child.stdin.close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("starter", "check", "lua-check", "resource-handoff", "server", "bot"):
        parser.add_argument("--" + flag, type=lambda p: Path(p).absolute(), required=True)
    parser.add_argument("--source-commit", required=True)
    args = parser.parse_args()
    if sys.platform != "linux" or not re.fullmatch(r"[0-9a-f]{40}", args.source_commit):
        parser.error("requires Linux and the exact lowercase trusted source commit")
    for executable in (args.starter, args.check, args.lua_check, args.resource_handoff, args.server, args.bot):
        require(stat.S_ISREG(executable.lstat().st_mode), "use explicit trusted regular binaries from the same exact checkout")

    with tempfile.TemporaryDirectory(prefix="sixm-owned-starter-handoff-") as tmp:
        work = Path(tmp).resolve()
        author, host = work / "author", work / "fresh-host"
        root = author / "resources"
        root.mkdir(parents=True)
        run(author, args.starter, root, NAME, "lua")
        source = root / NAME
        require({p.name for p in source.iterdir()} == DECLARED, "unexpected generated resource files")
        entry = source / "server.lua"
        original, original_mode = image(entry)
        require(original.count(b"starter version-one") == 1, "generated Lua starter marker differs")
        manifest = image(source / "fxmanifest.lua")

        unlisted = source / "unlisted.txt"
        private_write(unlisted, b"not an approved handoff file\n")
        decoy = root / "unrelated"
        decoy.mkdir()
        private_write(decoy / "fxmanifest.lua", b"fx_version 'cerulean'\ngame 'gta6'\nserver_script 'other.lua'\n")
        private_write(decoy / "other.lua", b"print('unrelated fixture must not run')\n")

        untouched = {p: image(p) for p in (source / "fxmanifest.lua", unlisted, decoy / "fxmanifest.lua", decoy / "other.lua")}
        entry.write_bytes(original + b"\nlocal unfinished_fixture =\n")
        broken = image(entry)
        result, why = run(author, args.lua_check, root, "--target", NAME, expected=1)
        require((result, why) == ("", "Lua syntax rejected at entrypoint 1\n"), "expected exact compile-only Lua refusal")
        require(image(entry) == broken and not host.exists(), "invalid source or target was changed by syntax check")
        print("generated Lua edit rejected by compile-only checker before staging")

        corrected = original.replace(b"starter version-one", MARKER.encode("ascii"))
        entry.write_bytes(corrected)
        plan, _ = run(author, args.check, root, "--target", NAME)
        require(f'target "{NAME}" is in the activation plan (manifest discovery only)' in plan,
                "corrected target was not selected by the real manifest checker")
        result, why = run(author, args.lua_check, root, "--target", NAME)
        require((result, why) == ("checked 1 selected shared/server Lua entrypoint(s) (syntax only; nothing executed)\n", ""),
                "unexpected compile-only Lua success")
        require({p: image(p) for p in untouched} == untouched, "source checks changed author fixture files")
        originals = {**untouched, entry: image(entry)}
        require(originals[entry] == (corrected, original_mode) and originals[source / "fxmanifest.lua"] == manifest,
                "unexpected author changes during correction or checks")

        approved, _ = run(author, args.resource_handoff, root, NAME)
        matched = re.fullmatch(r"declared server handoff v1: 1 resources, 2 files, sha256 ([0-9a-f]{64})\n", approved)
        require(matched is not None, "did not fingerprint exactly the generated server files")
        fingerprint = matched[1]

        stage = [sys.executable, ROOT / "tools/sixm/Stage-Headless.py"]
        staged, _ = run(work, *stage, "stage", host,
                        "--server", args.server, "--server-sha256", digest(args.server),
                        "--bot", args.bot, "--bot-sha256", digest(args.bot),
                        "--source-commit", args.source_commit, "--lock-sha256", digest(ROOT / "Cargo.lock"))
        matched = re.fullmatch(r"stage ok; manifest SHA-256 ([0-9a-f]{64})\n", staged)
        require(matched is not None, "unexpected staging receipt")
        checked, _ = run(work, *stage, "check", host, "--manifest-sha256", matched[1])
        require(checked == f"check ok; manifest SHA-256 {matched[1]}\n", "pristine staged host did not verify")
        print(f"standalone private kit staged and checked: {matched[1]}")
        require(not (host / ".git").exists() and not (host / "resources").exists(), "staged host was not standalone")

        dest = host / "resources"
        receipt, _ = run(author, args.resource_handoff, root, NAME, "--copy", dest, "--expect", fingerprint)
        require(receipt == f"declared server copy v1: 1 resources, 2 files, sha256 {fingerprint}\n", "unexpected copy receipt")
        readback, _ = run(host, args.resource_handoff, dest, NAME, "--expect", fingerprint)
        require(readback == approved, "independent destination fingerprint differs")
        copied = dest / NAME
        require({p.name for p in dest.iterdir()} == {NAME} and {p.name for p in copied.iterdir()} == DECLARED,
                "unlisted or unrelated files reached the staged host")
        require(all(stat.S_IMODE(p.lstat().st_mode) == 0o700 for p in (dest, copied)), "copied directories are not private")
        for name in DECLARED:
            require(image(copied / name) == (originals[source / name][0], 0o600), "copied bytes or private mode differ")
        print(f"generated resource copied and independently verified: {fingerprint}, only 2 declared files")

        # Leave the verified stager sample intact. Use a separate copy with only
        # these three known edits, and refuse a changed sample before launch.
        sample = (host / "loopback.toml").read_bytes()
        require(tomllib.loads(sample.decode("utf-8")) == SAFE_SAMPLE, "unexpected loopback staging defaults")
        cfg = sample
        overrides = {"resources": "resources", "required_resource": NAME, "server_cfg": "starter.cfg"}
        for key, val in overrides.items():
            before = f'{key} = ""\n'.encode("ascii")
            require(cfg.count(before) == 1, "stager sample is missing an expected default")
            cfg = cfg.replace(before, f'{key} = "{val}"\n'.encode("ascii"))
        require(tomllib.loads(cfg.decode("utf-8")) == {**SAFE_SAMPLE, **overrides}, "unexpected staged host settings")
        private_write(host / "starter-host.toml", cfg)
        private_write(host / "starter.cfg", f"ensure {NAME}\n".encode("ascii"))
        start_host(host)
        require({p: image(p) for p in originals} == originals, "author bytes or modes changed after intended edit")
        require((host / "loopback.toml").read_bytes() == sample, "pristine staged sample was modified")
        readback, _ = run(host, args.resource_handoff, dest, NAME, "--expect", fingerprint)
        require(readback == approved, "declared host contents changed during boot")


if __name__ == "__main__":
    main()
