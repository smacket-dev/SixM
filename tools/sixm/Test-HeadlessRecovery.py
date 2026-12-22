#!/usr/bin/env python3
"""Run a private, clean-folder Linux recovery drill with a trusted server and bot."""
import argparse
import hashlib
from pathlib import Path
import re
import stat
import subprocess
import sys
import tempfile
import time
import tomllib

ROOT = Path(__file__).resolve().parents[2]
STAGE = ROOT / "tools/sixm/Stage-Headless.py"
RESOURCE = "fixture_recovery"
DECOY = "fixture_decoy"
SAFE_SAMPLE = {
    "bind": "127.0.0.1", "port": 0, "name": "SixM headless staging", "password": "",
    "max_players": 16, "ambient": False, "scoped_sync": False, "record": "", "perf_every": 0,
    "assets": False, "lobby": "local", "directory": "", "health_port": 0, "http_handlers": False,
    "dashboard_port": 0, "resources": "", "required_resource": "", "server_cfg": "",
}
JOURNAL = f"{RESOURCE}.kvp"
LIMIT = 64 * 1024
CFG_NAME = "sixm-server.toml"
ACE_GROUP = "group.fixture_recovery"
ACE_RULES = (("command.ensure", "allow", "allowed"), ("command.quit", "deny", "denied"))
MANIFEST = "fx_version 'cerulean'\ngame 'gta6'\nserver_script 'server.lua'\n"
SOURCE_LUA = """
local function expected()
    return GetResourceKvpString('label') == 'synthetic-recovery'
        and GetResourceKvpInt('count') == 7 and GetResourceKvpFloat('ratio') == 1.25
end
if expected() then
    print('RECOVERY_FIXTURE_VALUES_OK')
elseif GetResourceKvpString('label') == nil and GetResourceKvpInt('count') == 0 then
    print('RECOVERY_FIXTURE_EMPTY')
else
    error('unexpected synthetic recovery values')
end
RegisterCommand('recovery_fixture_seed', function(source)
    if source ~= 0 then return end
    SetResourceKvp('label', 'synthetic-recovery')
    SetResourceKvpInt('count', 7)
    SetResourceKvpFloat('ratio', 1.25)
    if not expected() then error('synthetic recovery seed was not readable') end
    print('RECOVERY_FIXTURE_SEEDED')
end, true)
"""
DECOY_LUA = """
if GetResourceKvpString('label') == nil and GetResourceKvpInt('count') == 0 then
    print('RECOVERY_DECOY_EMPTY')
else
    error('decoy saw another resource state')
end
"""


def require(condition, label):
    if not condition:
        raise AssertionError(label)


def read_small(path):
    with path.open("rb") as file:
        data = file.read(LIMIT + 1)
    require(len(data) <= LIMIT, f"fixture file exceeds limit: {path.name}")
    return data


def private_write(path, data):
    with path.open("xb") as file:
        path.chmod(0o600)
        file.write(data)


def hash_file(path):
    with path.open("rb") as file:
        return hashlib.file_digest(file, "sha256").hexdigest()


def mode(path):
    return stat.S_IMODE(path.stat().st_mode)


def run(cwd, *args, expected=0):
    result = subprocess.run(args, cwd=cwd, capture_output=True, text=True, timeout=20)
    require(result.returncode == expected, result.stdout + result.stderr)
    return result.stdout


def check_static_ace(cwd, executable, cfg):
    for node, expectation, _ in ACE_RULES:
        result = run(cwd, executable, "--check-config-ace", cfg, ACE_GROUP, node, expectation)
        require(result.strip() == "static group ACE expectation matched", "unexpected ACE check output")
    denied_node = ACE_RULES[1][0]
    run(cwd, executable, "--check-config-ace", cfg, ACE_GROUP, denied_node, "allow", expected=1)


def marker(child, log, pattern):
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline:
        snapshot = read_small(log).decode("utf-8")
        if re.search(pattern, snapshot, re.MULTILINE):
            return
        require(child.poll() is None, snapshot)
        time.sleep(0.025)
    raise AssertionError(f"missing {pattern}: {read_small(log).decode('utf-8')}")


def console(child, text):
    child.stdin.write(text.encode("ascii") + b"\n")
    child.stdin.flush()


