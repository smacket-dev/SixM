"""Regression checks for Windows counters and failed soak runs."""
import contextlib
import io
import os
from pathlib import Path
import runpy
import tempfile
from types import SimpleNamespace
import unittest

soak = runpy.run_path(str(Path(__file__).with_name("soak.py")))


class SoakTest(unittest.TestCase):
    @unittest.skipUnless(os.name == "nt", "Windows process counters")
    def test_live_process_counters(self):
        cpu, memory = soak["proc_stat"](os.getpid())
        self.assertGreaterEqual(cpu, 0)
        self.assertGreater(memory, 0)

    def check_report(self, log, samples, status, expected):
        with tempfile.TemporaryDirectory() as directory:
            Path(directory, "server.log").write_text(log, encoding="utf-8")
            with contextlib.redirect_stdout(io.StringIO()), self.assertRaises(SystemExit) as result:
                soak["report"](SimpleNamespace(out=directory), [], [], samples, status)
            self.assertEqual(result.exception.code, 1)
            self.assertIn(expected, Path(directory, "summary.txt").read_text())

    def test_empty_server_fails(self):
        self.check_report("listening", [(0, 0, 1)], None, "no bot joined")

    def test_missing_counters_fail(self):
        self.check_report("join  #1", [], None, "no server resource samples")

    def test_early_exit_fails_even_with_zero_status(self):
        self.check_report("join  #1", [(0, 0, 1)], 0, "server exited early")


if __name__ == "__main__":
    unittest.main()
