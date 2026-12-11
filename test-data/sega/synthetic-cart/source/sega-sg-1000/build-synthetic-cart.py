#!/usr/bin/env python3
"""Build synthetic, fully-free Sega cartridges that prove a machine boots.

The SG-1000 declares no firmware: a cartridge
is all it needs to run. So "does it boot" can be verified with no
commercial ROM anywhere — but only if a cartridge exists that the project
is free to ship. This builds one.

Follows the precedent of the synthetic C64 KERNAL in
`test-data/commodore/c64/synthetic-kernal/`: generated here, explained in
the README beside it, and containing no code from any commercial image.

## What the cartridge proves

It is deliberately the smallest program that cannot pass by accident. On
reset the Z80 fetches from `$0000`, and the program:

1. disables interrupts,
2. writes fixed-palette backdrop index 15 to VDP register 7,
3. enables the display via register 1 and selects graphics I via register 0,
4. halts.

A test then asserts the framebuffer is filled with white. The power-on
backdrop index is 0, which is transparent, so white cannot appear unless the
cartridge actually executed: reset vector fetched, instructions run, I/O
ports decoded, VDP registers written, frame emitted. A machine that hangs,
never fetches, or ignores its ports does not produce it.
"""

from __future__ import annotations

import argparse
import sys
from pathlib import Path

# 32 KB is the smallest size the Sega mapper is happy to page.
CART_SIZE = 32 * 1024

# The SG-1000's TMS9918 has no CRAM at all: the backdrop is an index into a
# palette fixed in silicon, taken from the low nibble of register 7. Entry
# 15 is white, and entry 0 — the power-on value — is transparent, so the
# two cannot be confused.
SG_BACKDROP_INDEX = 0x0F
SG_EXPECTED_ARGB = 0xFFFFFFFF


def z80(*parts: bytes) -> bytes:
    return b"".join(parts)


def vdp_register(index: int, value: int) -> bytes:
    """Write `value` to VDP register `index` through the control port.

    The control port takes a data byte then a command byte; for a register
    write the command is `$80 | index`.
    """
    return z80(
        bytes([0x3E, value]),  # ld a, value
        bytes([0xD3, 0xBF]),  # out ($BF), a
        bytes([0x3E, 0x80 | index]),  # ld a, $80|index
        bytes([0xD3, 0xBF]),  # out ($BF), a
    )


def sg_1000_program() -> bytes:
    """The SG-1000's cartridge: shorter, because it has no palette to load.

    Same Z80, same VDP ports, no CRAM: a machine whose backdrop comes from
    a register cannot be proven by a cartridge that writes colour memory.
    """
    return z80(
        bytes([0xF3]),  # di
        vdp_register(7, SG_BACKDROP_INDEX),
        vdp_register(1, 0x40),  # display enable
        vdp_register(0, 0x00),  # graphics I
        bytes([0x18, 0xFE]),  # jr $
    )


def build(code: bytes) -> bytes:
    rom = bytearray(b"\xFF" * CART_SIZE)
    rom[0 : len(code)] = code
    return bytes(rom)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--out-dir", type=Path, default=Path(__file__).parent)
    parser.add_argument(
        "--check",
        action="store_true",
        help="rebuild and compare instead of writing",
    )
    args = parser.parse_args()

    images = (
        ("sg-1000.sg", sg_1000_program()),
    )
    drifted = []
    for name, code in images:
        path = args.out_dir / name
        image = build(code)
        if args.check:
            if (path.read_bytes() if path.exists() else b"") != image:
                drifted.append(name)
        else:
            path.write_bytes(image)
            print(f"wrote {path} ({CART_SIZE} bytes)")

    if drifted:
        print(f"cartridges have drifted: {', '.join(drifted)}", file=sys.stderr)
        print("Run `python3 build-synthetic-cart.py` and commit.", file=sys.stderr)
        return 1
    if args.check:
        print(f"cartridges are current ({len(images)})")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
