# Tandy CoCo board saves, version 1

The Tandy CoCo's own save format, and the frames and audio that continue
from it. `emu198x-runtime-tandy-coco` reads these in
`src/board_baseline_tests.rs`. All firmware, guest code and media are
project-owned synthetic inputs.

Per board (`coco1`, `coco2`):

- `<id>.state`: the saved runtime before three native frames. A CoCo save
  starts with the ASCII marker `TCOCO` and the layout version, 1.
- `<id>.after.state`: the saved runtime after those three frames.
- `<id>.frames`: all pixels, dimensions and timestamps of the three frames.
- `<id>.audio`: the float audio sample bits of the three frames.

`boards_continue_identically` rebuilds each board from `control.rom`, runs the
recipe, and checks the live run and a run restored from `<id>.state` against
all four files. `wrong_profile_embedded_board_and_video_reject_atomically`
restores these saves into the wrong board.

## Where the frames and audio come from

The `.frames` and `.audio` files are the same bytes as the pre-split
fixtures in `test-data/dragon/board-split-v2/`, captured from the original
machine at `796fde9e0` and moved here with `git mv`. Only the `.state` files
were recaptured, in the new save format. Recapturing into a fresh directory
produced frames and audio that `cmp` showed byte-identical to the old ones
for both boards.

The CoCo save dropped the fields only the Dragon filled. The saves written
by `emu198x-dragon` (versions 2 and 3 of the shared layout) are refused.

## Recapturing

```sh
EMU198X_TANDY_COCO_BOARD_CAPTURE=/path/to/new-directory \
  cargo test -p emu198x-runtime-tandy-coco --lib capture_board_states -- --ignored
```

The directory must not exist. Copy the four files per board into this
directory only if a save-layout change is meant. The frames and audio
should not change when the save format does.

## Files

- `coco1.after.state`: SHA-256 `38d350fed2be5abe8b4659ace1995e82d7a3a28a24c040554f5dc4d56c8530cf`
- `coco1.audio`: SHA-256 `197ea632d0552c7de41e54613f8ec3301cf2c2432bdfdf857fd1475607ba8018`
- `coco1.frames`: SHA-256 `f7874dcfb8ccea07b3a0090ced25a2a950fd64ed98ee51a6082449494f534ed7`
- `coco1.state`: SHA-256 `1382edb6e800fa1ccf9fe4b12e5265ac2cbb4e560c7c17b721228dd9577eba0e`
- `coco2.after.state`: SHA-256 `16dfc9e3fc5a716c1ec89fbebd92e7fd11a8afc8237f23e57b86a35e15bb6386`
- `coco2.audio`: SHA-256 `197ea632d0552c7de41e54613f8ec3301cf2c2432bdfdf857fd1475607ba8018`
- `coco2.frames`: SHA-256 `f7874dcfb8ccea07b3a0090ced25a2a950fd64ed98ee51a6082449494f534ed7`
- `coco2.state`: SHA-256 `049a100c786d8f1ce7538d75a5981ea51a554e0ebd7c9d6032f2718baa3b9b29`

## The control ROM

`control.rom` is this directory's own copy of the synthetic firmware the
Dragon fixtures were captured from, because the two families are heading for
separate repositories. It is byte-identical to
`test-data/dragon/board-split-v2/control.rom`. It freezes the original
synthetic input, including its obsolete reset vector; the recipe loads its
own guest through the program loader, so it never fetches that vector. It is
not produced by `test-data/synthetic-firmware/build-synthetic-firmware.py`.

- `control.rom`: SHA-256 `6ed1b1d1007c23d4d3d7e45d1669d9f9945c15c024138a8cc0242598342af293`

The saves retain a mounted VDK image, because the CoCo keeps the DragonDOS
disk controller for now. This is save coverage, not a claim that a CoCo has
that hardware.

## Rejected saves

`written-by-emu198x-dragon/coco2.state` is the old `coco2.state`, as
`emu198x-dragon` wrote it before the CoCo had its own format (version 2 of the
shared layout, no `TCOCO` marker).
`a_save_written_by_the_dragon_emulator_is_refused_and_changes_nothing` checks
that the CoCo runtime refuses it with a message naming the Dragon's emulator.
`a_dragon_board_save_is_refused_and_changes_nothing` does the same for
`written-by-emu198x-dragon/dragon32.state`, a copy of the Dragon 32's
`dragon32.state` from `test-data/dragon/board-split-v2/`, kept here so this
directory stands alone when the CoCo moves to its own repository.

- `written-by-emu198x-dragon/coco2.state`: SHA-256 `7668baf44eeabeb32ff3d3cf08f4475363adc107bcd5aa4116805c8e0363b798`
- `written-by-emu198x-dragon/dragon32.state`: SHA-256 `ee1bb9dbb2e6843758764c9cbac430a21fb116e4e215de66a610948aea25110e`
