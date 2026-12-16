# Decision: Derive Amiga sprite DMA requests from comparator state

**Date**: July 2026

## The decision

Agnus stores each sprite's VSTART, VSTOP and latent data-active state.
It derives control and data requests from those values and the current
beam position:

- on OCS, the fixed control-refetch boundary is line 25 for the
  configured PAL region and line 20 for NTSC;
- on ECS and AGA with `BEAMCON0.VARVBEN` clear, `BEAMCON0.PAL` selects
  the line-25 or line-20 fixed boundary;
- with `VARVBEN` set, `VBSTOP` replaces the fixed boundary regardless
  of `VARBEAMEN` or region;
- that boundary requests control words without overwriting VSTOP;
- a VSTOP match requests control words and disables data state;
- a VSTART match enables data state when VSTOP does not also match;
- no VSTART/VSTOP comparison or ordinary data request occurs inside
  the selected vertical-blank interval;
- fixed timing clears data state at the final field line; programmable
  timing derives reset from its explicit `VBSTOP` event and may carry
  active state across counter wrap.

VSTOP takes precedence when VSTART and VSTOP match on the same line.
The selected reset boundary likewise takes precedence over VSTART and
stale data state, so the sprite fetches control words there.

Programmable blanking treats `VBSTRT` as the inclusive blank start and
`VBSTOP` as the exclusive blank stop plus the one-line reset event. A
start greater than the stop wraps across line zero. Equal start and
stop values describe an empty blank level, but the stop event still
resets sprites and requests control. An explicit `VBSTOP` of zero
therefore refetches control on line zero; data can begin on line one.

The programmed blank level is an edge-driven latch, not a range
reconstructed from the current register values. On each line entry,
`VBSTRT` sets the hidden level before `VBSTOP` clears it and emits the
one-line sprite-reset event. The programmed generator advances
independently of `VARVBEN`; that bit selects either the accumulated
programmed state or the fixed state.

Writes during a line do not create, cancel or replay line-entry events.
Writing `VBSTOP` equal to the current line therefore does not
manufacture a reset, and changing it after a stop edge does not cancel
the event already held for that line. This historical state can cross
the field-counter wrap when the programmed stop line is unreachable.

Comparator state evolves independently of `DMAEN` and `SPREN`.
`SPREN` does not create a request: together with `DMAEN`, it only lets
an existing control or data request claim the sprite's scheduled bus
opportunities. Enabling sprite DMA after VSTART and before VSTOP can
therefore expose an already-active data request. Leaving it disabled
through VSTOP removes that latent request.

### When a change to the enable takes effect

Agnus requests a sprite word in one CCK and fetches it two CCKs later. The
enable (`DMAEN` and `SPREN`) reaches the two halves of that fetch at
different times. For a request in CCK R:

- the bus cell and the destination register follow the enable as it stood at
  the end of R − 2;
- the pointer follows the enable as it stood at the end of R − 1.

So a write in R − 1 splits the fetch:

| Write in R − 1 | Bus cell | Register | Pointer |
|---|---|---|---|
| Sprite DMA on | Free | Not written | Steps past the word |
| Sprite DMA off | Taken | Not written | Stays |

A write in R itself is too late to affect that fetch.

If the word lost this way is a control word, `SPRxCTL` is not written, so
Denise keeps the sprite armed and repeats its last data on every line until
the next control word. That is the long sprite in `sprenacop1`.

Both direct `SPRxPOS`/`SPRxCTL` writes and DMA-fetched control words
re-evaluate the comparator state for the current line. This keeps the
CPU, Copper and sprite-DMA paths on the same state machine.

Denise does not apply a second VSTART/VSTOP display window. Writing
`SPRxDATA` arms its horizontal comparator and writing `SPRxCTL`
disarms it. In manual mode, unchanged data therefore reaches the
horizontal comparator and shifter at HSTART on every line. That
repetition does not by itself guarantee visible output: normal sprite
contribution is also subject to Denise's line-local BPL1DAT prerequisite,
defined in
[Denise BPL1DAT sprite visibility](amiga-denise-bpl1dat-sprite-visibility.md).
In DMA mode, vertical extent emerges because Agnus supplies fresh line
data between its comparators and supplies control words at VSTOP.

