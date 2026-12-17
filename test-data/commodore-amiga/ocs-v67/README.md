# Original OCS-shaped v67 continuations

Fifty-six cases were captured and replayed exactly from untouched production
`c06321677cde6b4aea0211197eb8436ceae0a1a7` before correcting A2000 RTC decode
or extracting fixed owners. Twelve existing profiles cover PAL/NTSC,
progressive/interlaced output, boundary and real debugger half-CCK cuts, A501
and A530 configurations. A1000 specimens cover both bootstrap-visible and
guest-executed WOM lock/handoff phases. Guest code drives controls and audio;
no CPU/RAM patch supplies the A1000 handoff. Firmware is project-owned.

`original-v67.zip` losslessly stores nine firmware images plus 56 complete
initial saves, observation streams and final saves. `manifest.json` records
each original byte count and SHA-256, plus the archive identity. All 177
decompressed files were compared byte-for-byte/hashes before removing the
1.27 GB raw duplicate. Runtime tests read and validate members in memory.
Do not regenerate or overwrite originals after production changes.

The exact capture helper and its successful log are retained in the docs repo's
`plans/2026-11-02-amiga-remaining-board-owners/`. To reproduce, check out the
original production commit, copy that original helper into the runtime tests,
and use a new `EMU198X_OCS_CAPTURE` directory. The helper checks HEAD, refuses
tracked production changes and creates every original with create-new-only.

The nine small `firmware/` copies serve the direct owner tests without adding
ZIP dependencies to those crates. The runtime fixture test compares each copy
byte-for-byte with its independently hashed member in `original-v67.zip`.
The archive remains the original authority; never regenerate either from the
extracted engine.

## Exception: long fields (2026-12-02)

The long-field correction changed every progressive case here. Steve approved
re-freezing their expected continuations on 2026-12-02. The original files are
unchanged and still restored and checked; the replacement outputs live in
`../long-fields/ocs-v67/`. See `../long-fields/README.md` and
`decisions/amiga-long-fields.md`. The never-regenerate rule still
holds for every original here.

## Exception: C1 bus cycles (2026-12-07)

Synchronising stock 68000 bus cycles to C1 changed every stock-board case
here. Steve approved re-freezing their expected continuations on 2026-12-07.
The original files are unchanged and still restored and checked; the
replacement outputs live in `../c1-sync/ocs-v67/`, on top of the
long-field layer. See `../c1-sync/README.md` and
`decisions/amiga-cpu-bus-cycles-sync-to-c1.md`. The
never-regenerate rule still holds for every original here.

## Exception: interrupt sample point (2026-12-07)

The interrupt sample-point change moved the final save of every case that
`../c1-sync/ocs-v67/` holds on the restored path, because the save format
moved to version 70. Steve approved re-freezing them on 2026-12-07. The
original files are unchanged and still restored and checked; the replacement
outputs live in `../ipl-sample-point/ocs-v67/`, on top of the C1 layer. See
`../ipl-sample-point/README.md`. The never-regenerate rule still holds for
every original here.

## Exception: last chip-bus word (2026-12-17)

ROM, CIA and Fast RAM transfers no longer change the last chip-bus word, which
moved the final save of 24 cases here. The original files are unchanged and
still restored and checked; the replacement outputs live in
`../chip-bus-word/ocs-v67/`. See `../chip-bus-word/README.md`. The never-regenerate
rule still holds for every original here.