def start(kit, cfg, log, *, seed):
    with log.open("xb") as output, subprocess.Popen(
        [kit / "sixm-server", "--config", cfg], cwd=kit, stdin=subprocess.PIPE,
        stdout=output, stderr=subprocess.STDOUT
    ) as child:
        try:
            marker(child, log, r"listening on udp 127\.0\.0\.1:[1-9][0-9]{0,4} \(proto 8,")
            marker(child, log, r"RECOVERY_DECOY_EMPTY$")
            marker(child, log, r"RECOVERY_FIXTURE_" + ("EMPTY" if seed else "VALUES_OK") + "$")
            for node, _, decision in ACE_RULES:
                console(child, f"test_ace {ACE_GROUP} {node}")
                expected = f"console: {ACE_GROUP} is {decision} {node}."
                marker(child, log, re.escape(expected) + "$")
            if seed:
                console(child, "recovery_fixture_seed")
                marker(child, log, r"RECOVERY_FIXTURE_SEEDED$")
            console(child, "quit")
            require(child.wait(timeout=10) == 0, "server did not exit cleanly")
            output_bytes = read_small(log)
            require((b"RECOVERY_FIXTURE_SEEDED" in output_bytes) == seed, "unexpected seed operation")
            if not seed:
                require(b"RECOVERY_FIXTURE_EMPTY" not in output_bytes, "target did not start from restored state")
        finally:
            if child.poll() is None:
                child.kill()


def authored_resource(kit, name, script):
    resource = kit / "resources" / name
    resource.mkdir(parents=True, exist_ok=False)
    private_write(resource / "fxmanifest.lua", MANIFEST.encode("ascii"))
    private_write(resource / "server.lua", script.encode("ascii"))


def startup_recipe(kit):
    private_write(kit / "startup.cfg", f"ensure {RESOURCE}\nensure {DECOY}\n".encode("ascii"))


def installed_files(kit):
    authored_resource(kit, RESOURCE, SOURCE_LUA)
    authored_resource(kit, DECOY, DECOY_LUA)
    startup_recipe(kit)


def copy_fixture_resource(work, handoff, source, target):
    source_root, dest = source / "resources", target / "resources"
    entries = {"fxmanifest.lua", "server.lua"}
    before = set(target.iterdir())
    require(dest not in before, "copy destination must be absent in the pristine target kit")
    originals = {source_root / RESOURCE / name: image(source_root / RESOURCE / name) for name in entries}
    require(originals == {
        source_root / RESOURCE / "fxmanifest.lua": (MANIFEST.encode("ascii"), 0o600),
        source_root / RESOURCE / "server.lua": (SOURCE_LUA.encode("ascii"), 0o600),
    }, "cold source resource no longer matches the authored fixture")
    report = run(work, handoff, source_root, RESOURCE)
    parsed = re.fullmatch(r"declared server handoff v1: 1 resources, 2 files, sha256 ([0-9a-f]{64})\n", report)
    require(parsed is not None, "unexpected selected resource fingerprint")
    digest = parsed.group(1)
    copied_report = run(work, handoff, source_root, RESOURCE, "--copy", dest, "--expect", digest)
    require(copied_report == f"declared server copy v1: 1 resources, 2 files, sha256 {digest}\n",
            "unexpected verified copy receipt")
    require(set(target.iterdir()) == before | {dest}, "copy changed the target kit layout")
    copied = dest / RESOURCE
    for folder in (dest, copied):
        info = folder.lstat()
        require(stat.S_ISDIR(info.st_mode) and stat.S_IMODE(info.st_mode) == 0o700,
                "copied resource directory is not plain and private")
    require(set(dest.iterdir()) == {copied} and {p.name for p in copied.iterdir()} == entries,
            "copy included anything beyond the exact selected resource")
    for name in entries:
        path = copied / name
        info = path.lstat()
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1 and stat.S_IMODE(info.st_mode) == 0o600,
                "copied resource entry is not a private single-link regular file")
        require(image(path) == originals[source_root / RESOURCE / name], "copied resource bytes or mode differ")
    require(run(work, handoff, dest, RESOURCE, "--expect", digest) == report,
            "copied resource did not match the same selected fingerprint")
    print(f"verified private copy: {RESOURCE}, two files, sha256 {digest}; decoy and startup recipe excluded")
    print(f"copied file hashes: fxmanifest.lua {hash_file(copied / 'fxmanifest.lua')}; "
          f"server.lua {hash_file(copied / 'server.lua')}")
    return originals


def staged(work, kit, args, hashes):
    command = [sys.executable, STAGE]
    printed = run(work, *command, "stage", kit, "--server", args.server, "--bot", args.bot,
                  "--server-sha256", hashes[0], "--bot-sha256", hashes[1], "--lock-sha256", hashes[2],
                  "--source-commit", args.commit)
    digest = hash_file(kit / "SHA256SUMS")
    require(printed.strip() == f"stage ok; manifest SHA-256 {digest}", "stage receipt mismatch")
    require(run(work, *command, "check", kit, "--manifest-sha256", digest).strip() ==
            f"check ok; manifest SHA-256 {digest}", "pristine kit failed independent check")
    return digest


