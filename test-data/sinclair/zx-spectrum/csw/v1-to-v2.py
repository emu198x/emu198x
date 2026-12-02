"""Wrap the v1 marker's sample runs in both CSW v2 encodings."""

import zlib
from pathlib import Path
from struct import pack


def convert(directory: Path) -> None:
    original = (directory / "marker.csw").read_bytes()
    if not original.startswith(b"Compressed Square Wave\x1a\x01\x01") or original[27] != 1:
        raise ValueError("expected a CSW 1.01 RLE source")

    rate = int.from_bytes(original[25:27], "little")
    polarity = original[28] & 1
    runs = original[32:]
    offset = count = 0
    while offset < len(runs):
        offset += 1 if runs[offset] else 5
        count += 1
    if offset != len(runs):
        raise ValueError("truncated CSW pulse")

    prefix = original[:23] + b"\x02\x00" + pack("<II", rate, count)
    for kind, name, payload in [
        (1, "marker-v2-rle.csw", runs),
        (2, "marker-v2-zrle.csw", zlib.compress(runs, level=9)),
    ]:
        header = prefix + pack("<BBB16s", kind, polarity, 0, b"198x replay")
        (directory / name).write_bytes(header + payload)


if __name__ == "__main__":
    convert(Path(__file__).resolve().parent)
