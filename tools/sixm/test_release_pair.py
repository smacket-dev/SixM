"""Cross-platform release validation fixtures. Run with Python 3.11+."""
import hashlib
from pathlib import Path
import runpy
import tempfile
import unittest
import zipfile

module = runpy.run_path(str(Path(__file__).with_name("release_pair.py")))
plan, verify = module["plan"], module["verify"]


class ReleaseTest(unittest.TestCase):
    def test_channels(self):
        self.assertEqual(plan("7", "0.0.92", True),
                         dict(revision="7", stable="", label="0.0.92-sixm.7"))
        for version in ("0.1.0", "0.2.1", "1.0.0"):
            self.assertEqual(plan(version, version, False),
                             dict(revision="", stable=version, label="v" + version))
            with self.assertRaises(ValueError):
                plan(version, version, True)

    def test_reject_mismatch_and_noncanonical_input(self):
        for request, core in [("0.1.1", "0.1.0"), ("7", "0.1.0"), ("0.0.92", "0.0.92"),
                              ("0", "0.0.92"), ("65536", "0.0.92"), ("01", "0.0.92"),
                              ("7\nstable=0.1.0", "0.0.92"), ("1.0.0", "1.0.0-rc.1"),
                              ("01.0.1", "01.0.1"), ("1.0.65536", "1.0.65536")]:
            with self.subTest(request=request, core=core), self.assertRaises(ValueError):
                plan(request, core, False)

    def pair(self, label, wrong=None):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        version = label.removeprefix("v")
        for platform in ("", "-linux-x86_64"):
            stem = f"SixM-{label}{platform}"
            with zipfile.ZipFile(root / (stem + ".zip"), "w") as z:
                build = "0.0.1" if wrong == platform else version
                z.writestr(f"{stem}/server/BUILD.txt", build + "\n")
        digest = hashlib.sha256((root / f"SixM-{label}.zip").read_bytes()).hexdigest()
        (root / f"SixM-{label}-release-notes.md").write_text(
            f"SixM {version} - Launcher 3.0.9\nSHA-256 of the zip: `{digest}`\n", encoding="utf-8-sig")
        return root

    def test_both_channels_and_digests(self):
        for label in ("0.0.92-sixm.7", "v0.1.0", "v0.2.1"):
            root = self.pair(label)
            self.assertEqual(verify(root, label),
                             {p.name: hashlib.sha256(p.read_bytes()).hexdigest() for p in root.glob("*.zip")})

    def test_reject_mismatched_build_on_either_platform(self):
        for platform in ("", "-linux-x86_64"):
            with self.assertRaisesRegex(ValueError, "Server version"):
                verify(self.pair("v0.1.0", platform), "v0.1.0")

    def test_reject_stale_notes_and_extra_artifacts(self):
        root = self.pair("v0.1.0")
        with (root / "SixM-v0.1.0.zip").open("ab") as f:
            f.write(b"changed")
        with self.assertRaisesRegex(ValueError, "digest"):
            verify(root, "v0.1.0")
        (root / "revived-bot.exe").touch()
        with self.assertRaisesRegex(ValueError, "exactly two"):
            verify(root, "v0.1.0")


if __name__ == "__main__":
    unittest.main()
