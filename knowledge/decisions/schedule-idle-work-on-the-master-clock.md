# Idle work: schedule it on the master clock, don't loop it

**Decided:** 2026-12-02, by Steve, while #1774's WebAssembly speed work was
being scoped. Accuracy remains the bar through [`RULES.md`](../../RULES.md)
rules 1–4 and 21; this record says which ways of getting there faster are
allowed on every machine. Steve extended the same reasoning to rule 2 that
day, so the Spectrum ULA's display work can use these techniques too (see
[Rule 2](#rule-2-the-ula-gates-the-clock-every-half-cycle)), which amends
rule 2 and [ULA-drives model](ula-drives-model.md).

## The decision

Accuracy is the requirement. How a machine reaches it is open, provided the
result is identical. Three techniques are adopted for every machine in the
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

A fourth technique, **catching up what the CPU can observe just before it
looks**, is on hold. Running a device's per-cycle work forward to the present
on demand is the catch-up logic [`RULES.md`](../../RULES.md) rule 3 forbids.
Nothing in this record permits it. If it is ever wanted, it needs its own
decision and an amendment to rule 3.

The line between technique 2 and technique 4: technique 2 evaluates a formula
for the device's state at a timestamp. Technique 4 runs the device's cycle
loop to get there. Only the first is allowed.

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
changes any observable result is not one of the three.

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

**Display work may use the three techniques.** Fetching screen memory,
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
  completes is catch-up (technique 4) and is not allowed.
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

- run a device's cycle loop forward to catch up before a read (technique 4,
  forbidden by rule 3);
- fire an event at a line, frame or instruction boundary instead of its exact
  cycle;
- add a speed option that changes any observable result, or one that has to be
  turned off for regression tests;
- give a device a time counter that isn't derived from the master clock;
- claim "nothing observes this" without having checked DMA, interrupt lines,
  audio and save states.

## Related

- [`RULES.md`](../../RULES.md) rules 1–4 (clock) and 21 (accuracy is
  foundational).
- [CPU bus interfaces](cpu-bus-interface.md): forbids catch-up work outside the
  clock model.
- #1774: WebAssembly performance.
- #2452 (Spectrum), #2453 (BBC Micro) and #2454 (work nothing uses): the
  measurements behind this record.
