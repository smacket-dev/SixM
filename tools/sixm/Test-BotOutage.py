#!/usr/bin/env python3
"""Real same-process UDP bot recovery through a test-owned IPv4 loopback relay."""
import contextlib
import pathlib
import re
import socket
import subprocess
import sys
import tempfile
import time

LOOPBACK = "127.0.0.1"
LOG_LIMIT = 128 * 1024


def run(server, bot):
    with tempfile.TemporaryDirectory(prefix="sixm-bot-outage-") as scratch, contextlib.ExitStack() as cleanup:
        root = pathlib.Path(scratch)
        cfg = root / "outage.toml"
        cfg.write_text('bind = "127.0.0.1"\nport = 0\nmax_players = 2\n'
                       'lobby = "local"\nhealth_port = 0\ndashboard_port = 0\nassets = false\n', encoding="ascii")

        def start(tag, exe, *args):
            log = root / (tag + ".log")
            with log.open("xb") as out:
                proc = subprocess.Popen([exe, *args], cwd=root, stdin=subprocess.PIPE,
                                        stdout=out, stderr=subprocess.STDOUT)

            def reap():
                try:
                    if proc.poll() is None:
                        proc.kill()
                    proc.wait(timeout=3)
                finally:
                    proc.stdin.close()
            cleanup.callback(reap)
            return proc, log

        def read(log):
            with log.open("rb") as stream:
                data = stream.read(LOG_LIMIT + 1)
            if len(data) > LOG_LIMIT:
                raise RuntimeError(f"{log.name}: exceeded diagnostic budget")
            # Only complete lines can establish a marker.
            return data[:data.rfind(b"\n") + 1].decode("utf-8", errors="replace")

        def await_line(log, pattern, seconds, pump=lambda: None, offset=0):
            deadline = time.monotonic() + seconds
            while time.monotonic() < deadline:
                pump()
                m = re.search(pattern, read(log)[offset:], re.MULTILINE)
                if m:
                    return m
                time.sleep(0.005)
            raise RuntimeError(f"{log.name}: missing {pattern!r}\n{read(log)[-2000:]}")

        def udp():
            sock = cleanup.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
            sock.bind((LOOPBACK, 0))
            sock.setblocking(False)
            return sock

        host, host_log = start("server", server, "--config", str(cfg))
        m = await_line(host_log, r"listening on udp 127\.0\.0\.1:(\d{1,5}) \(proto \d+,", 5)
        endpoint = (LOOPBACK, int(m[1]))
        watcher, watcher_log = start("observer", bot, "--server", f"{LOOPBACK}:{endpoint[1]}",
                                     "--local-bind", LOOPBACK, "--name", "Observer", "--seconds", "26")
        watcher_id = await_line(host_log, r'join\s+#(\d+) "Observer"(?:\s|$)', 5)[1]
        front = udp()
        mappings = {}
        forwarding = True
        discarded = [0, 0]

        def receive(sock):
            for _ in range(64):
                try:
                    yield sock.recvfrom(65535)
                except BlockingIOError:
                    break

        def pump():
            for data, client in receive(front):
                if client[0] != LOOPBACK:
                    continue
                if forwarding:
                    if client not in mappings:
                        if len(mappings) == 4:
                            raise RuntimeError("unexpectedly many owned test-link ports")
                        mappings[client] = udp()
                    mappings[client].sendto(data, endpoint)
                else:
                    discarded[0] += 1
            for client, upstream in mappings.items():
                for data, sender in receive(upstream):
                    if sender != endpoint:
                        continue
                    if forwarding:
                        front.sendto(data, client)
                    else:
                        discarded[1] += 1

        guest, guest_log = start("guest", bot, "--server", f"{LOOPBACK}:{front.getsockname()[1]}",
                                 "--local-bind", LOOPBACK, "--name", "Guest", "--seconds", "25", "--rejoin-after", "1")
        roster = rf'\[\({watcher_id}, "Observer"\)\]'
        join = rf'joined as #(\d+); already in: {roster}$'
        guest_id = await_line(guest_log, join, 5, pump)[1]
        await_line(guest_log, rf'peer #{watcher_id} is alive \(health \d+\)$', 4, pump)
        await_line(watcher_log, rf'peer #{guest_id} is alive \(health \d+\)$', 4, pump)

        # Blackhole both directions, leaving the same server, bot, and observer alive.
        watcher_offset, guest_offset = len(read(watcher_log)), len(read(guest_log))
        forwarding = False
        await_line(host_log, rf'leave #{guest_id} "Guest" \(timed out\)$', 13, pump)
        await_line(guest_log, r'session closed: the server stopped answering for 10 s$', 3, pump)
        await_line(watcher_log, rf'event: Leave \{{ id: {guest_id} \}}$', 3, pump, watcher_offset)
        if not all(discarded):
            raise RuntimeError(f"blackhole did not discard real datagrams both ways: {discarded}")
        watcher_offset = len(read(watcher_log))
        forwarding = True
        await_line(guest_log, r'rejoining \(--rejoin-after\), attempt 1$', 5, pump, guest_offset)
        recovered = await_line(guest_log, join, 5, pump, guest_offset)[1]
        if recovered != guest_id or len(mappings) != 2:
            raise RuntimeError(f"expected slot reuse through a fresh bot port; got {recovered}, {len(mappings)} mappings")
        await_line(guest_log, rf'peer #{watcher_id} is alive \(health \d+\)$', 5, pump, guest_offset)
        await_line(watcher_log, rf'peer #{recovered} is alive \(health \d+\)$', 5, pump, watcher_offset)

        await_line(host_log, rf'leave #{recovered} "Guest" \(bye\)$', 17, pump)
        if guest.wait(timeout=5) or watcher.wait(timeout=5):
            raise RuntimeError("bot failed to stop cleanly")
        for log, count in ((guest_log, 2), (watcher_log, 1)):
            transcript = read(log)
            if len(re.findall(r'joined as #\d+;', transcript)) != count or re.search(r'send failed|recv error|refused:', transcript):
                raise RuntimeError(f"{log.name}: unexpected session history\n{transcript[-2000:]}")
        host.stdin.write(b"quit\n")
        host.stdin.flush()
        if host.wait(timeout=5):
            raise RuntimeError("server failed to stop cleanly")
        print(f"PASS: same guest bot recovered after a real UDP blackhole ({discarded[0]} outbound, "
              f"{discarded[1]} inbound discarded); server timeout, new port, reused slot, "
              "fresh snapshots in both directions, all three processes exited 0")


if __name__ == "__main__":
    if len(sys.argv) != 3:
        raise SystemExit("usage: Test-BotOutage.py SERVER_EXECUTABLE BOT_EXECUTABLE")
    run(*(str(pathlib.Path(arg).resolve(strict=True)) for arg in sys.argv[1:]))
