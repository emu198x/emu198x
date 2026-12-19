# Decision: sample 68000 interrupt requests at the final prefetch, and delay Paula's output

**Date:** 2026-12-04
**Status:** implemented 2026-12-04 (approved the same day): the shared core,
the input synchronizer as its own stage, and a fitted Paula output delay.
Amended 2026-12-15: Paula delays every change by the same five system ticks,
and raises VERTB from Agnus's line strobe. This replaces the 2026-12-07
amendment, which delayed register writes only; see
[Superseded](#superseded-a-delay-for-register-writes-only).
Amended 2026-12-17: STOP runs in four-clock passes and samples once in each,
where it used to compare on every clock; see
[STOP is a loop](#stop-is-a-loop).
Amended 2026-12-18: some instructions take the level from up to ten clocks
before their final prefetch, on the 68010 first and then on the 68000 too;
see [Some instructions take the level early](#some-instructions-take-the-level-early).
Amended 2026-12-19: the 68000's sample points come from fx68k, a core built
from the 68000's microcode, and `CHK` within its bounds prefetches after its
internal clocks; see the same section.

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
   latched level, not the live input. STOP has no prefetch; it latches as each
   of its passes begins (see [STOP is a loop](#stop-is-a-loop)). The level-7 transition latch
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
form, with no per-form exceptions. Which level that prefetch latches does
vary by form; see
[Some instructions take the level early](#some-instructions-take-the-level-early).
The level-7 transition is detected on the synchronized level.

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
5 match the same scripts. When this table was measured they differed only in
`cpucol`, which times the wake from STOP, and 5 left fewer differing pixels
there. Since STOP became a loop, `cpucol` draws the same picture with either,
and so does `vblrace`, so no program I have found tells the two apart. 5 stays because nothing favours
changing it.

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

### STOP is a loop

The 2026-12-04 version said STOP compares the level on every clock, because it
makes no prefetch. `cpucol` showed that was wrong (#2551): handlers entered
from STOP began up to four colour clocks early.

**What the sources say.** US patent 4,325,121 (Gunter and Tredennick, Motorola,
1982) prints the microcode, though its text never names the MC68000. In columns 177-178 the STOP box, `stop1`,
makes no bus access and gives `a1`, instruction dispatch, as its next address.
STOP is still in the instruction register, so it runs again, and goes on running
until an exception ends it. The *M68000 User's Manual* gives its execution time
as four clocks with no bus cycles. The MAME-generated SingleStepTests rows for
STOP are four clocks long too.

**The rule.** Each pass of STOP behaves like any other four-clock instruction. It
latches the synchronized level and S as it begins, and takes any exception as it
ends. A NOP does the same with its one prefetch, so a stopped CPU answers a
request on the same clock as one running NOPs would. `tests/stop.rs` in
`motorola-68000` checks that for every phase of the request.

**What STOP loads counts from the second pass.**

| Immediate | What happens |
|---|---|
| Lower interrupt mask | A request above the new mask is taken from the second pass. |
| S clear | The second pass is a privilege violation (#2505). It stacks the new SR and the address of the next instruction. |
| T1 set | Nothing. The trace request is settled before STOP begins, as the *M68000 Programmer's Reference Manual* says, and a later pass does not renew it. |

**Checked against the A500.** I measured Dirk Hoffmann's A500 ECS photographs
against the ruler dashes in the same picture. Positions are in pixels of the
reference image, four to a colour clock:

| Edge | Photo | Emu198x | vAmiga image |
|---|---:|---:|---:|
| `cpucol`, first stripe, sections 1 and 2 | 279.3 | 280 | 276 |
| `cpucol`, first stripe, sections 3 to 9 | 283.0 | 284 | 284 |
| `stop1`, white ends | 287.5 | 288 | 284 |
| `stop5`, white turns red | 355.5 | 356 | 352 |
| `stop5`, white turns red again | 600.3 | 600 | 596 |

`stop3` times the privilege violation. After it, the yellow dashes sit within 0.2
pixels of where Emu198x draws them. `stop2`, `stop3` and `stop4` match vAmiga's
images exactly. `cpucol`, `stop1` and `stop5` do not, because vAmiga wakes one
colour clock early where the photographs agree with Emu198x.

`vblrace` needs no measuring. A handler that wakes from STOP at vertical blank
races the Copper to write the same 31 colours, and the number of yellow stripes
says how many the Copper wrote last. The A500 ECS and A500+ photographs agree:

| Yellow stripes in `vblrace` | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Photo | 0 | 4 | 8 | 12 | 17 | 21 | 23 | 27 | 31 |
| Emu198x | 0 | 4 | 8 | 12 | 17 | 21 | 23 | 27 | 31 |
| vAmiga image | 1 | 5 | 9 | 13 | 17 | 21 | 23 | 27 | 31 |

Emu198x drew vAmiga's counts before this change. So `vblrace1` to `vblrace4`
left the list of scripts that match vAmiga, and now match the A500.

The 68010 follows the same rule. With its interrupt entry corrected (#2613),
Emu198x draws the stripes in the 68010 photographs of `vblrace` too; the counts
are in [motorola-68010-acknowledged-interrupt-vector.md](motorola-68010-acknowledged-interrupt-vector.md#bus-sequence-boundary).
The 68020 and later compare the level on every clock, as before. I have no
measurement of them.

### Some instructions take the level early

Most instructions take the level their final prefetch begins with. Some take
it from up to ten clocks before, and the 68000 and 68010 differ in which. No
Motorola document says where either samples.

A real 68000 latches a pending interrupt in an instruction's last
microinstruction: fx68k, Jorge Cwik's 68000 core built from the chip's
microcode and nanocode, copies its pending-interrupt flag when the
microinstruction that loads IR from IRC runs. Most instructions spend that
microinstruction starting their final prefetch, which is why the prefetch is
the usual sample point. The ones that finish their work around the prefetch
take the level at another time.

**The 68000.** I ran fx68k under Verilator against 1,398 instruction forms,
every instruction in every addressing mode and size that runs straight
through, and compared with Emu198x on the same program. For each form the
probe finds the last clock at which raising the level still gets the
interrupt taken straight after the instruction, and the clock its final
prefetch begins. The two cores agree on both for 1,392 forms. The table's
68000 column is fx68k's. Dirk Hoffmann's photographs of an A500 ECS running
vAmigaTS `CPU/IPL` agree with every form they test, at their resolution of
four clocks.

**The 68010.** fx68k is a 68000. The 68010's times come from photographs of
the same A500 fitted with a 68010 and from vAmiga's Moira core, whose
reference images match them. I traced vAmiga, built so that it reproduces the
reference images byte for byte, beside Emu198x in the band where each
program's request lands. For the forms the 68000 shares, that method gave
values two clocks above fx68k's wherever Moira polls as a bus cycle begins,
and the photographs could not tell the two apart. The 68010's values for
those forms (`ABCD`, `SBCD`, `ADDX`, `SUBX`, `MOVEP` and `LINK`) may carry the
same two clocks.

| Instruction | 68000 | 68010 |
|---|---:|---:|
| `ABCD`, `SBCD`; `ADDX`, `SUBX` byte or word; all between `-(An)` operands | 4 | 6 |
| `ADDX.L`, `SUBX.L` between `-(An)` operands | 4 | 0 |
| `MOVEP` from memory to a register | 4 | 6 |
| `UNLK` | 4 | 4 |
| `LINK` | 8 | 10 |
| `MOVE` from a register or an immediate to `(An)` | 4 for a long | 6, or 10 for a long |
| `MOVE` from a register or an immediate to `(An)+` | 4 | 6, or 10 for a long |
| `MOVE` from memory to `(An)+` | 4 | 4 |
| `MOVE.L` from a register or an immediate to `d16(An)` or `d8(An,Xn)` | 4 | 4 |
| `CMPM` | 4, or 8 for a long | 2 |
| `PEA` to an indexed address | 2 | 0 |
| `PEA` to an absolute address | 0 | 10 |
| `ADD`, `SUB`, `AND` or `OR` into a data register; `ADDX` or `SUBX` between registers | 0 | 2, or 4 for a long |
| `CMP` into a data register, `CMPA` | 0 | 2 |
| `ADDA.W`, `SUBA.W` | 0 | 4 |
| `ADDA.L`, `SUBA.L` | 0 | 4 from a register or an immediate, 2 from memory |
| `CLR` to `(An)`, `(An)+` or `-(An)` | 0 | 4 |
| `BSR`, `JSR` | 0 | 8 |

Where no program tests a 68010 form, such as `SBCD`, `SUBX` or `PEA` relative
to the PC, the table follows the code Moira shares with the tested one. The
byte and word forms of the 68010's register arithmetic, and its `CMPM`, draw
the same pictures with either sample point. They take vAmiga's, because
nothing tells them apart.

`ADDX.L` and `SUBX.L` between `-(An)` operands also differ in their bus
cycles. The 68000 writes the low word, makes its final prefetch, then writes
the high word (SingleStepTests). The 68010 writes both words, high first,
before its final prefetch. vAmiga does this, and the `ADDX3l` photograph
shows the later prefetch.

`CHK` within its bounds makes its final prefetch after its six internal
clocks on the 68000, and samples there. fx68k, MAME's microcoded 68000 and
Moira agree, and so do the `CHK1`, `CHK1b` and `ILLEGAL1` photographs;
SingleStepTests put the prefetch first, and their bus-order comparison pins
those rows as a corpus error. The 68010 prefetches first.

`MOVEM` from `(An)+` to registers is the one form where fx68k and Emu198x
still disagree. fx68k takes the level as the first register's read begins,
four clocks plus one read per register before the final prefetch; Moira, and
Emu198x, take it at the prefetch. No photograph tests the form, and the look-
back would need far more than ten clocks of history, so it stays open in
#2828.

The core keeps the synchronized level of the last ten clocks, and each
instruction sets how far back its final prefetch looks when it is decoded.
Exception processing looks back no clocks, so a handler's first instruction
starts from the level its prefetches begin with. The 68020 and later never
look back.

Of the 218 68000 programs in `CPU/IPL` and `CPU/IPL2`, 210 match. The four
`DIVS` and `DIVU` programs that do not are vAmiga's errors: their photographs
show what Emu198x draws, and vAmiga's reference images do not. Of the 234
68010 programs, 230 match. `ANDCCR`, `BKPT1`, `moveRgRg` and `TAS2` fail on
both CPUs and stay open in #2828.

### Superseded: a delay for register writes only

The 2026-12-07 version delayed register writes by four ticks and passed
hardware requests on at once, because no single delay met every test. Two
errors elsewhere caused that. CPU register writes took effect a colour clock
late ([amiga-cpu-bus-cycles-sync-to-c1.md](amiga-cpu-bus-cycles-sync-to-c1.md)),
so they needed a shorter delay than the true one, and VERTB was raised early.
With both corrected, one delay fits.

It also accepted three scripts as losses (#2601). `dropcpu66` now matches.
`stop1` matches the A500 photograph but not vAmiga's image. `colorlag` on the
ECS model does not match.

`vhpos2` (#2546) now matches as well. `cpucol` (#2551) stayed at 5,216
differing pixels until STOP became a loop, and is now at 2,144.

**Snapshots.** The latched level is a CPU field, so the Atari ST envelope
advances to 2, the Mega Drive to 3 and the Neo Geo to 2. The Amiga envelope
advances to 70 and saves the latched level and Paula's stage (its levels in
flight and the hold after a register write) after the version 69 data. Older
versions still load; see the amendment in
[savestate-live-machine-serde.md](savestate-live-machine-serde.md). Version 74
drops the hold after a register write, which nothing uses now. The 68010's
earlier sample points add the CPU's interrupt level history: the Atari ST
envelope advances to 3, the Mega Drive to 4, the Neo Geo to 3 and the Amiga
to 78.

