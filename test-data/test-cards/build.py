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
import os
import struct
import subprocess
import sys
import tempfile
import zipfile
import zlib
from collections.abc import Callable, Iterable
from pathlib import Path

from card import HERE, Bar, Card, Grey, Role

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
                    if (
                        len({seen[role] for role in ("black", "white", "emu", "198x")})
                        == 4
                    ):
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
