#!/usr/bin/env python3
"""Run normal protocol-8 bots through the shipped race examples over localhost UDP.

Pass --server and --bot from the same trusted Linux build. Default: both modes,
one disposable IPv4 localhost host per mode. The observed timestamps are for
fixture phase markers, not racing times or native-game acceptance.
"""
import argparse
from contextlib import ExitStack
from pathlib import Path
import re
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[2] / "resources"
CONFIG = """bind = "127.0.0.1"
port = 0
ambient = false
lobby = "local"
assets = false
http_handlers = false
health_port = 0
dashboard_port = 0
resources = "resources"
server_cfg = "startup.cfg"
required_resource = "loopback-race"
"""
LUA = r'''
local wanted = { udp_early = true, udp_later = true }
local route = { { center = {3, 0, 0}, radius = 2 }, { center = {9, 0, 0}, radius = 2 } }
local round, first = nil, false
local seen_one = {}
local function must(ok) if not ok then error('RACE_FIXTURE_FAIL', 2) end end

local function arm()
    local count = 0
    for _, raw in ipairs(GetPlayers()) do
        local id = tonumber(raw)
        local o = GetPlayerPositionObservation(id)
        if not wanted[GetPlayerName(id)] or not o or o.bucket ~= 0 or not o.receiptSeq
            or not o.ageUs or o.ageUs > 250000 or not o.position then return false end
        -- Refuse to arm if either trajectory left the fixed starting pad.
        must(math.abs(o.position[1]) < 0.2)
        count = count + 1
    end
    if count ~= 2 then return false end
    round = StartObservedLuaBucketRound(route, 2, 0)
    local standings = round.standings()
    must(#standings == 2 and standings[1].score == 0 and standings[2].score == 0)
    local result, reason = GetObservedLuaRaceResult(0)
    must(result == nil and reason == 'not_found')
    print('RACE_GRID_READY original=2')
    return true
end

CreateThread(function()
    for _ = 1, 1300 do
        if round or arm() then
            round.tick()
            local early, later
            for _, row in ipairs(round.standings()) do
                local name = GetPlayerName(row.id)
                if row.score == 1 then seen_one[name] = true end
                if name == 'udp_early' then early = row end
                if name == 'udp_later' then later = row end
            end
            must(early and later and not (later.finished and not first))
            if not first and early.finished then
                must(seen_one.udp_early and early.score == 2 and not later.finished)
                local saved, reason = round.saveResult('udp-loopback')
                local found, absent = GetObservedLuaRaceResult(0)
                must(not saved and reason == 'not_complete' and found == nil and absent == 'not_found')
                first = true
                print('RACE_FIRST_FINISH_PREMATURE_SAVE_REFUSED')
            end
            if first and later.finished then
                must(seen_one.udp_later and later.score == 2)
                must(round.saveResult('udp-loopback'))
                local summary, reason = GetObservedLuaRaceResult(0)
                must(summary and reason == nil and summary.schema == 1 and summary.bucket == 0
                    and summary.routeLabel == 'udp-loopback' and summary.checkpoints == 2
                    and summary.entrants == 2 and summary.finishers == 2)
                local keys = 0
                for _ in pairs(summary) do keys = keys + 1 end
                must(keys == 6)
                print('RACE_BOTH_FINISH_ARCHIVE_OK checkpoints=2 entrants=2 finishers=2')
                return
            end
        end
        Wait(10)
    end
    must(false)
end)
'''
JS = r'''
const wanted = new Set(['udp_early', 'udp_later']);
const route = [{ center: [3, 0, 0], radius: 2 }, { center: [9, 0, 0], radius: 2 }];
let round, first = false;
const seenOne = new Set();
function must(ok) { if (!ok) throw new Error('RACE_FIXTURE_FAIL'); }
function arm() {
    const players = getPlayers().map(Number);
    for (const id of players) {
        const o = GetPlayerPositionObservation(id);
        if (!wanted.has(GetPlayerName(id)) || o?.bucket !== 0 || !o.receiptSeq ||
            o.ageUs == null || o.ageUs > 250000 || !o.position) return false;
        must(Math.abs(o.position[0]) < 0.2);
    }
    if (players.length !== 2) return false;
    round = startObservedBucketRound(route, 2, 0);
    const standings = round.standings();
    must(standings.length === 2 && standings.every(row => row.score === 0));
    const { result, reason } = getObservedJsRaceResult(0);
    must(result === null && reason === 'not_found');
    console.log('RACE_GRID_READY original=2');
    return true;
}

let active = true;
setTick(() => {
    if (!active || (!round && !arm())) return;
    round.tick();
    const rows = round.standings().map(row => ({ ...row, name: GetPlayerName(row.id) }));
    for (const row of rows) if (row.score === 1) seenOne.add(row.name);
    const early = rows.find(row => row.name === 'udp_early');
    const later = rows.find(row => row.name === 'udp_later');
    must(early && later && !(later.finished && !first));
    if (!first && early.finished) {
        must(seenOne.has('udp_early') && early.score === 2 && !later.finished);
        const save = round.saveResult('udp-loopback');
        const current = getObservedJsRaceResult(0);
        must(!save.saved && save.reason === 'not_complete' && current.result === null && current.reason === 'not_found');
        first = true;
        console.log('RACE_FIRST_FINISH_PREMATURE_SAVE_REFUSED');
    }
    if (first && later.finished) {
        must(seenOne.has('udp_later') && later.score === 2 && round.saveResult('udp-loopback').saved);
        const { result, reason } = getObservedJsRaceResult(0);
        must(result && reason === null && Object.keys(result).length === 6 &&
            result.schema === 1 && result.bucket === 0 && result.routeLabel === 'udp-loopback' &&
            result.checkpoints === 2 && result.entrants === 2 && result.finishers === 2);
        active = false;
        console.log('RACE_BOTH_FINISH_ARCHIVE_OK checkpoints=2 entrants=2 finishers=2');
    }
});
'''
READY = r"listening on udp (127\.0\.0\.1:[1-9][0-9]{0,4}) \(proto 8,"
GRID = r"RACE_GRID_READY original=2"
FIRST = r"RACE_FIRST_FINISH_PREMATURE_SAVE_REFUSED"
BOTH = r"RACE_BOTH_FINISH_ARCHIVE_OK checkpoints=2 entrants=2 finishers=2"
PLAYERS = (("udp_early", 5), ("udp_later", 9))


