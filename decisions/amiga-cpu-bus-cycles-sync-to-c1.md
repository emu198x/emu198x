# Amiga 68000 bus cycles synchronise to C1 and use their own CCK's cell

**Status:** Accepted 2026-12-06. Amended 2026-12-15: an access uses the cell of
the CCK it is made in, and takes effect before Denise draws that CCK. The
first version had it use the cell before (see [Superseded](#superseded-cells-one-cck-behind)).
**Applies to:** `AmigaDriver::service_c1_access`,
`AmigaDriver::service_cpu_bus_with_motherboard_slot` and every rule that counts CPU bus-cycle ticks or compares a CPU access with a DMA cell
(chip-bus arbitration, the blitter slowdown, Copper/CPU sharing, the CIA
E-clock wait, the interrupt acknowledge).

A stock A500/A2000 68000 cycle that the board synchronises to C1 makes its
access in the first half of one CCK and is answered in the second. It uses
that CCK's cell, if DMA left it free, and a register write takes effect there,
like a Copper write in the same cell. The board rules come from Commodore and
Motorola. Where the access sits inside the cell is set by evidence.

## Hardware rule

Sources:

- **A500/A2000 Technical Reference Manual (1987), The Protocols:** "the DTACK*
  circuit will synch the master up with C1". A cycle whose AS* is asserted in
  the last quartile of C1 (C1 low, C3 low) is "in sync" and runs a normal
  4-clock cycle. One asserted in the second quartile (C1 high, C3 high) gets
  one wait state.
- **A2000 mainboard PAL specification (U26):** every on-board DTACK source
  carries `/C1*C3`: `RE` (chip RAM), `RGAE` (custom registers, slow RAM) and
  `MYRAME` (ROM and $E00000–$FFFFFF, which includes the interrupt
  acknowledge). `RE` and `RGAE` are also gated by DBR.
- **A500/A2000 Gary specification:** Gary synchronises ROM, RAM and custom
  register cycles "to a specific phase of the C1,C3 clocks". NDTACK "sets up
  to the end of processor state S4".
- **MC68000 data sheet and User's Manual:** DTACK is sampled on the falling
  edge of S4. If it is missing, the processor inserts whole-clock wait states,
  then runs S5–S7. Read data is latched at S6. So a cycle always ends two
  clocks after the clock in which DTACK is recognised, however long it waited.

Together: in an in-sync cycle, S3–S6 fill one CCK, and that is the CCK whose
DRAM cycle the CPU uses. The clock holding S4 and S5 (our cycle count 2) lies
inside it.

## The decision

1. **Access in the cell, answer on the core's contract.** A cycle the board
   synchronises to C1 makes its access (read sample, register write, side
   effect) at count 2 or later, only on `cck_phase` 0, and is answered on
   phase 1. It ends two ticks after its access, waited or not. A cycle that
   reaches count 2 on phase 1 waits one tick: the TRM's one wait state.
2. **Which cycles synchronise:** chip RAM, slow RAM, custom registers, ROM,
   $E00000–$FFFFFF and the interrupt acknowledge, on a stock 68000 with no
   accelerator bridge. CIA (VPA) cycles keep the E-clock rule.
3. **An access at hpos h uses cell h.** It is refused when DMA holds cell h.
   `service_c1_access` runs once per CCK, after that cell's DMA and Copper
   work and before the next requests are formed and Denise draws. So a CPU
   register write and a Copper register write in the same cell act at the same
   time, and no colour write needs repainting.
4. **The line number steps at count 2.** Agnus's horizontal counter wraps two
   CCKs before its vertical counter and LOF step. VPOSR, VHPOSR and the Copper
   comparator see the old line at counts 0 and 1. A stock 68000 reads the
   count one CCK ahead of its cell, because the read is sampled in the second
   half, after the horizontal counter has moved on.
5. **The wrap cell.** A 227-CCK line wraps from count 226 to 0, two even
   counts. The Copper advances only when bit 0 of the count changes, so at
   count 0 a Copper that wants the bus takes the cell and cannot use it. The
   CPU and the blitter lose that cell. A Copper that is waiting leaves it free.

## Evidence

The TRM and the Gary specification put the access in the CCK the cycle's S4
and S5 fill. They do not say which Agnus count names that CCK, or when Agnus
moves its counters. Those come from programs that measure them, checked
against A500 photos that Dirk W. Hoffmann published with vAmigaTS:

- `Agnus/Registers/BPLPTR/dropcpu64` writes BPL4PTH at each position of a line
  in turn. The photo shows a clean grid, with the dropped write where rule 3
  puts it. This was the first version's known failure.
- `Agnus/Copper/coprace/coprace1` races a CPU write against a Copper WAIT at
  the start of a line. The photo matches rule 4; a line number that steps at
  the wrap does not.
- `Denise/Modes/ham/ham8_a` starts 16 Copper MOVEs from a WAIT for a line
  start, then turns on the bitplanes. Its A1200 photo shows the first display
  line starting two bars late. With rule 4 Emu198x draws two on every chipset.
  vAmiga's published reference image has one.
- The 215 `CPU/IPL` scripts each time an interrupt inside a different
  instruction. 184 now match exactly; 2 did before.

Two independent emulators, WinUAE and vAmiga, agree with rules 4 and 5. They
differ on one case of rule 5: vAmiga also has a Copper between its two WAIT
words take the wrap cell. The vAmigaTS programs give the same picture either
way, so the code takes the narrower case both agree on.

## Consequences re-derived

| Rule | Outcome | Checked by |
|---|---|---|
| Blitter releases the bus after three refused cycles (`cpu_blitter_slowdown_asserted`) | The HRM's "three consecutive memory cycles" counted in cells. A request first competes for the cell of the CCK that begins once it has reached count 2, so the refused cells number `(cycle_count - 2) / 2 + 1`. A cycle whose answer is pending no longer counts as waiting. | `non_nasty_blitter_releases_one_cell_after_three_refused_cpu_cycles`; `CPU/Prefetch`, `Agnus/Blitter/race` |
| Copper, disk, sprite and bitplane cells | Unchanged ownership. The unit tests state the cell the CPU loses. | the OCS and ECS "keeps the cell" tests, including across a half-CCK restore; `copper_line_start` |
| CIA E-clock wait (`cia_access_waits_for_e_clock`) | The MC68000 data sheet (1983, section 6.1) gives a VPA cycle of 10 to 19 clocks. The answer needs nine elapsed clocks. The minimum applies to every motherboard VPA cycle, including those the A530 bridge makes. The end position in the E period stays fitted to WinUAE and vAmiga. | `cia_reads_wait_for_the_e_clock` measures every CIA bus cycle |
| A530 bridge slot counting | Unchanged: bridged and 68020 cycles keep their answer point. | bridge unit tests, A1200 board baseline |
| Paula's delay to the IPL pins | One delay for every change; see [motorola-68000-interrupt-sample-point.md](motorola-68000-interrupt-sample-point.md). | `CPU/IPL`, `Paula/Interrupts` |

## Superseded: cells one CCK behind

The first version (2026-12-06) made the access on `cck_phase` 1 and had it use
the cell before, h − 1. That was a fitted convention, recorded as such. It
took the right cell for the bus but put the register write one CCK late for
Denise, so CPU colour writes had to be moved back when drawn, and Paula's
delay had to differ between register writes and hardware requests to
compensate. Moving the access into its own cell removes both. It also
resolves that version's open cases: `dropcpu64` and `coprace2` now match, and
so does `vblank6`, once VERTB comes from the line strobe
([motorola-68000-interrupt-sample-point.md](motorola-68000-interrupt-sample-point.md)).

## Known open

- **STOP.** The `CPU/Timing/STOP` scripts test how STOP handles trace and
  privilege, which is separate from the bus (#2505). `cpucol` measures the
  wake from STOP and is unchanged at 5,216 differing pixels (#2551).
- **Sprite DMA switched on late in a line.** In `sprenacop1` the A500 photo
  shows a sprite that stays on down the screen. Emu198x has never drawn it
  (#2781).
- **Programs that sync to the beam at startup.** In `timing7`, `timing11`,
  `timing13`, `bltint2`, `bploncop1`, `bploncop2` and `bploncop4` the test
  area matches, apart from a few pixels in some. The strips the CPU paints
  while it looks for the beam differ, because the loop starts at a different
  point.

## Verification

- **Full vAmigaTS gate,** 2,268 scripts, against `main` at a76c4fee6:

  | Model | Scripts | `main` matches | Matches now |
  |---|---:|---:|---:|
  | `a2000` (A500 ECS) | 1,485 | 312 | 891 |
  | `a500-a501` (A500 OCS) | 551 | 180 | 364 |
  | `a500-plus` | 109 | 40 | 40 |
  | `a1200` | 111 | 12 | 12 |
  | NTSC models | 12 | 0 | 0 |
  | **All** | **2,268** | **544** | **1,307** |

  Differing pixels fall from 25,803,956 to 16,264,741. 1,173 scripts move
  closer and 45 further. All 164 `Paula/Interrupts` scripts match; 24 did
  before. The gate includes the VERTB change in
  [motorola-68000-interrupt-sample-point.md](motorola-68000-interrupt-sample-point.md).
- **Two scripts no longer match, and neither is a regression.** The `ham8_a`
  scripts now have the two late bars the photo shows.
- **Eleven scripts depend on boot timing.** `coprace3` and `vblrace0` to
  `vblrace9` match here, but a small shift in when Kickstart runs can lose all
  of them. Kickstart writes DMACON to clear BPLEN. If that write lands inside
  a bitplane run on an Enhanced Agnus, it leaves a stop pending for the
  program's first display line (#2657). An intermediate build lost all eleven
  this way, and matched them again when started from the insert-disk screen.
- **Boot screens and the Amiga Test Kit.** The golden matrix and all twelve
  Test Kit v1.21 video cases (A500 and A1200) match exactly.
- **Board baselines** (`ocs_board_baseline`, `ecs_board_baseline`,
  `a1200_board_baseline`). The CPU on every stock 68000 board makes different
  progress, so the final saves change and are re-frozen in their own layer,
  `test-data/commodore-amiga/own-bus-cell/`, on top of the earlier ones.
  Pictures and sound are identical, and the A1200 baseline is unchanged. The
  first version's layer is `c1-sync/`, approved on 2026-12-07.
- **A1200:** the 68020 path keeps its answer point.

## Rejected

- **Change the core to end a cycle at k + 2.** It would make the Amiga right
  and break every other 68000 machine.
- **Access and answer at count 3** (first scratch build). It moved the whole
  CPU half a CCK against the chipset and stopped synccpu converging.
- **Force the access onto one CCK half, keep the count-2 answer.** The spare
  tick absorbs the wait, so the CPU never realigns (`CPU/Timing/CHK/CHK2` went
  from 4,720 to 192,844 differing pixels).
- **The HRM's "68000 uses only even-numbered cycles" as a strict rule.** The
  A500 photo of `CPU/IPL/NOP` shows one-CCK differences in handler entry.

## Drift triggers

Re-consult this record before changing when the Amiga driver answers a CPU
bus cycle, adding a rule that counts CPU ticks or compares a CPU access with a
DMA cell, or exempting an address range from C1 synchronisation.

## Related

- [cpu-bus-interface.md](cpu-bus-interface.md)
- [amiga-chip-bus-register-wait.md](amiga-chip-bus-register-wait.md)
- [amiga-single-slot-authority.md](amiga-single-slot-authority.md)
- [motorola-68000-interrupt-sample-point.md](motorola-68000-interrupt-sample-point.md)
