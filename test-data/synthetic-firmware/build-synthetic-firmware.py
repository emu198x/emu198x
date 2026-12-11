#!/usr/bin/env python3
"""Build the Amiga's synthetic Kickstart images.

The other synthetic firmware images are built and checked in the family
repository for each machine; `scripts/family-images.py` keeps pinned copies of
the ones this repository reads. The Amiga has no family repository yet, so its
two images are built here. They contain no code from any manufacturer's
firmware.

`commodore-amiga-kickstart.rom` floods the display with `COLOR00`;
`commodore-amiga-kickstart-control.rom` has the same socket and spins at once,
so it renders black. Together they make the expected colour evidence rather
than a value someone liked the look of.

`--check` rebuilds both in memory and compares them with the committed files
instead of writing.
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

HERE = Path(__file__).parent


def amiga_kickstart() -> bytes:
    """Amiga Kickstart socket, 512 KiB at $F80000.

    The 68000 takes its initial stack pointer from the first longword and
    its entry point from the second; at reset OVL maps the ROM at $0 so
    both are read from here. The first longword is the 512 KiB Kickstart
    identifier a real ROM carries, which is why it is not a plausible stack
    pointer -- the firmware sets its own stack before that matters.

    With DMA off there are no bitplanes, so the display is `COLOR00` at
    `$DFF180` from edge to edge.
    """
    rom = bytearray(b"\xFF" * 0x8_0000)
    rom[0:4] = bytes([0x11, 0x14, 0x4E, 0xF9])      # 512 KiB Kickstart id
    rom[4:8] = bytes([0x00, 0xF8, 0x00, 0x08])      # entry -> $F80008
    rom[8:18] = bytes([
        0x33, 0xFC, 0x0F, 0x00, 0x00, 0xDF, 0xF1, 0x80,   # move.w #$0F00,$DFF180
        0x60, 0xFE,                                        # bra.s *
    ])
    return bytes(rom)


def amiga_kickstart_control() -> bytes:
    rom = bytearray(b"\xFF" * 0x8_0000)
    rom[0:4] = bytes([0x11, 0x14, 0x4E, 0xF9])
    rom[4:8] = bytes([0x00, 0xF8, 0x00, 0x08])
    rom[8:10] = bytes([0x60, 0xFE])             # bra.s *
    return bytes(rom)


# name -> builder.
IMAGES = {
    "commodore-amiga-kickstart.rom": amiga_kickstart,
    "commodore-amiga-kickstart-control.rom": amiga_kickstart_control,
}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--check",
        action="store_true",
        help="rebuild and compare instead of writing",
    )
    parser.add_argument("--out-dir", type=Path, default=HERE)
    args = parser.parse_args()

    drifted = []
    for name, builder in sorted(IMAGES.items()):
        path = args.out_dir / name
        image = builder()
        if args.check:
            current = path.read_bytes() if path.exists() else b""
            if current != image:
                drifted.append(name)
        else:
            path.write_bytes(image)
            print(f"wrote {path} ({len(image)} bytes)")

    if drifted:
        print(f"firmware images have drifted: {', '.join(drifted)}", file=sys.stderr)
        print("Run `python3 build-synthetic-firmware.py` and commit.", file=sys.stderr)
        return 1
    if args.check:
        print(f"firmware images are current ({len(IMAGES)})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
