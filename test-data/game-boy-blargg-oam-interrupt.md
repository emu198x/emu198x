# Game Boy Blargg OAM and interrupt-time verification

The DMG runtime passes the original OAM aggregate, including all eight internal
cases, and standalone ROMs 1–6 and 8. The original standalone ROM 7 leaves its
signed cartridge-RAM status at `0x80` after 3,600 frames. SameBoy shows the same
reporting limit. The Game Boy Color runtime passes the full `interrupt_time`
ROM at normal and double speed.

## Corpus identity and rights

Source: [retrio/gb-test-roms](https://github.com/retrio/gb-test-roms/tree/c240dd7d700e5c0b00a7bbba52b53e4ee67b5f15),
revision `c240dd7d700e5c0b00a7bbba52b53e4ee67b5f15`. Each local ROM was
compared byte-for-byte with the pinned upstream file on 2026-10-11.
No ROM or third-party source is bundled. Use external storage under the
[test-ROM policy](../decisions/test-rom-policy.md).

| Relative path | Bytes | SHA-256 |
| --- | ---: | --- |
| `oam_bug/oam_bug.gb` | 65536 | `21f0e7af73e525d14ca242ba28f97d4d381a40a61b3466dd6b4cae3e502e1ea1` |
| `oam_bug/rom_singles/1-lcd_sync.gb` | 32768 | `abc303a2c644528cbcf36e83f8020cad17fdb6abdf42940533c4f6c8830c530a` |
| `oam_bug/rom_singles/2-causes.gb` | 32768 | `3f9c0db75222aae7c47382fe814b3806735b9ef76c791c6c26985b55c82235b9` |
| `oam_bug/rom_singles/3-non_causes.gb` | 32768 | `33e474075def3c025ff7990af82f1effb31e83617fb88aa1ee401976c35b8978` |
| `oam_bug/rom_singles/4-scanline_timing.gb` | 32768 | `5527c97665c3ad5474e5bda53a7e8e629bb1d0cb8ec54e6a1b42946dc9835ec7` |
| `oam_bug/rom_singles/5-timing_bug.gb` | 32768 | `ca3500d92e77883a09e5bc560046ed3471ab362eca550689cd38a944dc558e4f` |
| `oam_bug/rom_singles/6-timing_no_bug.gb` | 32768 | `e5ea594ddc7ad9a0e3063c3d6b050a2a10239cd43a23012551d4985c3712ea70` |
| `oam_bug/rom_singles/7-timing_effect.gb` | 32768 | `b4bb86462a5701155d92ea7dafe826cbffae6faec2c48c10feef0a5f78154d6c` |
| `oam_bug/rom_singles/8-instr_effect.gb` | 32768 | `11b372a91f65dd3bd2570aafc6f26e201fc0f05955ba3bb57f4c17cd642f7b2d` |
| `interrupt_time/interrupt_time.gb` | 32768 | `1a8f8f3bc609a92a5838214c00906c81e7cc77b3b9a63be5a1ec6d513f234929` |

## Reproduce

Set `EMU198X_GB_BLARGG_ROOT` to the directory containing `oam_bug/` and
`interrupt_time/`. The OAM verdict gate requires the fixtures and status zero
on all eight ROMs that issue a verdict. The standalone seventh ROM has its own
bounded check of the signed RAM report.

```sh
export EMU198X_GB_BLARGG_ROOT=/path/to/blargg
cargo test --release -p emu198x-runtime-nintendo-game-boy --test phase2_verification blargg_oam_bug_passes_aggregate_and_all_singles -- --ignored --exact --nocapture
cargo test --release -p emu198x-runtime-nintendo-game-boy --test phase2_verification blargg_interrupt_time_normal_speed_passes -- --ignored --exact --nocapture
cargo test --release -p emu198x-runtime-nintendo-game-boy --test phase2_verification blargg_interrupt_time_full_rom_passes -- --ignored --exact --nocapture
```

All three commands should exit with status **0**. The second command runs on
DMG and checks the normal-speed rows. The third runs on CGB and requires the
four measured rows and the ROM's pass verdict.

## CGB interrupt replay — 2026-12-04

The unmodified ROM reached `Passed` at frame 29 with these rows:

```text
00 00 00
00 08 0D
01 00 00
01 08 0D
```

The first field selects normal or double speed, the second is the interrupt
request and the third is the elapsed M-cycle count. The older full test booted
on DMG, where the last two rows repeat the normal-speed measurements and the
ROM reports `Failed`. The CGB runtime shipped in [#2076](https://github.com/emu198x/emu198x/pull/2076).

## OAM replay — 2026-12-01

The aggregate reached status zero at frame 808 and reported `01:ok` through
`08:ok`. Standalone ROMs 1–6 and 8 reached status zero at frames 26, 83, 77,
47, 47, 64, and 230. The intact standalone ROM 7 began its timing dump and
remained pending through the bound. The replay used the hashes listed above.
This change covers the regular DMG OAM scan and runs on the DMG ABC profile.

The CPU contributes the pre-update increment or decrement address and the PPU
contributes the row on the bus at the start of that M-cycle. The first writable
row appears before the line counter rolls over. Write-like access mixes the
first word and copies the last three words from the preceding row. A read can
also modify earlier rows, with the affected words depending on the scanned row.
[Blargg OAM description](https://github.com/retrio/gb-test-roms/blob/c240dd7d700e5c0b00a7bbba52b53e4ee67b5f15/oam_bug/readme.txt),
[Pan Docs](https://gbdev.io/pandocs/OAM_Corruption_Bug.html),
[SameBoy DMG bus implementation](https://github.com/LIJI32/SameBoy/blob/208ba4afabffab9edde416f2dbb8ae459e34adb8/Core/memory.c).

The intact seventh ROM's text writer can overrun cartridge RAM and overwrite
its own work-RAM code. The aggregate's internal case 7 supplies the verdict
for the same corruption test.

The CPU stays on M-cycles. Runtime snapshots write version 5 with the pending
CPU address, and still read versions 3 and 4. A saved M-cycle is replayed
against uninterrupted execution to verify that both runs modify the same OAM.

## Result ledger — 2026-10-11

Hardware code base: `5d61f256b4ab5da068abd5006eaeee106dee28f8`.
The harness changes observation only. Frame counts below are runtime advances
of 17,556 M-cycles, not a comparison with the reference's frame calls.

| OAM case | Frame | Status | Final report |
| --- | ---: | ---: | --- |
| aggregate | 561 | 2 | 01:ok 02:02 03:ok 04:03 05:02 06:ok 07:01 08:02 |
| 1-lcd_sync | 26 | 0 | Passed |
| 2-causes | 31 | 2 | LD DE,$FE00 : INC DE |
| 3-non_causes | 77 | 0 | Passed |
| 4-scanline_timing | 37 | 3 | INC DE at first corruption |
| 5-timing_bug | 32 | 2 | Should corrupt at beginning of first scanline |
| 6-timing_no_bug | 64 | 0 | Passed |
| 7-timing_effect | 255 | 1 | 00000000; Failed |
| 8-instr_effect | 44 | 2 | INC/DEC rp pattern is wrong |

OAM accuracy follow-up: [#1728](https://github.com/emu198x/emu198x/issues/1728).
The signed cartridge-RAM status takes precedence over text; the harness now
retains the final text rather than only the initially printed title.

`interrupt_time` finishes at frame 29. Its visible console reports:

```text
00 00 00
00 08 0D
00 00 00
00 08 0D
7F8F4AAF
Failed
```

The author's [source](https://github.com/retrio/gb-test-roms/blob/c240dd7d700e5c0b00a7bbba52b53e4ee67b5f15/interrupt_time/interrupt_time.s)
requires CGB and measures speed, interrupt request, then elapsed M-cycles.
The first two rows prove the normal-speed zero/13-cycle pair, including
interrupt dispatch plus vector JP and RET. They do not prove the full ROM
passes. This DMG replay repeats the normal-speed values on the last two rows.
The CGB replay above covers speed switching.
This binary emits no observed serial/cartridge-RAM report. The harness reads
its visible ASCII tile console, including vertical scroll, and requires a
title and terminal verdict. Guest ROM bytes and RAM are never patched.

## Reference and validation limits

SameBoy `208ba4afabffab9edde416f2dbb8ae459e34adb8`, built from an unchanged
source archive and booted using its own boot ROMs, passes the OAM aggregate
and standalone 1–6 and 8 on DMG-B. Standalone 7 does not reach a verdict within
3,600 frame calls; it is not counted as passed. DMG-B matches the interrupt
output above; CGB-E reports speed 01 in the last two rows and passes.

This is software/reference evidence, not a physical-hardware measurement.
The primary observation record is the project's own measurements (unpublished)
of the Blargg OAM and interrupt-time test ROMs.
Full logs and the reference host are retained with the
[docs plan](https://github.com/emu198x/docs/blob/main/plans/2026-10-11-game-boy-blargg-oam-interrupt.md).
The local knowledge overview also records these results.
