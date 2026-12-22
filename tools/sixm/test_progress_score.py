import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import progress_score as scorer
from progress_score import ledger_rows


class LedgerEvidenceTests(unittest.TestCase):
    def check_status(self, status, expected):
        text = ("## v1.0.0 — Stable acceptance ledger\n"
                f"| 01 | Clean install | {status} |\n")
        # These syntax cases assume regular files. Exercise real trees below.
        with patch("subprocess.check_output", return_value=b"100644 blob "):
            self.assertEqual(list(ledger_rows(text, "tree")), [("01", expected)])

    def test_missing_link(self):
        for status in ("Closed", "Passed 2026-12-13", "Done report.md"):
            with self.subTest(status=status):
                self.check_status(status, False)

    def test_malformed_link(self):
        for link in ("[2026-12-13]()", "[2026-12-13](report.md", "[report]( )",
                     "[report](#section)", "[](report.md)", "[report](https://)",
                     "[report](bad path)", "![image](report.md)"):
            with self.subTest(link=link):
                self.check_status(f"Closed {link}", False)

    def test_report_date_can_be_in_the_document(self):
        for target in ("../reports/install.md#run", "https://example.org/run/1"):
            with self.subTest(target=target):
                self.check_status(f"Passed [report]({target})", True)

    def test_link_in_another_cell(self):
        self.check_status("Done | [report](report.md)", False)

    def test_dated_report(self):
        for word in ("Closed", "PASSED", "Done"):
            with self.subTest(word=word):
                self.check_status(f"{word} [2026-12-13](reports/2026-12-13.md)", True)

    def test_open_with_link(self):
        self.check_status("Open [2026-12-13](reports/2026-12-13.md)", False)

    def test_hidden_or_literal_links(self):
        for text in ("`[run](run.md)`", "``a ` [run](run.md)``",
                     "<!-- [run](run.md) -->", "<!-- [run](run.md)"):
            with self.subTest(text=text):
                self.check_status(f"Done {text}", False)
        self.check_status("Done `example` <!-- note --> [run](run.md)", True)

    def test_directory_targets(self):
        for target in (".", "..", "./", "../", "reports/", "reports/..",
                       "reports/#run", "https://example.org", "https://example.org/r/"):
            with self.subTest(target=target):
                self.check_status(f"Closed [run]({target})", False)

    def test_parentheses_and_titles(self):
        for link in ('[run](reports/run(1).md "test run")',
                     "[run](https://example.org/r(a(b)) 'title')",
                     "[run](run.md (title))", "[run](run(1).md)"):
            with self.subTest(link=link):
                self.check_status(f"Passed {link}", True)
        for link in ('[run](run.md "unfinished)', "[run](run(1.md)"):
            with self.subTest(link=link):
                self.check_status(f"Passed {link}", False)


class ProgressCheckTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.git("init", "-q")
        self.write(scorer.PARITY, "## Example\n| Item | Open |\n")
        self.write(scorer.ROADMAP, "## Acceptance ledger\n| 01 | Test |\n")
        self.write(scorer.README, "Intro\n" + scorer.progress_block(0) + "\n")
        self.write(scorer.BAR_SVG, scorer.progress_svg(0))
        self.git("add", ".")
        self.git("-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                 "commit", "-qm", "baseline")

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.root, text=True).strip()

    def write(self, name, text):
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")

    def check(self, *args, error=None):
        outputs = [self.root / name for name in (scorer.README, scorer.BAR_SVG)]
        before = [p.read_bytes() for p in outputs]
        result = subprocess.run(
            [sys.executable, str(Path(scorer.__file__).resolve()), "--check", *args],
            cwd=self.root, text=True, capture_output=True)
        self.assertEqual(before, [p.read_bytes() for p in outputs])
        if error:
            self.assertNotEqual(result.returncode, 0)
            self.assertIn(error, result.stderr)
        else:
            self.assertEqual(result.returncode, 0, result.stderr)
        return result.stdout

    def test_local_report_follows_selected_tree(self):
        self.write(scorer.ROADMAP, "## Acceptance ledger\n"
                   "| 01 | Test | Done [run](./reports/run%201.md?view=1#result) |\n")
        self.git("add", scorer.ROADMAP)
        self.git("-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                 "commit", "-qm", "missing report")
        self.assertIn("ledger 0/1", self.check())
        self.write("docs/sixm/reports/run 1.md", "synthetic test report")
        self.assertIn("ledger 0/1", self.check())
        self.git("add", ".")
        self.check("--ref", self.git("write-tree"), error="stale progress")
        self.write(scorer.README, scorer.progress_block(20))
        self.write(scorer.BAR_SVG, scorer.progress_svg(20))
        self.git("add", ".")
        tree = self.git("write-tree")
        self.assertIn("ledger 0/1", self.check())
        output = self.check("--ref", tree, "--base", "HEAD")
        self.assertIn("ledger 1/1", output)
        self.assertIn("change since HEAD: +20.0 points", output)
        self.git("read-tree", "HEAD")
        (self.root / "docs/sixm/reports/run 1.md").rename(self.root / "moved.md")
        self.assertIn("ledger 1/1", self.check("--ref", tree))

    def test_report_paths_and_modes(self):
        self.write("docs/report.md", "fixture")
        self.write("docs/sixm/data/run.md", "fixture")
        self.write("docs/sixm/bad%zz", "fixture")
        self.git("add", ".")
        blob = self.git("rev-parse", ":docs/report.md")
        self.git("update-index", "--add", "--cacheinfo", "120000", blob,
                 "docs/sixm/link.md")
        targets = ["../report.md", "data/run.md#ok", "https://example.org/run",
                   "data", "link.md", "data/*.md", "#only", "?only", "bad%zz",
                   "data/%00run.md", "data/%ff", "/docs/report.md",
                   "../../../docs/report.md", "%2e%2e/../../docs/report.md"]
        rows = [f"| {i} | Test | Closed [run]({target}) |"
                for i, target in enumerate(targets, 1)]
        self.write(scorer.ROADMAP, "## Acceptance ledger\n" + "\n".join(rows))
        total = 100 * scorer.LEDGER_WEIGHT * 3 / len(rows)
        self.write(scorer.README, scorer.progress_block(total))
        self.write(scorer.BAR_SVG, scorer.progress_svg(total))
        self.git("add", scorer.ROADMAP, scorer.README, scorer.BAR_SVG)
        output = self.check("--ref", self.git("write-tree"), "--base", "HEAD")
        self.assertEqual([line.strip() for line in output.splitlines()
                          if line.endswith(": closed")],
                         ["ledger 1: closed", "ledger 2: closed", "ledger 3: closed"])

    def test_stale_outputs(self):
        for name, stale in ((scorer.README, scorer.progress_block(80)),
                            (scorer.BAR_SVG, scorer.progress_svg(80))):
            with self.subTest(name=name):
                self.git("checkout", "HEAD", "--", ".")
                self.write(name, stale)
                self.git("add", name)
                self.check("--ref", self.git("write-tree"), error=name)

    def test_invalid_markers(self):
        block = scorer.progress_block(0)
        for marker in (scorer.BAR_START, scorer.BAR_END):
            for text in (block.replace(marker, ""), block + marker,
                         scorer.BAR_END + scorer.BAR_START):
                with self.subTest(text=text):
                    self.write(scorer.README, text)
                    self.git("add", scorer.README)
                    self.check("--ref", self.git("write-tree"), error="markers")

    def test_staged_tree_and_head_ignore_working_files(self):
        self.write(scorer.PARITY, "## Example\n| Item | Done |\n")
        self.git("add", ".")
        self.check("--ref", self.git("write-tree"), error="stale progress")
        self.write(scorer.README, scorer.progress_block(80))
        self.write(scorer.BAR_SVG, scorer.progress_svg(80))
        self.git("add", ".")
        tree = self.git("write-tree")
        self.write(scorer.README, "unstaged")
        self.write(scorer.BAR_SVG, "unstaged")
        self.assertIn("HEAD: 0.0%", self.check())
        self.assertIn("80.0%", self.check("--ref", tree))
        self.assertEqual(tree, self.git("write-tree"))
        self.check("--readme", error="--readme")
