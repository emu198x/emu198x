#!/usr/bin/env python3
"""Run vAmigaTS on Emu198x and compare every script with vAmiga's golden.

Usage:
  run.py --suite DIR --binary PATH --kickstart ROM --out DIR
         [--jobs N] [--filter TEXT] [--list FILE] [--ecs-model MODEL]

`--suite` is a checkout of https://github.com/dirkwhoffmann/vAmigaTS at the
commit in `suite.lock`. Writes `<out>/results.csv` and, for each difference,
`<out>/differences/<script>.png`: vAmiga golden | Emu198x | differing pixels.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import csv
import os
import subprocess
import sys
import tempfile
from dataclasses import dataclass, field
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import compare

# vAmiga's `regression setup` schemes and the Emu198x model that stands in.
# A500_ECS_1MB is an 8372A Agnus with OCS Denise, 512K chip and 512K slow RAM;
# the A2000 has the same chips but 1 MB of chip RAM.
SCHEMES = {
    "A500_OCS_1MB": "a500-a501",
    "A500_ECS_1MB": None,
    "A500_PLUS_1MB": "a500-plus",
    "A1200_2MB": "a1200",
}
# Processors `cpu set revision` may ask for that `--cpu` fits in the 68000's
# socket.
SOCKET_CPUS = ("68010",)
IGNORED_COMMANDS = (
    "regression run",
    "screenshot save",
    "denise set clx",
    "cpu set overclocking 0",
)
FIELDS = [
    "script",
    "scheme",
    "model",
    "cpu",
    "status",
    "palette",
    "differing",
    "compared",
    "note",
]


@dataclass
class Script:
    """What a RetroShell script asks for."""

    scheme: str = ""
    cpu: str = ""
    seconds: float = 0.0
    cutout: tuple[int, int, int, int] = compare.FULL_CUTOUT
    ntsc: bool = False
    no_slow_ram: bool = False
    unsupported: list[str] = field(default_factory=list)


def parse(path: Path) -> Script:
    script = Script()
    for raw in path.read_text(errors="replace").splitlines():
        line = raw.split("#", 1)[0].strip()
        low = line.lower()
        words = line.split()
        if not line or low.startswith(IGNORED_COMMANDS):
            continue
        if low.startswith("regression setup"):
            script.scheme = words[2]
        elif low.startswith("wait"):
            script.seconds += float(words[1])
        elif low.startswith("cpu set revision"):
            # Emu198x fits a 68010 in the 68000's socket, as owners did.
            if words[3] in SOCKET_CPUS:
                script.cpu = words[3]
            else:
                script.unsupported.append(f"cpu {words[3]}")
        elif low.startswith("mem set slow_ram 0"):
            script.no_slow_ram = True
        elif low.startswith("amiga set video_format ntsc"):
            script.ntsc = True
        elif low.startswith("screenshot set cutout"):
            values = dict(word.split("=") for word in words[3:])
            script.cutout = (
                int(values["x1"]),
                int(values["y1"]),
                int(values["x2"]),
                int(values["y2"]),
            )
        elif low.startswith(("keyboard", "joystick", "mouse")):
            script.unsupported.append("input")
        else:
            script.unsupported.append(f"command: {line}")
    return script


def model_for(script: Script, ecs_model: str) -> str | None:
    if script.scheme not in SCHEMES:
        return None
    model = SCHEMES[script.scheme] or ecs_model
    if script.no_slow_ram and model == "a500-a501":
        model = "a500"
    return model + "-ntsc" if script.ntsc else model


def to_rgb(png: Path) -> bytes:
    return subprocess.run(
        ["magick", str(png), "-depth", "8", "rgb:-"], check=True, capture_output=True
    ).stdout


def write_difference(
    golden: bytes, frame: bytes, result: compare.Comparison, path: Path
) -> None:
    ours = compare.crop(frame)
    width = compare.GOLDEN_WIDTH
    image = bytearray()
    for gy in range(compare.GOLDEN_HEIGHT):
        row = slice(gy * width * 3, (gy + 1) * width * 3)
        mask = bytearray()
        for gx in range(width):
            if (gx, gy) in result.mask:
                mask += b"\xff\x00\x00"
            else:
                i = (gy * width + gx) * 3
                mask += bytes(v // 3 for v in ours[i : i + 3])
        image += golden[row] + ours[row] + mask
    path.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(
        [
            "magick",
            "-depth",
            "8",
            "-size",
            f"{width * 3}x{compare.GOLDEN_HEIGHT}",
            "rgb:-",
            str(path),
        ],
        input=bytes(image),
        check=True,
    )


def full_size_kickstart(kickstart: Path, folder: Path) -> Path:
    """The image for a 512K ROM space: a 256K ROM such as 1.3 appears twice."""
    rom = kickstart.read_bytes()
    if len(rom) != 256 * 1024:
        return kickstart
    doubled = folder / "kickstart-512k.rom"
    doubled.write_bytes(rom * 2)
    return doubled


def run_one(path: Path, args: argparse.Namespace) -> dict[str, object]:
    script = parse(path)
    row: dict[str, object] = {
        "script": str(path.relative_to(args.suite)),
        "scheme": script.scheme,
        "model": model_for(script, args.ecs_model) or "",
        "cpu": script.cpu,
    }
    golden_path = path.with_suffix(".raw")
    disks = sorted(path.parent.glob("*.adf"))
    if script.unsupported:
        return row | {
            "status": "SKIP",
            "note": "; ".join(sorted(set(script.unsupported))),
        }
    if not row["model"]:
        return row | {"status": "SKIP", "note": "no scheme"}
    if not golden_path.exists():
        return row | {"status": "SKIP", "note": "no golden"}
    if len(disks) != 1:
        return row | {"status": "SKIP", "note": f"{len(disks)} disks"}
    frames = round((script.seconds or 9) * (60 if script.ntsc else 50))
    with tempfile.TemporaryDirectory() as tmp:
        png = Path(tmp) / "frame.png"
        kickstart = Path(args.kickstart)
        if row["model"] == "a1200":
            kickstart = full_size_kickstart(kickstart, Path(tmp))
        command = [
            args.binary,
            "--model",
            str(row["model"]),
            "--kickstart",
            str(kickstart),
            "--disk",
            str(disks[0]),
            "--empty-ports",
            "--frames",
            str(frames),
            "--screenshot",
            str(png),
        ]
        if script.cpu:
            command += ["--cpu", script.cpu]
        try:
            done = subprocess.run(
                command, check=False, capture_output=True, timeout=600
            )
        except subprocess.TimeoutExpired:
            return row | {"status": "ERROR", "note": "timeout"}
        if done.returncode != 0 or not png.exists():
            return row | {
                "status": "ERROR",
                "note": done.stderr.decode(errors="replace").strip()[-200:],
            }
        frame = compare.frame_from_rgb(to_rgb(png))
    golden = golden_path.read_bytes()
    result = compare.compare(frame, golden, script.cutout)
    row |= {
        "status": "PASS" if result.differing == 0 else "FAIL",
        "palette": result.palette,
        "differing": result.differing,
        "compared": result.compared,
    }
    if result.differing:
        name = str(path.relative_to(args.suite).with_suffix("")).replace("/", "__")
        write_difference(
            golden, frame, result, args.out / "differences" / f"{name}.png"
        )
    return row


def main() -> int:
    parser = argparse.ArgumentParser(
        description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter
    )
    parser.add_argument("--suite", type=Path, required=True)
    parser.add_argument("--binary", required=True)
    parser.add_argument("--kickstart", required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--jobs", type=int, default=max(1, (os.cpu_count() or 2) - 2))
    parser.add_argument(
        "--filter", default="", help="only scripts whose path contains this"
    )
    parser.add_argument(
        "--list", type=Path, help="file of suite-relative script paths to run"
    )
    parser.add_argument(
        "--ecs-model", default="a2000", help="stand-in for vAmiga's A500_ECS_1MB"
    )
    args = parser.parse_args()
    args.suite = args.suite.resolve()
    scripts = sorted(p for p in args.suite.rglob("*.retrosh") if args.filter in str(p))
    if args.list:
        wanted = set(args.list.read_text().split())
        scripts = [p for p in scripts if str(p.relative_to(args.suite)) in wanted]
    if not scripts:
        print("no scripts matched", file=sys.stderr)
        return 1
    args.out.mkdir(parents=True, exist_ok=True)
    rows = []
    with concurrent.futures.ThreadPoolExecutor(args.jobs) as pool:
        futures = {pool.submit(run_one, path, args): path for path in scripts}
        for n, future in enumerate(concurrent.futures.as_completed(futures), 1):
            try:
                rows.append(future.result())
            except Exception as error:  # noqa: BLE001 -- one script's crash must not stop the run
                path = futures[future]
                rows.append(
                    {
                        "script": str(path.relative_to(args.suite)),
                        "status": "ERROR",
                        "note": repr(error)[:200],
                    }
                )
            if n % 100 == 0:
                print(f"{n}/{len(scripts)}", file=sys.stderr)
    rows.sort(key=lambda row: str(row["script"]))
    with open(args.out / "results.csv", "w", newline="") as handle:
        writer = csv.DictWriter(handle, fieldnames=FIELDS)
        writer.writeheader()
        writer.writerows({key: row.get(key, "") for key in FIELDS} for row in rows)
    counts: dict[str, int] = {}
    for row in rows:
        counts[str(row["status"])] = counts.get(str(row["status"]), 0) + 1
    print(" ".join(f"{status}={count}" for status, count in sorted(counts.items())))
    return 0


if __name__ == "__main__":
    sys.exit(main())