The horizontal comparison loads Denise's sprite shifter; newly loaded data
reaches display and collision logic one low-resolution pixel later. That
separate phase decision is defined in
[Amiga sprite horizontal output phase](amiga-sprite-horizontal-output-phase.md).

The implementation does not claim physical reset values for the
write-only programmable comparators. ECS and AGA seed untouched
`VBSTRT` and `VBSTOP` shadows to an out-of-domain sentinel, following
WinUAE. Once any supported programmable vertical register has been
written, line-entry comparisons begin, but an untouched blank edge
remains unarmed. This prevents an unrelated `VTOTAL`, `VSSTRT` or
`VSSTOP` write from manufacturing a line-zero blank event.

Early OCS Agnus revisions compare nine-bit VSTART and VSTOP values.
Enhanced Agnus revisions beginning with Fat Agnus 8372A, plus AGA
Alice, add a tenth comparator bit: `SPRxCTL` bit 6 supplies VSTART[9]
and bit 5 supplies VSTOP[9]. This includes 8372A paired with OCS
Denise in later A500 and A2000 machines. The capability follows the
Agnus revision, not the Denise revision, whole-chipset wrapper, region
or `BEAMCON0` mode. A later `SPRxPOS` write replaces the low VSTART
byte while preserving both selected high bits; every `SPRxCTL` write
replaces both high-bit values.

The ten-bit coordinates compare exactly against the full programmed
beam position. They do not alias when beam V10 is set. The inspected
evidence does not establish physical aliasing above line `$3FF`, so the
implementation follows WinUAE's exact comparison rather than inferring
modulo-1024 behaviour from Minimig's ten-bit comparator input.

The mixed 8372A + OCS Denise machine path composes the ECS Agnus
extension layer with OCS Denise. It therefore implements the 8372A
identity, chip-RAM ceiling, ten-bit sprite comparators, extended blit
registers, DIWHIGH display-DMA gating and the currently modelled
programmable timing and blanking registers. The ECS Agnus extension
layer remains incomplete beyond that implemented surface.

The ROM-gated A2000 regression now boots Kickstart and Workbench 2.04,
observes more than 200 drive steps, records guest writes to `BLTSIZH`
and finishes with a non-trivial framebuffer while OCS Denise continues
to report `$FFFF` at `DENISEID`. A headless capture at the same waypoint
shows a coherent AmigaDOS keymap-selection screen. This is a software
compatibility waypoint, not a pixel-accuracy golden; an independently
sourced reference capture is still required before the image can become
a trusted golden.

Programmable blanking for sync outputs, VERTB, CIA timing and Copper
restart is separate from this sprite-DMA decision.

## Evidence boundary

The timing of a change to the enable comes from photos of an A500 with an OCS
chipset and one with an ECS chipset, published with Dirk W. Hoffmann's
vAmigaTS: `Agnus/Registers/DMACON`, tests `sprenacop1` to `3`, `sprdiscop1` to
`3`, `sprenacpu1` to `3` and `sprdiscpu1` to `3`. The stripes that the CPU
paints show which cells were free. The sprites show which words were loaded.
The rule matches every stripe I could read in the 18 photos I compared, and
the sprites in them. The other six, the OCS photos of the CPU-driven tests,
start from a different CPU position and I could not compare them line by line.

`bltspr1` and `bltspr2`, from the same folder, were not used to find the rule
and agree with it. They time a blit while the Copper switches sprite DMA off
and on. The cells still taken after the switch delay the blitter, and the blit
now ends where both A500 photos show it.

vAmiga's reference images agree with the photos on the stripes but not on the
sprites in the enable tests: they end sprites that the photos show continuing.
The `sprena*` scripts therefore still differ from those references, and the
difference is expected.

*Agnus MOS Logic* (Amiga Corporation, 1983), sheet 7, "Sprite DMA Control",
shows one gate driving both the pointer select and the destination register
from the sprite enable. It does not show when each is sampled. I have no photo
of these tests on an A1200, so using the same rule for AGA is an assumption.

