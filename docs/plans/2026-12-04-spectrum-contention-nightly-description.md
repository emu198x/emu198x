# Correct the Spectrum 48K nightly contention description

Emu198x #2517 repeats the nightly workflow's description of two withheld
runs on port `$40FF` as a timing defect. Adjacent lookups can merge into
one run. The port's contention cost is covered by the separate FUSE oracle.

1. Run `legacy_spectrum_48k_io_contention_oracle` with the stock 48K ROM.
   Check the `$40FF` row and run the same test with the scoring origin
   shifted by one T-state to check that the ratchet catches a mismatch.
2. Correct the comment in `.github/workflows/nightly-accuracy.yml` to
   identify the two measurements and the test that gates timing. Run
   `actionlint` on the workflow.

On main at `bfbaf2067`, the oracle agreed with FUSE on all 297,223 samples,
including all 54,531 contended odd-port samples. With
`EMU198X_IO_ORACLE_OFFSET=14335` (one T-state later than the measured
origin), the same test failed with 76,807 mismatches. Workflow lint passed.
