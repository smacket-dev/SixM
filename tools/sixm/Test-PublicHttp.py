#!/usr/bin/env python3
"""Check docs/sixm/http.md over the public internet with a released server; run it on two machines.

    Test-PublicHttp.py serve --server FOLDER --work NEW_FOLDER --caddy caddy --cloudflared cloudflared --out url.txt
    Test-PublicHttp.py call  --server FOLDER --work NEW_FOLDER --url-file url.txt

`serve` puts Caddy, configured as in the guide, in front of a server, and a Cloudflare quick tunnel (no account, for
tests only) in front of Caddy. It checks the endpoint through its public https address, then waits for the webhook that
`call`'s server on another machine sends to that address from a script. Both servers' scripts also call public https
services. With --public URL `serve` uses an address you published yourself. Python 3.11, standard library only.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import os
from pathlib import Path
import re
import secrets
import socket
import sys
import time
import urllib.error
import urllib.request

sys.path.insert(0, str(Path(__file__).resolve().parent))
from importlib import import_module  # noqa: E402

hosting = import_module("Test-ReleaseHosting")
Program, need, passed, until, EXE = hosting.Program, hosting.need, hosting.passed, hosting.until, hosting.EXE

SHOP = r"""
local secret = '@SECRET@'
SetHttpHandler(function(req, res)
    if req.method == 'GET' then return res.send('shop open') end
    local got
    for name, value in pairs(req.headers) do
        if name:lower() == 'x-shop-secret' then got = value end
    end
    if got ~= secret then
        res.writeHead(401)
        return res.send('wrong secret')
    end
    local from = false
    for name in pairs(req.headers) do from = from or name:lower() == 'x-forwarded-for' end
    print(('webhook %s %s, %d bytes, caller named by the proxy: %s'):format(req.method, req.path, #req.body, tostring(from)))
    res.writeHead(201, { ['Content-Type'] = 'text/plain', ['X-Shop'] = 'sixm' })
    res.send(#req.body .. ':' .. req.body:sub(1, 40))
end)
"""
OUT_LUA = r"""
local call
function call(name, ok, url, method, data, headers, options, again)
    PerformHttpRequest(url, function(status, body, head, err)
        body = body or ''
        -- A busy public service gets two more chances.
        if status == 0 and tostring(err):find('timed out', 1, true) and (again or 0) < 2 then
            return call(name, ok, url, method, data, headers, options, (again or 0) + 1)
        end
        if ok(status, body, tostring(err), head) then print('OUT ok ' .. name .. ' ' .. status)
        else print('OUT FAILED ' .. name .. ' ' .. status .. ' ' .. tostring(err) .. ' ' .. body:sub(1, 200)) end
    end, method or 'GET', data or '', headers or {}, options)
end
local agent = { ['User-Agent'] = 'sixm-test', ['Content-Type'] = 'application/json' }
call('get', function(s, b) return s == 200 and #b > 100 end, 'https://raw.githubusercontent.com/smacket-dev/SixM/main/LICENSE')
call('post', function(s, b) return s == 200 and b:find('<strong>sixm</strong>', 1, true) end,
    'https://api.github.com/markdown', 'POST', '{"text":"hello **sixm**"}', agent)
call('redirect', function(s, b) return s == 200 and b:find('</html>', 1, true) end, 'http://github.com/smacket-dev/SixM')
call('error', function(s, b, e) return s == 404 and e:find('Not Found', 1, true) end, 'https://api.github.com/no-such-page', 'GET', '', agent)
call('expired-certificate', function(s, b, e) return s == 0 and e:lower():find('certificate') end, 'https://expired.badssl.com/')
call('wrong-name-certificate', function(s, b, e) return s == 0 and e:lower():find('certificate') end, 'https://wrong.host.badssl.com/')
call('own-machine-refused', function(s) return s == 0 end, 'http://127.0.0.1:@HEALTH@/health')
"""
OUT_COUNT = 7
CALL_JS = r"""
const url = GetConvar('shop_url', '');
const post = (secret) => PerformHttpRequestAwait(url + '/shop/order?id=7', 'POST', { item: 'water', n: 2 },
    { 'Content-Type': 'application/json', 'X-Shop-Secret': secret });
(async () => {
    const [bad] = await post('guess');
    let good = [];
    for (let i = 0; i < 5 && good[0] !== 201; i++) good = await post(GetConvar('shop_secret', ''));
    console.log(`WEBHOOK refused ${bad} accepted ${good[0]} ${good[1]} ${good[2] && good[2]['x-shop']}`);
})();
"""


def resource(data, name, script, code):
    folder = data / "resources" / name
    folder.mkdir(parents=True)
    (folder / "fxmanifest.lua").write_text(f"fx_version 'cerulean'\ngame 'gta6'\nserver_script '{script}'\n")
    (folder / script).write_text(code)


def server_in(a, data, cfg):
    port, health = hosting.free_ports(2)
    (data / "sixm-server.toml").write_text(
        f'bind = "127.0.0.1"\nport = {port}\nassets = false\nhealth_port = {health}\nhttp_handlers = true\n'
        'resources = "resources"\nserver_cfg = "server.cfg"\n')
    (data / "server.cfg").write_text(cfg)
    return [a.server / f"sixm-server{EXE}"], health


def ask(url, method="GET", body=None, headers=None):
    """Status, body and headers. The certificate is checked by Python's usual rules."""
    r = urllib.request.Request(url, body, {"User-Agent": "sixm-test", **(headers or {})}, method=method)
    try:
        with urllib.request.urlopen(r, timeout=30) as answer:
            return answer.status, answer.read(), answer.headers
    except urllib.error.HTTPError as e:
        return e.code, e.read(), e.headers
    except (urllib.error.URLError, OSError) as e:
        return 0, str(e).encode(), {}


def outgoing(server):
    lines = [server.wait("] OUT ", 60) for _ in range(OUT_COUNT)]
    need(all("OUT ok" in l for l in lines), "\n".join(lines))
    passed("scripts' requests to public https services: " + ", ".join(sorted(l.split("OUT ok ")[1] for l in lines)))


def calls(url, secret):
    """What any caller on the internet can and can't do at this address."""
    shop = {"X-Shop-Secret": secret, "Content-Type": "application/json"}
    need(ask(url + "/shop/")[:2] == (200, b"shop open"), "GET")
    status, body, head = ask(url + "/shop/order?id=1", "POST", b'{"n":1}', shop)
    need((status, body, head["X-Shop"]) == (201, b'7:{"n":1}', "sixm"), f"POST: {status} {body}")
    need(ask(url + "/shop/order", "POST", b"{}")[0] == 401, "a POST without the secret")
    passed("GET and POST over public https reach the script: body, query, status and headers; no secret, 401")
    for path in ("/health", "/metrics", "/out/", "/"):
        need(ask(url + path)[0] == 404, f"{path} is public")
    passed("/health, /metrics and other resources stay private")
    status, body, _ = ask(url + "/shop/big", "POST", b"x" * 1_000_000, shop)
    need(status == 201 and body.startswith(b"1000000:"), f"1 MB body: {status}")
    status = ask(url + "/shop/big", "POST", b"x" * 1_100_000, shop)[0]
    need(status == 413, f"a body over the limit: {status}")
    passed("a 1 MB body arrives whole; one over 1 MiB gets 413")
    with ThreadPoolExecutor(16) as pool:
        began = time.monotonic()
        got = list(pool.map(lambda i: ask(f"{url}/shop/{i}", "POST", b"%d" % i, shop)[:2], range(200)))
        took = time.monotonic() - began
    need(got == [(201, b"%d:%d" % (len(str(i)), i)) for i in range(200)], f"200 requests: {[g for g in got if g[0] != 201][:5]}")
    passed(f"200 POSTs, 16 at a time, each with its own answer, in {took:.1f} s")


def serve(a):
    secret = secrets.token_hex(16)
    a.work.mkdir(parents=True)
    resource(a.work, "shop", "server.lua", SHOP.replace("@SECRET@", secret))
    exe, health = server_in(a, a.work, "ensure shop\nensure out\n")
    resource(a.work, "out", "server.lua", OUT_LUA.replace("@HEALTH@", str(health)))
    front = hosting.free_ports(1)[0]
    # The guide's file, with the tunnel in the place of the public name and certificate.
    guide = (a.work / "Caddyfile")
    guide.write_text("{\n\tadmin off\n}\nhttp://:%d {\n\thandle /shop/* {\n\t\treverse_proxy 127.0.0.1:%d {\n"
                     "\t\t\theader_up Host localhost\n\t\t}\n\t}\n\thandle {\n\t\trespond \"not found\" 404\n\t}\n}\n" % (front, health))
    programs = []

    def run(*command):
        programs.append(Program(command, a.work))
        return programs[-1]

    try:
        server = run(*exe)
        server.wait("listening on udp")
        run(a.caddy, "run", "--config", guide, "--adapter", "caddyfile")
        if a.public:
            url = f"http://127.0.0.1:{front}" if a.public == "local" else a.public
        else:
            tunnel = run(a.cloudflared, "tunnel", "--no-autoupdate", "--url", f"http://127.0.0.1:{front}")
            url = re.search(r"https://[a-z0-9-]+\.trycloudflare\.com", tunnel.wait(".trycloudflare.com", 90))[0]
        until(lambda: ask(url + "/shop/")[:2], lambda r: r == (200, b"shop open"), 120)
        calls(url, secret)
        need("order?id=1, 7 bytes, caller named by the proxy: true" in server.wait("webhook POST"), server.text())
        passed("the script sees the X-Forwarded-For header")
        server.say("stop shop")
        until(lambda: ask(url + "/shop/")[0], lambda s: s == 404)
        server.say("ensure shop")
        until(lambda: ask(url + "/shop/")[0], lambda s: s == 200)
        outgoing_seen = server
        server.at = 0
        outgoing(outgoing_seen)
        server.stop()
        need(ask(url + "/shop/")[0] == 502, "a stopped server")
        server = run(*exe)
        until(lambda: ask(url + "/shop/")[0], lambda s: s == 200, 30)
        passed("404 while the resource is stopped, 502 while the server is down, and both come back")
        if a.out:
            a.out.write_text(f"{url}\n{secret}\n")
            line = server.wait('order?id=7', a.wait)
            passed("the other machine's server delivered its webhook here: " + line.split("] ")[-1])
            time.sleep(5)
        server.stop()
    finally:
        for p in programs:
            p.kill()


def call(a):
    url, secret = a.url_file.read_text().split()
    calls(url, secret)
    a.work.mkdir(parents=True)
    exe, health = server_in(a, a.work, f'set shop_url "{url}"\nset shop_secret "{secret}"\nensure out\nensure caller\n')
    resource(a.work, "out", "server.lua", OUT_LUA.replace("@HEALTH@", str(health)))
    resource(a.work, "caller", "server.js", CALL_JS)
    server = Program(exe, a.work)
    try:
        line = server.wait("WEBHOOK ", 90)
        need('refused 401 accepted 201 22:{"item":"water","n":2} sixm' in line, line.replace(url, "<url>"))
        passed("a JavaScript resource delivered a webhook to the other machine's server over public https")
        server.at = 0
        outgoing(server)
        server.stop()
    finally:
        server.kill()


def main():
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("mode", choices=["serve", "call"])
    ap.add_argument("--server", type=Path, required=True)
    ap.add_argument("--work", type=Path, required=True)
    ap.add_argument("--caddy", default="caddy")
    ap.add_argument("--cloudflared", default="cloudflared")
    ap.add_argument("--public", help="the public address of a proxy you set up, instead of the tunnel (local: Caddy only)")
    ap.add_argument("--out", type=Path, help="write the address and secret here for the other machine, then wait for it")
    ap.add_argument("--wait", type=int, default=300)
    ap.add_argument("--url-file", type=Path)
    a = ap.parse_args()
    a.server, a.work = a.server.resolve(), a.work.resolve()
    (serve if a.mode == "serve" else call)(a)


if __name__ == "__main__":
    main()
