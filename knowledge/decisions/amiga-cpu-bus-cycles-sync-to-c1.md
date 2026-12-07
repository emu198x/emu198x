# Amiga 68000 bus cycles synchronise to C1 and meet DMA one CCK behind

**Status:** Accepted 2026-12-06.
**Applies to:** `AmigaDriver::service_cpu_bus_with_motherboard_slot` and every
rule that counts CPU bus-cycle ticks or compares a CPU access with a DMA cell
(chip-bus arbitration, the blitter slowdown, Copper/CPU sharing, the CIA
E-clock wait, the interrupt acknowledge).

A stock A500/A2000 68000 cycle that the board synchronises to C1 makes its
access on one fixed half of the CCK and ends two clocks later. DMA cells and
CPU ticks are numbered one CCK apart: a CPU access at hpos h shares its DRAM
cycle with the DMA cell our Agnus model labels h − 1. The first two rules come
from Commodore and Motorola. The third is a modelling convention, chosen by
evidence and stated once so that no other rule bakes in a different one.

## Hardware rule

Sources, distilled in `reference/by-system/commodore-amiga/amiga-a500-hardware-reference.md`
under *Bus cycles synchronise to C1*:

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

## What the code does now

The `motorola-68000` core ends a bus cycle at `max(4, k + 1)` for an answer
first given at count k. Every other consumer (Atari ST, Mega Drive, Neo Geo,
the core's pin-level, Tom Harte and MAME tests) answers at count 3 or later.
The Amiga driver answers and accesses at count 2. An unwaited cycle therefore
ends two ticks after its access, as it should. A DMA-delayed one ends one
tick after its access, a clock too early:

| DMA delays the access by | Amiga now costs | Hardware costs |
|---|---|---|
| 1 tick | 0 clocks | 2 clocks (one CCK) |
| 2 ticks | 1 clock | 2 clocks |

Nothing enforces C1, so once the CPU is out of phase it stays out of phase. On
`main`, 3,111 CPU-written colour edges across the 215 `CPU/IPL` 68000 goldens
fall half a CCK off. The goldens have none.

## The decision

1. **Access on C1, answer on the core's contract.** A cycle the board
   synchronises to C1 makes its access (read sample, register write, side
   effect) at count 2 or later, only on `cck_phase` 1, and answers on the next
   tick. It ends two ticks after its access, waited or not. A cycle that
   reaches count 2 on phase 0 waits one tick: the TRM's one wait state.
2. **Which cycles synchronise:** chip RAM, slow RAM, custom registers, ROM,
   $E00000–$FFFFFF and the interrupt acknowledge, on a stock 68000 with no
   accelerator bridge. CIA (VPA) cycles keep the E-clock rule.
3. **DMA cells are one CCK behind CPU ticks.** A CPU access at hpos h is
   refused when DMA held cell h − 1, and takes that cell's DRAM cycle. DMA
   owns cell h as usual. One helper answers "which cell does this CPU access
   use", and every rule that compares the CPU with DMA calls it.
4. **Phase 1 is set by evidence.** It is the only choice that puts every
   CPU-written colour edge on a whole CCK (0 off against about 120,000 with
   phase 0).

### Why the convention is fitted, and how

Our DMA cell numbers come from our Agnus model, not from a signal on the
board, so the offset between a DMA cell and the CPU tick that shares its DRAM
cycle is a convention of the model. The hardware rule above fixes the CPU
side. The offset was chosen with the full vAmigaTS gate (compared with a run
of `main` on 2026-12-06, which passes 409) and the 215 `CPU/IPL` 68000
scripts. The first three rows are scratch builds without the re-derived rules
below:

| Build | Passes | Closer / further than `main` | CPU colour edges half a CCK off (goldens: 0) | Handler-entry spread (stdev, CCK) |
|---|---|---|---|---|
| `main` | 409 | — | 3,111 | 1.84 |
| Rules 1–2, cells aligned | 404 | 376 / 773 | 0 | 1.30 |
| Rules 1–2, refresh only one behind | 408 | 878 / 281 | 0 | 1.36 |
| Rules 1–3, all DMA one behind | 409 | 868 / 284 | 0 | 1.13 |
| Rules 1–3 and the re-derived rules | **416** | **885 / 278** | **0** | **1.13** |

The suite cannot separate the second and third scratch rows. Rule 3 is the
simpler statement and has the tighter spread, so it is the one adopted. It is
not sourced. A primary source for the offset (a bus trace, or Agnus timing
that ties hpos to RAS*) replaces this table when one is found.

## Consequences re-derived

These rules were fitted to the count-2 answer, the one-tick waited end and
aligned cells. Each was derived again from its own source, not shifted to keep
its output, and is checked by the tests named:

| Rule | Outcome | Checked by |
|---|---|---|
| Blitter releases the bus after three refused cycles (`cpu_blitter_slowdown_asserted`) | The HRM's "three consecutive memory cycles" counted in cells. A request that matures in CCK m first competes for cell m − 1, so at the decision for cell c the refused cells number `(cycle_count - 2).div_ceil(2) + 2`. A cycle whose answer is pending no longer counts as waiting. | `non_nasty_blitter_releases_one_cell_after_three_refused_cpu_cycles` (fails with the old count: four refused cells); `CPU/Prefetch`, `Agnus/Blitter/race` |
| Copper, disk, sprite and bitplane cells | Unchanged ownership; the CPU access that would use a held cell is one CCK later. The unit tests now state it that way. | the OCS and ECS "keeps the cell" tests, including across a half-CCK restore |
| CIA E-clock wait (`cia_access_waits_for_e_clock`) | The MC68000 data sheet (1983, section 6.1) gives a VPA cycle of 10 to 19 clocks. The old minimum allowed 9; the answer now needs nine elapsed clocks. The minimum applies to every motherboard VPA cycle, including those the A530 bridge makes. The end position in the E period stays fitted to WinUAE and vAmiga. | `cia_reads_wait_for_the_e_clock` measures every CIA bus cycle (fails with the old minimum: a 9-clock cycle) |
| A530 bridge slot counting | Unchanged: bridged and 68020 cycles keep their answer point. | bridge unit tests, A1200 board baseline |
| Interrupt sample point | Open, #2557. | `CPU/IPL`, `CPU/IPL2` |

## Known open

`Agnus/Registers/BPLPTR/dropcpu64` (A500 photo: the BPL4PTH write is dropped)
needs the CPU's write in free cell 148. Under these rules it lands one free
slot later, and `dropcpu65` moves further from its golden the same way. The
slot is lost at interrupt entry: the last prefetch waits 17 CCK for cell 104,
ends two ticks after its access, and the core's six idle clocks before the
first push (taken from Moira, not from a Motorola source) reach a bitplane
cell. Either the idle split, or the Copper's use of the bus before the
interrupt, is too long by one clock pair. This is investigated against Yacht
or a hardware trace, and is not fitted here.

Other scripts that moved furthest from their goldens are not yet explained:
`Paula/Interrupts/vblank/vblank6`, `Agnus/Registers/VPOS/cycleD9vh`,
`Agnus/Registers/DMACON/sprenacop2`, `Agnus/Copper/coprace/coprace2` and a
few `CPU/IPL` scripts (`PEA5`, `CMP2l`, `BSR2`). Handler entry is still 4 to
7 CCK earlier than the goldens, the open interrupt sample point (#2557).

## Verification

- **Alignment census can fail:** zero CPU-written edges half a CCK off across
  the 215 `CPU/IPL` scripts. Phase 0 gives about 120,000.
- **synccpu converges** in every script that uses it.
- **Full vAmigaTS gate** against `baseline.csv`. Every lost pass and every
  family that moves further from the golden is explained, or the change stops.
- **Board baselines** (`ocs_board_baseline`, `ecs_board_baseline`,
  `a1200_board_baseline`) and `chip_bus_probe`. The guest's CPU on every
  stock 68000 board makes different progress per field, so the final save of
  every stock-board case changed. Steve approved re-freezing them on
  2026-12-07, in their own layer, `test-data/commodore-amiga/c1-sync/`, on
  top of the long-field layer. Each re-frozen output may differ from the one
  beneath it only as that README states: on the restored path only the final
  save; on the fresh path only the first field of a debugger cut, which ends
  at the CPU boundary the guest reaches. Final saves are again compared
  whole. Release and debug captures were byte-identical. Restoring the old
  VPA minimum fails the OCS baseline, and moving the C1 access to the other
  CCK half fails the ECS final saves. The A1200 baseline is unchanged.
- **A1200 unchanged:** the 68020 path keeps its answer point and cell
  alignment. The AGA `invisible*` tests stay where they are on `main`.

## Rejected

- **Change the core to end a cycle at k + 2.** It would make the Amiga right
  and break every other 68000 machine.
- **Access and answer at count 3** (first scratch build). It moved the whole
  CPU half a CCK against the chipset and stopped synccpu converging.
- **Force the access onto one CCK half, keep the count-2 answer.** The spare
  tick absorbs the wait, so the CPU never realigns (`CPU/Timing/CHK/CHK2` went
  from 4,720 to 192,844 differing pixels).
- **Move only refresh one cell behind.** It scores the same as rule 3 but
  claims refresh alone is offset, a narrower and stranger statement with no
  source.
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
- The 68000 interrupt sample point, drafted in #2557
