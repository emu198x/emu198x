#!/usr/bin/env python3
"""Build the Emu198x test cards, for machines that show nothing without media.

With no arguments, writes every image. `--check` builds again and compares
instead, for CI. `--compare CARD CAPTURE.png` checks a screenshot from an
emulator against the drawing, pixel by pixel. README.md explains the card.

Needs asm198x on the path (or in $ASM198X), and only the standard library.
"""

from __future__ import annotations

import argparse
import colorsys
import hashlib
import io
import math
import os
import struct
import subprocess
import sys
import tempfile
import zipfile
import zlib
from collections.abc import Callable, Iterable
from pathlib import Path

from card import HERE, Bar, Card, Grey, Role, wordmark

ASM198X = os.environ.get("ASM198X", "asm198x")


def assemble(source: str, files: dict[str, bytes | str], *options: str) -> bytes:
    """Assemble a program from this folder beside the data it includes."""
    with tempfile.TemporaryDirectory() as folder:
        here = Path(folder)
        (here / source).write_text((HERE / source).read_text())
        for name, data in files.items():
            (here / name).write_bytes(data.encode() if isinstance(data, str) else data)
        done = subprocess.run(
            [ASM198X, "asm", *options, source, "-o", "out.bin"],
            cwd=here,
            capture_output=True,
            text=True,
            check=False,
        )
        if done.returncode:
            raise SystemExit(f"{source}: {done.stdout}{done.stderr}")
        return (here / "out.bin").read_bytes()


# --------------------------------------------------------------------------
# Tiles
# --------------------------------------------------------------------------

Indices = list[list[int]]


def cells(
    pixels: list[list[Role]], size: int = 8
) -> Iterable[tuple[int, int, list[list[Role]]]]:
    """Every tile of the picture, with its column and row, left to right."""
    for y in range(0, len(pixels), size):
        for x in range(0, len(pixels[0]), size):
            yield (
                x // size,
                y // size,
                [row[x : x + size] for row in pixels[y : y + size]],
            )


class Tiles:
    """Distinct tiles in the order they were first used."""

    def __init__(self, encode: Callable[[Indices], bytes], limit: int):
        self.encode, self.limit = encode, limit
        self.numbers: dict[bytes, int] = {}

    def number(self, tile: Indices) -> int:
        return self.numbers.setdefault(self.encode(tile), len(self.numbers))

    def data(self) -> bytes:
        if len(self.numbers) > self.limit:
            raise SystemExit(
                f"{len(self.numbers)} tiles; there is room for {self.limit}"
            )
        return b"".join(self.numbers)


def planes(row: list[int], plane: int) -> int:
    return sum((pixel >> plane & 1) << (7 - x) for x, pixel in enumerate(row))


# --------------------------------------------------------------------------
# The colour chart
# --------------------------------------------------------------------------


def hue_chart(columns: int, rows: int) -> Callable[[Bar], tuple[float, float, float]]:
    """Hues across, dark at the top, full in the middle, pale by the wordmark."""

    def colour(bar: Bar) -> tuple[float, float, float]:
        depth = (bar.row + 1) / (rows + 0.5)
        value, saturation = min(1, depth * 1.6), min(1, (1 - depth) * 2.4)
        return colorsys.hsv_to_rgb(bar.column / columns, saturation, value)

    return colour


def levels(rgb: Iterable[float], top: int) -> list[int]:
    return [round(channel * top) for channel in rgb]


# --------------------------------------------------------------------------
# Master System and Game Gear
# --------------------------------------------------------------------------

COMMON = ["black", "hatch", "grid", "white", "emu", "198x"]


def mode_4_tile(tile: Indices) -> bytes:
    return bytes(planes(row, plane) for row in tile for plane in range(4))


def mode_4(
    card: Card,
    name: str,
    colour: Callable[[Role], bytes],
    at: tuple[int, int] = (0, 0),
) -> bytes:
    """`at` is where the card's corner falls in the 32 x 24 tile screen."""
    pixels = card.draw(name)
    size = len(colour("black"))
    greys_in_chart = card.greys > 4

    def index(role: Role) -> int:
        match role:
            case Bar(column, _):
                return 8 + column
            case Grey(0):
                return 0
            case Grey(step) if greys_in_chart:
                return 8 + step
            case Grey(3):
                return 3
            case Grey(step):
                return 5 + step
            case _:
                return COMMON.index(role)

    tiles = Tiles(mode_4_tile, 448)
    blank = tiles.number([[0] * 8] * 8)
    screen = [blank] * (32 * 28)
    for x, y, cell in cells(pixels):
        number = tiles.number([[index(role) for role in row] for row in cell])
        palette = (y - 1) % 2 if 1 <= y <= card.chart_rows else 0
        screen[(y + at[1]) * 32 + x + at[0]] = number | palette << 11

    common = [colour(role) for role in COMMON]
    common += (
        [bytes(size)] * 2 if greys_in_chart else [colour(Grey(1)), colour(Grey(2))]
    )
    colours = b"".join(common) + bytes(8 * size)

    # Row N is drawn from palette N % 2. Fill it while the row above is drawn.
    line = at[1] * 8
    schedule = b""
    for row in range(card.chart_rows):
        when = 200 if row == 0 else line + row * 8 + 1
        data = b"".join(colour(Bar(column, row)) for column in range(8))
        schedule += bytes([when, (row % 2 * 16 + 8) * size, len(data)]) + data
    if greys_in_chart:
        data = b"".join(colour(Grey(step)) for step in range(8))
        schedule += bytes([line + card.band_top + 1, 8 * size, len(data)]) + data

    files = {
        "colours.bin": colours * 2,
        "schedule.bin": schedule + b"\xff",
        "map.bin": struct.pack("<896H", *screen),
        "tiles.bin": tiles.data(),
    }
    equates = [
        option
        for label, data in (
            ("TILE_BYTES", "tiles.bin"),
            ("COLOUR_BYTES", "colours.bin"),
        )
        for option in ("--equ", f"{label}={len(files[data])}")
    ]
    program = assemble("sega-8bit.asm", files, "--dialect", "pasmonext", *equates)
    if len(program) > 0x7FF0:
        raise SystemExit(f"the {name} program is {len(program)} bytes")
    return program.ljust(0x8000, b"\xff")


MASTER_SYSTEM = Card(256, 192, 8 / 7, mark=160, band=48, columns=8, greys=4)
GAME_GEAR = Card(160, 144, 6 / 5, mark=128, band=48, columns=8, greys=8)


def master_system_chart() -> list[list[int]]:
    """All 64 colours: eight columns by hue, the darkest at the top of each.

    The circle hides the corners, which leaves 52 of them in view.
    """

    def rgb(value: int) -> tuple[float, ...]:
        return tuple((value >> shift & 3) / 3 for shift in (0, 2, 4))

    def light(value: int) -> float:
        return sum(a * b for a, b in zip(rgb(value), (0.3, 0.59, 0.11), strict=True))

    def hue(value: int) -> tuple[float, float]:
        hsv = colorsys.rgb_to_hsv(*rgb(value))
        return (2.0 if hsv[1] == 0 else hsv[0], light(value))

    order = sorted(range(64), key=hue)
    return [sorted(order[at : at + 8], key=light) for at in range(0, 64, 8)]