def image(path):
    return read_small(path), mode(path)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("server", type=lambda p: Path(p).absolute())
    parser.add_argument("bot", type=lambda p: Path(p).absolute())
    parser.add_argument("commit")
    parser.add_argument("--resource-handoff", type=lambda p: Path(p).absolute(),
                        help="explicit trusted resource_handoff binary built from the same exact checkout")
    args = parser.parse_args()
    files = (args.server, args.bot, ROOT / "Cargo.lock")
    if args.resource_handoff is not None:
        require(stat.S_ISREG(args.resource_handoff.lstat().st_mode), "handoff binary must be a plain file")
        files += (args.resource_handoff,)
    hashes = tuple(hash_file(path) for path in files)
    with tempfile.TemporaryDirectory(prefix="sixm-recovery-drill-") as tmp:
        work = Path(tmp)
        source, target = work / "source", work / "target"
        first = staged(work, source, args, hashes)
        second = staged(work, target, args, hashes)
        require(first == second, "the same trusted pair and sample yielded different staging")
        installed_files(source)
        if args.resource_handoff is None:
            installed_files(target)
        sample = read_small(source / "loopback.toml")
        require(tomllib.loads(sample.decode("utf-8")) == SAFE_SAMPLE, "unexpected staged loopback sample")
        for name, value in ((b"resources", b"resources"), (b"required_resource", RESOURCE.encode("ascii")),
                            (b"server_cfg", b"startup.cfg")):
            default = name + b' = ""\n'
            require(sample.count(default) == 1, "staged sample changed its expected defaults")
            sample = sample.replace(default, name + b' = "' + value + b'"\n')
        sample += "".join(f'\nace = "add_ace {ACE_GROUP} {node} {action}"\n'
                          for node, action, _ in ACE_RULES).encode("ascii")
        source_cfg = source / CFG_NAME
        private_write(source_cfg, sample)
        check_static_ace(work, source / "sixm-server", source_cfg)
        start(source, source_cfg, work / "source.log", seed=True)
        copied_sources = {}
        if args.resource_handoff is not None:
            copied_sources = copy_fixture_resource(work, args.resource_handoff, source, target)
            authored_resource(target, DECOY, DECOY_LUA)
            startup_recipe(target)

        source_journal = source / "sixm-kvp" / JOURNAL
        source_before = {p: image(p) for p in (source_cfg, source_journal)}
        require(source_before[source_journal][0], "source did not create a cold journal")
        cold = work / "cold"
        cold.mkdir(mode=0o700)
        cold_journal = cold / JOURNAL
        private_write(cold_journal, source_before[source_journal][0])
        snapshot = cold / "config"
        executable = target / "sixm-server"
        run(work, source / "sixm-server", "--snapshot-config", source_cfg, snapshot)
        cold_cfg = snapshot / "sixm-server.snapshot.toml"
        require(image(cold_cfg) == (sample, 0o600) and image(cold_journal) == (
            source_before[source_journal][0], 0o600), "cold backup mismatch")
        backup_before = {p: image(p) for p in (cold_cfg, cold_journal)}

        restored_cfg_root = target / "restored-config"
        run(work, executable, "--restore-config", cold_cfg, restored_cfg_root)
        target_cfg = restored_cfg_root / CFG_NAME
        check_static_ace(work, executable, target_cfg)
        report = run(work, executable, "--check-host-layout", target_cfg, target)
        require(report.strip() == "static host layout and required resource declarations passed; startup not tested",
                "expected required resource static plan for actual WORKDIR")
        target_kvp = target / "sixm-kvp"
        run(work, executable, "--restore-resource-kvp", RESOURCE, cold_journal, target_kvp)
        target_journal = target_kvp / JOURNAL
        require(mode(restored_cfg_root) == mode(target_kvp) == 0o700, "restore directories are not private")
        target_before = {p: image(p) for p in (target_cfg, target_journal)}
        require(target_before[target_cfg] == backup_before[cold_cfg] and
                target_before[target_journal] == backup_before[cold_journal], "restored copies do not match")
        print(f"two pristine staged kits verified; manifest SHA-256 {first}")
        print("cold config and one journal restored byte-exact at mode 0600; explicit WORKDIR static check passed")
        start(target, target_cfg, work / "target.log", seed=False)
        require({p: image(p) for p in source_before} == source_before, "source files changed")
        require({p: image(p) for p in copied_sources} == copied_sources, "source resource bytes or modes changed")
        require({p: image(p) for p in backup_before} == backup_before, "backup files changed")
        require(tuple(hash_file(path) for path in files) == hashes, "trusted inputs changed")
        config_equal = image(target_cfg) == target_before[target_cfg]
        journal_equal = image(target_journal) == target_before[target_journal]
        print("both hosts: synthetic group static allow/deny and mismatch exit, and matching live console ACE outcomes")
        print("separate protocol-8 IPv4 localhost starts: source stdin seeded; target read typed values without seeding; decoy empty; both exit 0")
        print(f"source and backups unchanged; after normal target run config bytes/mode unchanged={config_equal}; "
              f"journal bytes/mode unchanged={journal_equal}")


if __name__ == "__main__":
    main()
