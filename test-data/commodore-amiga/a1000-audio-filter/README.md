# Continuations re-frozen for the A1000's audio filter

These are the expected continuation outputs for the frozen A1000 cases. Storing
them was approved on 2027-01-01.

An A1000 has a fixed filter of its own, steeper than the other models' (#3151), so
its sound has changed. The circuit is in Cardinal International's drawing of the
A1000's CPU board (4 July 1986, sheet 1), and Commodore's A1000 service manual
(PN 314038-02) lists the same parts.

This layer sits on top of `../chip-bus-word/` and the layers below it. A case's
expected continuation is the newest layer that holds it, or the original.

| Directory | Cases |
|---|---:|
| `ocs-v67/` | 32 |

## What may differ

Only the values of the audio samples, and the filter's history in the final
save. The test requires every picture, clock, packet header and sample count to
be identical, and refuses any case that is not an A1000's.

## Capture

The OCS board baseline test ran with `EMU198X_AMIGA_REFREEZE_CAPTURE` set to a
new directory, create-new-only, and only for a case whose current expectation
failed. A release build captured them, and a debug build reproduces them.

Do not regenerate these files to absorb a later change. A later change that
moves these cases needs its own record and its own layer.