def master_system() -> bytes:
    chart = master_system_chart()
    named = {
        "black": 0x00,
        "hatch": 0x10,
        "grid": 0x25,
        "white": 0x3F,
        "emu": 0x38,
        "198x": 0x0B,
    }

    def colour(role: Role) -> bytes:
        match role:
            case Bar(column, row):
                return bytes([chart[column][row]])
            case Grey(step):
                return bytes([step * 0x15])
            case _:
                return bytes([named[role]])

    image = bytearray(mode_4(MASTER_SYSTEM, "MASTER SYSTEM / MARK III", colour))
    # The header the export machines' own ROM looks for.
    image[0x7FF0:0x7FFA] = b"TMR SEGA\0\0"
    image[0x7FFF] = 0x4C
    struct.pack_into("<H", image, 0x7FFA, sum(image[:0x7FF0]) & 0xFFFF)
    return bytes(image)


def game_gear() -> bytes:
    chart = hue_chart(8, GAME_GEAR.chart_rows)
    named = {
        "black": (0, 0, 0), "hatch": (0, 0, 5), "grid": (5, 5, 11),
        "white": (15, 15, 15), "emu": (1, 11, 14), "198x": (15, 12, 0),
    }  # fmt: skip

    def colour(role: Role) -> bytes:
        match role:
            case Bar():
                red, green, blue = levels(chart(role), 15)
            case Grey(step):
                red = green = blue = round(step * 15 / 7)
            case _:
                red, green, blue = named[role]
        return bytes([green << 4 | red, blue])

    return mode_4(GAME_GEAR, "GAME GEAR", colour, at=(6, 3))


# --------------------------------------------------------------------------
# TMS9918: SG-1000 and Sord M5
# --------------------------------------------------------------------------

TMS9918 = Card(
    256,
    192,
    8 / 7,
    mark=160,
    band=48,
    columns=10,
    greys=3,
    row_height=32,
    column_width=16,
)
# The chip's colours, by hue: greens, cyan and blues, reds, yellows, magenta.
TMS_CHART = [[12, 2, 7, 4, 5, 13, 6, 8, 10, 14], [12, 3, 7, 5, 4, 13, 8, 9, 11, 15]]
TMS_NAMED = {"black": 1, "hatch": 1, "grid": 4, "white": 15, "emu": 7, "198x": 11}


def tms_index(role: Role) -> int:
    match role:
        case Bar(column, row):
            return TMS_CHART[row][column]
        case Grey(step):
            return (1, 14, 15)[step]
        case _:
            return TMS_NAMED[role]


def two_colours(row: list[Role]) -> tuple[int, int]:
    """Eight pixels hold two colours. Where three meet, the outline of the
    circle is one of them and takes the place of the rarer of the others.
    """
    wanted = [tms_index(role) for role in row]
    white = TMS_NAMED["white"]
    if len(set(wanted)) <= 2:
        first, second = (*sorted(set(wanted)), wanted[0])[:2]
    else:
        first, second = white, max(sorted(set(wanted) - {white}), key=wanted.count)
    pattern = sum((colour != second) << (7 - x) for x, colour in enumerate(wanted))
    return pattern, first << 4 | second


def tms9918(
    name: str, origin: int, stack: int, ports: tuple[int, int], header: str
) -> bytes:
    patterns, colours = bytearray(), bytearray()
    for _, _, cell in cells(TMS9918.draw(name)):
        for row in cell:
            pattern, pair = two_colours(row)
            patterns.append(pattern)
            colours.append(pair)
    equates = {
        "ORIGIN": origin,
        "RAM_END": stack,
        "VDP_DATA": ports[0],
        "VDP_CONTROL": ports[1],
    }
    return assemble(
        "tms9918.asm",
        {"patterns.bin": bytes(patterns), "colours.bin": bytes(colours), "header.inc": header},
        "--dialect", "pasmonext",
        *(option for label, value in equates.items() for option in ("--equ", f"{label}={value}")),
    )  # fmt: skip


def sg_1000() -> bytes:
    # The Pause button interrupts at $66.
    header = " di\n jp start\n ds $38-$\n ei\n ret\n ds $66-$\n retn\n"
    return tms9918("SG-1000", 0, 0xC400, (0xBE, 0xBF), header).ljust(0x4000, b"\xff")


def sord_m5() -> bytes:
    # A cartridge starts with a zero, then where to begin, twice: once for the
    # program and once for the routine the ROM calls before it.
    header = " db 0\n dw start, nothing\nnothing: ret\n"
    return tms9918("SORD M5", 0x2000, 0x7300, (0x10, 0x11), header)


# --------------------------------------------------------------------------
# Mega Drive
# --------------------------------------------------------------------------

MEGA_DRIVE = Card(320, 224, 32 / 35, mark=208, band=64, columns=12, greys=8)


def packed_tile(tile: Indices) -> bytes:
    return bytes(row[x] << 4 | row[x + 1] for row in tile for x in range(0, 8, 2))


def mega_drive() -> bytes:
    card, chart = MEGA_DRIVE, hue_chart(12, MEGA_DRIVE.chart_rows)
    named = {
        "black": (0, 0, 0), "hatch": (0, 0, 2), "grid": (2, 2, 5),
        "white": (7, 7, 7), "emu": (0, 5, 7), "198x": (7, 6, 0),
    }  # fmt: skip

    def colour(role: Role) -> int:
        match role:
            case Bar():
                red, green, blue = levels(chart(role), 7)
            case Grey(step):
                red = green = blue = step
            case _:
                red, green, blue = named[role]
        return blue << 9 | green << 5 | red << 1

    def index(role: Role) -> int:
        match role:
            case Bar(column, _):
                return 4 + column
            case Grey(0):
                return 0
            case Grey(7):
                return 3
            case Grey(step):
                return 5 + step
            case _:
                return COMMON.index(role)

    tiles = Tiles(packed_tile, 1700)
    blank = tiles.number([[0] * 8] * 8)
    maps = {}
    for file, name in (("mega-drive.bin", "MEGA DRIVE"), ("genesis.bin", "GENESIS")):
        screen = [blank] * (64 * 28)
        for x, y, cell in cells(card.draw(name)):
            palette = 1 + (y - 1) % 3 if 1 <= y <= card.chart_rows else 0
            number = tiles.number([[index(role) for role in row] for row in cell])
            screen[y * 64 + x] = palette << 13 | number
        maps[file] = struct.pack(f">{len(screen)}H", *screen)

    common = [colour(role) for role in COMMON]
    first = common + [colour(Grey(step)) for step in range(1, 7)] + [0] * 4
    other = common[:4] + [0] * 12
    schedule = b""
    for row in range(card.chart_rows):
        when = 225 if row == 0 else row * 8 + 1
        start = (1 + row % 3) * 16 + 4
        command = (0xC000 | start * 2) << 16
        data = [colour(Bar(column, row)) for column in range(12)]
        schedule += struct.pack(">HLH12H", when, command, 5, *data)
    files = {
        **maps,
        "colours.bin": struct.pack(">64H", *first, *other * 3),
        "schedule.bin": schedule + b"\xff\xff",
        "tiles.bin": tiles.data(),
    }
    files["sizes.inc"] = f"TILE_WORDS equ {len(files['tiles.bin']) // 2}\n"
    image = bytearray(
        assemble("mega-drive.s", files, "--dialect", "vasm").ljust(0x20000, b"\xff")
    )
    words = struct.unpack(f">{(len(image) - 0x200) // 2}H", image[0x200:])
    struct.pack_into(">H", image, 0x18E, sum(words) & 0xFFFF)
    return bytes(image)


