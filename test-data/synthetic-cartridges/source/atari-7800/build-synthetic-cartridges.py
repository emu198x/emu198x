#!/usr/bin/env python3
"""Build the cartridge that shows the Emu198x wordmark on the Atari 7800.

The Atari 7800 will not start without media. So the machine with the least to
prove in public CI is exactly the one with no way to prove it.

This cartridge closes that. It is ours from source, so it carries no
provenance question and can sit in the repository — and it draws through the
real video path rather than poking a framebuffer, so a pass says the CPU ran,
the video chip took its programming, and a frame reached the screen.

The wordmark is set in the machine's own tiles rather than converted from
artwork. That keeps the cartridge small and idiomatic, and it means a logo
redesign does not invalidate it.

Assembly uses this project's own assembler. Run with no arguments to write
the image; `--check` rebuilds and compares instead, for CI.
"""

from __future__ import annotations

import argparse
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent


def assemble(source: Path, dialect: str) -> bytes:
    """Assembles one source with asm198x and returns the raw bytes."""
    out = source.with_suffix(".tmp.bin")
    try:
        subprocess.run(
            ["asm198x", "asm", "--dialect", dialect, str(source), "-o", str(out)],
            check=True,
            capture_output=True,
            text=True,
        )
        return out.read_bytes()
    finally:
        out.unlink(missing_ok=True)


# --------------------------------------------------------------------------
# The mark
# --------------------------------------------------------------------------
#
# `198x/decisions/family-visual-identity.md` makes the family mark a divider
# plate: two cells with a full-height rule between them, the prefix cell
# filled and the `198x` cell never varying, framed in a constant house brown.
# The **filled** rendering is the one for "where the plate must hold on its
# own", which a boot screen is.
#
# The plate is drawn here as a bitmap and cut into tiles, rather than set as
# text in a tile font. Keeping the picture in the builder and the program in
# the assembly means the artwork can be redrawn without anyone editing Z80 —
# and it means the mark is the mark, not a typographic approximation of it.
#
# The one honest departure is colour. The prefix cell should carry Emu198x's
# `#0d4a7d`; four greys cannot hold it, so it takes the darker mid tone and
# the cell still reads as filled. The colour axis is not faked in a palette
# that cannot carry it.

FONT = {
    "E": ["#####", "#....", "#....", "####.", "#....", "#....", "#####"],
    "M": ["#...#", "##.##", "#.#.#", "#...#", "#...#", "#...#", "#...#"],
    "U": ["#...#", "#...#", "#...#", "#...#", "#...#", "#...#", ".###."],
    "1": ["..#..", ".##..", "..#..", "..#..", "..#..", "..#..", ".###."],
    "9": [".###.", "#...#", "#...#", ".####", "....#", "#...#", ".###."],
    "8": [".###.", "#...#", "#...#", ".###.", "#...#", "#...#", ".###."],
    "x": [".....", ".....", "#...#", ".#.#.", "..#..", ".#.#.", "#...#"],
}

# The plate's three roles. Each machine maps them onto its own colour
# indices, so the drawing code never knows what hardware it is for.
PAPER, FILL, INK = 0, 1, 2

SCALE = 2
PLATE_W, PLATE_H = 16, 3  # tiles
DIVIDER_X = 52  # pixels from the plate's left edge


def _text_width(text: str) -> int:
    return sum(len(FONT[c][0]) + 1 for c in text) * SCALE - SCALE


def _draw(px, text, x, y, colour) -> None:
    for ch in text:
        glyph = FONT[ch]
        for row, bits in enumerate(glyph):
            for col, cell in enumerate(bits):
                if cell != "#":
                    continue
                for dy in range(SCALE):
                    for dx in range(SCALE):
                        px[y + row * SCALE + dy][x + col * SCALE + dx] = colour
        x += (len(glyph[0]) + 1) * SCALE


