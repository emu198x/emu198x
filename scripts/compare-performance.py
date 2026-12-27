"""Check replay evidence before displaying wall-clock differences."""
import json
import sys
from pathlib import Path
from statistics import median

MODELS = ("spectrum-issue3-48k-pal", "bbc-model-b-pal", "nes-nrom-ntsc")


def require(condition, where):
    if not condition:
        raise ValueError(where)


def read(path):
    report = json.loads(Path(path).read_text())
    require(report["schema"] == 1 and report["warmup"] == 4, "unsupported schema")
    count = report["frames"] + report["warmup"]
    require(count > 4 and report["repetitions"] > 0, "empty run")
    runs = report["runs"]
    require([(r["model"], r["active"]) for r in runs] ==
            [(m, a) for a in (False, True) for m in MODELS], "unexpected workload set")
    for run in runs:
        name = run["model"]
        rows = run["checkpoints"]
        require(run["fixture"] and len(rows) == count, name + " incomplete replay")
        previous = 0
        for i, row in enumerate(rows, 1):
            where = f"{name} active={run['active']} frame {i}"
            require(row["frame"] == i and row["ticks"] > previous, where + " timing")
            previous = row["ticks"]
            require(all(row[k] for k in ("width", "height", "format", "native", "rgba",
                                         "samples", "audio", "channels", "rate")), where)
            require("painted" in row and "signal" in row, where)
            if name != MODELS[1]:
                require(row["signal"], where + " signal")
            if name != MODELS[2]:
                require(row["bus"]["events"] > 0 and row["bus"]["digest"], where + " bus")
            if i in (count // 2, count):
                require(row["state"], where + " state")
    return report


def compare(left, right):
    require(left["frames"] == right["frames"], "different replay lengths")
    lines = []
    for a, b in zip(left["runs"], right["runs"], strict=True):
        label = a["model"] + (" active" if a["active"] else " idle")
        require(a["fixture"] == b["fixture"], label + " fixture mismatch")
        for x, y in zip(a["checkpoints"], b["checkpoints"], strict=True):
            for key in sorted(x.keys() | y.keys()):
                require(key in x and key in y and x[key] == y[key],
                        f"{label} frame {x['frame']} {key}: {x.get(key)} vs {y.get(key)}")
        for layer in ("core", "runtime", "capture"):
            old, new = (r["cost"][layer]["ns_per_frame"] for r in (a, b))
            delta = 100 * (median(new) / median(old) - 1)
            lines.append(f"{label} {layer} median ns/frame {median(old)} -> "
                         f"{median(new)} ({delta:+.1f}%)")
    return lines


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit("usage: compare-performance.py BEFORE.json AFTER.json")
    try:
        print(*compare(read(sys.argv[1]), read(sys.argv[2])), sep="\n")
    except (KeyError, ValueError, TypeError, OSError, ZeroDivisionError) as error:
        sys.exit(f"Replay rejected: {error}")
