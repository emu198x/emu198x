# Idle work: schedule it on the master clock, don't loop it

**Decided:** 2026-12-02, by Steve, while #1774's WebAssembly speed work was
being scoped. Accuracy remains the bar through [`RULES.md`](../RULES.md)
rules 1–4 and 21; this record says which ways of getting there faster are
allowed on every machine. Steve extended the same reasoning to rule 2 that
day, so the Spectrum ULA's display work can use these techniques too (see
[Rule 2](#rule-2-the-ula-gates-the-clock-every-half-cycle)), which amends
rule 2 and [ULA-drives model](ula-drives-model.md).

**Amended:** 2026-12-29, by Steve, to allow a fourth technique, catching up,
within the [limits below](#catching-up-and-its-limits). It had been on hold.
Rule 3 is amended to match.

## The decision

Accuracy is the requirement. How a machine reaches it is open, provided the
result is identical. Four techniques are adopted for every machine in the
family:

1. **Schedule low-rate devices as events on the master clock.** A device whose
   state changes rarely (a timer underflow, a tape edge, a disk index pulse, a
   frame interrupt) registers the exact master-clock cycle of its next change.
   The loop fires it at that cycle instead of ticking the device on every cycle
   in between.
2. **Compute state from timestamps on access.** When a device's state between
   events follows a closed form (a counter counting down, a disk rotating, a
   tape motor running), store the master-clock time it last changed and work
   out its current value from the difference when something reads it.
3. **Sleep idle devices and wake them on access or bus edge.** A device with
   nothing to do (a drive with its motor off, a CIA with its timers stopped)
   stops ticking. A register access, or an edge on a line it watches, wakes it
   at that exact cycle.

4. **Let the CPU run ahead, and catch the other chips up.** Work out how long
   nothing can affect the CPU, run it alone for up to that long, then run the
   other chips forward to the same cycle.

The first three were adopted on 2026-12-02. The fourth is event scheduling
with one more step. Technique 2 works out a device's state from a formula. A
chip with pixels to draw or collisions to detect often has no such formula, so
technique 4 runs its own loop forward instead.

## Catching up, and its limits

The danger is misjudging when two chips can affect each other. Every use of
technique 4 keeps to all of these:

1. **The chips say how long is safe.** A stretch is worked out from their
   state. It is never longer than the time to the first moment one of them
   could interrupt the CPU, take the bus, hold the CPU's clock or end the
   frame. A chip or cartridge board that can't say is stepped as before.
2. **An access ends the stretch first.** Before the CPU reads or writes
   anything another chip could notice, or anything whose value another chip
   could have changed, every chip is brought up to that cycle. The access then
   happens in the ordinary way.
3. **Delays are never added afterwards.** Contention, wait states and DMA
   still hold the CPU at the cycle the hardware does. Where a chip gates the
   CPU's clock, as the Spectrum's ULA does, that decision is still made on
   every half-cycle (rule 2). Running the CPU for a while and charging it for
   contention later is what caused this project's early regressions, and is
   still forbidden.
4. **Nobody sees a chip behind.** Frame ends, captures, saved states, audio,
   debuggers and queries find every chip on the same cycle.
5. **A batch equals single steps.** Running a chip for N cycles leaves it in
   exactly the state N single steps would. The stepped version stays in the
   code, so that tests can compare the two.
6. **The pull request shows the evidence.** That means all of:
   - a test that races the machine against stepping every chip, with random
     programs that disturb every chip and use every interrupt source, and
     compares complete saved states, pictures and sound;
   - deliberate faults planted in the shortcut, to show that the test catches
     them, with any it misses explained;
   - real software started from cold on the old and new builds, with identical
     pictures, sound and saved states;
   - the machine's own timing fixtures and test ROMs, still passing.
7. **It is kept only if it is clearly faster.** The PR gives the measurements.

If a difference turns up later, that machine goes back to stepping until the
cause is found and covered by a test.

Technique 4 was already in use on the C64, BBC Micro, Atari ST, Game Boy,
Master System, Game Gear and NES when it was allowed. That work should have
waited for this decision.

## Why

Measurements in #2452, #2453 and #2454 show cores spending most of each frame
on per-cycle work whose result nothing observes. WebAssembly hosts feel that
first (#1774), but every host pays for it.

Reference emulators that set the accuracy bar for their machines already work
this way. In the copies under the umbrella's `emulators/` folder:

- Fuse runs the Z80 until the next scheduled event, then dispatches events
  (`zx-spectrum/fuse-1.7.0/z80/z80_ops.c`, `while( tstates < event_next_event )`).
  Tape, disk and the frame interrupt are events.
- Altirra keeps its master cycle clock in the scheduler and recommends
  timestamp deltas over events where nothing needs to happen at the moment
  (`atari/altirra/src/h/at/atcore/scheduler.h`, lines 73–95).
- VirtualC64 sleeps a CIA after a few idle cycles until its next underflow, and
  powers its 1541 down when the motor has been off for a while, waking it on IEC
  line changes (`c64/VirtualC64/VCCore/Peripherals/Drive/Drive.h`,
  `DRV_POWER_SAVE`).
- VICE x64sc computes CIA timers from timestamps and schedules alarms.
- WinUAE drives CIAs and audio from events, even in cycle-exact mode.

These emulators also show where the limit is. VICE's drive idle modes ("Skip
cycles", "Trap idle") and WinUAE's fast modes trade accuracy for speed and are
documented as doing so. VirtualC64's regression tester turns its power-saving
options off. Shortcuts of that kind are not adopted here: a technique that
changes any observable result is not one of the four.

## What remains required

- **One clock.** Event times and timestamps are master-clock cycles, `hc` or
  the machine's equivalent, per rule 4. No device keeps a time counter of its
  own.
- **Exact cycles.** An event fires on the cycle the hardware changes, not at
  the next convenient boundary (line, frame or instruction).
- **Wake before the access completes.** A read or write to a sleeping or
  timestamped device sees exactly the value a per-cycle model would have shown
  on that cycle. That includes interrupt lines, bus contention and any side
  effect of the access itself.
- **Every observer counts.** "Nothing observes it" must include other chips,
  DMA, interrupt and wait lines, audio output and save states, not only the
  CPU. A save state taken mid-sleep restores to identical behaviour.
- **Identical before and after.** A change that applies one of these techniques
  shows, in the PR, that CPU traces, frame hashes and the machine's timing
  fixtures match the per-cycle version exactly. A speed-up with any difference
  is a regression, however small.
- **Rules 1, 3 and 4 still bind.** The master oscillator drives the loop;
  the CPU still ticks at its evidence-backed granularity; contention is still
  a skipped clock slot. Rule 2 is amended as below.

## Rule 2: the ULA gates the clock every half-cycle

A Spectrum ULA (and any equivalent video/timing chip that holds the CPU's
clock) does two kinds of work. This record treats them differently.

**Clock gating stays per half-cycle.** Every half-cycle, the ULA decides
whether the CPU's clock runs. Contention remains a withheld clock slot, as
rule 3 and [ULA-drives model](ula-drives-model.md) require. The decision may
come from a table indexed by frame position, as Fuse's `ula_contention[]` does
(`zx-spectrum/fuse-1.7.0/machine.c`, lines 359–363), rather than from
simulating the fetch sequence, but it is made on every half-cycle.

**Display work may use the four techniques.** Fetching screen memory,
building pixels, the border colour and the interrupt pin need not be stepped
every half-cycle, provided every observer sees exactly what a per-half-cycle
model would show:

- **Floating bus.** A port read that returns the ULA's fetched byte computes
  it from `hc` and the memory as it stands at that read (technique 2).
- **Interrupt pin.** `/INT` is a function of frame position, computed from
  `hc` (technique 2), not fed from a per-half-cycle step.
- **Pixels and border.** Writes that can change the picture are logged with
  their `hc`: CPU writes to the displayed screen memory, border `OUT`s, and
  any palette or paging change. Rendering runs from memory plus that log, a
  line or a frame at a time, and produces the same pixels as rendering each
  half-cycle would. This is technique 2. Rendering "up to now" before a write
  completes is technique 4, and is allowed within its limits.
- **Snow.** Where `I` points at contended memory, the refresh address that
  replaces the ULA's fetch is logged with its `hc` too, so the batched
  renderer reproduces snow exactly.
- **Captures and save states.** A capture or save state taken mid-line sees
  the same frame and state as the per-half-cycle model.

Writing the display model a second way is also an accuracy check. While both
exist, run them side by side over the timing fixtures and the corpus. Where
they disagree, hardware evidence decides which is wrong, and the wrong one is
fixed, whichever it is. Matching the old model is the bar for the speed-up,
not proof the old model was right.

#2452 found that about two thirds of a 48K frame goes on this per-half-cycle
work, so this amendment is what lets the Spectrum, the machine course stages
use most, get faster.

## Drift triggers

Stop and re-consult this record when a change would:

- let a chip fall behind the CPU without meeting every limit on technique 4;
- run the CPU past a cycle where another chip might hold its clock, and correct
  for it afterwards;
- fire an event at a line, frame or instruction boundary instead of its exact
  cycle;
- add a speed option that changes any observable result, or one that has to be
  turned off for regression tests;
- give a device a time counter that isn't derived from the master clock;
- claim "nothing observes this" without having checked DMA, interrupt lines,
  audio and save states.

## Related

- [`RULES.md`](../RULES.md) rules 1–4 (clock) and 21 (accuracy is
  foundational).
- [CPU bus interfaces](cpu-bus-interface.md): forbids catch-up work outside the
  clock model.
- #1774: WebAssembly performance.
- #2452 (Spectrum), #2453 (BBC Micro) and #2454 (work nothing uses): the
  measurements behind this record.
