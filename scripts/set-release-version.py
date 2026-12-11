#!/usr/bin/env python3
# Copyright 2026 Alibaba Group Holding Limited.
# SPDX-License-Identifier: Apache-2.0

"""Set the crate version to the core release version without resolving dependencies."""

import re
import sys
import tomllib
from pathlib import Path

version = sys.argv[1]
if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", version):
    raise SystemExit(f"Expected a stable core release tag, got {version!r}")
version = version.removeprefix("v")

manifest = Path("Cargo.toml")
lockfile = Path("Cargo.lock")
manifest_text = manifest.read_text()
lock_text = lockfile.read_text()
current = tomllib.loads(manifest_text)["package"]["version"]
quoted = re.escape(current)
manifest_text, manifest_count = re.subn(
    rf'^version = "{quoted}"$', f'version = "{version}"', manifest_text, flags=re.M
)
lock_text, lock_count = re.subn(
    rf'^(name = "neug"\n)version = "{quoted}"$',
    rf'\g<1>version = "{version}"',
    lock_text,
    flags=re.M,
)
if (manifest_count, lock_count) != (1, 1):
    raise SystemExit("Expected one NeuG version in Cargo.toml and Cargo.lock")
manifest.write_text(manifest_text)
lockfile.write_text(lock_text)
