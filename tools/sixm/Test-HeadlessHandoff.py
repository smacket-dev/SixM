#!/usr/bin/env python3
"""Check a detached Linux staging handoff without building or running any payload."""
import argparse
import hashlib
from pathlib import Path
import re
import shlex
import stat
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
TOOL = ROOT / "tools/sixm/Stage-Headless.py"


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def require(ok, label):
    if not ok:
        raise AssertionError(label)


def invoke(cwd, status, *args):
    run = subprocess.run([sys.executable, TOOL, *args], cwd=cwd,
                         capture_output=True, text=True, timeout=20)
    require(run.returncode == status, run.stdout + run.stderr)
    return run.stdout.strip()


def image(kit):
    return (
        stat.S_IMODE(kit.stat().st_mode),
        {file.name: (stat.S_IMODE(file.stat().st_mode), file.read_bytes()) for file in kit.iterdir()},
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("commit", help="exact source commit of the trusted staging checkout")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="sixm-detached-handoff-") as tmp:
        work = Path(tmp)
        sender, receiver = work / "sender", work / "receiver"
        sender.mkdir()
        receiver.mkdir()
        payloads = []
        markers = []
        for role in ("server", "bot"):
            payload, marker = sender / role, work / ("ran-" + role)
            payload.write_text("#!/bin/sh\n: > " + shlex.quote(str(marker)) + "\nexit 97\n", encoding="ascii")
            payload.chmod(0o700)
            payloads.extend([f"--{role}", payload, f"--{role}-sha256", digest(payload)])
            markers.append(marker)
        outgoing = sender / "outgoing"
        receipt = invoke(sender, 0, "stage", outgoing, *payloads, "--source-commit",
                         args.commit, "--lock-sha256", digest(ROOT / "Cargo.lock"))
        match = re.fullmatch(r"stage ok; manifest SHA-256 ([0-9a-f]{64})", receipt)
        require(match is not None, "missing sender manifest pin")
        pin = match.group(1)
        require(digest(outgoing / "SHA256SUMS") == pin, "sender receipt does not match its kit")
        original = image(outgoing)
        received = receiver / "received"
        outgoing.rename(received)
        require(not outgoing.exists() and image(received) == original, "relocation changed the sender kit")
        require(invoke(receiver, 0, "check", "received", "--manifest-sha256", pin) ==
                f"check ok; manifest SHA-256 {pin}", "receiver did not verify sender pin")
        wrong = ("1" if pin[0] == "0" else "0") + pin[1:]
        invoke(receiver, 2, "check", "received", "--manifest-sha256", wrong)
        require(list(receiver.iterdir()) == [received] and image(received) == original,
                "receiver check changed names, modes or bytes")
        require(not any(marker.exists() for marker in markers), "a staged payload executed")
        print("detached receiver verified the sender pin; wrong pin refused; kit unchanged; both launch markers absent")


if __name__ == "__main__":
    main()
