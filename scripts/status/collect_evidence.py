#!/usr/bin/env python3
"""Collect per-machine test evidence for the status canon.

Status drifted (#825) because every claim about a machine was a claim:
a milestone someone closed, a `support_tier` someone typed, a sentence in
a README. None of it was checked, so all of it aged. This script produces
the other half — what the test suite actually *did* — so a claim can be
put next to its evidence and the gap between them read off.

## What counts as evidence

A test that ran and passed. Nothing else. In particular:

- An `#[ignore]`d test is **absence of evidence**, not a pass.
- A test that hit `emu198x_test_skip::skip!` for a missing fixture is
  absence of evidence, even though libtest printed `ok`. That silent
  `ok` is what let the Dragon golden-frame test sit broken in CI for
  three months (see `emu198x-test-skip`).
- A closed milestone and a declared `support_tier` are claims. They are
  reported by the comparison step, never by this one.

## How a test is attributed to a machine

Through the dependency graph, not through names. A machine's shipping
crate (`emu198x-c64`) transitively depends on a set of workspace crates;
that closure is the code the machine is built from. A crate in exactly
one shipping closure is **exclusive** to that machine, and its tests are
that machine's own evidence. A crate in several closures is **shared**
(`cpu-z80`, `emu198x-shell`), and its tests are evidence for all of them
but distinguish none of them.

When a family binary contains multiple concrete boards, an explicit
`machine_crate` registry field narrows ownership to that board closure.
The sibling board is excluded; runtime and common wiring remain shared.

The distinction is the point. A machine whose only passing tests live in
`cpu-z80` has no machine-specific evidence at all, however green CI looks.

## Where the published evidence comes from

CI, not a development machine — and that is the better instrument, not a
concession. Most of this workspace's verification depends on ROMs, corpora
and disk images the project cannot distribute. On a machine where those are
staged, the tests that need them pass and vanish into the totals: a full
local run recorded 6,179 passes and **two** skips. In CI, where the fixtures
are absent, those same tests announce exactly what they need. Absence of
evidence is only visible where the fixture is absent.

Publishing a fixture-complete run would also commit a standing attestation
of which commercial ROMs sit on one person's disk. Local runs stay a
development instrument; that is what `EMU198X_STRICT_FIXTURES` is for,
failing loudly where the fixtures are supposed to be present.

## What this does not do

It does not sort ignore reasons into categories. 417 of this workspace's
591 `#[ignore]` attributes carry a reason, and those reasons name the
fixture — `needs EMU198X_SPECTRUM_48K_ROM`, `requires local C64 ROMs`.
Deciding by keyword which of them mean "fixture" would be pattern-guessing
at prose, and pattern-guessing is what the registry exists to replace. The
reasons are recorded verbatim and grouped by exact string; the only derived
distinction is whether a reason was given at all. A test that does not run
and does not say why is the finding.

It does not derive a support tier. Counts cannot: a hundred passing unit
tests on a memory map do not establish that a machine boots, and one
golden-frame test may establish more than all of them. Deriving a tier
needs tests to declare what they verify, which they do not yet. This
script reports the ledger; it does not grade it.

Doctests are not collected — rustdoc runs them, not a test binary, so
they are outside the executable-level attribution used here.
"""

from __future__ import annotations

import argparse
import collections
import concurrent.futures
import json
import os
import re
import signal
import subprocess
import sys
import tempfile
import threading
import time
import zlib
from pathlib import Path

import tomllib
from evidence_ownership import partitions

REPO = Path(__file__).resolve().parents[2]
REGISTRY = REPO / "docs" / "status" / "systems.toml"

# libtest's per-test result line. Stable across every edition this
# workspace has used. An `#[ignore = "..."]` reason follows the outcome
# after a comma, and 417 of this workspace's 591 ignore attributes carry
# one — usually naming the fixture the test needs.
RESULT_LINE = re.compile(r"^test (?P<name>\S+) \.\.\. (?P<outcome>.+)$")


METADATA_TIMEOUT = 120
BUILD_TIMEOUT = 45 * 60
BINARY_TIMEOUT = 30 * 60
HEARTBEAT_SECONDS = 30
PRINT_LOCK = threading.Lock()


def progress(message: str) -> None:
    with PRINT_LOCK:
        print(message, file=sys.stderr, flush=True)


