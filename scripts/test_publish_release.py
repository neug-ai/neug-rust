# Copyright 2026 Alibaba Group Holding Limited.
# SPDX-License-Identifier: Apache-2.0

import hashlib
import io
import json
import unittest
import urllib.error
from unittest.mock import patch

import publish_release as release

VERSION = "0.5.0"
ARCHIVE = b"locally verified crate"
CHECKSUM = hashlib.sha256(ARCHIVE).hexdigest()


class PublishRetryTests(unittest.TestCase):
    def setUp(self):
        open_archive = patch.object(
            release.Path, "open", return_value=io.BytesIO(ARCHIVE)
        )
        open_archive.start()
        self.addCleanup(open_archive.stop)

    def test_matching_version_skips_cargo_publish(self):
        with (
            patch.object(release, "registry_checksum", return_value=CHECKSUM),
            patch.object(release.subprocess, "run") as cargo,
        ):
            release.publish(VERSION, "1.85.0")
        cargo.assert_not_called()

    def test_different_archive_fails_before_upload(self):
        with (
            patch.object(release, "registry_checksum", return_value="0" * 64),
            patch.object(release.subprocess, "run") as cargo,
            self.assertRaisesRegex(RuntimeError, "different neug"),
        ):
            release.publish(VERSION, "1.85.0")
        cargo.assert_not_called()

    def test_failed_upload_response_is_recovered_after_index_delay(self):
        with (
            patch.object(
                release, "registry_checksum", side_effect=[None, None, CHECKSUM]
            ),
            patch.object(release.time, "sleep") as sleep,
            patch.object(release.subprocess, "run") as cargo,
        ):
            cargo.return_value.returncode = 101
            release.publish(VERSION, "1.85.0")
        cargo.assert_called_once()
        sleep.assert_called_once()

    def test_failed_upload_still_fails_if_no_matching_archive_appears(self):
        with (
            patch.object(release, "registry_checksum", return_value=None),
            patch.object(release.time, "sleep"),
            patch.object(release.subprocess, "run") as cargo,
            self.assertRaises(SystemExit) as error,
        ):
            cargo.return_value.returncode = 101
            release.publish(VERSION, "1.85.0")
        self.assertEqual(error.exception.code, 101)


class RegistryIndexTests(unittest.TestCase):
    def test_looks_up_exact_version(self):
        entries = [
            {"name": "neug", "vers": "0.4.0", "cksum": "0" * 64, "yanked": False},
            {"name": "neug", "vers": VERSION, "cksum": CHECKSUM, "yanked": False},
        ]
        body = "\n".join(map(json.dumps, entries)).encode()
        with patch.object(
            release.urllib.request, "urlopen", return_value=io.BytesIO(body)
        ):
            self.assertEqual(release.registry_checksum(VERSION), CHECKSUM)

    def test_missing_crate_is_distinct_from_index_errors(self):
        for code in (404, 503):
            with (
                self.subTest(status=code),
                patch.object(
                    release.urllib.request,
                    "urlopen",
                    side_effect=urllib.error.HTTPError(
                        release.INDEX_URL, code, "", {}, None
                    ),
                ),
            ):
                if code == 404:
                    self.assertIsNone(release.registry_checksum(VERSION))
                else:
                    with self.assertRaises(urllib.error.HTTPError):
                        release.registry_checksum(VERSION)

    def test_yanked_or_invalid_index_record_is_rejected(self):
        for yanked, checksum, message in (
            (True, CHECKSUM, "yanked"),
            (False, "invalid", "Invalid registry checksum"),
        ):
            entry = {
                "name": "neug",
                "vers": VERSION,
                "cksum": checksum,
                "yanked": yanked,
            }
            with (
                self.subTest(yanked=yanked, checksum=checksum),
                patch.object(
                    release.urllib.request,
                    "urlopen",
                    return_value=io.BytesIO(json.dumps(entry).encode()),
                ),
                self.assertRaisesRegex(RuntimeError, message),
            ):
                release.registry_checksum(VERSION)


if __name__ == "__main__":
    unittest.main()
