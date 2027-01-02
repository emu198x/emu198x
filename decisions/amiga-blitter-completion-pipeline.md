# Decision: Amiga blitter completion pipeline

**Date:** July 2026

## The question

In what order do main blitter completion, BZERO, the final D write,
`DMACONR.BBUSY`, Copper BFD synchronization and the blitter interrupt
source change at the end of a blit?

## Evidence

The third-edition *Amiga Hardware Reference Manual*, printed pages
186–187, defines the software-visible contract. The busy flag indicates
that a blit is in progress; software must wait for completion before it
uses the results; the blitter interrupt flag is set whenever a blit
finishes; and BZERO is valid only after completion, including when the D
DMA channel is disabled.

Printed page 188 describes a two-stage internal pipeline and illustrates
typical bus sequences with the final D transfer trailing the source
cycles. Printed page 189 explicitly limits that table to an illustration
and does not guarantee its cycle order. It is therefore evidence for a
completion pipeline, but not primary evidence for exact CCK offsets.

Printed page 220 describes BLIT as meaning that the requested transfer
has completed and that the blitter is ready for another task. Appendix
A, printed page 275, says that BFD clear requires the blitter-finished
condition, in addition to the beam comparison, before the Copper can
leave `WAIT` or perform `SKIP`. These descriptions define external
semantics. They do not specify the relative latching times of
`DMACONR`, the Copper and the interrupt path.

The inspected WinUAE revision
`c32694e338fa5f34977f522eb4898adb069d2e73` provides the strongest
available implementation evidence for those relative times. In its
cycle-exact path, a pre-AGA, non-line blit with D enabled reaches main
finish before its last result and final D transfer have drained. Main
finish clears `blit_main` and emits the blitter interrupt source. The
last result reaches BZERO on the following CCK, and the final D transfer
occurs one CCK after that.

WinUAE gives the two busy consumers different completion holds. Its
`DMACONR` path reports busy through the main-finish CCK and can report
idle on the following CCK. Its Copper path reports busy for one
additional CCK and can first satisfy BFD-clear synchronization on the
final-D CCK.

For AGA, that revision delays main finish and the interrupt source until
the final D stage of a non-line D-channel blit. The ordinary
`DMACONR` and Copper holds are then applied after that delayed finish.
Its line path finishes with the final D write, or with the cycle on
which that write would have occurred when one-dot suppression removes
it. That suppression is defined separately by
[Amiga blitter line-mode ONEDOT](amiga-blitter-line-onedot.md). A
non-line blit without D does not take the AGA final-D delay.

The inspected Minimig revision
`3ab91cd9220d4d047886d215b515227cbe568bdd` corroborates the pre-AGA
three-stage area-blit order. Its final normal `BLT_D` state asserts
`done`, followed by an empty `BLT_E` propagation state and the final D
write in `BLT_F`. D-disabled blits bypass the two trailing states, and
line blits finish in their final write or would-be-write state. Minimig
feeds one busy signal to both `DMACONR` and the Copper, and its Copper
source describes its cycle-exact behaviour as incomplete. It is
therefore corroboration for the pipeline shape, not authority for the
two observer timings.

The inspected vAmiga revision
`60fd1e6b69dcd77c9f44d1291bd37ec715362ab0` separately tracks BBUSY and
the longer-lived running state. `DMACONR` consumes BBUSY, while Copper
BFD consumes the running state and receives a termination notification.
This corroborates the need for separate observers. Its instruction
recipes and delayed Paula interrupt scheduling do not match WinUAE at
every boundary, so they do not establish the exact offsets selected
here.

No primary hardware trace in the repository samples all of BZERO,
destination memory, `DMACONR`, Copper progress and the interrupt source
across original Agnus, ECS Agnus and Alice. The exact offsets below are
therefore a compatibility decision based principally on the pinned
WinUAE implementation. The manual remains authoritative for the
software-visible meaning of completion.

## The decision

Blitter completion is a serialized pipeline, not a single busy-to-idle
edge. The implementation preserves main finish, last-result processing,
the final D transfer, internal drain, the source interrupt and the two
external busy observations as distinct events.

In the table below, `F` is the CCK on which the main word or line count
finishes. `F+1` and later labels describe the ordered completion CCKs in
an uninterrupted sequence. “First idle” means the first CCK on which
that consumer may observe the blitter-finished condition; it does not
mean that a CPU read or Copper fetch completes on that CCK.

