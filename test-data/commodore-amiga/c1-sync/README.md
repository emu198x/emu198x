# Continuations re-frozen for C1 bus cycles

These are the expected continuation outputs for the frozen Amiga cases that
the C1 bus-cycle correction changed. Steve approved re-freezing them on
2026-12-07. The hardware rules and the reasons are in
`knowledge/decisions/amiga-cpu-bus-cycles-sync-to-c1.md`.

This layer sits on top of `../long-fields/`. A case's expected continuation
is the newest layer that holds it, or the original. The originals in
`../ocs-v67/` and `../ecs-v66/` and the long-field outputs are untouched.
Every case still restores its original input state and is still checked
against every layer beneath this one.

| Directory | Cases | What is here |
|---|---:|---|
| `ocs-v67/` | 52 restored, 26 fresh | Every case except the four interlaced A530 cases, as `<case>.output`; every debugger cut except those four, as `<case>.fresh.output` |
| `ecs-v66/` | 16 | Every case, restored path |

No A1200 case changed. Its 68020 does not synchronise to C1.

The files have the same format as the long-field outputs. The tests check
each one against the expectation beneath it. Only these differences are
allowed:

- **Restored path:** every field is identical; only the final save differs.
  On stock 68000 boards the guest's CPU makes different progress per field.
  Every final save also moved from version 68 to version 69.
- **Fresh path:** only the first field of a debugger cut may differ. The cut
  ends that field at a CPU boundary, which moves with the guest's progress.
  The field keeps its picture and packet headers. Its audio is the longer
  stream with the extra leading samples removed, and a field with fewer
  clocks holds no more audio. Every later field is identical.

The four progressive A530 cases are here for two reasons. Their re-frozen
final saves moved to version 69. Their debugger cuts moved because the same
change corrects the minimum length of a VPA cycle, which the A530's
motherboard cycles to the CIAs obey too. With that correction reverted,
their fresh outputs do not move. The interlaced A530 cases still use the
rule from `knowledge/decisions/amiga-chip-bus-register-wait.md`.

## Capture

The outputs were captured from the flagship at the commit that introduced
them. The three board baseline tests ran with
`EMU198X_AMIGA_REFREEZE_CAPTURE` set to a new directory. Capture writes
create-new-only, and only for a case whose current expectation fails. A
release build and a debug build captured byte-identical files.

The checks can fail. Restoring the old VPA minimum fails the OCS baseline.
Moving the C1 access to the other half of the CCK fails the ECS final saves.

Do not regenerate these files to absorb a later change. A later change that
moves these cases needs its own decision, its own record and its own layer.
