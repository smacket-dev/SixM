#!/usr/bin/env python3
"""Exercise host-stdin restart preflight on a real Linux SixM server."""

import argparse
from collections import deque
import os
from pathlib import Path
from queue import Empty, Full, Queue
import signal
import subprocess
import sys
from tempfile import TemporaryDirectory
from threading import Event, Thread
from time import monotonic


def lua_handler(command, label, version, resource):
    return f"""local calls = 0
RegisterCommand('{command}', function()
    calls = calls + 1
    print('PREVIEW_FIXTURE_{label}={version}:' .. calls)
end, false)
AddEventHandler('onResourceStop', function(name)
    if name == '{resource}' then print('PREVIEW_FIXTURE_STOP_{label}') end
end)
"""


JS = """let calls = 0;
RegisterCommand('preview_js', () => {
    calls += 1;
    console.log('PREVIEW_FIXTURE_JS=' + calls);
}, false);
console.log('PREVIEW_FIXTURE_JS_STARTED');
"""


OVERSIZED_LINE = object()


def bounded_line(stream):
    raw = stream.readline(1001)
    if not raw:
        return None
    if len(raw) > 1000 or not raw.endswith(b"\n"):
        return OVERSIZED_LINE
    return raw.decode("utf-8", errors="replace").rstrip("\r\n")


