#!/usr/bin/env python3
"""Exercise the shipped old/current Lua example with only synthetic localhost hosts."""
import argparse
from pathlib import Path
import re
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2] / "resources"
NAME = "schema-rehearsal"
SHIPPED = ROOT / NAME
CONFIG = """bind = "127.0.0.1"
port = 0
ambient = false
lobby = "local"
assets = false
http_handlers = false
health_port = 0
dashboard_port = 0
resources = "resources"
server_cfg = "startup.cfg"
required_resource = "schema-rehearsal"
"""
PREFIX = "schema rehearsal: "
STATUS = "schema-rehearsal-status"
MIGRATE = "schema-rehearsal-migrate"
AUDIT = ("schema-rehearsal-fixture-audit", "SCHEMA_REHEARSAL_UNRELATED_OK")
AUDIT_LUA = """
RegisterCommand('schema-rehearsal-fixture-audit', function(source)
    if source ~= 0 then return end
    assert(GetResourceKvpString('unrelated:note') == 'fixture only')
    print('SCHEMA_REHEARSAL_UNRELATED_OK')
end, true)
"""
# Authored seed scripts below run only on owned test hosts, never in the shipped resource.
UNRELATED = "{'unrelated:note', 'fixture only'}"


def place(host, script):
    resource = host / "resources" / NAME
    resource.mkdir(parents=True, exist_ok=True)
    (resource / "fxmanifest.lua").write_bytes((SHIPPED / "fxmanifest.lua").read_bytes())
    (resource / "server.lua").write_text(script, encoding="utf-8")
    (host / "sixm-server.toml").write_text(CONFIG, encoding="ascii")
    (host / "startup.cfg").write_text(f"ensure {NAME}\n", encoding="ascii")


def run(server, host, *commands):
    log = host / "fixture-run.log"

    def read_log():
        with log.open("r", encoding="utf-8", errors="replace") as inp:
            data = inp.read(65537)
        assert len(data) <= 65536, "fixture log exceeded its bound"
        return data

    def wait_for(child, predicate):
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            out = read_log()
            if predicate(out):
                return out
            assert child.poll() is None, out
            time.sleep(0.025)
        raise AssertionError(f"fixture output did not arrive: {read_log()}")

    def send(child, line):
        child.stdin.write(line + "\n")
        child.stdin.flush()

    with log.open("w", encoding="utf-8") as output, subprocess.Popen(
        [server, "--config", "sixm-server.toml"], cwd=host, stdout=output,
        stderr=subprocess.STDOUT, text=True, stdin=subprocess.PIPE,
    ) as child:
        try:
            wait_for(child, lambda out: re.search(r"listening on udp 127\.0\.0\.1:[1-9][0-9]{0,4} \(proto 8,", out))
            # Wait for each receipt before sending the next command, especially quit.
            for command, marker in commands:
                before = read_log().count(marker)
                send(child, command)
                wait_for(child, lambda out: out.count(marker) > before)
            send(child, "quit")
            assert child.wait(timeout=5) == 0, read_log()
            return read_log()
        finally:
            if child.poll() is None:
                child.kill()


def reply(command, text):
    return (command, PREFIX + text)


def expect(out, *lines):
    actual = [line.split(PREFIX, 1)[1] for line in out.splitlines() if PREFIX in line]
    assert actual == list(lines), out


def seed_lua(entries):
    return ("local h = StartFindKvp('venue-schema:')\nassert(h >= 0)\nEndFindKvp(h)\n"
            "assert(SixMCommitResourceKvpBatch({" + ", ".join(entries) + "}))\n")


