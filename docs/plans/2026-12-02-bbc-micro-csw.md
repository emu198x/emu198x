# BBC Micro CSW playback

[Emu198x #386](https://github.com/emu198x/emu198x/issues/386) tracks playing
standalone CSW through the BBC cassette slot. The MOS should read the cassette
through its existing motor, carrier and ACIA path.

1. Run the existing UEF guest LOAD in `crates/machine-acorn-bbc-micro/tests/tape_load.rs` as the baseline. Add a BBC runtime replay in `crates/runtime-acorn-bbc-micro/tests/cassette.rs` whose synthetic tape holds known data and whose guest LOAD checks RAM. Verify the runtime rejects it on the baseline.
2. Use the published `format198x-csw` codec in `crates/common-acorn-cassette`. Extend the waveform and receiver in `src/pulse.rs` and `src/receiver.rs` to preserve sampled durations and initial level. Keep the existing snapshot representation readable. Check conversion timing, framing, and resume inside a run.
3. Wire CSW recognition into the BBC cassette slot in `crates/runtime-acorn-bbc-micro/src/runtime.rs`. Decode before replacing the mounted tape. Qualify standalone CSW v1, RLE and Z-RLE v2, and check malformed input and reset behaviour. Verify both CSW and UEF actually reach the guest through the BBC's motor and ACIA.
4. Run shared cassette, BBC runtime, and UEF regressions and Clippy. Push a single BBC pull request with the guest replay results. Electron runtime integration is tracked separately in #401.