The *Amiga Hardware Reference Manual*, third edition (Commodore-Amiga, Addison-Wesley, 1991), documents:

- the fixed vertical-blank boundaries as line 20 NTSC and line 25 PAL
  (printed page 219, PDF page 234);
- VSTART activation, VSTOP termination and the control/data sequence
  (printed pages 124–126, PDF pages 139–141);
- manual mode repeating armed data on every line until `SPRxCTL`
  disarms the sprite (printed page 123, PDF page 138);
- the visible consequence of disabling sprite DMA between VSTART and
  VSTOP (printed page 109, PDF page 124);
- programmable `VBSTRT`/`VBSTOP` and vertical total behaviour (printed
  page 303, PDF page 318);
- the `BEAMCON0.VARVBEN` selector, independently of `VARBEAMEN`
  (printed page 304, PDF page 319).

The *A500/A2000 Technical Reference Manual* identifies `SPREN` as the
sprite-DMA enable and permits processor writes to `SPRxPOS`/`SPRxCTL`
(pages 208 and 210–211).

The third-edition hardware manual's main register descriptions call
`SPRxCTL` bits 6–4 unused, while its ECS sprite-positioning table
defines horizontal bit 3 but does not positively define bits 6/5. The
enhanced vertical mapping is therefore recorded as undocumented ECS
behaviour, not as a manufacturer-documented extension. Independent
compatibility evidence supports the boundary:

- WinUAE gates bit-6 VSTART[9] and bit-5 VSTOP[9] on `ecs_agnus`; its
  historical changelog records the ECS/AGA implementation as fixing
  *The Dark Demon — Burning Spears*;
- vAmiga commits `926152b23` and `9bb04b0860` added and then corrected
  the same ECS-gated mapping for issue 692, whose failure distinguishes
  the intended early-OCS corruption from enhanced-Agnus output;
- Minimig-AGA stores both bits and includes them in the vertical
  comparison when its ECS capability input is active.

Those manuals do not directly expose the hidden comparator state while
`SPREN` is clear, nor do they explicitly name the selected blank-end
line as the automatic control-refetch strobe. Equal, wrapping and zero
programmable-edge behaviour is also not specified there. These
implementation details are corroborated by independent code paths in:

- WinUAE `c32694e338fa5f34977f522eb4898adb069d2e73`, principally
  `custom.cpp`;
- Minimig-AGA `3ab91cd9220d4d047886d215b515227cbe568bdd`, principally
  `agnus_spritedma.v` and `agnus_beamcounter.v`;
- vAmiga `60fd1e6b69dcd77c9f44d1291bd37ec715362ab0`, principally
  `Agnus.cpp` and `AgnusRegs.cpp`.

WinUAE and Minimig agree with Commodore's 25/20 regional boundaries.
The inspected vAmiga revision uses 25/19 despite a neighbouring comment
that says 25/20; it is not used as the NTSC boundary authority.

WinUAE is the principal implementation corroboration for programmable
corner cases. Its changelog records `VBSTOP` as the sprite-reset and
first-control-load line, with `VBSTOP + 1` as the first possible data
line. Minimig independently ties its blank-end event to sprite control
fetches, but its programmable blank generator is incomplete and is not
used for `VARVBEN`-alone or wrapping semantics. The inspected vAmiga
revision does not implement programmable vertical blanking.

The reset sentinel and the rule that any programmed vertical-register
access enables comparisons follow WinUAE's implementation. They are
not asserted as manufacturer-documented power-on behaviour.

## Consequences

- Each fixed or programmed per-slot request is derived. The programmed
  event generator itself has historical state that cannot be recovered
  from registers and beam position. ECS and AGA snapshots preserve the
  vertical-accessed flag, blank-active latch and line-held edge events.
- These fields are part of the serialized live machine. Durable
  compatibility follows the versioned Amiga runtime envelope; raw machine
  postcards remain unversioned. The shared policy is defined by
  [Save-state live-machine serde](savestate-live-machine-serde.md).
