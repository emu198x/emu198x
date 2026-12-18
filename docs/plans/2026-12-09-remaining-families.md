# The remaining families move, quiet ones first

The rest of #1999, with what is left of #1997 and #1998. Rows 1 to 10 have
moved; the 68k cores and their families, rows 11 to 13, are still in this
workspace. Decided with Steve on 2026-12-09:

- **Quiet families first.** The Spectrum and Amiga crates change daily and
  have open branches. Moving a family strands every branch that touches it,
  so they go last, when the steps are well worn.
- **I create each repository; Steve does the first publish.** As for the
  CPC: a token publish from the family repository's `main`, then a trusted
  publisher per crate.
- **Binaries follow.** The shared family release workflow was proven on the
  Amstrad CPC, whose emulator has released from its own repository since
  2026-12-17. A family that has moved sends its binary after it, and one
  still to move takes its binary with it (`workspace-shape.md`,
  § Amendment 2026-12-18; `2026-12-09-family-binary-releases.md`).

## Order

A repository holds the crates that share a `common-` crate or a runtime, as
the Atari 7800 and the CPC already do. Each boundary is confirmed when its
family moves.

| | Family | Repository | Waits for |
|---|---|---|---|
| 1 | Dragon 32 and 64 | `dragon` | — |
| 1 | Tandy CoCo 1 and 2 | `tandy-coco` | the split below |
| 2 | ZX80, ZX81 and TS1000 | `sinclair-zx80`, `sinclair-zx81` | — |
| 3 | MSX (nine boards) | `msx` | — |
| 4 | Acorn Atom, BBC Micro and Electron, with the cassette and UEF crates | `acorn-cassette`, then `acorn-atom`, `acorn-electron`, `acorn-bbc-micro` | — |
| 5 | Sega SG-1000, Master System and Game Gear | `sega-sg-1000`, `sega-master-system` | — |
| 6 | Atari 2600, 5200 and 800XL/130XE | a repository each | — |
| 7 | Commodore PET and VIC-20 | a repository each | — |
| 8 | Nintendo Game Boy, SNES, then NES | a repository each | — |
| 9 | Commodore C64 and C128, with the drives, IEC and the WiFi modem | `commodore-c64` | — |
| 10 | Spectrum, with Pentagon, Scorpion and Timex | `sinclair-zx-spectrum` | a freeze on open Spectrum branches |
| 11 | The 68k cores (#1997) | `motorola-68k` | its accuracy work settling |
| 12 | Atari ST, Sega Mega Drive, SNK Neo Geo | a repository each | 11 |
| 13 | Amiga, with the GVP A530 | `commodore-amiga` | 11, and a freeze on open Amiga branches |

**The CoCo is its own family.** Today the CoCo 1 and 2 boards sit on
`common-dragon`, run in `runtime-dragon` and launch from the Dragon's
binary. Steve decided on 2026-12-09 that, similar as the two lines are, they
are fully separate: the CoCo gets its own common crate, runtime, binary and
repository, and shares nothing with the Dragon but the published chips. The
shared code is copied, and the two copies are free to diverge. That split
happens here, after the rename and before either family is extracted, so
its tests can be compared against today's in one workspace. It adds a
binary and a Homebrew formula, and it removes the CoCo profiles from the
Dragon's binary, so it has its own plan.

About 180 crates. crates.io accepts about 20 new crates a day, so the first
publishes alone take nine or more days, and the order above is also the
publishing queue. We plan around that limit and don't ask for it to be
raised.

## Boundaries settled on 9 December 2026

**Acorn.** The Atom, the Electron and the BBC Micro line share nothing by
path but the cassette crate and its UEF reader, which no other family uses.
Each machine gets its own repository, and the cassette crate is published
once, from `acorn-cassette`, for all three to depend on. It is not copied.
UEF becomes a feature of the cassette crate, as
[`workspace-shape.md`](../../decisions/workspace-shape.md) requires of a
format adapter. `acorn-cassette` publishes first. The Electron's cassette
test reads one small CSW file from the BBC Micro's test data; it takes a
copy.

**Sega 8-bit.** The Master System, Mark III and Game Gear share a common
crate and a class runtime, so they move together as `sega-master-system`.
The SG-1000 shares no crate with them and moves as `sega-sg-1000`. The one
link is the synthetic cartridge directory and its build script: each
repository takes its own images and its own half of the script.

**Commodore 64.** The C128 is built on the C64's common crate and one
runtime serves both, and that runtime depends on every drive. The C64,
C128, the 1541, 1571 and 1581, and the IEC and GCR crates move as one
repository. The WiFi modem is published from `emu198x/esp-at-modem`.

**MSX and C-BIOS.** The suite's CI boots the MSX on C-BIOS, fetched from
the private corpora store. The `msx` repository keeps that check the same
way: its CI fetches C-BIOS from the store with the corpora token. The ROM
is not committed.

## Each family

The five steps of `2026-12-02-amstrad-cpc-family.md`, unchanged:

1. **Publishable names here.** Each library crate takes its `emu198x-` name
   and its own version, starting from the workspace's, with a changelog.
   The binary, `emu198x-fleet-web`, the workflows, the scripts and the
   status registry follow the rename.
2. **Extract.** A `scripts/extract-repos.toml` entry carrying the family's
   test data, and its nightly jobs as `corpus` entries. Then the repository:
   `--verify`, a coverage floor measured without a corpus, `--push`, and the
   skeleton pull request merged when green.
3. **First publish (Steve),** in dependency order, dry run first.
4. **Switch here.** The binary and the cross-family hosts take the runtime
   from crates.io, the crates leave the workspace, and the registry records
   each board's `machine_repository`.
5. **The publish hold ends.**

**Gate, every family:** every package downstream gives the same named test
results before step 1 and after step 4, and no accuracy corpus result
changes.

**Publish hold.** From a family's step 1 until its step 4, `Publish crates`
isn't dispatched here: it would create the family's crates from this
repository. Families overlap, so in practice the hold lasts until the last
family has switched. A platform crate that must publish in that time is
published by name: dispatch `Publish crates` with its `only` input set to
the crate names.

## What this does to CI

A family in its own repository is built and tested there, on a change to it
and nothing else. Here, a family arrives as a version bump, and the pull
request's tests cover the crates that bump reaches: the family's binary and
the cross-family hosts (#2620). `test-data/` and the nightly jobs leave with
each family, which removes most of the remaining reasons a pull request
here tests the whole workspace.

When the binaries have moved too, this repository holds the platform crates
and the cross-family hosts (`emu198x-apple`, `emu198x-fleet-web`,
`emu198x-catalogue`, the web players), and a suite release is an assembly of
published parts.