def journal(host):
    file = host / "sixm-kvp" / (NAME + ".kvp")
    assert file.is_file()
    return file


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", required=True, type=lambda p: Path(p).resolve(strict=True))
    args = parser.parse_args()
    old = (SHIPPED / "legacy-v1.lua").read_text(encoding="utf-8")
    new = (SHIPPED / "server.lua").read_text(encoding="utf-8")
    with tempfile.TemporaryDirectory(prefix="sixm-schema-rehearsal-") as scratch:
        root = Path(scratch)
        primary = root / "primary"
        place(primary, old + AUDIT_LUA + "\n" + seed_lua([UNRELATED]))
        seeded = run(args.server, primary, reply("schema-rehearsal-v1-seed", "v1 seed verified: open for 7 minutes"), AUDIT)
        expect(seeded, "v1 seed verified: open for 7 minutes")
        assert "SCHEMA_REHEARSAL_UNRELATED_OK" in seeded
        before = journal(primary).read_bytes()

        place(primary, new + AUDIT_LUA)
        still_old = run(args.server, primary, reply(STATUS, "v1 state valid; migration not applied"), AUDIT)
        expect(still_old, "v1 state valid; migration not applied")
        assert "SCHEMA_REHEARSAL_UNRELATED_OK" in still_old
        assert journal(primary).read_bytes() == before, "startup/read-only inspection changed v1"
        migrated = run(args.server, primary, reply(MIGRATE, "migrated and verified: v2 accepting for 420 seconds"),
                       reply(STATUS, "v2 accepting for 420 seconds"), AUDIT)
        expect(migrated, "migrated and verified: v2 accepting for 420 seconds", "v2 accepting for 420 seconds")
        assert "SCHEMA_REHEARSAL_UNRELATED_OK" in migrated
        after = journal(primary).read_bytes()
        assert after != before
        # A fresh process verifies the new shape and that replay leaves journal bytes unchanged.
        status_v2 = reply(STATUS, "v2 accepting for 420 seconds")
        latest = run(args.server, primary, status_v2, reply(MIGRATE, "already current; no write"), status_v2, AUDIT)
        expect(latest, "v2 accepting for 420 seconds", "already current; no write", "v2 accepting for 420 seconds")
        assert "SCHEMA_REHEARSAL_UNRELATED_OK" in latest
        assert journal(primary).read_bytes() == after
        print("old seed, explicit conversion, fresh v2 readback and no-op retry passed; unrelated key retained")

        ver = "{'venue-schema:version', '1'}"
        mode = "{'venue-schema:mode', 'open'}"
        minutes = "{'venue-schema:minutes', '7'}"
        cases = [
            ("unsupported", ["{'venue-schema:version', '9'}", mode, minutes], "unsupported or invalid schema version"),
            ("partial", [ver, mode], "invalid state"),
            ("mixed", [ver, "{'venue-schema:status', 'accepting'}", minutes], "invalid v1 shape"),
            ("unknown", [ver, mode, "{'venue-schema:other', '7'}"], "invalid state"),
            ("range", [ver, mode, "{'venue-schema:minutes', '61'}"], "invalid v1 values"),
            ("noncanonical", [ver, mode, "{'venue-schema:minutes', '07'}"], "invalid v1 values"),
            ("wrong-type", [ver, mode, minutes], "invalid v1 values"),
            ("bad-current", ["{'venue-schema:version', '2'}", "{'venue-schema:status', 'accepting'}",
                             "{'venue-schema:seconds', '3601'}"], "invalid v2 values"),
        ]
        for name, data, reason in cases:
            host = root / name
            seed = seed_lua([*data, UNRELATED])
            if name == "wrong-type":
                seed += "SetResourceKvpInt('venue-schema:minutes', 7)\n"
            place(host, seed)
            run(args.server, host)
            original = journal(host).read_bytes()
            place(host, new + AUDIT_LUA)
            out = run(args.server, host, reply(STATUS, reason), reply(MIGRATE, reason), AUDIT)
            expect(out, reason, reason)
            assert "SCHEMA_REHEARSAL_UNRELATED_OK" in out
            assert journal(host).read_bytes() == original, name
        print("eight malformed/unsupported app shapes refused without changing the valid journals")


if __name__ == "__main__":
    main()
