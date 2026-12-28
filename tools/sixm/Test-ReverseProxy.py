#!/usr/bin/env python3
"""Opt-in proof of docs/sixm/proxies.md with real programs: Caddy, nginx, `sixm-relay forward`, download mirrors that
work, lie, crawl or are gone, forged addresses and a join card over a line that loses 20%.

Linux only, as root: it makes four network namespaces, so the server really has no way to the players but its proxy.
No game and nothing outside this computer. Addresses are made up and exist only in there."""
import argparse
from contextlib import contextmanager
import hashlib
import http.client
import os
from pathlib import Path
import re
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time

PUBLIC, MIRROR, SERVER, FRONT, INTRUDER = "25.1.2.3", "25.1.2.4", "10.77.0.2", "10.77.0.1", "10.77.0.9"
ANN, BOB, EVE = "25.1.2.50", "25.1.2.51", "25.1.2.66"
SITE = "files.sixm.test"
NS = "sixmproxy"
FILES = {"big.bin": 3 << 20, "small.bin": 20_000, "tiny.txt": 12}
CARD = r"""
AddEventHandler('playerConnecting', function(name, _, deferrals)
    if not name:find('card') then return end
    local ip = GetPlayerIdentifierByType(source, 'ip')
    deferrals.defer()
    deferrals.presentCard([==[{"type":"AdaptiveCard","version":"1.0","body":[{"type":"TextBlock","text":"Pick"},
      {"type":"Input.Text","id":"word"}],"actions":[{"type":"Action.Submit","title":"Go","data":{"button":"go"}}]}]==],
      function(data, raw)
        print(('CARD %s from %s: %s %s'):format(name, ip, data.word, data.button))
        if data.word == 'melon' then deferrals.done() else deferrals.done('wrong word') end
      end)
end)
"""


def sh(*cmd):
    subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL)


def ns(name):
    return f"{NS}-{name}"


@contextmanager
def network():
    """`front` has a foot in both networks; `back` (the server) and `spy` only in the private one."""
    names = ["front", "back", "spy", "play", "mirror"]
    etc = Path("/etc/netns") / ns("play")
    try:
        for n in names:
            sh("ip", "netns", "add", ns(n))
            sh("ip", "-n", ns(n), "link", "set", "lo", "up")
        for bridge, address in (("pub", PUBLIC), ("priv", FRONT)):
            sh("ip", "-n", ns("front"), "link", "add", bridge, "type", "bridge")
            sh("ip", "-n", ns("front"), "addr", "add", f"{address}/24", "dev", bridge)
            sh("ip", "-n", ns("front"), "link", "set", bridge, "up")
        for n, bridge, addresses in (("back", "priv", [SERVER]), ("spy", "priv", [INTRUDER]),
                                     ("play", "pub", [ANN, BOB, EVE]), ("mirror", "pub", [MIRROR])):
            sh("ip", "-n", ns("front"), "link", "add", f"to-{n}", "type", "veth", "peer", "name", "eth0", "netns", ns(n))
            sh("ip", "-n", ns("front"), "link", "set", f"to-{n}", "master", bridge, "up")
            for a in addresses:
                sh("ip", "-n", ns(n), "addr", "add", f"{a}/24", "dev", "eth0")
            sh("ip", "-n", ns(n), "link", "set", "eth0", "up")
        etc.mkdir(parents=True)
        (etc / "hosts").write_text(f"127.0.0.1 localhost\n{PUBLIC} {SITE}\n", encoding="utf-8")
        yield
    finally:
        for n in names:
            subprocess.run(["ip", "netns", "del", ns(n)], stderr=subprocess.DEVNULL)
        shutil.rmtree(etc, ignore_errors=True)


def clean_env(**more):
    env = {k: v for k, v in os.environ.items() if not k.lower().endswith("_proxy")}
    env.update(more)
    return env


