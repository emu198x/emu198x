# Decision: sample 68000 interrupt requests at the final prefetch, and delay Paula's output

**Date:** 2026-12-04
**Status:** implemented 2026-12-04 (approved the same day): the shared core,
the input synchronizer as its own stage, and a fitted Paula output delay.
Amended 2026-12-15: Paula delays every change by the same five system ticks,
and raises VERTB from Agnus's line strobe. This replaces the 2026-12-07
amendment, which delayed register writes only; see
[Superseded](#superseded-a-delay-for-register-writes-only).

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
- The project's Amiga 68000 timing notes (unpublished), on IPL sampling: the comparison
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
3. **Amiga: a Paula output stage.** Every change to Paula's interrupt level
   reaches the CPU's IPL input a fixed number of system ticks later, whether a
   register write or a hardware request made it. The number is fitted to
   measurements (see [Implementation](#implementation)), not copied from
   WinUAE or vAmiga.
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

- vAmigaTS through the gate (#2508): the `inttim`, `CPU/IPL` and `vhpos2`
  scripts must move to pass, and no passing script may stop passing without an
  explanation.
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
gives Paula's delay from a register change to its IPL outputs. The value is
fitted to vAmigaTS programs whose reference images Dirk Hoffmann's A500 photos
confirm. `PAULA_IPL_DELAY_TICKS` is 5 system ticks, two and a half colour
clocks.

Measured on the 394 scripts that time interrupts (2026-12-16), on top of the
bus-cycle and line-number corrections in
[amiga-cpu-bus-cycles-sync-to-c1.md](amiga-cpu-bus-cycles-sync-to-c1.md):

| Delay (ticks) | Scripts matching | `inttim` (66) | `CPU/IPL` (215) | Differing pixels |
|---:|---:|---:|---:|---:|
| 3 | 63 | 18 | 2 | 3,550,876 |
| 4 | 345 | 66 | 184 | 150,360 |
| **5** | **345** | **66** | **184** | **149,208** |
| 6 | 291 | 42 | 181 | 643,512 |
| 7 | 291 | 42 | 181 | 633,144 |

Both edges of the window are sharp: 3 and 6 each lose dozens of scripts. 4 and
5 match the same scripts. They differ only in `cpucol`, which times the wake
from STOP and matches with neither (#2551); 5 leaves fewer differing pixels
there. The 2026-12-07 version used 4 to stay off the edge of a wider window.
This window has no such middle, so the nearer value is used.

**VERTB comes from the line strobe.** Paula has no vertical-blank pin. Agnus
puts a strobe on the register bus at the start of every line, and the register
summary in the *Amiga Hardware Reference Manual* (Addison-Wesley, revised 1989)
lists STRHOR as a Denise and Paula register, but STREQU and STRVBL, which
replace it during vertical blank, as Denise registers only. So Paula sees
vertical blank as the line where STRHOR stops coming.
`service_paula_timing_strobe` raises VERTB there, in the strobe's own cell, at
horizontal count 3 of line 0. The first Agnus, in the A1000, starts its
blanking strobes one line later, so its VERTB comes one line later too. Emu198x
used to raise it as the horizontal counter wrapped, three colour clocks early.
In `vblank6` the CPU then took the interrupt one instruction too soon and read
line $1E, where the A500 photo shows $27.

### Superseded: a delay for register writes only

The 2026-12-07 version delayed register writes by four ticks and passed
hardware requests on at once, because no single delay met every test. Two
errors elsewhere caused that. CPU register writes took effect a colour clock
late ([amiga-cpu-bus-cycles-sync-to-c1.md](amiga-cpu-bus-cycles-sync-to-c1.md)),
so they needed a shorter delay than the true one, and VERTB was raised early.
With both corrected, one delay fits.

It also accepted three scripts as losses (#2601). `dropcpu66` and `stop1` now
match. `colorlag` on the ECS model does not.

`vhpos2` (#2546) now matches as well. `cpucol` (#2551) is unchanged at 5,216
differing pixels.

**Snapshots.** The latched level is a CPU field, so the Atari ST envelope
advances to 2, the Mega Drive to 3 and the Neo Geo to 2. The Amiga envelope
advances to 70 and saves the latched level and Paula's stage (its levels in
flight and the hold after a register write) after the version 69 data. Older
versions still load; see the amendment in
[savestate-live-machine-serde.md](savestate-live-machine-serde.md). Version 74
drops the hold after a register write, which nothing uses now.

