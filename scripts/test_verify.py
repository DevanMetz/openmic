import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import verify


class VerificationTests(unittest.TestCase):
    def test_missing_ignored_and_near_matches_fail(self):
        for output in ["running 0 tests", "test flow ... ignored", "test flow2 ... ok"]:
            with self.assertRaises(ValueError):
                verify.require_tests(output, ["flow"])
        verify.require_tests("test flow ... ok", ["flow"])

    def test_old_evidence_cannot_make_a_new_run_pass(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(verify, "ROOT", Path(tmp)):
            root = Path(tmp) / "target/evidence/soundboard"
            old = root / "previous"
            old.mkdir(parents=True)
            (old / "board-playback-stop-dark.png").write_bytes(b"stale")
            with patch.object(verify, "require_tests", return_value=["fake"]), patch("verify.subprocess.run") as run:
                run.return_value.returncode = 0
                with self.assertRaises(FileNotFoundError):
                    verify.verify("soundboard", False)
            report, = root.glob("*/report.json")
            self.assertFalse(json.loads(report.read_text())["ok"])

    def test_bad_output_is_rejected(self):
        with tempfile.TemporaryDirectory() as tmp:
            for name in ["broken.png", "empty.json"]:
                path = Path(tmp) / name
                path.write_bytes(b"{}")
                with self.assertRaises(ValueError):
                    verify.artifact(path)


if __name__ == "__main__":
    unittest.main()
