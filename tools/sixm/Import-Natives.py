#!/usr/bin/env python3
"""Rebuild crates/sixm-natives/data from checkouts of the public GTA VI native databases.

    git clone https://github.com/0x000NULL/vicehook
    git clone https://github.com/VI-MP/VI-MP
    git clone https://github.com/argonz-dev/gtavi-natives-db
    python3 -I tools/sixm/Import-Natives.py vicehook VI-MP gtavi-natives-db

Writes gta6-natives.json (named natives) and fivem-functions.json (FiveM names to compare with).
Then run `SIXM_UPDATE_GENERATED=1 cargo test -p sixm-natives` to refresh what is made from them.
Sources, licences and what is left out: crates/sixm-natives/data/README.md.

No address is ever written: the databases' RVAs belong to one build of the game, and SixM finds natives
by hash in the running game.
"""
import json
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DATA = ROOT / "crates/sixm-natives/data"
TIMESTAMP = 1794606036  # the PE timestamp of the build the client checks (docs/sixm/vodka-facts.md)
# Names SixM found wrong by reading what the native does (docs/research/native-handlers.md).
WRONG = {"0x9CD285459F2C40F9": "GET_VEHICLE_COLOURS"}
NAME = re.compile(r"_?[A-Z][A-Z0-9_]*")
FIVEM_NAME = re.compile(r"[A-Z][A-Za-z0-9_]*")
TYPES = {"any", "bool", "entity", "float", "int", "uint", "vector3"}


def load(path):
    return json.loads(path.read_text(encoding="utf-8"))


def commit(repo):
    return subprocess.run(["git", "-C", str(repo), "rev-parse", "HEAD"], check=True, capture_output=True, text=True).stdout.strip()


def key(native_id):
    value = int(native_id, 16)
    if not 0 < value < 1 << 64:
        raise SystemExit(f"bad native id {native_id!r}")
    return f"0x{value:016X}"


def same(a, b):
    """Whether two spellings (GET_ENTITY_COORDS, GetEntityCoords) are one name."""
    return a.replace("_", "").lower() == b.replace("_", "").lower()


def natives(vicehook, vimp, argonz):
    db = load(vicehook / f"data/natives-{TIMESTAMP}.json")
    overlay = load(vicehook / "data/native-names.json")
    own = load(vimp / "tools/natives_vimp_names.json")
    for what, stamp in (("NativeDB", db["build"]["pe_timestamp"]), ("ViceHook names", overlay["build"]["pe_timestamp"])):
        if stamp != TIMESTAMP:
            raise SystemExit(f"{what} is for build {stamp}, not {TIMESTAMP}")
    vh = {key(e["id"]): e for e in overlay["names"]}
    fixes = {key(i): e for i, e in own["corrections"].items()}
    found = {key(i): e for i, e in own["natives"].items()}
    sdk = {key(e["hash"]): e["name"] for e in load(ROOT / "tools/shvi/shvi_native_names.json")}
    static = {key(e["hash"]): e for e in load(argonz / "data/natives.json") if int(e["hash"], 16) < 0xFFFFFFFF00000000}

    rows = {}
    for name, e in db["natives"].items():
        i = key(e["id"])
        if i in rows:
            raise SystemExit(f"{i} is in the NativeDB twice")
        bad = [t for t in e["params"] + [e["ret"]] if t not in TYPES and t is not None and not re.fullmatch(r"cells\d+", t)]
        if bad:
            raise SystemExit(f"{i} has unknown types {bad}")
        named = not name.startswith("_0x")
        # What each source calls it; the first in this order names it.
        says = {}
        if i in fixes and fixes[i]["name"]:
            says["vimp"] = (fixes[i]["name"], "vimp")
        if named:
            says["nativedb"] = (name, e["confidence"])
        if i in found:
            says["vimp"] = (found[i]["name"], "vimp")
        if i in vh:
            says["vicehook"] = (vh[i]["name"], vh[i]["confidence"])
        if i in sdk:
            says["sdk"] = (sdk[i], "sdk")
        says = {source: said for source, said in says.items() if not (i in WRONG and same(said[0], WRONG[i]))}
        s = static.get(i)
        if s and s["confidence"] in ("verified_static", "candidate"):
            says["argonz"] = (s["name"], "argonz")
        elif s and s["confidence"] == "named_upstream":
            says["argonz"] = (s["name"], "argonz")
        fix = fixes.get(i, {})
        rows[i] = {
            "id": i, "ns": fix.get("namespace") or found.get(i, {}).get("namespace") or e["namespace"], "ret": e["ret"],
            "params": fix.get("params") or found.get(i, {}).get("params") or e["params"], "says": says,
            "wrong": name if named and i in fixes and fixes[i]["name"] is None else None,
        }

    # A name goes to one native: sources are asked in order, and a name already given isn't given again.
    # argonz's own names are descriptions of handlers rather than script names, so they never name a native.
    taken = set()
    for source in ("nativedb", "vimp", "vicehook", "sdk"):
        for row in rows.values():
            if "name" in row or source not in row["says"]:
                continue
            name, confidence = row["says"][source]
            corrected = row["id"] in fixes and "nativedb" in row["says"] and not same(fixes[row["id"]]["name"] or "", row["says"]["nativedb"][0])
            if source == "nativedb" and corrected:
                continue
            if not NAME.fullmatch(name):
                raise SystemExit(f"{row['id']}: odd name {name!r}")
            if name.replace("_", "") in taken:
                continue
            taken.add(name.replace("_", ""))
            row.update(name=name, confidence=confidence, source=source)

    out = []
    for row in sorted((r for r in rows.values() if "name" in r), key=lambda r: r["name"].lstrip("_")):
        others = {s: n for s, (n, _) in row["says"].items() if s != row["source"]}
        if row["wrong"]:
            others["nativedb"] = row["wrong"]
        e = {k: row[k] for k in ("name", "id", "ns", "ret", "params", "confidence", "source")}
        agree = sorted(s for s, n in others.items() if same(n, row["name"]))
        differ = {s: n for s, n in sorted(others.items()) if not same(n, row["name"])}
        if agree:
            e["agree"] = agree
        if differ:
            e["differ"] = differ
        out.append(e)
    return out, len(rows)


