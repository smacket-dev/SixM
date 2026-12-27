#!/usr/bin/env python3
"""Saved entities and entity traffic under load, with the server killed in the middle of it.

One server and a crowd of bots driving up and down a road on a lossy link. A resource keeps cars saved along the road,
moving some and changing their state all the time. The server is killed (SIGKILL) and started again a few times, then
stopped in order and started once more. After every start each car must be there once, with its place and its state of
the same moment, no older than one save round. Two servers run side by side, with scoped_sync and without, so their
traffic can be compared. Guide: docs/sixm/saved-entities.md.

    cargo build --release -p revived-server -p revived-bot
    python3 bot/soak/saved_entities.py
"""
import argparse
import os
import random
import re
import shutil
import signal
import subprocess
import sys
import time
from concurrent.futures import ThreadPoolExecutor

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
ROAD_M = 6000

CITY = """
local CARS, EACH_TICK = %(cars)d, %(changes)d
local cars, made, n = {}, 0, 0
local function put(i, x)
    n = n + 1
    SetEntityCoords(cars[i], x + 0.0, 5.0, 30.0)
    local s = Entity(cars[i]).state
    s.x, s.n = x, n
end
for i = 1, CARS do
    cars[i] = SixM.GetSavedEntity('car' .. i)
    if cars[i] == 0 then
        made = made + 1
        cars[i] = CreateVehicleServerSetter('adder', 'automobile', 0.0, 5.0, 30.0, 0.0)
        SixM.SaveEntity(cars[i], 'car' .. i)
        put(i, i * %(road)d // CARS)
    end
end
CreateThread(function()
    local torn, newest = 0, 0
    for i = 1, CARS do
        while not DoesEntityExist(cars[i]) do Wait(0) end
        local s = Entity(cars[i]).state
        if made == 0 and math.abs(GetEntityCoords(cars[i]).x - s.x) > 0.01 then torn = torn + 1 end
        newest = math.max(newest, s.n or 0)
    end
    n = newest
    print(('SOAK start made=%%d vehicles=%%d torn=%%d newest=%%d'):format(made, #GetAllVehicles(), torn, newest))
    while true do
        Wait(50)
        for _ = 1, EACH_TICK do put(math.random(CARS), math.random(%(road)d)) end
        print('SOAK at ' .. n)
    end
end)
"""


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        f.write(text)


def run(o, scoped, port):
    rng = random.Random(o.seed + scoped)
    out = os.path.join(o.out, "scoped" if scoped else "everyone")
    shutil.rmtree(out, ignore_errors=True)
    write(f"{out}/resources/city/fxmanifest.lua", "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'a.lua'\n")
    write(f"{out}/resources/city/a.lua", CITY % {"cars": o.cars, "changes": o.changes, "road": ROAD_M})
    write(f"{out}/server.cfg", "ensure city\n")
    write(f"{out}/sixm-server.toml", f'resources = "resources"\nserver_cfg = "server.cfg"\nmax_players = {o.bots}\nperf_every = 5\nassets = false\nscoped_sync = {str(scoped).lower()}\n')
    leg = ROAD_M / o.speed
    for i in range(o.bots):
        at = lambda t: ROAD_M * abs((t / leg + 2 * i / o.bots) % 2 - 1)
        write(f"{out}/paths/{i}.txt", "".join(f"{t} {at(t):.1f} 0 30 0 1\n" for t in range(int(2 * leg) + 1)))
    problems, facts, perf = [], [], []

    def start(k):
        log = open(f"{out}/server{k}.log", "w+")
        return log, subprocess.Popen([os.path.join(o.bin, "revived-server"), "--port", str(port), "--bind", "127.0.0.1"], cwd=out,
                                     stdin=subprocess.PIPE, stdout=log, stderr=subprocess.STDOUT)

    last = 0
    for k in range(o.kills + 2):
        log, server = start(k)
        time.sleep(0.5)
        bots = []
        for i in range(o.bots):
            args = ["--name", f"b{i}", "--path", f"{out}/paths/{i}.txt", "--loss", str(o.loss), "--jitter-ms", "10", "--seed", str(i + 1)]
            bots.append(subprocess.Popen([os.path.join(o.bin, "revived-bot"), "--server", f"127.0.0.1:{port}"] + args,
                                         stdout=open(f"{out}/bot{k}-{i}.log", "w"), stderr=subprocess.STDOUT))
            time.sleep(0.05)  # a server takes only so many new connections from one address at a time
        time.sleep(o.seconds + rng.random())
        orderly = k >= o.kills
        if orderly:
            server.send_signal(signal.SIGTERM)
        else:
            server.kill()
        server.wait(20)
        for b in bots:
            b.kill()
            b.wait()
        text = open(log.name).read()
        seen = re.findall(r"perf: (\d+) players.*tick mean (\d+) us.*out (\d+) B/s", text)
        kinds = re.findall(r"by kind: .*entities (\d+), events (\d+)", text)
        if seen:
            perf.append("start {}: {} bots, tick {} us, out {} B/s, of it entities {} and events {}".format(k, *seen[-1], *kinds[-1]))
            if int(seen[-1][0]) != o.bots:
                problems.append(f"start {k}: only {seen[-1][0]} bots stayed")
        m = re.search(r"SOAK start made=(\d+) vehicles=(\d+) torn=(\d+) newest=(\d+)", text)
        if not m:
            problems.append(f"start {k}: the resource never came up")
            break
        made, vehicles, torn, newest = map(int, m.groups())
        if (made, vehicles, torn) != (0 if k else o.cars, o.cars, 0):
            problems.append(f"start {k}: made {made}, {vehicles} vehicles, {torn} torn")
        # The newest change on the disk is from the last save round, or from the very end after an orderly stop.
        allowed = 0 if k == o.kills + 1 else 11 * 20 * o.changes
        if last - newest > allowed:
            problems.append(f"start {k}: {last - newest} changes older than when it stopped")
        facts.append(last - newest if k else 0)
        last = max([int(x) for x in re.findall(r"SOAK at (\d+)", text)] or [newest])
        problems += [f"start {k}: {l.strip()}" for l in text.splitlines() if re.search(r"WARNING|damaged|panicked|script error", l)]
    return scoped, problems, facts, perf


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--bots", type=int, default=32)
    ap.add_argument("--cars", type=int, default=200)
    ap.add_argument("--changes", type=int, default=5, help="cars moved and changed every 50 ms")
    ap.add_argument("--speed", type=float, default=60, help="bots, m/s")
    ap.add_argument("--loss", type=float, default=0.05)
    ap.add_argument("--kills", type=int, default=2)
    ap.add_argument("--seconds", type=float, default=16, help="between two starts")
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--port", type=int, default=47841)
    ap.add_argument("--bin", default=os.path.join(ROOT, "target", "release"), help="folder with revived-server and revived-bot")
    ap.add_argument("--out", default="/tmp/sixm-saved-soak")
    o = ap.parse_args()
    bad = False
    with ThreadPoolExecutor(2) as pool:
        for scoped, problems, lost, perf in pool.map(run, [o] * 2, [True, False], [o.port, o.port + 1]):
            print(f"scoped_sync = {str(scoped).lower()}: changes lost at each start {lost}; {len(problems)} problems")
            print("".join(f"  {p}\n" for p in problems + perf), end="")
            bad |= bool(problems)
    sys.exit(bad)


if __name__ == "__main__":
    main()
