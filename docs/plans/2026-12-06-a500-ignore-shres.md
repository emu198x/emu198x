# OCS A500 ignores SHRES in BPLCON0

1. Replay vAmigaTS ddf1sh and ddf2sh on the A500 with A501 and stock Kickstart 1.3. Use the unmodified disks at vAmigaTS 119af0adc097a93ce5b6d3bfd30f72efd44f0fa8. Compare the lores-band vertical column continuity with the A500 hardware photos.
2. Take the published Denise and Agnus patch versions through Cargo.lock. Verify both disk replays again with those packages and run the affected Amiga workspace tests.
3. Record the before and after results and merge only after CI passes.

## Evidence

Both disks draw uninterrupted black columns through the lores bands in the Rev 5 A500 photos. On Emu198x `6116cc133`, the same columns split when the Copper sets BPLCON0 bit 6. Clearing just that bit in the two Copper writes on each disk restores the columns. [ddf1sh A500 photo](https://github.com/dirkwhoffmann/vAmigaTS/blob/119af0adc097a93ce5b6d3bfd30f72efd44f0fa8/Denise/Modes/superhires/ddf1sh/ddf1sh_A500_OCS5.JPG) · [ddf2sh A500 photo](https://github.com/dirkwhoffmann/vAmigaTS/blob/119af0adc097a93ce5b6d3bfd30f72efd44f0fa8/Denise/Modes/superhires/ddf2sh/ddf2sh_A500_OCS5.JPG)

The regression compares each original disk against its bit-cleared control at PAL field 450. With the previous crates, 41,472 pixels differ for ddf1sh and 76,032 for ddf2sh. The regression requires zero pixel differences with the fixed crates.

Put the original `ddf1sh.adf` and `ddf2sh.adf` from the pinned [vAmigaTS fixtures](https://github.com/dirkwhoffmann/vAmigaTS/tree/119af0adc097a93ce5b6d3bfd30f72efd44f0fa8/Denise/Modes/superhires) and Kickstart 1.3 as `kick13.rom` in one directory. The test checks the SHA-256 of each input and makes both controls in memory.

```sh
EMU198X_OCS_SHRES_FIXTURES=/path/to/fixtures \
  cargo test --locked --release -p runtime-commodore-amiga --test ocs_superhires -- --ignored
```