# --------------------------------------------------------------------------
# Game Boy
# --------------------------------------------------------------------------

GAME_BOY = Card(160, 144, 1, mark=128, band=48, columns=8, greys=4, column_width=16)


def game_boy_tile(tile: Indices) -> bytes:
    return bytes(planes(row, plane) for row in tile for plane in range(2))


def pack(sets: Iterable[frozenset[int]], size: int) -> list[list[int]]:
    """Palettes of `size` colours enough for every tile, the fullest first."""
    palettes: list[list[int]] = []
    for wanted in sorted(set(sets), key=lambda s: (-len(s), sorted(s))):
        for palette in palettes:
            if len(set(palette) | wanted) <= size:
                palette += sorted(wanted - set(palette))
                break
        else:
            palettes.append(sorted(wanted))
    return palettes


def game_boy() -> bytes:
    card = GAME_BOY
    pixels = card.draw("GAME BOY")
    chart = hue_chart(card.columns, card.chart_rows)
    # The background is the darker grey, as on the PM5544 card, so that the
    # greys' palette holds it, and the grid is white, as the circle's edge is.
    named = {
        "black": (0, 0, 0), "hatch": (10, 10, 10), "grid": (31, 31, 31),
        "white": (31, 31, 31), "emu": (2, 22, 28), "198x": (31, 25, 0),
    }  # fmt: skip

    def rgb(role: Role) -> tuple[int, int, int]:
        match role:
            case Bar():
                red, green, blue = levels(chart(role), 31)
                return red, green, blue
            case Grey(step):
                return (round(step * 31 / 3),) * 3
            case _:
                return named[role]

    def shade(role: Role) -> int:
        """The grey for a role on the original, darkest 3."""
        match role:
            case "emu":
                return 2
            case "198x":
                return 1
            case _:
                light = sum(a * b for a, b in zip(rgb(role), (0.3, 0.59, 0.11)))
                return 3 - round(light / 31 * 3)

    def colour(role: Role) -> int:
        red, green, blue = rgb(role)
        return blue << 10 | green << 5 | red

    grey = Tiles(game_boy_tile, 255)
    grey_map = [0] * (32 * 18)
    for x, y, cell in cells(pixels):
        grey_map[y * 32 + x] = grey.number([[shade(r) for r in row] for row in cell])

    # In colour: tiles without the chart keep their palettes all frame; the
    # chart's rows take theirs from two sets in turn.
    sets = {
        (x, y): frozenset(colour(role) for row in cell for role in row)
        for x, y, cell in cells(pixels)
    }
    rows = range(1, 1 + card.chart_rows)
    in_chart = {
        (x, y)
        for x, y, cell in cells(pixels)
        if y in rows and any(isinstance(role, Bar) for row in cell for role in row)
    }
    fixed = pack((s for at, s in sets.items() if at not in in_chart), 4)
    by_row = [pack((sets[at] for at in in_chart if at[1] == y), 4) for y in rows]
    each = max(len(palettes) for palettes in by_row)
    if len(fixed) + 2 * each > 8:
        raise SystemExit(f"{len(fixed)} + 2 x {each} palettes; there is room for 8")

    def first(row: int) -> int:
        return len(fixed) + row % 2 * each

    tiles = Tiles(game_boy_tile, 255)
    screen, choices = [0] * (32 * 18), [0] * (32 * 18)
    for x, y, cell in cells(pixels):
        if (x, y) in in_chart:
            row = y - 1
            group = by_row[row]
            number = next(n for n, p in enumerate(group) if sets[x, y] <= set(p))
            palette, number = group[number], first(row) + number
        else:
            number = next(n for n, p in enumerate(fixed) if sets[x, y] <= set(p))
            palette = fixed[number]
        index = [[palette.index(colour(role)) for role in line] for line in cell]
        screen[y * 32 + x] = tiles.number(index)
        choices[y * 32 + x] = number

    def words(palettes: list[list[int]], count: int) -> bytes:
        padded = [p + [0] * (4 - len(p)) for p in palettes]
        padded += [[0] * 4] * (count - len(palettes))
        return b"".join(struct.pack("<4H", *p) for p in padded)

    colours = b"".join(
        words(group, size)
        for group, size in ((fixed, len(fixed)), (by_row[0], each), (by_row[1], each))
    )
    schedule = b""
    for row in range(2, card.chart_rows):
        data = words(by_row[row], each)
        for chunk in range(0, len(data), 4):
            line = 8 + (row - 1) * 8 + chunk // 4
            schedule += (
                bytes([line, 0x80 | first(row) * 8 + chunk]) + data[chunk : chunk + 4]
            )
    files = {
        "grey-map.bin": bytes(grey_map),
        "grey-tiles.bin": grey.data(),
        "colour-map.bin": bytes(screen),
        "colour-palettes.bin": bytes(choices),
        "colours.bin": colours.ljust(64, b"\0"),
        "schedule.bin": schedule + b"\xff",
        "colour-tiles.bin": tiles.data(),
    }
    image = bytearray(assemble("game-boy.asm", files, "--dialect", "rgbasm"))
    if len(image) > 0x8000:
        raise SystemExit(f"the Game Boy program is {len(image)} bytes")
    image = image.ljust(0x8000, b"\0")
    image[0x134:0x13B] = b"EMU198X"
    image[0x143] = 0x80  # in colour where the machine has it, in grey where not
    # No Nintendo logo: start it with --skip-boot-rom where a boot ROM is installed.
    image[0x14D] = -sum(b + 1 for b in image[0x134:0x14D]) & 0xFF
    return bytes(image)


# --------------------------------------------------------------------------
# NES
# --------------------------------------------------------------------------

NES = Card(256, 240, 8 / 7, mark=160, band=48, columns=12, greys=4, column_width=16)
# Every 16-pixel square takes one of four palettes of three colours, and black
# behind them all. The chart's six hues share them with white, which the
# circle's edge and the grid need wherever a square meets them.
NES_PALETTES = [
    [0x00, 0x10, 0x30],  # greys
    [0x30, 0x2C, 0x28],  # the wordmark, whose two colours are hues as well
    [0x30, 0x16, 0x1A],
    [0x30, 0x12, 0x14],
]
NES_HUES = [0x16, 0x28, 0x1A, 0x2C, 0x12, 0x14]  # red round to magenta
NES_NAMED = {"black": 0x0F, "hatch": 0x0F, "grid": 0x30, "white": 0x30}


