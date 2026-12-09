# Amiga non-interlaced fields are long fields while LOF is set

Adopted 2026-12-02 for #2440. Before this, every Amiga model ran a
non-interlaced field one line short: 312 lines on PAL (50.08 Hz) and 262 on
NTSC (60.05 Hz). The beam counter added the long-field line only while
BPLCON0 LACE was set. Now LOF decides the field length whether or not LACE is
set, and LOF is set from reset. A non-interlaced display therefore runs long
fields: 313 PAL lines (49.92 Hz) and 263 NTSC lines (59.83 Hz).

## Hardware rule

The 1985 *Amiga Hardware Reference Manual* gives the fields as "262, then 263
lines" for NTSC and "312,313" for PAL, and says the alternation is
"interlace only". Its VPOSR/VPOSW register summary names LOF the long-frame
bit, with "LOF=Long frame (auto toggle control bit in BPLCON0)". Table 7-5
says VPOSR's V8 bit "Allows PAL line counts (313) to appear in PAL versions of
the Amiga". Primary library identifier:
`reference/by-system/commodore-amiga/1985-amiga-hardware-reference-manual.txt`
(field table near line 1134, Table 7-5 near line 9117, register summary near
line 11941).

So LOF is a flop that selects the field length, and LACE only lets it toggle
at the end of each field. With LACE clear, LOF holds. A display that never
sets LACE keeps whichever length LOF last selected, and from reset that is
the long field.

### The conflict in the manual's prose

The same manual also says "PAL has 312 lines normally", "a normal NTSC display
has 262 lines" and "Each complete set of 262 lines is called a display
field". Those sentences describe the short field as the normal one. We follow
the flop rule instead, for three reasons:

- the register descriptions above define the mechanism, and the prose
  sentences are approximate descriptions written for programmers;
- FS-UAE 3.2.35 with `--accuracy=1` measures 15650 CIA-B TOD ticks across 50
  VERTB intervals on PAL and 13150 on NTSC, on every model it ran (#2440);
- WinUAE (`custom.cpp`: a field ends at `maxvpos + lof_store`, and
  `lof_store` toggles only `if (bplcon0 & 4)`), vAmiga (`Beam.h`:
  `vCntPal() = lof ? 313 : 312`) and the Minimig Agnus beam counter
  (`agnus_beamcounter.v`: `long_frame` resets to 1 and toggles only with
  `lace`) all implement the flop rule. They are implementation precedent,
  not the hardware authority.

Real hardware settles it. The Amiga Fingerprint probe
(`emu198x/accuracy-corpora`, `amiga-fingerprint/`) records
`lines_per_50_frames` on real machines at the West Midlands Amiga Group on
5 December 2026. **Check those readings against this record.** 15650 PAL and
13150 NTSC confirm it. Anything else reopens it, together with the re-frozen
fixtures below.

### Not changed: programmed timing

With BEAMCON0 VARBEAMEN set, a field stays VTOTAL + 1 lines when LACE is
clear. The *Amiga Hardware Reference Manual*, 3rd edition, Appendix C, says
VTOTAL "represents the number of lines in a field(+1)", and with interlace
"the number of lines in the long field (+2) and the number of lines in the
short field (+1)". WinUAE and Minimig add the LOF line there too, which
contradicts that text. That needs its own decision and its own evidence.
Primary library identifier:
`reference/by-system/commodore-amiga/amiga-hardware-reference-manual-3rd-edition.txt`.

### VPOSW sets LOF

Added 2026-12-09 for #2497. A VPOSW write sets LOF from bit 15, so software
can choose the field length. The 1989 *Amiga Hardware Reference Manual*
register summary describes VPOSW as "Write vert most signif. bit (and frame
flop)", and its VPOSW entry gives the "Bits same as VPOSR above", where bit 15
is LOF. Primary library identifier:
`reference/by-system/commodore-amiga/1989-amiga-hardware-reference-manual.txt`
(VPOSW entry near line 10174, register summary near line 13381).

The vAmigaTS A500 photos confirm it. After `move.w #$0000,VPOSW`, `vhpos4`
counts $138 lines per field (312, the short PAL field) on the A500 OCS. The
`lof2` A500 OCS photo shows the highest line as $x37. `vhpos3`, which never
writes VPOSW, still counts the long field.

The write takes effect at once: the field in progress ends at the length the
new LOF selects. With LACE clear, LOF then holds, so every later field has
that length too.

A short field never reaches the long field's last line, so the beam produces
no signal there. When a field ends short of the viewport's last line, the
framebuffer rows for the lines it did not reach are drawn black, instead of
keeping what an earlier long field drew. Each short field blanks them again.
An interlaced short field blanks only its own row of that line, as it draws
only its own rows.

VPOSW's bit 0 (V8) is not written to the beam counter yet. No test shows when
a write to the running counter takes effect.

## Implementation

The beam counter lives in `emu198x/commodore-agnus`, PR #4: OCS Agnus 0.1.4,
Super Agnus 0.1.2 and Alice 0.1.2. Fixed timing passes the long-field line to
the shared beam seams while LOF is set and LACE is clear.

The flagship's host frame budgets now describe one long field:

- `A500_PAL_FRAME_TICKS` and the common crates' `PAL_FRAME_TICKS`: 313 × 227
  CCKs × 2 = 142,102 ticks.
