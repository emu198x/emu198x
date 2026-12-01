# Spectrum CSW v1 playback

[Emu198x #1739](https://github.com/emu198x/emu198x/issues/1739) stays open for CSW v2. BBC Micro and Electron have their own integration issues.

1. Record the Ramsoft CSW specification in the shared reference library. Check the CSW v1 layout, pulse encoding and polarity against the specification and compare with the vendored libspectrum and SpecIde readers.
2. Implement an allocation-free v1 layout reader in the agreed home. Test both versions, short and extended pulse lengths, invalid headers and truncated data. Verify that a decoded recording can be written back byte for byte.
3. Adapt the decoded runs to the caller’s clock in `emu198x-tape-playback/src/csw.rs`. Test the initial signal, cumulative fractional timing, sub-tick edges, and bounded expansion using the real player.
4. Prepare a reproducible 44.1 kHz CSW fixture under `test-data/sinclair/zx-spectrum/csw/` based on the existing PZX marker program. Extend `crates/emu198x-spectrum/tests/script_load_pzx.rs` and reproduce the mount failure on the current runtime.
5. Route CSW through the Spectrum tape clock in `crates/runtime-sinclair-zx-spectrum/src/runtime.rs`. Expose CSW in the Spectrum CLI and in `crates/emu198x-shell/src/asset.rs`. Test that a rejected recording preserves the mounted tape.
6. Verify the fixture on stock 48K and 128K ROMs with `cargo test --release --locked -p emu198x-spectrum --test script_load_pzx -- --ignored`. Assert the loaded program writes its marker and snapshot restore reproduces the tape position and write. Run focused unit tests, formatting, Clippy and GitHub CI.
