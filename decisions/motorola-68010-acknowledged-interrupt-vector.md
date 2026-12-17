# Decision: use the acknowledged vector throughout MC68010+ interrupt entry

**Date:** 2026-07-25
**Status:** implemented
**Amended:** 2026-12-17. The MC68010 now follows its own bus sequence and
timing; see [Bus-sequence boundary](#bus-sequence-boundary).

## Question

Which vector supplies the Format/Vector word and handler fetch when an
MC68010-or-later interrupt acknowledge returns a device vector,
autovector or spurious response?

## Decision

The interrupt-acknowledge result is the single selected vector for the
remainder of exception entry.

On processors with formatted exception frames, the CPU completes
acknowledge before constructing the Format/Vector word. It retains the
selected vector in `exc_vector`, stacks `vector * 4` in the low 12 bits
of a Format `$0` word, and uses the same vector for the handler fetch.
The retained value also prevents the shared continuation from issuing a
second acknowledge cycle after stacking.

This rule covers every response represented by the current bus boundary:

- `BusStatus::Ready(vector)` uses the supplied vector, including vector
  15 for an uninitialized peripheral;
- an Amiga collapsed autovector response uses `24 + accepted_level`;
- `BusStatus::Error` during acknowledge uses spurious vector 24.

The original MC68000 path is unchanged. Its ordinary interrupt frame has
no Format/Vector word, and it continues to stack PC and SR before the
acknowledge cycle in the existing implementation.

## Why the accepted level is insufficient

The accepted interrupt level determines the active SR mask and the
autovector number. It does not determine a device-supplied vector or the
spurious response.

The previous formatted-frame path prepared `(24 + level) * 4` before
acknowledge. A device vector could therefore fetch one handler while RTE
observed a frame naming another vector. BERR had the same mismatch:
handler 24 with an autovector-derived offset. Using the acknowledge
result for both consumers removes that split identity.

## Family scope

`Cpu68010`, `Cpu68020`, `Cpu68030` and `Cpu68040` inherit this
architectural rule through the shared exception continuation. The rule
does not make their external acknowledge buses identical.

The current compatibility surface represents acknowledge as
`FunctionCode::InterruptAck` plus a 68000-shaped address and a collapsed
`BusStatus` response. It does not yet model:

- the full CPU-space address presentation of the MC68020 and MC68030;
- the MC68040 transfer-type, transfer-modifier and termination signals;
- BERR-plus-HALT retry.

Those are separate variant capabilities. They must not be inferred from
the now-correct vector/frame identity.

MC68020-and-later master-stack selection and Format `$1` throwaway
frames are now implemented as a separate capability. Their stack
transition and return rule is defined in
[MC68020 master-mode interrupt stacks](motorola-68020-master-interrupt-stacks.md).

## Bus-sequence boundary

The MC68010 follows Motorola's sequence. The MC68020 and later share a path
that is ordered around the acknowledge only: it obtains the selected vector
before writing the Format/Vector word, and is not a cycle-exact model of every
stack write.

The processor-specific sequences are not interchangeable:

- the MC68000 documents a PCL stack write before acknowledge, followed
  by the remaining frame and vector-fetch transfers;
- the MC68010 documents acknowledge before its frame writes, followed
  by PCL, saved SR, PCH and the Format/Vector word;
- the MC68020, MC68030 and MC68040 manuals do not guarantee the order of
  individual exception bus cycles.

**MC68010 (2026-12-17, #2613).** Entry takes 46 clocks, with five reads and
four writes, as Table 9-19 of the *M68000 User's Manual*, ninth edition, says.
It used to take 36 and stack the frame in the later processors' order. The
sequence is now eight idle clocks, acknowledge, PCL, SR, PCH, Format/Vector,
the two vector words, and the handler's first two words with two idle clocks
between them.

Motorola gives the total and the order, not the place of the idle clocks. Eight
before the acknowledge and two between the handler's words is how Moira,
vAmiga's CPU core, divides them.

The two-clock gap, and the idle clocks before the frame, apply to the MC68010's
other exceptions too. They now take the manual's clocks: 38 for illegal, A-line,
F-line, privilege, trace, TRAP and TRAPV, 42 for divide by zero and 44 for CHK.
Their stack-write order is unchanged, as I have no source for it.

Dirk Hoffmann's photographs of an A500 with a 68010 check the total. In
vAmigaTS `vblrace`, a handler woken from STOP races the Copper to 31 colour
registers, and the yellow stripes count the Copper's wins:

| `vblrace` | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Photo, 68010 | 0 | 0 | 4 | 8 | 12 | 16 | 20 | 22 | 26 | 30 |
| Emu198x, 68010 | 0 | 0 | 4 | 8 | 12 | 16 | 20 | 22 | 26 | 30 |
| Emu198x before | 0 | 1 | 5 | 9 | 13 | 18 | 22 | 24 | 28 | 31 |

That is a temporary A500 build with the CPU changed, because no model fits a
68010 by default. The photographed machine has an enhanced Agnus and this model
has the original one. The A2000 model, which has the enhanced one, scrambles
this picture for an unrelated reason (#2826).

Later wrappers inherit final frame and vector identity only; their shared
micro-operation order must not be treated as a pin-level timing claim.

## Snapshot compatibility

The 2026-12-17 amendment adds follow-up tags 141 and 142 and no field. A
snapshot taken during an MC68010 interrupt by an earlier build still resumes,
because the steps it was saved in remain for the later processors.

The existing `exc_vector` field is sufficient for the acknowledged
vector. Its interrupt-entry meaning is new, and follow-up tag 46 becomes
reachable between acknowledge and Format/Vector stacking.

The pending frame PC in `exc_pending_pc` must also be serialized. It was
previously skipped even though formatted synchronous exceptions already
used it between Format/Vector and PC stacking. Restoring at that boundary
could therefore substitute zero for the saved PC.

This change advanced Amiga runtime snapshots from schema version 20 to 21.
A version-20 payload lacks the pending PC, and a version-20 reader does
not recognize the new continuation tag. The runtime rejects version 20
instead of guessing either part of an in-flight exception.

## Verification

The MC68010 regression matrix uses a nonzero VBR and verifies:

- supplied vector 64 fetches handler 64 and stacks `$0100`;
- the collapsed level-3 autovector fetches handler 27 and stacks `$006C`;
- BERR fetches spurious handler 24 and stacks `$0060`;
- supplied vector 15 remains distinct and stacks `$003C`;
- every case creates an eight-byte frame containing the saved SR and PC;
- a serialized post-acknowledge continuation retains the pending PC and
  resumes identically.

Inheritance regressions apply the supplied-vector case to the MC68020,
MC68030 and MC68040 wrappers. The MC68040 test covers the shared
compatibility semantics only, not its physical acknowledge protocol.

The composed A1200 runtime is also captured at the exact post-acknowledge,
pre-frame boundary. Restore preserves its nested `Cpu68020`, round-trips
byte-identically, completes deterministically and stacks the level-3
autovector offset `$006C`.

## Evidence basis

The MC68010 exception description obtains the interrupt vector through
acknowledge and stores that vector multiplied by four in the
Format/Vector word. The rules rest on Motorola, *M68000 8-/16-/32-Bit Microprocessors User's Manual*, Ninth Edition (1993), section 6.2.1, Table 6-2, pp. 6-4 to 6-7;
section 6.2.4, Figure 6-6 and Table 6-4, pp. 6-9 to 6-11; and section 6.3.2,
pp. 6-12 to 6-13.

The bus-sequence distinction uses the processor-specific MC68010
interrupt-exception timing diagram (Motorola, *MC68010/MC68012 16-/32-Bit
Virtual Memory Microprocessors*, Advance Information, 1985, section 5.3.2,
Figure 5-7). The
later-family ordering caveat is explicit in section 6.1 of the MC68020,
MC68030 and MC68040 user's manuals.

## Related Documents

- [Accepted MC68000 interrupt level](motorola-68000-interrupt-acknowledge-level.md)
- [MC68000 spurious interrupt response](motorola-68000-spurious-interrupt-response.md)
- [MC68000 level-7 transition recognition](motorola-68000-level-7-transition.md)
- [MC68020 master-mode interrupt stacks](motorola-68020-master-interrupt-stacks.md)
- [CPU bus interface](cpu-bus-interface.md)
- [68k variant pattern](motorola-68k-variant-pattern.md)
- [Save-state live-machine serde](savestate-live-machine-serde.md)
