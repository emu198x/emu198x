"""Check release resumption and publication gates without contacting GitHub."""

import json
import unittest
from email.message import Message
from hashlib import sha256
from importlib.util import module_from_spec, spec_from_file_location
from io import BytesIO
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
from urllib.error import HTTPError
from urllib.parse import parse_qs, urlsplit

spec = spec_from_file_location(
    "publisher", Path(__file__).with_name("publish-github-release.py")
)
assert spec is not None and spec.loader is not None
publisher = module_from_spec(spec)
spec.loader.exec_module(publisher)

TAG = "v0.53.1"
ARCHIVE = "emu198x-test-aarch64-apple-darwin.tar.gz"
RECEIPT = "emu198x-test-aarch64-apple-darwin-source-lock.json"


class ReleaseHost:
    api = "https://api.github.com/repos/emu198x/emu198x"
    uploads = "https://uploads.github.com/repos/emu198x/emu198x"

    def __init__(self):
        self.release = None
        self.assets = {}
        self.fail_once = None
        self.uploaded = []
        self.deleted = []
        self.published = 0

    def find_release(self, tag):
        assert tag == TAG
        return self.release

    def listing(self, path):
        if path == "releases/12/assets":
            return list(self.assets.values())
        raise AssertionError(path)

    def request(self, method, url, *, fields=None, asset=None):
        if method == "GET" and url == f"{self.api}/git/ref/tags/{TAG}":
            return {"ref": f"refs/tags/{TAG}"}
        if method == "POST" and url == f"{self.api}/releases" and fields["draft"]:
            self.release = {"id": 12, "html_url": "release-url", **fields}
            return self.release
        if method == "POST" and url.startswith(f"{self.uploads}/releases/12/assets?"):
            (name,) = parse_qs(urlsplit(url).query)["name"]
            assert (
                name == asset.name and name not in self.assets and self.release["draft"]
            )
            if name == self.fail_once:
                self.fail_once = None
                self.assets[name] = {
                    "state": "starter",
                    "id": 42,
                    "size": 0,
                    "name": name,
                }
                raise publisher.PublishError("HTTP 502")
            self.uploaded.append(name)
            self.assets[name] = {
                "state": "uploaded",
                "name": name,
                "size": asset.stat().st_size,
                "digest": "sha256:" + sha256(asset.read_bytes()).hexdigest(),
            }
            return self.assets[name]
        if method == "DELETE" and url == f"{self.api}/releases/assets/42":
            (name,) = (
                name for name, data in self.assets.items() if data.get("id") == 42
            )
            self.deleted.append(name)
            del self.assets[name]
            return None
        if (
            method == "PATCH"
            and url == f"{self.api}/releases/12"
            and fields == {"draft": False, "make_latest": "legacy"}
        ):
            self.published += 1
            self.release["draft"] = False
            return self.release
        raise AssertionError(f"{method} {url}")


