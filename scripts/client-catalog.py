#!/usr/bin/env python3
"""Build the in-app update catalog after all preview assets are present and verified."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import tempfile


def build(site, version):
    if not re.fullmatch(r"[0-9]+[.][0-9]+[.][0-9]+-beta[.][1-9][0-9]*", version):
        raise ValueError("Expected a numeric preview version")
    directory = Path("previews") / ("v" + version)
    folder = site / directory
    checksums = {}
    for line in (folder / "SHA256SUMS.txt").read_text(encoding="ascii").splitlines():
        match = re.fullmatch(r"([a-f0-9]{64})  (QingzhouRemote-[A-Za-z0-9._-]+)", line)
        if not match or match[2] in checksums:
            raise ValueError("Invalid or duplicate manifest entry")
        checksums[match[2]] = match[1]
    packages = {}
    for platform, name in {
        "windows": f"QingzhouRemote-Setup-{version}.exe",
        "portable": f"QingzhouRemote-StreamingSuite-{version}-Windows-x64.zip",
        "android": f"QingzhouRemote-Android-{version}-debug.apk",
    }.items():
        file = folder / name
        size = file.stat().st_size
        digest = hashlib.sha256()
        with file.open("rb") as stream:
            for data in iter(lambda: stream.read(1024 * 1024), b""):
                digest.update(data)
        if not 0 < size <= 512 * 1024 * 1024 or checksums.get(name) != digest.hexdigest():
            raise ValueError(f"Missing or mismatched package: {name}")
        packages[platform] = {"url": (directory / name).as_posix(), "size": size, "sha256": digest.hexdigest()}
    return {"version": version, "packages": packages}


def publish(site, version):
    catalog = build(site, version)
    with tempfile.TemporaryDirectory(dir=site) as tmp:
        staged = Path(tmp) / "client-update.json"
        staged.write_text(json.dumps(catalog, indent=2) + chr(10), encoding="ascii")
        staged.chmod(0o644)
        os.replace(staged, site / staged.name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("site", type=Path)
    parser.add_argument("version")
    args = parser.parse_args()
    publish(args.site, args.version)
