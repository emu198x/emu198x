# Meteor Storm collision fixture

This checks the exported Spectrum debugger in headless Chrome. The ship is at
(100, 160). At X 112, a meteor at Y 153 misses and moving it down one pixel
hits. These are the middle two positions in Code198x's collision walkthrough.
Each case starts from a fresh 48K snapshot with the meteor's updated Y already
in C. It runs only the game's collision instructions, from the point where
they copy C to A. The fixture uses zero-filled firmware and does not enter ROM
or run the full game.

The replay check adds a small keyboard loop ahead of those same game
instructions. It presses Space at a frame boundary and saves a checkpoint
with the key held. After another frame it releases Space and breaks at the
comparison. Holding Enter during that sequence moves the meteor from Y 153
to Y 154. The game decides whether to clear the hull in both cases.

The fixture restores one checkpoint per case and repeats the release and
debugger commands. It compares registers, the meteor record, the hull and
every pixel of the completed frame at the comparison and at the branch
endpoint. After restoring, it advances a frame before comparing pixels
because the browser's completed frame buffer is outside the save state.
Chrome reports the checkpoint size for each case.

The edited-build check changes `CP 154` on line 381 to `CP 155`. It
records the original key edges and delivers them at the same frame
boundaries on a fresh machine with the edit loaded. The first difference
in execution is the comparison at $82B8. Both runs put 154 in A, but the
edited comparison sets carry, takes the skip path and leaves the hull
intact. The fixture also tries to restore the original checkpoint into the
edited session and checks that the rejection preserves the edit and the
retained frame range.

The instruction bytes, symbol addresses and line offsets come from the
[MIT-licensed](LICENSE) [loading-screen checkpoint at commit 1ac5d9a][checkpoint].
With that checkout and Asm198x 0.0.99, run from the checkpoint directory:

```sh
asm198x -d pasmonext --cpu z80 --debug=game.debug198x --sym=game.sym \
  meteor-storm.asm -o game.bin
```

The binary starts at $8000. Copy the ranges $82B7–$82D9, $82F0–$82F3 and
$8312–$8314. Read the offsets from the `line` records for lines 379, 381–383, 410–411 and
427 of `meteor-storm.asm` in `game.debug198x`, and the data addresses
from `ship_x`, `hull` and `objects` in `game.sym`.

Run from the Emu198x root with Chrome installed:

```sh
wasm-pack build crates/emu198x-spectrum-web --target web --release -- --locked
node crates/emu198x-spectrum-web/tests/meteor-storm-browser.mjs
```

[checkpoint]: https://github.com/code198x/code-samples/tree/1ac5d9a399f5993d4946d5a7099ca55a6844d510/sinclair-zx-spectrum/assembly/meteor-storm/checkpoints/loading-screen
