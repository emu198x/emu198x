#!/usr/bin/env python3
"""Verify the system registry against the repo and the issue tracker.

The registry is the only place the repo's four vocabularies are joined, so it
is worth exactly as much as its accuracy. This is what keeps it honest:

- every shipping crate has at least one machine,
- a crate released from its family's repository has left this one,
- every machine a profile declares appears in the registry,
- machine crates do not depend on other machine crates,
- every label and milestone the registry names actually exists.

The tracker check needs the GitHub API and is skipped without it; the local
checks still run offline. A skipped check says so rather than passing quietly —
see decisions/a-gate-nobody-runs-is-a-silent-gate.md.
"""

import json
import pathlib
import re
import subprocess
import sys

import tomllib

ROOT = pathlib.Path(__file__).resolve().parents[2]
REGISTRY = ROOT / "docs/status/systems.toml"
# Machines whose id is built from a variable rather than a literal, so a scan
# of `MachineId::from("...")` cannot see them. Empty since #998 split the Game
# Gear out: every machine now states its id as a literal in its own crate.
# A name here is a machine the scan is blind to, so it is asserted explicitly
# rather than trusted to show up.
SCAN_BLIND: set[str] = set()


def registry() -> list[dict]:
    return tomllib.loads(REGISTRY.read_text())["system"]


def shipping_crates() -> set[str]:
    """The crates that ship a machine: `emu198x-*` with a binary to run.

    The prefix alone cannot answer this. Publishing a crate takes the
    `emu198x-` prefix (the 198x family's decision *Published crates carry their org as a prefix* (private) binds it at
    publication), so `emu198x-mos-6502` is a CPU library sitting in the same
    namespace as `emu198x-spectrum`, which is an app. Naming the exceptions
    instead would mean listing every chip crate ever published, and failing
    the build the day someone forgot one.

    `src/main.rs` separates them positively: a machine you can run has an
    entry point, a chip you link against does not. Verified equivalent when
    it landed — it reproduces all 30 registry entries exactly, and the only
    crates it drops are the six chips the denylist would have had to list.

    A crate whose manifest opts out of the release (`dist = false`) does not
    ship, whatever entry point it has: `emu198x-catalogue` is a developer
    tool, not a machine.
    """
    return {
        p.name
        for p in (ROOT / "crates").glob("emu198x-*")
        if p.is_dir()
        and (p / "src" / "main.rs").exists()
        and not opts_out_of_release(p)
    }


def category(name: str) -> str:
    """A crate's name without the `emu198x-` a published crate carries.

    Publishing adds the prefix and keeps the category word
    (decisions/crate-naming.md), so `emu198x-machine-…` is still a
    machine crate.
    """
    return name.removeprefix("emu198x-")


def opts_out_of_release(crate: pathlib.Path) -> bool:
    manifest = tomllib.loads((crate / "Cargo.toml").read_text())
    dist = manifest.get("package", {}).get("metadata", {}).get("dist", {})
    return dist.get("dist") is False


def declared_machines() -> set[str]:
    """Machine ids the profiles declare, as literals.

    The scan cannot tell a profile catalogue from a `#[cfg(test)]` fixture, so
    ids beginning `test-` are excluded by convention. Name a fixture machine
    that way; anything else makes this check fail, which is the intended
    outcome for a real machine nobody registered.
    """
    found = set()
    runtimes = [
        *(ROOT / "crates").glob("runtime-*/src/*.rs"),
        *(ROOT / "crates").glob("emu198x-runtime-*/src/*.rs"),
    ]
    for f in runtimes:
        found |= set(
            re.findall(
                r'MachineId::from\("([a-z0-9-]+)"\)', f.read_text(errors="ignore")
            )
        )
    return {m for m in found if not m.startswith("test-")} - {"dummy-machine"}


def machine_dependency_problems(root: pathlib.Path) -> list[str]:
    """Rule 34: machine crates must not depend on other machine crates.

    Inspect every dependency scope, including renamed, inherited and target-
    specific dependencies. A name-only scan can miss the forbidden package.
    """
    workspace = tomllib.loads((root / "Cargo.toml").read_text()).get("workspace", {})
    inherited = workspace.get("dependencies", {})
    problems: list[str] = []
    machines = 0
    for path in sorted((root / "crates").glob("*/Cargo.toml")):
        manifest = tomllib.loads(path.read_text())
        name = manifest["package"]["name"]
        if not category(name).startswith("machine-"):
            continue
        machines += 1
        scopes = [("package", manifest)]
        scopes.extend(manifest.get("target", {}).items())
        for scope, table in scopes:
            for kind in ("dependencies", "build-dependencies", "dev-dependencies"):
                for alias, spec in table.get(kind, {}).items():
                    spec = spec if isinstance(spec, dict) else {}
                    if spec.get("workspace"):
                        shared = inherited[alias]
                        spec = shared if isinstance(shared, dict) else {}
                    dependency = spec.get("package", alias)
                    if category(dependency).startswith("machine-"):
                        problems.append(
                            f"{name}: {scope} {kind} depends on {dependency}; "
                            "shared hardware belongs in common-* (rule 34)"
                        )
    if not machines:
        problems.append("machine dependency check found no machine manifests")
    return problems


