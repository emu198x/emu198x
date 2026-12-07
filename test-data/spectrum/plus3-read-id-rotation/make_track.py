#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Generate an MFM track with nine sector IDs or no recorded IDs."""

import argparse
from pathlib import Path


def make_track(sector_ids: list[int]) -> bytes:
    sectors = len(sector_ids)
    disk = bytearray(256)
    magic = b"EXTENDED CPC DSK File\r\nDisk-Info\r\n"
    disk[:len(magic)] = magic
    disk[0x22:0x2E] = b"198x READ ID"
    disk[0x30:0x32] = bytes([1, 1])  # One cylinder, one head.
    disk[0x34] = 1 + 2 * sectors  # 256-byte header plus 512 bytes per sector.

    track = bytearray(256)
    magic = b"Track-Info\r\n"
    track[:len(magic)] = magic
    track[0x12:0x18] = bytes([0, 2, 2, sectors, 0x2A, 0xE5])
    for slot, sector in enumerate(sector_ids):
        start = 0x18 + 8 * slot
        track[start:start + 8] = bytes([0, 0, sector, 2, 0, 0, 0, 2])
    payload = b"".join(bytes([sector]) * 512 for sector in sector_ids)
    return bytes(disk + track) + payload


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("path", type=Path)
    layout = parser.add_mutually_exclusive_group()
    layout.add_argument("--empty", action="store_true", help="write a track with no sector IDs")
    layout.add_argument("--ids", help="nine distinct sector IDs in recorded order, comma separated")
    args = parser.parse_args()
    sector_ids = [] if args.empty else list(range(1, 10))
    if args.ids is not None:
        try:
            sector_ids = [int(value) for value in args.ids.split(",")]
        except ValueError:
            parser.error("--ids requires comma-separated integers")
        if len(sector_ids) != 9 or len(set(sector_ids)) != 9 or not all(
            1 <= sector <= 255 for sector in sector_ids
        ):
            parser.error("--ids requires nine distinct IDs from 1 to 255")
    with args.path.open("xb") as output:
        output.write(make_track(sector_ids))
