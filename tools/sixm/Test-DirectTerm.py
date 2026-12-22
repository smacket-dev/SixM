#!/usr/bin/env python3
"""Verify Linux graceful SIGTERM using only our own loopback server and bot."""

import argparse
import os
import pathlib
import queue
import re
import signal
import subprocess
import sys
import tempfile
import threading
import time


class OwnedProcess:
    def __init__(self, argv, cwd, env):
        self.process = subprocess.Popen(
            argv, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True,
        )
        self.lines = queue.Queue()
        threading.Thread(target=self._collect, daemon=True).start()

    def _collect(self):
        with self.process.stdout as stream:
            for line in stream:
                self.lines.put(line.rstrip())
        self.lines.put(None)

    def until(self, needle, timeout=5):
        deadline = time.monotonic() + timeout
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise RuntimeError(f"owned process did not report {needle!r}")
            try:
                line = self.lines.get(timeout=remaining)
            except queue.Empty:
                raise RuntimeError(f"owned process did not report {needle!r}") from None
            if line is None:
                raise RuntimeError(f"owned process exited without reporting {needle!r}")
            if needle in line:
                return line

    def close(self):
        if self.process.poll() is None:
            self.process.kill()
            self.process.wait(timeout=3)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", type=lambda p: pathlib.Path(p).resolve(strict=True), required=True)
    parser.add_argument("--bot", type=lambda p: pathlib.Path(p).resolve(strict=True), required=True)
    args = parser.parse_args()
    if sys.platform != "linux":
        parser.error("this fixture requires Linux")

    # Do not inherit the built-in supervisor's child marker.
    env = dict(os.environ)
    env.pop("SIXM_SUPERVISED", None)
    with tempfile.TemporaryDirectory(prefix="sixm-owned-direct-term-") as tmp:
        root = pathlib.Path(tmp)
        (root / "fixture.toml").write_text(
            'bind = "127.0.0.1"\nport = 0\nlobby = "local"\ndirectory = ""\n'
            'assets = false\nhealth_port = 0\ndashboard_port = 0\nhttp_handlers = false\n'
            'ambient = false\nresources = "resources"\nserver_cfg = "server.cfg"\n',
            encoding="utf-8",
        )
        resource = root / "resources" / "fixture-term"
        resource.mkdir(parents=True)
        (resource / "fxmanifest.lua").write_text(
            "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n", encoding="utf-8",
        )
        (resource / "server.lua").write_text(
            "AddEventHandler('onResourceStop', function(name) "
            "if name == 'fixture-term' then print('synthetic resource stop callback') end end)\n",
            encoding="utf-8",
        )
        (root / "server.cfg").write_text("ensure fixture-term\n", encoding="utf-8")

        server = OwnedProcess([args.server, "--config", "fixture.toml"], root, env)
        bot = None
        try:
            ready = server.until("listening on udp 127.0.0.1:")
            address = re.search(r"listening on udp (127\.0\.0\.1:[1-9][0-9]*) ", ready)
            if address is None:
                raise RuntimeError("owned server did not announce an ephemeral IPv4 loopback port")
            bot = OwnedProcess(
                [args.bot, "--server", address[1], "--local-bind", "127.0.0.1",
                 "--name", "synthetic-term-bot", "--seconds", "15"],
                root, env,
            )
            bot.until("joined as #")
            if server.process.poll() is not None or bot.process.poll() is not None:
                raise RuntimeError("owned server or bot stopped before the termination check")
            # Only signal this live, directly spawned child, never a process group or a supplied PID.
            server.process.send_signal(signal.SIGTERM)
            print(bot.until("session closed: the server shut down"))
            print(server.until("stopping: Server stopping: termination requested"))
            print(server.until("synthetic resource stop callback"))
            if server.process.wait(timeout=4) != 0 or bot.process.wait(timeout=4) != 4:
                raise RuntimeError("expected server clean exit (0) and bot session closed (4)")
            print("owned direct server exit 0; bot received shutdown before timeout, exit 4")
        finally:
            if bot is not None:
                bot.close()
            server.close()


if __name__ == "__main__":
    main()
