# Amiga CPU register and slow-RAM cycles wait for chip-bus DMA

Adopted 2026-12-02 for #2436 and #2437. Before this, a CPU cycle waited for
DMA only when it addressed chip RAM. Custom-register cycles (`$DFFxxx` and the
unbacked slow-RAM aperture's custom mirror) and slow ("ranger") RAM at
`$C00000` completed in any CCK, including one that bitplane, Copper or refresh
DMA held.

## Hardware rule

Agnus asserts DBR* for each DMA cycle, and that stops register cycles as well
as RAM cycles. The Agnus description in the Commodore *A500/A2000 Technical
Reference Manual* (1987) says: "During a device DMA cycle, the multiplexer
prevents the processor from doing a register access by asserting the DBR*
line." Primary library identifier:
`reference/by-system/commodore-amiga/commodore-amiga-a500-a2000-technical-reference-manual-1987-commodore-text.docling`.

Slow RAM shares the same gate. The *Amiga Hardware Reference Manual*, 3rd
edition, chapter 1, says: "Since slow memory is arbitrated by the same gate
that controls Chip memory, the custom chips can block processor access to slow
memory in the higher resolution video modes." Primary library identifier:
`reference/by-system/commodore-amiga/amiga-hardware-reference-manual-3rd-edition.txt`.

The A2000 board PAL equations in the same Technical Reference Manual agree:
`/RGAE` for `$C00000-$D7FFFF` and `$DC0000-$DFFFFF` is gated on DBR exactly as
`/RE` is for chip RAM. WinUAE's cycle-exact bank table and its default
slow-RAM chip timing match this. They are implementation precedent, not the
hardware authority.

## Implementation

`AmigaDriver::cpu_cycle_uses_chip_bus` is the one predicate for "this CPU
cycle is a chip-bus cycle": chip RAM (writes always; reads only with OVL
clear), installed slow-RAM bytes, or any address the board decodes as a custom
register. It decides both whether the CPU stalls on a DMA-held cell and
whether a waiting CPU counts toward blitter slowdown (see
[Blitter slowdown](amiga-single-slot-authority.md#blitter-slowdown)). Each chipset owner
supplies its custom-register decode through `cpu_custom_register_offset`.

`crates/runtime-commodore-amiga/tests/chip_bus_probe.rs` runs the Amiga
Fingerprint probe's INTREQR loop. It asserts that slow-RAM code and chip-RAM
code count equal passes on `a500-a501` in every display mode. It also asserts
that the A1200's cached loop slows when display DMA takes slots.

This does not settle the A1200's absolute loop speed. The fixed loop still
counts about 2.7 times FS-UAE's figure with DMA off. CCK framing of 68020
chip-bus cycles and 68020 cached-instruction timing remain open until
real-hardware counts are available.

## Frozen v67 baseline

`ocs_board_baseline` replays 56 original v67 continuations captured from
untouched `c06321677cde6b4aea0211197eb8436ceae0a1a7` (see
`amiga-a2000-onboard-rtc-migration.md`). The guest loop there reads JOY1DAT on
every pass. All 48 cases without an accelerator stay byte-exact.

The eight GVP A530 cases change. The 40 MHz guest reaches the motherboard
through the A530 bridge, where a register cycle is still a 68000 cycle gated
by DBR. It now waits for refresh and audio DMA, so it makes less progress per
field. In those cases:

- every picture and every audio packet, including timestamps, stays
  byte-exact on both the fresh and restored paths;
- a fresh continuation's first field may end at a different CPU boundary, so
  its elapsed clocks may differ (observed: +2 and +18 system ticks in two NTSC
  cases); every later field's clocks stay exact;
- the final save after a restored continuation may differ in guest CPU state.
  It must still be a v68 envelope, and its hash must match the observation
  stream. Restoring and re-encoding the original state stays exact.

The test admits only those differences for only the A530 profiles. Any other
difference, any picture or audio change, or any change in a profile without
an accelerator still fails. The one exception came later: on the fresh path
every profile's first field may now end at a different CPU boundary; see
[amiga-chip-bus-whole-cell-wait.md](amiga-chip-bus-whole-cell-wait.md#frozen-v67-baseline).

The fixtures are not regenerated. They record pre-change behaviour from an
untouched production commit, and the README forbids rewriting them from the
current engine. Recapturing would erase the evidence that this change altered
CPU progress and nothing else.

The long-field correction later re-froze every progressive case, the A530
ones included, against exact outputs; see
[amiga-long-fields.md](amiga-long-fields.md). The allowance above still
applies to the A530 interlaced cases.

## Related Documents

- [A2000 onboard clock and v68 migration](amiga-a2000-onboard-rtc-migration.md)
- [One Agnus DMA-slot authority per CCK](amiga-single-slot-authority.md)
- [Amiga CPU chip-bus cycles refused by DMA wait a whole cell](amiga-chip-bus-whole-cell-wait.md)
