#!/usr/bin/env python3
"""Exercise a normal planned restart and quit with a real Linux server."""

import argparse
import os
from pathlib import Path
from queue import Empty, Queue
import signal
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Thread
from time import monotonic


LUA = """local previous = GetResourceKvpInt('stop-count')
print('SIXM_KVP_LOADED=' .. previous)
AddEventHandler('onResourceStop', function(name)
    if name == GetCurrentResourceName() and previous == 0 then
        SetResourceKvpIntNoSync('stop-count', 1)
        print('SIXM_KVP_STOP_QUEUED=1')
    end
end)
"""


def await_markers(lines, *markers, timeout=12):
    pending = set(markers)
    deadline = monotonic() + timeout
    while pending:
        remaining = deadline - monotonic()
        if remaining <= 0:
            raise RuntimeError(f"timed out waiting for {sorted(pending)}")
        try:
            line = lines.get(timeout=remaining)
        except Empty:
            raise RuntimeError(f"timed out waiting for {sorted(pending)}") from None
        if line is None:
            raise RuntimeError(f"server output ended before {sorted(pending)}")
        # Readiness and supervisor lines are prefixes of longer log lines;
        # synthetic numeric markers must match the final token exactly.
        pending = {
            marker for marker in pending
            if not (line.rstrip().endswith(" " + marker)
                    if marker.startswith("SIXM_KVP_") else marker in line)
        }


def exercise(binary, root):
    resource = root / "resources" / "restart-probe"
    resource.mkdir(parents=True)
    (resource / "fxmanifest.lua").write_text(
        "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n",
        encoding="utf-8",
    )
    (resource / "server.lua").write_text(LUA, encoding="utf-8")
    (root / "server.cfg").write_text("ensure restart-probe\n", encoding="utf-8")
    config = root / "sixm-server.toml"
    config.write_text(
        'bind = "127.0.0.1"\nport = 0\nlobby = "local"\ndirectory = ""\n'
        'assets = false\nhttp_handlers = false\nhealth_port = 0\ndashboard_port = 0\n'
        'resources = "resources"\nserver_cfg = "server.cfg"\nrecord = ""\n'
        'required_resource = "restart-probe"\n',
        encoding="utf-8",
    )
    with subprocess.Popen(
        [str(binary), "--supervise", "--max-failures", "1", "--config", str(config)],
        cwd=root, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT, encoding="utf-8", errors="replace",
        start_new_session=True,
    ) as proc:
        lines = Queue()

        def pump():
            try:
                for line in proc.stdout:
                    lines.put(line)
            finally:
                lines.put(None)

        def command(line):
            proc.stdin.write(line + "\n")
            proc.stdin.flush()

        reader = Thread(target=pump, daemon=True)
        completed = False
        try:
            reader.start()
            ready = "listening on udp 127.0.0.1:"
            await_markers(lines, "SIXM_KVP_LOADED=0", ready)
            command("restart_server 1s synthetic-persistence-drill")
            await_markers(lines, "SIXM_KVP_STOP_QUEUED=1", "supervisor: planned restart; starting the server again")
            await_markers(lines, "SIXM_KVP_LOADED=1", ready)
            command("quit")
            await_markers(lines, "supervisor: the server stopped (quit); not restarting")
            if proc.wait(timeout=12) != 0:
                raise RuntimeError("supervisor did not exit successfully")
            if (root / "crash-reports").exists():
                raise RuntimeError("normal lifecycle unexpectedly created crash reports")
            completed = True
        finally:
            if not completed:
                # The test owns the process group created by start_new_session.
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                proc.wait(timeout=5)
            if reader.ident is not None:
                reader.join(timeout=5)
    print("PASS: normal resource stop persisted KVP across supervised restart and quit")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server_binary", type=Path)
    args = parser.parse_args()
    if sys.platform != "linux":
        parser.error("this fixture runs only on Linux")
    binary = args.server_binary.resolve(strict=True)
    with TemporaryDirectory(prefix="sixm-supervised-kvp-") as folder:
        exercise(binary, Path(folder))


if __name__ == "__main__":
    main()
