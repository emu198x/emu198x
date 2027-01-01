# Decision: Enhanced Agnus horizontal DDF hard limits

**Date:** July 2026

The approved [shared Agnus stages](amiga-single-slot-authority.md) and
[DDF register-write stage](amiga-ddf-register-write-stage.md) supersede the
compressed comparator-to-fetch timing described below. The legacy match and
endpoint fields remain diagnostics; live reservations, addressed transfers and
memory services are distinct. The connected `ddf-boundaries` fixture verifies
those boundaries, including service across line wrap. See the
project's own connected DDF boundary measurements (unpublished).

## The question

When should enhanced Agnus and Alice apply the fixed horizontal data-fetch
limits inherited from original Agnus?

## Confirmed behaviour

Enhanced Agnus retains the nominal `$18` and `$D8` horizontal data-fetch
limits while the horizontal hard-limit circuit is enabled.

The inspected WinUAE implementation disables that circuit when any of these
conditions is active:

- `BEAMCON0.HARDDIS`;
- `BEAMCON0.VARBEAMEN`;
- `BPLCON0.SHRES`;
- `BPLCON0.UHRES`.

`BEAMCON0.VARVBEN` disables the vertical hard limit only. It does not disable
the horizontal DDF limits.

The third-edition *Amiga Hardware Reference Manual* establishes the nominal
DDF limits on pages 79-80 and defines the programmable-beam and hard-disable
controls on page 304. It does not describe the whole horizontal disable
predicate in one place. The combined predicate is therefore implementation
evidence corroborated by the separate hardware definitions, rather than a
direct quotation from one manual table.

The principal implementation evidence is WinUAE
`c32694e338fa5f34977f522eb4898adb069d2e73`, particularly
`custom.cpp::check_harddis`. The inspected vAmiga revision does not implement
these BEAMCON0 semantics and is not an oracle for this decision. The inspected
Minimig-AGA revision combines `VARVBEN` with the horizontal disable output;
that conflicts with the vertical-only meaning of `VARVBEN` and is not used
for this predicate.

## The decision

Apply the enhanced-chipset fixed right-hand stop at beam count `$D8` by
default. Compute the enable policy from the current ECS/Alice register state
before advancing the shared Agnus sequencer for that CCK.

The ECS wrapper passes a transient boolean policy into the shared OCS
sequencer. The sequencer remains the sole owner of the stop event, terminal
fetch calculation and bus release. No derived policy is stored in serialized
chip state.

When enabled, the event has the same ordering and phase-relative terminal
policy as original Agnus:

- it samples only a run that existed on entry to `$D8`;
- an ordinary DDFSTOP comparator at `$D8` is recorded first;
- the terminal endpoint remains relative to the matched DDFSTRT phase;
- a later register write cannot revoke the frozen endpoint.

Fat Agnus 8372A, native ECS machines and Alice all reach this policy through
the ECS timing wrapper. Alice coverage in this change is limited to the
16-bit fetch mode; AGA wide-fetch terminal states remain separate work.

Runtime postcard snapshots advance to schema version 8. A version-7 snapshot
captured after `$D8` on an enhanced chip can contain an active fetch origin
without the terminal endpoint now required by the default hard limit.
Restoring it would otherwise continue the run past the fixed boundary.

## Run logic amendment

**Date:** 2026-12-16

Enhanced Agnus and Alice open and close a bitplane run with the circuit on
Commodore's "Alice Logic, copper/bitplane logic" sheet (8374 R1, 1991, sheet 9
of 10). One gate combines the DDF latch, the hard window, BPLEN with DMAEN, and
the vertical window.

- **Opening the gate starts a run.** Any of the four inputs can do it, so
  turning BPLEN back on inside the DDF window starts a new run. Original Agnus
  still waits for another DDFSTRT.
- **Closing the gate asks for a stop.** The run ends one fetch unit later.
- **Clearing BPLEN or the vertical window also ends the run at once.** The
  stop stays behind, because only the end of a fetch unit clears it. The next
  run then ends after one unit.

The sheet gives the gates but not every clock. These come from Dirk Hoffmann's
photographs of an A500 with an 8372A running vAmigaTS:

| Timing | Photographs |
|---|---|
| A DMACON write reaches the gate after two clocks | `bplon1h` to `bplon4h` |
| A DIWSTRT or DIWSTOP write reaches it after three | `diwv9`, `diwv12` to `diwv15`, `onoff1` |
| The beam's own line step reaches it after one | the extra register on the sheet, and the existing close tests |
| The fetch-unit counter clears one clock after the run ends | `bplen1`, `bplen2`, `bplen5` |

The last row matters when BPLEN is cleared one clock before a fetch unit ends:
the stop still moves on, and the next run is shorter by a unit. The sheet names
the counter's reset but does not draw its cell.

vAmiga's reference images differ from the photographs in `bplen1`, `bplen2`,
`bplen5`, `reenable2`, `reenable3`, `bpoffbug1` and all five `diwv` tests, so
matching the photographs moves some of those scores further from vAmiga.