| Case | Source `INT_BLIT` | Final BZERO result | Final D | Internal drain | `DMACONR` first idle | Copper BFD first idle |
| --- | --- | --- | --- | --- | --- | --- |
| Pre-AGA area blit with D | `F` | `F+1` | `F+2` | `F+2` | `F+1` | `F+2` |
| AGA area blit with D | `F+2` | `F+1` | `F+2` | `F+2` | `F+3` | `F+4` |
| Area blit without D, pre-AGA | `F` | `F` | none | `F` | `F+1` | `F+1` |
| Area blit without D, AGA | `F` | `F` | none | `F` | `F+1` | `F+2` |
| Line blit with an emitted D write, pre-AGA | `F` | by `F` | `F` | `F` | `F+1` | `F+1` |
| Line blit with an emitted D write, AGA | `F` | by `F` | `F` | `F` | `F+1` | `F+2` |
| Line blit with final D suppressed by ONEDOT, pre-AGA | `F` | by `F` | none | `F` | `F+1` | `F+1` |
| Line blit with final D suppressed by ONEDOT, AGA | `F` | by `F` | none | `F` | `F+1` | `F+2` |

Pre-AGA covers A1000 and later original Agnus revisions as well as ECS
Agnus. AGA denotes Alice.

Internal busy remains asserted until the completion pipeline drains. It
continues to govern completion-stage admission. It is not cleared merely
because the pre-AGA source interrupt has been emitted or because `DMACONR`
can already report idle. A later size write may replace the active operation
without first draining that pipeline, as defined by
[Register writes during an active blit](amiga-mid-blit-register-writes.md).

Blitter-nasty ownership is stage-aware rather than a synonym for the
longer internal drain. The result stage uses no chip-bus cell, so it owns
none. The final D write that follows it is an ordinary blitter transfer:
with `BLTPRI` set it takes the first cell that DMA leaves free, ahead of a
waiting CPU. Until 2026-12-16 Emu198x dropped the priority at main finish, so
the CPU could take that cell and push the write one cell later.

The blit on line $6C of vAmigaTS `irqtim15` shows the difference. On the A500
photo, the mark the CPU paints after the interrupt sits where it would if the
CPU had waited for the write. Without the priority, no interrupt delay from
one to seven CCKs puts it there.

The source interrupt is emitted once:

- at main finish for pre-AGA area blits with D;
- at elapsed `F+2` for AGA area blits with D, independently of D admission; and
- at `F` for line blits and area blits without D on every revision.

This is the Agnus/Alice source event. `INTREQ` shows it later.

### From Agnus to INTREQ

`INTREQ` shows the blitter's request three CCKs after the blit's last main
cycle is admitted to the bus. That holds for copies with any mix of channels,
for fills and for lines. It does not depend on the final D write: when that write waits for
the bus, the interrupt does not.

*Agnus MOS Logic* (Amiga Corporation, 1983) shows why. On sheet 6, "Blitter
status", the signal that ends a blit, `BRF`, does two things. It clears the
busy flag, and it sets the latch that drives the `INT3*` pin into Paula.
Nothing from the final D write reaches either. The sheet describes a
pre-production design and gives no clock counts, and it does not show Paula's
input.

The figure of three is measured, from Dirk W. Hoffmann's A500 ECS photos of
vAmigaTS `Agnus/Blitter/irqtim`. The Copper starts 105 blits of different
shapes and phases per test, and the CPU paints a mark when it takes the
interrupt. In the 22 tests that use ordinary blits, all 105 marks match the
photo once the delay and the priority rule above are both in place.

Against vAmiga's reference images, the two changes contribute as follows:

| Interrupt | Final D write | Differing pixels, 29 tests | Tests that match |
|---|---|---:|---:|
| At Agnus's source event | No priority | 42,976 | 0 |
| Three CCKs after the last admission | No priority | 7,616 | 21 |
| **Three CCKs after the last admission** | **Priority** | **0** | **29** |

