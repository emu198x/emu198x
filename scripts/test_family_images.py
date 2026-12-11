#!/usr/bin/env python3
"""Check scripts/family-images.py's offline verification and manifest output."""

from __future__ import annotations

import hashlib
import importlib.util
import tempfile
import tomllib
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location("family_images", ROOT / "scripts" / "family-images.py")
family_images = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(family_images)

COMMIT = "a" * 40


def digest(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


class CheckTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)
        (self.root / "test-data" / "images").mkdir(parents=True)
        self.write("test-data/images/one.rom", b"one")
        self.write("test-data/images/two.rom", b"two")
        self.write("test-data/images/ours.rom", b"ours")
        manifest = {
            "managed": ["test-data/images"],
            "suite_owned": ["test-data/images/ours.rom"],
            "file": [
                self.entry("test-data/images/one.rom", b"one"),
                self.entry("test-data/images/two.rom", b"two"),
            ],
        }
        (self.root / family_images.MANIFEST).write_text(family_images.render(manifest))

    def write(self, path: str, data: bytes) -> None:
        (self.root / path).write_bytes(data)

    @staticmethod
    def entry(path: str, data: bytes) -> dict:
        return {
            "path": path,
            "repo": "example-repo",
            "source": "images/" + Path(path).name,
            "commit": COMMIT,
            "sha256": digest(data),
        }

    def test_matching_copies_pass(self) -> None:
        self.assertEqual(family_images.check(self.root), [])

    def test_tampered_file_is_named(self) -> None:
        self.write("test-data/images/one.rom", b"changed")
        problems = family_images.check(self.root)
        self.assertEqual(len(problems), 1)
        self.assertIn("test-data/images/one.rom", problems[0])
        self.assertIn("does not match", problems[0])

    def test_missing_file_is_named(self) -> None:
        (self.root / "test-data/images/two.rom").unlink()
        problems = family_images.check(self.root)
        self.assertEqual(len(problems), 1)
        self.assertIn("test-data/images/two.rom", problems[0])
        self.assertIn("missing", problems[0])

    def test_unlisted_file_is_named(self) -> None:
        self.write("test-data/images/stray.rom", b"stray")
        problems = family_images.check(self.root)
        self.assertEqual(len(problems), 1)
        self.assertIn("test-data/images/stray.rom", problems[0])
        self.assertIn("not in", problems[0])

    def test_unlisted_file_in_subfolder_is_named(self) -> None:
        (self.root / "test-data/images/source").mkdir()
        self.write("test-data/images/source/extra.py", b"print()")
        problems = family_images.check(self.root)
        self.assertEqual(len(problems), 1)
        self.assertIn("test-data/images/source/extra.py", problems[0])

    def test_every_problem_is_reported(self) -> None:
        self.write("test-data/images/one.rom", b"changed")
        (self.root / "test-data/images/two.rom").unlink()
        self.write("test-data/images/stray.rom", b"stray")
        self.assertEqual(len(family_images.check(self.root)), 3)

    def test_missing_manifest_is_a_problem(self) -> None:
        (self.root / family_images.MANIFEST).unlink()
        self.assertEqual(len(family_images.check(self.root)), 1)

    def test_rendered_manifest_round_trips(self) -> None:
        loaded = family_images.load(self.root)
        self.assertEqual(loaded["managed"], ["test-data/images"])
        self.assertEqual(len(loaded["file"]), 2)
        self.assertEqual(loaded["file"][0]["commit"], COMMIT)


class CommittedManifestTests(unittest.TestCase):
    def test_every_entry_is_complete(self) -> None:
        manifest = tomllib.loads((ROOT / family_images.MANIFEST).read_text())
        self.assertTrue(manifest["file"])
        for entry in manifest["file"]:
            self.assertEqual(
                sorted(entry), ["commit", "path", "repo", "sha256", "source"], entry["path"]
            )
            self.assertEqual(len(entry["commit"]), 40, entry["path"])
            self.assertEqual(len(entry["sha256"]), 64, entry["path"])


if __name__ == "__main__":
    unittest.main()
