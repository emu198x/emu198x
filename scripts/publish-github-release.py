#!/usr/bin/env python3
"""Publish qualified cargo-dist files through a resumable GitHub release draft."""

import argparse
import json
import os
import sys
from collections.abc import Iterator
from contextlib import nullcontext
from hashlib import file_digest
from http import HTTPStatus
from pathlib import Path
from time import monotonic, sleep, time
from typing import Any
from urllib.error import HTTPError, URLError
from urllib.parse import quote, urlencode
from urllib.request import Request, urlopen


class PublishError(Exception):
    """The release could not be verified or published."""


class GitHub:
    def __init__(self, repository: str, token: str) -> None:
        self.owner, self.repository = repository.split("/")
        self.api = f"https://api.github.com/repos/{repository}"
        self.uploads = f"https://uploads.github.com/repos/{repository}"
        self.token = token
        self.next_mutation = 0.0

    def request(
        self,
        method: str,
        url: str,
        *,
        fields: dict[str, Any] | None = None,
        asset: Path | None = None,
    ) -> Any:
        headers = {
            "Accept": "application/vnd.github+json",
            "Authorization": f"Bearer {self.token}",
            "X-GitHub-Api-Version": "2022-11-28",
        }
        payload = None
        if fields is not None:
            payload = json.dumps(fields).encode()
            headers["Content-Type"] = "application/json"
        if asset is not None:
            headers["Content-Length"] = str(asset.stat().st_size)
            headers["Content-Type"] = "application/octet-stream"

        for attempt in range(4):
            if method != "GET":
                sleep(max(0, self.next_mutation - monotonic()))
            try:
                with (
                    asset.open("rb")
                    if asset is not None
                    else nullcontext(payload) as body
                ):
                    request = Request(url, data=body, headers=headers, method=method)
                    with urlopen(request, timeout=120) as response:
                        return (
                            json.load(response)
                            if response.status != HTTPStatus.NO_CONTENT
                            else None
                        )
            except HTTPError as error:
                with error:
                    detail = error.read().decode(errors="replace")
                delay = rate_limit_delay(error, detail, attempt)
                if method == "GET" and error.code in (502, 503, 504):
                    delay = float(2**attempt)
                if delay is None or attempt == 3:
                    raise PublishError(
                        f"{method} {url}: HTTP {error.code}: {detail}"
                    ) from error
                print(
                    f"GitHub HTTP {error.code}. Waiting {delay:.0f} seconds.",
                    flush=True,
                )
                sleep(delay)
            finally:
                if method != "GET":
                    self.next_mutation = monotonic() + 1
        raise AssertionError("request loop must return or raise")

    def find_release(self, tag: str) -> dict[str, Any] | None:
        # GraphQL resolves both pending draft tags and published tags without
        # fetching the embedded assets from every release in the repository.
        result = self.request(
            "POST",
            "https://api.github.com/graphql",
            fields={
                "query": """
                    query($owner: String!, $repo: String!, $tag: String!) {
                      repository(owner: $owner, name: $repo) {
                        release(tagName: $tag) { databaseId isDraft url }
                      }
                    }
                """,
                "variables": {"owner": self.owner, "repo": self.repository, "tag": tag},
            },
        )
        if result.get("errors"):
            raise PublishError(f"GitHub release lookup failed: {result['errors']}")
        repository = result["data"]["repository"]
        if repository is None:
            raise PublishError("GitHub repository is unavailable.")
        release = repository["release"]
        if release is None:
            return None
        return {
            "id": release["databaseId"],
            "draft": release["isDraft"],
            "html_url": release["url"],
        }

    def listing(self, path: str) -> Iterator[dict[str, Any]]:
        page = 1
        while True:
            items = self.request("GET", f"{self.api}/{path}?per_page=100&page={page}")
            yield from items
            if len(items) < 100:
                return
            page += 1


def rate_limit_delay(error: HTTPError, detail: str, attempt: int) -> float | None:
    if error.code not in (HTTPStatus.FORBIDDEN, HTTPStatus.TOO_MANY_REQUESTS):
        return None
    retry_after = error.headers.get("Retry-After")
    if retry_after and retry_after.isdecimal():
        return float(retry_after)
    reset = error.headers.get("X-RateLimit-Reset", "")
    if error.headers.get("X-RateLimit-Remaining") == "0" and reset.isdecimal():
        return max(1.0, float(reset) - time())
    if (
        error.code == HTTPStatus.TOO_MANY_REQUESTS
        or "secondary rate limit" in detail.lower()
    ):
        return float(60 * 2**attempt)
    return None


