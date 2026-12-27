# Native replay pilot

Run from the workspace root with Python 3.10+ and the pinned Rust toolchain.
For a shell change use two platform checkouts and a disposable Emu198x worktree.
Cargo updates the lockfile for path overrides. Keep the same lockfile as the
starting point for both builds. Verify that the only new resolution is the
local shell and that Cargo compiled it from the intended checkout.

```sh
set -eu
cp Cargo.lock /tmp/replay-start.lock
for side in before after; do
  cp /tmp/replay-start.lock Cargo.lock
  shell=$(cd "../platform-$side/crates/emu198x-shell" && pwd)
  cargo build --release -p emu198x-catalogue --bin performance-replay \
    --config "patch.crates-io.emu198x-shell.path='$shell'"
  cp "${CARGO_TARGET_DIR:-target}/release/performance-replay" "/tmp/$side"
done
cp /tmp/replay-start.lock Cargo.lock
/tmp/before 30 7 >before.json
/tmp/after 30 7 >after.json
python3 scripts/compare-performance.py before.json after.json
```

Repeat in reverse order. Keep both JSON files with the build revisions,
lockfile, host and toolchain. Use odd repetition counts for the reported
middle sample. The comparator calculates the median from all samples.
No wall-clock threshold gates correctness.

## What the numbers mean

The firmware is the workload. Each image is generated from source and
identified by its xxHash64. The input schedule is empty. Each run starts
from reset. Spectrum boots into HALT or repeated border and beeper writes,
the BBC sets up its CRTC then loops or writes screen RAM and palette, and
NTSC NROM loops or updates the background colour. Idle describes CPU work,
not a promise of a uniform frame.

Each layer boots independently. Startup covers construction through the
first native frame, then three more frames warm up the machine. Each sample
is the average ns/frame for the next N frames. The core runs the machine
directly, the runtime uses null sinks, and capture runs HeadlessSession
one frame at a time. Each must reach the reference end time. The evidence
pass uses real capture sinks outside timing. Compare native and decoded
pixels, signal where emitted, audio sample bits and format, painted history
(zero-based), machine time and midpoint/final snapshot hashes. A fresh
runtime restores the midpoint and checks remaining RGBA, audio and time
plus final state. The extra Spectrum and BBC pass hashes CPU bus observations
including interrupt lines and checks that observation preserves output.
These hashes are regression checks within a build family, not hardware proof.

The NES runtime has no equivalent complete CPU bus observer. BBC emits no
signal here. Interactive presentation, WASM, instruction counts and whole-run
allocation counts are unavailable. This pilot cannot validate a NES CPU timing
optimisation on its own. The Spectrum negative control changes INC A to DEC A
at equal timing and requires both bus and colour divergence.

```sh
cargo test --locked -p emu198x-catalogue --bin performance-replay
```

For the allocation check, copy the same uniform-colour example to the
baseline shell as well. Build each in a separate target directory. On
Linux with glibc, run the release example under LD_PRELOAD=libmemusage.so
for each of spectrum, bbc and nes with 000 and 100 as the second argument.
Subtract heap totals and malloc counts, then divide by 100. Equal-length
arguments keep startup costs comparable. This isolates the scan, excluding
construction and ownership of the captured frame.