def plate_bitmap(prefix: str = "EMU") -> list[list[int]]:
    """Draws the filled plate as a grid of Game Boy colour indices."""
    width, height = PLATE_W * 8, PLATE_H * 8
    px = [[PAPER] * width for _ in range(height)]

    for x in range(width):
        px[0][x] = px[height - 1][x] = INK
    for y in range(height):
        px[y][0] = px[y][width - 1] = INK
        px[y][DIVIDER_X] = INK
    for y in range(1, height - 1):
        for x in range(1, DIVIDER_X):
            px[y][x] = FILL

    top = (height - 7 * SCALE) // 2
    _draw(px, prefix, 1 + (DIVIDER_X - 1 - _text_width(prefix)) // 2, top, PAPER)
    _draw(
        px,
        "198x",
        DIVIDER_X + 1 + (width - 2 - DIVIDER_X - _text_width("198x")) // 2,
        top,
        INK,
    )
    return px


# --------------------------------------------------------------------------
# Atari 7800
# --------------------------------------------------------------------------

# MARIA shares the GTIA colour encoding. Against this workspace's MARIA
# palette table `$A2` is #1c4c78, the nearest blue to #0d4a7d.
A7800_PAPER, A7800_FILL, A7800_INK = 0x0E, 0xA2, 0x00
A7800_COLOUR = {PAPER: 0, FILL: 1, INK: 2}  # transparent, P0C1, P0C2

A7800_CART_BASE = 0x4000
A7800_CART_SIZE = 0xC000          # $4000-$FFFF
A7800_DLL = 0x4100
A7800_EMPTY_DL = 0x4200
A7800_DLS = 0x4300
A7800_GFX = 0x4400
A7800_PIXELS_PER_BYTE = 4         # 160A: two bits a pixel
A7800_SCREEN_PX = 320             # hpos is in framebuffer pixels
A7800_LINES = 240
A7800_BLANK_ZONE = 16             # scanlines per blank zone


def _a7800_encode(row) -> list[int]:
    """160A packs four pixels a byte, high pixel first."""
    out = []
    for i in range(0, len(row), A7800_PIXELS_PER_BYTE):
        byte = 0
        for j, role in enumerate(row[i : i + A7800_PIXELS_PER_BYTE]):
            byte |= A7800_COLOUR[role] << (6 - j * 2)
        out.append(byte)
    return out


def a7800_art_source() -> str:
    px = plate_bitmap()
    height, width = len(px), len(px[0])
    row_bytes = width // A7800_PIXELS_PER_BYTE

    # A four-byte DL header cannot express a 32-byte width — the field is a
    # five-bit two's complement and 32 encodes as zero, which is the marker for
    # the five-byte form. So each row is two entries.
    per_entry = row_bytes // 2
    width_field = (32 - per_entry) & 0x1F
    # Each source pixel is two framebuffer pixels in 160A.
    left = (A7800_SCREEN_PX - width * 2) // 2
    second = left + per_entry * A7800_PIXELS_PER_BYTE * 2

    out = [
        "",
        f"PAPER_COLOUR = ${A7800_PAPER:02X}",
        f"FILL_COLOUR = ${A7800_FILL:02X}",
        f"INK_COLOUR = ${A7800_INK:02X}",
        "",
        # Emitted in ascending address order: this assembler will not move the
        # origin backwards, and the DLL has to come first because it sits
        # lowest. Its forward references to the per-line lists resolve on the
        # second pass.
        f"* = ${A7800_DLL:04X}",
        "; Zone header: DLI(7) H16(6) H8(5) then a four-bit OFFSET that is both",
        "; the per-line address offset and, plus one, the zone height.",
        "dll:",
    ]
    blank = f"    !byte ${A7800_BLANK_ZONE - 1:02X}, >emptydl, <emptydl"
    blank_zones = (A7800_LINES - height) // 2 // A7800_BLANK_ZONE
    out += [blank] * blank_zones
    for line in range(height):
        out.append(f"    !byte $00, >dl{line}, <dl{line}")
    out += [blank] * blank_zones

    out += [
        "",
        f"* = ${A7800_EMPTY_DL:04X}",
        "; A display list holding only its end marker: MARIA stops when the",
        "; palette/width byte has bits 0-4 and 6 clear.",
        "emptydl:",
        "    !byte $00, $00",
        "",
        f"* = ${A7800_DLS:04X}",
        "; One display list per scanline.",
        "dls:",
    ]
    for line in range(height):
        addr = A7800_GFX + line * row_bytes
        out += [
            f"dl{line}:",
            f"    !byte ${addr & 0xFF:02X}, ${width_field:02X}, ${addr >> 8:02X}, ${left:02X}",
            f"    !byte ${(addr + per_entry) & 0xFF:02X}, ${width_field:02X},"
            f" ${(addr + per_entry) >> 8:02X}, ${second:02X}",
            "    !byte $00, $00",
        ]

    out += [
        "",
        f"* = ${A7800_GFX:04X}",
        f"; {height} rows of {row_bytes} bytes, contiguous — see the note on zones.",
        "gfx:",
    ]
    for row in px:
        out.append("    !byte " + ", ".join(f"${b:02X}" for b in _a7800_encode(row)))
    return "\n".join(out) + "\n"


def atari_7800() -> bytes:
    """A 48 KB cartridge image spanning $4000-$FFFF."""
    program = (HERE / "atari-7800-plate.s").read_text()
    combined = HERE / "atari-7800-plate.combined.s"
    combined.write_text(program + a7800_art_source())
    try:
        code = assemble(combined, "acme")
    finally:
        combined.unlink(missing_ok=True)

    cart = bytearray(b"\xFF" * A7800_CART_SIZE)
    cart[: len(code)] = code
    for i, byte in enumerate((A7800_CART_BASE & 0xFF, A7800_CART_BASE >> 8)):
        cart[0xBFFC + i] = byte          # reset vector at $FFFC
    return bytes(cart)


CARTRIDGES = {
    "atari-7800-logo.bin": atari_7800,
}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--check",
        action="store_true",
        help="rebuild and compare instead of writing",
    )
    args = parser.parse_args()

    drifted = []
    for name, build in CARTRIDGES.items():
        path = HERE / name
        image = build()
        if args.check:
            current = path.read_bytes() if path.exists() else b""
            if current != image:
                drifted.append(name)
        else:
            path.write_bytes(image)
            print(f"wrote {path.name} ({len(image)} bytes)")

    if drifted:
        print(f"cartridges have drifted: {', '.join(drifted)}", file=sys.stderr)
        print("Run `python3 build-synthetic-cartridges.py` and commit.", file=sys.stderr)
        return 1
    if args.check:
        print(f"cartridges are current ({len(CARTRIDGES)})")
    return 0


if __name__ == "__main__":
    sys.exit(main())
