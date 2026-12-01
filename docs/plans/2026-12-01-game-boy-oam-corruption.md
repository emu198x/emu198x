# Restore DMG OAM corruption at the existing clock resolution

1. Verify the nine external Blargg ROM hashes against the fixture manifest. Replay the suite in Emu198x and SameBoy and pin the pre-update SM83 address with the CPU guest.
2. Extend the published SM83 core in its scheduling paths and the PPU in its scan timing path. Verify old-address, quiet-cycle and scan-boundary controls against the guest and reference traces.
3. Route CPU address activity through the existing M-cycle loop in the shared Game Boy board. Verify write-like events and direct read events against the intact ROMs.
4. Persist the extra state in the runtime's version 5 snapshot and keep readers for versions 3 and 4. In the runtime tests, resume from the middle of an address event and verify OAM against uninterrupted execution.
5. Replay the original aggregate, standalone ROMs and existing timing suites with `crates/runtime-nintendo-game-boy/tests/phase2_verification.rs`. Check the intact seventh diagnostic separately because its text writer can overwrite guest code.
6. Release the chip crates and update the common board and runtime manifests and `Cargo.lock`. Repeat the ROM replay and snapshot tests with the published packages and `--locked`.