def stop_process_tree(proc: subprocess.Popen[str]) -> None:
    """Kill the POSIX group or request Windows tree termination.

    Matches the POSIX session convention in verify-amiga-closure.py. Windows
    retains its ordinary success path and uses the OS tree termination tool.
    """
    if os.name == "nt":
        try:
            subprocess.run(
                ["taskkill", "/PID", str(proc.pid), "/T", "/F"],
                capture_output=True,
                timeout=10,
                check=False,
            )
        except (OSError, subprocess.TimeoutExpired) as error:
            progress(f"Windows process-tree cleanup failed: {error}")
        finally:
            if proc.poll() is None:
                proc.kill()
    else:
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass


def bounded_run(
    args: list[str],
    *,
    cwd: Path | str,
    timeout: float,
    env: dict[str, str] | None = None,
    label: str | None = None,
    visible_stderr: bool = False,
) -> subprocess.CompletedProcess[str]:
    """Capture parseable stdout; deadlines never count partial output as success."""
    options = (
        {"creationflags": subprocess.CREATE_NEW_PROCESS_GROUP}
        if os.name == "nt"
        else {"start_new_session": True}
    )
    started = time.monotonic()
    if label:
        progress(f"start {label} (deadline {timeout:g}s)")
    proc = subprocess.Popen(
        args,
        cwd=cwd,
        env=env,
        text=True,
        stdout=subprocess.PIPE,
        stderr=None if visible_stderr else subprocess.PIPE,
        **options,
    )
    try:
        while True:
            remaining = timeout - (time.monotonic() - started)
            try:
                stdout, stderr = proc.communicate(
                    timeout=max(0.001, min(HEARTBEAT_SECONDS, remaining))
                )
                break
            except subprocess.TimeoutExpired:
                elapsed = time.monotonic() - started
                if elapsed < timeout:
                    if label:
                        progress(f"active {label}: {elapsed:.1f}s elapsed")
                    continue
                stop_process_tree(proc)
                try:
                    stdout, stderr = proc.communicate(timeout=10)
                except subprocess.TimeoutExpired as drain:
                    # Windows taskkill cannot locate orphaned descendants after
                    # their parent has exited. Bound the drain too; never wait
                    # indefinitely on inherited pipes or claim cleanup success.
                    stdout = drain.stdout or ""
                    stderr = drain.stderr or ""
                    if isinstance(stdout, bytes):
                        stdout = stdout.decode(errors="replace")
                    if isinstance(stderr, bytes):
                        stderr = stderr.decode(errors="replace")
                    stderr += "\nOutput drain deadline exceeded; descendant cleanup unconfirmed."
                # A leader may exit 0 while its child holds the output pipe.
                # The deadline is still a failure, regardless of that exit.
                raise subprocess.TimeoutExpired(
                    args,
                    timeout,
                    output=stdout,
                    stderr=(stderr or "") + f"\nHost deadline exceeded ({timeout:g}s).",
                ) from None
    finally:
        # Popen's context manager waits without a deadline on exit. Bound
        # cleanup of this child on exceptions too. This is not whole-collector
        # cancellation: the executor can still wait for other submitted work.
        try:
            if proc.poll() is None:
                stop_process_tree(proc)
                proc.wait(timeout=10)
        finally:
            if proc.stdout:
                proc.stdout.close()
            if proc.stderr:
                proc.stderr.close()
    result = subprocess.CompletedProcess(args, proc.returncode, stdout, stderr or "")
    if label:
        progress(
            f"end {label}: exit {result.returncode}, {time.monotonic() - started:.1f}s"
        )
    return result


def run(
    args: list[str], *, timeout: float, label: str, visible_stderr: bool = False
) -> subprocess.CompletedProcess[str]:
    try:
        return bounded_run(
            args,
            cwd=REPO,
            timeout=timeout,
            label=label,
            visible_stderr=visible_stderr,
        )
    except subprocess.TimeoutExpired as error:
        progress(str(error.stdout or ""))
        progress(str(error.stderr or ""))
        raise SystemExit(f"{label} timed out; evidence would be partial") from error


def run_metadata() -> subprocess.CompletedProcess[str]:
    proc = run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps"],
        timeout=METADATA_TIMEOUT,
        label="workspace metadata",
    )
    if proc.returncode:
        progress(proc.stderr)
        raise SystemExit("cargo metadata failed; evidence would be partial")
    return proc


