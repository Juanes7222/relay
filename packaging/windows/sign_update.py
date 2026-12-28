"""Sign the exact JSON bytes verified by Relay Desktop's update client."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile
import time
from urllib.parse import urlsplit


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", required=True)
    parser.add_argument("--channel", choices=("stable", "experimental"), required=True)
    parser.add_argument("--package", type=Path, required=True)
    parser.add_argument("--url", required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()

    version = re.fullmatch(
        r"(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)(-[0-9A-Za-z.-]+)?",
        args.version,
    )
    if not version or bool(version[4]) != (args.channel == "experimental"):
        parser.error("use a release version for stable or a prerelease for experimental")
    url = urlsplit(args.url)
    if url.scheme != "https" or not url.hostname or url.username is not None:
        parser.error("the package URL must use HTTPS without credentials")

    public_key = os.environ.get("RELAY_UPDATE_PUBLIC_KEY", "")
    private_key = os.environ.pop("RELAY_UPDATE_SIGNING_KEY", "")
    if not re.fullmatch(r"[a-fA-F0-9]{64}", public_key) or not private_key:
        parser.error("configure the Ed25519 public key and PKCS#8 PEM signing key")

    with args.package.open("rb") as package:
        length = os.fstat(package.fileno()).st_size
        if not 0 < length <= 256 * 1024 * 1024:
            parser.error("the package length exceeds the updater's limits")
        checksum = hashlib.file_digest(package, "sha256").hexdigest()

    payload = json.dumps({
        "schema": 1,
        "target": "x86_64-pc-windows-msvc",
        "channel": args.channel,
        "version": args.version,
        "expires_at": int(time.time()) + 90 * 24 * 60 * 60,
        "url": args.url,
        "length": length,
        "sha256": checksum,
    }, separators=(",", ":")).encode("utf-8")

    with tempfile.TemporaryDirectory() as work:
        key = Path(work, "key.pem")
        data = Path(work, "manifest.json")
        key.write_text(private_key.rstrip() + "\n", encoding="ascii")
        data.write_bytes(payload)
        openssl = os.environ.get("RELAY_OPENSSL", "openssl")
        derived = subprocess.check_output(
            [openssl, "pkey", "-in", key, "-pubout", "-outform", "DER"]
        )
        if derived.hex() != "302a300506032b6570032100" + public_key.lower():
            parser.error("the signing key does not match the embedded Ed25519 public key")
        signature = subprocess.check_output(
            [openssl, "pkeyutl", "-sign", "-rawin", "-inkey", key, "-in", data]
        )

    envelope = {"signed": payload.hex(), "signature": signature.hex()}
    args.output.write_text(json.dumps(envelope) + "\n", encoding="utf-8")


if __name__ == "__main__":
    main()
