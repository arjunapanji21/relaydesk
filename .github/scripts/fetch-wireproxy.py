#!/usr/bin/env python3
"""Fetch the pinned wireproxy release binary for Tauri externalBin.

Downloads the per-OS/arch asset from the official windtf/wireproxy
GitHub release (the project moved from pufferffish/wireproxy), verifies
its SHA-256 against the pinned checksum below, and installs it as
apps/relaydesk/src-tauri/binaries/wireproxy-<target-triple>[.exe] —
the naming Tauri v2 externalBin expects. The binary is never committed
to the repo; CI runs this before `tauri build`, and local dev builds
fall back to a wireproxy on PATH when the bundled file is absent.

Fails the build on any download error or checksum mismatch.
"""

import hashlib
import io
import os
import platform
import stat
import sys
import tarfile
import urllib.request
from pathlib import Path

VERSION = "v1.1.3"
BASE = f"https://github.com/windtf/wireproxy/releases/download/{VERSION}"

# asset -> (sha256 of the .tar.gz from the release checksums.txt,
#           tauri target triple, executable name inside the archive)
ASSETS = {
    ("Darwin", "arm64"): (
        "wireproxy_darwin_arm64.tar.gz",
        "28d34342c48c309b628d9c06ab4efc05b82fba49821f360605c02139c02547a5",
        "aarch64-apple-darwin",
        "wireproxy",
    ),
    ("Darwin", "x86_64"): (
        "wireproxy_darwin_amd64.tar.gz",
        "5d89742a0f381d9508d3ad828a0d300dceee24fa49015427eaff42a23f7a50bd",
        "x86_64-apple-darwin",
        "wireproxy",
    ),
    ("Linux", "x86_64"): (
        "wireproxy_linux_amd64.tar.gz",
        "e88c1d090740373fc606c1bafd81d9a5eadc642cce5667616e20e9d7a444f51c",
        "x86_64-unknown-linux-gnu",
        "wireproxy",
    ),
    ("Windows", "AMD64"): (
        "wireproxy_windows_amd64.tar.gz",
        "bce041ea9fe0f8a3351301dcbe29cdf6a523bb25cf9c62f17ebb5699a8051d0f",
        "x86_64-pc-windows-msvc",
        "wireproxy.exe",
    ),
}


def main() -> int:
    key = (platform.system(), platform.machine())
    if key not in ASSETS:
        print(f"fetch-wireproxy: unsupported platform {key}", file=sys.stderr)
        return 1
    asset, expected_sha, triple, exe_name = ASSETS[key]
    url = f"{BASE}/{asset}"
    print(f"fetch-wireproxy: {url}")
    with urllib.request.urlopen(url, timeout=120) as resp:
        data = resp.read()
    actual_sha = hashlib.sha256(data).hexdigest()
    if actual_sha != expected_sha:
        print(
            f"fetch-wireproxy: SHA-256 mismatch for {asset}\n"
            f"  expected {expected_sha}\n  actual   {actual_sha}",
            file=sys.stderr,
        )
        return 1
    print(f"fetch-wireproxy: checksum OK ({actual_sha})")

    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as tar:
        member = next(
            (m for m in tar.getmembers() if Path(m.name).name == exe_name), None
        )
        if member is None:
            print(f"fetch-wireproxy: {exe_name} not in {asset}", file=sys.stderr)
            return 1
        extracted = tar.extractfile(member)
        if extracted is None:
            print(f"fetch-wireproxy: cannot extract {exe_name}", file=sys.stderr)
            return 1
        binary = extracted.read()

    suffix = ".exe" if exe_name.endswith(".exe") else ""
    out_dir = (
        Path(__file__).resolve().parent.parent.parent
        / "apps" / "relaydesk" / "src-tauri" / "binaries"
    )
    out_dir.mkdir(parents=True, exist_ok=True)
    out = out_dir / f"wireproxy-{triple}{suffix}"
    out.write_bytes(binary)
    if os.name != "nt":
        out.chmod(out.stat().st_mode | stat.S_IXUSR | stat.S_IXGRP | stat.S_IXOTH)
    print(f"fetch-wireproxy: wrote {out} ({len(binary)} bytes)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
