# Idle work: schedule it on the master clock, don't loop it

**Decided:** 2026-12-02, by Steve, while #1774's WebAssembly speed work was
being scoped. Accuracy remains the bar through [`RULES.md`](../../RULES.md)
rules 1–4 and 21; this record says which ways of getting there faster are
allowed on every machine.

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
- **Rules 1–4 still bind.** The master oscillator drives the loop; the CPU
  still ticks at its evidence-backed granularity. This record does not change
  rule 2: the Spectrum ULA still ticks every half-cycle. Whether its work per
  half-cycle can shrink while it still ticks is #2452's question, and changing
  rule 2 would need its own decision.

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
