# Verify the 128K interrupt and raster anchors

[Emu198x #2518](https://github.com/emu198x/emu198x/issues/2518) records a two-T-state difference between a FUSE raster coordinate and the 128K interrupt comparison.

1. Trace the `/INT` pin and the first fetch in `machine-sinclair-zx-spectrum-128k`, and verify the Z80 deadline with the interrupt integration test.
2. Run the FUSE floating-bus sweep at the measured pattern origin and its neighbouring offsets. Compare the physical fetch, the FUSE raster label and the Float128K guest probe.
3. Record which observations still disagree. Change the oracle or documentation only where the current replay and its controls support the change.
