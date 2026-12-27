#!/usr/bin/env python3
"""Follow docs/sixm/dedicated-server.md with an unpacked release, as a new owner would, and check every step.

    Test-ReleaseHosting.py setup --server PROGRAM_FOLDER --bot revived-bot --data EMPTY_FOLDER --work NEW_FOLDER
    Test-ReleaseHosting.py play  --server PROGRAM_FOLDER --bot revived-bot --data THAT_FOLDER --work THAT_ONE --through 127.0.0.1:7800

`setup` needs no source code: it sets a server up through the same requests the Setup page sends, tries wrong settings,
joins a bot, crashes and restarts the server, manages players as host and moderator, and restores a backup in an empty
folder. `play` runs the server while a bot on this machine joins the *other* machine's server through `--through`
(udp_meet.py), and waits for the other machine's bot. Python 3.11, standard library only. Prints no addresses.
"""
import argparse
import http.client
import json
import os
from pathlib import Path
import re
import shutil
import signal
import socket
import subprocess
import sys
import threading
import time
from urllib.parse import urlencode

EXE = ".exe" if os.name == "nt" else ""
PASSWORD, HOST_PW, MOD_PW = "first night 7", "host password 123", "moderator password 9"
WRONG = [  # settings, what the server must say, exit code
    ('port = 7777\nprot = 7778\n', 'sixm-server.toml line 2: unknown key "prot"', 2),
    ('port = 99999\n', 'line 1: port: 99999 is not a whole number from 0 to 65535', 2),
    ('max_players = 500\n', 'line 1: max_players: 500 is not a whole number from 1 to 128', 2),
    ('name = "My server\n', 'line 1: name: expected a "quoted string"', 2),
    ('bind = "192.0.2.1"\n', "this computer doesn't have that address", 1),
    ('server_cfg = "server.cfg"\n', "can't read server.cfg", None),
    ('bind = "127.0.0.1"\nlobby = "public"\n', "this server is not listed", None),
    ('bind = "127.0.0.1"\nresources = "nope"\n', "resources folder `nope` does not exist", None),
]


def passed(text):
    print("PASS", text, flush=True)


def need(ok, text):
    if not ok:
        raise RuntimeError(text)


def hide(text):
    """No addresses or keys in a public log."""
    text = re.sub(r"\b\d{1,3}(\.\d{1,3}){3}\b", lambda m: m[0] if m[0].startswith(("127.", "0.")) else "<ip>", text)
    return re.sub(r"\b[0-9a-f]{40,}\b", "<hex>", text)


class Program:
    def __init__(self, command, cwd):
        self.lines, self.at = [], 0
        self.p = subprocess.Popen([str(c) for c in command], cwd=cwd, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                  stderr=subprocess.STDOUT, text=True, encoding="utf-8", errors="replace", start_new_session=True)
        self.reader = threading.Thread(target=lambda: [self.lines.append(l.rstrip()) for l in self.p.stdout], daemon=True)
        self.reader.start()

    def wait(self, text, seconds=60):
        """The next line, after the last one waited for, that holds `text`."""
        end = time.monotonic() + seconds
        while True:
            while self.at < len(self.lines):
                self.at += 1
                if text in self.lines[self.at - 1]:
                    return self.lines[self.at - 1]
            if time.monotonic() > end or (self.p.poll() is not None and not self.reader.is_alive()):
                raise RuntimeError(f"no {text!r} in:\n" + self.text())
            time.sleep(0.02)

    def text(self):
        return hide("\n".join(self.lines))

    def say(self, line):
        self.p.stdin.write(line + "\n")
        self.p.stdin.flush()

    def end(self, seconds=30):
        code = self.p.wait(seconds)
        self.reader.join(5)
        return code

    def stop(self):
        self.say("quit")
        need(self.end() == 0, "the server didn't stop cleanly:\n" + self.text())

    def kill(self):
        """Ends it and a supervised server under it."""
        if self.p.poll() is None:
            if os.name == "nt":
                subprocess.run(["taskkill", "/F", "/T", "/PID", str(self.p.pid)], capture_output=True)
            else:
                os.killpg(self.p.pid, signal.SIGKILL)
            self.p.wait()


class Page:
    """The dashboard as a browser uses it."""

    def __init__(self, port):
        self.port, self.cookie, self.csrf = port, None, None

    def ask(self, method, path, **form):
        head = {"Origin": f"http://127.0.0.1:{self.port}", "X-SixM-Dashboard": "1",
                "Content-Type": "application/x-www-form-urlencoded"}
        if self.cookie:
            head |= {"Cookie": self.cookie, "X-CSRF-Token": self.csrf}
        c = http.client.HTTPConnection("127.0.0.1", self.port, timeout=30)
        try:
            c.request(method, path, urlencode(form) if method == "POST" else None, head)
            r = c.getresponse()
            body = r.read().decode("utf-8", "replace")
            if r.getheader("Set-Cookie") and r.status == 200:
                self.cookie = r.getheader("Set-Cookie").split(";")[0]
            try:
                data = json.loads(body)
            except ValueError:
                data = {}
            if token := re.search(r'"csrf":"([^"]+)"', body):
                self.csrf = token[1]
            return r.status, data
        finally:
            c.close()

    def do(self, method, path, **form):
        status, data = self.ask(method, path, **form)
        need(status == 200, f"{path}: {status} {data}")
        return data


