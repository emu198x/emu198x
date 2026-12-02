# Oric cassette recording in the Emu198x app

Engineering-frontier follow-up for [#342](https://github.com/emu198x/emu198x/issues/342).

1. Check the headless Oric app with the old locked crates and reproduce refusal of the shared export command.
2. Update the Oric app and browser fleet to the published machine and runtime crates in their manifests and `Cargo.lock`.
3. Use the real app with the stock ROM to save a known memory block, take a mid-capture snapshot, and export the TAP. Resume in a separate app invocation and compare the export. Load the actual file with the stock ROM in a fresh app and compare the RAM bytes. Check that an occupied destination stays byte-identical.
4. Run the Oric app tests and browser compile check, then follow GitHub CI through integration.

## Qualification

With the old locked crates the Atmos app rejected `export_media`. Its version-8 snapshot restored with the published machine and runtime crates at 0.48.9 and retained the original RAM bytes.

With the new crates, the stock Atmos ROM saved a 16-byte block. The app exported a 287-byte TAP. A separate invocation restored a version-9 snapshot from during the save and produced a byte-identical TAP. A fresh app loaded the exported file via the stock ROM and recovered the full block. Export to a path occupied by the mounted source failed and preserved its bytes.

All 13 Oric app tests passed. The Oric browser fleet target checked successfully for `wasm32-unknown-unknown`.
