#!/usr/bin/env python3
"""Verify the private Linux staging tool using an owned matching server/bot pair."""
import argparse
import hashlib
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2]
TOOL = ROOT / "tools/sixm/Stage-Headless.py"
LOG_LIMIT = 65536


def sha(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def require(ok, label):
    if not ok:
        raise AssertionError(label)


def invoke(cwd, expected, *args):
    result = subprocess.run(
        [sys.executable, TOOL, *args], cwd=cwd, capture_output=True, text=True, timeout=20
    )
    require(result.returncode == expected, result.stdout + result.stderr)
    return result.stdout.strip()


def text_log(path):
    with path.open("rb") as file:
        data = file.read(LOG_LIMIT + 1)
    require(len(data) <= LOG_LIMIT, "fixture log exceeds its limit")
    return data.decode("utf-8")


def wait_marker(process, logfile, regex, wait=10):
    deadline = time.monotonic() + wait
    while time.monotonic() < deadline:
        if match := re.search(regex, text_log(logfile), re.MULTILINE):
            return match
        require(process.poll() is None, text_log(logfile))
        time.sleep(0.025)
    raise AssertionError(f"missing {regex}: {text_log(logfile)}")


def smoke(kit, work):
    server_log = work / "server.log"
    bot_log = work / "bot.log"
    with server_log.open("wb") as server_output, bot_log.open("wb") as bot_output:
        with subprocess.Popen(
            ["./sixm-server", "--config", "loopback.toml"],
            cwd=kit, stdin=subprocess.PIPE, stdout=server_output, stderr=subprocess.STDOUT,
        ) as server:
            try:
                port = wait_marker(
                    server, server_log, r"listening on udp 127\.0\.0\.1:([1-9][0-9]{0,4}) \(proto 8,"
                ).group(1)
                with subprocess.Popen(
                    ["./revived-bot", "--server", f"127.0.0.1:{port}", "--local-bind", "127.0.0.1",
                     "--name", "staging-smoke", "--seconds", "2"],
                    cwd=kit, stdin=subprocess.DEVNULL, stdout=bot_output, stderr=subprocess.STDOUT,
                ) as bot:
                    try:
                        require(bot.wait(timeout=15) == 0, "bot exit not zero")
                    finally:
                        if bot.poll() is None:
                            bot.kill()
                bot_join = re.search(r"joined as #([0-9]+);", text_log(bot_log))
                require(bot_join is not None, "bot did not join")
                player = bot_join.group(1)
                wait_marker(server, server_log, rf'join  #{player} "staging-smoke" from 127\.0\.0\.1:')
                wait_marker(server, server_log, rf'leave #{player} "staging-smoke" \(bye\)$')
                server.stdin.write(b"quit\n")
                server.stdin.flush()
                require(server.wait(timeout=10) == 0, "server exit not zero")
                print(f"local smoke: IPv4 localhost ephemeral port {port}, protocol 8, join/Bye, bot/server exit 0")
            finally:
                if server.poll() is None:
                    server.kill()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server", type=Path)
    parser.add_argument("bot", type=Path)
    parser.add_argument("commit")
    args = parser.parse_args()
    server, bot = args.server.absolute(), args.bot.absolute()
    source_files = [
        server, bot, ROOT / "Cargo.lock", ROOT / "LICENSE", ROOT / "LEGAL.md",
        ROOT / "tools/sixm/HEADLESS-STAGING.md", ROOT / "tools/sixm/headless-loopback.toml",
    ]
    before = {path: sha(path) for path in source_files}
    with tempfile.TemporaryDirectory(prefix="sixm-stage-fixture-") as tmp:
        work = Path(tmp)
        kit = work / "kit"

        def stage_args(path, *, binary_digest=before[server]):
            return (
                "stage", path, "--server", server, "--server-sha256", binary_digest, "--bot", bot,
                "--bot-sha256", before[bot], "--source-commit", args.commit, "--lock-sha256",
                before[ROOT / "Cargo.lock"],
            )

        occupied = work / "occupied"
        occupied.mkdir()
        sentinel = occupied / "sentinel"
        sentinel.write_bytes(b"preserve")
        invoke(work, 2, *stage_args(occupied))
        require(list(occupied.iterdir()) == [sentinel] and sentinel.read_bytes() == b"preserve",
                "occupied destination changed")
        refused = work / "refused"
        invoke(work, 2, *stage_args(refused, binary_digest="0" * 64))
        require(not refused.exists(), "failed stage left partial output")
        staged = invoke(work, 0, *stage_args(kit))
        digest = sha(kit / "SHA256SUMS")
        require(staged.endswith(digest), "staging receipt mismatch")
        require(invoke(work, 0, "check", kit, "--manifest-sha256", digest).endswith(digest),
                "independent check receipt mismatch")
        invoke(work, 2, "check", kit, "--manifest-sha256", "0" * 64)
        for name, src in zip(
            ["sixm-server", "revived-bot", "LICENSE", "LEGAL.md", "HEADLESS-STAGING.md", "loopback.toml"],
            [server, bot, *source_files[3:]],
        ):
            require(sha(kit / name) == before[src], f"{name}: copy mismatch")
        config = kit / "loopback.toml"
        original = config.read_bytes()
        config.chmod(0o644)
        invoke(work, 2, "check", kit)
        config.chmod(0o600)
        config.write_bytes(original + b"# different fixture bytes\n")
        invoke(work, 2, "check", kit)
        config.write_bytes(original)
        extra = kit / "extra"
        extra.mkdir()
        invoke(work, 2, "check", kit)
        extra.rmdir()
        config.rename(work / "saved.toml")
        invoke(work, 2, "check", kit)
        config.symlink_to(work / "saved.toml")
        invoke(work, 2, "check", kit)
        config.unlink()
        (work / "saved.toml").rename(config)
        alias = work / "hardlink.toml"
        alias.hardlink_to(config)
        invoke(work, 2, "check", kit)
        alias.unlink()
        invoke(work, 0, "check", kit, "--manifest-sha256", digest)
        print(f"{staged}; verified copies, occupied path, wrong digests, mode, extra, missing, symlink, hardlink")
        smoke(kit, work)
        require({path: sha(path) for path in source_files} == before, "source file changed")
        print(f"exact source and binary inputs preserved; server {before[server]}; bot {before[bot]}")


if __name__ == "__main__":
    main()
