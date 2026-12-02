# Acorn Electron CSW playback

[Emu198x #401](https://github.com/emu198x/emu198x/issues/401) tracks Electron cassette formats and recording. This change covers standalone CSW playback through the existing cassette slot.

1. Run the stock-ROM UEF replay in `crates/machine-acorn-electron/tests/tape_load.rs`. Add CSW mount, reset, and invalid-media checks in `crates/runtime-acorn-electron/tests/cassette.rs`. Reuse the BBC's synthetic CSW marker for a stock Electron ROM replay with a snapshot taken during the carrier. Confirm the baseline rejects CSW.
2. Recognise CSW in `crates/runtime-acorn-electron/src/runtime.rs` and decode it with the shared Acorn cassette reader before replacing the mounted tape. Verify the stock ROM loads all marker bytes before and after snapshot restore. Rerun the UEF replay.
3. Run the Electron runtime and shared cassette tests, formatting, and Clippy. Open one playback PR and keep #401 open for recording and UEF export.
