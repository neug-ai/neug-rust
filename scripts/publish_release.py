#!/usr/bin/env python3
# Copyright 2026 Alibaba Group Holding Limited.
# SPDX-License-Identifier: Apache-2.0

"""Publish the packaged crate, or verify the exact version already on crates.io."""

import argparse
import hashlib
import json
import re
import subprocess
import time
import urllib.error
import urllib.request
from pathlib import Path

INDEX_URL = "https://index.crates.io/ne/ug/neug"


def registry_checksum(version):
    request = urllib.request.Request(INDEX_URL, headers={"Cache-Control": "no-cache"})
    try:
        with urllib.request.urlopen(request, timeout=20) as index:
            for line in index:
                entry = json.loads(line)
                if entry["name"] != "neug" or entry["vers"] != version:
                    continue
                checksum = entry["cksum"]
                if not re.fullmatch(r"[0-9a-f]{64}", checksum):
                    raise RuntimeError(f"Invalid registry checksum for neug {version}")
                if entry["yanked"]:
                    raise RuntimeError(f"Published neug {version} is yanked")
                return checksum
    except urllib.error.HTTPError as error:
        if error.code != 404:
            raise
    return None


def verify_published(version, expected_checksum):
    checksum = registry_checksum(version)
    if checksum is None:
        return False
    if checksum != expected_checksum:
        raise RuntimeError(
            f"crates.io already has a different neug {version} "
            f"(registry SHA-256 {checksum}, packaged SHA-256 {expected_checksum})"
        )
    print(f"Verified neug {version} on crates.io (SHA-256 {checksum})", flush=True)
    return True


def publish(version, toolchain):
    archive = Path("target/package") / f"neug-{version}.crate"
    with archive.open("rb") as file:
        expected_checksum = hashlib.file_digest(file, "sha256").hexdigest()
    if verify_published(version, expected_checksum):
        return

    result = subprocess.run(
        [
            "cargo",
            f"+{toolchain}",
            "publish",
            "--registry",
            "crates-io",
            "--allow-dirty",
            "--locked",
            "--no-verify",
        ],
        check=False,
    )
    # A failed client response can follow a successful upload. Wait briefly for
    # the index in either case and accept only the archive we already verified.
    for attempt in range(6):
        if verify_published(version, expected_checksum):
            return
        if attempt < 5:
            time.sleep(5)
    if result.returncode:
        raise SystemExit(result.returncode)
    raise RuntimeError(
        f"Published neug {version} did not appear in the crates.io index"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag")
    parser.add_argument("--toolchain", required=True)
    args = parser.parse_args()
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", args.tag):
        parser.error("expected a stable core release tag")
    publish(args.tag.removeprefix("v"), args.toolchain)


if __name__ == "__main__":
    main()
