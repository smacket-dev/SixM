#!/usr/bin/env python3
"""Exercise the offline planner and a trusted Linux server in disposable folders."""
import argparse
from pathlib import Path
import re
import stat
import subprocess
import sys
import tempfile
import tomllib

PLANNER = Path(__file__).with_name("Plan-HeadlessHost.py").resolve()
CONFIG = "sixm-server.toml"
REQUIRED = "fixture_rehearsal"


def run(cwd, status, *cmd, stdin=None):
    out = subprocess.run(cmd, cwd=cwd, text=True, input=stdin, capture_output=True, timeout=15)
    if out.returncode != status:
        raise AssertionError(f"unexpected exit {out.returncode}, expected {status}: {out.stdout}{out.stderr}")
    return out.stdout


def planner(cwd, status, *args):
    return run(cwd, status, sys.executable, PLANNER, *args)


def safe_config(workdir, slots, required=""):
    config = workdir / CONFIG
    assert {p.name for p in workdir.iterdir()} == {CONFIG}
    assert stat.S_IMODE(workdir.stat().st_mode) == 0o700
    assert stat.S_IMODE(config.stat().st_mode) == 0o600
    assert tomllib.loads(config.read_text(encoding="ascii")) == {
        "bind": "127.0.0.1", "port": 0, "name": "SixM first host rehearsal",
        "max_players": slots, "ambient": False, "scoped_sync": False, "record": "",
        "perf_every": 0, "assets": False, "lobby": "local", "directory": "",
        "health_port": 0, "http_handlers": False, "dashboard_port": 0,
        "resources": "resources" if required else "", "required_resource": required,
        "server_cfg": "startup.cfg" if required else "",
    }
    return config.read_bytes()


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("--server", required=True, type=lambda p: Path(p).resolve(strict=True))
    args = ap.parse_args()
    with tempfile.TemporaryDirectory(prefix="sixm-first-host-plan-") as tmp:
        root = Path(tmp).resolve()
        preview = planner(root, 0, "--required-resource", REQUIRED, "--slots", "4")
        assert f"ensure {REQUIRED}" in preview and "max_players = 4" in preview
        assert not list(root.iterdir())
        planner(root, 2, "--slots", "17", "--write-sample", root / "bad-slots")
        planner(root, 2, "--required-resource", "../outside", "--write-sample", root / "bad-resource")
        planner(root, 1, "--write-sample", "relative")
        assert not list(root.iterdir())

        bare = root / "bare"
        planner(root, 0, "--write-sample", bare)
        original = safe_config(bare, 2)
        planner(root, 1, "--slots", "16", "--write-sample", bare)
        link = root / "link"
        link.symlink_to(bare, target_is_directory=True)
        planner(root, 1, "--write-sample", link / "no-write")
        planner(root, 1, "--write-sample", link)
        assert safe_config(bare, 2) == original and link.is_symlink()
        run(bare, 0, args.server, "--check-config", CONFIG)
        run(bare, 0, args.server, "--check-host-layout", CONFIG, ".")

        selected = root / "selected"
        planner(root, 0, "--write-sample", selected, "--required-resource", REQUIRED, "--slots", "4")
        selected_config = safe_config(selected, 4, REQUIRED)
        run(selected, 0, args.server, "--check-config", CONFIG)
        run(selected, 1, args.server, "--check-host-layout", CONFIG, ".")
        fixture = selected / "resources" / REQUIRED
        fixture.mkdir(parents=True)
        (fixture / "fxmanifest.lua").write_text(
            "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n", encoding="ascii")
        (fixture / "server.lua").write_text("print('FIRST_HOST_PREPARED_RESOURCE_READY')\n", encoding="ascii")
        (selected / "startup.cfg").write_text(f"ensure {REQUIRED}\n", encoding="ascii")
        result = run(selected, 0, args.server, "--check-host-layout", CONFIG, ".")
        assert "static host layout and required resource declarations passed; startup not tested" in result
        live = run(selected, 0, args.server, "--config", CONFIG, stdin="quit\n")
        assert re.search(r"listening on udp 127\.0\.0\.1:[1-9][0-9]{0,4} \(proto 8,", live)
        assert "FIRST_HOST_PREPARED_RESOURCE_READY" in live
        assert (selected / CONFIG).read_bytes() == selected_config
        print("preview made no files; private bare/required samples and refusal cases passed")
        print("static checks passed; missing resource layout refused until prepared")
        print("owned IPv4 localhost server ran prepared resource marker and quit with exit 0")


if __name__ == "__main__":
    main()
