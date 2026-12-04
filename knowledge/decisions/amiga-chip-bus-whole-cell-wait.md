# Amiga CPU chip-bus cycles refused by DMA wait a whole cell

Adopted 2026-12-03 for #2460. Before this, a 68000 chip-bus cycle that DMA
refused at its response point was polled again half a CCK later, in the
first half of the next cell. If that cell was free, the cycle completed on
time: the 68000 core ends a bus cycle at its fourth clock whenever the
response arrives by then, so the refusal cost nothing. Bitplane DMA with four
or fewer lowres planes therefore never slowed the CPU, and five or six planes
slowed it about half as much as they should.

Now a refused cycle can take a cell only at its own response point or a whole
number of cells later, and it then ends two clocks after the cell it took.
Each refusal costs one CCK.

## Hardware rule

A chip-bus memory cycle is one color clock, two 68000 clocks. The 1985
*Amiga Hardware Reference Manual*, chapter 6, says the 68000 "uses only the
even-numbered memory access cycles", but "some 68000 instructions do not
match perfectly with the allocation of even cycles and cause cycles to be
missed. If cycles are missed, the 68000 must wait until its next available
memory slot before continuing." Primary library identifier:
`reference/by-system/commodore-amiga/1985-amiga-hardware-reference-manual.txt`
(near line 8351).

A loop whose length is an odd number of CCKs alternates the parity of its
accesses from pass to pass. On odd passes its accesses fall on the odd cells
that lowres planes 1 to 4 fetch in, and each collision costs a whole cell.

FS-UAE (`custom.cpp`, `dma_cycle`: one `do_cck` per cell the bus is
allocated) and vAmiga (`Agnus::executeUntilBusIsFree`: adds
`DMA_CYCLES(delay)` wait states) both wait in whole cells. They are
implementation precedent, not the hardware authority.

## Evidence

The Amiga Fingerprint probe's INTREQR loop (`addq.l` / `btst` / `beq.s`, 17
CCKs a pass) on a stock 512K A500 with Kickstart 1.3, counting passes in 8
PAL frames from chip RAM (#2460, `emu198x/accuracy-corpora` at 98c3447):

| Display | 0.49.1 | This change (harness) | FS-UAE 3.2.35 | vAmiga 4.4.0 |
|---|---:|---:|---:|---:|
| All DMA off | 33,430 | 33,381 | 33,380 | 33,380 |
| Lowres, 1 plane | 33,426 | 32,575 | 32,576 | 32,576 |
| Lowres, 4 planes | 33,427 | 32,443 | 32,442 | 32,442 |
| Lowres, 5 planes | 31,261 | 29,109 | 29,108 | 29,108 |
| Lowres, 6 planes | 27,605 | 27,243 | 27,244 | 27,244 |
| Hires, 4 planes | 18,462 | 18,440 | 18,441 | 18,441 |

vAmiga shares no code with UAE. Its counts agree with FS-UAE's to within one
pass on every row, PAL and NTSC.

Real hardware settles it. The probe runs on real machines at the West
Midlands Amiga Group on 5 December 2026, and its results go on #2460. **Check
those readings against this record.**

## Open: six lowres planes

One row is still short. On the Fingerprint disk this change counts
27,242-27,243 passes on PAL against 27,244 from FS-UAE, WinUAE 6.0.3 and
vAmiga, and 21,909 on NTSC against 21,912-21,913 from FS-UAE, WinUAE 6.0.3
and Copperline. Every other row is within one pass. Moving the loop's start
through 13 CCK phases changes neither count, so this is not start-phase
spread. The NTSC check in `chip_bus_probe` fails on this row until the
difference is explained.

## Implementation

`chip_bus_cell_pacing` in `common-commodore-amiga/src/driver.rs` classifies a
pending chip-bus cycle by how many clocks it has waited since its response
point:

- at the response point it may take the current cell;
- a whole number of cells later it may take that cell, and the driver resets
  the cycle's count to the response point, so the core ends it two clocks
  later;
- between cells it waits without looking at the cell.

A long wait would saturate the 8-bit count and lose the cell phase, so a
refusal near saturation steps the count back one cell. Blitter slowdown still
counts consecutive refusals from the same count; see
[Blitter slowdown](amiga-single-slot-authority.md#blitter-slowdown).

Pacing applies only to a processor on the motherboard clock with no
accelerator bridge. The GVP A530 bridge paces its own motherboard slots. The
A1200's 68020 runs faster than the motherboard, and its chip-bus framing is
still open under #2437.

`crates/runtime-commodore-amiga/tests/chip_bus_probe.rs` runs the probe loop
in every display mode on `a500` and `a500-ntsc` and checks each count against
FS-UAE's to within one pass. The references start the loop from Kickstart,
at a different beam position, so one pass either way is expected.

## Frozen v67 baseline

Steve approved this on 2026-12-03. In `ocs_board_baseline`, every picture and
every audio packet, including timestamps, stays byte-exact on both the fresh
and restored paths. Two things changed:

- **Fresh path, first field.** The allowance the A530 cases already had now
  applies to every profile: the first field may end at a different CPU
  boundary, and every later field's clocks stay exact. In the interlaced
  debug cuts on the A1000, A500, A500 with A501, maxed A500 and A2000 that
  field now ends 40 system ticks later on PAL and 22 on NTSC. The A530 NTSC
  interlaced debug cut ends 18 ticks after the original.
- **Restored path, final save.** The checks are unchanged. Profiles without
  an accelerator still pass the full migration check, and the A530 keeps its
  existing allowance. The re-frozen long-field cases still match their stored
  final-save hash. Two of those hashes changed and were re-captured: the A1000
  NTSC WOM-locked progressive case and its debug cut. Their fields are
  byte-identical to the 2026-12-02 capture; only the guest CPU state in the
  final save differs (see `test-data/commodore-amiga/long-fields/README.md`).

The original v67 fixtures are not regenerated, for the reason given in
[amiga-chip-bus-register-wait.md](amiga-chip-bus-register-wait.md#frozen-v67-baseline).

## Related Documents

- [Amiga CPU register and slow-RAM cycles wait for chip-bus DMA](amiga-chip-bus-register-wait.md)
- [One Agnus DMA-slot authority per CCK](amiga-single-slot-authority.md)
- [Amiga non-interlaced fields are long fields while LOF is set](amiga-long-fields.md)