class Process:
    def __init__(self, root, name, argv):
        self.path = root / (name + ".log")
        with self.path.open("xb") as log:
            self.child = subprocess.Popen(
                argv, cwd=root, stdin=subprocess.PIPE, stdout=log,
                stderr=subprocess.STDOUT, text=True,
            )

    def __enter__(self):
        return self

    def __exit__(self, *_):
        if self.child.poll() is None:
            self.child.kill()
            self.child.wait(timeout=5)
        self.child.stdin.close()

    def read(self):
        with self.path.open("r", encoding="utf-8", errors="replace") as log:
            data = log.read(65537)
        assert len(data) <= 65536, f"{self.path.name} exceeded fixture log limit"
        assert "RACE_FIXTURE_FAIL" not in data, data
        return data

    def wait_for(self, pattern, timeout):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            out = self.read()
            match = re.search(pattern, out)
            if match:
                return match
            assert self.child.poll() is None, out
            time.sleep(0.025)
        raise AssertionError(f"{self.path.name} did not observe {pattern}: {self.read()}")

    def quit(self):
        self.child.stdin.write("quit\n")
        self.child.stdin.flush()
        assert self.child.wait(timeout=5) == 0, self.read()

    def finished(self, timeout):
        assert self.child.wait(timeout=timeout) == 0, self.read()
        assert "done (--seconds reached)" in self.read(), self.read()


def install(root, mode):
    shipped = ROOT / ("race-lua" if mode == "lua" else "race")
    resource = root / "resources" / "loopback-race"
    resource.mkdir(parents=True)
    manifest = (shipped / "fxmanifest.lua").read_bytes()
    (resource / "fxmanifest.lua").write_bytes(manifest + f"\nserver_script 'driver.{mode}'\n".encode("ascii"))
    (resource / f"server.{mode}").write_bytes((shipped / f"server.{mode}").read_bytes())
    (resource / f"driver.{mode}").write_text(LUA if mode == "lua" else JS, encoding="ascii")
    (root / "sixm-server.toml").write_text(CONFIG, encoding="ascii")
    (root / "startup.cfg").write_text("ensure loopback-race\n", encoding="ascii")


def scenario(mode, server, bot):
    with tempfile.TemporaryDirectory(prefix=f"sixm-udp-race-{mode}-") as scratch, ExitStack() as stack:
        root = Path(scratch)
        install(root, mode)
        host = stack.enter_context(Process(root, "server", [server, "--config", "sixm-server.toml"]))
        endpoint = host.wait_for(READY, 5).group(1)
        peers = []
        for name, hold in PLAYERS:
            path = root / (name + ".path")
            # A normal bot path: remain outside, walk through both gates, park.
            # Last keyframe is beyond the lifetime, so looping cannot count a finish.
            path.write_text(f"0 0 0 0 0 0\n{hold} 0 0 0 0 1\n{hold + 5} 14 0 0 0 0\n30 14 0 0 0 0\n",
                            encoding="ascii")
            peer = stack.enter_context(Process(root, name, [
                bot, "--server", endpoint, "--local-bind", "127.0.0.1", "--name", name,
                "--identity", root / (name + ".identity"), "--path", path, "--seconds", "17",
            ]))
            peers.append((name, peer))
        for _, peer in peers:
            peer.wait_for(r"joined as #[1-9][0-9]*;", 4)
        host.wait_for(GRID, 4)
        host.wait_for(FIRST, 12)
        host.wait_for(BOTH, 7)
        logs = host.read()
        assert logs.index(GRID) < logs.index(FIRST) < logs.index(BOTH), logs
        for name, peer in peers:
            peer.finished(15)
            host.wait_for(r'leave #[0-9]+ "' + name + r'" \(bye\)', 3)
        host.quit()
        print(f"{mode}: 2 real local bot joins; first finish / save refused; later original finish / archive 2 of 2; both normal Bye; server exit 0")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--bot", required=True, type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--mode", choices=("lua", "js", "both"), default="both")
    args = parser.parse_args()
    for mode in ("lua", "js") if args.mode == "both" else (args.mode,):
        scenario(mode, args.server, args.bot)


if __name__ == "__main__":
    main()
