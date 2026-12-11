#!/usr/bin/env python3
"""Build the cartridge that shows the Emu198x wordmark on the NES.

The NES will not start without media. So the machine with the least to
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
# NES
# --------------------------------------------------------------------------

# The NES has a palette, so the filled cell carries a colour rather than a
# tone. Emu198x is #0d4a7d, which the hardware does not have.
#
# `$01` (#002a88) is the choice, and not the one a nearest-colour search
# gives. Measured against this core's own palette table, the closest entry is
# `$0C` (#00404d) — but that is a dark teal, and teal at hue 205 is Isa198x's
# colour in the family palette. An identity mark rendered in a sibling's hue
# is worse than one a few degrees off its own, because the whole point of the
# colour axis is telling the siblings apart.
#
# So the rule here is nearest *blue*, not nearest colour. White lettering
# clears it comfortably.
NES_PALETTE = (0x30, 0x01, 0x0F, 0x0F)  # paper, fill, ink, unused
NES_COLOUR = {PAPER: 0, FILL: 1, INK: 2}

NES_NAMETABLE_W, NES_NAMETABLE_H = 32, 30


def _nes_encode(cell) -> bytes:
    """NES 2bpp is planar: eight bytes of low bits, then eight of high."""
    low, high = bytearray(), bytearray()
    for row in cell:
        lo = hi = 0
        for bit, role in enumerate(row):
            value = NES_COLOUR[role]
            if value & 1:
                lo |= 0x80 >> bit
            if value & 2:
                hi |= 0x80 >> bit
        low.append(lo)
        high.append(hi)
    return bytes(low + high)


def _cut(px, cell_w=8, cell_h=8, blank_role=PAPER):
    """Cuts a bitmap into cells, de-duplicated, cell 0 reserved blank.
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


def nes_art_source() -> tuple[str, bytes]:
    """Returns the assembly the program expects, and the 8 KB CHR bank."""
    px = plate_bitmap()
    tiles, layout = _cut(px)

    col = (NES_NAMETABLE_W - PLATE_W) // 2
    row = (NES_NAMETABLE_H - PLATE_H) // 2
    out = [
        "",
        f"PLATE_W = {PLATE_W}",
        f"PLATE_BASE = NAMETABLE + {row} * 32 + {col}",
        "",
        # This assembler links a fixed NROM layout with no RODATA area, so
        # read-only data rides in CODE — which on NROM is the same ROM anyway.
        ".segment \"CODE\"",
        "palette:",
        "    .byte " + ", ".join(f"${v:02X}" for v in NES_PALETTE),
    ]
    for r in range(PLATE_H):
        cells = layout[r * PLATE_W : (r + 1) * PLATE_W]
        out.append(f"PlateRow{r}:")
        out.append("    .byte " + ", ".join(str(v) for v in cells))

    chr_bank = bytearray()
    for cell in tiles:
        chr_bank += _nes_encode(cell)
    chr_bank += b"\x00" * (8192 - len(chr_bank))
    return "\n".join(out) + "\n", bytes(chr_bank)


def nes() -> bytes:
    """An NROM cartridge: 16-byte header, 32 KB PRG, 8 KB CHR.

    asm198x's ca65 dialect links the whole iNES image, so the CHR bank goes
    in through a `CHARS` segment rather than being appended here — the
    assembler owns the layout, and a builder that appended bytes would be
    guessing at it.
    """
    source, chr_bank = nes_art_source()
    chars = "\n.segment \"CHARS\"\n" + "\n".join(
        "    .byte " + ", ".join(f"${b:02X}" for b in chr_bank[i : i + 16])
        for i in range(0, len(chr_bank), 16)
    )
    program = (HERE / "nintendo-nes-plate.s").read_text()
    combined = HERE / "nintendo-nes-plate.combined.s"
    combined.write_text(program + source + chars + "\n")
    try:
        return assemble(combined, "ca65")
    finally:
        combined.unlink(missing_ok=True)


CARTRIDGES = {
    "nintendo-nes-logo.nes": nes,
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
