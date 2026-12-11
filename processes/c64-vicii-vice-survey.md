# Running the C64 VIC-II reference survey

This process answers how the selected PAL 6569 VIC-II testbench cases are
measured at one identifiable Emu198x revision.

The survey supplies the before-and-after evidence for the
[C64 accuracy closure campaign](../decisions/c64-accuracy-closure-campaign.md).
It is a diagnostic measurement, not a general VIC-II pass rate or a
physical-hardware-conformance claim.

## Inputs

The runner requires two explicit directories:

- `EMU198X_C64_VICII_TESTBENCH_DIR` contains the externally supplied VIC-II
  testbench tree; and
- `EMU198X_C64_ROM_DIR` contains `kernal.rom`, `basic.rom` and `chargen.rom`.

The tracked
[`assets-v1.json`](https://github.com/emu198x/commodore-c64/blob/main/test-data/commodore/c64/vicii-vice-survey/assets-v1.json)
manifest identifies 17 selected PRGs across 13 categories, 17 reference PNGs
and three firmware
images by logical path, byte count and SHA-256. The wrapper refuses missing,
additional, reordered or byte-different selected inputs. It does not require
or claim an identity for files elsewhere in the large staged testbench.

The exact upstream revision of the staged testbench remains unresolved. The
manifest pins the consumed bytes without inventing that provenance. The
reference images also have uneven evidence histories: they are not uniformly
direct hardware captures or output from one independent emulator family.

## Command

Run from the repository root:

```sh
EMU198X_C64_VICII_TESTBENCH_DIR=/path/to/vicii-testbench \
EMU198X_C64_ROM_DIR=/path/to/c64-roms \
scripts/verify-c64-vicii-survey.py
```

The wrapper requires a clean worktree by default and resolves the complete
40-character Git revision before executing the survey. `--allow-dirty` exists
for implementation diagnosis. A dirty report records `dirty: true`, occupies
a separate `-dirty` result directory and cannot be treated as closure evidence.

The underlying integration test boots the PAL breadbin profile for 150 frames,
loads each selected PRG directly into RAM, updates BASIC's end-of-program
pointer, and types `RUN`. Each key is held for three frames and followed by a
two-frame inter-character interval; typing has a ten-frame settle, followed by
60 explicit capture-settle frames. Direct PRG injection avoids making disk or
tape behaviour part of this video question; the program still runs through
the normal CPU, memory and VIC-II paths.

## Result

The wrapper writes one atomic report below:

```text
target/accuracy/c64-vicii-survey/<full-revision>/report.json
```

Diagnostic dirty runs use `<full-revision>-dirty` instead. The report contains
no host paths. It records:

- the source revision and dirty state;
- the tracked fixture-manifest identity and all 37 verified logical assets;
- the PAL breadbin runtime and 6569 model contract;
- the 416 x 312 framebuffer and fixed `(16, 16)` crop into each 384 x 272
  reference;
- the exact 16-entry ARGB palette used for classification;
- raw and decoded semantic hashes for the reference input;
- the indexed output-plane hash for Emu198x; and
- exact matched and total pixel counts for every case.

The Rust producer writes integer counts and indexed-plane hashes to a private
temporary JSON file. The wrapper validates its schema, revision, case IDs,
order, paths, dimensions and total count before admitting the measurements to
the report. Console percentages are display-only and are never parsed as
evidence. This also prevents a missing-fixture skip from becoming a complete
report.

## Comparison boundary

Each RGB value is mapped to the nearest of the current 16 C64 palette entries
using squared Euclidean RGB distance. Emu198x and the reference therefore
compare as digital colour indices even when their chosen RGB palettes differ.
The survey says nothing about PAL encoding, composite artifacts, luminance,
chroma, display calibration or other analogue output properties.

The 17 rows are representative measurements. The colour-fetch-bug category
uses all five supplied programs; each other category uses one selected
program. A result such as 92.456 percent
means that fraction of the selected image's 104,448 pixels has the same
classified colour index. It does not mean that the category, chip or emulator
is 92.456 percent accurate. A case becomes a strict conformance assertion only
through a separately reviewed threshold or exact reference contract.

The strict PAL lanes require exact matches. All five registered
`colorfetchbug` programs and `sequencer-bug` require complete pixel and
indexed-hash identity on the 6569. `greydot` and `colorsplit` (both outside
the 17-program survey) must match their 6569 and 8565 references exactly.
`colorsplit` kept 952 disagreements on its 16 XSCROLL rows (960 on the 8565)
until #1620 let a mid-line `$D016` write reach the graphics sequencer at its
next load.

Until stage 3a of the closure campaign, `sequencer-bug` retained 30 pixels:
two colour-ring dots and a 28-pixel character outline. Both came from the CPU
seeing the raster edge two cycles early, hidden by a colour output two
cycles late. Separate fixture tests now pin the CPU's store and opcode
cycles in `greydot`, `colorfetchbug` and `sequencer-bug` to the cycles VICE
x64sc reports, so the survey no longer depends on those errors cancelling.

## Interpreting changes

Compare reports only when the manifest identity, runtime contract and
comparison contract agree. An implementation change may be accepted when it
improves its targeted case and preserves stronger gates, but an unexplained
change in another indexed-plane hash remains a regression or a new
disagreement to classify.

To time CPU stores in VICE or capture a VICE frame headlessly, use the method
recorded in
[Stage 3a of the closure campaign](../decisions/c64-accuracy-closure-campaign.md#reproducing-the-evidence).
The VICE monitor's line and cycle come from the CPU clock, so compare them
only within one run.

Vendored VICE 3.10 may explain an implementation technique. Hoxs64,
VirtualC64 and MiSTer may provide additional independent evidence. Structural
similarity does not make any implementation the specification.

## Related Documents

- [C64 accuracy closure campaign](../decisions/c64-accuracy-closure-campaign.md)
- [PAL 6569 late-badline display phase](../decisions/c64-late-badline-display-phase.md)
- [C64 BA-to-AEC handover](../decisions/c64-ba-aec-handover.md)
- [PAL 6569 far-edge late-badline DMA window](../decisions/c64-far-edge-badline-window.md)
- [PAL 6569 far-edge forced-badline C-data](../decisions/c64-forced-badline-cdata-pipeline.md)
- [C64 architecture review](../decisions/c64-architecture-review.md)
- MOS 6569 / 6567 VIC-II: the project's local working notes (since retired)
- [Accuracy corpora](../test-data/accuracy-corpora.md)
- [Survey fixture manifest](https://github.com/emu198x/commodore-c64/blob/main/test-data/commodore/c64/vicii-vice-survey/assets-v1.json)
- [Survey fixture notes](https://github.com/emu198x/commodore-c64/blob/main/test-data/commodore/c64/vicii-vice-survey/README.md)
