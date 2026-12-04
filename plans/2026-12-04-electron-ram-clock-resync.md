# Align the Electron's 1 MHz RAM accesses

1. In `crates/machine-acorn-electron/src/lib.rs`, run a real 6502 RAM read at both 2 MHz clock phases, during mode 4 display and mode 0 horizontal blanking. Confirm the odd phase is currently one tick short.
2. Use the existing master tick count to align RAM accesses outside the display-fetch halt. The Electron Advanced User Guide §15.3.2 specifies 1 or 1.5 µs for the transition. Elkulator's standard ULA waits an extra 2 MHz tick on the odd phase. Keep this correction to physical DRAM.
3. Run formatting, Clippy, machine, runtime and launcher tests. Replay stock ROM cassette and Plus 3 paths to catch timing regressions.
