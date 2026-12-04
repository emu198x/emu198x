# Continuations re-frozen for long fields

These are the expected continuation outputs for the frozen Amiga cases that
the long-field correction changed. Steve approved re-freezing them on
2026-12-02. The reasons, the hardware rule and the full list of differences
are in `knowledge/decisions/amiga-long-fields.md`.

The original fixtures in `../ocs-v67/`, `../ecs-v66/` and `../a1200-v66/`
are untouched. Every case still restores its original input state, still
checks the original migration of that state, and still checks the original
final save against the original observation stream. Only the expected
continuation comes from here, and only for the cases listed here.

| Directory | Cases | What is here |
|---|---:|---|
| `ocs-v67/` | 28 | Every progressive case, as `<case>.output` for the restored path and `<case>.fresh.output` for the freshly built path |
| `ecs-v66/` | 8 | Every progressive case, restored path |
| `a1200-v66/` | 4 | Every progressive case, restored path |

No interlaced case changed. Interlaced fields already alternated long and
short, and still do.

Each `.output` has the same format as the original it replaces: three fields
of elapsed ticks, the SHA-256 of the complete frame packet and every audio
packet, then the SHA-256 of the complete final save. A `.fresh.output` keeps
the fields only; its final-save slot is zero, because a freshly built machine
seeds its clock from the host.

The tests also check each file against its original. Every field keeps its
audio packet count. On the restored path each field is one line longer and
the original audio continues unchanged into the extra time. On the fresh
path every field after the first is one line longer.

## Capture

The outputs were captured from the flagship at the commit that introduced
them, built against the Agnus fix in emu198x/commodore-agnus#4
(`emu198x-commodore-agnus-ocs` 0.1.4, `emu198x-commodore-agnus-ecs` 0.1.2,
`emu198x-commodore-agnus-aga` 0.1.2), by running the three board baseline
tests with `EMU198X_AMIGA_LONG_FIELD_CAPTURE` set to a new directory.
Capture writes create-new-only, and only for a case whose original
comparison fails. Two independent captures were byte-identical.

Do not regenerate these files to absorb a later change. A later change that
moves these cases needs its own decision and its own record, as this one has.

## Re-captured for the whole-cell wait

Steve approved re-capturing two restored-path outputs on 2026-12-03, for the
change that makes a refused CPU chip-bus cycle wait a whole cell:

- `ocs-v67/commodore-amiga-a1000-ocs-ntsc-wom-locked-progressive.output`
- `ocs-v67/commodore-amiga-a1000-ocs-ntsc-wom-locked-progressive-debug-cut.output`

Only the final-save hash changed: the guest CPU ends the continuation in a
different state. Every field, picture, audio packet and clock is
byte-identical to the 2026-12-02 capture. They were captured the same way,
after removing just these two files. The reasons are in
`knowledge/decisions/amiga-chip-bus-whole-cell-wait.md`.
