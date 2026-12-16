# Continuations re-frozen for bus cycles that use their own cell

These are the expected continuation outputs for the frozen Amiga cases that
these timing corrections moved. Steve approved re-freezing them on 2026-12-16.
The corrections are:

- a stock 68000 bus cycle uses the cell of the colour clock it is made in;
- Agnus's line number steps two colour clocks after the horizontal counter
  wraps;
- Paula delays every interrupt change by the same time, and raises VERTB from
  Agnus's line strobe.

The rules and the evidence are in
`decisions/amiga-cpu-bus-cycles-sync-to-c1.md` and
`decisions/motorola-68000-interrupt-sample-point.md`.

This layer sits on top of `../ipl-sample-point/`. A case's expected
continuation is the newest layer that holds it, or the original. Nothing
beneath this layer changed, and every case is still checked against it.

| Directory | Cases | What is here |
|---|---:|---|
| `ocs-v67/` | 52 restored, 24 fresh | Every case except the four interlaced A530 cases, as `<case>.output`; every debugger cut on a stock 68000, as `<case>.fresh.output` |
| `ecs-v66/` | 16 | Every case, restored path |

No A1200 case changed. Its 68020 does not synchronise to C1.

## What may differ

The tests check each file against the expectation beneath it, with the rule
the C1 layer uses (`../c1-sync/README.md`):

- **Restored path:** every field is identical; only the final save differs.
  Save version 74 drops the record of the previous cell's DMA. Trying every
  value of that record recreates none of the older saves checked, so the
  machine's state at the end moved too, not only the format.
- **Fresh path:** only the first field of a debugger cut differs. The cut ends
  that field at a CPU boundary, which moved by between 14 clocks earlier and
  94 clocks later. Its picture is identical.

## Capture

The three board baseline tests ran with `EMU198X_AMIGA_REFREEZE_CAPTURE` set
to a new directory, create-new-only, and only for a case whose current
expectation failed. A release build and a debug build captured
byte-identical files.

Do not regenerate these files to absorb a later change. A later change that
moves these cases needs its own decision, its own record and its own layer.
