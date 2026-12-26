#!/usr/bin/env python3
"""Full-scope progress score for SixM.

Reads docs/sixm/FEATURE-PARITY.md and the v1.0 ledger in docs/sixm/ROADMAP.md
at a git ref and prints one percentage. The method is in
docs/sixm/PROGRESS-SCORE.md. Standard library only.

    python3 tools/sixm/progress_score.py                 # score HEAD
    python3 tools/sixm/progress_score.py --ref main --base main~1   # change
    python3 tools/sixm/progress_score.py --readme        # refresh README bar
"""
import argparse
import posixpath
import re
import subprocess
import sys
from urllib.parse import unquote

PARITY = "docs/sixm/FEATURE-PARITY.md"
ROADMAP = "docs/sixm/ROADMAP.md"

# Credit for each evidence level in FEATURE-PARITY's second column.
LEVELS = {
    "open": 0.0,
    "partial": 0.2,
    "code": 0.4,
    "local": 0.6,
    "verified": 0.8,
    "done": 1.0,
}
PARITY_WEIGHT = 0.8
LEDGER_WEIGHT = 0.2
README = "README.md"
BAR_START = "<!-- sixm-progress:start -->"
BAR_END = "<!-- sixm-progress:end -->"
BAR_SVG = "docs/sixm/branding/progress.svg"
LEDGER_CLOSED = re.compile(r"^(closed|passed|done)\b", re.I)
LITERAL = re.compile(r"<!--.*?(?:-->|$)|(?<!`)(`+)(?!`).*?(?<!`)\1(?!`)")
LINK_START = re.compile(r"(?<![!\\])\[(?!\s*\])[^\[\]]+\]\(\s*")
LINK_END = re.compile(r"""(?:\s+(?:"[^"]*"|'[^']*'|\([^()]*\)))?\s*\)""")


def tracked_report(ref, path):
    """Resolve a local URL path from the roadmap, without following symlinks."""
    if re.search(r"%(?![0-9a-fA-F]{2})", path):
        return False
    try:
        path = unquote(path, errors="strict")
    except UnicodeDecodeError:
        return False
    if (re.search(r"[\x00-\x1f\x7f\\]", path) or path.startswith("/")
            or re.match(r"[A-Za-z][A-Za-z0-9+.-]*:", path)
            or posixpath.basename(path) in ("", ".", "..")):
        return False
    name = posixpath.normpath(posixpath.join(posixpath.dirname(ROADMAP), path))
    if name.startswith("../"):
        return False
    entry = subprocess.check_output([
        "git", "--literal-pathspecs", "ls-tree", "--full-tree", "-z", ref, "--", name])
    return entry.startswith((b"100644 blob ", b"100755 blob "))


def has_report_link(status, ref):
    """Check simple inline links. Reviewers verify the date, build and result."""
    # Ignore code spans and comments. Support plain labels, bare destinations
    # with balanced parentheses, and optional single-line titles.
    text = LITERAL.sub(" ", status)
    for link in LINK_START.finditer(text):
        start = end = link.end()
        depth = 0
        while end < len(text):
            char = text[end]
            if char.isspace() or (char == ")" and not depth):
                break
            if char == "(":
                depth += 1
            elif char == ")":
                depth -= 1
            end += 1
        if depth or not LINK_END.match(text, end):
            continue

        target = text[start:end]
        if not re.fullmatch(r"""[^\s<>"\\]+""", target):
            continue
        path = re.split(r"[?#]", target, maxsplit=1)[0]
        if re.match(r"https://", path, re.I):
            host, _, path = path[8:].partition("/")
            if host and posixpath.basename(path) not in ("", ".", ".."):
                return True
        elif tracked_report(ref, path):
            return True
    return False


def show(ref, path):
    try:
        return subprocess.run(
            ["git", "show", f"{ref}:{path}"], check=True,
            capture_output=True, text=True).stdout
    except subprocess.CalledProcessError as e:
        sys.exit(f"cannot read {path} at {ref}: {e.stderr.strip()}")


def cells(line):
    return [c.strip() for c in line.strip().strip("|").split("|")]


def parity_rows(text):
    """Yield (section, capability, level) for each capability row."""
    section = None
    for line in text.splitlines():
        if line.startswith("## "):
            section = line[3:].strip()
            continue
        if not line.startswith("|") or section is None:
            continue
        c = cells(line)
        if len(c) < 2 or c[0] in ("Capability", "Gate") or set(c[0]) <= set("-: "):
            continue
        word = re.match(r"[A-Za-z]+", c[1])
        level = word.group(0).lower() if word else ""
        if level not in LEVELS:
            sys.exit(f"unknown evidence level {c[1][:30]!r} in row {c[0]!r}")
        yield section, c[0], level


def ledger_rows(text, ref):
    """Yield (gate, closed) for the v1.0 acceptance ledger."""
    inside = False
    for line in text.splitlines():
        if line.startswith("## "):
            inside = "acceptance ledger" in line.lower()
            continue
        if not inside or not line.startswith("|"):
            continue
        c = cells(line)
        if not c[0].isdigit():
            continue
        status = c[2] if len(c) >= 3 else ""
        closed = bool(LEDGER_CLOSED.match(status) and has_report_link(status, ref))
        yield c[0], closed


