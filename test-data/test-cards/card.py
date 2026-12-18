"""The test card every machine shows, described by what each pixel is for.

A card is a grid of roles ("white", "hatch", `Bar(column, row)`...), not of
colours. Each machine's half of `build.py` says which of its own colours plays
each role, so one drawing serves a machine with 15 colours and one with 65,536.
"""

from __future__ import annotations

import math
from pathlib import Path
from typing import NamedTuple

HERE = Path(__file__).resolve().parent


class Bar(NamedTuple):
    """One cell of the colour chart in the upper half of the circle."""

    column: int
    row: int


class Grey(NamedTuple):
    """One step of the grey scale below the wordmark."""

    step: int


Role = str | Bar | Grey

# 5 x 7 capitals, for the machine's name only. The wordmark is its own artwork.
FONT = {
    "A": "01110 10001 10001 11111 10001 10001 10001",
    "C": "01110 10001 10000 10000 10000 10001 01110",
    "D": "11110 10001 10001 10001 10001 10001 11110",
    "E": "11111 10000 10000 11110 10000 10000 11111",
    "G": "01110 10001 10000 10111 10001 10001 01110",
    "I": "01110 00100 00100 00100 00100 00100 01110",
    "M": "10001 11011 10101 10101 10001 10001 10001",
    "N": "10001 11001 10101 10011 10001 10001 10001",
    "O": "01110 10001 10001 10001 10001 10001 01110",
    "P": "11110 10001 10001 11110 10000 10000 10000",
    "R": "11110 10001 10001 11110 10100 10010 10001",
    "S": "01111 10000 10000 01110 00001 00001 11110",
    "T": "11111 00100 00100 00100 00100 00100 00100",
    "U": "10001 10001 10001 10001 10001 10001 01110",
    "V": "10001 10001 10001 10001 10001 01010 00100",
    "Y": "10001 01010 00100 00100 00100 00100 00100",
    "0": "01110 10001 10011 10101 11001 10001 01110",
    "1": "00100 01100 00100 00100 00100 00100 01110",
    "5": "11111 10000 11110 00001 00001 10001 01110",
    "2": "01110 10001 00001 00010 00100 01000 11111",
    "6": "00110 01000 10000 11110 10001 10001 01110",
    "7": "11111 00001 00010 00100 01000 01000 01000",
    "8": "01110 10001 10001 01110 10001 10001 01110",
    "B": "11110 10001 10001 11110 10001 10001 11110",
    "F": "11111 10000 10000 11110 10000 10000 10000",
    "K": "10001 10010 10100 11000 10100 10010 10001",
    "-": "00000 00000 00000 11111 00000 00000 00000",
    "/": "00001 00010 00010 00100 01000 01000 10000",
    " ": "00000 00000 00000 00000 00000 00000 00000",
}


def wordmark(width: int, height: int = 0) -> list[str]:
    """The sampled wordmark of this size, one string a line.

    With no height, the artwork keeps its shape. A height as well squeezes it
    sideways, for pixels wider than they are tall.
    """
    size = f"{width}x{height}" if height else str(width)
    sections = (HERE / "wordmark.txt").read_text().split("\n[")
    for section in sections[1:]:
        head, _, body = section.partition("]\n")
        if head == size:
            return body.split()
    raise ValueError(f"wordmark.txt has no {size} sample")


class Card(NamedTuple):
    width: int
    height: int
    pixel_aspect: float  # how wide a pixel is for its height on the display
    mark: int  # the wordmark's width, one of those in wordmark.txt
    band: int  # the height of the black band it sits in, a multiple of 16
    columns: int  # of the colour chart
    greys: int
    row_height: int = 8
    column_width: int = 0  # in pixels; 0 divides the circle equally
    mark_height: int = 0  # for a squeezed sample; 0 keeps the artwork's shape
    grid: tuple[int, int] = (16, 16)  # its spacing, across and down, to look square

    @property
    def band_top(self) -> int:
        return (self.height - self.band) // 2

    @property
    def chart_rows(self) -> int:
        return (self.band_top - 8) // self.row_height

    def draw(self, name: str) -> list[list[Role]]:
        width, height = self.width, self.height
        centre_x, centre_y = (width - 1) / 2, (height - 1) / 2
        radius = height / 2 - 10
        half = radius / self.pixel_aspect
        top, bottom = self.band_top, self.band_top + self.band
        grey_bottom = bottom + (height - 10 - bottom) // 24 * 8 + 4
        left = 16 if width > 200 else 8

        def role(x: int, y: int) -> Role:
            if top <= y < bottom and left <= x < width - left:
                return "white" if y in (top, bottom - 1) else "black"
            if x < 8 or x >= width - 8 or y < 8 or y >= height - 8:
                return "white" if (x // 8 + y // 8) % 2 == 0 else "black"
            distance = math.hypot((x - centre_x) * self.pixel_aspect, y - centre_y)
            if distance > radius:
                across, down = self.grid
                upright = (x - width // 2) % across == 0
                on_line = upright or (y - height // 2) % down == 0
                return "grid" if on_line else "hatch"
            if distance > radius - 2:
                return "white"
            across = (x - centre_x + half) / (2 * half)
            if y < top:
                if self.column_width:
                    column = (x - width // 2) // self.column_width + self.columns // 2
                else:
                    column = int(across * self.columns)
                return Bar(
                    min(self.columns - 1, max(0, column)), (y - 8) // self.row_height
                )
            if y < grey_bottom:
                return Grey(min(self.greys - 1, int(across * self.greys)))
            # Lines one, two, three and four pixels wide.
            thickness = 1 + min(3, int(across * 4))
            return "white" if x // thickness % 2 else "black"

        pixels = [[role(x, y) for x in range(width)] for y in range(height)]
        mark = wordmark(self.mark, self.mark_height)
        mark_top = top + (self.band - len(mark) - 12) // 2
        for y, line in enumerate(mark, mark_top):
            for x, pixel in enumerate(line, (width - self.mark) // 2):
                if pixel != ".":
                    pixels[y][x] = "emu" if pixel == "E" else "198x"
        name_top = mark_top + len(mark) + 5
        name_left = (width - len(name) * 8 + 3) // 2
        for at, letter in enumerate(name):
            for y, line in enumerate(FONT[letter].split(), name_top):
                for x, pixel in enumerate(line, name_left + at * 8):
                    if pixel == "1":
                        pixels[y][x] = "white"
        return pixels
