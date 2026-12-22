#!/usr/bin/env python3
"""How fast client scripts and latent events cross one player's connection, over real UDP on loopback.

One server, one bot on a simulated link (delay, jitter, loss and optionally a bottleneck with a short queue, in both
directions) and one bot on a clean link for it to see. The measured bot downloads a resource's client script, gets one
latent event as fast as the connection allows, then sends one back. Small ordinary events go back and forth all the
while; their round trips show whether bulk data holds them up. Results: docs/sixm/CAPACITY.md.

    cargo build --release -p revived-server -p revived-bot
    python3 bot/soak/throughput.py
    python3 bot/soak/throughput.py --links "80:20:0.05,30:0:0:2000" --bin /path/to/other/build

A link is ONE_WAY_MS:JITTER_MS:LOSS[:KBIT[:QUEUE_MS]]; jitter is plus or minus.
"""
import argparse
import os
import random
import re
import shutil
import subprocess
import time
from concurrent.futures import ThreadPoolExecutor

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
LINKS = "0:0:0,30:5:0,30:5:0.01,30:5:0.05,80:20:0,80:20:0.02,80:20:0.05,150:20:0.02"

SERVER = """
RegisterNetEvent('bench:ready', function() TriggerLatentClientEvent('bench:down', source, 0, string.rep('d', %(down)d)) end)
RegisterNetEvent('bench:up', function(s) TriggerClientEvent('bench:upped', source, #s) end)
RegisterNetEvent('bench:ping', function(t) TriggerClientEvent('bench:pong', source, t) end)
"""
CLIENT = """
local worst, sum, n = 0, 0, 0
local function report(what)
    print('BENCH', what, n > 0 and math.floor(sum / n) or 0, worst)
    worst, sum, n = 0, 0, 0
end
RegisterNetEvent('bench:pong', function(t)
    local ms = GetGameTimer() - t
    worst, sum, n = math.max(worst, ms), sum + ms, n + 1
end)
CreateThread(function() while true do TriggerServerEvent('bench:ping', GetGameTimer()) Wait(200) end end)
AddEventHandler('bench:file', function()
    report('file')
    TriggerServerEvent('bench:ready')
end)
RegisterNetEvent('bench:down', function(s)
    report('down')
    TriggerLatentServerEvent('bench:up', 0, string.rep('u', %(up)d))
end)
RegisterNetEvent('bench:upped', function() report('up') end)
print('BENCH', 'start', 0, 0)
"""


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as f:
        f.write(text)


def manifest(client, server=""):
    return f"fx_version 'cerulean'\ngame 'gta6'\nclient_script '{client}'\n" + (f"server_script '{server}'\n" if server else "")


def run(o, link, port):
    parts = link.split(":")
    ms, jitter, loss = parts[:3]
    out = os.path.join(o.out, link.replace(":", "_"))
    shutil.rmtree(out, ignore_errors=True)
    rng = random.Random(1)
    sizes = {"down": o.event_kib * 1024, "up": o.up_kib * 1024}
    write(f"{out}/resources/bench/fxmanifest.lua", manifest("client.lua", "server.lua"))
    write(f"{out}/resources/bench/client.lua", CLIENT % sizes)
    write(f"{out}/resources/bench/server.lua", SERVER % sizes)
    filler = "".join(rng.choice("abcdefghijklmnop") for _ in range(o.file_kib * 1024))
    write(f"{out}/resources/payload/fxmanifest.lua", manifest("big.lua"))
    write(f"{out}/resources/payload/big.lua", f"TriggerEvent('bench:file')\n-- {filler}\n")
    write(f"{out}/server.cfg", "ensure bench\nensure payload\n")
    write(f"{out}/sixm-server.toml", 'resources = "resources"\nserver_cfg = "server.cfg"\nperf_every = 5\nassets = false\n' + "".join(l + "\n" for l in o.server_config))
    server = subprocess.Popen([os.path.join(o.bin, "revived-server"), "--port", str(port), "--bind", "127.0.0.1"], cwd=out,
                              stdin=subprocess.PIPE, stdout=open(f"{out}/server.log", "w"), stderr=subprocess.STDOUT)
    time.sleep(1)
    base = [os.path.join(o.bin, "revived-bot"), "--server", f"127.0.0.1:{port}"]
    peer = subprocess.Popen(base + ["--name", "peer", "--circle", "0,0,10"], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(0.5)
    args = ["--name", "bench", "--circle", "0,0,20", "--client-scripts", "on", "--latency-ms", ms, "--jitter-ms", jitter, "--loss", loss, "--seed", "1"]
    if len(parts) > 3:
        args += ["--bandwidth-kbit", parts[3]]
    if len(parts) > 4:
        args += ["--queue-ms", parts[4]]
    log = f"{out}/bot.log"
    bot = subprocess.Popen(base + args, stdout=open(log, "w"), stderr=subprocess.STDOUT)
    seen, end = {}, time.time() + o.timeout
    while time.time() < end and "up" not in seen and bot.poll() is None and server.poll() is None:
        time.sleep(0.2)
        for m in re.finditer(r"\[\s*([\d.]+)\].*BENCH\s+(\w+)\s+(\d+)\s+(\d+)", open(log).read()):
            seen[m[2]] = (float(m[1]), int(m[3]), int(m[4]))
    for p in (bot, peer, server):
        p.kill()
        p.wait()
    gaps = [int(g) for g in re.findall(r"worst snapshot gap (\d+) ms", open(log).read())]
    row, before = [], "start"
    for what, kib in (("file", o.file_kib), ("down", o.event_kib), ("up", o.up_kib)):
        if what in seen and before in seen:
            row.append(f"{kib / (seen[what][0] - seen[before][0]):.0f} | {seen[what][1]} / {seen[what][2]}")
        else:
            row.append("timeout | -")
        before = what
    return f"| {link} | {' | '.join(row)} | {max(gaps, default=0)} |"


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--links", default=LINKS)
    ap.add_argument("--file-kib", type=int, default=2048, help="client script to download")
    ap.add_argument("--event-kib", type=int, default=2048, help="latent event to the client")
    ap.add_argument("--up-kib", type=int, default=512, help="latent event to the server")
    ap.add_argument("--timeout", type=float, default=600)
    ap.add_argument("--jobs", type=int, default=4, help="links measured at the same time")
    ap.add_argument("--port", type=int, default=47801)
    ap.add_argument("--bin", default=os.path.join(ROOT, "target", "release"), help="folder with revived-server and revived-bot")
    ap.add_argument("--out", default="/tmp/sixm-throughput")
    ap.add_argument("--server-config", action="append", default=[], help="an extra sixm-server.toml line")
    o = ap.parse_args()
    print("| Link | File (KiB/s) | Event RTT mean / worst (ms) | Latent down (KiB/s) | RTT | Latent up (KiB/s) | RTT | Worst snapshot gap (ms) |")
    print("| --- | --- | --- | --- | --- | --- | --- | --- |")
    links = o.links.split(",")
    with ThreadPoolExecutor(o.jobs) as pool:
        for row in pool.map(run, [o] * len(links), links, range(o.port, o.port + len(links))):
            print(row, flush=True)


if __name__ == "__main__":
    main()
