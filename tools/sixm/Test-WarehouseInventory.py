#!/usr/bin/env python3
"""Exercise the optional warehouse example on owned temporary Linux servers."""

import argparse
from pathlib import Path
import queue
import stat
import subprocess
import sys
import tempfile
import threading
import time


RESOURCE = "warehouse-inventory"
MANIFEST = "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n"
CONFIG = (
    'bind = "127.0.0.1"\nport = 0\nlobby = "local"\ndirectory = ""\n'
    'assets = false\nhealth_port = 0\ndashboard_port = 0\nhttp_handlers = false\n'
    'ambient = false\nresources = "resources"\nserver_cfg = "server.cfg"\n'
)


class Host:
    def __init__(self, server, folder):
        self.child = subprocess.Popen(
            [server, "--config", "fixture.toml"], cwd=folder, umask=0o077,
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            encoding="utf-8", errors="replace",
        )
        self.lines = queue.Queue()
        threading.Thread(target=self._collect, daemon=True).start()

    def _collect(self):
        with self.child.stdout as out:
            for line in out:
                self.lines.put(line.rstrip())
        self.lines.put(None)

    def wait_for(self, marker):
        deadline = time.monotonic() + 6
        while True:
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise RuntimeError(f"owned host did not report {marker!r}")
            try:
                line = self.lines.get(timeout=remaining)
            except queue.Empty:
                raise RuntimeError(f"owned host did not report {marker!r}") from None
            if line is None:
                raise RuntimeError(f"owned host exited before {marker!r}")
            if marker in line:
                return line

    def send(self, command):
        self.child.stdin.write(command + "\n")
        self.child.stdin.flush()

    def result(self, command, expected):
        self.send(command)
        actual = self.wait_for("warehouse: ").split("warehouse: ", 1)[1]
        require(actual == expected, f"warehouse response differed from {expected!r}: {actual!r}")

    def quit(self):
        self.send("quit")
        require(self.child.wait(timeout=5) == 0, "owned host did not quit cleanly")

    def __enter__(self):
        return self

    def __exit__(self, *_):
        if self.child.poll() is None:
            self.child.kill()
            self.child.wait(timeout=3)
        self.child.stdin.close()


def require(condition, message):
    if not condition:
        raise RuntimeError(message)


def write_resource(folder, name, program):
    resource = folder / "resources" / name
    resource.mkdir(parents=True, exist_ok=True)
    (resource / "fxmanifest.lua").write_text(MANIFEST, encoding="utf-8")
    (resource / "server.lua").write_text(program, encoding="utf-8")


def prepare(folder, names):
    folder.mkdir()
    (folder / "fixture.toml").write_text(CONFIG, encoding="utf-8")
    (folder / "server.cfg").write_text("".join(f"ensure {n}\n" for n in names), encoding="utf-8")


def journal(folder, name=RESOURCE):
    return folder / "sixm-kvp" / f"{name}.kvp"


