#!/usr/bin/env python3
"""B106: bot soak / stress run against a local revived-server.

Starts revived-server (ambient on) and keeps a crowd of revived-bot processes around it for --minutes,
with churn: bots crash (process killed, no Bye), leave cleanly (--seconds), and come back, some under the same
name (a restarted client). The mix: walkers, client-shaped drivers, shooters, die/respawn, outfits,
bad links (loss/jitter), one ambient host, and extra joiners past max_players.

    python3 bot/soak/soak.py [--minutes 10] [--bots 16] [--max-players N] [--port 47777] [--seed 1] [--out DIR] [--loopback-source]

SixM v0.3 (protocol 22): the server gets a sixm-server.toml in --out with max_players = --max-players (default: --bots,
1..128) and perf_every = 10, and the summary adds its tick times and traffic from those perf lines.

Use --loopback-source to bind every bot to IPv4 loopback, including overflow probes.

Prints a summary (and writes summary.txt plus every log to --out): server CPU and memory, joins/leaves by
reason, refusals by reason, bot exit codes, worst state age and unacked packets per bot, lines that look
wrong (panic, send failed, recv error, SixM v0.8: any anticheat finding). Exit code 1 if anything looks wrong.
"""
import argparse
import collections
import os
import random
import re
import subprocess
import sys
import time

ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
REL = os.path.join(ROOT, "target", "release")
EXE = ".exe" if os.name == "nt" else ""
SERVER, BOT = (os.path.join(REL, name + EXE) for name in ("revived-server", "revived-bot"))
# --entities and --restart-every: a server script that keeps making, moving and deleting entities, and one that is restarted.
CHURN_LUA = """
local want, kinds, live, made = @WANT@, { CreateVehicle, CreatePed, CreateObject }, {}, 0
SetTimeout(0, function() print('entity soak: ' .. want .. ' entities') end)
CreateThread(function()
    while true do
        for _ = 1, 4 do
            if #live >= want then
                local e = table.remove(live, 1)
                if DoesEntityExist(e) then DeleteEntity(e) end
            end
            local x, y, e = math.random(0, 300) + 0.0, math.random(0, 300) + 0.0
            local kind = made % 3
            if kind == 0 then e = CreateVehicle(GetHashKey('buffalo'), x, y, 5.0, 0.0, true, true)
            elseif kind == 1 then e = CreatePed(4, GetHashKey('a_m_y_hipster_01'), x, y, 5.0, 0.0, true, true)
            else e = CreateObject(GetHashKey('prop_barrel_01a'), x, y, 5.0, true, true, false) end
            if e and e ~= 0 then live[#live + 1] = e; made = made + 1 end
        end
        for i = 1, #live, 10 do
            if DoesEntityExist(live[i]) then
                SetEntityCoords(live[i], math.random(0, 300) + 0.0, math.random(0, 300) + 0.0, 5.0)
                Entity(live[i]).state:set('fuel', math.random(0, 100), true)
            end
        end
        GlobalState.made = made
        Wait(200)
    end
end)
RegisterCommand('soak_entities', function() print('ENTITIES live ' .. #live .. ' made ' .. made) end, true)
"""
CYCLE_LUA = """
local kept = {}
for i = 1, 2000 do kept[i] = { i, tostring(i) } end
AddEventHandler('playerDropped', function() kept[1] = source end)
AddStateBagChangeHandler('fuel', nil, function() end)
CreateThread(function() while true do Wait(100) TriggerClientEvent('soak:tick', -1, #kept) end end)
SetTimeout(0, function()
    for i = 1, 20 do CreateVehicle(GetHashKey('buffalo'), 400.0 + i * 5, 0.0, 5.0, 0.0, true, true) end
end)
"""


