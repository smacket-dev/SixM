#!/usr/bin/env python3
"""Exercise the stock SixM asset CLI against one disposable Linux localhost publisher."""
import argparse
import hashlib
from pathlib import Path
import re
import subprocess
import tempfile
import time

CONFIG = """bind = "127.0.0.1"
port = 0
ambient = false
lobby = "local"
directory = ""
assets = true
http_handlers = false
health_port = 0
dashboard_port = 0
resources = "resources"
server_cfg = "startup.cfg"
"""
GENERATIONS = (("asset_a", b"SixM rollback fixture A\n"), ("asset_b", b"SixM rollback fixture generation B\n"))
FILENAME = "probe.txt"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def install_resource(root, name, content):
    resource = root / "resources" / name
    resource.mkdir(parents=True)
    (resource / "fxmanifest.lua").write_text(
        f"fx_version 'cerulean'\ngame 'gta6'\nfile '{FILENAME}'\n", encoding="ascii")
    (resource / FILENAME).write_bytes(content)
    return f"sixm-assets 1\nresource {name}\nfile {len(content)} {sha(content)} {FILENAME}\n".encode("ascii")


def fetch(binary, endpoint, cache, *args):
    out = subprocess.run([binary, endpoint, cache, *args], cwd=cache.parent,
                         capture_output=True, text=True, timeout=10)
    assert out.returncode == 0, f"fetch exit {out.returncode}: {out.stdout}{out.stderr}"
    return out.stdout


def verify(binary, endpoint, cache, active, previous=None):
    manifest, content = active
    assert fetch(binary, endpoint, cache, "--verify-active").strip() == f"verified manifest {sha(manifest)}: 1 files"
    slot = cache / "servers" / endpoint.replace(":", "_")
    assert (slot / "current").read_bytes() == manifest
    assert (cache / "blobs" / sha(content)).read_bytes() == content
    if previous is not None:
        older, payload = previous
        assert (slot / "previous").read_bytes() == older
        assert (cache / "blobs" / sha(payload)).read_bytes() == payload


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--fetch", required=True, type=lambda p: Path(p).resolve(strict=True))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="sixm-asset-roundtrip-") as scratch:
        root = Path(scratch)
        cache, log = root / "fresh-cache", root / "fixture.log"
        host = root / "publisher"
        host.mkdir()
        a, b = [(install_resource(host, name, content), content) for name, content in GENERATIONS]
        (host / "sixm-server.toml").write_text(CONFIG, encoding="ascii")
        (host / "startup.cfg").write_text("ensure asset_a\n", encoding="ascii")
        assert not cache.exists()
        with log.open("xb") as output, subprocess.Popen(
            [args.server, "--config", "sixm-server.toml"], cwd=host, stdin=subprocess.PIPE,
            text=True, stdout=output, stderr=subprocess.STDOUT,
        ) as child:
            def wait(pattern):
                deadline = time.monotonic() + 5
                while time.monotonic() < deadline:
                    with log.open("r", encoding="utf-8", errors="replace") as inp:
                        excerpt = inp.read(65537)
                    assert len(excerpt) <= 65536, "publisher fixture log exceeded bound"
                    match = re.search(pattern, excerpt, re.MULTILINE)
                    if match:
                        return match
                    assert child.poll() is None, excerpt
                    time.sleep(0.025)
                raise AssertionError(f"publisher fixture did not observe {pattern}: {excerpt}")

            def send(command):
                child.stdin.write(command + "\n")
                child.stdin.flush()

            def published(generation):
                prefix = sha(generation[0])[:12]
                wait(r"assets: 1 files .* ready for players, manifest " + prefix + r"$")

            try:
                endpoint = wait(r"assets: serving resources' files on tcp (127\.0\.0\.1:[1-9][0-9]{0,4}) \(http\)").group(1)
                published(a)
                result = fetch(args.fetch, endpoint, cache)
                assert f"1 files, 0 cached, {len(a[1])} bytes downloaded" in result
                assert f"activated, manifest {sha(a[0])}" in result
                verify(args.fetch, endpoint, cache, a)
                send("stop asset_a")
                wait(r"console: stopped asset_a$")
                send("ensure asset_b")
                wait(r"console: started asset_b$")
                published(b)
                result = fetch(args.fetch, endpoint, cache)
                assert f"1 files, 0 cached, {len(b[1])} bytes downloaded" in result
                assert f"activated, manifest {sha(b[0])}" in result
                verify(args.fetch, endpoint, cache, b, a)
                send("quit")
                assert child.wait(timeout=5) == 0, "publisher did not exit cleanly"
            finally:
                if child.poll() is None:
                    child.kill()
                    child.wait(timeout=5)

        # All remaining commands address the same numeric cache key with the publisher stopped.
        verify(args.fetch, endpoint, cache, b, a)
        assert fetch(args.fetch, endpoint, cache, "--rollback").strip() == f"rolled back to manifest {sha(a[0])}"
        verify(args.fetch, endpoint, cache, a, b)
        assert fetch(args.fetch, endpoint, cache, "--rollback").strip() == f"rolled back to manifest {sha(b[0])}"
        verify(args.fetch, endpoint, cache, b, a)
        print(f"real localhost publisher generations verified: A {sha(a[0])}, B {sha(b[0])}; publisher exit 0")
        print("publisher stopped: offline verify B, rollback A, forward B; exact retained manifest and blob bytes verified")


if __name__ == "__main__":
    main()
