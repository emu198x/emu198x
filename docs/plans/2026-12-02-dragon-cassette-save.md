# Dragon cassette SAVE and CAS export

Engineering-frontier work for [#334](https://github.com/emu198x/emu198x/issues/334).

1. Use `crates/common-dragon/src/cassette_save_evidence.rs` to replay a stock Dragon BASIC save and observe timed PIA1 DAC changes inside the CA2 motor window. Verify the bit cells against the bytes in the recorded blocks.
2. Keep capture in `crates/common-dragon/src/cassette_recording.rs` and export through `crates/runtime-dragon/src/cassette_recording.rs` using the existing CAS codec. Add the approved version-3 appendix for active and completed recordings while retaining the version-2 reader.
3. Use `crates/runtime-dragon/tests/golden_basic.rs` for stock-ROM multi-block replay and the existing board fixtures for legacy snapshot compatibility. Qualify the app's shared `tape-1` export using a new CAS file, a fresh ROM load, and an occupied destination.

## Waveform evidence

*Inside the Dragon*, §8.4.4, describes one DAC sine cycle per bit at nominal 1,200 or 2,400 Hz. The vendored XRoar `src/dragon.c` uses PIA1 PA7–PA2 for cassette output and CA2 for the relay. The independent Emu198x probe sampled the pins at the bus write phase, before CAS conversion. [Inside the Dragon transcription](https://github.com/stevehill1981/198x/blob/main/reference/by-system/dragon-32/1983-inside-the-dragon.txt)

With the Dragon 32 ROM at SHA-256 `fc0e900bfec6b52f0f80ba1e65a4712808d2a411b5b00496639ef1a2152351f1`, keyboard-entered `CSAVEM"MARK",20480,20495,20480` produced 1,192 and 1,248 rising crossings in two motor windows. The high halves were 3,312 master ticks for one and 6,336 for zero. The low half varied with ROM bookkeeping. A 600-byte save produced a 60,064-tick rising-to-rising interval where the high half still identified the bit.

```sh
EMU198X_DRAGON32_ROM="$HOME/.emu198x/roms/dragon/dragon32.rom" \
  cargo test --release -p common-dragon stock_dragon32_csave_waveform -- --ignored
EMU198X_DRAGON32_ROM="$HOME/.emu198x/roms/dragon/dragon32.rom" \
  cargo test --release -p runtime-dragon --test golden_basic dragon32_real_rom_reloads_a_cas_exported_after_a_mid_save_restore
```

## Export qualification

- Dragon 32, Dragon 64 compatible BASIC, and Dragon 64 native BASIC each recovered all 16 bytes from a fresh `CLOADM`. A named `CLOAD` from the combined image ran a second program and printed `123`. For each configuration, restoring three in-flight snapshots produced byte-identical CAS files, and a completed snapshot exported the same file.
- Dragon 32 also saved 600 bytes as three data blocks of 255, 255 and 90 bytes. A fresh stock ROM reloaded all 600. The exported memory files were 303 bytes on the Dragon 32, 559 on both Dragon 64 modes and 899 for the 600-byte Dragon 32 save.
- The app refused an occupied destination and preserved the mounted source byte for byte. Export during an active motor window was refused. The recorder follows the guest relay and host deck control. Reset starts a new recording session while mounted input follows the existing reset path.
- The unmodified app's export action returned `operation export_media is not supported`. The new app restored an actual version-2 save made by that build and recovered the saved RAM. The committed version-2 board fixtures continue to verify exact legacy payloads, frames and audio.
