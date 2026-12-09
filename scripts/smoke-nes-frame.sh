#!/usr/bin/env bash
# The NES package's frame test, run for each package by the shared
# binary-release workflow's `package-exercise` input (and by test-linux-packages.yml).
#
# usage: smoke-nes-frame.sh PACKAGE BIN_DIR FIXTURE_DIR
#
# It used to be part of the package smoke test. Only emu198x-nes is exercised here;
# every other package exits at once, and still checks native loading elsewhere.
set -euo pipefail
package=$1
package_bin=$2
fixture_dir=$3
[ "$package" = emu198x-nes ] || exit 0
# NES needs no external firmware: exercise a real frame using a tiny NROM
# cartridge authored here.
python3 - "$fixture_dir/smoke.nes" <<'PY'
from pathlib import Path
import sys
header = b'NES\x1a' + bytes([1, 1]) + bytes(10)
prg = bytearray(16384)
prg[:3] = bytes([0x4c, 0x00, 0x80])  # JMP $8000
prg[-6:] = bytes([0x00, 0x80]) * 3   # NMI, reset and IRQ vectors
Path(sys.argv[1]).write_bytes(header + prg + bytes(8192))
PY
printf '[{"action":"run_frames","frames":2}]\n' > "$fixture_dir/script.json"
"$package_bin/$package" --headless --rom "$fixture_dir/smoke.nes" --script "$fixture_dir/script.json" --screenshot "$fixture_dir/frame.png" > "$fixture_dir/report.json"
python3 - "$fixture_dir" <<'PY'
import json
from pathlib import Path
import struct
import sys
root = Path(sys.argv[1])
report = json.loads((root / 'report.json').read_text())
assert report['time'] > 0 and report['cartridge_loaded'] is True, report
image = (root / 'frame.png').read_bytes()
assert image[:8] == b'\x89PNG\r\n\x1a\n'
assert struct.unpack('>II', image[16:24]) == (256, 240)
PY