def image(path):
    meta = path.stat()
    require(stat.S_ISREG(meta.st_mode) and stat.S_IMODE(meta.st_mode) == 0o600 and meta.st_nlink == 1,
            "unexpected private fixture journal mode")
    data = path.read_bytes()
    require(data.startswith(b"SIXMKVP1") and len(data) <= 4096, "unexpected bounded V1 fixture journal")
    # An unnecessary rewrite would change the inode or timestamps, even if bytes happened to match.
    return data, meta.st_ino, meta.st_mtime_ns


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", type=lambda path: Path(path).resolve(strict=True), required=True)
    args = parser.parse_args()
    if sys.platform != "linux":
        parser.error("this fixture requires Linux")

    source = Path(__file__).resolve().parents[2] / "resources" / RESOURCE / "server.lua"
    example = source.read_text(encoding="utf-8")
    status = "warehouse-stock-status"
    init = "warehouse-stock-init"
    first_move = "warehouse-stock-move 1 bolts shelf reserve 7"
    first_state = "seq=1 notebooks=12/8 bolts=23/27 crates=6/4"
    with tempfile.TemporaryDirectory(prefix="sixm-owned-warehouse-") as tmp:
        base = Path(tmp)
        live = base / "live"
        prepare(live, (RESOURCE, "warehouse-decoy"))
        write_resource(live, RESOURCE, example)
        write_resource(live, "warehouse-decoy", """
if GetResourceKvpString('warehouse:v1:head') == nil then
    assert(SixMCommitResourceKvpBatch({
        {'warehouse:v1:head', 'owned decoy only'},
        {'warehouse:v1:bolts:shelf', '2'},
    }))
end
assert(GetResourceKvpString('warehouse:v1:head') == 'owned decoy only')
""")
        with Host(args.server, live) as first:
            first.wait_for("listening on udp 127.0.0.1:")
            separate = image(journal(live, "warehouse-decoy"))
            first.result(status, "not initialized")
            require(not journal(live).exists(), "status created a stock journal")
            first.result(init, "initialized")
            first.result(status, "seq=0 notebooks=12/8 bolts=30/20 crates=6/4")
            first.result("warehouse-stock-move 1 crates shelf reserve 99", "insufficient stock")
            first.result(first_move, "applied")
            first.result(status, first_state)
            unchanged = image(journal(live))
            for cmd, expected in [
                (init, "already initialized"),
                (first_move, "already applied"),
                ("warehouse-stock-move 1 bolts shelf reserve 8", "sequence conflict"),
                ("warehouse-stock-move 3 bolts shelf reserve 1", "sequence gap"),
                ("warehouse-stock-move 02 crates shelf reserve 1", "usage: warehouse-stock-move <seq> <item> <from> <to> <qty>"),
            ]:
                first.result(cmd, expected)
                require(image(journal(live)) == unchanged, "rejected or replayed command changed journal")
            first.send("stop warehouse-inventory")
            first.wait_for("stopped warehouse-inventory")
            first.send("ensure warehouse-inventory")
            first.wait_for("started warehouse-inventory")
            first.result(status, first_state)
            require(image(journal(live)) == unchanged, "resource reload changed journal")
            first.quit()

        with Host(args.server, live) as second:
            second.wait_for("listening on udp 127.0.0.1:")
            second.result(status, first_state)
            second.result(first_move, "already applied")
            require(image(journal(live)) == unchanged, "fresh process replay changed journal")
            second.result("warehouse-stock-move 2 crates reserve shelf 2", "applied")
            second.result(status, "seq=2 notebooks=12/8 bolts=23/27 crates=8/2")
            changed = image(journal(live))
            require(changed[0] != unchanged[0], "new legitimate move did not persist")
            second.result(first_move, "stale sequence")
            require(image(journal(live)) == changed, "old replay changed journal")
            require(image(journal(live, "warehouse-decoy")) == separate, "unrelated resource namespace changed")
            second.quit()
        print("owned 127.0.0.1 hosts: conserved transfers, exact/latest/stale replay rules, clean resource and process restarts, decoy journal intact")

        balances = """
for _, item in ipairs({{'notebooks', 12, 8}, {'bolts', 30, 20}, {'crates', 6, 4}}) do
    SetResourceKvp('warehouse:v1:' .. item[1] .. ':shelf', tostring(item[2]))
    SetResourceKvp('warehouse:v1:' .. item[1] .. ':reserve', tostring(item[3]))
end
"""
        for label, seed in [
            ("partial", "SetResourceKvp('warehouse:v1:bolts:shelf', '30')\n"),
            ("wrong-type", "SetResourceKvpInt('warehouse:v1:head', 1)\n" + balances),
            ("extra-key", "SetResourceKvp('warehouse:v1:head', '1|0')\n"
             "SetResourceKvp('warehouse:v2:fixture', 'old fixture marker')\n" + balances),
        ]:
            folder = base / label
            prepare(folder, (RESOURCE,))
            write_resource(folder, RESOURCE, seed)
            with Host(args.server, folder) as authored:
                authored.wait_for("listening on udp 127.0.0.1:")
                authored.quit()
            original = image(journal(folder))
            # Only test-owned scripts are replaced, while the seed host is stopped.
            write_resource(folder, RESOURCE, example)
            with Host(args.server, folder) as verify:
                verify.wait_for("listening on udp 127.0.0.1:")
                verify.result(status, "invalid state")
                verify.result(init, "invalid state")
                verify.result(first_move, "invalid state")
                require(image(journal(folder)) == original, f"{label}: refused commands changed the fixture journal")
                verify.quit()
            require(image(journal(folder)) == original, f"{label}: shutdown changed the fixture journal")
        print("owned partial, wrong-type and extra-key V1 fixtures stayed byte-for-byte unchanged; all hosts exited cleanly")


if __name__ == "__main__":
    main()
