#!/usr/bin/env python3
# Copyright 2026 the Runebender Authors
# SPDX-License-Identifier: Apache-2.0 OR MIT

"""Release archives have stable byte output and inventory validation is fail-closed."""

import json
import os
from pathlib import Path
import tarfile
import tempfile
import unittest

from release_archives import normalize_inventories, write_binary_archive


class ReleaseArchiveTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name)

    def test_tar_bytes_are_independent_of_staging_metadata(self):
        binary = self.root / "app"
        binary.write_bytes(b"test binary")
        license_file = self.root / "license"
        license_file.write_bytes(b"test license")
        files = [("runebender", binary, 0o755), ("LICENSE", license_file, 0o644)]
        first, second = self.root / "first.tar.gz", self.root / "second.tar.gz"
        write_binary_archive(first, "runebender-fixture", files, 1000)
        os.utime(binary, (1234, 5678))
        binary.chmod(0o600)
        write_binary_archive(second, "runebender-fixture", list(reversed(files)), 1000)
        self.assertEqual(first.read_bytes(), second.read_bytes())
        with tarfile.open(first) as archive:
            license_item, binary_item = archive.getmembers()
            self.assertEqual(license_item.name, "runebender-fixture/LICENSE")
            self.assertEqual(license_item.mode, 0o644)
            self.assertEqual(binary_item.mode, 0o755)
            self.assertEqual(binary_item.mtime, 1000)
            self.assertEqual(binary_item.uid, 0)

    def test_inventories_need_real_locked_packages(self):
        (self.root / "native.spdx.json").write_text(json.dumps({
            "spdxVersion": "SPDX-2.3",
            "creationInfo": {},
            "packages": [{"name": "norad"}],
        }))
        with self.assertRaisesRegex(ValueError, "locked font dependencies"):
            normalize_inventories(self.root, "a" * 40, 1000)

    def test_inventory_normalization_is_repeatable(self):
        packages = [{"name": "norad"}, {"name": "fontc"}]
        for name in ("native", "browser"):
            (self.root / f"{name}.spdx.json").write_text(json.dumps({
                "spdxVersion": "SPDX-2.3",
                "creationInfo": {"created": "arbitrary time"},
                "packages": packages,
            }))
            (self.root / f"{name}.cdx.json").write_text(json.dumps({
                "bomFormat": "CycloneDX",
                "metadata": {"component": {"name": "arbitrary path"}},
                "components": packages,
            }))
        files = normalize_inventories(self.root, "a" * 40, 1000)
        original = [path.read_bytes() for path in files]
        self.assertEqual(len(files), 4)
        normalize_inventories(self.root, "a" * 40, 1000)
        self.assertEqual([path.read_bytes() for path in files], original)


if __name__ == "__main__":
    unittest.main()