def windows_stat(pid):
    """Sample the server's cumulative CPU seconds and working set in MiB."""
    import ctypes as c
    from ctypes import wintypes as w

    class Counters(c.Structure):
        _fields_ = [("cb", w.DWORD), ("faults", w.DWORD),
                    ("peak", c.c_size_t), ("working_set", c.c_size_t),
                    ("remaining", c.c_size_t * 6)]

    kernel = c.WinDLL("kernel32", use_last_error=True)
    kernel.OpenProcess.restype = w.HANDLE
    handle = w.HANDLE(kernel.OpenProcess(0x0400 | 0x0010, False, pid))
    if not handle:
        raise c.WinError(c.get_last_error())
    try:
        times = (c.c_ulonglong * 4)()
        counters = Counters()
        counters.cb = c.sizeof(counters)
        if not kernel.GetProcessTimes(handle, *(c.byref(times, i * 8) for i in range(4))):
            raise c.WinError(c.get_last_error())
        if not kernel.K32GetProcessMemoryInfo(handle, c.byref(counters), counters.cb):
            raise c.WinError(c.get_last_error())
        return (times[2] + times[3]) / 10_000_000, counters.working_set / (1024 * 1024)
    finally:
        kernel.CloseHandle(handle)


def proc_stat(pid):
    """Return cumulative CPU seconds and resident memory in MiB."""
    if os.name == "nt":
        return windows_stat(pid)
    try:
        with open(f"/proc/{pid}/stat") as f:
            parts = f.read().rsplit(")", 1)[1].split()
        ticks = os.sysconf("SC_CLK_TCK")
        cpu = (int(parts[11]) + int(parts[12])) / ticks
        with open(f"/proc/{pid}/status") as f:
            rss = next(int(l.split()[1]) for l in f if l.startswith("VmRSS")) / 1024
        return cpu, rss
    except (OSError, StopIteration):
        return 0.0, 0.0


class Bot:
    def __init__(self, name, args, log_path, kind):
        self.name, self.kind, self.log_path = name, kind, log_path
        # The child retains its own handle. Keeping one open in the parent for
        # every completed run eventually exhausts Windows file descriptors.
        with open(log_path, "w") as log:
            self.p = subprocess.Popen([BOT] + args, stdout=log, stderr=subprocess.STDOUT)
        self.started = time.time()
        self.killed = False


