"""Write the Spectrum replay fixture as CSW 1.01 from pzx2wav's 8-bit WAV."""

import sys
import wave
from itertools import groupby
from pathlib import Path
from struct import pack


def convert(source: Path, destination: Path) -> None:
    with wave.open(str(source)) as recording:
        if (recording.getnchannels(), recording.getsampwidth()) != (1, 1):
            raise ValueError("expected mono unsigned 8-bit PCM")
        rate = recording.getframerate()
        samples = recording.readframes(recording.getnframes())

    initial_high = samples[0] >= 128
    output = bytearray(b"Compressed Square Wave\x1a\x01\x01")
    output.extend(pack("<HBB3x", rate, 1, initial_high))
    for _, run in groupby(samples, key=lambda sample: sample >= 128):
        length = sum(1 for _ in run)
        output.extend(bytes([length]) if length <= 255 else pack("<BI", 0, length))
    destination.write_bytes(output)


if __name__ == "__main__":
    convert(Path(sys.argv[1]), Path(sys.argv[2]))