class Program:
    def __init__(self, where, command, cwd, log, **env):
        self.path = cwd / log
        self.name = log
        with self.path.open("w", encoding="utf-8") as out:
            self.proc = subprocess.Popen(["ip", "netns", "exec", ns(where), *map(str, command)], cwd=cwd, text=True,
                                         env=clean_env(**env), stdin=subprocess.PIPE, stdout=out, stderr=subprocess.STDOUT)

    def text(self):
        return self.path.read_text(encoding="utf-8", errors="replace")

    def say(self, line):
        self.proc.stdin.write(line + "\n")
        self.proc.stdin.flush()

    def wait_for(self, pattern, after=0, seconds=20):
        end = time.monotonic() + seconds
        while time.monotonic() < end:
            if m := re.compile(pattern).search(self.text(), after):
                return m
            if self.proc.poll() is not None:
                break
            time.sleep(0.05)
        raise RuntimeError(f"{self.name} never said {pattern!r}:\n{self.text()[-6000:]}")

    def __enter__(self):
        return self

    def __exit__(self, *_):
        if self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(5)
        self.proc.stdin.close()


def passed(text):
    print(f"PASS {text}", flush=True)


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def inside(where, code, *args):
    """Runs a few lines of Python in a namespace and returns what they print."""
    done = subprocess.run(["ip", "netns", "exec", ns(where), sys.executable, "-c", code, *map(str, args)],
                          env=clean_env(), capture_output=True, text=True, timeout=30)
    require(done.returncode == 0, f"probe failed: {done.stderr}")
    return done.stdout


ASK = """
import http.client, ssl, sys
src, host, port, tls, path, times, *headers = sys.argv[1:]
for i in range(int(times)):
    c = http.client.HTTPSConnection(host, int(port), timeout=5, source_address=(src, 0), context=ssl._create_unverified_context()) \\
        if tls == '1' else http.client.HTTPConnection(host, int(port), timeout=5, source_address=(src, 0))
    try:
        c.request('GET', path, headers={h.split(':', 1)[0]: h.split(':', 1)[1].replace('%d', str(i + 1)) for h in headers})
        print(c.getresponse().status, end=' ')
    except (OSError, http.client.HTTPException) as e:
        print(type(e).__name__, end=' ')
    c.close()
"""


def ask(where, src, host, port, tls, path, *headers, times=1):
    return inside(where, ASK, src, host, port, int(tls), path, times, *headers).split()


MIRROR_CODE = """
import http.server, sys, time
from pathlib import Path
folder, how, address, port = Path(sys.argv[1]), sys.argv[2], sys.argv[3], int(sys.argv[4])
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        print('ASKED', self.path, sorted(k.lower() for k in self.headers), self.headers.get('Host'), flush=True)
        name = self.path.lstrip('/')
        f = folder / name
        if how == 'empty' or '/' in name or not f.is_file():
            self.send_error(404); return
        data = f.read_bytes()
        start = 0
        if r := self.headers.get('Range'):
            start = int(r.split('=')[1].split('-')[0])
        if how == 'lying':
            data = bytes(b ^ 1 for b in data)
        self.send_response(206 if start else 200)
        if start:
            self.send_header('Content-Range', f'bytes {start}-{len(data) - 1}/{len(data)}')
        self.send_header('Content-Length', str(len(data) - start))
        self.end_headers()
        if how == 'slow':
            for i in range(start, len(data), 100):
                self.wfile.write(data[i:i + 100]); time.sleep(0.1)
        elif how == 'cut':
            self.wfile.write(data[start:start + (len(data) - start) // 2])
        else:
            self.wfile.write(data[start:])
    def log_message(self, *a): pass
http.server.ThreadingHTTPServer((address, port), H).serve_forever()
"""

CADDY = """{
    admin off
    auto_https disable_redirects
    skip_install_trust
}
https://%s {
    tls internal
    reverse_proxy %s:7777 {
        header_up X-Real-IP {remote_host}
    }
}
"""