def expected_files(directory: Path, manifest: dict[str, Any]) -> dict[str, Path]:
    names = {"dist-manifest.json"}
    artifacts = manifest["artifacts"].values()
    for artifact in artifacts:
        name = artifact["name"]
        names.add(name)
        if artifact["kind"] == "executable-zip":
            stem = name.removesuffix(".tar.gz").removesuffix(".zip")
            names.add(f"{stem}-source-lock.json")
    files = {path.name: path for path in directory.iterdir() if path.is_file()}
    if not manifest["artifacts"] or files.keys() != names:
        missing = ", ".join(sorted(names - files.keys()))
        extra = ", ".join(sorted(files.keys() - names))
        raise PublishError(
            f"Release files disagree with the manifest. Missing: {missing}. Extra: {extra}."
        )
    return files


def verify_asset(asset: dict[str, Any], path: Path, digest: str) -> None:
    if (
        asset["state"] != "uploaded"
        or asset["size"] != path.stat().st_size
        or asset.get("digest") != digest
    ):
        raise PublishError(f"GitHub asset {path.name} differs from the qualified file.")


def publish(github: GitHub, tag: str, directory: Path) -> str:
    manifest = json.loads(
        (directory / "dist-manifest.json").read_text(encoding="utf-8")
    )
    if manifest["announcement_tag"] != tag:
        raise PublishError(
            f"Manifest tag {manifest['announcement_tag']} does not match {tag}."
        )
    files = expected_files(directory, manifest)

    release = github.find_release(tag)
    if release is None:
        # Creating a release must not create a tag on the default branch.
        github.request("GET", f"{github.api}/git/ref/tags/{quote(tag, safe='')}")
        release = github.request(
            "POST",
            f"{github.api}/releases",
            fields={
                "tag_name": tag,
                "name": manifest["announcement_title"] or tag,
                "body": manifest["announcement_github_body"] or "",
                "prerelease": manifest["announcement_is_prerelease"],
                "draft": True,
            },
        )

    release_id = release["id"]
    asset_path = f"releases/{release_id}/assets"
    existing = {asset["name"]: asset for asset in github.listing(asset_path)}
    unexpected = existing.keys() - files.keys()
    if unexpected:
        raise PublishError(
            f"Release {tag} has unexpected assets: {', '.join(sorted(unexpected))}."
        )

    digests = {}
    for name, path in sorted(files.items()):
        with path.open("rb") as source:
            digest = f"sha256:{file_digest(source, 'sha256').hexdigest()}"
        digests[name] = digest
        asset = existing.get(name)
        if asset is not None:
            if release["draft"] and asset["state"] == "starter" and asset["size"] == 0:
                # GitHub can leave an empty placeholder after an upload returns 502.
                github.request("DELETE", f"{github.api}/releases/assets/{asset['id']}")
            else:
                verify_asset(asset, path, digest)
                continue
        if not release["draft"]:
            raise PublishError(f"Published release {tag} is missing {name}.")
        url = f"{github.uploads}/{asset_path}?{urlencode({'name': name})}"
        print(f"Uploading {name}", flush=True)
        verify_asset(github.request("POST", url, asset=path), path, digest)

    if release["draft"]:
        final_assets = {asset["name"]: asset for asset in github.listing(asset_path)}
        if final_assets.keys() != files.keys():
            raise PublishError(f"GitHub did not list the complete asset set for {tag}.")
        for name, path in files.items():
            verify_asset(final_assets[name], path, digests[name])
        release = github.request(
            "PATCH",
            f"{github.api}/releases/{release_id}",
            fields={"draft": False, "make_latest": "legacy"},
        )
        if release["draft"] or release["tag_name"] != tag:
            raise PublishError(f"GitHub did not publish {tag}.")
    return release["html_url"]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag")
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    try:
        github = GitHub(os.environ["GITHUB_REPOSITORY"], os.environ["GH_TOKEN"])
        print(publish(github, args.tag, args.directory))
    except (PublishError, OSError, URLError, ValueError, KeyError) as error:
        print(f"Release publishing failed: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