def until(get, ok, seconds=10):
    """The dashboard's lists follow the server a moment later."""
    end = time.monotonic() + seconds
    while not ok(got := get()):
        need(time.monotonic() < end, f"still {hide(str(got))}")
        time.sleep(0.2)
    return got


def bot(a, folder, to, *more, name="friend", password=PASSWORD, seconds=4, check=True):
    folder.mkdir(parents=True, exist_ok=True)
    r = subprocess.run([str(a.bot), "--server", to, "--name", name, "--password", password, "--seconds", str(seconds),
                        *more], cwd=folder, capture_output=True, text=True, encoding="utf-8", errors="replace",
                       timeout=seconds + 60)
    out = r.stdout + r.stderr
    if check:
        need("joined as #" in out, f"{name} didn't join:\n{hide(out)}")
    return out


def free_ports(n):
    """Ports free for TCP and UDP. Windows keeps some ranges for itself, and not the same ones for both."""
    held, ports = [], []
    try:
        while len(ports) < n:
            tcp, udp = socket.socket(), socket.socket(type=socket.SOCK_DGRAM)
            held += [tcp, udp]
            tcp.bind(("127.0.0.1", 0))
            try:
                udp.bind(("0.0.0.0", tcp.getsockname()[1]))
            except OSError:
                continue
            ports.append(tcp.getsockname()[1])
        return ports
    finally:
        for s in held:
            s.close()


def own_address():
    """This machine's address on its network, not loopback. Nothing is sent."""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as s:
        s.connect(("192.0.2.1", 9))
        return s.getsockname()[0]


def child_of(pid):
    if os.name == "nt":
        out = subprocess.run(["powershell", "-NoProfile", "-Command",
                              f"(Get-CimInstance Win32_Process -Filter 'ParentProcessId={pid} and Name=\"sixm-server.exe\"').ProcessId"],
                             capture_output=True, text=True).stdout
    else:
        out = subprocess.run(["pgrep", "-P", str(pid)], capture_output=True, text=True).stdout
    return int(out.split()[0])


def wrong_settings(a, exe, work):
    for text, says, code in WRONG:
        folder = work / "wrong"
        shutil.rmtree(folder, ignore_errors=True)
        folder.mkdir()
        (folder / "sixm-server.toml").write_text(text, encoding="utf-8")
        p = Program([exe], folder)
        try:
            p.wait(says)
            if code is None:
                if p.p.poll() is None:
                    p.say("quit")
                p.end()
            else:
                need(p.end() == code, f"{text!r}: exit code {p.p.returncode}, expected {code}")
        finally:
            p.kill()
        print("PASS wrong setting:", text.strip().splitlines()[-1], "->", hide(p.lines[p.at - 1]), flush=True)
    folder = work / "wrong"
    (folder / "sixm-server.toml").write_text(f'bind = "127.0.0.1"\nport = {a.port}\n', encoding="utf-8")
    first = Program([exe], folder)
    try:
        first.wait("listening on udp")
        other = work / "wrong2"
        other.mkdir(exist_ok=True)
        shutil.copy(folder / "sixm-server.toml", other)
        second = Program([exe], other)
        second.wait("another program")
        need(second.end() == 1, "a busy port must stop the server")
        first.stop()
    finally:
        first.kill()
    passed("wrong setting: a port in use names the reason")


def start(exe, folder, *args):
    p = Program([exe, "--supervise", *args], folder)
    p.wait("listening on udp")
    return p


def restart(server, page):
    page.do("POST", "/api/restart", delay=0, reason="New settings")
    server.wait("starting the server again")
    server.wait("dashboard: http://")
    page.do("POST", "/api/login", name="alex", password=HOST_PW)


def backups(page):
    return until(lambda: page.do("GET", "/api/backups"), lambda d: d["busy"] is None, 60)


def new_host(exe, data, port, dash):
    """Steps 1 and 2 of the guide: an empty folder and --setup. Ports differ only so that two servers fit here."""
    data.mkdir(parents=True, exist_ok=True)
    (data / "sixm-server.toml").write_text(f"port = {port}\ndashboard_port = {dash}\n", encoding="utf-8")
    server = Program([exe, "--supervise", "--setup"], data)
    pin = re.search(r"setup PIN (\d{8})", server.wait("dashboard: setup PIN "))[1]
    page = Page(dash)
    page.do("POST", "/api/setup", pin=pin, name="alex", password=HOST_PW)
    return server, page


