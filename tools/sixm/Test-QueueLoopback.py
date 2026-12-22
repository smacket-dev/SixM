#!/usr/bin/env python3
"""Optional Linux smoke: genuine timed bot cancellation and queue order on localhost."""
import argparse
from contextlib import ExitStack
from pathlib import Path
import re
import subprocess
import tempfile
import time


class Process:
    def __init__(self, root, name, argv):
        self.path = root / f"{name}.log"
        with self.path.open("xb") as out:
            self.child = subprocess.Popen(argv, cwd=root, stdout=out, stderr=subprocess.STDOUT,
                                          stdin=subprocess.PIPE, text=True)

    def __enter__(self):
        return self

    def __exit__(self, *_):
        if self.child.poll() is None:
            self.child.kill()
            self.child.wait(timeout=5)
        self.child.stdin.close()

    def read(self):
        with self.path.open("r", encoding="utf-8", errors="replace") as inp:
            data = inp.read(65537)
        assert len(data) <= 65536, "fixture log exceeded bound"
        return data

    def wait(self, pattern, seconds):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            out = self.read()
            found = re.search(pattern, out, re.MULTILINE)
            if found:
                return found
            assert self.child.poll() is None, out
            time.sleep(0.025)
        raise AssertionError(f"{self.path.name} missing {pattern}: {self.read()}")

    def finish(self, seconds):
        assert self.child.wait(timeout=seconds) == 0, self.read()
        assert "done (--seconds reached)" in self.read(), self.read()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--bot", required=True, type=lambda p: Path(p).resolve(strict=True))
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="sixm-queue-loopback-") as temp, ExitStack() as stack:
        root = Path(temp)
        (root / "sixm-server.toml").write_text(
            'bind = "127.0.0.1"\nport = 0\nmax_players = 1\nqueue_size = 2\n'
            'ambient = false\nlobby = "local"\nassets = false\nhttp_handlers = false\n'
            'health_port = 0\ndashboard_port = 0\n', encoding="ascii",
        )
        host = stack.enter_context(Process(root, "server", [args.server, "--config", "sixm-server.toml"]))
        endpoint = host.wait(r"listening on udp (127\.0\.0\.1:[1-9][0-9]{0,4}) \(proto 8,", 5).group(1)

        def bot(name, duration):
            return stack.enter_context(Process(root, name, [
                args.bot, "--server", endpoint, "--local-bind", "127.0.0.1",
                "--name", name, "--identity", root / f"{name}.identity", "--seconds", str(duration),
            ]))

        incumbent = bot("queue_incumbent", 15)
        incumbent.wait(r"joined as #[0-9]+;", 4)
        leaving = bot("queue_cancelled", 6)
        leaving.wait(r"\(queue 1 of 1\)", 4)
        next_up = bot("queue_next", 19)
        next_up.wait(r"\(queue 2 of 2\)", 4)
        leaving.finish(8)
        assert incumbent.child.poll() is None, host.read()
        assert "joined as #" not in leaving.read(), leaving.read()
        next_up.wait(r"\(queue 1 of 1\)", 4)
        assert "joined as #" not in next_up.read(), next_up.read()
        assert incumbent.child.poll() is None, host.read()
        incumbent.finish(16)
        next_up.wait(r"joined as #[0-9]+;", 5)
        next_up.finish(12)
        logs = host.read()
        leave = re.search(r'leave #[0-9]+ "queue_incumbent" \(bye\)', logs)
        join = re.search(r'join  #[0-9]+ "queue_next" ', logs)
        assert leave and join and leave.start() < join.start(), logs
        assert not re.search(r'join  #[0-9]+ "queue_cancelled" ', logs), logs
        host.wait(r'leave #[0-9]+ "queue_next" \(bye\)', 3)
        host.child.stdin.write("quit\n")
        host.child.stdin.flush()
        assert host.child.wait(timeout=5) == 0, host.read()
        print("protocol-8 localhost: waiter exited unadmitted; successor moved 2/2 -> 1/1 while incumbent stayed")
        print("incumbent Bye preceded successor join; successor Bye and server exit 0")


if __name__ == "__main__":
    main()
