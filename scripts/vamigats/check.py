#!/usr/bin/env python3
"""Compare a vAmigaTS run with the committed baseline.

Usage: check.py <results.csv> [--baseline baseline.csv] [--update]

Fails when a script that passed in the baseline no longer passes (or was not
run). Also reports, without failing, how every other script moved: how many
got closer to vAmiga's golden and how many further, the change per test
family, and the scripts that moved furthest away.

Distance from the golden is reported, not enforced. The golden is vAmiga's
output rather than the hardware's, and a correct fix can move a test further
from it while another error remains (#2466). A PR that moves many scripts
further away explains why. `--update` rewrites the baseline from a full run,
for the PR that changes it to commit.
"""

from __future__ import annotations

import argparse
import csv
import sys
from collections import defaultdict
from pathlib import Path

DEFAULT_BASELINE = Path(__file__).resolve().parent / "baseline.csv"
BASELINE_FIELDS = ["script", "status", "differing"]
WORST_SHOWN = 15


def read_rows(path: Path) -> dict[str, dict[str, str]]:
    with open(path, newline="") as handle:
        return {row["script"]: row for row in csv.DictReader(handle)}


def distance(row: dict[str, str] | None) -> int | None:
    if row is None or row.get("status") not in ("PASS", "FAIL"):
        return None
    return int(row.get("differing") or 0)


def family(script: str) -> str:
    return "/".join(script.split("/")[:2])


def report(
    baseline: dict[str, dict[str, str]], current: dict[str, dict[str, str]]
) -> list[str]:
    """Distance changes for every script both runs compared."""
    closer = further = same = 0
    by_family: dict[str, list[int]] = defaultdict(lambda: [0, 0])
    moves: list[tuple[int, str, int, int]] = []
    for script, row in baseline.items():
        before, after = distance(row), distance(current.get(script))
        if before is None or after is None:
            continue
        totals = by_family[family(script)]
        totals[0] += before
        totals[1] += after
        if after < before:
            closer += 1
        elif after > before:
            further += 1
            moves.append((after - before, script, before, after))
        else:
            same += 1
    lines = [
        f"distance from golden: {closer} closer, {further} further, {same} unchanged"
    ]
    changed = [(name, t) for name, t in sorted(by_family.items()) if t[0] != t[1]]
    lines += [f"  {name}: {t[0]} -> {t[1]} differing pixels" for name, t in changed]
    if moves:
        lines.append("furthest moves away:")
        lines += [
            f"  +{d} {s} ({b} -> {a})"
            for d, s, b, a in sorted(moves, reverse=True)[:WORST_SHOWN]
        ]
    return lines


def main() -> int:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("results", type=Path)
    parser.add_argument("--baseline", type=Path, default=DEFAULT_BASELINE)
    parser.add_argument("--update", action="store_true")
    args = parser.parse_args()
    current = read_rows(args.results)
    if args.update:
        with open(args.baseline, "w", newline="") as handle:
            writer = csv.DictWriter(handle, fieldnames=BASELINE_FIELDS)
            writer.writeheader()
            for script in sorted(current):
                writer.writerow(
                    {key: current[script].get(key, "") for key in BASELINE_FIELDS}
                )
        print(f"baseline rewritten from {len(current)} scripts")
        return 0
    baseline = read_rows(args.baseline)
    expected = {s for s, row in baseline.items() if row["status"] == "PASS"}
    passes = {s for s, row in current.items() if row["status"] == "PASS"}
    lost = sorted(expected - passes)
    for script in lost:
        note = " (not run)" if script not in current else ""
        print(f"no longer passes: {script}{note}")
    for script in sorted(passes - expected):
        print(f"newly passes: {script}")
    print(f"{len(passes)} pass; {len(lost)} lost; {len(passes - expected)} gained")
    for line in report(baseline, current):
        print(line)
    return 1 if lost else 0


if __name__ == "__main__":
    sys.exit(main())