def exercise(binary, root):
    target = root / "resources" / "preview-target"
    dependent = root / "resources" / "preview-dependent"
    target.mkdir(parents=True)
    dependent.mkdir()
    target_manifest = target / "fxmanifest.lua"
    target_manifest_contents = "fx_version 'cerulean'\ngame 'gta6'\nserver_scripts { 'entry.lua', 'entry.js' }\n"
    target_manifest.write_text(target_manifest_contents, encoding="utf-8")
    (dependent / "fxmanifest.lua").write_text(
        "fx_version 'cerulean'\ngame 'gta6'\ndependency 'preview-target'\nserver_script 'entry.lua'\n",
        encoding="utf-8",
    )
    target_lua = target / "entry.lua"
    target_lua.write_text(lua_handler("preview_lua", "LUA", 1, "preview-target"), encoding="utf-8")
    (target / "entry.js").write_text(JS, encoding="utf-8")
    (dependent / "entry.lua").write_text(
        lua_handler("preview_dep", "DEP", 1, "preview-dependent"), encoding="utf-8"
    )
    additional_sources = {}
    for name in ("preview-existing", "preview-base", "preview-incoming"):
        folder = target.parent / name
        folder.mkdir()
        extra = "dependency 'preview-base'\n" if name == "preview-incoming" else ""
        (folder / "fxmanifest.lua").write_text(
            "fx_version 'cerulean'\ngame 'gta6'\nshared_script 'entry.lua'\n" + extra, encoding="utf-8",
        )
        path = folder / "entry.lua"
        path.write_text(
            lua_handler("preview_" + name.removeprefix("preview-"), name.upper().split("-")[1], 1, name),
            encoding="utf-8",
        )
        additional_sources[name] = path
    for name in ("--check", "[preview-edge"):
        fixture = root / "resources" / name
        fixture.mkdir()
        (fixture / "fxmanifest.lua").write_text(
            "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'entry.lua'\n",
            encoding="utf-8",
        )
        (fixture / "entry.lua").write_text("-- Empty valid Lua resource.\n", encoding="utf-8")
    (root / "server.cfg").write_text(
        "ensure preview-dependent\nensure preview-existing\nensure --check\nensure [preview-edge\n", encoding="utf-8"
    )
    (root / "nested.cfg").write_text("restart --check preview-target\n", encoding="utf-8")
    cfg = root / "sixm-server.toml"
    cfg.write_text(
        'bind = "127.0.0.1"\nport = 0\nlobby = "local"\ndirectory = ""\n'
        'assets = false\nhttp_handlers = false\nhealth_port = 0\ndashboard_port = 0\n'
        'resources = "resources"\nserver_cfg = "server.cfg"\nrecord = ""\n'
        'required_resource = "preview-dependent"\n',
        encoding="utf-8",
    )
    with subprocess.Popen(
        [str(binary), "--config", str(cfg)], cwd=root,
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
        start_new_session=True,
    ) as proc:
        lines = Queue(maxsize=256)
        overflow = Event()
        recent = deque(maxlen=18)

        def pump():
            try:
                while True:
                    line = bounded_line(proc.stdout)
                    lines.put_nowait(line)
                    if line is None or line is OVERSIZED_LINE:
                        return
            except Full:
                overflow.set()

        def wait_for(*markers, forbidden=()):
            pending = set(markers)
            deadline = monotonic() + 12
            while pending:
                left = deadline - monotonic()
                if left <= 0 or overflow.is_set():
                    raise RuntimeError(f"deadline or output limit waiting for {sorted(pending)}: {list(recent)}")
                try:
                    line = lines.get(timeout=left)
                except Empty:
                    raise RuntimeError(f"deadline waiting for {sorted(pending)}: {list(recent)}") from None
                if line is None or line is OVERSIZED_LINE:
                    reason = "oversized or incomplete stdout line" if line is OVERSIZED_LINE else "server output ended"
                    raise RuntimeError(f"{reason} waiting for {sorted(pending)}: {list(recent)}")
                recent.append(line)
                if any(x in line for x in forbidden):
                    raise RuntimeError(f"unexpected resource lifecycle or preview output: {line}")
                pending = {
                    x for x in pending
                    if not (line.rsplit(maxsplit=1)[-1:] == [x]
                            if x.startswith("PREVIEW_FIXTURE_") else x in line)
                }

        def send(*commands):
            proc.stdin.write(("\n".join(commands) + "\n").encode("utf-8"))
            proc.stdin.flush()

        def check_handlers(version, calls, forbidden):
            send("preview_lua", "preview_dep", "preview_js")
            wait_for(
                f"PREVIEW_FIXTURE_LUA={version}:{calls}", f"PREVIEW_FIXTURE_DEP=1:{calls}",
                f"PREVIEW_FIXTURE_JS={calls}", forbidden=forbidden,
            )

        no_restart = ("PREVIEW_FIXTURE_STOP_", "PREVIEW_FIXTURE_JS_STARTED")
        reader = Thread(target=pump, daemon=True)
        completed = False
        try:
            reader.start()
            wait_for("listening on udp 127.0.0.1:", "PREVIEW_FIXTURE_JS_STARTED")
            send("restart --check")
            wait_for("stopped --check", forbidden=("Restart preview:",))
            wait_for("started --check", forbidden=("Restart preview:",))
            send("restart --check [preview-edge")
            wait_for(
                'Restart preview: target Lua preflight passed; would stop in order: ["[preview-edge"]',
                forbidden=("stopped [preview-edge",),
            )
            send("restart --check [category]")
            wait_for("Error: usage: restart --check <exact-resource-name>")
            check_handlers(1, 1, no_restart)

            # Script/exec dispatch must not see the host-stdin-only preview.
            send("exec nested.cfg")
            wait_for("usage: restart", forbidden=no_restart + ("Restart preview:",))
            target_lua.write_text("local = broken syntax\n", encoding="utf-8")
            send("restart --check preview-target")
            wait_for("Restart preview: didn't restart preview-target", forbidden=no_restart)
            check_handlers(1, 2, no_restart)

            send("restart preview-target")
            wait_for("didn't restart preview-target", forbidden=no_restart)
            check_handlers(1, 3, no_restart)

            target_lua.write_text(lua_handler("preview_lua", "LUA", 2, "preview-target"), encoding="utf-8")
            send("restart --check preview-target")
            wait_for(
                'Restart preview: target Lua preflight passed; target JavaScript entries staged (syntax not checked); '
                'would stop in order: ["preview-dependent", "preview-target"]',
                forbidden=no_restart,
            )
            check_handlers(1, 4, no_restart)

            send("restart preview-target")
            wait_for("stopped preview-dependent (it depends on preview-target)")
            wait_for("stopped preview-target")
            wait_for("started preview-target")
            wait_for("started preview-dependent", "PREVIEW_FIXTURE_JS_STARTED")
            check_handlers(2, 1, no_restart)
            # The target now needs a transitive non-running dependency and an existing one.
            # The live existing resource has a bad on-disk edit too, but must not be reread.
            base = additional_sources["preview-base"]
            base.write_text("local = broken dependency\n", encoding="utf-8")
            additional_sources["preview-existing"].write_text("local = bad disk edit\n", encoding="utf-8")
            target_manifest.write_text(
                target_manifest_contents + "dependencies { 'preview-incoming', 'preview-existing' }\n",
                encoding="utf-8",
            )
            send("preview_existing", "refresh")
            wait_for("PREVIEW_FIXTURE_EXISTING=1:1", "refreshed:", forbidden=no_restart)
            refusal = """didn't restart preview-target, the running copy is unchanged: dependency "preview-base": Lua restart preflight"""
            for command, prefix, calls in [
                ("restart --check preview-target", "Restart preview: ", 2),
                ("restart preview-target", "", 3),
                ("ensure preview-target", "", 4),
            ]:
                send(command)
                wait_for(prefix + refusal, forbidden=no_restart + ("started preview-base", "started preview-incoming"))
                check_handlers(2, calls, no_restart)
            send("preview_existing")
            wait_for("PREVIEW_FIXTURE_EXISTING=1:2", forbidden=no_restart)

            base.write_text(lua_handler("preview_base", "BASE", 1, "preview-base"), encoding="utf-8")
            send("restart --check preview-target")
            wait_for(
                '2 dependencies to activate: Lua preflight passed; would stop in order: '
                '["preview-dependent", "preview-target"]', forbidden=no_restart,
            )
            send("restart preview-target")
            for marker in (
                "stopped preview-dependent (it depends on preview-target)", "stopped preview-target",
                "started preview-base", "started preview-incoming", "started preview-target", "started preview-dependent",
            ):
                wait_for(marker, forbidden=("PREVIEW_FIXTURE_STOP_EXISTING", "stopped preview-existing"))
            check_handlers(2, 1, ("PREVIEW_FIXTURE_STOP_EXISTING",))
            send("preview_base", "preview_incoming", "preview_existing")
            wait_for("PREVIEW_FIXTURE_BASE=1:1", "PREVIEW_FIXTURE_INCOMING=1:1", "PREVIEW_FIXTURE_EXISTING=1:3", forbidden=no_restart)
            # Individually valid resource copies must not evade the shared entry budget.
            for name in ("preview-cap-a", "preview-cap-b"):
                folder = target.parent / name
                folder.mkdir()
                entries = []
                for n in range(128):
                    file = f"empty-{n}.lua"
                    (folder / file).write_text("-- valid resource entry\n", encoding="utf-8")
                    entries.append(repr(file))
                (folder / "fxmanifest.lua").write_text(
                    "fx_version 'cerulean'\ngame 'gta6'\nserver_scripts { " + ", ".join(entries) + " }\n",
                    encoding="utf-8",
                )
            target_manifest.write_text(
                target_manifest_contents + "dependencies { 'preview-cap-a', 'preview-cap-b' }\n",
                encoding="utf-8",
            )
            send("refresh", "restart --check preview-target")
            wait_for("Restart preview: didn't restart preview-target", forbidden=no_restart)
            if "exceeds 256 script entries" not in recent[-1]:
                raise RuntimeError(f"expected shared script entry limit: {recent[-1]}")
            send("restart preview-target")
            wait_for("exceeds 256 script entries", forbidden=no_restart + ("started preview-cap-",))
            check_handlers(2, 2, no_restart)
            send("quit")
            if proc.wait(timeout=12) != 0:
                raise RuntimeError(f"server did not exit successfully: {list(recent)}")
            completed = True
        finally:
            if not completed:
                # Only the process group created by this fixture is targeted.
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                proc.wait(timeout=5)
            if reader.ident is not None:
                reader.join(timeout=5)
    print("PASS: preview, restart and ensure guard malformed target/new dependencies; fixed restart activates ordered dependencies and preserves the already-running dependency")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server_binary", type=Path)
    args = parser.parse_args()
    if sys.platform != "linux":
        parser.error("this fixture runs only on Linux")
    binary = args.server_binary.resolve(strict=True)
    with TemporaryDirectory(prefix="sixm-restart-preview-") as folder:
        exercise(binary, Path(folder))


if __name__ == "__main__":
    main()
