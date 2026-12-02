# Acorn Electron cassette recording

[Emu198x #401](https://github.com/emu198x/emu198x/issues/401) tracks Electron cassette recording and export. Playback was qualified in #2432.

1. Boot the stock OS and BASIC in the headless Electron. Write a known byte pattern into RAM and issue the stock OS's `*SAVE`. Observe the cassette status and verify that the baseline cannot export the recording.
2. Model the cassette output register and transmit-empty interrupt at the 2 MHz master clock in `crates/machine-acorn-electron/src/lib.rs` and its cassette output module. Cover output timing, gating, and interruption with synthetic firmware tests. Compare against the Electron Service Manual, Advanced User Guide chapter 14, Elkulator's `writeula` and `polltape`, and the stock ROM’s writes.
3. Encode supported 1200-baud CUTS signals in `crates/format-acorn-uef/src/encode.rs` through the existing Format198x chunk writer. Offer explicit `tape-1` / `uef` export in `crates/runtime-acorn-electron/src/runtime.rs` and `profiles.rs`. Refuse unfinished or unsupported output. Exercise the shell's new-path writer.
4. In `crates/runtime-acorn-electron/src/snapshot.rs`, save the live transmitter and recording in version 6 and retain the version-5 reader. Test the legacy wire layout and restore inside a CUTS frame in `crates/runtime-acorn-electron/tests/snapshot_roundtrip.rs`. Extend the stock-ROM replay in `tests/cassette.rs` to restore during a recording. Compare the continued exports and reopen the actual UEF file in a fresh stock-ROM runtime. Verify all known bytes after `*LOAD`, and rerun the existing UEF and CSW replay tests.
5. Run the affected crates' suites, formatting, and Clippy. Push a single pull request for cassette recording and export.