def resolve_tree(ref):
    """Pin all scoring and output reads to one immutable snapshot."""
    tree = subprocess.run(
        ["git", "rev-parse", "--verify", "--end-of-options", f"{ref}^{{tree}}"],
        capture_output=True, text=True)
    if tree.returncode:
        sys.exit(f"cannot resolve {ref}: {tree.stderr.strip()}")
    return tree.stdout.strip()


def score(ref):
    rows = list(parity_rows(show(ref, PARITY)))
    gates = list(ledger_rows(show(ref, ROADMAP), ref))
    p = sum(LEVELS[l] for _, _, l in rows) / len(rows)
    g = sum(c for _, c in gates) / len(gates) if gates else 0.0
    total = 100 * (PARITY_WEIGHT * p + LEDGER_WEIGHT * g)
    return total, rows, gates, p, g


def progress_block(total):
    return (f"{BAR_START}\n<p align=\"center\">\n"
            f"  <b>Progress to v1.0: {total:.1f}%</b><br>\n"
            f"  <img src=\"{BAR_SVG}\" alt=\"{total:.1f}% complete\" width=\"100%\">\n"
            f"</p>\n{BAR_END}")


def progress_svg(total):
    """A banner-wide bar in the README badge colours (see BRANDING.md)."""
    w, h, pad = 1000, 18, 2
    fill = max(0.0, min(1.0, total / 100)) * (w - 2 * pad)
    r = (h - 2 * pad) / 2
    return (f'<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" '
            f'viewBox="0 0 {w} {h}" role="img" aria-label="{total:.1f}% complete">\n'
            f'  <rect x="0.5" y="0.5" width="{w - 1}" height="{h - 1}" rx="{h / 2 - 0.5}" '
            f'fill="#11131E" stroke="#35394D"/>\n'
            f'  <rect x="{pad}" y="{pad}" width="{fill:.1f}" height="{h - 2 * pad}" '
            f'rx="{r}" fill="#FF713B"/>\n</svg>\n')


def check_progress(ref, total):
    """Compare the generated output with the same tree used for scoring."""
    text = show(ref, README)
    if (text.count(BAR_START) != 1 or text.count(BAR_END) != 1
            or text.index(BAR_START) > text.index(BAR_END)):
        sys.exit(f"{README} at {ref}: expected one ordered pair of progress markers")
    stale = []
    if progress_block(total) not in text:
        stale.append(README)
    if show(ref, BAR_SVG) != progress_svg(total):
        stale.append(BAR_SVG)
    if stale:
        sys.exit(f"stale progress at {ref}: {', '.join(stale)}")


def write_readme(total, path=README):
    """Replace the marked README block and redraw the bar SVG. True if either changed."""
    with open(path, encoding="utf-8") as f:
        text = f.read()
    start, end = text.find(BAR_START), text.find(BAR_END)
    if start < 0 or end < start:
        sys.exit(f"{path} has no {BAR_START} ... {BAR_END} block")
    new = text[:start] + progress_block(total) + text[end + len(BAR_END):]
    changed = new != text
    if changed:
        with open(path, "w", encoding="utf-8", newline="") as f:
            f.write(new)
    svg = progress_svg(total)
    try:
        with open(BAR_SVG, encoding="utf-8") as f:
            old_svg = f.read()
    except FileNotFoundError:
        old_svg = None
    if svg != old_svg:
        with open(BAR_SVG, "w", encoding="utf-8", newline="") as f:
            f.write(svg)
        changed = True
    return changed


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--ref", default="HEAD")
    ap.add_argument("--base", help="compare with this ref")
    output = ap.add_mutually_exclusive_group()
    output.add_argument("--check", action="store_true",
                        help="verify README and SVG at --ref without writing")
    output.add_argument("--readme", action="store_true",
                        help="write the score into README.md's progress block")
    a = ap.parse_args()
    ref = resolve_tree(a.ref)
    total, rows, gates, p, g = score(ref)
    if a.check:
        check_progress(ref, total)
    closed = sum(c for _, c in gates)
    print(f"{a.ref}: {total:.1f}%  (parity {100*p:.1f}% of {len(rows)} rows, "
          f"ledger {closed}/{len(gates)} gates)")
    sections = {}
    for s, _, l in rows:
        sections.setdefault(s, []).append(LEVELS[l])
    for s, v in sections.items():
        print(f"  {s}: {100*sum(v)/len(v):.0f}% ({len(v)} rows)")
    if a.readme:
        print("README.md and bar updated" if write_readme(total) else "README.md unchanged")
    if a.base:
        btotal, brows, bgates, _, _ = score(resolve_tree(a.base))
        print(f"change since {a.base}: {total - btotal:+.1f} points")
        before = {(s, n): l for s, n, l in brows}
        for s, n, l in rows:
            if before.get((s, n)) != l:
                print(f"  {n}: {before.get((s, n), 'new')} -> {l}")
        for k in before.keys() - {(s, n) for s, n, _ in rows}:
            print(f"  {k[1]}: removed")
        bclosed = dict(bgates)
        for gate, c in gates:
            if bclosed.get(gate) != c:
                print(f"  ledger {gate}: {'closed' if c else 'reopened'}")


if __name__ == "__main__":
    main()