def moved_board_problems(system: dict, owner: str, lock: dict) -> list[str]:
    """A board in another repository must still be what its binary runs.

    Its crate comes from crates.io, so it is checked in `Cargo.lock` rather
    than as a directory here: a registry package, reachable from the binary.
    """
    machine = system["machine_id"]
    repository = system["machine_repository"]
    problems = []
    if not re.fullmatch(r"emu198x/[a-z0-9-]+", repository):
        problems.append(f"{machine}: machine_repository {repository} is not an emu198x repository")
    if not category(owner).startswith("machine-"):
        problems.append(f"{machine}: unknown machine_crate {owner}")
    packages = lock.get("package", [])
    entries = [p for p in packages if p["name"] == owner]
    if not entries:
        return problems + [f"{machine}: machine_crate {owner} is not in Cargo.lock"]
    if not all(p.get("source", "").startswith("registry+") for p in entries):
        problems.append(
            f"{machine}: machine_crate {owner} is in machine_repository but not from crates.io"
        )
    users: dict[str, list[str]] = {}
    for package in packages:
        for dependency in package.get("dependencies", []):
            users.setdefault(dependency.split(" ")[0], []).append(package["name"])
    reached, stack = set(), [owner]
    while stack:
        name = stack.pop()
        if name not in reached:
            reached.add(name)
            stack.extend(users.get(name, []))
    if system["crate"] not in reached:
        problems.append(f"{machine}: {system['crate']} does not depend on {owner}")
    return problems


def shipping_problems(systems: list[dict], shipping: set[str]) -> list[str]:
    """Every binary is released from exactly one place, and it has a machine.

    `release_repository` names the family repository that releases a binary.
    Still shipping it here as well would publish it twice and let two
    repositories write one Homebrew formula.
    """
    problems = []
    places: dict[str, set[str | None]] = {}
    for system in systems:
        repository = system.get("release_repository")
        places.setdefault(system["crate"], set()).add(repository)
        if repository is None:
            continue
        if not re.fullmatch(r"emu198x/[a-z0-9-]+", repository):
            problems.append(
                f"{system['machine_id']}: release_repository {repository} "
                "is not an emu198x repository"
            )
    for crate in sorted(shipping - set(places)):
        problems.append(f"crate {crate} ships but no registry entry names it")
    for crate, repositories in sorted(places.items()):
        if len(repositories) > 1:
            problems.append(f"machines that ship in {crate} disagree about release_repository")
        elif repositories == {None} and crate not in shipping:
            problems.append(f"registry names crate {crate}, which does not ship")
        elif repositories != {None} and crate in shipping:
            problems.append(f"crate {crate} has a release_repository but still ships from here")
    return problems


def gh(args: list[str]):
    out = subprocess.run(args, cwd=ROOT, capture_output=True, text=True, check=False)
    if out.returncode != 0 or not out.stdout.strip():
        return None
    return json.loads(out.stdout)


def main() -> int:
    systems = registry()
    problems: list[str] = machine_dependency_problems(ROOT)

    ids = [s["machine_id"] for s in systems]
    if len(ids) != len(set(ids)):
        problems.append("registry has duplicate machine_id entries")

    # Every shipping crate must host at least one machine. A crate nobody
    # registered is a machine that no status view can see.
    listed_crates = {s["crate"] for s in systems}
    problems += shipping_problems(systems, shipping_crates())

    lock = tomllib.loads((ROOT / "Cargo.lock").read_text())
    for system in systems:
        if system.get("release_repository"):
            continue  # Its binary, and so its board, are checked where they live.
        if (owner := system.get("machine_crate")) and system.get("machine_repository"):
            problems += moved_board_problems(system, owner, lock)
            continue
        if owner := system.get("machine_crate"):
            manifest = ROOT / "crates" / owner / "Cargo.toml"
            if not category(owner).startswith("machine-") or not manifest.is_file():
                problems.append(
                    f"{system['machine_id']}: unknown machine_crate {owner}"
                )
            elif tomllib.loads(manifest.read_text())["package"]["name"] != owner:
                problems.append(
                    f"{system['machine_id']}: machine_crate differs from package name"
                )

    # Every declared machine must be registered. The blind-scan ones are
    # asserted explicitly, because the scan cannot see them and their absence
    # would otherwise look like agreement.
    declared = declared_machines()
    for machine in sorted(declared - set(ids)):
        problems.append(f"profile declares machine {machine}, absent from the registry")
    for machine in sorted(SCAN_BLIND):
        if machine not in ids:
            problems.append(
                f"machine {machine} is invisible to the scan and unregistered (#998)"
            )

    # Labels and milestones, when the tracker is reachable.
    labels = gh(["gh", "label", "list", "--limit", "300", "--json", "name"])
    stones = gh(
        [
            "gh",
            "api",
            "repos/emu198x/emu198x/milestones?state=all&per_page=100",
            "--paginate",
        ]
    )
    if labels is None or stones is None:
        print("note: GitHub unreachable — label and milestone checks did NOT run")
    else:
        have_labels = {l["name"] for l in labels}
        have_stones = {m["title"] for m in stones}
        for s in systems:
            if s["label"] not in have_labels:
                problems.append(f"{s['machine_id']}: label {s['label']} does not exist")
            if s["milestone"] not in have_stones:
                problems.append(
                    f"{s['machine_id']}: milestone {s['milestone']!r} does not exist"
                )

    if problems:
        print(f"registry check FAILED ({len(problems)}):")
        for p in problems:
            print(f"  - {p}")
        return 1
    print(
        f"registry check passed: {len(systems)} machines across {len(listed_crates)} crates"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
