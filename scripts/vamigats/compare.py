"""Compare an Emu198x Amiga frame with a vAmigaTS golden screenshot.

A golden is vAmiga's `RegressionTester` texture dump: 716x285 RGB, texture
columns 196..911 (`4 * $31` to the end of the line) and beam lines 26..310.
Emu198x's raw framebuffer is 768x576, column `(hpos - $2C) * 4` and row
`(vpos - $19) * 2`, so the golden window sits inside it.

Colours compare as the 12-bit Amiga value Emu198x drew. Goldens come from
several vAmiga releases, so their palette is identified from the golden alone,
never fitted to Emu198x's output:

- plain RGB: every channel within two steps of `n * 16` or `n * 17`;
- the older adjusted palette (brightness 21, contrast 107, saturation 51 in
  vAmiga's `PixelEngine::adjustRGB`), recognised when more than 1% of channel
  values fall off both grids.

Under the adjusted palette $000, $111 and $222 all become black, so a
difference between them cannot be seen.
"""

from __future__ import annotations

from collections import Counter
from collections.abc import Sequence
from dataclasses import dataclass
from functools import cache

FRAME_WIDTH = 768
FRAME_HEIGHT = 576
GOLDEN_WIDTH = 716
GOLDEN_HEIGHT = 285
TEXTURE_X = 196
TEXTURE_Y = 26
FRAME_HPOS_ORIGIN = 0x2C
FRAME_VPOS_ORIGIN = 0x19
FULL_CUTOUT = (TEXTURE_X, TEXTURE_Y, 912, 311)
ADJUSTED_TOLERANCE = 10
OFF_GRID_SHARE = 0.01


@dataclass(frozen=True)
class Comparison:
    """Differing and compared pixels, and the differing golden coordinates."""

    differing: int
    compared: int
    palette: str
    mask: frozenset[tuple[int, int]]


def frame_from_rgb(data: bytes) -> bytes:
    """Return a 768x576 RGB frame, halving a 1536-wide super-hires frame.

    The halved frame keeps every second sample, which is the hires pixel; the
    goldens of super-hires tests keep the same samples.
    """
    if len(data) == FRAME_WIDTH * 2 * FRAME_HEIGHT * 3:
        row = FRAME_WIDTH * 6
        return b"".join(
            b"".join(
                data[y * row + x * 6 : y * row + x * 6 + 3] for x in range(FRAME_WIDTH)
            )
            for y in range(FRAME_HEIGHT)
        )
    if len(data) != FRAME_WIDTH * FRAME_HEIGHT * 3:
        raise ValueError(f"unexpected frame size: {len(data)} bytes")
    return data


def golden_palette(golden: bytes) -> str:
    """Identify the palette a golden was saved with, from the golden alone."""
    values = Counter(golden)
    off_grid = sum(
        count
        for value, count in values.items()
        if min(abs(value - k * 16) for k in range(17)) > 2
        and min(abs(value - k * 17) for k in range(16)) > 2
    )
    return "adjusted" if off_grid / max(len(golden), 1) > OFF_GRID_SHARE else "plain"


@cache
def adjusted_rgb(colour: int) -> tuple[int, int, int]:
    """vAmiga's older adjusted palette entry for a 12-bit colour."""
    r, g, b = (colour >> 4) & 0xF0, colour & 0xF0, (colour << 4) & 0xF0
    y = 0.299 * r + 0.587 * g + 0.114 * b
    u = -0.147 * r - 0.289 * g + 0.436 * b
    v = 0.615 * r - 0.515 * g - 0.100 * b
    saturation, contrast, brightness = 51 / 50, 107 / 100, 21 - 50.0
    u, v = u * saturation * contrast, v * saturation * contrast
    y = y * contrast + brightness

    def clamp(channel: float) -> int:
        return int(max(min(channel, 255.0), 0.0))

    return clamp(y + 1.140 * v), clamp(y - 0.396 * u - 0.581 * v), clamp(y + 2.029 * u)


def frame_index(gx: int, gy: int, dx: int = 0) -> int | None:
    """Byte offset in the Emu198x frame of golden pixel (gx, gy), if inside."""
    ex = gx + (TEXTURE_X // 4 - FRAME_HPOS_ORIGIN) * 4 + dx
    ey = (gy + TEXTURE_Y - FRAME_VPOS_ORIGIN) * 2
    if 0 <= ex < FRAME_WIDTH and 0 <= ey < FRAME_HEIGHT:
        return (ey * FRAME_WIDTH + ex) * 3
    return None


def compare(
    frame: bytes,
    golden: bytes,
    cutout: Sequence[int] = FULL_CUTOUT,
    dx: int = 0,
) -> Comparison:
    """Compare a frame with a golden inside the script's screenshot cutout."""
    if len(golden) != GOLDEN_WIDTH * GOLDEN_HEIGHT * 3:
        raise ValueError(f"unexpected golden size: {len(golden)} bytes")
    palette = golden_palette(golden)
    x1, y1, x2, y2 = cutout
    differing: set[tuple[int, int]] = set()
    compared = 0
    for gy in range(GOLDEN_HEIGHT):
        if not y1 <= gy + TEXTURE_Y < y2:
            continue
        for gx in range(GOLDEN_WIDTH):
            if not x1 <= gx + TEXTURE_X < x2:
                continue
            ei = frame_index(gx, gy, dx)
            if ei is None:
                continue
            compared += 1
            gi = (gy * GOLDEN_WIDTH + gx) * 3
            drawn = tuple(frame[ei + k] // 17 for k in range(3))
            if palette == "adjusted":
                expected = adjusted_rgb(drawn[0] << 8 | drawn[1] << 4 | drawn[2])
                same = all(
                    abs(expected[k] - golden[gi + k]) <= ADJUSTED_TOLERANCE
                    for k in range(3)
                )
            else:
                same = all(
                    min(15, (golden[gi + k] + 8) // 16) == drawn[k] for k in range(3)
                )
            if not same:
                differing.add((gx, gy))
    return Comparison(len(differing), compared, palette, frozenset(differing))


def crop(frame: bytes, dx: int = 0) -> bytes:
    """The golden-sized window of a frame, for side-by-side images."""
    out = bytearray()
    for gy in range(GOLDEN_HEIGHT):
        for gx in range(GOLDEN_WIDTH):
            ei = frame_index(gx, gy, dx)
            out += frame[ei : ei + 3] if ei is not None else b"\x40\x40\x40"
    return bytes(out)