NGINX = """
daemon off;
pid %(dir)s/nginx.pid;
error_log stderr;
events {}
http {
    access_log %(dir)s/access.log;
    client_body_temp_path %(dir)s/body; proxy_temp_path %(dir)s/tmp; fastcgi_temp_path %(dir)s/f; uwsgi_temp_path %(dir)s/u; scgi_temp_path %(dir)s/s;
    proxy_cache_path %(dir)s/cache keys_zone=sixm:10m max_size=20g inactive=30d use_temp_path=off;
    server {
        listen 443 ssl;
        server_name %(site)s;
        ssl_certificate %(dir)s/cert.pem;
        ssl_certificate_key %(dir)s/key.pem;
        client_max_body_size 16m;
        location / {
            proxy_pass http://%(server)s:7777;
            proxy_set_header Host $host;
            proxy_set_header X-Real-IP $remote_addr;
            proxy_set_header X-Forwarded-For $remote_addr;
        }
        location /sixm/assets/v1/blob/ {
            proxy_pass http://%(server)s:7777;
            proxy_cache sixm;
            proxy_cache_key $uri;
            proxy_cache_valid 200 30d;
            proxy_cache_lock on;
            proxy_ignore_headers Cache-Control;
            proxy_set_header Range "";
            proxy_set_header X-Real-IP "";
            proxy_set_header X-Forwarded-For "";
            add_header X-Cache $upstream_cache_status;
        }
    }
}
"""


def make_server(root):
    res = root / "resources" / "cars"
    res.mkdir(parents=True)
    for name, size in FILES.items():
        (res / name).write_bytes(os.urandom(size))
    (res / "client.lua").write_text("print('here with ' .. #LoadResourceFile('cars', 'big.bin'))\n", encoding="utf-8")
    (res / "server.lua").write_text(CARD, encoding="utf-8")
    listed = ", ".join(f"'{n}'" for n in FILES)
    (res / "fxmanifest.lua").write_text("fx_version 'cerulean'\ngame 'gta6'\nclient_script 'client.lua'\n"
                                        f"server_script 'server.lua'\nfiles {{ {listed} }}\n", encoding="utf-8")
    (root / "server.cfg").write_text(f'set sv_proxyIPRanges "{FRONT}"\nensure cars\n', encoding="utf-8")
    (root / "server.toml").write_text(
        f'bind = "{SERVER}"\nport = 7777\npassword = "hunter-two"\nresources = "resources"\nserver_cfg = "server.cfg"\n'
        f'files_address = "https://{SITE}"\ndownload_rate = 2048\n', encoding="utf-8")
    blobs = root / "blobs"
    blobs.mkdir()
    for name in FILES:
        data = (res / name).read_bytes()
        (blobs / hashlib.sha256(data).hexdigest()).write_bytes(data)
    return blobs


