# Clock Spectrum +3 Read ID

[Read ID #1922](https://github.com/emu198x/emu198x/issues/1922) owns this
controller change. Disk-service timing remains tracked in
[#1831](https://github.com/emu198x/emu198x/issues/1831).

The [rotation replay](../../test-data/spectrum/plus3-read-id-rotation/README.md)
distinguishes a command-count cursor from a running spindle. The NEC
µPD765 December 1978 datasheet (Read ID, printed page 14) specifies the first
ID encountered and termination at the second index pulse when no ID is found.
MAME and Fuse search by angular position and count index crossings. MAME
0.289, with an empty MFM track in a mounted disk, returned MA and ND after
300.025, 225.025 and 300.025 ms for the same 500, 575 and 700 ms motor-on
intervals as the recorded-ID fixture. This supplies a timeout control without
having to infer the density of a sector-only controller image.

1. In `nec-upd765a/crates/emu198x-nec-upd765a/src/lib.rs`, let hosts opt in
   to a 300 RPM Read ID model by supplying the motor level independently of
   READY. Advance the phase from the existing host ticks and start a search
   only after the programmed Read ID head-load delay. For sector-only images,
   assign evenly spaced ID events in recorded order. These events approximate
   measured positions. Reuse command completion, READY abort, CRC status and
   result IRQ rules. Validate with chip tests for phase, two index crossings,
   Specify, READY, and completion. Retain command-count behaviour for hosts
   that have yet to supply motor levels.
2. Keep the serialized controller prefix byte-compatible. Export the new
   timing state through a separate snapshot value, as the Spectrum Beta Disk
   spindle already does. In
   `crates/common-sinclair-zx-spectrum-amstrad-class/src/core.rs` wire the +3
   motor latch to both physical drives. Use the runtime hooks in
   `crates/runtime-sinclair-zx-spectrum/src/runtime.rs` and `src/snapshot.rs`
   to append timing to native +3 v22 snapshots. Read v20 with the old
   controller state intact and a new spindle phase at index. Qualify saves
   taken in both head-load and search, including a missing-ID search after
   its first index crossing.
3. Build and replay the published controller in Emu198x. Compare ordering,
   search waits and a full-turn repeat with the two named media controls.
   Run the normal ROM disk tests and confirm that the +2A/+2B snapshot
   format remains v20. Keep exact angle, unrecorded density information,
   motor spin-up, and the side-one wiring question outside those claims.