def nes_colour(role: Role) -> int:
    match role:
        case Bar(column, _):
            return NES_HUES[column // 2]
        case Grey(step):
            return (0x0F, 0x00, 0x10, 0x30)[step]
        case "emu":
            return 0x2C
        case "198x":
            return 0x28
        case _:
            return NES_NAMED[role]


def nes_tile(tile: Indices) -> bytes:
    return bytes(planes(row, plane) for plane in range(2) for row in tile)


def nes() -> bytes:
    pixels = NES.draw("NES")
    tiles = Tiles(nes_tile, 256)
    screen, choices = [0] * 960, [0] * 64
    for x, y, block in cells(pixels, 16):
        wanted = {nes_colour(role) for row in block for role in row} - {0x0F}
        for number, palette in enumerate(NES_PALETTES):
            if wanted <= set(palette):
                break
        else:
            raise SystemExit(f"no NES palette has {sorted(wanted)}, at {x},{y}")
        choices[y // 2 * 8 + x // 2] |= number << (y % 2 * 4 + x % 2 * 2)
        index = {0x0F: 0} | {colour: at + 1 for at, colour in enumerate(palette)}
        for down in (0, 8):
            for across in (0, 8):
                tile = [
                    [index[nes_colour(role)] for role in row[across : across + 8]]
                    for row in block[down : down + 8]
                ]
                at = (y * 2 + down // 8) * 32 + x * 2 + across // 8
                screen[at] = tiles.number(tile)
    colours = bytes(c for palette in NES_PALETTES for c in [0x0F, *palette])
    files = {
        "colours.bin": colours,
        "map.bin": bytes(screen + choices),
        "tiles.bin": tiles.data().ljust(0x2000, b"\0"),
    }
    return assemble("nes.s", files, "--dialect", "ca65")


# --------------------------------------------------------------------------
# Atari 7800
# --------------------------------------------------------------------------

# 160A pixels are 12/7 as wide as they are tall, so the wordmark is a sample
# squeezed to match and the card is 160 wide.
ATARI_7800 = Card(
    160, 224, 12 / 7, mark=112, band=48, columns=8, greys=4,
    row_height=10, column_width=12, mark_height=31, grid=(7, 12),
)  # fmt: skip
ATARI_7800_HUES = [4, 2, 14, 12, 11, 10, 8, 6]  # red round to violet
ATARI_7800_NAMED = {
    "black": 0x00, "hatch": 0x00, "grid": 0x0E, "white": 0x0E,
    "emu": 0xAA, "198x": 0xFE,
}  # fmt: skip
ATARI_7800_GREYS = [0x00, 0x04, 0x0A, 0x0E]
# Where atari-7800.s expects them.
A7800_ABOVE = 8  # blank lines above the card
A7800_MARIA = 0x5000  # display list list, display lists, then graphics
A7800_LINES = 0x4800  # six tables of A7800_ABOVE + 224 bytes, 256 apart


def atari_7800_colour(role: Role) -> int:
    """GTIA's colour numbers: hue times 16, plus brightness times 2."""
    match role:
        case Bar(column, row):
            return ATARI_7800_HUES[column] << 4 | row * 2
        case Grey(step):
            return ATARI_7800_GREYS[step]
        case _:
            return ATARI_7800_NAMED[role]


def atari_7800() -> bytes:
    """MARIA draws each line from objects of four pixels a byte, each object
    with one of eight palettes of three colours over the background. The card
    is cut into stretches, each a row of the chart or a part of the circle,
    and each stretch takes four palettes, alternating halves of the eight. The
    program writes the next stretch's half while this one is on the screen.
    """
    card = ATARI_7800
    pixels = card.draw("ATARI 7800")
    bytes_wide = card.width // 4
    starts = [0, *range(8, card.band_top + 1, card.row_height)]
    starts += [card.band_top + card.band, card.height - 40]
    stretches = list(zip(starts, [*starts[1:], card.height]))

    def colours(y: int, column: int) -> list[int]:
        return [
            atari_7800_colour(role) for role in pixels[y][column * 4 : column * 4 + 4]
        ]

    palettes: list[list[list[int]]] = []
    for top, bottom in stretches:
        wanted = [
            frozenset(colours(y, column)) - {0}
            for y in range(top, bottom)
            for column in range(bytes_wide)
        ]
        chosen = pack((w for w in wanted if w), 3)
        if len(chosen) > 4:
            raise SystemExit(
                f"the 7800 card needs {len(chosen)} palettes at line {top}"
            )
        palettes.append(
            [(p + [0, 0, 0])[:3] for p in chosen + [[]] * (4 - len(chosen))]
        )

    # The display list list: blank lines, one zone a line of the card, then
    # blank zones past the bottom of any screen.
    empty = A7800_MARIA + 3 * (1 + card.height + 4)
    lists = empty + 2
    zones = [bytes([A7800_ABOVE - 1, empty >> 8, empty & 0xFF])]
    graphics, displays = bytearray(), bytearray()
    objects: list[list[tuple[int, int, int]]] = []  # palette, first byte, width
    for y in range(card.height):
        stretch = next(
            n for n, (top, bottom) in enumerate(stretches) if top <= y < bottom
        )
        bank = palettes[stretch]
        row, line, previous = [], [], None
        for column in range(bytes_wide):
            here = colours(y, column)
            if not set(here) - {0}:
                row.append(0)
                previous = None
                continue
            fits = [n for n, p in enumerate(bank) if set(here) - {0} <= set(p)]
            number = previous if previous in fits else fits[0]
            palette = bank[number]
            row.append(sum(
                (palette.index(c) + 1 if c else 0) << (6 - 2 * at)
                for at, c in enumerate(here)
            ))  # fmt: skip
            absolute = stretch % 2 * 4 + number
            if number == previous and line[-1][2] < 31:
                line[-1] = (absolute, line[-1][1], line[-1][2] + 1)
            else:
                line.append((absolute, column, 1))
            previous = number
        graphics += bytes(row)
        objects.append(line)
    size = sum(4 * len(line) + 2 for line in objects)
    graphics_at = lists + size
    for y, line in enumerate(objects):
        zones.append(
            bytes([0, (lists + len(displays)) >> 8, (lists + len(displays)) & 0xFF])
        )
        for palette, first, width in line:
            at = graphics_at + y * bytes_wide + first
            displays += bytes(
                [at & 0xFF, palette << 5 | (-width & 0x1F), at >> 8, first * 4]
            )
        displays += bytes(2)
    zones += [bytes([0x0F, empty >> 8, empty & 0xFF])] * 4
    maria = b"".join(zones) + bytes(2) + displays + graphics
    if A7800_MARIA + len(maria) > 0xFFFA:
        raise SystemExit("the 7800 card does not fit its cartridge")

    # Per line: up to three writes of a register and a value. The unused ones
    # go to a byte of RAM.
    lines = A7800_ABOVE + card.height
    writes: list[list[tuple[int, int]]] = [[] for _ in range(lines)]
    for number, (top, _) in enumerate(stretches[1:], 1):
        if number < 2:
            continue  # the first two halves are written in the vertical blank
        registers = [
            (0x20 + 4 * (number % 2 * 4 + p) + c + 1, value)
            for p, palette in enumerate(palettes[number])
            for c, value in enumerate(palette)
        ]
        start = A7800_ABOVE + stretches[number - 1][0] + 2
        for at in range(0, len(registers), 3):
            writes[start + at // 3] += registers[at : at + 3]
    tables = bytearray(6 * 256)
    for y, these in enumerate(writes):
        if len(these) > 3:
            raise SystemExit(f"the 7800 card writes too much at line {y}")
        for slot, (register, value) in enumerate(
            these + [(0x80, 0)] * (3 - len(these))
        ):
            tables[slot * 512 + y] = register
            tables[slot * 512 + 256 + y] = value
    first = bytes(
        value for half in (0, 1) for palette in palettes[half] for value in palette
    )
    files = {"maria.bin": maria, "lines.bin": bytes(tables), "first.bin": first}
    return assemble("atari-7800.s", files, "--dialect", "acme")


# --------------------------------------------------------------------------
# Atari 5200
# --------------------------------------------------------------------------

# Mode E's pixels are a colour clock wide, 12/7 as wide as they are tall, as on
# the 7800. A line has four colours, so players draw the four middle columns.
ATARI_5200 = Card(
    160, 224, 12 / 7, mark=112, band=48, columns=6, greys=4,
    row_height=10, column_width=16, mark_height=31, grid=(7, 12),
)  # fmt: skip
ATARI_5200_HUES = [4, 15, 12, 10, 8, 5]  # red round to magenta
ATARI_5200_NAMED = {"emu": 0xAC, "198x": 0x2E}
ATARI_5200_GREYS = [0x00, 0x04, 0x0A, 0x0E]
# GTIA's colour registers, as the 5200 maps them.
COLPM0, COLPF0, COLPF1, COLPF2 = 0xC012, 0xC016, 0xC017, 0xC018
# Where atari-5200.s expects them.
A5200_PLAYERS = 0x6400  # PMBASE $6000: four players of 256 lines
A5200_SCREEN = 0x7000
A5200_TOP = 16  # the scan line the card starts on


def atari_5200() -> bytes:
    """Mode E gives each pixel the background or one of three colours. The
    first, COLPF0, is white; the outer columns of the chart take the other
    two, which turn into the wordmark's colours and two of the greys further
    down. Players behind the playfield draw the four middle columns. The
    program counts lines and changes the colours between them.
    """
    card = ATARI_5200
    pixels = card.draw("ATARI 5200")

    def place(role: Role) -> tuple[int, int | None]:
        """A role's playfield pixel, and the colour register that shows it."""
        match role:
            case Bar(0, _):
                return 2, COLPF1
            case Bar(5, _):
                return 3, COLPF2
            case Bar(column, _):
                return 0, COLPM0 + column - 1
            case "emu" | Grey(1):
                return 2, COLPF1
            case "198x" | Grey(2):
                return 3, COLPF2
            case "white" | "grid" | Grey(3):
                return 1, None
            case _:
                return 0, None

    def colour(role: Role) -> int:
        match role:
            case Bar(column, row):
                return ATARI_5200_HUES[column] << 4 | row * 2
            case Grey(step):
                return ATARI_5200_GREYS[step]
            case _:
                return ATARI_5200_NAMED[role]

    screen, players = bytearray(), bytearray(4 * 256)
    starts: list[int] = []
    registers = [COLPF1, COLPF2, *range(COLPM0, COLPM0 + 4)]
    values = [dict.fromkeys(registers, 0)]
    for y, row in enumerate(pixels):
        wanted: dict[int, int] = {}
        for role in row:
            register = place(role)[1]
            if register is not None and wanted.setdefault(
                register, colour(role)
            ) != colour(role):
                raise SystemExit(f"the 5200 card wants two colours at line {y}")
        values.append({**values[-1], **wanted})
        if len(screen) % 0x1000 > 0x1000 - card.width // 4:
            screen += bytes(-len(screen) % 0x1000)  # ANTIC wraps within 4 KB
        starts.append(A5200_SCREEN + len(screen))
        screen += bytes(
            sum(
                place(role)[0] << (6 - 2 * at) for at, role in enumerate(row[x : x + 4])
            )
            for x in range(0, card.width, 4)
        )
        for player in range(4):
            left = 48 + 16 * player
            players[player * 256 + A5200_TOP + y] = sum(
                1 << (7 - bit)
                for bit in range(8)
                if Bar(player + 1, (y - 8) // card.row_height)
                in row[left + 2 * bit : left + 2 * bit + 2]
            )
    values = values[1:]

    # Line y's colours are written just after line y - 1 ends, three from
    # registers and the rest with immediate loads.
    kernel = []
    for y in range(1, card.height):
        changes = [(r, v) for r, v in values[y].items() if values[y - 1][r] != v]
        held = list(zip("axy", changes[:3]))
        kernel += [f"        ld{name} #${v:02X}" for name, (_, v) in held]
        kernel.append("        sta WSYNC")
        kernel += [f"        st{name} ${r:04X}" for name, (r, _) in held]
        for register, value in changes[3:]:
            kernel += [f"        lda #${value:02X}", f"        sta ${register:04X}"]
    first = [
        line
        for register, value in values[0].items()
        for line in (f"        lda #${value:02X}", f"        sta ${register:04X}")
    ]
    files = {
        "first.a": "\n".join(first) + "\n",
        "kernel.a": "\n".join(kernel) + "\n",
        "lines.a": "".join(
            f"        !byte $4E\n        !word ${at:04X}\n" for at in starts
        ),
        "players.bin": bytes(players),
        "screen.bin": bytes(screen),
    }
    image = assemble("atari-5200.s", files, "--dialect", "acme")
    if len(image) != 0x8000:
        raise SystemExit(f"the 5200 card is {len(image)} bytes, not 32 KB")
    return image


# --------------------------------------------------------------------------
# Atari 2600
# --------------------------------------------------------------------------

# The TIA has no picture memory: a line is forty playfield blocks of four
# pixels, two eight-pixel players and some colour registers, all rewritten as
# the beam crosses. So this card is the others' layout at the TIA's own
# resolution rather than the shared drawing. A colour store ending on cycle c
# of a line takes effect at pixel 3c - 71 in Emu198x, measured with a probe.

TIA_SMALL = {  # 3 x 5 capitals, for the name, which has 48 pixels to fit in
    "A": "111 101 111 101 101",
    "T": "111 010 010 010 010",
    "R": "110 101 110 101 101",
    "I": "111 010 010 010 111",
    "0": "111 101 101 101 111",
    "2": "111 001 111 100 111",
    "6": "111 100 111 101 111",
    " ": "000 000 000 000 000",
}
TIA_HUES = [4, 2, 14, 12, 10, 6]  # red round to violet
TIA_GREYS = [0x02, 0x06, 0x0A, 0x0C]
TIA_WHITE = 0x0E


class Atari2600Card:
    """The card as the TIA draws it: what the program shows, line by line."""

    width, height = 160, 192
    pixel_aspect = 12 / 7
    centre_x, centre_y, radius = 79.5, 95.5, 86  # the radius in lines
    players = 56  # the 48-pixel wordmark and fine lines start here
    chart = range(8, 80)  # eight rows of nine lines
    row_height = 9
    band = range(80, 112)  # white lines at each end
    mark_top, name_top = 84, 101
    greys = range(112, 136)
    lines = range(136, 182)
    # Colour changes along a line: where they land, from the cycle they are
    # written on.
    columns = tuple(3 * cycle - 71 for cycle in range(35, 70, 5))  # 34 ... 124
    grey_steps = tuple(3 * cycle - 71 for cycle in range(36, 72, 7))  # 37 ... 121
    grid_rows = 28  # lines apart, and four blocks across: square on the screen

    def half_width(self, y: int) -> float:
        rise = (y + 0.5) - (self.centre_y + 0.5)
        return math.sqrt(max(0, self.radius**2 - rise**2)) / self.pixel_aspect

    def foot(self, y: int) -> bool:
        """Below the lines, where the circle is narrower than the players."""
        return y in self.lines and self.half_width(y) < 25.5

    def inside(self, block: int, y: int) -> bool:
        return abs(4 * block + 1.5 - self.centre_x) < self.half_width(y)

    def mark(self) -> list[str]:
        return wordmark(48, 13)

    def name_rows(self, name: str) -> list[str]:
        glyphs = [TIA_SMALL[letter].split() for letter in name]
        text = ["0".join(glyph[row] for glyph in glyphs) for row in range(5)]
        left = (48 - len(text[0])) // 2
        return [("0" * left + row).ljust(48, "0") for row in text]

    def sprite(self, y: int, name: str) -> str:
        """The 48 pixels the players show on line y, as 1s and 0s."""
        if self.mark_top <= y < self.mark_top + 13:
            return "".join(
                "0" if p == "." else "1" for p in self.mark()[y - self.mark_top]
            )
        if self.name_top <= y < self.name_top + 5:
            return self.name_rows(name)[y - self.name_top]
        if y in self.lines and not self.foot(y):
            fine = y < self.lines.start + 17
            return ("10" if fine else "1100") * (24 if fine else 12)
        return "0" * 48

    def blocks(self, y: int) -> list[bool]:
        """The left twenty playfield blocks; the right twenty mirror them."""
        on = []
        for block in range(20):
            if block < 2 or y < 8 or y >= self.height - 8:
                on.append((block // 2 + y // 8) % 2 == 0)
            elif y in (self.band.start, self.band.stop - 1):
                on.append(True)
            elif y in self.band:
                on.append(False)
            elif self.inside(block, y) and not self.foot(y):
                if y in self.lines:
                    on.append(block < 14 and block % 2 == 0)
                else:
                    on.append(True)
            else:
                # The grid, kept where the colour is white.
                grid = block % 4 == 2 or (y - 96) % self.grid_rows == 0
                if y in self.chart:
                    grid = grid and 4 * block + 3 < self.columns[0]
                on.append(grid)
        return on

    def colour_at(self, x: int, y: int) -> Role:
        """What the playfield's colour is at pixel x, as a role."""
        if y in self.chart:
            row = (y - self.chart.start) // self.row_height
            for column in range(6):
                if self.columns[column] <= x < self.columns[column + 1]:
                    return Bar(column, row)
        if y in self.greys:
            for step in range(4):
                if self.grey_steps[step] <= x < self.grey_steps[step + 1]:
                    return Grey(step)
        return "white"

    def draw(self, name: str) -> list[list[Role]]:
        pixels = []
        for y in range(self.height):
            left = self.blocks(y)
            blocks = left + left[::-1]
            sprite = self.sprite(y, name)
            row: list[Role] = []
            for x in range(self.width):
                if (
                    self.players <= x < self.players + 48
                    and sprite[x - self.players] == "1"
                ):
                    row.append("white")
                elif blocks[x // 4]:
                    row.append(self.colour_at(x, y))
                else:
                    row.append("black")
            pixels.append(row)
        return pixels


ATARI_2600 = Atari2600Card()


def tia_colour(role: Role) -> int:
    match role:
        case Bar(column, row):
            return TIA_HUES[column] << 4 | row * 2
        case Grey(step):
            return TIA_GREYS[step]
        case _:
            return TIA_WHITE


def atari_2600() -> bytes:
    card = ATARI_2600
    name = "ATARI 2600"

    def playfield(y: int) -> tuple[int, int, int]:
        """PF0, PF1 and PF2 for the left half, in the TIA's bit orders."""
        on = card.blocks(y)
        pf0 = sum(1 << (4 + b) for b in range(4) if on[b])
        pf1 = sum(1 << (7 - b) for b in range(8) if on[4 + b])
        pf2 = sum(1 << b for b in range(8) if on[12 + b])
        return pf0, pf1, pf2

    fields = [playfield(y) for y in range(card.height)]
    sprites = [card.sprite(y, name) for y in range(card.height)]
    tables = bytearray(4 * 256)
    for y in range(card.height):
        for at in range(3):
            tables[at * 256 + y] = fields[y][at]
        # Outside the band, one byte shows in all six copies.
        tables[3 * 256 + y] = int(sprites[y][:8], 2)

    # The band: the 48-pixel wordmark, one block of code a line, its bytes
    # loaded as immediates. With both players vertically delayed, a store to
    # one player's graphics releases the other's, so the last four stores
    # change the picture between copies, at pixels 67, 76, 85 and 94.
    band = []
    for y in range(card.band.start + 2, card.band.stop - 1):
        g = [int(sprites[y][at : at + 8], 2) for at in range(0, 48, 8)]
        band += [
            "        sta WSYNC",
            f"        lda #${fields[y][0]:02X}",
            "        sta PF0",
            f"        lda #${g[0]:02X}",
            "        sta GRP0",
            f"        lda #${g[1]:02X}",
            "        sta GRP1",
            f"        lda #${g[2]:02X}",
            "        sta GRP0          ; 20",
            f"        ldx #${g[4]:02X}",
            f"        ldy #${g[5]:02X}",
            f"        lda #${g[3]:02X}       ; 26",
            "        bit $80",
            *["        nop"] * 7,
            "        sta GRP1          ; 46",
            "        stx GRP0",
            "        sty GRP1",
            "        sta GRP0",
        ]

    # The chart: one block of code a row, its colours loaded as immediates.
    chart = []
    for row in range(len(card.chart) // card.row_height):
        colours = [tia_colour(Bar(column, row)) for column in range(6)] + [TIA_WHITE]
        chart += [
            f"        ldx #{card.row_height}",
            f"row{row}:  sta WSYNC",
            "        lda pf0,y",
            "        sta PF0",
            "        lda pf1,y",
            "        sta PF1",
            "        lda pf2,y",
            "        sta PF2           ; 21",
            f"        lda #${colours[0]:02X}       ; 23",
            "        nop",
            "        nop",
            "        nop",
            "        bit $80           ; 32",
            "        sta COLUPF        ; 35",
        ]
        for colour in colours[1:]:
            chart += [f"        lda #${colour:02X}", "        sta COLUPF"]
        chart += ["        iny", "        dex", f"        bne row{row}"]
    greys = [f"GREY{n} = ${value:02X}" for n, value in enumerate(TIA_GREYS)]
    files = {
        "tables.bin": bytes(tables),
        "band.a": "\n".join(band) + "\n",
        "chart.a": "\n".join(chart) + "\n",
        "greys.a": "\n".join(greys) + "\n",
    }
    image = assemble("atari-2600.s", files, "--dialect", "acme")
    if len(image) != 0x1000:
        raise SystemExit(f"the 2600 card is {len(image)} bytes, not 4 KB")
    return image


# --------------------------------------------------------------------------
# Super Nintendo
# --------------------------------------------------------------------------

SNES = Card(256, 224, 8 / 7, mark=192, band=64, columns=8, greys=24, row_height=1)


def snes_tile(tile: Indices) -> bytes:
    return bytes(
        planes(row, plane)
        for pair in (0, 2)
        for row in tile
        for plane in (pair, pair + 1)
    )


def snes() -> bytes:
    card, chart = SNES, hue_chart(8, SNES.chart_rows)
    named = {
        "black": (0, 0, 0), "hatch": (0, 0, 10), "grid": (9, 9, 21),
        "white": (31, 31, 31), "emu": (2, 23, 29), "198x": (31, 25, 0),
    }  # fmt: skip

    def colour(role: Role) -> bytes:
        match role:
            case Bar():
                red, green, blue = levels(chart(role), 31)
            case Grey(step):
                red = green = blue = round(step * 31 / 23)
            case _:
                red, green, blue = named[role]
        return struct.pack("<H", blue << 10 | green << 5 | red)

    def index(role: Role) -> int:
        match role:
            case Bar(column, _):
                return 8 + column
            case Grey(step):
                return 4 + step % 12
            case _:
                return COMMON.index(role)

    # Palette 0 is the chart and the wordmark; the dark and light halves of the
    # grey scale have one each.
    tiles = Tiles(snes_tile, 1024)
    blank = tiles.number([[0] * 8] * 8)
    screen = [blank] * 1024
    for x, y, cell in cells(card.draw("SNES / SUPER FAMICOM")):
        palette = 0 if y * 8 < card.band_top + card.band else 1 + x // 16
        number = tiles.number([[index(role) for role in row] for row in cell])
        screen[y * 32 + x] = palette << 10 | number
    common = b"".join(colour(role) for role in COMMON)
    colours = common + bytes(20)
    for half in (0, 12):
        colours += common[:8] + b"".join(
            colour(Grey(half + step)) for step in range(12)
        )

    # One table a channel: eight lines at the top of the screen, then a colour
    # for every line of the chart.
    gradients = b""
    for column in range(8):
        number = bytes([8 + column] * 2)
        lines = [number + colour(Bar(column, row)) for row in range(card.chart_rows)]
        gradients += (
            b"\x08" + lines[0] + bytes([0x80 | len(lines)]) + b"".join(lines) + b"\0"
        )
    files = {
        "map.bin": struct.pack("<1024H", *screen),
        "colours.bin": colours,
        "gradients.bin": gradients,
        "tiles.bin": tiles.data(),
        "snes.cfg": (HERE / "snes.cfg").read_text(),
    }
    files["sizes.inc"] = (
        f"TILE_BYTES = {len(files['tiles.bin'])}\n"
        f"COLOUR_BYTES = {len(colours)}\n"
        f"GRADIENT_BYTES = {len(gradients) // 8}\n"
    )
    image = bytearray(
        assemble(
            "snes.s", files, "--dialect", "ca65", "--cpu", "65816", "-C", "snes.cfg"
        )
    )
    total = sum(image) & 0xFFFF
    struct.pack_into("<HH", image, 0x7FDC, total ^ 0xFFFF, total)
    return bytes(image)


# --------------------------------------------------------------------------
# Neo Geo
# --------------------------------------------------------------------------

NEO_GEO = Card(
    320,
    224,
    45 / 44,
    mark=208,
    band=64,
    columns=40,
    greys=32,
    row_height=4,
    column_width=8,
)


def neo_geo_tile(tile: Indices) -> bytes:
    """Sixteen by sixteen, in the order the two sprite ROMs hold it together."""
    data = bytearray()
    for left, top in ((8, 0), (8, 8), (0, 0), (0, 8)):
        for row in tile[top : top + 8]:
            part = row[left : left + 8][::-1]
            data += bytes(planes(part, plane) for plane in (0, 2, 1, 3))
    return bytes(data)


# The console's own ROM will not start a cartridge unless it carries this block
# of SNK's program. It is not ours to give away, so it comes from your copy.
SNK_BLOCK, SNK_BLOCK_SHA1 = 122, "c84464d5e02e8cd7fec51f1f30095bb18b1ded80"


def swapped(data: bytes) -> bytes:
    """The processor's order of a ROM stored with each pair of bytes reversed."""
    return bytes(data[at ^ 1] for at in range(len(data)))


def snk_block(system_rom: Path) -> bytes:
    data = system_rom.read_bytes()
    for image in (data, swapped(data)):
        for at in range(0, len(image) - SNK_BLOCK, 2):
            block = image[at : at + SNK_BLOCK]
            if hashlib.sha1(block).hexdigest() == SNK_BLOCK_SHA1:
                return block
    raise SystemExit(f"{system_rom} is not a Neo Geo system ROM this can use")


def neo_geo(system_rom: Path) -> bytes:
    card = NEO_GEO
    # The circle is about 24 columns wide; the hues go round once inside it.
    chart = hue_chart(26, card.chart_rows)
    named = {
        "black": (0, 0, 0), "hatch": (0, 0, 10), "grid": (9, 9, 21),
        "white": (31, 31, 31), "emu": (2, 23, 29), "198x": (31, 25, 0),
    }  # fmt: skip

    def colour(role: Role) -> int:
        match role:
            case Bar(column, row):
                red, green, blue = levels(chart(Bar(column - 7, row)), 31)
            case Grey(step):
                red = green = blue = step
            case _:
                red, green, blue = named[role]
        low = (red & 1) << 14 | (green & 1) << 13 | (blue & 1) << 12
        return low | red >> 1 << 8 | green >> 1 << 4 | blue >> 1

    tiles = Tiles(neo_geo_tile, 512)
    tiles.number([[0] * 16] * 16)
    palettes: list[list[int]] = [[]]  # the text layer keeps the first
    entries: dict[tuple[int, int], tuple[int, int]] = {}
    for x, y, cell in cells(card.draw("NEO GEO"), 16):
        wanted = sorted({colour(role) for row in cell for role in row})
        for number, palette in enumerate(palettes[1:], 1):
            if len(set(palette) | set(wanted)) <= 15:
                palette += [c for c in wanted if c not in palette]
                break
        else:
            number, palette = len(palettes), wanted
            palettes.append(palette)
        indices = [[palette.index(colour(role)) + 1 for role in row] for row in cell]
        entries[x, y] = (tiles.number(indices), number << 8)
    if len(palettes) > 255:
        raise SystemExit(f"{len(palettes)} palettes; there is room for 255")
    strips = [word for x in range(20) for y in range(14) for word in entries[x, y]]
    colours = [
        c
        for palette in palettes
        for c in [0x8000, *palette, *[0] * (15 - len(palette))]
    ]
    files = {
        "colours.bin": struct.pack(f">{len(colours)}H", *colours),
        "map.bin": struct.pack(f">{len(strips)}H", *strips),
        "sizes.inc": f"PALETTE_WORDS equ {len(colours)}\n",
        "snk.bin": snk_block(system_rom),
    }
    program = swapped(
        assemble("neo-geo.s", files, "--dialect", "vasm").ljust(0x8000, b"\xff")
    )
    sprites = tiles.data().ljust(0x10000, b"\0")
    # A ROM set, named as MAME names one. Stored, so every zlib writes it alike.
    archive = io.BytesIO()
    with zipfile.ZipFile(archive, "w", zipfile.ZIP_STORED) as bundle:
        for chip, data in (
            ("p1", program),
            ("s1", bytes(0x2000)),  # no text
            ("m1", b"\xf3\x18\xfe".ljust(0x2000, b"\xff")),  # di, then stop: no sound
            ("c1", sprites[0::2]),
            ("c2", sprites[1::2]),
        ):
            info = zipfile.ZipInfo(f"198-{chip}.{chip}", (1980, 1, 1, 0, 0, 0))
            bundle.writestr(info, data)
    return archive.getvalue()


# --------------------------------------------------------------------------

CARDS: dict[str, tuple[Callable[[], bytes], list[tuple[Card, str]]]] = {
    "sega-master-system.sms": (
        master_system,
        [(MASTER_SYSTEM, "MASTER SYSTEM / MARK III")],
    ),
    "sega-game-gear.gg": (game_gear, [(GAME_GEAR, "GAME GEAR")]),
    "sega-sg-1000.sg": (sg_1000, [(TMS9918, "SG-1000")]),
    "sord-m5.bin": (sord_m5, [(TMS9918, "SORD M5")]),
    "sega-mega-drive.gen": (
        mega_drive,
        [(MEGA_DRIVE, "MEGA DRIVE"), (MEGA_DRIVE, "GENESIS")],
    ),
    "nintendo-snes.sfc": (snes, [(SNES, "SNES / SUPER FAMICOM")]),
    "nintendo-nes.nes": (nes, [(NES, "NES")]),
    "nintendo-game-boy.gb": (game_boy, [(GAME_BOY, "GAME BOY")]),
    "atari-7800.bin": (atari_7800, [(ATARI_7800, "ATARI 7800")]),
    "atari-5200.bin": (atari_5200, [(ATARI_5200, "ATARI 5200")]),
    "atari-2600.bin": (atari_2600, [(ATARI_2600, "ATARI 2600")]),
}


# Built only with --neo-geo, and never kept here.
NEO_GEO_FILE = "snk-neo-geo.zip"
DRAWINGS = {name: drawings for name, (_, drawings) in CARDS.items()}
DRAWINGS[NEO_GEO_FILE] = [(NEO_GEO, "NEO GEO")]


def read_png(path: Path) -> list[list[bytes]]:
    """Rows of pixels from the 8-bit, uninterlaced PNGs the emulators write."""
    data = path.read_bytes()
    at, packed, header = 8, b"", (0, 0, 0, 0)
    while at < len(data):
        size, kind = struct.unpack(">I4s", data[at : at + 8])
        body = data[at + 8 : at + 8 + size]
        if kind == b"IHDR":
            header = struct.unpack(">IIBB", body[:10])
        elif kind == b"IDAT":
            packed += body
        at += size + 12
    width, height, _, kind = header
    step = {2: 3, 6: 4}[kind]
    raw, rows, above = zlib.decompress(packed), [], bytearray(width * step)
    for y in range(height):
        start = y * (width * step + 1)
        mode, line = raw[start], bytearray(raw[start + 1 : start + 1 + width * step])
        for x in range(len(line)):
            left = line[x - step] if x >= step else 0
            corner = above[x - step] if x >= step else 0
            guess = left + above[x] - corner
            paeth = min((left, above[x], corner), key=lambda v: abs(guess - v))
            line[x] = (
                line[x] + (0, left, above[x], (left + above[x]) // 2, paeth)[mode] & 255
            )
        rows.append([bytes(line[x : x + 3]) for x in range(0, len(line), step)])
        above = line
    return rows


def compare(card: str, capture: Path) -> str | None:
    """None if the screenshot shows the card; otherwise the first thing wrong.

    A role must be one colour wherever it appears, which needs no knowledge of
    how an emulator mixes its colours. The card can sit anywhere in the border.
    Eight-pixel groups where the TMS9918 cannot show three colours are left out.
    """
    shot = read_png(capture)
    furthest, problem = -1, "the screenshot is smaller than the card"
    for drawing, name in DRAWINGS[card]:
        pixels = drawing.draw(name)
        across = max(1, len(shot[0]) // drawing.width)
        wanted = [
            (x * across, y, role)
            for y, row in enumerate(pixels)
            for x, role in enumerate(row)
            if drawing is not TMS9918
            or len({tms_index(other) for other in row[x // 8 * 8 : x // 8 * 8 + 8]})
            <= 2
        ]
        for top in range(len(shot) - drawing.height + 1):
            for left in range(len(shot[0]) - drawing.width * across + 1):
                seen: dict[Role, bytes] = {}
                for at, (x, y, role) in enumerate(wanted):
                    found = shot[top + y][left + x]
                    if seen.setdefault(role, found) != found:
                        if at > furthest:
                            furthest = at
                            problem = (
                                f"{name}: {role} at {x // across},{y} is #{found.hex()}, "
                                f"not #{seen[role].hex()}"
                            )
                        break
                else:
                    # The 2600 shows the one-colour wordmark, in white.
                    shown = [r for r in ("black", "white", "emu", "198x") if r in seen]
                    if len({seen[role] for role in shown}) == len(shown):
                        return None
    return problem


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--check", action="store_true", help="compare instead of writing"
    )
    parser.add_argument("--compare", nargs=2, metavar=("CARD", "CAPTURE"))
    parser.add_argument(
        "--neo-geo",
        type=Path,
        metavar="SYSTEM_ROM",
        help=f"build {NEO_GEO_FILE}, with the block it needs from your system ROM",
    )
    options = parser.parse_args()
    if options.neo_geo:
        (HERE / NEO_GEO_FILE).write_bytes(neo_geo(options.neo_geo))
        return 0
    if options.compare:
        problem = compare(options.compare[0], Path(options.compare[1]))
        print(problem or "the screenshot matches the card")
        return 1 if problem else 0
    stale = []
    for name, (make, _) in CARDS.items():
        image, path = make(), HERE / name
        if not options.check:
            path.write_bytes(image)
            print(f"{name}: {len(image)} bytes")
        elif not path.exists() or path.read_bytes() != image:
            stale.append(name)
    for name in stale:
        print(f"{name} does not match its source; run build.py", file=sys.stderr)
    return 1 if stale else 0


if __name__ == "__main__":
    sys.exit(main())
