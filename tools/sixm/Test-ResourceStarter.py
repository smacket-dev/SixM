#!/usr/bin/env python3
"""Run the real starter, validator and dedicated server in a fresh loopback scratch."""
import argparse
from pathlib import Path
import queue
import re
import subprocess
import tempfile
import threading
import time

NAME = "hello"
COMMAND = "hello_hello"
TIMEOUT = 8


def run(argv, folder, expected=0):
    result = subprocess.run(argv, cwd=folder, capture_output=True, text=True,
                            encoding="utf-8", errors="replace", timeout=TIMEOUT, check=False)
    if result.returncode != expected:
        raise RuntimeError(f"{Path(argv[0]).name} exit {result.returncode}, wanted {expected}: "
                           f"{result.stdout}\n{result.stderr}")
    return result.stdout


def check_plan(args, folder, resources):
    out = run([args.check, resources, "--target", NAME], folder)
    if not re.search(r"^\s+[0-9]+\. hello\s*$", out, re.MULTILINE):
        raise RuntimeError(f"starter missing from start plan: {out}")


def serve(args, folder, entry):
    config = folder / "starter.toml"
    config.write_text('bind = "127.0.0.1"\nport = 0\nresources = "resources"\n'
                      'assets = false\ndirectory = ""\nhealth_port = 0\ndashboard_port = 0\n',
                      encoding="utf-8")
    lines = queue.Queue()
    transcript = []
    child = subprocess.Popen([args.server, "--config", config], cwd=folder,
                             stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                             text=True, encoding="utf-8", errors="replace", bufsize=1)

    def read_output():
        for line in child.stdout:
            transcript.append(line.rstrip())
            lines.put(line)
        lines.put(None)

    reader = threading.Thread(target=read_output, daemon=True)
    reader.start()

    def wait_for(fragment):
        until = time.monotonic() + TIMEOUT
        while True:
            try:
                line = lines.get(timeout=max(0, until - time.monotonic()))
            except queue.Empty:
                raise RuntimeError(f"waited for {fragment!r}: {transcript[-15:]}") from None
            if line is None:
                raise RuntimeError(f"server stopped before {fragment!r}: {transcript[-15:]}")
            if fragment in line:
                return

    def send(command):
        child.stdin.write(command + "\n")
        child.stdin.flush()

    try:
        wait_for("listening on udp 127.0.0.1:")
        send("ensure " + NAME)
        wait_for("started hello")
        send(COMMAND)
        wait_for("[hello] starter version-one")
        code = entry.read_text(encoding="utf-8")
        if code.count("starter version-one") != 1:
            raise RuntimeError("template marker missing or duplicated")
        # Edit only the newly generated script, after the first handler completed.
        entry.write_text(code.replace("starter version-one", "starter version-two"), encoding="utf-8")
        send("restart " + NAME)
        wait_for("started hello")
        send(COMMAND)
        wait_for("[hello] starter version-two")
        send("stop " + NAME)
        wait_for("stopped hello")
        send(COMMAND)
        wait_for("no such command `hello_hello`")
        send("quit")
        if child.wait(timeout=TIMEOUT) != 0:
            raise RuntimeError(f"server did not exit cleanly: {transcript[-15:]}")
        reader.join(timeout=TIMEOUT)
        if reader.is_alive():
            raise RuntimeError("server stdout did not end")
        for marker in ("[hello] starter version-one", "[hello] starter version-two"):
            if sum(marker in line for line in transcript) != 1:
                raise RuntimeError(f"handler output was missing or duplicated: {transcript}")
    finally:
        if child.poll() is None:
            child.terminate()
            try:
                child.wait(timeout=2)
            except subprocess.TimeoutExpired:
                child.kill()
                child.wait(timeout=2)
        child.stdin.close()
        child.stdout.close()


def exercise(args, language):
    with tempfile.TemporaryDirectory(prefix="sixm-resource-starter-") as work:
        folder = Path(work)
        resources = folder / "resources"
        resources.mkdir()
        run([args.starter, resources, "../outside", language], folder, expected=1)
        run([args.starter, resources, "con", language], folder, expected=1)
        if list(resources.iterdir()):
            raise RuntimeError("bad input created a resource")
        run([args.starter, resources, NAME, language], folder)
        root = resources / NAME
        entry = root / ("server.lua" if language == "lua" else "server.js")
        manifest = root / "fxmanifest.lua"
        original = {name: name.read_bytes() for name in (entry, manifest)}
        run([args.starter, resources, NAME, language], folder, expected=1)
        if any(name.read_bytes() != data for name, data in original.items()):
            raise RuntimeError("duplicate creation changed an existing file")
        check_plan(args, folder, resources)
        # Validator negative control: only replace our own temporary manifest.
        manifest.write_text("game 'gta6'\n", encoding="utf-8")
        run([args.check, resources], folder, expected=1)
        run([args.check, resources, "--target", NAME], folder, expected=1)
        manifest.write_bytes(original[manifest])
        run([args.check, resources, "--target", "missing"], folder, expected=1)
        run([args.check, resources, "--target"], folder, expected=2)
        manifest.write_text(original[manifest].decode("utf-8") + "dependency 'missing'\n", encoding="utf-8")
        # A missing dependency is also a folder-wide discovery error.
        run([args.check, resources], folder, expected=1)
        blocked = run([args.check, resources, "--target", NAME], folder, expected=1)
        if "cannot start" not in blocked or "missing" not in blocked:
            raise RuntimeError(f"missing target block reason: {blocked}")
        descendant = resources / "descendant"
        descendant.mkdir()
        dep = descendant / "fxmanifest.lua"
        dep.write_text("fx_version 'cerulean'\ngame 'gta6'\ndependency 'hello'\n", encoding="utf-8")
        downstream = run([args.check, resources, "--target", "descendant"], folder, expected=1)
        if "cannot start" not in downstream or "hello" not in downstream:
            raise RuntimeError(f"missing transitive block reason: {downstream}")
        dep.unlink()
        descendant.rmdir()
        manifest.write_bytes(original[manifest])
        unrelated = resources / "unrelated"
        unrelated.mkdir()
        bad = unrelated / "fxmanifest.lua"
        bad.write_text("game 'gta6'\n", encoding="utf-8")
        run([args.check, resources], folder, expected=1)
        selected = run([args.check, resources, "--target", NAME], folder)
        if "unrelated" not in selected or "manifest discovery only" not in selected:
            raise RuntimeError(f"selected target scope or unrelated diagnostic missing: {selected}")
        bad.unlink()
        unrelated.rmdir()
        check_plan(args, folder, resources)
        serve(args, folder, entry)
        print(f"{language}: created, validated, ran version-one, restarted to version-two, stopped, quit")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for flag in ("starter", "check", "server"):
        parser.add_argument("--" + flag, type=Path, required=True)
    args = parser.parse_args()
    for flag in ("starter", "check", "server"):
        p = getattr(args, flag).resolve(strict=True)
        if not p.is_file():
            parser.error(f"--{flag} must be a project binary")
        setattr(args, flag, p)
    for language in ("lua", "js"):
        exercise(args, language)


if __name__ == "__main__":
    main()
