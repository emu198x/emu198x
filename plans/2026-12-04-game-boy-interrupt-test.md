# Verify Blargg interrupt timing on Game Boy Color

Engineering-frontier work for #2515.

1. Reproduce the full interrupt test with the pinned stock fixture. Confirm which model the harness boots and retain the console verdict.
2. In `crates/runtime-nintendo-game-boy/tests/phase2_verification.rs`, select the model explicitly for interrupt timing. Keep the DMG check and run the full verdict on CGB. Require measured normal- and double-speed rows.
3. Update https://github.com/emu198x/nintendo-game-boy/blob/main/test-data/game-boy-blargg-oam-interrupt.md with measured results. Run the fixture-free harness and all three exact Blargg checks with verified upstream files. Without its fixture, the exact CGB test must fail.
4. Provide the ten pinned fixture files as `game-boy-blargg.tar.zst` in the existing private accuracy store, with a provenance README and a store checksum. Check the downloaded asset and the individual ROM hashes.
5. In `.github/workflows/nightly-accuracy.yml`, run the three named ignored tests for OAM, DMG interrupt timing and CGB interrupt timing. Assert that all three are registered before running the filter. Check the workflow with actionlint and exercise file verification with a damaged fixture.
