# The platform crates move to their own repository

**Status: direction agreed with Steve on 2026-12-16.** The crates leave
together, in one repository for now, and each gets its own later
(§ Amendment 2026-12-16 in
[`workspace-shape.md`](../../decisions/workspace-shape.md)). He approved the
name `emu198x/platform` and creating it the same day. **All four steps are
done (2026-12-17).** A platform crate is changed in `emu198x/platform`.

Seven published crates that every machine builds on still live in the suite.
They should move to one repository, before the Amiga and the rest of the 68k
families, which stay here until their accuracy work is done.

## Why now

- **Two release pull requests look like one mistake.** The suite opens
  "chore: release vX.Y.Z" and the crates open another. #2806 names the second,
  but the cause is two release systems in one repository.
- **Suite commits give the crates false versions.** release-plz
  decides a crate's next version from the commits that touch its folder. The C64's SID fix
  (3d2afa41a) changed one line of `emu198x-native-video`'s test dependencies,
  so that crate is due a breaking 0.48.0 with no change of its own.
- **The families already take these crates from crates.io**, as outside
  users do. The suite is the only place that takes them by path.

## What moves

| Crate | What it is |
|---|---|
| `emu198x-shell` | The interface every machine family builds on |
| `emu198x-ui` | The desktop window, menus and input |
| `emu198x-native-video` | GPU video output |
| `emu198x-pointer` | Mouse capture and motion, used by the UI and the web players |
| `emu198x-win-menu` | The Windows menu bar, used by the UI |
| `emu198x-app-icon` | The application icon, used by every desktop binary's build |
| `emu198x-test-skip` | How a test says its fixture is missing |

The suite keeps the cross-family hosts (`emu198x-apple`, `emu198x-fleet-web`,
`emu198x-catalogue` and the web players), every binary that hasn't moved, and
the 68k families.

`emu198x-gtk-window` stays for now. It isn't published, and every Linux
archive is built with it. It speaks a window protocol defined in
`emu198x-ui`, so it should follow when the family binaries move, which is
already when it has to be published
([`2026-12-09-family-binary-releases.md`](2026-12-09-family-binary-releases.md)).

## One repository for now, seven later

The rule since 2026-12-01 is one crate per extracted repository, with named
exceptions. This is a temporary one, because these crates have been changing
together. Of the 55 commits since 1 October that changed their source, 16
changed more than one of them. In seven repositories, each of those is two or
more pull requests with a release between them.

That has slowed: since 2 November it is 2 commits in 19, and one of those only
moved documents. As it settles, the case for sharing goes away, and the
longer-term goal is a repository each, as for the chips.

So the shared repository is set up to be split again:

- Each crate keeps its own version, changelog and test data, and no crate
  reads another's files.
- Crates that depend on nothing else here can leave first:
  `emu198x-test-skip`, `emu198x-pointer`, `emu198x-win-menu` and
  `emu198x-app-icon`. Then the shell, then the video crate, then the UI, which
  is built on the others.
- A second move costs each crate a new trusted publisher and a change of
  `repository` link. Names and versions carry on, so nothing that depends on
  them changes.

Name: `emu198x/platform`.

## What it costs

A change to the shell that a machine needs is one pull request here today.
Afterwards it is a pull request there, a release, and an update here. A
breaking shell release already has to reach the family repositories that way.

It shouldn't slow the Amiga's accuracy work. Since 2 November, no code change
has touched both a platform crate and an Amiga or 68k crate. Before that, 11
did, mostly changes made to every machine at once.

A change there also isn't tested against the suite's machines until it
arrives here. For a breaking release, or one that changes timing, audio or
video, open a draft pull request here first that points Cargo at the branch
with `[patch.crates-io]`, and read its results before releasing. The patch is
never merged.

## Steps

Each is its own pull request.

### 1. Cut the ties (here, can start now)

- **The validation programs leave `emu198x-native-video`.**
  `validate-signal`, `validate-interlace` and `validate-phosphor` are declared
  as its examples but live in `tools/spectrum-composite`. They are the only
  reason it depends on the Spectrum, C64, NES and Amiga runtimes. They move to
  an unpublished crate here, and the commands in
  `tools/spectrum-composite/README.md` and
  `decisions/electrical-video-receiver.md` follow.
- **`emu198x-shell` gets its own copies of three debug-info files** its tests
  read from `test-data/` (C64, Spectrum 128 and Amiga).
- **Verified by:** the three programs give the same output before and after,
  and no platform crate depends on a runtime.

This is worth doing even if the rest waits: it stops the false versions.

### 2. Extract

- An entry in `scripts/extract-repos.toml`, then `--verify` and `--push` to
  the new repository. Creating that repository needs Steve's go-ahead.
- Its CI takes the `Shell semver` job, the presenter's browser test and the
  Windows and macOS builds that cover the UI. The Linux build dependencies
  are ALSA and udev.
- Open pull requests that touch these crates are merged or closed first.
- **Verified by:** the same named tests pass there as here.

### 3. Hand over publishing

- The names and versions carry on, so there is no new crate to publish. The
  first release is prepared by hand, as a patch release of all seven:
  release-plz can't run until each crate has been released from its own
  repository (emu198x/nec-upd765a#6). **Steve adds
  a trusted publisher for each of the seven crates on crates.io**, for the new
  repository's `release-plz.yml`.
- `Publish crates` is switched off here first, so only one repository can
  publish a crate.
- **Verified by:** one release from the new repository. The old publishers are
  then removed.

### 4. Switch here (one pull request)

- The suite takes the seven crates from crates.io, and their folders, the
  `publish-crates.yml` workflow and `release-plz.toml` go.
- The release check in `maintain-release.yml`, `scripts/extract-repo.py` and
  `scripts/ci/affected_packages.py` stop expecting the crates here.
- **Gate:** every package gives the same named test results before and after,
  and no accuracy corpus result changes.

One loose end: `emu198x-esp-at-modem` is publishable and still lives here, on
the suite's version, but nothing releases it: crates.io has 0.53.3. The
published C64 and VIC-20 crates use it, so it belongs to neither. It is moving
to `emu198x/esp-at-modem`.

## Afterwards

The 68k families are the last to leave, once their accuracy work is done:
the cores, then the Atari ST, Mega Drive and Neo Geo, then the Amiga
([`2026-12-09-remaining-families.md`](2026-12-09-remaining-families.md)).
They will take the platform from crates.io like every other family, with no
special steps.

## For Steve to decide

When to split it. Nothing here sets a date.