def workspace_metadata() -> tuple[dict[str, set[str]], dict[str, str], dict[str, str]]:
    """Crate -> transitive workspace dependencies, and package id -> name.

    Normal dependencies only. A dev-dependency is a crate's test scaffolding,
    not part of the machine, and following those edges would make every
    machine depend on every test helper.

    The id map exists because `--message-format json` identifies a test
    binary's package by id, and ids are not parseable by eye: the name
    appears after the `#` only when it differs from the directory.
    """
    meta = json.loads(run_metadata().stdout)
    ids = {p["id"]: p["name"] for p in meta["packages"]}
    names = {p["name"] for p in meta["packages"]}
    roots = {p["name"]: str(Path(p["manifest_path"]).parent) for p in meta["packages"]}
    direct = {
        p["name"]: [
            d["name"]
            for d in p["dependencies"]
            if d["name"] in names and d["kind"] is None
        ]
        for p in meta["packages"]
    }

    def closure(root: str) -> set[str]:
        seen: set[str] = set()
        stack = [root]
        while stack:
            crate = stack.pop()
            if crate in seen:
                continue
            seen.add(crate)
            stack.extend(direct.get(crate, ()))
        return seen

    return {name: closure(name) for name in names}, ids, roots


def test_executables(
    ids: dict[str, str], packages: list[str] | None = None
) -> list[tuple[str, str, Path]]:
    """Every test binary cargo would run, as (package, target, path).

    With `packages`, only those packages' binaries: a pull request's run
    covers the crates its change can reach (scripts/ci/affected_packages.py).

    `--no-run` builds them and reports each one's package, which is the
    only reliable way to attribute an integration test: the file name of
    `tests/paging.rs` is `paging-<hash>` and says nothing about which
    crate it belongs to.
    """
    proc = run(
        [
            "cargo",
            "test",
            *(
                [flag for name in packages for flag in ("--package", name)]
                if packages
                else ["--workspace"]
            ),
            "--no-run",
            "--message-format",
            "json",
        ],
        timeout=BUILD_TIMEOUT,
        label="workspace test build",
        visible_stderr=True,
    )
    if proc.returncode != 0:
        # Cargo's JSON diagnostics travel on stdout alongside artifacts.
        progress(proc.stdout)
        progress(proc.stderr)
        raise SystemExit("cargo test --no-run failed; evidence would be partial")

    found = []
    for line in proc.stdout.splitlines():
        try:
            msg = json.loads(line)
        except json.JSONDecodeError:
            continue
        if msg.get("reason") != "compiler-artifact":
            continue
        if not msg.get("executable") or not msg.get("profile", {}).get("test"):
            continue
        package = ids.get(msg["package_id"])
        if package is None:
            # Only workspace members are collected; a proc-macro or build
            # dependency with tests of its own is not this repo's evidence.
            continue
        found.append((package, msg["target"]["name"], Path(msg["executable"])))
    return found