Those counts are from before line widths were modelled. Seven of the 29 then
matched vAmiga but not the photo: `irqtim1l`, `irqtim11l1`, `irqtim11l3`,
`irqtim11l4`, `irqtim15l1`, `irqtim15l3` and `irqtim15l4`. They draw lines with
a blit width other than two words, which vAmiga ignores. Since 2 January 2027 a
line takes height x width x 2 CCKs, or 3 with channel B on, and every mark in
those photos that can be measured matches
([#2791](https://github.com/emu198x/emu198x/issues/2791)). They now differ from
vAmiga, so 22 of the 29 match it.

Alice raises its source later for a D-enabled area blit (the table above).
Emu198x counts the same three CCKs from that source, so `INTREQ` changes two
CCKs after `DMACONR` goes idle. No photo checks that
([#2794](https://github.com/emu198x/emu198x/issues/2794)).

`BlitterInterruptStage` holds the requests on their way. It is Amiga-only and
lives with the machine, not in the Agnus crate, because it spans two chips.

BZERO follows result generation, not destination writeback. A
D-disabled area blit therefore produces its final BZERO value at `F`
despite having no final D stage. For an area blit with D, the last result
updates BZERO at `F+1`; the same result reaches destination memory at
`F+2`. The implemented line pipeline has generated the final result by
its final D CCK.

The final-result stage is internal and advances on the CCK after `F`
without requiring a bus grant. The final-D stage requires the existing
blitter progress grant and remains pending until it receives one. The
`F+2` final-D label describes the current uninterrupted native transfer;
contention can delay that write. Alice's source finish is independently
clocked at elapsed `F+2`, even while D admission is denied. Its observer
holds begin at that source event, and internal busy remains asserted until
the pending D transfer drains. A delayed write must not emit a second source
interrupt.

The registered FS-UAE revision
`f362278ccd4c60991caac3b4d240d4a3f751bea2` corroborates this distinction:
`blitter_next_cycle_always()` shifts Alice's finish delay before
`generate_blitter()` tests DMA enable or allocation. The live 48-row
BFD-ignore probe has six width-two cases where source finish is at `F+2`
and final D memory service is at `F+3`. This is software-reference evidence,
not a silicon measurement. The reference also separates D admission from
memory service by one CCK; the shared request/address/service integration
remains outstanding, so the table does not establish physical memory-service
offsets for that pipeline.

`DMACONR.BBUSY` and Copper BFD retain separate completion observations.
For a source-finish event `S`, `DMACONR` remains busy through `S` and
can first report idle at `S+1`. Copper BFD first sees idle at `S+1` for
pre-AGA line and D-disabled area blits. It first sees idle at `S+2` for
pre-AGA D-enabled area blits and on Alice.

Dirk Hoffmann's A500 ECS and A500+ hardware photographs in
[vAmigaTS](https://github.com/dirkwhoffmann/vAmigaTS/tree/119af0adc097a93ce5b6d3bfd30f72efd44f0fa8/Agnus/Blitter)
show the raster edges for `sblit4`, `copbbusy0` and `copbbusy11l`.
Registered to the fixtures' ruler and palette marks, the edges favor a
Copper fetch two CCK earlier when the modeled blitter finish is on an
even beam position. The odd-position finishes retain their fetch timing.
On the model, dropping the extra hold after a direct finish lets the
next odd WAIT comparison proceed and leaves final D service and the
source interrupt at the same CCK. The photographs support this
pre-AGA raster behavior. They do not measure BFD directly or establish
Alice timing.

A line-mode ONEDOT operation still generates its D result and advances
the line pipeline, but a suppressed D does not drive the chip bus. If
the final operation is suppressed, `F` is its would-be-write CCK and
the ordinary source and observer rules begin there.

## Save-state compatibility

The completion phase, both observer holds, whether the source interrupt
has already been emitted and the same-CCK blitter bus-use state are
hidden execution state. They are serialized rather than
reconstructed from channel pointers, BZERO, memory or current busy
observations.

The completion state introduced Amiga runtime schema version 17, which
rejected version 16 before payload decoding. A version-16 snapshot can
identify an active blit but cannot distinguish main finish from result
drain or final D, nor can it recover which observer must remain busy
after the source event. Guessing would risk a duplicate interrupt, a
missing final write or a one-CCK Copper difference.

The later line-mode decision advanced the envelope to version 18 for
serialized ONEDOT, texture-phase and current-CCK arbitration state.
Accepted MC68000 interrupt-acknowledge identity advanced it to version
19. Level-7 sampled input history and a pending transition advanced it
to version 20. MC68010+ acknowledged-vector identity advanced it to
version 21, and MC68020+ master-stack interrupt/RTE identity advanced it
to version 22. Later changes are recorded in
[Save-state: serde the live machine](savestate-live-machine-serde.md).

Raw postcards of the affected Agnus and machine types remain
unversioned and change positional layout. Durable save states must use
the versioned runtime envelope.

## Model boundary

The `F` offsets select the best-supported compatibility model; the
hardware manual does not prove them. Tests should describe them as
pinned emulator behaviour unless a primary trace replaces that
evidence.

The table describes the current uninterrupted native completion stages.
Bus contention stretches D admission and retirement, while Alice's source
finish and the two observer holds continue independently. This does not
establish physical Alice timing from a silicon trace.

The machine's custom-register path does not drain an active blit before
applying another blitter-register write. CPU and Copper writes reach the same
dispatcher after ordinary arbitration, and every blitter pipeline stage
remains scheduler-visible. Exact per-channel effects of changing a non-size
register after an operation has begun remain outside this completion decision.

A `DMACONR` first-idle CCK describes the chip-side status input. It does
not include CPU bus-read latching or processor instruction timing.
Likewise, the Copper first-idle CCK identifies the BFD input; it does
not define the bus slot on which the Copper wakes, fetches its next word
or performs a `MOVE`.

## Deferred behaviour

This decision does not define:

- exact physical memory-service offsets in the shared DMA request pipeline;
- exact channel-pipeline effects of changing pointer, mask, modulo, control or
  data registers during an active blit;
- the Copper's first request and fetch after a BFD-clear wait becomes
  eligible; or
- same-CCK cancellation or arbitration between a waking Copper and the
  remaining completion pipeline.

Those paths need direct integration tests and, for a silicon claim,
stronger primary evidence.

## Verification

Hermetic tests cover:

- pre-AGA area completion at `F`, `F+1` and `F+2`, including early
  source interrupt, BZERO and final D;
- AGA area completion through `F+4`, including the delayed source
  interrupt and both observer holds;
- D-disabled area and line-mode completion without the area-D tail;
- line-mode ONEDOT completion on a bus-free final would-be D;
- `DMACONR` and Copper BFD observing their separate first-idle CCKs;
- no duplicate source interrupt while later completion stages drain;
- deterministic continuation across unavailable progress grants; and
- runtime snapshot round-trip during pre-AGA and Alice final-D tails,
  plus rejection of version-16 envelopes.

The contention regression denies Alice's final D for one, two and seven
CCKs, requires source finish at `F+2` and checks both observer holds. A live
runtime test disables blitter DMA after the final result, saves with source
finish emitted and D still pending, and compares restored execution through
observer expiry and eventual writeback without reasserting an acknowledged
interrupt. Existing saved completion fields represent this state in version
50; this correction adds no schema field.

## Drift triggers

Reject these patterns:

- clearing internal busy while a result or final D stage remains;
- using one completion flag for internal drain, `DMACONR` and Copper
  BFD;
- treating the internal result stage as a nasty-owned chip-bus transfer;
- letting the CPU take a free cell from a pending final D write while
  `BLTPRI` is set;
- tying `INTREQ`'s BLIT bit to the final D write;
- delaying the pre-AGA source interrupt until the final D write;
- emitting the AGA D-channel source interrupt at the earlier main
  finish;
- deriving BZERO from whether D writes memory;
- collapsing the line or D-disabled cases into the area-D pipeline;
- charging a suppressed ONEDOT D as a final bus transfer;
- treating the source event as proof of same-CCK `INTREQ` or IPL
  propagation; or
- reconstructing completion phase or observer holds during snapshot
  restore.

## Related Documents

- [Agnus blitter startup before the first channel operation](amiga-agnus-blitter-startup.md)
- [Amiga register writes during an active blit](amiga-mid-blit-register-writes.md)
- [Amiga blitter line-mode ONEDOT](amiga-blitter-line-onedot.md)
- [Amiga blitter line texture phase](amiga-blitter-line-texture-phase.md)
- [Copper WAIT and SKIP comparison phase](amiga-copper-wait-skip-comparison.md)
- [One Agnus DMA-slot authority per CCK](amiga-single-slot-authority.md)
- [Amiga full-family architecture review](amiga-full-family-architecture-review.md)
- [Live-machine save-state serialization](savestate-live-machine-serde.md)
