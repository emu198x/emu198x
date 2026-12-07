# Qualify the +3 Read ID rotational gap

[Emu198x #2520](https://github.com/emu198x/emu198x/issues/2520) covers rotational and ID-search timing. The [Read ID clocking issue](https://github.com/emu198x/emu198x/issues/1922) defines the boundary between the digital result contract and a future clocked controller.

1. Generate one 9-sector EDSK track with recorded MFM IDs 1–9. Start the +3 disk motor at a known time, leave it running, and issue one MFM Read ID after each of three delays in separate resets.
2. Capture result-ready latency and the seven result bytes in MAME's +3 and the Emu198x +3. Include a full-revolution control.
3. Record the smallest reproducible difference. Keep controller changes within the clock, compatibility and image-evidence constraints from #1922.

The [fixture and replay results](../../test-data/spectrum/plus3-read-id-rotation/README.md) record the reference and Emu198x observations.