- The per-request `SpriteDmaVerticalTiming` value remains transient.
  It also carries the nine- or ten-bit comparator capability selected
  by the Agnus identity; the already-serialized `agnus_id` and `u16`
  comparator values require no snapshot schema change.
  The current-CCK sprite bus-use latch is serialized because a snapshot
  can preserve the machine at the second half of a CCK.
- VSTOP remains the value last supplied by control data; it is no
  longer temporarily replaced to manufacture a reset-line match.
- ECS and AGA arbitration, DMA service, direct comparator writes and
  per-line lifecycle all receive the same derived vertical timing.
- Idle sprite opportunities continue through Agnus's normal priority
  chain to the blitter or CPU.
- A request that performs a fetch remains authoritative for the whole
  CCK even if the fetched control word changes the comparator state.
  See the single-slot authority decision for that arbitration rule.

## Drift triggers

Reject these patterns:

- gating VSTART/VSTOP state updates on `SPREN`;
- applying a change to the sprite enable to the pointer and the bus cell in
  the same CCK;
- changing the enable timing to match a vAmiga reference image that the A500
  photos contradict;
- treating every sprite opportunity as owned because `SPREN` is set;
- forcing every stored VSTOP to 25 to trigger a new-frame control fetch;
- using the PAL reset boundary for an NTSC Agnus;
- continuing to use a fixed regional reset while `VARVBEN` is set;
- requiring `VARBEAMEN` before programmable blank affects sprites;
- letting `SPRxCTL` bits 6/5 extend early-OCS Agnus coordinates;
- ignoring `SPRxCTL` bits 6/5 on Fat Agnus 8372A, later ECS Agnus or
  AGA Alice;
- selecting comparator width from Denise, the whole-chipset wrapper,
  region or `BEAMCON0`;
- applying a second VSTART/VSTOP gate in Denise instead of using its
  armed horizontal comparator;
- treating `SPRxDATA` comparator arming as bypassing Denise's separate
  BPL1DAT sprite-visibility prerequisite;
- aliasing a ten-bit sprite coordinate onto beam positions above `$3FF`
  without hardware evidence;
- treating equal `VBSTRT`/`VBSTOP` as removing the independent stop
  event;
- manufacturing an extra field-end sprite reset in programmable mode;
- evaluating VSTART before an equal VSTOP and leaving the sprite active;
- reconstructing the programmed blank latch or line-held events solely
  from current registers and beam position;
- serializing a derived per-slot request instead of the underlying
  comparator and programmed-event state;
- dropping current-CCK bus ownership while restoring at half-CCK
  precision.

## Related documents

- [Denise BPL1DAT sprite visibility](amiga-denise-bpl1dat-sprite-visibility.md)
- [Amiga sprite horizontal output phase](amiga-sprite-horizontal-output-phase.md)
- [One Agnus DMA-slot authority per CCK](amiga-single-slot-authority.md)
- [Agnus blitter startup before the first channel operation](amiga-agnus-blitter-startup.md)
- [Blitter completion pipeline](amiga-blitter-completion-pipeline.md)
- [Copper WAIT and SKIP comparison phase](amiga-copper-wait-skip-comparison.md)
- [Original Agnus vertical display-window latch](amiga-ocs-vertical-diw-latch.md)
- [Original Agnus hard vertical-blank close](amiga-original-agnus-hard-vertical-blank.md)
- [Amiga full-family architecture review](amiga-full-family-architecture-review.md)


## AGA wide-transfer payload and pointer stride

The primary wide sprite observations (the project's own measurements, unpublished)
constrain the transfer payload independently of request/comparator state.
Each granted transfer selects the FMODE/address-dependent word lanes. Control
fetches latch the selected first word and advance over all transfer padding;
data fetches assemble every selected word MSB first. Pointer increments are
2/4/4/8 bytes for sprite FMODE 0/1/2/3. Request timing, VSTOP precedence,
vertical reset, DMA enable gating and bus ownership retain the lifecycle above.
The sixteen address-sensitive regressions and padded boot guests exercise
these invariants. FS-UAE 5.0.7's page-mode producer defect and the separately
ported WinUAE correction are recorded in the primary evidence, not hidden by
changing expected pixels or native lane selection.