class PublishTests(unittest.TestCase):
    def setUp(self):
        self.directory = Path(self.enterContext(TemporaryDirectory()))
        self.host = ReleaseHost()
        (self.directory / ARCHIVE).write_bytes(b"qualified archive")
        (self.directory / RECEIPT).write_bytes(b"source receipt")
        (self.directory / "dist-manifest.json").write_text(
            json.dumps(
                {
                    "announcement_tag": TAG,
                    "announcement_title": "Test release",
                    "announcement_github_body": "Notes",
                    "announcement_is_prerelease": False,
                    "artifacts": {ARCHIVE: {"name": ARCHIVE, "kind": "executable-zip"}},
                }
            ),
            encoding="utf-8",
        )

    def test_failed_upload_resumes_and_a_second_rerun_only_verifies(self):
        self.host.fail_once = ARCHIVE
        with self.assertRaisesRegex(publisher.PublishError, "502"):
            publisher.publish(self.host, TAG, self.directory)
        self.assertTrue(self.host.release["draft"])
        self.assertEqual(self.host.uploaded, ["dist-manifest.json", RECEIPT])
        self.assertEqual(self.host.published, 0)

        self.assertEqual(
            publisher.publish(self.host, TAG, self.directory), "release-url"
        )
        self.assertEqual(
            set(self.host.uploaded), {ARCHIVE, RECEIPT, "dist-manifest.json"}
        )
        self.assertEqual(len(self.host.uploaded), 3)
        self.assertEqual(self.host.deleted, [ARCHIVE])
        self.assertFalse(self.host.release["draft"])

        self.assertEqual(
            publisher.publish(self.host, TAG, self.directory), "release-url"
        )
        self.assertEqual(len(self.host.uploaded), 3)
        self.assertEqual(self.host.published, 1)

    def test_missing_local_receipt_blocks_all_remote_writes(self):
        (self.directory / RECEIPT).unlink()
        with self.assertRaisesRegex(publisher.PublishError, RECEIPT):
            publisher.publish(self.host, TAG, self.directory)
        self.assertIsNone(self.host.release)

    def test_existing_asset_with_wrong_bytes_keeps_the_draft_unpublished(self):
        self.host.fail_once = ARCHIVE
        with self.assertRaises(publisher.PublishError):
            publisher.publish(self.host, TAG, self.directory)
        self.host.assets["dist-manifest.json"]["digest"] = "sha256:different"
        with self.assertRaisesRegex(
            publisher.PublishError, "dist-manifest.json differs"
        ):
            publisher.publish(self.host, TAG, self.directory)
        self.assertFalse(self.host.deleted)
        self.assertTrue(self.host.release["draft"])
        self.assertEqual(self.host.published, 0)

    def test_wrong_tag_blocks_all_remote_writes(self):
        with self.assertRaisesRegex(publisher.PublishError, "does not match"):
            publisher.publish(self.host, "v0.53.0", self.directory)
        self.assertIsNone(self.host.release)

    def test_missing_remote_asset_blocks_publication(self):
        listing = self.host.listing

        def without_receipt(path):
            return [entry for entry in listing(path) if entry.get("name") != RECEIPT]

        with patch.object(self.host, "listing", side_effect=without_receipt):
            with self.assertRaisesRegex(publisher.PublishError, "complete asset set"):
                publisher.publish(self.host, TAG, self.directory)
        self.assertTrue(self.host.release["draft"])
        self.assertEqual(self.host.published, 0)


class RateLimitTests(unittest.TestCase):
    @staticmethod
    def error(status, **headers):
        message = Message()
        for name, value in headers.items():
            message[name.replace("_", "-")] = str(value)
        return HTTPError("https://api.github.com", status, "limit", message, BytesIO())

    def test_follows_retry_after_and_retries_the_request(self):
        response = BytesIO(b'{"uploaded":true}')
        response.status = 201
        github = publisher.GitHub("emu198x/emu198x", "unused")
        error = self.error(403, Retry_After=107)
        with patch.object(
            publisher, "urlopen", side_effect=[error, response]
        ) as open_url:
            with patch.object(publisher, "sleep") as pause:
                self.assertEqual(
                    github.request("POST", github.api, fields={}), {"uploaded": True}
                )
        self.assertEqual(open_url.call_count, 2)
        pause.assert_any_call(107.0)

    def test_exact_release_lookup_resolves_a_pending_draft(self):
        response = BytesIO(
            b'{"data":{"repository":{"release":{"databaseId":123,"isDraft":true,"url":"draft-url"}}}}'
        )
        response.status = 200
        github = publisher.GitHub("emu198x/emu198x", "unused")
        with patch.object(publisher, "urlopen", return_value=response) as open_url:
            self.assertEqual(
                github.find_release(TAG),
                {"id": 123, "draft": True, "html_url": "draft-url"},
            )
        request = open_url.call_args.args[0]
        self.assertEqual(json.loads(request.data)["variables"]["tag"], TAG)

    def test_secondary_limit_backs_off_and_permission_errors_fail_immediately(self):
        forbidden = self.error(403)
        self.assertIsNone(
            publisher.rate_limit_delay(forbidden, "Resource not accessible", 0)
        )
        self.assertEqual(
            publisher.rate_limit_delay(forbidden, "secondary rate limit", 2), 240
        )
        self.assertEqual(publisher.rate_limit_delay(self.error(429), "", 0), 60)
        with patch.object(publisher, "time", return_value=100):
            primary = self.error(403, X_RateLimit_Remaining=0, X_RateLimit_Reset=220)
            self.assertEqual(publisher.rate_limit_delay(primary, "", 0), 120)


if __name__ == "__main__":
    unittest.main()
