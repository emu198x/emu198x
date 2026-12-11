#!/usr/bin/env python3
"""Keep the suite's copies of the family repositories' synthetic images pinned.

The synthetic cartridges and firmware ROMs are built and checked in the family
repository for each system. The suite commits a copy of only the files it
reads, and `test-data/family-images.toml` records, for each copy, the
repository and commit it came from and its SHA-256.

    --check             offline: every listed file exists with its pinned
                        SHA-256, and every file in the managed folders is
                        either listed or declared suite-owned. Exit 1 names
                        each problem.
    --update [REPO ..]  fetch each named repository's files at the current
                        tip of `main`, rewrite the copies and the pins. No
                        names means every repository in the manifest.
    --json              print the manifest as JSON (for the web player build).

Standard library only.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import sys
import tomllib
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
MANIFEST = Path("test-data/family-images.toml")
ORG = "emu198x"
USER_AGENT = "family-images-updater"
HEADER = """\
# Copies of synthetic images and their sources that the family repositories
# build and check. Each entry pins a file to the repository and commit it came
# from. Refresh with `python3 scripts/family-images.py --update`; verify with
# `--check`. Do not edit a listed file by hand.
#
# `managed` folders may hold only listed files and the `suite_owned` files,
# which this repository builds itself.
"""


def sha256(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def load(root: Path) -> dict:
    with open(root / MANIFEST, "rb") as handle:
        return tomllib.load(handle)


def check(root: Path) -> list[str]:
    """Return one message per problem; an empty list means the copies match."""
    problems: list[str] = []
    try:
        manifest = load(root)
    except (OSError, tomllib.TOMLDecodeError) as error:
        return [f"{MANIFEST}: cannot read manifest: {error}"]
    listed: set[str] = set()
    for entry in manifest.get("file", []):
        path = entry["path"]
        if path in listed:
            problems.append(f"{path}: listed more than once")
        listed.add(path)
        target = root / path
        if not target.is_file():
            problems.append(f"{path}: missing (pinned to {entry['repo']} {entry['commit'][:12]})")
        elif sha256(target.read_bytes()) != entry["sha256"]:
            problems.append(
                f"{path}: does not match its pin from {entry['repo']} {entry['commit'][:12]}"
            )
    owned = set(manifest.get("suite_owned", []))
    for folder in manifest.get("managed", []):
        base = root / folder
        if not base.is_dir():
            problems.append(f"{folder}: managed folder is missing")
            continue
        for found in sorted(base.rglob("*")):
            if not found.is_file() or "__pycache__" in found.parts:
                continue
            relative = found.relative_to(root).as_posix()
            if relative not in listed and relative not in owned:
                problems.append(f"{relative}: not in {MANIFEST} (copy it from a family repository)")
    return problems


def fetch(url: str, accept: str | None = None) -> bytes:
    headers = {"User-Agent": USER_AGENT}
    if accept:
        headers["Accept"] = accept
    token = os.environ.get("GITHUB_TOKEN")
    if token and url.startswith("https://api.github.com/"):
        headers["Authorization"] = f"Bearer {token}"
    with urllib.request.urlopen(urllib.request.Request(url, headers=headers), timeout=60) as reply:
        return reply.read()


def head_commit(repo: str) -> str:
    sha = fetch(
        f"https://api.github.com/repos/{ORG}/{repo}/commits/main",
        accept="application/vnd.github.sha",
    ).decode().strip()
    if len(sha) != 40 or any(c not in "0123456789abcdef" for c in sha):
        raise ValueError(f"{repo}: unexpected commit answer {sha!r}")
    return sha


def render(manifest: dict) -> str:
    def quoted(value: str) -> str:
        return json.dumps(value)

    lines = [HEADER, "managed = ["]
    lines += [f"  {quoted(folder)}," for folder in manifest["managed"]]
    lines += ["]", "suite_owned = ["]
    lines += [f"  {quoted(path)}," for path in manifest["suite_owned"]]
    lines += ["]"]
    for entry in manifest["file"]:
        lines += [
            "",
            "[[file]]",
            f"path = {quoted(entry['path'])}",
            f"repo = {quoted(entry['repo'])}",
            f"source = {quoted(entry['source'])}",
            f"commit = {quoted(entry['commit'])}",
            f"sha256 = {quoted(entry['sha256'])}",
        ]
    return "\n".join(lines) + "\n"


def update(root: Path, repos: list[str]) -> None:
    manifest = load(root)
    known = {entry["repo"] for entry in manifest["file"]}
    unknown = sorted(set(repos) - known)
    if unknown:
        raise SystemExit(f"not in {MANIFEST}: {', '.join(unknown)}")
    for repo in repos or sorted(known):
        commit = head_commit(repo)
        for entry in manifest["file"]:
            if entry["repo"] != repo:
                continue
            data = fetch(
                f"https://raw.githubusercontent.com/{ORG}/{repo}/{commit}/{entry['source']}"
            )
            target = root / entry["path"]
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(data)
            entry["commit"] = commit
            entry["sha256"] = sha256(data)
        print(f"{repo}: {commit[:12]}")
    (root / MANIFEST).write_text(render(manifest), encoding="utf-8")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true", help="verify the copies against their pins")
    mode.add_argument("--update", nargs="*", metavar="REPO", help="refresh from the family repositories")
    mode.add_argument("--json", action="store_true", help="print the manifest as JSON")
    args = parser.parse_args()
    if args.check:
        problems = check(ROOT)
        for problem in problems:
            print(problem, file=sys.stderr)
        if problems:
            print(f"{len(problems)} problem(s); see {MANIFEST}", file=sys.stderr)
            return 1
        print(f"family images are current ({len(load(ROOT)['file'])} files)")
    elif args.json:
        print(json.dumps(load(ROOT), indent=2))
    else:
        update(ROOT, args.update)
    return 0


if __name__ == "__main__":
    sys.exit(main())
