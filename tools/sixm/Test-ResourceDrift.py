#!/usr/bin/env python3
"""Exercise host-only manifest drift through an owned IPv4-loopback server."""
import pathlib
import re
import subprocess
import sys
import tempfile
import time

WAIT = 8.0
LOG_LIMIT = 64 * 1024
FENCE = "RESOURCE-DRIFT-FIXTURE-FENCE"
SECRET = "SYNTHETIC-MANIFEST-VALUE-NOT-FOR-REPORT"
QUERY = "cmdlist --resource --drift ridge"


def check(ok, detail):
    if not ok:
        raise RuntimeError(detail)


def manifest(directory, directives):
    directory.mkdir(exist_ok=True)
    (directory / "fxmanifest.lua").write_text(
        "fx_version 'cerulean'\ngame 'gta6'\n" + directives, encoding="ascii"
    )


def run(server):
    with tempfile.TemporaryDirectory(prefix="sixm-resource-drift-") as scratch:
        root = pathlib.Path(scratch)
        resources = root / "resources"
        resources.mkdir()
        for name in ("former", "replacement", "--drift"):
            manifest(resources / name, "")
        manifest(resources / "--drift", "server_script 'reserve.lua'\n")
        (resources / "--drift" / "reserve.lua").write_text(
            "RegisterCommand('fixture_reserved', function() end, true)\n", encoding="ascii"
        )
        ridge = resources / "ridge"
        original = "dependency 'former'\nserver_script 'original.lua'\n"
        changed = ("dependency 'replacement'\nserver_script 'changed.lua'\n"
                   f"fixture_metadata '{SECRET}'\n")
        manifest(ridge, original)
        for script, marker in (("original.lua", "DRIFT-OLD-HANDLER"),
                               ("changed.lua", "DRIFT-NEW-HANDLER")):
            (ridge / script).write_text(
                f"RegisterCommand('fixture_drift_state', function() print('{marker}') end, true)\n",
                encoding="ascii",
            )
        (root / "server.cfg").write_text(
            f"set fixture_drift_fence {FENCE}\nensure ridge\nensure --drift\n", encoding="ascii"
        )
        (root / "sixm-server.toml").write_text(
            'bind = "127.0.0.1"\nport = 0\nlobby = "local"\n'
            'health_port = 0\ndashboard_port = 0\nassets = false\nresources = "resources"\n'
            'server_cfg = "server.cfg"\n',
            encoding="ascii",
        )
        output = root / "server.log"
        with output.open("xb") as fd:
            child = subprocess.Popen(
                [server, "--config", "sixm-server.toml"], cwd=root,
                stdin=subprocess.PIPE, stdout=fd, stderr=subprocess.STDOUT,
            )

        def read():
            with output.open("rb") as stream:
                data = stream.read(LOG_LIMIT + 1)
            check(len(data) <= LOG_LIMIT, "server log exceeded its fixture budget")
            # Return only complete lines. An in-progress line cannot become a marker.
            return data[:data.rfind(b"\n") + 1].decode("utf-8", errors="replace")

        def until(pattern, offset=0):
            deadline = time.monotonic() + WAIT
            while time.monotonic() < deadline:
                text = read()[offset:]
                match = re.search(pattern, text, re.MULTILINE)
                if match:
                    return text[:match.end()]
                check(child.poll() is None, f"server exited before marker {pattern!r}\n{text[-1800:]}")
                time.sleep(0.01)
            raise RuntimeError(f"missing marker {pattern!r}\n{read()[-1800:]}")

        def issue(line):
            offset = len(read())
            child.stdin.write(f"{line}\nfixture_drift_fence\n".encode("ascii"))
            child.stdin.flush()
            return until(r'^.*fixture_drift_fence.*' + FENCE + r'.*$', offset)

        def live_handler(marker):
            offset = len(read())
            child.stdin.write(b"fixture_drift_state\n")
            child.stdin.flush()
            until(r"^.*" + marker + r"$", offset)

        def drift(*expected):
            content = issue(QUERY)
            for marker in expected:
                check(marker in content, f"expected {marker!r}: {content}")
            for denied in (SECRET, "original.lua", "changed.lua", str(root)):
                check(denied not in content, f"query unexpectedly exposed a manifest value or path: {content}")
            return content

        try:
            until(r"^.*listening on udp 127\.0\.0\.1:\d{1,5} \(proto .*$")
            check("fixture_reserved" in issue("cmdlist --resource --drift"), "one-argument inventory was displaced")
            check("usage: cmdlist --resource" in issue("cmdlist --resource --drift ridge extra"),
                  "extra tokens bypassed existing inventory usage handling")
            drift("No drift in the compared manifest fields")

            # Source bytes and line numbers are not deployment metadata.
            (ridge / "original.lua").write_text(
                "RegisterCommand('fixture_drift_state', function() print('DISK-ONLY') end, true)\n",
                encoding="ascii",
            )
            manifest(ridge, "-- comment-only manifest edit\n" + original)
            issue("refresh")
            drift("No drift in the compared manifest fields")
            live_handler("DRIFT-OLD-HANDLER")

            manifest(ridge, changed)
            drift("No drift in the compared manifest fields")  # No implicit rescan.
            check("changed ridge" in issue("refresh"), "fixture edit wasn't discovered")
            check("0 added, 0 removed, 0 changed" in issue("refresh"), "second refresh wasn't a no-op")
            drift('Dependencies added: "replacement"', 'Dependencies removed: "former"',
                  "Ordered server entries changed", "Manifest metadata or declarations changed")
            check("selected resource is not running" in issue("cmdlist --resource replacement"),
                  "query unexpectedly activated the new dependency")
            live_handler("DRIFT-OLD-HANDLER")

            # An operator's separate, ordinary restart deploys the change.
            check("started ridge" in issue("restart ridge"), "ordinary restart did not deploy the fixture")
            drift("No drift in the compared manifest fields")
            live_handler("DRIFT-NEW-HANDLER")

            extra = [f"extra-{i:02d}" for i in range(9)]
            for name in extra:
                manifest(resources / name, "")
            manifest(ridge, changed + "".join(f"dependency '{name}'\n" for name in extra))
            issue("refresh")
            capped = drift('Dependencies added: "extra-00"', "1 additional name(s) omitted")
            check("extra-08" not in capped, "dependency output cap was ignored")

            manifest(ridge, "dependency 'missing-fixture-dependency'\nserver_script 'changed.lua'\n")
            issue("refresh")
            blocked = drift("latest scan blocks activation", "Dependencies added: 1 unresolved or non-name value(s) hidden")
            check("missing-fixture-dependency" not in blocked, "unresolved manifest string escaped the report")
            manifest(ridge, f"dependency '/{SECRET}'\n")
            issue("refresh")
            drift("latest scan is invalid")
            ridge.rename(root / "parked-ridge")
            issue("refresh")
            drift("absent from the latest scan")
            live_handler("DRIFT-NEW-HANDLER")

            child.stdin.write(b"quit\n")
            child.stdin.flush()
            check(child.wait(timeout=WAIT) == 0, "server did not quit cleanly")
            print("PASS: deployed metadata drift survives repeat refresh; query preserves the live resource; "
                  "ordinary restart clears it, and blocked/invalid/missing scans remain read-only")
        finally:
            try:
                if child.poll() is None:
                    child.kill()
                child.wait(timeout=WAIT)
            finally:
                child.stdin.close()


if __name__ == "__main__":
    if len(sys.argv) != 2:
        raise SystemExit("usage: Test-ResourceDrift.py SERVER_EXECUTABLE")
    run(str(pathlib.Path(sys.argv[1]).resolve(strict=True)))
