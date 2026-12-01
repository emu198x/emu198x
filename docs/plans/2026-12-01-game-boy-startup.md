# Game Boy startup and capture

1. Reproduce the capture failure in `crates/emu198x-game-boy/src/app.rs` with optional DMG firmware present. Read the report cartridge's initial CPU state with normal firmware discovery and with an empty home.
2. Add `--skip-boot-rom` to the native launcher in `app.rs` and carry the selection through profile switching in `ui.rs`. Use the existing skipped-boot runtime and snapshot policy.
3. Run the original capture test with local firmware present. Assert the post-boot PC, stack pointer and HL through MCP, and check that the report cartridge executes.