def run(args):
    total = sum(FILES.values())
    with tempfile.TemporaryDirectory(prefix="sixm-proxy-") as work, network():
        root = Path(work)
        blobs = make_server(root)
        count = 0

        def bot(name, ca, src=ANN, *more, cache=None, seconds=8):
            nonlocal count
            count += 1
            scripts = root / f"player-{cache or count}"
            cmd = [args.bot, "--server", f"{PUBLIC}:7777", "--local-bind", src, "--name", name, "--password", "hunter-two",
                   "--client-scripts", scripts, "--seconds", seconds, *more]
            return Program("play", cmd, root, f"bot-{count}-{name}.log", SIXM_TLS_CA=str(ca))

        def gets_files(name, ca, mirrored, *more, **kw):
            """Joins, and has every file. `mirrored` says how many bytes mirrors gave."""
            with bot(name, ca, *more, **kw) as b:
                m = b.wait_for(r"files: (\d+) bytes downloaded, (\d+) of them from mirrors", seconds=60)
                got, of = map(int, m.groups())
                b.wait_for(rf"here with {FILES['big.bin']}")
                require(mirrored(of) and got >= total, f"{name}: {m[0]}\n{b.text()}")
                return b.text(), got, of

        relay = [args.relay, "forward", "--listen", f"{PUBLIC}:7777", "--to", f"{SERVER}:7777"]
        with Program("back", [args.server, "--config", "server.toml"], root, "server.log") as server, \
                Program("front", relay, root, "forward.log"):
            server.wait_for(r"cars")
            time.sleep(1)

            # ---- Caddy ----
            (root / "Caddyfile").write_text(CADDY % (SITE, SERVER), encoding="utf-8")
            with Program("front", [args.caddy, "run", "--config", "Caddyfile"], root, "caddy.log",
                         XDG_DATA_HOME=str(root), XDG_CONFIG_HOME=str(root)):
                ca = root / "caddy/pki/authorities/local/root.crt"
                end = time.monotonic() + 15
                while not (ca.exists() and ask("play", ANN, SITE, 443, True, "/info.json") == ["200"]):
                    require(time.monotonic() < end, "Caddy didn't start")
                    time.sleep(0.2)
                text, got, _ = gets_files("ann", ca, lambda n: n == 0)
                require(f"the server's files are at https://{SITE}" in text and SERVER not in text, text)
                passed(f"Caddy: {got} bytes over HTTPS; the player never learned the server's own address")
                mark = len(server.text())
                with bot("bob", ca, BOB) as b:
                    b.wait_for("joined as")
                    server.say("status")
                    server.wait_for(rf"{re.escape(BOB)}:\d+", mark)
                passed("forwarder: `status` shows the player's own address")

                limited = ask("play", EVE, SITE, 443, True, "/info.json", "X-Real-IP:25.9.9.%d", "X-Forwarded-For:25.9.9.%d", times=60)
                require("429" in limited and ask("play", ANN, SITE, 443, True, "/info.json") == ["200"], str(limited))
                passed("Caddy: a caller making up a new address each time is still one caller, and others aren't held back")
                limited = ask("spy", INTRUDER, SERVER, 7777, False, "/info.json", "X-Real-IP:25.9.9.%d", times=60)
                require("429" in limited, str(limited))
                passed("a machine beside the server that isn't its proxy isn't believed")

            # ---- nginx, also as a caching mirror ----
            conf = {"dir": root / "nginx", "site": SITE, "server": SERVER}
            conf["dir"].mkdir()
            os.chmod(root, 0o755)
            subprocess.run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "2", "-subj", f"/CN={SITE}",
                            "-addext", f"subjectAltName=DNS:{SITE}", "-addext", "basicConstraints=critical,CA:FALSE",
                            "-keyout", conf["dir"] / "key.pem", "-out", conf["dir"] / "cert.pem"], check=True, stderr=subprocess.DEVNULL)
            (root / "nginx.conf").write_text("user root;\n" + NGINX % conf, encoding="utf-8")
            ca = conf["dir"] / "cert.pem"
            with Program("front", [args.nginx, "-c", root / "nginx.conf"], root, "nginx.log"):
                time.sleep(1)
                _, got, _ = gets_files("ann", ca, lambda n: n == 0)
                passed(f"nginx: {got} bytes over HTTPS")
                limited = ask("play", EVE, SITE, 443, True, "/players.json", "X-Real-IP:25.9.9.%d", "X-Forwarded-For:25.9.9.%d", times=60)
                require("429" in limited and ask("play", ANN, SITE, 443, True, "/players.json") == ["200"], str(limited))
                passed("nginx: made-up addresses don't count")

                server.say(f'fileserver_add ".*" "https://{SITE}/sixm/assets/v1/blob"')
                time.sleep(1.5)
                gets_files("ann", ca, lambda n: n >= total)
                gets_files("bob", ca, lambda n: n >= total, src=BOB)
                hits = list((conf["dir"] / "cache").rglob("*"))
                require(len([h for h in hits if h.is_file()]) >= len(FILES), "nothing was cached")
                passed("nginx as a caching mirror: two players got everything from it")
                server.say('fileserver_remove ".*"')

                # ---- mirrors on another machine ----
                def with_mirror(how, port, check, note, **kw):
                    server.say(f'fileserver_add "cars" "http://{MIRROR}:{port}"')
                    time.sleep(1.5)
                    try:
                        if how == "gone":
                            text, got, of = gets_files("ann", ca, check, **kw)
                            asked = ""
                        else:
                            with Program("mirror", [sys.executable, "-c", MIRROR_CODE, blobs, how, MIRROR, port], root, f"mirror-{how}.log") as m:
                                time.sleep(0.5)
                                text, got, of = gets_files("ann", ca, check, **kw)
                                asked = m.text()
                            lines = [l for l in asked.splitlines() if l.startswith("ASKED")]
                            require(lines, f"the {how} mirror was never asked")
                            for l in lines:
                                require(re.match(r"ASKED /[0-9a-f]{64} \[", l), l)
                                require(not re.search(r"sixm-|cookie|authorization|hunter|real-ip|user-agent': 'ann", l), l)
                        if how != "good":
                            require("mirror" in text and "isn't used" in text, text)
                        passed(f"{note}: {of} of {got} bytes from it")
                    finally:
                        server.say('fileserver_remove "cars"')

                with_mirror("good", 8001, lambda n: n >= total, "a mirror with the files under their SHA-256, asked for nothing but those")
                with_mirror("lying", 8002, lambda n: True, "a mirror that changes the files: every file came out right, from the server")
                with_mirror("cut", 8003, lambda n: True, "a mirror that hangs up half way: every file came out right")
                with_mirror("slow", 8004, lambda n: n < total, "a mirror that crawls: left for the server", seconds=60)
                with_mirror("gone", 8005, lambda n: n == 0, "a mirror that isn't there: the server gave everything")

                # ---- the proxy only ----
                blob = f"/sixm/assets/v1/blob/{next(blobs.iterdir()).name}"
                require(ask("spy", INTRUDER, SERVER, 7777, False, blob) == ["200"], "direct files are on by default")
                server.say("set sv_httpFileServerProxyOnly true")
                time.sleep(1.5)
                direct = ask("spy", INTRUDER, SERVER, 7777, False, blob, f"X-Real-IP:{ANN}")
                require(direct == ["403"], str(direct))
                gets_files("ann", ca, lambda n: n == 0)
                passed("sv_httpFileServerProxyOnly: files through the proxy only")

                # ---- forged datagrams ----
                probe = b"RVQ1\x01\x02\x03\x04"
                forged = b"\x56\xec" + socket.inet_pton(socket.AF_INET6, f"::ffff:{ANN}") + socket.inet_pton(socket.AF_INET6, f"::ffff:{PUBLIC}") + struct.pack(">HH", 4000, 7777)
                send = "import socket,sys\ns=socket.socket(2,2);s.bind((sys.argv[1],0));s.settimeout(1)\n" \
                       "s.sendto(bytes.fromhex(sys.argv[4]),(sys.argv[2],int(sys.argv[3])))\ntry: print(len(s.recvfrom(4096)[0]))\nexcept OSError: print('nothing')"
                plain = inside("play", send, EVE, PUBLIC, 7777, probe.hex()).strip()
                require(plain != "nothing", "a status question through the forwarder got no answer")
                # The same bytes from the forwarder's own address are answered, so it is the address that counts.
                require(inside("front", send, FRONT, SERVER, 7777, (forged + probe).hex()).strip() != "nothing", "the header isn't what the server reads")
                for where, src, to, what in (("spy", INTRUDER, SERVER, "beside the server"), ("play", EVE, PUBLIC, "through the forwarder")):
                    require(inside(where, send, src, to, 7777, (forged + probe).hex()).strip() == "nothing", what)
                passed("made-up forwarder headers are dropped, beside the server and through the forwarder")

                # ---- bans ----
                server.say(f"ban ip:{ANN} perm test")
                time.sleep(0.5)
                with bot("ann", ca) as b:
                    b.wait_for("banned from this server")
                with bot("bob", ca, BOB) as b:
                    b.wait_for("joined as")
                server.say(f"unban ip:{ANN}")
                passed("an address ban through the proxies holds one player, not everyone")

                # ---- a card, 20% lost each way ----
                bad = ["--loss", "0.2", "--latency-ms", "40", "--jitter-ms", "20"]
                with bot("card-ann", ca, ANN, "--card-answer", '{"word":"melon","button":"go"}', *bad, seconds=40) as b:
                    b.wait_for("joined as", seconds=40)
                    server.wait_for(rf"CARD card-ann from ip:{re.escape(ANN)}: melon go")
                with bot("card-bob", ca, BOB, "--card-answer", '{"word":"apple","button":"go"}', *bad, seconds=40) as b:
                    b.wait_for("wrong word", seconds=40)
                passed("a join card, filled in over a line losing 20% each way: the right word lets in, the wrong one doesn't")
                require("panicked" not in server.text(), server.text())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for name in ("server", "bot", "relay"):
        parser.add_argument(f"--{name}", type=Path, required=True, help=f"the built {name} program")
    parser.add_argument("--caddy", default=shutil.which("caddy") or "caddy")
    parser.add_argument("--nginx", default=shutil.which("nginx") or "nginx")
    a = parser.parse_args()
    a.server, a.bot, a.relay = (p.resolve(strict=True) for p in (a.server, a.bot, a.relay))
    run(a)
