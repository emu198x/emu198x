# Continuations re-frozen for the last chip-bus word

These are the expected continuation outputs for the frozen Amiga cases whose
final save holds a different last chip-bus word. Storing them was approved on
2026-12-17.

A save keeps the last word moved on the chip bus, because a write-only register
takes it when the CPU reads one (#2477). ROM, CIA and Fast RAM transfers used to
overwrite it. They no longer do: the *A500 Service Manual* (Commodore, 1987)
puts them on the processor's own data bus, `D[15:0]`, and the RAM and the custom
chips on `DRD[15:0]`. The frozen programs run from ROM, so the word they end on
has changed.

This layer sits on top of `../own-bus-cell/`, or `../long-fields/` for the
A1200. A case's expected continuation is the newest layer that holds it, or the
original. Nothing beneath this layer changed, and every case is still checked
against it.

| Directory | Cases |
|---|---:|
| `ocs-v67/` | 24 |
| `ecs-v66/` | 8 |
| `a1200-v66/` | 4 |

## What may differ

Only the final save. The test requires every field to be identical: its length,
picture and sound. No fresh path changed.

The files hold a hash of the final save, so the test cannot say what moved in
it. I compared the whole saves from before and after the change, for all 80
restored cases. 44 are identical. In the other 36, this word is the only
difference:

| Cases, each with and without a debugger cut | Before | After |
|---|---|---|
| A1000 NTSC, bootstrap, progressive | `$00E2` | `$0000` |
| A1000 PAL, bootstrap, interlaced | `$0000` | `$4080` |
| A1000 PAL, writable store locked, progressive | `$1204` | `$7F80` |
| A500 (stock, A501, maxed), A2000, A500 Plus and A600, NTSC, progressive | `$00E6` | `$0000` |
| A500 (stock, A501, maxed), A2000, A500 Plus and A600, PAL, interlaced | `$0000` | `$4080` |
| A500 with the A530, PAL, progressive | `$33F9` | `$00E6` |
| A1200 NTSC, progressive | `$0000` | `$00E6` |
| A1200 PAL, interlaced | `$00BF` | `$0000` |

No A1200 program can read this word. A debugger can.

## Capture

The three board baseline tests ran with `EMU198X_AMIGA_REFREEZE_CAPTURE` set to
a new directory, create-new-only, and only for a case whose current expectation
failed. A release build and a debug build captured byte-identical files.

Do not regenerate these files to absorb a later change. A later change that
moves these cases needs its own record and its own layer.