def setup(a):
    exe = a.server / f"sixm-server{EXE}"
    need(exe.is_file(), f"no {exe.name} in the program folder")
    need(not any((p / ".git").exists() for p in [a.server, *a.server.parents]), "the release must not be in a checkout")
    print("release", (a.server / "BUILD.txt").read_text().strip(), flush=True)
    work = a.work
    work.mkdir(parents=True)
    dash, dash2, game2 = free_ports(3)
    server, page = new_host(exe, a.data, a.port, dash)
    second = None
    try:
        base = page.do("GET", "/api/wizard")
        need(base["fresh"] and base["supervised"], f"not a fresh server: {base}")
        stock = [s["name"] for s in base["stock"]]
        saved = page.do("POST", "/api/wizard/apply", base=base["base"], name="Vice Nights", password_mode="new",
                        password=PASSWORD, max_players=16, lobby="local", stock=",".join(stock), template="freeroam")
        need(saved["saved"], f"not saved: {saved}")
        restart(server, page)
        need("started freeroam" in server.text() and "password on" in server.text(), server.text())
        passed(f"set up from --setup: {len(stock)} stock resources and free roam run, password on")

        here = f"{own_address()}:{a.port}"
        out = bot(a, work / "b", here, password="wrong", check=False)
        need("refused: Password" in out, hide(out))
        out = bot(a, work / "b", here, "--chat", "hello", "--client-scripts", "on")
        need("script: started chat" in out and "script: started playernames" in out, hide(out))
        server.wait("(bye)")
        passed("over this machine's own network address: a wrong password is refused, the right one joins and runs the scripts")

        # A crash with a player on: the supervisor brings the server back and the player joins again.
        os.kill(child_of(server.p.pid), signal.SIGTERM if os.name == "nt" else signal.SIGKILL)
        server.wait("listening on udp")
        page.cookie = None
        server.wait("dashboard: http://")
        page.do("POST", "/api/login", name="alex", password=HOST_PW)
        bot(a, work / "b", here)
        need(list((a.data / "crash-reports").glob("server-*-exit.txt")), "no crash report")
        passed("a killed server is back by itself with a crash report, and a player joins again")

        # Gate 13: what a moderator may and may not do, against a player who is on.
        page.do("POST", "/api/operators/put", name="kim", role="moderator", password=MOD_PW)
        kim = Page(dash)
        kim.do("POST", "/api/login", name="kim", password=MOD_PW)
        guest = Program([a.bot, "--server", here, "--name", "rowdy", "--password", PASSWORD, "--seconds", "60",
                         "--identity", "rowdy.key"], work / "b")
        try:
            guest.wait("joined as #")
            players = until(lambda: kim.do("GET", "/api/players")["players"], lambda l: [p["name"] for p in l] == ["rowdy"])
            who = players[0]["id"]
            denied = [("GET", "/api/console"), ("GET", "/api/audit"), ("GET", "/api/operators"), ("GET", "/api/resources"),
                      ("GET", "/api/settings?file=config"), ("GET", "/api/wizard"), ("GET", "/api/backups"),
                      ("POST", "/api/console"), ("POST", "/api/resource"), ("POST", "/api/operators/put"),
                      ("POST", "/api/settings/save"), ("POST", "/api/backups/make"), ("POST", "/api/restart")]
            for method, path in denied:
                status, _ = kim.ask(method, path, line="quit", action="stop", name="chat", role="host", file="config", delay=0)
                need(status == 403, f"a moderator got {status} from {path}")
            passed(f"a moderator is refused {len(denied)} host actions")
            kim.do("POST", "/api/ban", target=who, length="7d", reason="spawn killing")
            need(guest.end() is not None and "spawn killing" in guest.text(), guest.text())
        finally:
            guest.kill()
        out = bot(a, work / "b", here, "--identity", "rowdy.key", name="rowdy", check=False)
        need("refused: Banned" in out or "banned" in out.lower(), hide(out))
        bans = until(lambda: kim.do("GET", "/api/bans")["bans"], lambda l: len(l) == 1)
        kim.do("POST", "/api/unban", identifier=bans[0]["identifier"])
        server.wait("unban")
        bot(a, work / "b", here, "--identity", "rowdy.key", name="rowdy")
        page.do("POST", "/api/sessions/revoke", operator="kim")
        need(kim.ask("GET", "/api/players")[0] == 401, "a revoked moderator is still in")
        audit = (a.data / "sixm-audit.log").read_text(encoding="utf-8")
        need("\tkim\t" in audit and "denied" in audit and PASSWORD not in audit, "audit log")
        passed("a moderator bans and unbans a player who is on; revoking ends the session; all of it is in the audit log")

        # Gate 09: a resource of the owner's own: install, break, repair, and recover all of it on a clean host.
        mine = a.data / "resources" / "greeter"
        mine.mkdir()
        (mine / "fxmanifest.lua").write_text("fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n")
        (mine / "server.lua").write_text("SetResourceKvpInt('starts', GetResourceKvpInt('starts') + 1)\n"
                                         "print('greeter start ' .. GetResourceKvpInt('starts'))\n")
        cfg = a.data / "server.cfg"
        cfg.write_text(cfg.read_text(encoding="utf-8") + "ensure greeter\n", encoding="utf-8")
        page.do("POST", "/api/console", line="refresh")
        page.do("POST", "/api/resource", action="ensure", name="greeter")
        server.wait("greeter start 1")
        good = (mine / "fxmanifest.lua").read_text()
        (mine / "fxmanifest.lua").write_text("game 'gta6'\nserver_script 'server.lua'\n")
        page.do("POST", "/api/console", line="refresh")
        page.do("POST", "/api/console", line="restart greeter")
        server.wait("fx_version")
        (mine / "fxmanifest.lua").write_text(good)
        page.do("POST", "/api/console", line="refresh")
        page.do("POST", "/api/resource", action="restart", name="greeter")
        server.wait("greeter start 2")
        passed("a new resource is installed and started live; a broken manifest is refused by name; the repaired one restarts")
        page.do("POST", "/api/backups/make")
        archive = backups(page)["backups"][0]["file"]
        second, page2 = new_host(exe, work / "clean-host", game2, dash2)
        (work / "clean-host" / "sixm-backups").mkdir(exist_ok=True)
        shutil.copy(a.data / "sixm-backups" / archive, work / "clean-host" / "sixm-backups")
        server.stop()
        page2.do("POST", "/api/backups/restore", file=archive, parts="config,resources,bans,kvp,key")
        need(backups(page2)["pending"], "the restore isn't ready")
        page2.do("POST", "/api/restart", delay=0, reason="Restore")
        second.wait("listening on udp")
        second.wait("greeter start 3")
        need((work / "clean-host/sixm-server.key").read_bytes() == (a.data / "sixm-server.key").read_bytes(), "another key")
        out = bot(a, work / "b", here, "--client-scripts", "on")
        need("script: started playernames" in out, hide(out))
        second.stop()
        passed("the backup brings settings, resources, their saved data and the server key to an empty host; a player joins it")
    finally:
        server.kill()
        if second:
            second.kill()
    wrong_settings(a, exe, work)