The FS-UAE reference corpus agrees with this logic on every request in the
scenarios that leave a run alone. It disagrees where a scenario clears BPLEN or
the vertical window mid-line, and the photographs decide those.

On an A1200, `diwv9`, `diwv12` to `diwv15`, `onoff1` and `reenable1` match
their photographs. There is no A1200 photograph of the DMACON tests, so for
Alice that delay is carried over from the 8372A.

### A run that misses DDFSTOP

When DDFSTOP never matches, the hard window closes the gate at `$D7` and the run
ends one fetch unit later. The DDF latch stays set, so the gate opens again at
`$18` on the next line and the picture starts at the left edge. A DDFSTRT match
during that run changes nothing. When DDFSTOP comes before DDFSTRT, one line
holds two runs: `$18` to DDFSTOP, then DDFSTRT to the right limit.

The A500 8372A photographs of vAmigaTS `hwstop1` to `hwstop8`, `oldhwstop1` to
`oldhwstop4` and `single1` to `single5` show all of this, and Emu198x draws the
same picture down to the last line. That line is a separate Denise question
(emu198x/emu198x#2815). The `hwstop2` and `hwstop4` photographs also have red
lines below it that the current programs cannot draw, so they were probably
taken with an earlier version. The A1200 photographs of `hwstop1`, `single1` and
`single5` match as well.

These pictures first looked like an 8372A with no fixed right limit
(emu198x/emu198x#2490). The limit is there. What Emu198x lacked was the restart
at `$18`, and then a Denise whose shifter loads ignore DDFSTRT.

### A late fetch on a refresh slot

A run that starts late can still be fetching when the next line's refresh slots
begin. What the shared slot does depends on the chip:

| Chip | Address | The plane's pointer afterwards |
|---|---|---|
| Original Agnus | the plane's pointer OR the refresh pointer | the same address, stepped |
| 8372A | the refresh pointer | the refresh pointer, stepped |
| Alice | the plane's pointer OR the refresh pointer | the same address, not stepped |

"Stepped" is for a slot that also carries a timing strobe, where the plane's
word is lost. In a plain refresh slot, such as the one `hwstop1` shares, the
word is read and the plane's pointer keeps the address, so the next fetch reads
it again. Both come from the FS-UAE corpus. The photographs below don't test
them, because `hwstop1` repeats one byte across its bitplane.

Original Agnus also writes the address back to the refresh pointer, which steps
in every shared slot.
Photographs of an A500 with original Agnus running vAmigaTS `hwstop1`,
`hwstop2` and `hwstop7` show the plane's own data on lines that share a slot, so
the refresh pointer cannot have replaced its address. They fit an OR of the two
but don't show it directly. In `hwstop1` and `hwstop2` the last such line runs
past the end of chip RAM, showing what look like the exception vectors at
address 0. A recording of `hwstop8` shows the same rows flickering as the
refresh pointer moves. Emu198x flickers too, but faster: it does not reproduce
the period. This table first gave original Agnus the 8372A's rule, from the
FS-UAE corpus and with no photograph behind it (emu198x/emu198x#2491).

Alice writes that address back to the refresh pointer too, so a second clash on
the line can hand one plane's address to another. Photographs of an A1200 fix
each part:

- in `diwv12` and `diwv13` plane 1 loses a fetch and its column stays put, so
  the refresh pointer adds no bits of its own and does not start at all ones;
- in `diwv14` both planes clash, and plane 1 comes out at plane 2's address;
- in `doublematch1` three lines in a row show the same words, so the shared
  slot does not step the pointer.

FS-UAE starts Alice's refresh pointer at all ones and steps the plane. The
photographs rule both out. No A1200 photograph shows a sprite in a refresh
slot, so a sprite there still steps as FS-UAE has it.

## Deferred behaviour

This decision implements only the right-hand `$D8` event.

The run logic amendment above has since added the `$18` opening edge, several
runs on one line, and DDFSTOP before or equal to DDFSTRT.

The following remain deferred:

- live same-edge hard-limit control-write latency;
- AGA wide-fetch terminal states;
- exact modulo timing.

## Verification

Hermetic tests cover:

- default ECS/Fat Agnus termination at `$D8`;
- `VARVBEN` retaining the horizontal limit;
- `HARDDIS`, `VARBEAMEN`, `SHRES` and `UHRES` bypassing it;
- a `$1C` phase retaining its `$E3` calculated endpoint;
- Fat Agnus machine-level pointer advancement and post-`$DF` bus release;
- Alice inheritance through the ECS wrapper;
- Fat Agnus postcard round trips immediately before `$D8` and while the
  terminal unit is pending;
- rejection of version-7 postcard snapshots.

## Related documents

- [Original Agnus DDF hard-stop terminal policy](amiga-ocs-ddf-hard-stop.md)
- [Idle register-equal DDF boundaries](amiga-idle-equal-ddf-boundaries.md)
- [One Agnus DMA-slot authority per CCK](amiga-single-slot-authority.md)
- [Save State Format](save-state-format.md)