def run_one(
    package: str,
    target: str,
    exe: Path,
    root: str,
    skip_dir: Path,
    *,
    timeout: float = BINARY_TIMEOUT,
) -> dict:
    """Run one test binary and return its outcome tally.

    Each binary gets its own skip log, so a skip is attributed to the
    crate that raised it. A single shared log could not be: the line
    records the test's thread name, which carries no crate.

    Running the binary rather than letting `cargo test` drive it is what
    makes attribution exact, but it means reproducing what cargo sets up:
    the working directory is the package root, not the workspace root,
    and `CARGO_MANIFEST_DIR` is readable at runtime. Tests locate their
    fixtures through both, and getting either wrong would turn a passing
    test into a fabricated failure.
    """
    log = skip_dir / f"{package}--{target}.tsv"
    env = dict(os.environ)
    env["EMU198X_SKIP_LOG"] = str(log)
    env["CARGO_MANIFEST_DIR"] = root
    env["CARGO_PKG_NAME"] = package
    # Never strict here: this collects what happened, it does not judge
    # whether the fixtures should have been present.
    env.pop("EMU198X_STRICT_FIXTURES", None)

    timed_out = False
    try:
        proc = bounded_run([str(exe)], cwd=root, env=env, timeout=timeout)
    except subprocess.TimeoutExpired as error:
        timed_out = True
        proc = subprocess.CompletedProcess(
            [str(exe)],
            -1,
            error.stdout or "",
            error.stderr or "",
        )

    passed, failed, ignored = [], [], []
    for line in proc.stdout.splitlines():
        match = RESULT_LINE.match(line)
        if not match:
            continue
        name, outcome = match["name"], match["outcome"]
        if outcome == "ok":
            passed.append(name)
        elif outcome.startswith("ignored"):
            # `ignored, needs EMU198X_SPECTRUM_48K_ROM` -> the reason is
            # kept verbatim. Sorting reasons into a "fixture" bucket would
            # mean guessing at prose, and a guess that is usually right is
            # what the registry exists to replace. A reader groups by the
            # exact string instead; an absent one is the finding.
            _, _, reason = outcome.partition(", ")
            ignored.append({"test": name, "reason": reason or None})
        elif outcome.startswith("FAILED"):
            failed.append(name)

    skipped = []
    if log.exists():
        for line in log.read_text().splitlines():
            test, _, reason = line.partition("\t")
            skipped.append({"test": test, "reason": reason})

    # A skip is recorded by a test that libtest counted as passing.
    # Leaving it in both columns would let absence of evidence show up
    # as evidence, which is the exact failure this exists to prevent.
    # The skip log records the test's thread name, which libtest sets to
    # the test's full path — the same string it prints in the result line.
    skipped_names = {entry["test"] for entry in skipped}
    passed = [name for name in passed if name not in skipped_names]

    # A binary that exits any other way did not merely fail a test — it
    # died. libtest uses 0 for success and 101 for a failing assertion.
    crashed = (
        timed_out
        or proc.returncode not in (0, 101)
        or (proc.returncode == 101 and not failed)
    )
    if timed_out:
        # Printed result lines before a deadline do not prove completion.
        passed = []

    # Keep the raw output when something went wrong. This replaces
    # `cargo test` as the workspace gate, and a gate that reports "3
    # failed" without the panic behind them is worse than the one it
    # replaced. Nothing is kept for a clean binary.
    output = ""
    if failed or crashed:
        output = (proc.stdout + proc.stderr).strip()

    return {
        "package": package,
        "target": target,
        "passed": sorted(passed),
        "failed": sorted(failed),
        "ignored": sorted(ignored, key=lambda i: i["test"]),
        "skipped": sorted(skipped, key=lambda s: s["test"]),
        "crashed": crashed,
        "returncode": proc.returncode,
        "output": output,
    }


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--out", type=Path, default=REPO / "target" / "status-evidence.json"
    )
    parser.add_argument(
        "--jobs",
        type=int,
        default=min(8, os.cpu_count() or 4),
        help="test binaries to run at once",
    )
    parser.add_argument(
        "--package",
        action="append",
        dest="packages",
        help="test only this package (repeatable); default: the workspace",
    )
    parser.add_argument(
        "--shard",
        type=parse_shard,
        help="run only shard I of N (I/N) and write its results to --results-out",
    )
    parser.add_argument(
        "--results-out",
        type=Path,
        help="where a shard writes its raw results, for --merge",
    )
    parser.add_argument(
        "--merge",
        type=Path,
        nargs="+",
        help="write the ledger from every shard's results instead of running",
    )
    args = parser.parse_args()

    if args.jobs < 1:
        parser.error("--jobs must be positive")
    if bool(args.shard) != bool(args.results_out):
        parser.error("--shard and --results-out go together")
    if args.merge and args.shard:
        parser.error("--merge does not run tests")

    registry = tomllib.loads(REGISTRY.read_text())["system"]
    closures, ids, roots = workspace_metadata()

    shipping = sorted(
        {s["crate"] for s in registry if "release_repository" not in s}
    )
    unknown = [crate for crate in shipping if crate not in closures]
    if unknown:
        raise SystemExit(f"registry names crates not in the workspace: {unknown}")

    # A crate reachable from exactly one shipping crate is that machine's
    # own; anything else is shared and cannot distinguish machines.
    reach: dict[str, set[str]] = {}
    for crate in shipping:
        for member in closures[crate]:
            reach.setdefault(member, set()).add(crate)

    if args.merge:
        results = merge_shards(args.merge)
        return write_ledger(results, registry, closures, reach, args.out)

    binaries = test_executables(ids, args.packages)
    discovered = [binary_name(package, target) for package, target, _ in binaries]
    if args.shard:
        index, count = args.shard
        binaries = [
            binary
            for binary in binaries
            if shard_of(binary_name(binary[0], binary[1]), count) == index
        ]
    progress(f"running {len(binaries)} test binaries")

    with tempfile.TemporaryDirectory(prefix="emu198x-evidence-") as tmp:
        skip_dir = Path(tmp)
        active: dict[str, float] = {}
        lock = threading.Lock()

        def execute(binary: tuple[str, str, Path]) -> dict:
            package, target, exe = binary
            name = f"{package} ({target})"
            started = time.monotonic()
            with lock:
                active[name] = started
            progress(f"start binary {name}")
            try:
                result = run_one(package, target, exe, roots[package], skip_dir)
                status = (
                    "failed" if result["failed"] or result["crashed"] else "completed"
                )
                progress(
                    f"end binary {name}: {status}, {time.monotonic() - started:.1f}s"
                )
                return result
            finally:
                with lock:
                    active.pop(name, None)

        with concurrent.futures.ThreadPoolExecutor(max_workers=args.jobs) as pool:
            pending = {pool.submit(execute, binary) for binary in binaries}
            results = []
            while pending:
                done, pending = concurrent.futures.wait(
                    pending,
                    timeout=HEARTBEAT_SECONDS,
                    return_when=concurrent.futures.FIRST_COMPLETED,
                )
                results.extend(future.result() for future in done)
                if not done:
                    with lock:
                        running = dict(active)
                    now = time.monotonic()
                    names = ", ".join(
                        f"{name}: {now - started:.1f}s"
                        for name, started in sorted(running.items())
                    )
                    progress(
                        f"progress: {len(results)}/{len(binaries)} completed, "
                        f"{len(pending) - len(running)} queued, "
                        f"{len(running)} active [{names}]"
                    )
        # Preserve the prior cargo discovery order in the ledger.
        order = {
            (package, target): i for i, (package, target, _) in enumerate(binaries)
        }
        results.sort(key=lambda result: order[(result["package"], result["target"])])

    if args.shard:
        index, count = args.shard
        args.results_out.parent.mkdir(parents=True, exist_ok=True)
        args.results_out.write_text(
            json.dumps(
                {
                    "shard": index,
                    "shards": count,
                    "discovered": discovered,
                    "results": results,
                }
            )
            + "\n"
        )
        print(f"wrote {args.results_out}", file=sys.stderr)
        return judge(results)
    return write_ledger(results, registry, closures, reach, args.out)


