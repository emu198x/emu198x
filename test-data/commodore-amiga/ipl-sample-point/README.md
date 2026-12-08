# Continuations re-frozen for the 68000 interrupt sample point

These are the expected continuation outputs for the frozen Amiga cases that
the interrupt sample-point change moved. Steve approved re-freezing them on
2026-12-07. The rules are in
`knowledge/decisions/motorola-68000-interrupt-sample-point.md`.

This layer sits on top of `../c1-sync/`, which sits on `../long-fields/`. A
case's expected continuation is the newest layer that holds it, or the
original. Nothing beneath this layer changed.

| Directory | Cases | What is here |
|---|---:|---|
| `ocs-v67/` | 52 | Every case `../c1-sync/ocs-v67/` holds on the restored path |
| `ecs-v66/` | 16 | Every case, restored path |

No fresh-path output and no A1200 case changed.

## Why these moved

The probe program never takes an interrupt, so the sample point does not
change what its CPU does. These cases moved because their final saves are
compared whole, and the save format moved from version 69 to version 70: it
now appends the 68000's prefetch interrupt latch and Paula's IPL stage. Every
field is identical, and the tests check that; only the final save differs.

So this layer checks the CPU's state, not the sample point. Setting Paula's
IPL delay to zero leaves every case here unchanged. Moving the C1 access to
the other CCK half fails the ECS final saves. The `CPU/IPL` vAmigaTS scripts
and the 68000 core's tests check the sample point itself.

## Capture

The outputs were captured from the flagship at the commit that introduced
them. The three board baseline tests ran with
`EMU198X_AMIGA_REFREEZE_CAPTURE` set to a new directory, create-new-only,
and only for a case whose current expectation failed. A release build and a
debug build captured byte-identical files.

Do not regenerate these files to absorb a later change. A later change that
moves these cases needs its own decision, its own record and its own layer.
