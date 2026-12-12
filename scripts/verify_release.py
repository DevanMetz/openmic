"""Validate both updater packages before publishing a draft release."""

import hashlib
from pathlib import Path
import re
import sys

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey


def updater_key() -> Ed25519PublicKey:
    source = (Path(__file__).resolve().parents[1] / "src" / "update.rs").read_text("utf8")
    match = re.search(r'const RELEASE_KEY: \[u8; 32\]\s*=\s*hex32\("([a-f0-9]{64})"\)', source)
    if not match:
        raise ValueError("Cannot locate the public key used by the updater")
    return Ed25519PublicKey.from_public_bytes(bytes.fromhex(match.group(1)))


def verify(directory: Path, tag: str, key: Ed25519PublicKey) -> None:
    if not re.fullmatch(r"v\d+\.\d+\.\d+(?:-[A-Za-z0-9.-]+)?", tag):
        raise ValueError("Unexpected release tag")
    packages = [f"openmic-{tag}-windows-x64.exe", f"openmic-{tag}-linux-x86_64.tar.gz"]
    expected = {name + ext for name in packages for ext in ("", ".sha256", ".sig")}
    actual = {entry.name for entry in directory.iterdir()}
    if actual != expected:
        raise ValueError(f"Unexpected or missing files: {sorted(actual ^ expected)}")
    for name in packages:
        path = directory / name
        if not path.is_file() or not path.stat().st_size:
            raise ValueError(f"Empty package: {name}")
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        checksum = (directory / (name + ".sha256")).read_text("ascii").split()
        if checksum != [digest, name]:
            raise ValueError(f"Incorrect checksum or name: {name}")
        signature = bytes.fromhex((directory / (name + ".sig")).read_text("ascii").strip())
        key.verify(signature, f"openmic-release-v1\n{name}\n{digest}\n".encode())
        print(f"Verified {name} ({digest})")


if __name__ == "__main__":
    verify(Path(sys.argv[1]), sys.argv[2], updater_key())
