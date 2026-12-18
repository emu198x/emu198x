# Save-state: serde the live machine, one pattern for the whole fleet

**Status:** binding (2026-06-26). Supersedes per-system bootstrap snapshots.

## Decision

Every system's save-state serialises the **live machine** via `serde` +
`postcard`, not a bootstrap envelope that cold-boots from ROM on restore.

The pattern (proven across 14 systems, PRs #655–668):

- The machine struct derives `serde::{Serialize, Deserialize}`. Fixed arrays
  with `N > 32` use `#[serde(with = "BigArray")]` (serde-big-array); arrays
  `≤ 32` (incl. nested like `[[bool; 8]; 10]`) serialise natively. Host-only
  buffers (audio output, `io_trace`, `ay_watch`) are `#[serde(skip)]` and
  default on restore.
- Shared **chip** crates derive serde too (additive — new trait impls, no
  behaviour change). Done so far: TMS9918, SN76489, Z80 CTC, Sega VDP,
  Intel 8255, Motorola 6845, MOS 6520 PIA, VIC-I; the Z80, 6502, 6522, and
  AY-3-8912 already did.
- The runtime snapshot envelope is a **borrowing** struct for encode (no clone)
  + an **owning** struct for decode, carrying `version`, `time`, `model_id`,
  and `machine: Option<M>`. The initial live-machine rollout bumped
  `SNAPSHOT_VERSION` from 1→2 because the old bootstrap envelope was
  incompatible. Decode checks the leading version before decoding the full
  payload, then rejects a `model_id` mismatch.
- Restore installs the deserialised machine via a new `set_machine()` that
  **re-derives the host RGBA framebuffer** from the restored chip dims before
  repainting. This sizing is **load-bearing**: runtimes whose `blank()` starts
  with an empty framebuffer Vec panic on restore without it (caught on MSX).
- Dead cold-boot restore helpers (`set_*_bytes`, `rebuild_after_restore`) are
  removed; getters still used by `queries.rs` are kept.

Tests per system: a machine-level `snapshot_round_trips_live_state` (serialise →
advance → re-serialise differs; restore the first → re-serialise byte-identical;
a poked RAM byte survives) + a runtime `decode_rejects_unsupported_version`.

## Z80 interrupt-response amendment

Z80-based live-machine runtimes use snapshot version 3. The core now preserves
the identity of an accepted NMI, IM 0, IM 1, or IM 2 response so the skipped
static walker sequence can be rehydrated mid-response. Version 2 payloads did
not carry that identity and are rejected before full postcard decode.

The core regression suite serialises and resumes every externally observable
half-cycle of all four response sequences. The Spectrum runtime additionally
round-trips and continues a machine snapshot taken during NMI acknowledgement.
The sequence representation is defined in
[Z80 interrupt snapshot identity](z80-interrupt-snapshot-identity.md).

## MC68000 level-7 amendment

MC68000 live state includes both the most recently sampled IPL value and
a pending lower-to-level-7 transition. The first prevents restore from
inventing a new transition while level 7 remains held. The second prevents
restore from losing a transition that arrived before an instruction
boundary.

The Amiga runtime envelope advances to version 20 and rejects version 19
before decoding its positional postcard payload. Stock Amiga interrupt
logic produces levels 0-6, but every Amiga snapshot embeds the CPU layout,
including the A1200's nested MC68020 wrapper. Raw CPU and machine
postcards remain unversioned; durable save states use the runtime
envelope.

The recognition rule and reset boundary are defined by
[MC68000 level-7 transition recognition](motorola-68000-level-7-transition.md).

## MC68010+ acknowledged-vector amendment

The shared MC68010-and-later interrupt path now has a reachable
continuation between interrupt acknowledge and Format/Vector frame
construction. At that boundary the selected vector may be retained in
`exc_vector`, and the pending PC in `exc_pending_pc` must survive until
the PC stack writes begin. The latter field was previously skipped by
serde even though formatted synchronous exceptions also rely on it.

The Amiga runtime envelope therefore advances from version 20 to version
21. The positional postcard layout changes to include the pending PC, and
a version-20 reader does not understand the new continuation tag. All
Amiga models reject version 20 so the common runtime retains one
compatibility boundary.

The frame rule is defined by
[MC68010+ acknowledged interrupt vectors](motorola-68010-acknowledged-interrupt-vector.md).

## MC68020+ master interrupt-stack amendment

MC68020-and-later live state includes whether a master-mode interrupt still
owes its Format-$1 throwaway frame, the SR and PC buffered by an in-flight
`RTE`, and the USP/ISP/MSP bank from which that frame is being consumed.
An in-flight `UNLK` likewise retains the exact bank associated with its saved
original pointer. This preserves its serialized continuation identity; it does
not claim an MC68020 master-stack fault-recovery path. Format-$A entry and
return retain their step counter and saved frame PC. That preserves the current
structural frame continuation; it does not imply that precise Format-$A
pipeline or fault-rerun state is implemented. The live SR alone cannot
reconstruct these continuation boundaries: interrupt entry switches from MSP
to ISP between frames, while Format-$1 `RTE` applies an intermediate SR before
restarting on whichever of the three stacks it selects.

The Amiga runtime envelope therefore advances from version 21 to version 22.
A positional version-21 payload does not contain those fields. Every Amiga
model rejects it before decoding the machine payload so the shared runtime
retains one compatibility boundary.

The stack-selection and frame rules are defined by
[MC68020 master-mode interrupt stacks](motorola-68020-master-interrupt-stacks.md).

## MC68020/MC68030 dynamic bus-sizing amendment

MC68020/MC68030 live state includes the logical transfer that owns the current
physical bus phase: its original and remaining size, complete write operand,
partial read accumulator, current SIZ value and physical D31-D0 write image.
A responder reports its port width independently for every phase, so restoring
only the compatibility byte/word bus-cycle view can lose accepted bytes or
repeat a completed write.

The Amiga runtime envelope therefore advances from version 22 to version 23.
A positional version-22 payload does not contain the logical transfer state.
Every Amiga model rejects it before decoding the machine payload so the shared
runtime retains one compatibility boundary.

The transfer contract is defined by
[MC68020/MC68030 dynamic bus sizing](motorola-68020-dynamic-bus-sizing.md).

## TMS9918 pending-access amendment

The TMS9918 performs a CPU data-port access only in a free VRAM access
window, up to 38 dots after the port is touched (#1145). Between the two the
chip holds the access: its kind, and the dots left to its window. The byte a
write stores is already in the serialised read-ahead latch. A snapshot taken
in that gap and restored without the access would lose a VRAM write or a
read-ahead byte, so the live chip carries it.

The seven runtimes built on the chip advance their envelopes: ColecoVision,
Memotech MTX, SG-1000 and Sord M5 from 4 to 5; MSX, Spectravideo SV-328 and
Tatung Einstein from 5 to 6. Each rejects the previous version before
decoding, because the positional payload gains a field mid-chip. The
overrun counter beside it is observation only and is skipped.

## Sega VDP pending-access amendment

The Master System and Game Gear VDP performs a CPU data-port access in a free
memory cycle, up to 38 dots after the port is touched (#1614). Between the two
the chip holds the access: its kind, the address it was made at, and the dots
left to its window. The byte a write stores is already in the serialised data
buffer. A snapshot taken in that gap and restored without the access would
lose a VRAM or CRAM write or a read-ahead byte, so the live chip carries it.

The Master System class runtime, which serves both machines, advances its
envelope from 7 to 8 and rejects version 7 before decoding, because the
positional payload gains a field mid-chip. The overrun counter beside it is
observation only and is skipped.

## Sega cartridge mapper amendment

A Master System or Game Gear cartridge carries either Sega's mapper or
Codemasters' (#214), and the two page through different addresses. The
live machine records which one its cartridge has, so the class runtime
advances its envelope from 8 to 9 and rejects version 8 before decoding.

## Amiga floppy drive chain amendment

An Amiga takes up to four floppy drives, DF0 to DF3 (HRM Appendix E). The
live machine holds them as one chain: which external drives are fitted,
each drive's mechanism, and the select lines from the last CIA-B port B
write. The encoded-track cache is keyed by drive as well as cylinder and
head. The runtime envelope carries the image in each drive, not only DF0's,
so a restore reattaches every disk without modelling a new insertion, and
rejects an image persisted for a drive that is not fitted.

The Amiga runtime envelope therefore advances from version 62 to version 63
and rejects version 62 before decoding, because the positional payload
replaces the single drive and the single DF0 image.

## MC68000 trace amendment

A trace exception follows an instruction that began with T1 set (MC68000
User's Manual §6.3.8). Whether one is due is fixed when the instruction
begins, so a snapshot taken mid-instruction must carry it, or a restore
would run the instruction untraced. Trace-mode decoders in disk loaders
and copy protection depend on every step.

The CPU's live state therefore includes the pending trace, and the Amiga
runtime envelope advances from version 63 to version 64 and rejects
version 63 before decoding. The Amiga is the only runtime built on the
680x0 cores.


## MC68000 early final prefetch amendment

The 68000 makes an instruction's final prefetch before its trailing
internal clocks or its last write, not after (SingleStepTests' bus
transactions; MAME and Moira agree). The core reads that word into a
holding slot and installs it when the next instruction is promoted, so
between the prefetch and the promotion the held word is live state. A
snapshot taken there must carry it, or a restore would refetch the word and
shift every later bus access by one cycle.

The CPU's live state therefore includes the held word, and the Amiga
runtime envelope advances from version 64 to version 65 and rejects
version 64 before decoding.
## Accelerator bridge motherboard-slot amendment

A CIA access is a VPA cycle synchronised to the E clock, and behind an
accelerator bridge (the GVP A530) that wait is counted in the bridge's
motherboard slots, not in the accelerator's own clocks. The count belongs
to the access in flight, so a snapshot taken while a CIA access waits must
carry it, or a restore would restart the wait and shift the access by up
to an E period.

The bridge's live state therefore includes the count, and the Amiga
runtime envelope advances from version 65 to version 66 and rejects
version 65 before decoding.

## Amiga C1 bus-cycle amendment

A stock 68000 cycle that the board synchronises to C1 makes its access on
one half of the CCK and is answered on the next tick, and it competes for
the DMA cell one CCK behind its access
([amiga-cpu-bus-cycles-sync-to-c1.md](amiga-cpu-bus-cycles-sync-to-c1.md)).
Between those ticks the answer is live state, and so is the previous CCK's
DMA occupancy. A snapshot without them would drop an access already made, or
admit the CPU into a cell DMA held.

The machine snapshot carries both (`C1BusSync`). The Amiga runtime envelope
advances from version 68 to version 69 by appending that state after the
unchanged version-68 envelope. While the envelope encodes or decodes, a
scoped guard makes the machine snapshot's own copy of the field take no
bytes. So the frozen version-66 and version-67 board fixtures still decode
byte for byte, and they start with no cycle in flight, which is what the
older model they were saved from always had. A machine snapshot encoded on
its own still carries the field.

Version 74 (2026-12-15) drops the previous CCK's DMA occupancy, because an
access now uses its own CCK's cell. It also drops the Paula IPL stage's write
hold and widens the stage from four levels to five. Versions 69 to 73 still
load. Each keeps its pending answer, and the stage settles at Paula's current
level, as it does for saves older than version 70. A level change that was in
flight when an older save was made therefore reaches the CPU up to two colour
clocks sooner after loading.

Version 75 (2026-12-16) appends two flags: whether sprite DMA was enabled as
each of the last two CCKs ended
([amiga-sprite-dma-lifecycle.md](amiga-sprite-dma-lifecycle.md)). Versions 66
to 74 still load, and take the current setting for both.

Version 76 (2026-12-16) appends the blitter interrupts that Agnus has raised
and `INTREQ` does not show yet
([amiga-blitter-completion-pipeline.md](amiga-blitter-completion-pipeline.md)).
Versions 66 to 75 still load, with none in flight: they were saved with
`INTREQ` already set.

Version 77 (2026-12-16) appends one byte: the BPLEN and vertical-window levels
on their way to the enhanced bitplane run logic, and its run latch one clock
ago ([amiga-enhanced-ddf-hard-limits.md](amiga-enhanced-ddf-hard-limits.md)).
Versions 66 to 76 still load and take the current settings for both levels.
A start or stop that an older save held pending for a clock happens on the
next clock instead.

Version 78 (2026-12-18) appends the 68000's interrupt level history; see
[the MC68010 amendment](#mc68010-interrupt-level-history-amendment). Versions
66 to 77 still load, with an empty history.

## MC68000 interrupt sample-point amendment

An instruction takes an interrupt on the level synchronized when its final
prefetch began (MC68000 User's Manual 5.3; see
[MC68000 interrupt sample point](motorola-68000-interrupt-sample-point.md)).
Between that prefetch and the boundary the latched level is live state, so
the CPU's layout gains `prefetch_ipl`, after `level7_transition_pending`.
On the Amiga, Paula's IPL output stage holds the levels on their way to the
pins, so each Amiga machine snapshot gains it as its last field.

Every envelope that embeds the CPU advances: Amiga 69 to 70, Atari ST 1 to
2, Mega Drive 2 to 3, Neo Geo 1 to 2. Unlike earlier CPU amendments, the
previous version is migrated rather than rejected. The Atari ST, Mega Drive
and Neo Geo read it inside
`motorola_68000::snapshot_layout::with_layout_before_prefetch_latch`, which
skips the missing field. The Amiga follows its C1 amendment instead: version
70 appends the latch and the Paula stage after the version-69 tail, and the
envelope body is always encoded and decoded inside that scope and
`common_commodore_amiga::paula_ipl::with_layout_before_paula_ipl_stage`, so
the body keeps its version-68 bytes in every version. The CPU restores with no latched level, as
after reset; its boundary compares the synchronized level until its next
prefetch latches one. The Paula stage settles at Paula's current level,
because those saves drove the pins with it directly. Every other byte is
kept, and tests re-encode the migrated save in the older layout and compare
it with the original bytes. Older builds reject the new versions in their
version check, before decoding the payload.

## MC68010 interrupt level history amendment

Some 68010 instructions take the interrupt level from up to ten clocks before
their final prefetch
([The 68010 takes some levels early](motorola-68000-interrupt-sample-point.md#the-68010-takes-some-levels-early)).
So the CPU's layout gains `interrupt_history` after `prefetch_ipl`: the
synchronized level of the last ten clocks and how far back the current
instruction looks.

Every envelope that embeds the CPU advances: Amiga 77 to 78, Atari ST 2 to 3,
Mega Drive 3 to 4, Neo Geo 2 to 3. The Atari ST, Mega Drive and Neo Geo read
the previous version inside
`motorola_68000::snapshot_layout::with_layout_before_interrupt_history`, and
the one before that inside `with_layout_before_prefetch_latch`, which now skips
both fields. The Amiga appends the history to its tail and keeps its body in the
version-68 layout. Every older save restores with an empty history. A 68000
never looks back, so its saves continue exactly as before. A 68010 restored
within ten clocks of a level change can take that interrupt one instruction
early or late. Tests re-encode migrated saves in the older layout and compare
them with the original bytes.

## Atari (decided 2026-06-26): use serde, same as everyone else

The Atari chips (TIA, RIOT/6532, ANTIC, GTIA, POKEY, MARIA) carry **hand-rolled
`save_state()`/`load_state()` byte methods** from an earlier design. We serde
them like every other chip rather than wiring those byte methods into the
runtime — one consistent path across the fleet, no per-family special case.

The hand-rolled byte methods are **left in place** (out of scope to remove, same
as the TMS9918/SN76489/CTC/6845/PIA which also had them). Removing the now-dead
methods is a separate cleanup, not part of the save-state conversions.

## Known gap

Round-trip tests are **machine-level** (postcard on the struct). The runtime
`set_machine` + RGBA-repaint path is verified by mirroring `rebuild_machine` +
code review, not by a runtime-level restore test. A small per-system
run→snapshot→restore→run test would close this — tracked as a follow-up.

## Related documents

- [Z80 interrupt snapshot identity](z80-interrupt-snapshot-identity.md)
- [MC68000 level-7 transition recognition](motorola-68000-level-7-transition.md)
- [MC68000 interrupt sample point](motorola-68000-interrupt-sample-point.md)
- [MC68010+ acknowledged interrupt vectors](motorola-68010-acknowledged-interrupt-vector.md)
- [MC68020 master-mode interrupt stacks](motorola-68020-master-interrupt-stacks.md)
- [MC68020/MC68030 dynamic bus sizing](motorola-68020-dynamic-bus-sizing.md)
- [Amiga disk rotation and DMA arbitration](amiga-disk-dma-fifo-arbitration.md)
- [Runtime internal shape](runtime-internal-shape.md)
- [Spectrum architecture review](https://github.com/emu198x/sinclair-zx-spectrum/blob/main/decisions/spectrum-architecture-review.md)

## Spectrum +3 disk-write amendment

The +3 controller now serializes its mounted in-memory images, per-drive write
permission, and in-flight Write Data state. Retained source bytes remain input
provenance and must not overwrite the live image during restore. This preserves
completed writes and the byte deadline/prefix of an interrupted write without
writing back to any loaded host path.

Spectrum runtime snapshots advance from version 4 to 5. Version 4 is rejected
before positional payload decode. This compatibility boundary was explicitly
approved for the bounded ROM SAVE → erase RAM → LOAD qualification. CPC keeps
its existing version: its current machine does not embed this controller.

Format Track, foreign-format export and a legacy version-4 migration are outside
this amendment. The remaining disk-work acceptance is tracked in issue #45;
the bounded Write Data defect is issue #1764.
