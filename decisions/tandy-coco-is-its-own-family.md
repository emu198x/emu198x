# The Tandy CoCo is its own family

**Status:** Adopted 2026-12-09 (Steve: "despite the similarities, I want the
Tandy CoCo 1/2 treated as separate", and, asked how far apart, "fully
separate").

## The decision

The Tandy Color Computer 1 and 2 are a family of their own. They have their
own common crate, runtime, emulator binary and repository:

| | Dragon | Tandy CoCo |
|---|---|---|
| Shared wiring | `emu198x-common-dragon` | `emu198x-common-tandy-coco` |
| Boards | `emu198x-machine-dragon-32`, `-dragon-64` | `emu198x-machine-tandy-coco-1`, `-tandy-coco-2` |
| Runtime | `emu198x-runtime-dragon` | `emu198x-runtime-tandy-coco` |
| Emulator | `emu198x-dragon` | `emu198x-tandy-coco` |
| Shell family | `Family::Dragon` | `Family::TandyCoco` |
| Repository | `emu198x/dragon` | `emu198x/tandy-coco` |

The two families share nothing but published chip crates: the 6809, the SAM,
the VDG, the PIA and the format crates. Neither family's crates depend on
the other's.

## An exception to rule 30

[`RULES.md`](../RULES.md) rule 30 says to promote what machines share to the
highest layer that fits, and names "the same shape hand-rolled independently
in two binaries" as the sign it was skipped. The Dragon and CoCo crates will
look like that sign. They are not.

The CoCo crates start as a copy of the Dragon's, and the two copies are free
to diverge. Do not merge them back, and do not lift code from one into a
crate the other also uses, unless it is a chip in its own repository. The
machines came from different makers, with different firmware, keyboards,
video standards and disk systems. Treating one as a variant of the other is
what this decision ends.

## What follows from it

- **Saves start again.** The CoCo runtime writes its own save format, with
  none of the Dragon 64's fields. A CoCo save written by `emu198x-dragon`
  is rejected, with a message that says why.
- **The Dragon's emulator stops running CoCos.** For one release, asking
  `emu198x-dragon` for a CoCo model gives a usage error that names
  `emu198x-tandy-coco`. After that the model is simply unknown.
- **ROMs have their own directory.** The CoCo reads
  `EMU198X_TANDY_COCO_ROM_DIR` and `~/.emu198x/roms/tandy-coco`, and does
  not fall back to the Dragon's.
- **The DragonDOS controller stays for now.** Today's CoCo answers at
  `$FF40` with the Dragon's disk controller, and no Tandy controller is
  modelled. The split copies that unchanged. Replacing it is a separate
  change, with its own evidence.

## Relation to other decisions

[`each-machine-has-its-own-machine-crate.md`](each-machine-has-its-own-machine-crate.md)
already gave each CoCo board its own machine crate. It lets a family share a
runtime and ship as one emulator, and until now the CoCo was in the Dragon's
family. This record moves the family line; that one is unchanged.

The steps are in
[`docs/plans/2026-12-09-tandy-coco-family.md`](../docs/plans/2026-12-09-tandy-coco-family.md).
