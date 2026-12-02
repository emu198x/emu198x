"""Generate a BBC CFS marker block as a 48 kHz CSW 2.00 Z-RLE tape."""

from binascii import crc_hqx
from pathlib import Path
from struct import pack
from zlib import compress

MARKER = bytes.fromhex("6d 2a 9f 53 04 7b b1 ec 1d a8 50 d7 2c 46 91 fe")
LOAD_ADDRESS = 0x1900
LEADER_CYCLES = 12_000


def block() -> bytes:
    # BBC Micro Advanced User Guide, section 16.10. CRCs exclude the sync byte.
    header = b"MARKER\0" + pack("<IIHHBI", LOAD_ADDRESS, LOAD_ADDRESS, 0, len(MARKER), 0x80, 0)
    return b"*" + header + pack(">H", crc_hqx(header, 0)) + MARKER + pack(">H", crc_hqx(MARKER, 0))


def recording() -> bytes:
    # Use unequal halves to exercise sampled edges. The full cycles are still
    # exactly 20 samples at 2400 Hz and 40 samples at 1200 Hz.
    tone = bytes([9, 11])
    zero = bytes([18, 22])
    one = tone * 2
    runs = bytearray(tone * LEADER_CYCLES)
    for byte in block():
        runs.extend(zero)
        for bit in range(8):
            runs.extend(one if byte & (1 << bit) else zero)
        runs.extend(one)
    runs.extend(tone * 600)
    header = b"Compressed Square Wave\x1a\x02\x00"
    header += pack("<IIBBB16s", 48_000, len(runs), 2, 1, 0, b"198x replay")
    return header + compress(runs, level=9)


if __name__ == "__main__":
    Path(__file__).with_name("marker.csw").write_bytes(recording())