def place(layout, slot, bots):
    """Where a slot's bot walks its circle, metres."""
    if layout == "clustered":  # everyone within a city block: the worst case for the server
        side = max(1, round(bots ** 0.5))
        return (slot % side) * 8.0, (slot // side) * 8.0
    if layout == "spread":  # 8 groups along a line, 1.5 km apart: most players are out of each other's radius
        group = slot * 8 // bots
        return group * 1500.0 + (slot % 4) * 20.0, (slot // 4 % 8) * 20.0
    return (slot % 4) * 60.0, (slot // 4) * 60.0  # "rows": as in the soaks before protocol 30


def bot_args(rng, name, port, slot, kind, bad_share, at):
    a = ["--server", f"127.0.0.1:{port}", "--name", name, "--seed", str(rng.randint(1, 1 << 30))]
    cx, cy = at
    a += ["--circle", f"{cx},{cy},30", "--speed", str(rng.choice([1.5, 4.0, 8.0]))]
    if kind == "driver":
        a += ["--vehicle", "b779a091", "--drive-from", "2", "--drive-to", "100000", "--speed", "18",
              "--vehicle-shape", rng.choice(["client", "client", "bot"]), "--vehicle-colours", "12,0,111,156"]
    elif kind == "shooter":
        a += ["--weapon", "1b06d571", "--shoot-every", str(rng.choice([0.1, 0.5, 2.0]))]
    elif kind == "dier":
        a += ["--die-at", str(rng.randint(5, 30)), "--respawn-after", str(rng.randint(3, 10))]
    elif kind == "host":
        a += ["--ambient-host", "40"]
    if rng.random() < 0.5:
        a += ["--outfit", "1:2,3:4,5:6,7:8,9:10,11:12"]
    if rng.random() < bad_share:
        a += ["--loss", str(rng.choice([0.05, 0.15, 0.3])), "--latency-ms", str(rng.choice([20, 80, 200])),
              "--jitter-ms", str(rng.choice([0, 20, 60]))]
    if rng.random() < 0.3:
        a += ["--chat", "hello from " + name]
    return a


def main():
    global BOT
    ap = argparse.ArgumentParser()
    ap.add_argument("--minutes", type=float, default=10)
    ap.add_argument("--bots", type=int, default=16)
    ap.add_argument("--layout", choices=["rows", "clustered", "spread"], default="rows", help="where the bots are")
    ap.add_argument("--config", action="append", default=[], help="another line for the server's sixm-server.toml")
    ap.add_argument("--long-names", action="store_true", help="pad names to 24 bytes, so a full server's Welcome roster splits")
    ap.add_argument("--max-players", type=int, default=None, help="server player limit (default: --bots)")
    ap.add_argument("--port", type=int, default=47777)
    ap.add_argument("--loopback-source", action="store_true", help="bind every bot source socket to 127.0.0.1")
    ap.add_argument("--seed", type=int, default=1)
    ap.add_argument("--churn", type=float, default=3.0, help="seconds between churn actions")
    ap.add_argument("--out", default="/tmp/revived-soak")
    ap.add_argument("--server", default=SERVER, help="the server program, such as a release's sixm-server")
    ap.add_argument("--bot", default=BOT)
    ap.add_argument("--entities", type=int, default=0, help="a server script keeps this many entities, replacing 20 a second")
    ap.add_argument("--restart-every", type=float, default=0, help="restart a resource with entities, timers and handlers this often, seconds")
    ap.add_argument("--bad-links", type=float, default=0.4, help="share of bots on a lossy, jittery link")
    o = ap.parse_args()
    o.server, BOT = os.path.abspath(o.server), os.path.abspath(o.bot)
    local_bind = ["--local-bind", "127.0.0.1"] if o.loopback_source else []
    rng = random.Random(o.seed)
    os.makedirs(o.out, exist_ok=True)
    o.max_players = o.max_players or o.bots
    if not 1 <= o.max_players <= 128:
        ap.error("--max-players must be 1..128")
    with open(os.path.join(o.out, "sixm-server.toml"), "w") as f:
        f.write(f"max_players = {o.max_players}\nperf_every = 10\n" + "".join(l + "\n" for l in o.config))
    if o.entities or o.restart_every:
        resources = {"entities": CHURN_LUA.replace("@WANT@", str(o.entities)), "cycle": CYCLE_LUA}
        for name, lua in resources.items():
            folder = os.path.join(o.out, "resources", name)
            os.makedirs(folder, exist_ok=True)
            with open(os.path.join(folder, "fxmanifest.lua"), "w") as f:
                f.write("fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n")
            with open(os.path.join(folder, "server.lua"), "w") as f:
                f.write(lua)
        with open(os.path.join(o.out, "server.cfg"), "w") as f:
            f.write(("ensure entities\n" if o.entities else "") + ("ensure cycle\n" if o.restart_every else ""))
        with open(os.path.join(o.out, "sixm-server.toml"), "a") as f:
            f.write('resources = "resources"\nserver_cfg = "server.cfg"\n')
    srv_log = open(os.path.join(o.out, "server.log"), "w")
    srv = subprocess.Popen([o.server, "--port", str(o.port), "--bind", "127.0.0.1", "--ambient"],
                           stdin=subprocess.PIPE, stdout=srv_log, stderr=subprocess.STDOUT, cwd=o.out)
    time.sleep(0.5)
    kinds = ["walker", "driver", "shooter", "dier", "walker", "driver"]
    bots, finished, n, gone = {}, [], 0, {}
    samples = []

    def spawn(slot, name=None, kind=None):
        nonlocal n
        n += 1
        kind = kind or ("host" if slot == 0 else kinds[slot % len(kinds)])
        name = name or f"{kind[:3]}{slot}-{n}"
        if o.long_names:
            name = name.ljust(24, "x")[:24]
        args = bot_args(rng, name, o.port, slot, kind, o.bad_links, place(o.layout, slot, o.bots)) + local_bind
        if rng.random() < 0.3:
            args += ["--seconds", str(rng.randint(10, 90))]
        bots[slot] = Bot(name, args, os.path.join(o.out, f"bot-{n:04d}-{name}.log"), kind)

    for s in range(o.bots):
        spawn(s)
        time.sleep(0.05)
    end = time.time() + o.minutes * 60
    next_churn, next_sample = time.time() + o.churn, time.time()
    next_restart = time.time() + o.restart_every if o.restart_every else float("inf")
    extra = []
    while time.time() < end and srv.poll() is None:
        now = time.time()
        for s, b in list(bots.items()):
            if b.p.poll() is not None:
                finished.append(b)
                del bots[s]
                gone[s] = now
        for s, t in list(gone.items()):
            if now - t >= 1.0:  # a person takes a moment to rejoin; no tight loop on Full
                del gone[s]
                spawn(s)
        if now >= next_churn:
            next_churn = now + o.churn * rng.uniform(0.5, 1.5)
            s = rng.randrange(o.bots)
            b = bots.get(s)
            if b is None:
                continue
            act = rng.random()
            if act < 0.4:  # crash, then the same name comes back (restarted client)
                b.p.kill(); b.p.wait(); b.killed = True
                finished.append(b)
                time.sleep(rng.choice([1.2, 2.0, 4.0]))  # a larp restart takes far longer
                spawn(s, name=b.name, kind=b.kind)
            elif act < 0.6:  # crash, a new player takes the slot
                b.p.kill(); b.p.wait(); b.killed = True
                finished.append(b)
                spawn(s)
            elif act < 0.75:  # one past max_players: should be refused Full
                eb = Bot(f"extra{n}", ["--server", f"127.0.0.1:{o.port}", "--name", f"extra{n}", "--seconds", "5"] + local_bind,
                         os.path.join(o.out, f"extra-{n:04d}.log"), "extra")
                n += 1
                extra.append(eb)
        if now >= next_restart:
            next_restart = now + o.restart_every
            srv.stdin.write(b"restart cycle\n" + (b"soak_entities\nresmon\n" if o.entities else b"resmon\n"))
            srv.stdin.flush()
        if now >= next_sample:
            next_sample = now + 5
            try:
                samples.append((now,) + proc_stat(srv.pid))
            except OSError as error:
                # Still clean up children if the server exited during sampling.
                print(f"Server counters unavailable: {error}", file=sys.stderr)
        time.sleep(0.1)
    srv_dead = srv.poll()
    for b in bots.values():
        b.p.kill(); b.p.wait(); b.killed = True
        finished.append(b)
    for b in extra:
        b.p.wait()
    if srv_dead is None:
        try:
            srv.stdin.write(b"quit\n"); srv.stdin.flush()
            srv.wait(5)
        except (BrokenPipeError, subprocess.TimeoutExpired):
            srv.kill()
            srv.wait()
            srv_dead = srv.returncode
        if srv.returncode:
            srv_dead = srv.returncode
    srv_log.close()
    report(o, finished, extra, samples, srv_dead)


BAD = re.compile(r"panic|send failed|send to .* failed|recv error|thread .* panicked", re.I)
# SixM v0.8: an anticheat judgement line ("anticheat: <check> #<id> ..."), not the startup settings line.
CHEAT = re.compile(r"anticheat: (speed|teleport|health|weapons|entities|events) #\d+")


PERF = re.compile(r"perf: (\d+) players, (\d+) ticks in ([\d.]+) s, tick mean (\d+) us p99 (\d+) us max (\d+) us, (\d+) late, "
                  r"out (\d+) B/s (\d+) pkt/s, in (\d+) B/s (\d+) pkt/s; window p50 (\d+) us p95 (\d+) us")


def perf_summary(srv_text):
    """SixM v0.3: the server's perf lines over the run: players, tick time, late ticks, UDP payload traffic."""
    rows = [tuple(float(x) for x in m.groups()) for m in PERF.finditer(srv_text)]
    if not rows:
        return ["perf: no perf lines"]
    pl = [r[0] for r in rows]
    ticks = sum(r[1] for r in rows)
    secs = sum(r[2] for r in rows)
    mean = sum(r[3] * r[1] for r in rows) / max(ticks, 1)
    full = [r for r in rows if r[0] == max(pl)]
    out = sorted(r[7] for r in rows)
    p95, p99 = sorted(r[12] for r in rows), sorted(r[4] for r in rows)
    return [
        f"perf: {len(rows)} windows, players min {min(pl):.0f} mean {sum(pl) / len(pl):.1f} max {max(pl):.0f}; "
        f"{ticks / max(secs, 1):.1f} ticks/s, tick mean {mean:.0f} us, worst window p99 {max(r[4] for r in rows):.0f} us, "
        f"max {max(r[5] for r in rows):.0f} us, {sum(r[6] for r in rows):.0f} late",
        f"perf windows of 10 s, tick work: p95 median {p95[len(p95) // 2]:.0f} us, worst {p95[-1]:.0f} us; "
        f"p99 median {p99[len(p99) // 2]:.0f} us, worst {p99[-1]:.0f} us",
        f"perf traffic: out mean {sum(out) / len(out):.0f} B/s (median {out[len(out) // 2]:.0f}, peak {out[-1]:.0f}), "
        f"{sum(r[8] for r in rows) / len(rows):.0f} pkt/s; in mean {sum(r[9] for r in rows) / len(rows):.0f} B/s; "
        f"at the most players seen ({max(pl):.0f}): out mean {sum(r[7] for r in full) / len(full):.0f} B/s over {len(full)} windows",
    ]


QUEUES = re.compile(r"perf queues: .*?; reliable total \d+/(\d+) max-one \d+/(\d+)")
KINDS = re.compile(r"perf sent: B/s by kind: (.*)$", re.M)


def queue_summary(srv_text):
    """SixM v0.3: whether anyone's reliable events pile up, and what the server's bytes are for."""
    out = []
    peaks = [(int(a), int(b)) for a, b in QUEUES.findall(srv_text)]
    if peaks:
        third = max(1, len(peaks) // 3)
        out.append(f"reliable events waiting, window peaks: one player {max(p[1] for p in peaks)} (first third {max(p[1] for p in peaks[:third])}, "
                   f"last third {max(p[1] for p in peaks[-third:])}), everyone {max(p[0] for p in peaks)}")
    kinds = [dict(x.rsplit(" ", 1) for x in l.split(", ")) for l in KINDS.findall(srv_text)]
    if kinds:
        out.append("sent, mean B/s: " + ", ".join(f"{k} {sum(int(r[k]) for r in kinds) / len(kinds):.0f}" for k in kinds[0]))
    return out


def memory_summary(samples):
    """Resident memory over the run after the first tenth (warm-up), as means of five equal parts."""
    rss = [s[2] for s in samples[len(samples) // 10:]]
    if len(rss) < 10:
        return []
    size = len(rss) // 5
    parts = [sum(rss[i * size:(i + 1) * size]) / size for i in range(5)]
    return ["server memory after warm-up, mean MB in each fifth of the run: " + ", ".join(f"{p:.1f}" for p in parts)]


def soak_summary(o, srv_text):
    """--entities and --restart-every: what the resources did, and anything they or the server complained about."""
    out, problems = [], []
    if o.entities:
        live = [(int(a), int(b)) for a, b in re.findall(r"ENTITIES live (\d+) made (\d+)", srv_text)]
        if live:
            out.append(f"entity soak: {live[-1][1]} made, live at most {max(a for a, _ in live)} (asked for {o.entities})")
        if not live or live[-1][1] <= o.entities or max(a for a, _ in live) > o.entities:
            problems.append(f"entity soak didn't keep going: {live[-1:]}")
    if o.restart_every:
        restarts = len(re.findall(r"console: started cycle", srv_text))
        used = [float(x) for x in re.findall(r"console: cycle +[\d.]+ +[\d.]+ +\S+ +([\d.]+) ", srv_text)]
        out.append(f"resource soak: {restarts} restarts" + (f", its memory {used[0]} to {used[-1]} MiB, most {max(used)}" if used else ""))
        if not restarts:
            problems.append("the resource was never restarted")
    problems += ["server: " + l for l in srv_text.splitlines() if re.search(r"\[(entities|cycle)\].*(ERROR|error)|resource_limit.*stop", l)]
    return out, problems


def roster_errors(name, text):
    """Join for an id already present or Leave for an unknown id, as this bot saw them: reliable events
    lost, duplicated or out of order."""
    present, out = None, []
    for l in text.splitlines():
        m = re.search(r"joined as #\d+; already in: \[(.*)\]", l)
        if m:
            present = {int(x) for x in re.findall(r"\((\d+),", m.group(1))}
            continue
        if present is None:
            continue
        m = re.search(r"event: (Join|Leave) \{ id: (\d+)", l)
        if m:
            i = int(m.group(2))
            if (m.group(1) == "Join") == (i in present):
                out.append(f"{name}: {m.group(1)} #{i} doesn't fit the roster {sorted(present)}")
            (present.add if m.group(1) == "Join" else present.discard)(i)
    return out


def report(o, finished, extra, samples, srv_dead):
    lines, problems = [], []
    with open(os.path.join(o.out, "server.log"), encoding="utf-8", errors="replace") as log:
        srv_text = log.read()
    leaves = collections.Counter(re.findall(r"leave #\d+ \".*?\" \((.*)\)$", srv_text, re.M))
    refused = collections.Counter(re.findall(r"refused \S+: (\w+):", srv_text))
    joins = len(re.findall(r"join  #", srv_text))
    cheats = 0
    for l in srv_text.splitlines():
        if BAD.search(l):
            problems.append("server: " + l)
        # SixM v0.8: every bot plays legitimately, so any anticheat finding is a false positive.
        if CHEAT.search(l):
            cheats += 1
            problems.append("server (anticheat false positive): " + l)
    if srv_dead is not None:
        problems.append(f"server exited early or failed to shut down cleanly (code {srv_dead})")
    if not joins:
        problems.append("no bot joined the server")
    if not samples:
        problems.append("no server resource samples")
    if samples:
        t0, c0, _ = samples[0]
        t1, c1, _ = samples[-1]
        peak = max(s[2] for s in samples)
        lines.append(f"server: cpu {100 * (c1 - c0) / max(t1 - t0, 1):.2f}% of a core, rss {samples[0][2]:.1f} -> {samples[-1][2]:.1f} MB (peak {peak:.1f})")
        lines += memory_summary(samples)
    more, bad = soak_summary(o, srv_text)
    lines += more
    problems += bad
    lines.append(f"server: {joins} joins, leaves {dict(leaves)}, refused {dict(refused)}")
    lines += perf_summary(srv_text) + queue_summary(srv_text)
    lines.append(f"anticheat: {cheats} findings (bots play legitimately: expected 0)")
    codes = collections.Counter()
    worst_age = collections.defaultdict(int)
    unacked = collections.defaultdict(int)
    for b in finished + extra:
        code = b.p.returncode
        codes["killed" if b.killed else code] += 1
        with open(b.log_path, encoding="utf-8", errors="replace") as log:
            text = log.read()
        for l in text.splitlines():
            if BAD.search(l):
                problems.append(f"{b.name}: {l}")
        for a in re.findall(r"worst state age (\d+) ms", text):
            worst_age[b.kind] = max(worst_age[b.kind], int(a))
        for u in re.findall(r"(\d+) packets unacked", text):
            unacked[b.kind] = max(unacked[b.kind], int(u))
        problems += roster_errors(b.name, text)
        if not b.killed and code not in (0, 3) and b.kind != "extra":
            problems.append(f"{b.name} ({b.kind}) exited {code}: " + " | ".join(text.splitlines()[-3:]))
        if b.kind == "extra" and "Full" not in text and "refused" in text:
            problems.append(f"{b.name} refused for another reason: " + text.splitlines()[-1])
    lines.append(f"bots: {len(finished)} runs, {len(extra)} extra joiners, exit codes {dict(codes)}")
    lines.append(f"worst state age by kind (ms): {dict(worst_age)}")
    lines.append(f"most packets never acked (lost) by kind: {dict(unacked)}")
    lines.append(f"problems: {len(problems)}")
    lines += ["  " + p for p in problems[:40]]
    text = "\n".join(lines)
    print(text)
    with open(os.path.join(o.out, "summary.txt"), "w") as f:
        f.write(text + "\n")
    sys.exit(1 if problems else 0)


if __name__ == "__main__":
    main()
