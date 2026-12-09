# The Tandy CoCo becomes its own family

Carries out [`decisions/tandy-coco-is-its-own-family.md`](../../decisions/tandy-coco-is-its-own-family.md).
It happens in this workspace, after the Dragon and CoCo crates take their
published names (#2622) and before either family moves to its repository,
so each step can be compared with the one before.

## What the code says today

- All four boards are `DragonCore<Board>` over `emu198x-common-dragon`.
  `emu198x-runtime-dragon` holds them in one enum and passes one
  `DragonState` type to all four, so a CoCo board can't move to another
  common crate while the Dragon's runtime still uses it. The split has to
  go from the top down: runtime and binary first, common crate last.
- A save is raw postcard, positional, with no magic or family name. The
  CoCo's holds the Dragon 64's ROM and ACIA fields as empty values.
- The committed fixtures in `test-data/dragon/board-split-v2/` cover both
  CoCo boards: state, continued state, frames and audio.
- About 67 of the common crate's 80 tests are hardware-neutral but run as a
  Dragon 32 on PAL.
- Binaries are discovered by glob (`crates/emu198x-*/src/main.rs`), so a
  new one needs only its crate, `dist = true` and a registry entry. The
  `system:coco` label and `CoCo 100%` milestone already exist.

## Steps

Each is one pull request. The gate through step 5 is the usual one: every
test that exists before a step exists after it, by name, with the same
result, and the CoCo fixtures stay byte-identical. Step 6 changes the save
format on purpose and says how it is checked instead.

### 1. Copy the runtime and the binary

- `emu198x-runtime-tandy-coco` and `emu198x-tandy-coco` arrive as copies of
  the Dragon's, still on `emu198x-common-dragon`. Only package names,
  imports and the binary's name change. The new binary has `dist = false`,
  so no release ships it yet.
- The shell gains `Family::TandyCoco`.
- **Verified by:** the Dragon crates are untouched; the copies' tests match
  the originals' name for name.

### 2. The CoCo side drops the Dragon

- The CoCo runtime loses the Dragon boards, profiles and tests. The CoCo
  binary loses the Dragon 32 smoke harness and its flags, defaults to
  `coco2`, and reads `EMU198X_TANDY_COCO_ROM_DIR`. Its profiles answer
  `tandy-coco` to `machine.family`.
- The binary becomes `dist = true`, and the registry's two CoCo rows name
  it.
- **Verified by:** every CoCo test, and the CoCo half of each test that
  covered both families, passes; the CoCo fixtures are byte-identical;
  `check_registry.py` and `check-help-lists-flags.py` pass.

### 3. The Dragon side drops the CoCo, and the hosts follow

- `emu198x-runtime-dragon` and `emu198x-dragon` lose the CoCo. Asking the
  Dragon for a CoCo model gives a usage error naming `emu198x-tandy-coco`.
- `emu198x-fleet-web` and the web player gain `tandy-coco` in the same
  change, so the CoCo is never unreachable in a browser.
- **Verified by:** every Dragon test gives the same result; the fleet
  conformance test covers both families.

### 4. Copy the common crate

- `emu198x-common-tandy-coco` arrives as a copy. The two CoCo boards, the
  CoCo runtime and the CoCo binary move onto it. This is possible only now
  that nothing of the Dragon's uses the CoCo boards.
- **Verified by:** CoCo results and fixtures identical.

### 5. Each common crate drops the other family

- `emu198x-common-dragon` loses the CoCo: its keyboard matrix, the 64K RAM
  sense and the NTSC CoCo models.
- `emu198x-common-tandy-coco` loses the Dragon 64's ROM select, mode ROM
  and ACIA, keeping their places in the save layout for one more step.
- The neutral tests in the CoCo crate are re-based to run as a CoCo on
  NTSC. Those are new tests, and the pull request lists them.
- **Verified by:** Dragon results identical; CoCo fixtures still
  byte-identical.

### 6. The CoCo's own save format and names

- Types take CoCo names: `CocoState`, `CocoCore`, `CocoRuntime`, and
  `Coco1` and `Coco2` for the boards.
- The save drops the Dragon's fields and starts a new version. An old CoCo
  save is rejected with a message saying it was written by the Dragon's
  emulator.
- The fixtures move to `test-data/tandy-coco/` and are recaptured.
- **Verified by:** for each CoCo board, the frames and audio after loading
  a recaptured state match the old fixtures' frames and audio exactly; only
  the state bytes differ. An old save is refused, by a test.

### 7. Extract both families

- Steps 2 to 5 of `2026-12-09-remaining-families.md`, once for `dragon` and
  once for `tandy-coco`.
- The CoCo crates' history lies under the Dragon's paths. `extract-repo.py`
  keeps extra history by path but would leave the Dragon's crates live in
  the CoCo repository, so it gains a step that removes history-only paths
  from the skeleton, with a test.

## Later, not here

- A Tandy disk controller in place of DragonDOS at `$FF40`.
