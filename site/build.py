#!/usr/bin/env python3
"""Build the SixM website into site/_site. Standard library only.

    python3 site/build.py
    python3 -m http.server -d site/_site

The progress figure and the status lists come from the same documents as the
README bar, so the site never claims more than the repository does. The build
stops if a link points to a repository file that does not exist.
"""
import html
import re
import shutil
import sys
from pathlib import Path
from urllib.parse import unquote

SITE = Path(__file__).resolve().parent
ROOT = SITE.parent
OUT = SITE / "_site"
sys.path.insert(0, str(ROOT / "tools" / "sixm"))
import progress_score  # noqa: E402

# Pin both platforms to one published release. Update together after testing.
VERSION = "0.0.92-sixm.6"
WINDOWS_BYTES = 12963748

SOURCES = ("index.html", "404.html", "style.css")
REPO_LINK = re.compile(r'href="https://github\.com/smacket-dev/SixM/(?:blob|tree)/main/([^"#?]+)')
# Evidence level: (CSS class, label). Best evidence first.
LEVELS = {
    "done": ("done", "Done"),
    "verified": ("verified", "Verified in game"),
    "local": ("local", "Seen working in game on one PC"),
    "code": ("code-level", "Implemented, awaiting game checks"),
    "partial": ("partial", "Partly built"),
    "open": ("open", "Not built yet"),
}


def read(path):
    return (ROOT / path).read_text(encoding="utf-8")


def find(pattern, path):
    match = re.search(pattern, read(path))
    if not match:
        sys.exit(f"{path}: no match for {pattern!r}")
    return match.group(1)


def key(rows):
    out = []
    for level, (css, label) in LEVELS.items():
        count = sum(row[2] == level for row in rows)
        if count:
            out.append(f'<li class="dot {css}">{label}: {count}</li>')
    return "".join(out)


def status(rows):
    order = list(LEVELS)
    out = []
    for section in dict.fromkeys(row[0] for row in rows):
        items = sorted((r for r in rows if r[0] == section), key=lambda r: order.index(r[2]))
        # "0.2 · Gameplay sync" -> "Gameplay sync"
        name = html.escape(section.split("·")[-1].strip())
        meter = "".join(
            f'<i class="{LEVELS[level][0]}" style="flex:{n}"></i>'
            for level in order if (n := sum(r[2] == level for r in items)))
        lines = "".join(
            f'<li class="dot {LEVELS[level][0]}"><span class="sr">{LEVELS[level][1]}: </span>'
            f'{html.escape(capability)}<small aria-hidden="true">{level.capitalize()}</small></li>'
            for _, capability, level in items)
        out.append(f'<details><summary>{name}<span class="meter" aria-hidden="true">{meter}</span>'
                   f'</summary><ul>{lines}</ul></details>')
    return "\n".join(out)


def main():
    rows = list(progress_score.parity_rows(read(progress_score.PARITY)))
    if not rows:
        sys.exit(f"{progress_score.PARITY}: no capability rows")
    archive = f"SixM-{VERSION}" if "-sixm." in VERSION else f"SixM-v{VERSION}"
    values = {
        "version": VERSION,
        "size": f"{WINDOWS_BYTES / (1024 ** 2):.1f}",
        "archive": f"https://github.com/smacket-dev/SixM/releases/download/v{VERSION}/{archive}",
        "progress": find(r"Progress to v1\.0: ([\d.]+)%", progress_score.README),
        "key": key(rows),
        "status": status(rows),
    }
    shutil.rmtree(OUT, ignore_errors=True)
    shutil.copytree(SITE / "assets", OUT / "assets")
    for name in SOURCES:
        text = (SITE / name).read_text(encoding="utf-8")
        if name.endswith(".html"):
            text = re.sub(r"\{\{(\w+)\}\}", lambda m: values[m.group(1)], text)
            for target in REPO_LINK.findall(text):
                if not (ROOT / unquote(target)).exists():
                    sys.exit(f"{name}: links to missing repository file {target}")
        (OUT / name).write_text(text, encoding="utf-8")
    print(f"built {OUT} ({values['progress']}%, {len(rows)} capabilities)")


if __name__ == "__main__":
    main()
