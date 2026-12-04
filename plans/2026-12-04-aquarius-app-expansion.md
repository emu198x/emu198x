# Aquarius 32 KiB in the native app

- Update the existing headless, MCP and window-startup checks in `crates/emu198x-mattel-aquarius/tests/firmware.rs` and `crates/emu198x-mattel-aquarius/src/ui.rs` to expect the full expansion. Run the headless test against 0.48.8 and confirm it reports the old 16 KiB cap.
- Update the two Aquarius dependency versions in `crates/emu198x-mattel-aquarius/Cargo.toml`, refresh their resolved versions in `Cargo.lock`, and correct the launch help in `crates/emu198x-mattel-aquarius/src/app.rs`.
- Run the full app tests and have stock BASIC on the built app size both expansions. Compare its MEMSIZ value for 16 KiB and 32 KiB.
