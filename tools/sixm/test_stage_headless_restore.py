"""Offline stock kit restore from inert older fixtures; never starts a binary."""
import hashlib
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest

TOOL = Path(__file__).with_name("Stage-Headless.py")


def sha(data):
    return hashlib.sha256(data).hexdigest()


@unittest.skipUnless(sys.platform == "linux", "private staging supports Linux only")
class RestoreKit(unittest.TestCase):
    def test_exact_old_kit_and_refusals(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            kit = root / "old-kit"
            kit.mkdir(mode=0o700)
            files = {
                "sixm-server": b"inert old server", "revived-bot": b"inert old bot",
                "loopback.toml": b"# old sample", "HEADLESS-STAGING.md": b"old guide",
                "LICENSE": b"old license", "LEGAL.md": b"old legal", "SOURCE.txt": b"old provenance",
            }
            recorded = "".join(f"{sha(data)}  {name}\n" for name, data in sorted(files.items())).encode()
            files["SHA256SUMS"] = recorded
            for name, data in files.items():
                p = kit / name
                p.write_bytes(data)
                p.chmod(0o700 if name in {"sixm-server", "revived-bot"} else 0o600)
            current = root / "current-checkout"
            source_tools = current / "tools" / "sixm"
            source_tools.mkdir(parents=True)
            tool = source_tools / TOOL.name
            shutil.copyfile(TOOL, tool)
            (current / "Cargo.lock").write_bytes(b"unrelated current lock")
            (source_tools / "HEADLESS-STAGING.md").write_bytes(b"unrelated current guide")
            sentinel = root / "unrelated"
            sentinel.write_bytes(b"untouched")
            dest = root / "restored"
            expected = sha(recorded)

            def cmd(status, *argv):
                result = subprocess.run([sys.executable, tool, *argv], cwd=root,
                                        capture_output=True, text=True, timeout=10)
                self.assertEqual(result.returncode, status, result.stderr)
                return result.stdout.strip()

            def restore(status, target=dest, digest=expected):
                return cmd(status, "restore", kit, target, "--manifest-sha256", digest)

            base = set(root.iterdir())
            restore(2, digest="0" * 64)
            restore(2, target=kit / "inside")
            cmd(2, "restore", kit, dest)
            extra = kit / "extra"
            extra.write_bytes(b"not in stock kit")
            restore(2)
            self.assertEqual(extra.read_bytes(), b"not in stock kit")
            extra.unlink()
            missing = kit / "LEGAL.md"
            saved = root / "saved"
            missing.rename(saved)
            restore(2)
            saved.rename(missing)
            self.assertEqual(set(root.iterdir()), base)

            occupied = root / "occupied"
            occupied.mkdir()
            (occupied / "untouched").write_bytes(b"occupied")
            restore(2, target=occupied)
            self.assertEqual([p.name for p in occupied.iterdir()], ["untouched"])
            self.assertEqual((occupied / "untouched").read_bytes(), b"occupied")
            self.assertFalse(dest.exists())

            self.assertEqual(restore(0), f"restore ok; manifest SHA-256 {expected}")
            self.assertEqual(cmd(0, "check", dest, "--manifest-sha256", expected),
                             f"check ok; manifest SHA-256 {expected}")
            self.assertEqual(stat.S_IMODE(dest.stat().st_mode), 0o700)
            self.assertEqual({p.name for p in dest.iterdir()}, set(files))
            for name, data in files.items():
                self.assertEqual((kit / name).read_bytes(), data)
                self.assertEqual((dest / name).read_bytes(), data)
                self.assertEqual(stat.S_IMODE((dest / name).stat().st_mode),
                                 stat.S_IMODE((kit / name).stat().st_mode))
                self.assertFalse(os.path.samefile(kit / name, dest / name))
            self.assertEqual(sentinel.read_bytes(), b"untouched")
            self.assertEqual((source_tools / "HEADLESS-STAGING.md").read_bytes(), b"unrelated current guide")


if __name__ == "__main__":
    unittest.main()
