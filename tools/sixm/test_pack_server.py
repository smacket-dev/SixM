"""Exercise Linux archive layout with small stand-in binaries on any host."""
import contextlib
import importlib.util
import io
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch
import zipfile

spec = importlib.util.spec_from_file_location("pack", Path(__file__).with_name("Pack-Server.py"))
pack = importlib.util.module_from_spec(spec)
spec.loader.exec_module(pack)


class ArchiveTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.out = self.root / "out"
        for path in ("revived-server", "sixm-directory", "sixm-relay", "LICENSE", "LEGAL.md",
                     "tools/sixm/sixm-server.example.toml", "crates/sixm-lua-core/types/test.lua",
                     "crates/sixm-js/types/test.d.ts"):
            f = self.root / path
            f.parent.mkdir(parents=True, exist_ok=True)
            f.write_bytes(b"fixture")

    def build(self, version, *args):
        (self.root / "Cargo.toml").write_text(f'[workspace.package]\nversion = "{version}"\n')
        argv = ["pack", "--bin", str(self.root), "--out", str(self.out), *args]
        with patch.object(pack, "ROOT", self.root), patch.object(pack.platform, "machine", return_value="x86_64"), \
                patch.object(pack.sys, "platform", "linux"), patch.object(pack.sys, "argv", argv), \
                contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            self.assertEqual(pack.main(), 0)

    def check_archive(self, label, version):
        name = f"SixM-{label}-linux-x86_64"
        with zipfile.ZipFile(self.out / (name + ".zip")) as archive:
            prefix = name + "/server/"
            self.assertTrue(all(p.startswith(prefix) for p in archive.namelist()))
            self.assertEqual(archive.read(prefix + "BUILD.txt"), (version + "\n").encode())
            for binary in ("sixm-server", "sixm-directory", "sixm-relay"):
                self.assertEqual(archive.read(prefix + binary), b"fixture")
                if os.name == "posix":
                    self.assertEqual((archive.getinfo(prefix + binary).external_attr >> 16) & 0o777, 0o755)

    def test_patch(self):
        self.build("0.2.1", "--stable-version", "0.2.1")
        self.check_archive("v0.2.1", "0.2.1")

    def test_first_stable(self):
        self.build("0.1.0", "--stable-version", "0.1.0")
        self.check_archive("v0.1.0", "0.1.0")

    def test_legacy(self):
        self.build("0.0.92", "--revision", "7")
        self.check_archive("0.0.92-sixm.7", "0.0.92-sixm.7")

    def test_folder_only(self):
        self.build("0.1.0")
        self.assertEqual(list(self.out.iterdir()), [self.out / "server"])

    def test_refuse_invalid_or_mismatched_versions_before_staging(self):
        for version in ("0.0.92", "0.1.0-rc.1", "0.01.0", "0.2", "0.1.65536", "1.0.0+local"):
            with self.subTest(version=version), self.assertRaises(SystemExit) as error:
                self.build(version, "--stable-version", version)
            self.assertEqual(error.exception.code, 2)
        for args in [("0.2.1",), ("0.1.0", "--revision", "1")]:
            with self.assertRaises(SystemExit):
                self.build("0.1.0", "--stable-version", *args)
        self.assertFalse(self.out.exists())


if __name__ == "__main__":
    unittest.main()
