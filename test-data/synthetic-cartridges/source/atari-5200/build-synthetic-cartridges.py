#!/usr/bin/env python3
"""Build the cartridge that shows the Emu198x wordmark on the Atari 5200.

The Atari 5200 will not start without media. So the machine with the least to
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


def _cut(px, cell_w=8, cell_h=8, blank_role=PAPER):
    """Cuts a bitmap into cells, de-duplicated, cell 0 reserved blank.

    The cell is not always 8x8. ANTIC's four-colour text mode reads its font
    two bits per pixel, so a character is four pixels wide there — the same
    plate becomes twice as many cells.
    """
    blank = tuple(tuple(blank_role for _ in range(cell_w)) for _ in range(cell_h))
    tiles, index, layout = [blank], {blank: 0}, []
    rows, cols = len(px) // cell_h, len(px[0]) // cell_w
    for row in range(rows):
        for col in range(cols):
            cell = tuple(
                tuple(px[row * cell_h + y][col * cell_w + x] for x in range(cell_w))
                for y in range(cell_h)
            )
            if cell not in index:
                index[cell] = len(tiles)
                tiles.append(cell)
            layout.append(index[cell])
    return tiles, layout


# --------------------------------------------------------------------------
# Atari 5200
# --------------------------------------------------------------------------

# Measured against this workspace's own GTIA palette table, `$A5` is #11506f
# against Emu198x's #0d4a7d — the closest any machine here gets to carrying
# the identity colour outright, and it is also the nearest blue, so the two
# criteria agree for once. It is an odd luminance, which GTIA has and the
# TIA-style 128-entry tables do not.
A5200_PAPER, A5200_FILL, A5200_INK = 0x0E, 0xA5, 0x00
A5200_COLOUR = {PAPER: 0, FILL: 1, INK: 2}  # COLBK, COLPF0, COLPF1

A5200_CELL_W = 4          # ANTIC mode 4 reads the font 2 bits per pixel
A5200_LINE_CELLS = 40     # normal playfield width
A5200_CART_BASE = 0x4000
A5200_CART_SIZE = 0x8000
A5200_CHARSET = 0x4400    # 1 KB aligned, as mode 4 requires
A5200_SCREEN = 0x4800
A5200_DLIST = 0x4900


def _a5200_encode(cell) -> list[int]:
    """One byte a row: four pixels, two bits each, high pixel first."""
    out = []
    for row in cell:
        byte = 0
        for i, role in enumerate(row):
            byte |= A5200_COLOUR[role] << (6 - i * 2)
        out.append(byte)
    return out


def a5200_art_source() -> str:
    px = plate_bitmap()
    glyphs, layout = _cut(px, cell_w=A5200_CELL_W)
    if len(glyphs) > 128:
        raise SystemExit(f"mode 4 holds 128 glyphs; the plate needs {len(glyphs)}")

    plate_cells = len(px[0]) // A5200_CELL_W
    left = (A5200_LINE_CELLS - plate_cells) // 2
    rows = len(px) // 8

    out = [
        "",
        f"PAPER_COLOUR = ${A5200_PAPER:02X}",
        f"FILL_COLOUR = ${A5200_FILL:02X}",
        f"INK_COLOUR = ${A5200_INK:02X}",
        "",
        f"* = ${A5200_CHARSET:04X}",
        f"; {len(glyphs)} glyphs of a 128-glyph font; glyph 0 is reserved paper,",
        "; because screen memory is filled with it.",
        "charset:",
    ]
    for i, cell in enumerate(glyphs):
        out.append(f"    ; glyph {i}")
        out.append("    !byte " + ", ".join(f"${b:02X}" for b in _a5200_encode(cell)))
    out += ["", f"* = ${A5200_SCREEN:04X}", "screen:"]
    for r in range(rows):
        cells = layout[r * plate_cells : (r + 1) * plate_cells]
        line = [0] * left + list(cells) + [0] * (A5200_LINE_CELLS - left - plate_cells)
        out.append("    !byte " + ", ".join(str(v) for v in line))

    # Ten blank instructions put the plate's 24 scanlines near the middle of
    # the 192 a set shows, then one LMS and two plain mode-4 rows, then a jump
    # that waits for vertical blank and starts the list again.
    out += [
        "",
        f"* = ${A5200_DLIST:04X}",
        "dlist:",
        "    !byte " + ", ".join(["$70"] * 10),
        "    !byte $44",
        "    !word screen",
        "    !byte $04, $04",
        "    !byte $41",
        "    !word dlist",
    ]
    return "\n".join(out) + "\n"


def atari_5200() -> bytes:
    """A 32 KB cartridge image spanning $4000-$BFFF.

    The start address at $BFFE is the whole handover protocol: the BIOS jumps
    through it, so a cartridge without one is a cartridge that never runs.
    """
    program = (HERE / "atari-5200-plate.s").read_text()
    combined = HERE / "atari-5200-plate.combined.s"
    combined.write_text(program + a5200_art_source())
    try:
        code = assemble(combined, "acme")
    finally:
        combined.unlink(missing_ok=True)

    cart = bytearray(b"\xFF" * A5200_CART_SIZE)
    cart[: len(code)] = code
    start = A5200_CART_BASE
    cart[0x7FFE] = start & 0xFF
    cart[0x7FFF] = start >> 8
    return bytes(cart)


CARTRIDGES = {
    "atari-5200-logo.bin": atari_5200,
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
