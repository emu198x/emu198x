#!/usr/bin/env python3
"""Which workspace packages a pull request's tests must cover.

A PR runs the tests of the crates its change can reach, so most PRs stop
waiting on the whole workspace. Pushes to main and the release PR still run
everything, so every test keeps running on every change, just not always
before merge.

The rule is deliberately cautious:

- A file under a crate's directory changes that crate, and so every crate
  that depends on it, directly or through others, by a normal or build
  dependency.
- A dev-dependency reaches the crate that declares it and stops there. Only
  that crate's tests are built from it, so the crates depending on that one
  get the same library as before. Following it further made every family's
  emulator wait on any change to the Spectrum, C64, NES or Amiga, because
  `emu198x-native-video`'s tests use those four runtimes and every emulator
  draws through it.
- Prose that no test reads (`decisions/`, `processes/`, `plans/`, Markdown at the root,
  and `docs/` apart from the registry) changes nothing.
- A `Cargo.lock` change reaches every workspace package that depends on an
  entry that changed, or on an outside package built from one. The lock file
  doesn't say which of a workspace package's dependencies are
  dev-dependencies, so from there on the workspace's own manifests decide.
- A root `Cargo.toml` change that only adds or removes members, or changes
  `[workspace.dependencies]`, reaches the packages using a changed
  dependency; a new member is already reached through its own directory.
  Any other change to it, such as a profile or lint, runs every test.
- A file under `.github/` changes nothing, apart from `ci.yml`, the workflow
  that runs these tests. No crate reads the others, and each is checked by
  the workflow it belongs to.
- `docs/status/systems.toml` reaches `emu198x-fleet-web`, whose
  conformance test reads it.
- Anything else, such as `test-data/`, `ci.yml` or a script, runs every
  test. Tests read those
  by path, and a path can't be traced through the dependency graph.

Prints JSON: {"mode": "all" | "some" | "none", "packages": [...], "why": ...}.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import tomllib
from pathlib import Path, PurePosixPath

REPO = Path(__file__).resolve().parents[2]

# Read by no test; checked by the docs and registry jobs instead.
PROSE_DIRS = ("decisions/", "processes/", "plans/", "docs/")
# Files outside any crate that named crates' tests read by path. The
# collector reads the registry too, but only to attribute results.
READ_BY_TESTS = {"docs/status/systems.toml": {"emu198x-fleet-web"}}
# The parts of the root manifest whose changes can be traced to packages.
TRACED = {"members", "dependencies"}
# The workflow that runs the tests this script selects.
TEST_WORKFLOW = ".github/workflows/ci.yml"


def changed_files(base: str, head: str) -> list[str]:
    proc = subprocess.run(
        ["git", "diff", "--name-only", f"{base}...{head}"],
        cwd=REPO,
        capture_output=True,
        text=True,
        check=True,
    )
    return [line for line in proc.stdout.splitlines() if line]


def file_at(ref: str, path: str) -> str:
    proc = subprocess.run(
        ["git", "show", f"{ref}:{path}"],
        cwd=REPO,
        capture_output=True,
        text=True,
    )
    return proc.stdout if proc.returncode == 0 else ""


def manifest_changes(before: str, after: str) -> set[str] | None:
    """Workspace dependencies whose entry changed, or None if more did.

    None means the root manifest changed in a way that can reach any crate,
    such as a profile, a lint or the workspace package version.
    """
    old = tomllib.loads(before) if before else {}
    new = tomllib.loads(after) if after else {}

    def untraced(manifest: dict) -> dict:
        workspace = manifest.get("workspace", {})
        return {
            **{k: v for k, v in manifest.items() if k != "workspace"},
            "workspace": {k: v for k, v in workspace.items() if k not in TRACED},
        }

    if untraced(old) != untraced(new):
        return None
    old_deps = old.get("workspace", {}).get("dependencies", {})
    new_deps = new.get("workspace", {}).get("dependencies", {})
    return {
        name
        for name in old_deps.keys() | new_deps.keys()
        if old_deps.get(name) != new_deps.get(name)
    }


def lock_changes(before: str, after: str, members: frozenset[str] = frozenset()) -> set[str]:
    """Lock entries a lock-file change alters, by name.

    An entry changed if it was added, removed, or differs in version,
    source or dependencies. An outside package that depends on a changed
    entry, in either lock file, is built from it and so counts as changed
    too. A workspace member (`members`) counts only when its own entry
    changed: the lock file lists its dev-dependencies with the rest, so
    which members a changed dependency reaches is left to `affected`.
    """
    old = tomllib.loads(before).get("package", []) if before else []
    new = tomllib.loads(after).get("package", []) if after else []

    def entries(packages: list[dict]) -> dict[str, list[dict]]:
        by_name: dict[str, list[dict]] = {}
        for package in packages:
            by_name.setdefault(package["name"], []).append(package)
        return {name: sorted(group, key=json.dumps) for name, group in by_name.items()}

    old_entries, new_entries = entries(old), entries(new)
    changed = {
        name
        for name in old_entries.keys() | new_entries.keys()
        if old_entries.get(name) != new_entries.get(name)
    }
    users: dict[str, set[str]] = {}
    for package in old + new:
        for dependency in package.get("dependencies", []):
            users.setdefault(dependency.split(" ")[0], set()).add(package["name"])
    reached: set[str] = set()
    stack = list(changed)
    while stack:
        name = stack.pop()
        if name in reached:
            continue
        reached.add(name)
        stack.extend(users.get(name, set()) - members)
    return reached


def workspace() -> tuple[dict[str, str], dict[str, set[str]], dict[str, set[str]]]:
    """Package name -> directory; package -> packages built from it (normal
    and build dependencies); package -> packages whose tests alone use it
    (dev-dependencies)."""
    proc = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps"],
        cwd=REPO,
        capture_output=True,
        text=True,
        check=True,
    )
    meta = json.loads(proc.stdout)
    root = Path(meta["workspace_root"])
    dirs = {
        p["name"]: Path(p["manifest_path"]).parent.relative_to(root).as_posix()
        for p in meta["packages"]
    }
    # Every dependency, external ones included, so a changed
    # `[workspace.dependencies]` entry can be traced to the crates using it.
    dependents: dict[str, set[str]] = {name: set() for name in dirs}
    test_users: dict[str, set[str]] = {}
    for package in meta["packages"]:
        for dependency in package["dependencies"]:
            edges = test_users if dependency["kind"] == "dev" else dependents
            edges.setdefault(dependency["name"], set()).add(package["name"])
    return dirs, dependents, test_users


def affected(
    files: list[str],
    dirs: dict[str, str],
    dependents: dict[str, set[str]],
    lock: set[str] | None = None,
    manifest: set[str] | None = None,
    test_users: dict[str, set[str]] | None = None,
) -> dict:
    """`lock` and `manifest` are what `lock_changes` and `manifest_changes`
    found, when those files changed; None runs every test. `dependents`
    holds normal and build dependencies and is followed all the way;
    `test_users` holds dev-dependencies and is followed one step."""
    direct: set[str] = set()
    for file in files:
        if file == "Cargo.lock" and lock is not None:
            direct |= lock
            continue
        if file == "Cargo.toml" and manifest is not None:
            direct |= manifest
            continue
        path = PurePosixPath(file)
        owner = max(
            (
                name
                for name, directory in dirs.items()
                if directory not in ("", ".")
                and path.is_relative_to(PurePosixPath(directory))
            ),
            key=lambda name: len(dirs[name]),
            default=None,
        )
        if owner:
            direct.add(owner)
        elif file in READ_BY_TESTS:
            direct |= READ_BY_TESTS[file]
        elif file.startswith(PROSE_DIRS) or (
            "/" not in file and file.endswith(".md")
        ):
            continue
        elif file.startswith(".github/") and file != TEST_WORKFLOW:
            continue
        else:
            return {"mode": "all", "packages": [], "why": f"{file} is outside any crate"}
    reached = set()
    stack = list(direct)
    while stack:
        name = stack.pop()
        if name in reached:
            continue
        reached.add(name)
        stack.extend(dependents.get(name, ()))
    for name in list(reached):
        reached |= (test_users or {}).get(name, set())
    reached &= dirs.keys()
    if not reached:
        return {"mode": "none", "packages": [], "why": "no file a test can read changed"}
    return {
        "mode": "some",
        "packages": sorted(reached),
        "why": f"{len(direct)} changed crates reach {len(reached)}",
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base", help="the PR's base commit")
    parser.add_argument("head", nargs="?", default="HEAD")
    args = parser.parse_args()
    dirs, dependents, test_users = workspace()
    files = changed_files(args.base, args.head)
    lock = manifest = None
    base = subprocess.run(
        ["git", "merge-base", args.base, args.head],
        cwd=REPO,
        capture_output=True,
        text=True,
        check=True,
    ).stdout.strip()
    # Compared from the same starting point as the file diff, which `...`
    # takes from the merge base, so changes landed on main since don't count.
    if "Cargo.lock" in files:
        lock = lock_changes(
            file_at(base, "Cargo.lock"),
            file_at(args.head, "Cargo.lock"),
            frozenset(dirs),
        )
    if "Cargo.toml" in files:
        manifest = manifest_changes(
            file_at(base, "Cargo.toml"), file_at(args.head, "Cargo.toml")
        )
    result = affected(files, dirs, dependents, lock, manifest, test_users)
    print(json.dumps(result))
    print(f"{result['mode']}: {result['why']}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
