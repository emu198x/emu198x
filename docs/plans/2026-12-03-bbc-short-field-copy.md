# Keep BBC Micro field copies within the scanned rows

Issue #2453 reports slow power-on frames before MOS configures the 6845.
Reproduce on the released executable, then count field copies and their
rows on the native core. Preserve the 6845, monitor and CPU schedule.

1. In `crates/common-acorn-bbc-micro/src/lib.rs`, keep the field swap and
   seed the next field from just the rows that the beam could have changed.
   Retain a full first copy after deserialisation so older saved buffers
   continue exactly as before.
2. In `crates/common-acorn-bbc-micro/src/tests.rs`, exercise one-line
   fields, interlace changes and a saved field where either buffer can hold
   unsynchronised rows. Verify the original full-copy output.
3. Replay power-on and a running program with the same ROMs and input on
   both builds. Compare frames, bus cycles, audio and restore results.
   Record copied bytes and frame durations independently of the speed
   of a CI runner. Run the BBC core and runtime tests before opening the PR.

## Verification

The board completes many one-line fields before MOS configures the 6845.
At each field boundary the old core copied the full 1,310,720-byte buffer.

| Model B replay | Bytes copied before | Bytes copied after |
| --- | ---: | ---: |
| Stock MOS and SAA5050 | 340,421,509,120 | 1,347,271,680 |
| RAM program changing screen memory with PSG output | 32,768,000 | 31,462,400 |

Each replay ran for 25 PAL frame intervals and restored a save after
interval 11. Every fifth checkpoint matched for CPU bus traffic, the
display buffer, audio samples and the serialized machine state.

On the same Apple Silicon Mac, bare MOS in the published v0.50.0
executable ran 100 headless frames in 6.94 s. The candidate took 0.26 s.
Both executables produced the same PNG, WAV and JSON report at 5, 30 and
100 frames. The frame images show four colours after MOS configures video.

Omitting the last scanned line or the full first copy after restore made
the corresponding regression test fail. Both pass with the fix.