- `A500_NTSC_FRAME_TICKS` and `NTSC_FRAME_TICKS`: 119,665 ticks, the average
  over two fields. NTSC lines alternate 227 and 228 CCKs, and a 263-line
  field has an odd number of them, so consecutive fields are 59,832 and
  59,833 CCKs (119,664 and 119,666 ticks). The shell keeps one budget per
  runtime for pacing and recording rate, so the budget is the pair average,
  exact over every two fields. Field delivery itself follows the display
  pipeline's completed-field count, never the budget.

`crates/runtime-commodore-amiga/tests/field_length_probe.rs` repeats the
probe's measurement from a synthetic ROM: interrupts and DMA off, CIA-B TOD
counted across 50 VERTB intervals. A500, A600 and A1200, PAL and NTSC, all
give 15650 and 13150, matching FS-UAE. Before the change they gave 15600 and
13100.

The fourteen machine crates' field-period tests had pinned the field length
measured from the frozen v66/v67 fixtures (141,648 and 119,210 ticks). They
now assert the long field: every PAL field is `PAL_FRAME_TICKS`, and NTSC
fields alternate one CCK apart around `NTSC_FRAME_TICKS`.

## Re-frozen baselines

Steve approved re-freezing the frozen continuations this change moves on
2026-12-02, ahead of the 5 December real-hardware readings, so the fix could
ship that week. This is an exception to the fixture READMEs' never-regenerate
rule, recorded in each README rather than removing the rule.

**What changed.** Every progressive case and no interlaced case:

| Suite | Changed | Unchanged |
|---|---|---|
| `ocs_board_baseline` (v67) | 28 progressive cases, restored and fresh paths | 28 interlaced |
| `ecs_board_baseline` (v66) | 8 progressive cases | 8 interlaced |
| `a1200_board_baseline` (v66) | 4 progressive cases | 4 interlaced |

Interlaced fields already alternated 313 and 312 (or 263 and 262) lines.

For every changed case on the restored path:

- **Field length.** Each of the three fields is one line longer: +454 ticks
  on PAL; +454, +456, +454 on NTSC, as the extra line is a short or long one.
  Audio and frame timestamps move by the running total.
- **Video.** Only the field's final line changes in the progressive picture.
  It is now drawn, in the guest's background colour, where it was black: the
  bottom framebuffer row pair (rows 574–575 PAL, 474–475 NTSC). On the A1200
  in NTSC, the second field also changes the last CCK of every row (the
  rightmost 8 superhires pixels). That field now starts on a long line, so
  every line's long/short phase is swapped and long lines paint one more CCK
  at the right edge. Pictures were compared pixel by pixel from the old and
  new engines; the fixtures keep only hashes.
- **Audio.** The same packet count per field, each with 3 more stereo
  samples on PAL (3, 4 and 2 on NTSC) for the longer time. The original
  sample stream continues unchanged into the extra time: across the three
  fields, the original samples are an exact prefix of the new ones.
- **Final save.** It differs, because the guest has run for 3 more lines
  across the three fields. A byte alignment of the ECS saves against their
  originals finds 11 to 14 differing regions, all of the same kinds: the
  envelope time (+1,362 ticks on PAL), the start of the machine state where
  the CPU is encoded, one chip RAM byte in the guest's loop counter, a few
  small regions of chip-set state, a run of about 7,700 bytes matching two
  framebuffer rows, and the audio accumulator, resampler and filter history.
  **The 5-byte ECS length change** (for example 10,356,912 to 10,356,907
  bytes on the A500+ PAL progressive case) is not a layout change. postcard
  writes integers as varints, so smaller values take fewer bytes. In that
  case the start of the machine state shrinks by 2 bytes and two chip-set
  regions by 1 and 2 bytes. NTSC cases lose 2 bytes the same way. RAM,
  framebuffer and every other structure keep their size.

On the OCS fresh path, the specimen's own four fields ran long too, so the
continuation starts four lines later (1,816 ticks on PAL, 1,820 on NTSC). Fields two and three are one line
longer, as above. The first field's length also depends on where the
specimen was cut. A debugger cut lands on a different instruction, because
the guest is elsewhere in its loop, so the first field changes by between
+416 and +474 ticks. Audio is the same waveform at a later phase, so it is
not compared sample by sample with the original.

**How it was re-frozen.** The original input states, observation streams,
final saves and firmware are untouched. Every case still restores its
original state, checks the original migration of that state, and checks the
original final save against the original observation stream. Only the
expected continuation changes, and only for the cases above. It comes from
`test-data/commodore-amiga/long-fields/<suite>/`, one `.output` per case,
plus `.fresh.output` for the OCS fresh path. The tests' shared helper
(`tests/long_fields/mod.rs`):

- captures create-new-only, when `EMU198X_AMIGA_LONG_FIELD_CAPTURE` names a
  new directory, and only for a case whose original comparison fails;
- asserts every re-frozen output differs from its original and has the
  documented shape: same field and packet counts, each field one line longer
  (after the first on the fresh path), and the original audio as an exact
  prefix on the restored path;
- fails on any stored output that no case uses.

Two independent captures were byte-identical. With the previous Agnus crates,
the re-frozen cases fail and the originals pass. Changed cases now compare
their final save exactly against the re-frozen hash. That is stricter than
the A530 allowance in
[amiga-chip-bus-register-wait.md](amiga-chip-bus-register-wait.md), which
still applies to the A530 interlaced cases.

## Related Documents

- [Original Agnus hard vertical blank](amiga-original-agnus-hard-vertical-blank.md)
- [CPU register and slow-RAM cycles wait for chip-bus DMA](amiga-chip-bus-register-wait.md)
- [A2000 onboard clock and v68 migration](amiga-a2000-onboard-rtc-migration.md)
