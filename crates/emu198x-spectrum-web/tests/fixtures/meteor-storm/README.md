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

The bounded rewind case starts recording before frame 1. It presses Enter
and Space after frame 1 and releases Enter after frame 20 for the miss.
Both runs release Space after frame 51 and then stop at the comparison.
The fixture seeks back to frame 50, advances a frame and repeats the Space
release and debugger commands. It compares registers, the meteor record,
the hull and every pixel of the completed frame at the comparison and at
the branch endpoint. A cancelled seek restores the starting state and the
range through frame 51. A completed seek drops frame 51 so the replay starts
a new branch from frame 50.

The edited-build check changes `CP 154` on line 381 to `CP 155`. It
records the original key edges and delivers them at the same frame
boundaries on a fresh machine with the edit loaded. The first difference
in execution is the comparison at $82B8. Both runs put 154 in A, but the
edited comparison sets carry, takes the skip path and leaves the hull
intact. The fixture also tries to restore the original checkpoint into the
edited session and checks that the rejection preserves the edit and the
retained frame range.

## Browser evidence and limits

The [hosted Chrome run][browser-run] reported a **332,783-byte** save state
for both the hit and the miss. Rewind takes a checkpoint every 50 frames
and keeps up to **8 MiB** of checkpoint and input history. The budget
covers retained history. A seek also holds rollback state and the previous
rendered frame.

Each advance runs at most **five emulated frames**. Seeking to an exact
checkpoint starts from the preceding checkpoint because the completed
browser frame lives outside the save state. The seek to frame 50 took ten
calls, with cancellation available between calls. These are memory and
work bounds for the fixture. Seek time in milliseconds and frame pacing on
learner devices have yet to be measured.

The rewind tests also cover eviction when another checkpoint exceeds the
history budget, an oversized input that cannot be retained, and input
ordering when a seek truncates recorded history.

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
[browser-run]: https://github.com/emu198x/emu198x/actions/runs/52808493668/job/163463855307#step:11:1
