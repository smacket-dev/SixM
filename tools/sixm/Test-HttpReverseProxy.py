#!/usr/bin/env python3
"""Opt-in Caddy -> loopback SixM HTTP listener -> Lua smoke; no game or external HTTP."""
import argparse
from contextlib import ExitStack, contextmanager
import http.client
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time


HOST = "127.0.0.1"
PROBE = r"""
SetHttpHandler(function(req, res)
    if req.method == 'POST' then
        res.writeHead(201, { ['Content-Type'] = 'text/plain', ['X-SixM-Probe'] = 'lua' })
        res.send(req.method .. ' ' .. req.path .. ' ' .. req.body)
    else
        res.send('sixm-probe-ready')
    end
end)
"""


def tcp_ports():
    with ExitStack() as stack:
        sockets = [stack.enter_context(socket.socket()) for _ in range(2)]
        for sock in sockets:
            sock.bind((HOST, 0))
        return [sock.getsockname()[1] for sock in sockets]


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def request(port, path, method="GET", body=None):
    conn = http.client.HTTPConnection(HOST, port, timeout=1)
    try:
        conn.request(method, path, body)
        res = conn.getresponse()
        return res.status, res.getheader("X-SixM-Probe"), res.read()
    finally:
        conn.close()


def await_response(proc, port, path, ready):
    deadline = time.monotonic() + 8
    last = None
    while proc.poll() is None and time.monotonic() < deadline:
        try:
            last = request(port, path)
            if ready(last):
                return
        except (OSError, http.client.HTTPException) as exc:
            last = exc
        time.sleep(0.04)
    raise RuntimeError(f"listener did not become ready at {path}; last response: {last!r}")


@contextmanager
def process(command, cwd, name):
    path = cwd / name
    env = {key: val for key, val in os.environ.items() if not key.lower().endswith('_proxy')}
    env.update(XDG_CONFIG_HOME=str(cwd), XDG_DATA_HOME=str(cwd))
    with path.open("w", encoding="utf-8") as log:
        proc = subprocess.Popen(command, cwd=cwd, env=env, stdin=subprocess.PIPE,
                                stdout=log, stderr=subprocess.STDOUT, text=True)
        try:
            yield proc
        except Exception as exc:
            raise RuntimeError(f"{exc}\n{name}:\n{path.read_text(encoding='utf-8', errors='replace')}") from exc
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=3)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait(timeout=3)
            proc.stdin.close()


def console(proc, command):
    proc.stdin.write(command + "\n")
    proc.stdin.flush()


def start_config(root, port, enabled):
    root.mkdir()
    for name, code in (("probe", PROBE), ("without", "print('no handler registered')")):
        res = root / "resources" / name
        res.mkdir(parents=True)
        (res / "fxmanifest.lua").write_text(
            "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n", encoding="utf-8")
        (res / "server.lua").write_text(code, encoding="utf-8")
    (root / "server.cfg").write_text("ensure probe\nensure without\n", encoding="utf-8")
    path = root / "server.toml"
    path.write_text(
        f'bind = "{HOST}"\nport = 0\nhealth_port = {port}\n'
        f'http_handlers = {str(enabled).lower()}\ndirectory = ""\ndashboard_port = 0\n'
        'resources = "resources"\nserver_cfg = "server.cfg"\n', encoding="utf-8")
    return path


def run(server, caddy):
    with tempfile.TemporaryDirectory(prefix="sixm-http-proxy-") as work:
        root = Path(work)
        upstream, frontend = tcp_ports()
        config = root / "caddy.json"
        config.write_text(json.dumps({
            "admin": {"disabled": True, "config": {"persist": False}},
            "apps": {"http": {"servers": {"fixture": {
                "listen": [f"{HOST}:{frontend}"],
                "automatic_https": {"disable": True},
                "routes": [{"match": [{"path": ["/probe/*", "/without/*"]}], "handle": [{
                    "handler": "reverse_proxy", "upstreams": [{"dial": f"{HOST}:{upstream}"}],
                }]}],
            }}}},
        }), encoding="utf-8")
        with process([caddy, "run", "--config", config], root, "caddy.log") as proxy:
            for enabled in (True, False):
                cwd = root / ("enabled" if enabled else "disabled")
                cmd = [server, "--config", start_config(cwd, upstream, enabled)]
                with process(cmd, cwd, "server.log") as sixm:
                    await_response(sixm, upstream, "/health", lambda r: r[0] == 200)
                    path = "/probe/echo"
                    if enabled:
                        await_response(proxy, frontend, path,
                                       lambda r: r == (200, None, b"sixm-probe-ready"))
                        echo = request(frontend, path + "?item=1", "POST", b"hello sixm")
                        require(echo == (201, "lua", b"POST /echo?item=1 hello sixm"),
                                f"proxied POST did not reach the Lua handler: {echo!r}")
                        print("PASS proxied Lua GET and POST (201, custom header, query and exact request body)")
                        missing = request(frontend, "/without/test")
                        require(missing[0] == 404 and b"did not call SetHttpHandler" in missing[2],
                                f"resource without a handler did not return its 404: {missing!r}")
                        print("PASS active resource without a handler: 404 through proxy")
                        console(sixm, "stop probe")
                        await_response(proxy, frontend, path,
                                       lambda r: r[0] == 404 and b"did not call SetHttpHandler" in r[2])
                        print("PASS resource stop removed its handler: 404 through proxy")
                    else:
                        await_response(proxy, frontend, path,
                                       lambda r: r[0] == 404 and b"with http_handlers on" in r[2])
                        print("PASS orderly restart with http_handlers=false: resource route disabled")
                    console(sixm, "quit")
                    require(sixm.wait(timeout=5) == 0, "SixM did not quit cleanly")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--server", type=Path, required=True, help="local built SixM server")
    parser.add_argument("--caddy", type=Path, required=True, help="trusted local Caddy executable")
    args = parser.parse_args()
    run(args.server.resolve(strict=True), args.caddy.resolve(strict=True))
