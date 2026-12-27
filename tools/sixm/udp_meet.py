#!/usr/bin/env python3
"""Let a bot on one machine reach a SixM server on another when neither has an open port (two CI runners, say).

    udp_meet.py find --port 7777 --out me.txt         # this port's public address, as STUN servers see it
    udp_meet.py open --port 7777 --peer peer.txt      # server side: open the way to the peer, then start the server on 7777
    udp_meet.py join --port 7001 --peer peer.txt --listen 7777   # player side: pass 127.0.0.1:7777 on to the peer

It works where one local port keeps one public port for every destination. The server answers from its own socket and
sees the player's public address. Addresses are written to files only and never printed.
"""
import argparse
import os
import select
import socket
import struct
import sys
import time

STUN = [("stun.l.google.com", 19302), ("stun.cloudflare.com", 3478)]
HELLO, READY = b"sixm-meet hello", b"sixm-meet ready"


def udp(port, host="0.0.0.0"):
    s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    s.bind((host, port))
    s.settimeout(1)
    return s


def stun(sock, server):
    """RFC 8489 Binding request; returns (address, port) from XOR-MAPPED-ADDRESS."""
    to = socket.getaddrinfo(*server, socket.AF_INET, socket.SOCK_DGRAM)[0][4]
    for _ in range(5):
        tid = os.urandom(12)
        sock.sendto(struct.pack("!HHI", 1, 0, 0x2112A442) + tid, to)
        try:
            data, _ = sock.recvfrom(2048)
        except (TimeoutError, ConnectionResetError):
            continue
        if len(data) < 20 or data[8:20] != tid or data[:2] != b"\x01\x01":
            continue
        at = 20
        while at + 4 <= len(data):
            kind, size = struct.unpack_from("!HH", data, at)
            if kind == 0x20 and size >= 8:
                port, ip = struct.unpack_from("!HI", data, at + 6)
                return socket.inet_ntoa(struct.pack("!I", ip ^ 0x2112A442)), port ^ 0x2112
            at += 4 + (size + 3) // 4 * 4
    raise SystemExit(f"no STUN answer from {server[0]}")


def find(a):
    for port in range(a.port, a.port + a.tries):
        with udp(port) as s:
            (ip, public), (ip2, public2) = (stun(s, server) for server in STUN)
        if (ip, public) == (ip2, public2):
            with open(a.out, "w") as f:
                f.write(f"{ip}:{public}")
            print(port)
            return
        print(f"port {port} has another public {'port' if ip == ip2 else 'address'} per destination", file=sys.stderr)
    raise SystemExit("this machine can't be reached this way")


def peer(path):
    with open(path) as f:
        ip, port = f.read().strip().rsplit(":", 1)
    return ip, int(port)


def meet(sock, to, seconds=90):
    """Both sides send until each knows its own datagrams arrive. True once this side has heard READY."""
    end, heard, ready_at = time.monotonic() + seconds, False, None
    while time.monotonic() < end:
        sock.sendto(READY if heard else HELLO, to)
        try:
            data, _ = sock.recvfrom(2048)
            heard = heard or data in (HELLO, READY)
            if data == READY and ready_at is None:
                ready_at = time.monotonic()
        except (TimeoutError, ConnectionResetError):
            pass
        if ready_at and time.monotonic() - ready_at > 2:
            return
        time.sleep(0.2)
    raise SystemExit("the other machine's datagrams never arrived")


def join(a):
    out, to = udp(a.port), peer(a.peer)
    meet(out, to)
    here, player = udp(a.listen, "127.0.0.1"), None
    print("way open", flush=True)
    end, passed = time.monotonic() + a.seconds, [0, 0]
    while time.monotonic() < end:
        for s in select.select([here, out], [], [], 1)[0]:
            try:
                data, source = s.recvfrom(65535)
            except ConnectionResetError:
                continue
            if s is here:
                player = source
                out.sendto(data, to)
                passed[0] += 1
            elif source == to and player and not data.startswith(b"sixm-meet"):
                here.sendto(data, player)
                passed[1] += 1
        if player is None:
            out.sendto(READY, to)  # keep the way open until the player comes
            time.sleep(0.2)
    print(f"datagrams to the server {passed[0]}, back {passed[1]}")


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("mode", choices=["find", "open", "join"])
    ap.add_argument("--port", type=int, required=True)
    ap.add_argument("--out")
    ap.add_argument("--tries", type=int, default=1, help="find: go on to the next ports; prints the one that works")
    ap.add_argument("--peer")
    ap.add_argument("--listen", type=int)
    ap.add_argument("--seconds", type=float, default=600)
    a = ap.parse_args()
    if a.mode == "find":
        find(a)
    elif a.mode == "open":
        meet(udp(a.port), peer(a.peer))
        print("way open")
    else:
        join(a)


if __name__ == "__main__":
    sys.exit(main())