def binary_name(package: str, target: str) -> str:
    return f"{package} ({target})"


def parse_shard(text: str) -> tuple[int, int]:
    """`I/N`, counting from 1, as GitHub's matrix writes it."""
    try:
        index, count = (int(part) for part in text.split("/"))
    except ValueError:
        raise argparse.ArgumentTypeError("expected I/N") from None
    if not 1 <= index <= count:
        raise argparse.ArgumentTypeError("expected 1 <= I <= N")
    return index, count


def shard_of(name: str, count: int) -> int:
    """A binary's shard, stable across runs and machines (unlike `hash`)."""
    return zlib.crc32(name.encode()) % count + 1


def merge_shards(paths: list[Path]) -> list[dict]:
    """Every shard's results, refusing a set that is missing anything.

    A shard that never uploaded, or two shards that disagree about which
    binaries exist, would otherwise produce a smaller ledger that still
    looks complete.
    """
    shards = [json.loads(path.read_text()) for path in paths]
    counts = {shard["shards"] for shard in shards}
    if len(counts) != 1:
        raise SystemExit(f"shards disagree about their count: {sorted(counts)}")
    count = counts.pop()
    indices = sorted(shard["shard"] for shard in shards)
    if indices != list(range(1, count + 1)):
        raise SystemExit(f"expected shards 1..{count}, got {indices}")
    # Cargo reports binaries in the order they finish building, which
    # differs from shard to shard; only the set has to agree.
    discovered = sorted(shards[0]["discovered"])
    if any(sorted(shard["discovered"]) != discovered for shard in shards):
        raise SystemExit("shards discovered different test binaries")
    results = [result for shard in shards for result in shard["results"]]
    ran = [binary_name(r["package"], r["target"]) for r in results]
    if sorted(ran) != sorted(discovered):
        missing = sorted(set(discovered) - set(ran))
        extra = sorted(set(ran) - set(discovered))
        raise SystemExit(
            f"shard results do not cover the workspace: missing {missing}, "
            f"unexpected or repeated {extra or 'duplicates'}"
        )
    order = {name: i for i, name in enumerate(discovered)}
    results.sort(key=lambda r: order[binary_name(r["package"], r["target"])])
    return results