def fivem_functions(vimp):
    """FiveM's names, as VI:MP's comparison with FiveM's public reference lists them."""
    text = (vimp / "docs/FIVEM-NATIVES.md").read_text(encoding="utf-8")

    def section(title):
        m = re.search(rf"^### {re.escape(title)}\n\n(.*?)$", text, re.M)
        if not m:
            raise SystemExit(f"FIVEM-NATIVES.md has no section {title!r}")
        return re.findall(r"`([A-Za-z0-9_]+)`", m[1])

    sides = {}
    for title, side in (("Missing on both sides", "both"), ("Missing on the server", "server"), ("Missing on the client", "client")):
        for n in section(title):
            sides.setdefault(n, set()).update(("client", "server") if side == "both" else (side,))
    for f in load(vimp / "tools/vimp_api_docs.json")["cfx"]:
        if f["origin"] == "fivem" and FIVEM_NAME.fullmatch(f["name"]):
            sides.setdefault(f["name"], set()).update(("client", "server") if f["side"] == "shared" else (f["side"],))
    common = re.search(r'^COMMON = """\n(.*?)"""', (vimp / "tools/compat_report.py").read_text(encoding="utf-8"), re.M | re.S)
    if not common:
        raise SystemExit("compat_report.py has no COMMON list")
    common = common[1].split()
    for n in [*sides, *common]:
        if not FIVEM_NAME.fullmatch(n):
            raise SystemExit(f"odd FiveM name {n!r}")
    return {n: sorted(s) for n, s in sorted(sides.items()) if n not in common}, list(dict.fromkeys(common))


def write(path, head, lists):
    """JSON with one entry a line, so that updates diff well."""
    dump = lambda v: json.dumps(v, ensure_ascii=True)
    parts = [f" {dump(k)}: {dump(v)}" for k, v in head.items()]
    for k, v in lists.items():
        if isinstance(v, dict):
            parts.append(f" {dump(k)}: {{\n" + ",\n".join(f"  {dump(a)}: {dump(b)}" for a, b in v.items()) + "\n }")
        else:
            parts.append(f" {dump(k)}: [\n" + ",\n".join("  " + dump(e) for e in v) + "\n ]")
    path.write_text("{\n" + ",\n".join(parts) + "\n}\n", encoding="utf-8")


def main():
    if len(sys.argv) != 4:
        raise SystemExit(__doc__)
    vicehook, vimp, argonz = map(Path, sys.argv[1:])
    commits = {"0x000NULL/vicehook": commit(vicehook), "VI-MP/VI-MP": commit(vimp), "argonz-dev/gtavi-natives-db": commit(argonz)}
    rows, total = natives(vicehook, vimp, argonz)
    write(DATA / "gta6-natives.json", {
        "attribution": "GTA VI NativeDB from ScriptHook VI (https://github.com/modpapi/scripthook-vi), CC BY 4.0, via ViceHook. Changed by SixM: see README.md.",
        "build": "1.0.2.1", "pe_timestamp": TIMESTAMP, "commits": commits, "total": total,
    }, {"natives": rows})
    functions, common = fivem_functions(vimp)
    write(DATA / "fivem-functions.json", {
        "attribution": "Names compared by VI:MP (https://github.com/VI-MP/VI-MP), GPL-3.0-or-later.", "commit": commits["VI-MP/VI-MP"],
    }, {"common": common, "functions": functions})
    print(f"{len(rows)} of {total} natives named; {dict(Counter(r['source'] for r in rows))}")
    print(f"names that differ between sources: {sum('differ' in r for r in rows)}")
    print(f"{len(functions)} FiveM functions, {len(common)} common natives")


if __name__ == "__main__":
    main()
