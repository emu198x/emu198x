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
line."

Slow RAM shares the same gate. The *Amiga Hardware Reference Manual*, 3rd
edition (Commodore-Amiga, 1991), chapter 1, says: "Since slow memory is arbitrated by the same gate
that controls Chip memory, the custom chips can block processor access to slow
memory in the higher resolution video modes."

The A2000 board PAL equations in the same Technical Reference Manual agree:
`/RGAE` for `$C00000-$D7FFFF` and `$DC0000-$DFFFFF` is gated on DBR exactly as
`/RE` is for chip RAM. WinUAE's cycle-exact bank table and its default
slow-RAM chip timing match this. They are implementation precedent, not the
hardware authority.

## The A1200's processor gets one slot in two

Adopted 2027-01-01 for #2437. An A1200's 68EC020 can use at most one chip-bus
slot (one colour clock, CCK) in two. After a cycle in one CCK, the next is
never the processor's, even if DMA leaves it free. The limit covers every cycle
that `cpu_cycle_uses_chip_bus` covers. A PAL machine can then move a long word
in every second CCK, or 7.09 MB/s. Before this, `MOVEM.L` writes could take
every CCK, 14.2 MB/s.

Commodore stated the limit when it described the chips meant to replace AA.
The *1993 International Amiga Developers Conference Notes*, "An Overview of the
Advanced Amiga Architecture", section 2.3.2, p. 200:

> The CPU access to Chip RAM is improved over past systems. [...] Also, AAA's
> dynamic chip bus slot allocation allows the CPU to get in more often, it's
> not limited to one out of every two slots.

That is a statement about "past systems", not a measurement of an A1200, and it
names chip RAM only. We have no reading from a real A1200 for the rate, or for
register cycles. I apply the limit to registers too because Agnus arbitrates
them with chip RAM, as above, and WinUAE gives both the same timing.

WinUAE's cycle-exact 68020 path (`wait_cpu_cycle_read_ce020` and
`wait_cpu_cycle_write_ce020`) does three things:

1. It waits for the next CCK boundary.
2. It lets one CCK pass, then takes the first one that DMA leaves free.
3. It lets the rest of that CCK pass before the processor goes on.

Steps 2 and 3 keep two accesses at least two CCKs apart, and that gap is all we
implement. It runs from the CCK the processor used, so a CCK that DMA refuses
counts towards it, and it takes no account of where a line starts. Copperline
disagrees about writes: it ends a 68020 write after three processor clocks, so
successive writes can come closer together. It gives no hardware measurement
for that.

Still open, until someone measures a real A1200:

- **How long one access takes.** WinUAE's steps 1 and 2 also delay an access
  that follows a long gap. We don't. The Fingerprint probe's polling loop reads
  a register every 17 processor clocks, so the limit never holds it up. It still
  counts 133,540 passes with DMA off, against FS-UAE's 94,313.
- **Whether a register read takes longer than a chip-RAM read.** Copperline adds
  one CCK to a register read, to match FS-UAE's count.

The limit is for the stock 68EC020 only. The 68000 boards and the A530 keep
their own rules.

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
that the A1200's cached loop slows when display DMA takes slots, and that its
processor's chip-bus cycles stay at least two CCKs apart with and without DMA.

`ChipBusSpacing` holds the last CCK an A1200's processor used. Save version 85
carries it; an older save leaves the next CCK open. A CCK that passes only to
keep the gap is not a refusal by DMA, so it does not count toward blitter
slowdown. WinUAE also counts only the CCKs that DMA held.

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
an accelerator still fails.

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
- [68000 bus cycles synchronise to C1 and use their own CCK's cell](amiga-cpu-bus-cycles-sync-to-c1.md)
