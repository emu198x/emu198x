#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""Generate an MFM track with nine sector IDs or no recorded IDs."""

import argparse
from pathlib import Path


def make_track(sectors: int) -> bytes:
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
    for sector in range(1, sectors + 1):
        start = 0x18 + 8 * (sector - 1)
        track[start:start + 8] = bytes([0, 0, sector, 2, 0, 0, 0, 2])
    payload = b"".join(bytes([sector]) * 512 for sector in range(1, sectors + 1))
    return bytes(disk + track) + payload


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("path", type=Path)
    parser.add_argument("--empty", action="store_true", help="write a track with no sector IDs")
    args = parser.parse_args()
    with args.path.open("xb") as output:
        output.write(make_track(0 if args.empty else 9))