def play(a):
    """Two machines, each with a server and a bot for the other's."""
    settings = a.data / "sixm-server.toml"
    settings.write_text(re.sub(r"(?m)^port = .*", f"port = {a.port}", settings.read_text(encoding="utf-8")), encoding="utf-8")
    server = start(a.server / f"sixm-server{EXE}", a.data)
    work = a.work
    try:
        out = bot(a, work / "remote", a.through, "--chat", f"hello from {sys.platform}", "--client-scripts", "on",
                  name=f"far-{sys.platform}", seconds=a.seconds)
        need("script: started playernames" in out and "--seconds reached" in out, hide(out))
        print(hide("\n".join(l for l in out.splitlines() if "ResourceStart" not in l)[-1500:]))
        passed(f"this machine's bot played {a.seconds} s on the other machine's server and got its scripts")
        server.wait('"far-', 120)
        joined = server.lines[server.at - 1]
        server.wait("chat  #", 60)
        server.wait("(bye)", a.seconds + 120)
        seen = re.search(r"from (\d+)\.(\d+)\.", joined)
        need(seen and seen[1] not in ("127", "10"), "the other bot didn't come from outside: " + hide(joined))
        passed("the other machine's bot joined this server from a public address, chatted and left: " + hide(joined))
        time.sleep(a.linger)
        server.stop()
    finally:
        server.kill()
        (work / "play.log").write_text(server.text(), encoding="utf-8")


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("mode", choices=["setup", "play"])
    ap.add_argument("--server", type=Path, required=True, help="the release's server folder")
    ap.add_argument("--bot", type=Path, required=True)
    ap.add_argument("--data", type=Path, required=True)
    ap.add_argument("--work", type=Path, required=True, help="a folder for everything else, new for setup")
    ap.add_argument("--port", type=int, default=7777)
    ap.add_argument("--through")
    ap.add_argument("--seconds", type=int, default=60)
    ap.add_argument("--linger", type=int, default=30, help="keep the server up for the other machine's bot")
    a = ap.parse_args()
    a.server, a.bot, a.data, a.work = (p.resolve() for p in (a.server, a.bot, a.data, a.work))
    (setup if a.mode == "setup" else play)(a)


if __name__ == "__main__":
    main()
