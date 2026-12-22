#!/usr/bin/env python3
"""B107: replay a recorded session with bots.

    python3 bot/replay/replay.py DIR [--server 127.0.0.1:7777] [--password PW] [--bot PATH] [--loop]
                                     [--prefix "rec "] [--dry-run]

DIR is a folder written by `revived-server --record` (one `<nn>-<name>.path` file per player stint) or any
folder of path files. Each file becomes one revived-bot, started when its first keyframe comes round
(times are seconds since the recording started, so the bots are as far apart in time as the players were),
and leaving cleanly when its path ends, as the player did. With --loop the bots keep looping their path
instead of leaving. Bot names are the recorded names with --prefix in front (default "rec "), cut to the
protocol's 31 bytes. Ctrl+C stops every bot.
"""
import argparse
import glob
import os
import signal
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
MAX_NAME = 31


def read_track(path):
    """(name, first t, last t, keyframes) of one path file; name from the '# name:' header or the file name."""
    name, first, last, keys = None, None, None, 0
    with open(path, encoding="utf-8", errors="replace") as f:
        for line in f:
            if line.startswith("# name:"):
                name = line[len("# name:"):].strip()
            body = line.split("#", 1)[0].split()
            if not body:
                continue
            t = float(body[0])
            first = t if first is None else first
            last, keys = t, keys + 1
    if name is None:
        base = os.path.splitext(os.path.basename(path))[0]
        name = base.split("-", 1)[1] if base[:2].isdigit() and "-" in base else base
    return name, first, last, keys


def cut(name):
    b = name.encode("utf-8")[:MAX_NAME]
    return b.decode("utf-8", errors="ignore")


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("dir")
    ap.add_argument("--server", default="127.0.0.1:7777")
    ap.add_argument("--password", default="")
    ap.add_argument("--bot", default=os.path.join(ROOT, "target", "release", "revived-bot"))
    ap.add_argument("--prefix", default="rec ")
    ap.add_argument("--loop", action="store_true", help="keep looping instead of leaving at the path's end")
    ap.add_argument("--dry-run", action="store_true", help="print the plan, start nothing")
    a = ap.parse_args()

    tracks = []
    for p in sorted(glob.glob(os.path.join(a.dir, "*.path"))):
        name, first, last, keys = read_track(p)
        if keys < 2:
            print(f"skip {os.path.basename(p)}: {keys} keyframe(s)")
            continue
        tracks.append((first, last, p, cut(a.prefix + name)))
    if not tracks:
        print(f"no replayable .path files in {a.dir}")
        return 2
    tracks.sort()
    t0 = tracks[0][0]
    # Two stints of one player must not share a name while both are in (the server would take over).
    used = {}
    plan = []
    for first, last, p, name in tracks:
        n = name
        k = 2
        while n in used and used[n] > first:
            n = cut(f"{name}~{k}")
            k += 1
        used[n] = last
        plan.append((first - t0, last - first, p, n))
    for start, dur, p, n in plan:
        print(f"{start:8.1f} s  {dur:7.1f} s  {n!r:34} {os.path.basename(p)}")
    if a.dry_run:
        return 0

    procs = []
    t_start = time.monotonic()
    try:
        for start, dur, p, n in plan:
            wait = t_start + start - time.monotonic()
            if wait > 0:
                time.sleep(wait)
            args = [a.bot, "--server", a.server, "--name", n, "--path", p]
            if a.password:
                args += ["--password", a.password]
            if not a.loop:
                # The bot samples from its first keyframe and leaves after the path's length.
                args += ["--seconds", f"{max(dur, 0.1):.3f}"]
            procs.append((n, subprocess.Popen(args)))
        codes = [(n, pr.wait()) for n, pr in procs]
    except KeyboardInterrupt:
        for _, pr in procs:
            if pr.poll() is None:
                pr.send_signal(signal.SIGINT)
        for _, pr in procs:
            try:
                pr.wait(timeout=5)
            except subprocess.TimeoutExpired:
                pr.kill()
        return 130
    bad = [(n, c) for n, c in codes if c != 0]
    for n, c in bad:
        print(f"bot {n!r} exited {c}")
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
