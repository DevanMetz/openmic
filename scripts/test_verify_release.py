"""Offline packaging checks. No GitHub token or production signing key needed."""

from contextlib import redirect_stdout
import hashlib
import io
from pathlib import Path
import tempfile
import unittest

from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey

from verify_release import updater_key, verify


class ReleaseTest(unittest.TestCase):
    tag = "v1.2.3"

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.key = Ed25519PrivateKey.generate()
        self.windows = self.stage("windows-x64.exe")
        self.linux = self.stage("linux-x86_64.tar.gz")

    def stage(self, suffix):
        name = f"openmic-{self.tag}-{suffix}"
        binary = self.root / name
        binary.write_bytes(suffix.encode())
        digest = hashlib.sha256(binary.read_bytes()).hexdigest()
        (self.root / (name + ".sha256")).write_text(f"{digest}  {name}\n", encoding="ascii")
        message = f"openmic-release-v1\n{name}\n{digest}\n".encode()
        (self.root / (name + ".sig")).write_text(self.key.sign(message).hex(), encoding="ascii")
        return binary

    def check(self):
        with redirect_stdout(io.StringIO()):
            verify(self.root, self.tag, self.key.public_key())

    def test_complete_draft(self):
        self.check()
        with self.assertRaises(InvalidSignature):
            verify(self.root, self.tag, updater_key())

    def test_missing_linux_and_retry(self):
        self.linux.unlink()
        with self.assertRaises(ValueError):
            self.check()
        self.stage("linux-x86_64.tar.gz")
        self.check()

    def test_truncated_windows_package(self):
        self.windows.write_bytes(b"short")
        with self.assertRaises(ValueError):
            self.check()

    def test_signature_from_another_package(self):
        (self.root / (self.windows.name + ".sig")).write_bytes(
            (self.root / (self.linux.name + ".sig")).read_bytes()
        )
        with self.assertRaises(InvalidSignature):
            self.check()


if __name__ == "__main__":
    unittest.main()
