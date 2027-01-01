# A1200 continuations re-frozen for the gap between chip-bus cycles

These are the expected continuation outputs for the frozen A1200 cases that
the one-slot-in-two limit moved. Steve approved re-freezing them on
2027-01-01.

An A1200's processor now leaves a colour clock between its chip-bus cycles, so
the frozen program gets a little less done in each field. The rule and the
evidence are in `decisions/amiga-chip-bus-register-wait.md`.

This layer sits on top of `../chip-bus-word/`. A case's expected continuation
is the newest layer that holds it, or the original. Nothing beneath this layer
changed, and every case is still checked against it.

| Directory | Cases |
|---|---:|
| `a1200-v66/` | 6 of 8: every PAL case, and NTSC interlaced |

## What may differ

Only the final save. The test requires every field to be identical: its length,
picture and sound.

## Capture

The A1200 board baseline test ran with `EMU198X_AMIGA_REFREEZE_CAPTURE` set to
a new directory, create-new-only, and only for a case whose current expectation
failed. A release build and a debug build captured byte-identical files.

Do not regenerate these files to absorb a later change. A later change that
moves these cases needs its own record and its own layer.
