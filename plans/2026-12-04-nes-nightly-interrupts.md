# Run the NES CPU interrupt ROMs nightly

- Reproduce all six `cpu_interrupts_v2` verdicts in `crates/common-nintendo-nes/tests/nes_sweep.rs` using the pinned local corpus. Accept an explicit `NES_BLARGG_ROOT` as the legacy NES harness already does. Verify an incomplete fixture fails.
- Record source, checksums and the replay in `test-data/`. Stage only the six ROMs and the provenance README in the private accuracy store, then download the uploaded asset and re-check the contents.
- Add a nightly job in `.github/workflows/nightly-accuracy.yml` using the existing preflight and Rust tooling. Verify that the named test actually runs and that all six ROMs report a pass.
