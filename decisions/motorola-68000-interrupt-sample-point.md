# Decision: sample 68000 interrupt requests at the final prefetch, and delay Paula's output

**Date:** 2026-12-04
**Status:** implemented 2026-12-04 (approved the same day): the shared core,
the input synchronizer as its own stage, and a fitted Paula output delay.
Amended 2026-12-07 (approved 2026-12-08): on top of C1 synchronisation,
Paula delays only changes made by register writes, by four system ticks, and
three scripts that pass on main are lost and tracked in #2601. See
[Implementation](#implementation).

## Question

When does a change on the interrupt lines reach the 68000's decision to take an
interrupt? Today the core compares the live IPL input with the mask at each
instruction boundary (`take_interrupt_at_boundary`), and the Amiga drives that
input from Paula's registers with no delay (`tick_cpu_with_ipl` loads
`compute_ipl()` on every CPU tick). On an A500 interrupts are taken measurably
later (#2476).

## Evidence

vAmigaTS (#2475) measures this from several directions, and Dirk Hoffmann's A500
photos match vAmiga's goldens in every case checked.

- **One instruction after an INTREQ write.** `Paula/Interrupts/inttim/inttim1`
  raises level 1 with `move.w #$8004,INTREQ(a6)`, then sets `d0` to 1, 2 and 3;
  the handler paints a colour chosen by `d0`. Hardware paints red (`d0` = 1):
  exactly one more instruction runs. Emu198x paints green (`d0` = 0).
- **Two instructions after a write through `-(An)`.** In the same test, the case
  that writes INTREQ with `move.w #$8004,-(a3)` paints yellow (`d0` = 2).
- **Four colour clocks from STOP.** `CPU/CpuCol/cpucol` waits in `STOP`, so no
  instruction granularity is involved: handlers start 4 colour clocks later than
  in Emu198x.
- **A VERTB handler reads hpos $71** on hardware in `Agnus/Registers/VPOS/vhpos2`;
  Emu198x reads $64.
- **Per-instruction cases.** The 213 `CPU/IPL` scripts each place an interrupt
  request inside a different instruction form. They fail in Emu198x as a family.

786 vAmigaTS scripts differ because of this.

## What the sources say

- The *M68000 User's Manual* (9th edition, 6.3.2): interrupt requests "are made
  pending. Pending interrupts are detected between instruction executions."
  Section 3.5: the levels "must remain asserted until the processor signals
  interrupt acknowledge". It does not say when, within an instruction, the
  levels are sampled.
- `syntheses/commodore-amiga/amiga-68000-timing.md` (8.5): the comparison
  "happens at a specific point in the instruction execution", with a two-cycle
  latency; WinUAE samples just before each instruction's final prefetch. That is
  implementation precedent, not hardware authority.
- The same manual documents an input synchronizer. Section 5.3: asynchronous
  inputs are "sampled on the falling edge of the clock and" are "valid
  internally after the next falling edge"; synchronization "requires a maximum
  of one cycle of the system clock". The note to Figure 10-7 names IPL2-IPL0
  among those asynchronous inputs, and Figure 5-11 marks "IPL2-IPL0 sampled"
  and "IPL2-IPL0 valid internally" as separate points.
- Nothing in the library documents Paula's delay from an INTREQ or INTENA write
  to its IPL outputs. WinUAE delays the register write by one colour clock;
  vAmiga runs the level through a three-stage pipeline. Precedent again.

## Why the sample point, not only a delay

The two `inttim1` cases differ only in addressing mode, and they cost one and two
instructions. A fixed delay on the IPL input, compared at the boundary as now,
would treat both writes alike. A sample point does not: an instruction that
writes through `-(An)` does its final prefetch *before* the write, so it samples
the request line before the write happens, and the next instruction samples it
too early as well while Paula's delay runs. A `(d16,An)` write does its final
prefetch *after* the write. The order of prefetches and writes needs no new
source: the core already reproduces it bus cycle by bus cycle against the Tom
Harte single-step traces.

## Proposed model

1. **Core: sample at the final prefetch.** Each instruction latches the IPL
   level when its final prefetch begins, and the boundary check compares the
   latched level, not the live input. STOP keeps comparing every tick, since it
   has no prefetch. The level-7 transition latch
   (`motorola-68000-level-7-transition.md`) keeps sampling every tick and stays
   as it is.
2. **Core: the input synchronizer.** The IPL input is sampled every clock and
   becomes valid internally one clock later (section 5.3). The final-prefetch
   latch and STOP read the synchronized level, never the raw input.
3. **Amiga: a Paula output stage.** A change that a write to INTREQ or INTENA
   makes reaches the CPU's IPL input a fixed number of system ticks later; a
   request the hardware raises itself reaches it at once. The model and the
   number are fitted to the measurements above and to the whole vAmigaTS gate
   (see [Implementation](#implementation)), not copied from WinUAE or vAmiga.
4. **Where an instruction samples elsewhere,** the `CPU/IPL` family shows it, one
   instruction form per script. Exceptions are listed in this record as they are
   found, each with its script.

## Effect on other machines

The Atari ST, Mega Drive and Neo Geo share the core, as do the 68010 to 68040
cores built on it, so step 1 changes when they take interrupts too, by up to one
instruction. That is how the 68000 works rather than an Amiga detail, but each
machine's interrupt-timing tests must be run before merging. The Paula stage is
Amiga only.

## Verification

- vAmigaTS through the gate (#2508): the `inttim`, `CPU/IPL`, `cpucol` and
  `vhpos2` scripts must move to pass, and no passing script may stop passing,
  except the three explained under
  [Three scripts lost](#three-scripts-lost-tracked-in-2601).
- The Atari ST, Mega Drive and Neo Geo test suites, and the Tom Harte
  single-step tests, which do not exercise IPL and must not change.
- Then re-run #2466 (whole-cell CPU waits) on top, since most of the suite times
  its display from an interrupt.

## Decided

- The shared core changes (step 1), because the `-(An)` case is a statement
  about where in an instruction the level is sampled, and that is the 68000's
  behaviour on every machine.
- The input synchronizer is its own stage (step 2), because the user's manual
  documents it. Only Paula's output delay is fitted.

## Implementation

**Step 1, where the boundary is.** The core used to check for interrupts in
`end_instruction`, before promoting the next instruction. Unless an
instruction prefetched early, its final prefetch is the FetchIRC that
promotion queues, so it came after that check. The check now runs at the
promoted instruction's Execute, after the prefetch, where trace is already
taken; the interrupt stacks the promoted instruction's address. With that,
the most recent prefetch at the boundary is the final prefetch for every
form, with no per-form exceptions. STOP compares the synchronized level
every clock. The level-7 transition is detected on the synchronized level.

**Step 2.** `sampled_ipl` is the synchronizer: the pins are sampled as each
clock ends and the level is valid internally on the next.

**Step 3, the Paula delay: fitted, not sourced.** No source in the library
gives Paula's delay from a register change to its IPL outputs. The model and
its value are fitted to vAmigaTS tests whose goldens Dirk Hoffmann's A500
photos confirm.

A change made by a write to INTENA or INTREQ over the register bus, from the
CPU or the Copper, reaches the IPL pins `PAULA_IPL_DELAY_TICKS` system ticks
(half colour clocks) late. A request the hardware raises itself, such as
Agnus's vertical blank, reaches them at once. A single delay for every change
cannot meet the rule: `inttim1` times a CPU write to INTREQ, while `vblrace`
races a VERTB handler against the Copper, and the photos confirm both
goldens. Every delay on every change that passes `inttim1` loses `coprace3`,
`vblrace0`, `vblrace9` and `dropcpu62`/`63`; delaying writes alone keeps them.
Delaying CPU writes but not Copper writes was also tried and was no better.

Measured over the whole gate (`scripts/vamigats/run.py`, 2,907 scripts on the
A500 and A2000 stand-ins, 2026-12-07), on top of C1 synchronisation
([amiga-cpu-bus-cycles-sync-to-c1.md](amiga-cpu-bus-cycles-sync-to-c1.md)):

| Model | Delay (ticks) | Pass | Lost against main | `inttim1` | Distance |
|---|---:|---:|---:|---|---:|
| main (no stage) | n/a | 416 | n/a | fail | 39,317,906 |
| every change | 0 | 421 | 4 | fail | 37,635,545 |
| every change | 1 | 413 | 11 | fail | 38,277,531 |
| every change | 2 | 421 | 11 | pass | 38,085,441 |
| writes only | 2 | 429 | 4 | pass | 37,423,949 |
| writes only | 3 | 429 | 4 | pass | 36,543,913 |
| **writes only** | **4** | **429** | **4** | **pass** | **36,538,805** |
| writes only | 5 | 429 | 4 | pass | 36,495,593 |

Distance is the sum of differing pixels against vAmiga's goldens. The four
losses in each row include the same three scripts (`dropcpu66` counts twice,
for OCS and ECS); see below. Writes-only delays of 6, 7, 8 and 10 were run
over the 176 interrupt, Copper-race and CPU-drop scripts only, and all fail
`inttim1`, `inttim4` and `inttim5`. So delays 2 to 5 pass, and the window is
measured, not derived.

`PAULA_IPL_DELAY_TICKS` is 4, which departs from the rule. The rule picks the
delay that passes `inttim1` and loses nothing beyond those three, with
distance as the tie-break, and that gives 5. But 5 is the edge of the window,
since 6 fails, and 4 sits inside it for 43,212 more differing pixels, about
0.1%. Steve chose the margin on 2026-12-08, to be tightened once a source or
a sharper test pins the value.

### Three scripts lost, tracked in #2601

`Agnus/Registers/BPLPTR/dropcpu66` (OCS and ECS), `Denise/Registers/COLOR/colorlag`
(ECS) and `Mainboard/Ports/POT/stop1` pass on main and fail with the sample
point, under every delay and both models above, so the sample point causes
them, not the delay. A500 photos match their goldens.

A trace of `stop1` on the A2000 stand-in shows how. Its level-4 handler,
raised by a Copper write to INTREQ while the CPU loops on `bra.b`, writes
COLOR00 one colour clock earlier than on main and on hardware. The loop
repeats every 5 colour clocks, and its phase against the beam is set by when
the previous VERTB handler returned. With the sample point the CPU enters
that VERTB handler 5 colour clocks later, and the loop then runs 2 colour
clocks out of step with main. Paula's write delay brings level 4 to the CPU 2
colour clocks later than on main. From the new phase, though, the CPU
recognises it 1 colour clock sooner, at the first boundary whose final
prefetch latched it. The exception then takes 17 colour clocks to reach the
handler's first instruction on both builds. The acknowledge is a ROM read
synchronised to C1, not an E-clock cycle
(`reference/by-system/commodore-amiga/amiga-a500-hardware-reference.md`,
"Interrupt acknowledge — a ROM read, not a VPA cycle"). Main lands on the
hardware's phase although its VERTB entry is known to be early. In `vhpos2`
(#2546) an A500's VERTB handler reads VHPOSR 13 colour clocks after main's
did before the sample point, and 11 after it does now. `dropcpu66` and
`colorlag` have not been traced one by one.

The three are accepted as losses until VERTB entry is settled (#2546), then
re-run under #2601.

`cpucol` and `vhpos2` are not met by any delay and are filed separately
(#2551 for `cpucol`, #2546 for `vhpos2`).

**Snapshots.** The latched level is a CPU field, so the Atari ST envelope
advances to 2, the Mega Drive to 3 and the Neo Geo to 2. The Amiga envelope
advances to 70 and saves the latched level and Paula's stage (its levels in
flight and the hold after a register write) after the version 69 data. Older
versions still load; see the amendment in
[savestate-live-machine-serde.md](savestate-live-machine-serde.md).