def write_ledger(
    results: list[dict],
    registry: list[dict],
    closures: dict[str, set[str]],
    reach: dict[str, set[str]],
    out: Path,
) -> int:
    by_package: dict[str, dict] = {}
    for result in results:
        tally = by_package.setdefault(
            result["package"],
            {
                "passed": 0,
                "failed": 0,
                "ignored": 0,
                "skipped": 0,
                # An ignored test that does not say why it is ignored. The
                # rest name a fixture, a corpus or an environment variable,
                # which is a queue of work; these are only a silence.
                "unexplained_ignored": 0,
                "targets": [],
            },
        )
        for key in ("passed", "failed", "ignored", "skipped"):
            tally[key] += len(result[key])
        tally["unexplained_ignored"] += sum(
            1 for entry in result["ignored"] if not entry["reason"]
        )
        tally["targets"].append(result)

    systems = []
    ownership = partitions(registry, closures)
    for system in sorted(registry, key=lambda s: s["machine_id"]):
        crate = system["crate"]
        own, shared, cohabiting = ownership[system["machine_id"]]
        systems.append(
            {
                "machine_id": system["machine_id"],
                "crate": crate,
                "shares_crate_with": cohabiting,
                "machine_crate": system.get("machine_crate"),
                "own_crates": own,
                "shared_crates": shared,
                "own": roll_up(own, by_package),
                "shared": roll_up(shared, by_package),
            }
        )

    # Grouped verbatim, commonest first. A reason repeated across thirty
    # tests is one blocker, not thirty, and reads as one line of work.
    reasons: collections.Counter[str] = collections.Counter()
    for result in results:
        for entry in result["ignored"]:
            if entry["reason"]:
                reasons[entry["reason"]] += 1

    orphans = sorted(set(by_package) - set(reach))
    payload = {
        "systems": systems,
        "packages": {
            name: {k: v for k, v in tally.items() if k != "targets"}
            for name, tally in sorted(by_package.items())
        },
        "ignored_reasons": [
            {"reason": reason, "tests": count}
            for reason, count in reasons.most_common()
        ],
        "unattributed_packages": orphans,
    }
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n")
    print(f"wrote {out}", file=sys.stderr)

    # The ledger is written before anything is judged: a run that fails
    # must still say what it managed to establish.
    return judge(results)


def judge(results: list[dict]) -> int:
    broken = [r for r in results if r["failed"] or r["crashed"]]
    if not broken:
        totals = {
            key: sum(len(r[key]) for r in results)
            for key in ("passed", "ignored", "skipped")
        }
        totals["unexplained_ignored"] = sum(
            1 for r in results for entry in r["ignored"] if not entry["reason"]
        )
        print(
            f"{totals['passed']} passed, {totals['ignored']} ignored "
            f"({totals['unexplained_ignored']} without a stated reason), "
            f"{totals['skipped']} skipped for a missing fixture",
            file=sys.stderr,
        )
        return 0

    for result in broken:
        where = f"{result['package']} ({result['target']})"
        if result["crashed"]:
            print(
                f"\n=== {where} died with exit code {result['returncode']} ===",
                file=sys.stderr,
            )
        else:
            print(
                f"\n=== {where}: {len(result['failed'])} failed ===",
                file=sys.stderr,
            )
        print(result["output"], file=sys.stderr)

    failed_total = sum(len(r["failed"]) for r in broken)
    crashed_total = sum(1 for r in broken if r["crashed"])
    print(
        f"\nFAILED: {failed_total} tests across {len(broken)} binaries"
        + (f", {crashed_total} of which died outright" if crashed_total else ""),
        file=sys.stderr,
    )
    return 1


def roll_up(crates: list[str], by_package: dict[str, dict]) -> dict:
    total = {
        "passed": 0,
        "failed": 0,
        "ignored": 0,
        "skipped": 0,
        "unexplained_ignored": 0,
    }
    for crate in crates:
        tally = by_package.get(crate)
        if not tally:
            continue
        for key in total:
            total[key] += tally[key]
    return total


if __name__ == "__main__":
    raise SystemExit(main())
