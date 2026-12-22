#!/usr/bin/env python3
"""Exercise an optional Lua export from a still-running QuickJS consumer."""
import argparse
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2] / "resources"
CONSUMER = "catalog-display-consumer"
PROVIDER = "catalog-display-provider"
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
required_resource = "catalog-display-consumer"
"""
PROBE = """
let continuity = 0;
RegisterCommand('catalog-fixture-tick', (source) => {
    if (source === 0) console.log('CATALOG_FIXTURE_TICK_' + (++continuity));
}, true);
RegisterCommand('catalog-fixture-copy', (source) => {
    if (source !== 0) return;
    const first = exports['catalog-display-provider'].GetDisplayCatalog();
    first.label = 'Local Edit';
    first.intervalSeconds = 1;
    const fresh = exports['catalog-display-provider'].GetDisplayCatalog();
    if (fresh.label === 'Workshop' && fresh.intervalSeconds === 12) console.log('CATALOG_FIXTURE_COPY_OK');
}, true);
"""


class Host:
    def __init__(self, server, root):
        self.log = root / "fixture-run.log"
        with self.log.open("xb") as output:
            self.child = subprocess.Popen(
                [server, "--config", "sixm-server.toml"], cwd=root, stdout=output,
                stderr=subprocess.STDOUT, text=True, stdin=subprocess.PIPE,
            )

    def __enter__(self):
        return self

    def __exit__(self, *_):
        if self.child.poll() is None:
            self.child.kill()
            self.child.wait(timeout=5)
        self.child.stdin.close()

    def read(self):
        with self.log.open("r", encoding="utf-8", errors="replace") as inp:
            data = inp.read(65537)
        assert len(data) <= 65536, "fixture log exceeded its bound"
        return data

    def wait(self, predicate):
        deadline = time.monotonic() + 5
        while time.monotonic() < deadline:
            out = self.read()
            if predicate(out):
                return
            assert self.child.poll() is None, out
            time.sleep(0.025)
        raise AssertionError(f"fixture output did not arrive: {self.read()}")

    def send(self, command):
        self.child.stdin.write(command + "\n")
        self.child.stdin.flush()

    def command(self, command, marker):
        # Markers match line suffixes because the server adds timestamp/resource prefixes.
        before = sum(line.endswith(marker) for line in self.read().splitlines())
        self.send(command)
        self.wait(lambda out: sum(line.endswith(marker) for line in out.splitlines()) > before)

    def status(self, text):
        self.command("catalog-display-status", "display rehearsal: " + text)

    def tick(self, number):
        self.command("catalog-fixture-tick", f"CATALOG_FIXTURE_TICK_{number}")


def replace(text, old, new):
    assert text.count(old) == 1
    return text.replace(old, new)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", required=True, type=lambda p: Path(p).resolve(strict=True))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="sixm-display-catalog-") as scratch:
        root = Path(scratch)
        resources = root / "resources"
        consumer = resources / CONSUMER
        provider = resources / PROVIDER
        shutil.copytree(ROOT / CONSUMER, consumer)
        shutil.copytree(ROOT / PROVIDER, provider)
        manifest = consumer / "fxmanifest.lua"
        with manifest.open("a", encoding="ascii") as file:
            file.write("server_script 'probe.js'\n")
        (consumer / "probe.js").write_text(PROBE, encoding="ascii")
        (root / "sixm-server.toml").write_text(CONFIG, encoding="ascii")
        (root / "startup.cfg").write_text(f"ensure {CONSUMER}\n", encoding="ascii")
        provider_script = provider / "server.lua"
        original = provider_script.read_text(encoding="ascii")

        with Host(args.server, root) as host:
            host.wait(lambda out: re.search(r"listening on udp 127\.0\.0\.1:[1-9][0-9]{0,4} \(proto 8,", out))
            host.status("catalog unavailable")
            host.tick(1)
            host.command(f"ensure {PROVIDER}", f"console: started {PROVIDER}")
            host.status("Workshop / 12 seconds")
            host.command("catalog-fixture-copy", "CATALOG_FIXTURE_COPY_OK")
            host.status("Workshop / 12 seconds")
            host.tick(2)
            host.command(f"stop {PROVIDER}", f"console: stopped {PROVIDER}")
            host.status("catalog unavailable")
            host.tick(3)
            provider_script.write_text(replace(original, "local SCHEMA = 1", "local SCHEMA = 2"), encoding="ascii")
            host.command(f"ensure {PROVIDER}", f"console: started {PROVIDER}")
            host.status("catalog unsupported")
            host.tick(4)
            host.command(f"stop {PROVIDER}", f"console: stopped {PROVIDER}")
            updated = replace(original, "'Workshop'", "'Exhibit'")
            updated = replace(updated, "local INTERVAL_SECONDS = 12", "local INTERVAL_SECONDS = 19")
            provider_script.write_text(updated, encoding="ascii")
            host.command(f"ensure {PROVIDER}", f"console: started {PROVIDER}")
            host.status("Exhibit / 19 seconds")
            host.tick(5)
            host.send("quit")
            assert host.child.wait(timeout=5) == 0, host.read()
        print("owned IPv4 localhost server: absent, valid, independent copy, stopped, incompatible, fresh compatible")
        print("same QuickJS consumer retained continuity 1 through 5; server exited 0")


if __name__ == "__main__":
    main()
