# NES collect-and-respond audio replay

1. Run the Code198x `scripts/verify-collect-and-respond.py` NES scenario on the published endpoints. Check cartridge hashes, WAV counts and hashes, and the negative control against #2325.
2. Repeat on a local build of the v0.46.0 tag and the parent and child of `b17918fe2`. Observe each frame request and the capture start and stop through the existing MCP interface. Trace the pulse register writes and measure the first nonzero PCM sample.
3. Compare the guest write tick, its position relative to capture start, and aligned PCM. Record the findings with the evidence and clean up replay worktrees and build caches.

## Result

[Emu198x #2325](https://github.com/emu198x/emu198x/issues/2325) is a capture-window change introduced by [`b17918fe2`](https://github.com/emu198x/emu198x/commit/b17918fe268efcc492fb4ec79244b53f3b008b9e). The newer recording starts 89,342 PPU dots earlier and stops at the same dot. Its mono 48 kHz PCM is exactly 799 zero samples followed by the complete older PCM. The six guest sound-register writes during capture have identical addresses, values and absolute timestamps.

| Emulator | Start dot | Stop dot | PCM samples | First nonzero sample (zero-based) |
|---|---:|---:|---:|---:|
| v0.45.1 and `6f84ad5c9` | 5,360,833 | 13,580,251 | 73,479 | 35,906 |
| `b17918fe2`, v0.46.0 (tag build), v0.46.1 and v0.48.3 | 5,271,491 | 13,580,251 | 74,278 | 36,705 |

The first 30-frame request reaches dot 2,680,588 before the change and dot 2,591,246 after it. The second 30-frame request preserves that gap. The script starts recording and queues Right after the second request. The capture and input request therefore begin earlier, but the sound starts at the same absolute machine time in both replays.

| PPU dot | CPU write | Value |
|---:|---|---|
| 9,375,957 | `$4015` | `$01` |
| 9,376,014 | `$4000` | `$BF` |
| 9,376,032 | `$4001` | `$08` |
| 9,376,056 | `$4002` | `$D5` |
| 9,376,068 | `$4003` | `$00` |
| 10,089,990 | `$4015` | `$00` |

## Reproduce the comparison

Use [code-samples `66bcf5c4`](https://github.com/code198x/code-samples/commit/66bcf5c453b6cfc94b78467cbdb92c2c3c341b94) and released Asm198x 0.0.75 for each run. Run the original recorder from a disposable copy so its outputs do not overwrite the approved evidence.

```sh
python3 scripts/verify-collect-and-respond.py --only nes \
  --native "$nes_replay_native_dir" --assembler "$nes_replay_assembler"
```

Build the two exact revisions with `cargo build --locked --no-default-features -p emu198x-nes`. For clock observations, wrap the recorder's MCP call and query `session.time` before and after each `run_frames`, `input`, and audio start/stop. For the register trace, log `self.master_clock`, `addr` and `value` in `Nes::cpu_write` for `0x4000..=0x4003 | 0x4015` in disposable checkouts. Compare each traced WAV with its uninstrumented build to verify the logging leaves the output byte-identical.

The original recorder passed its gameplay checks and rejected the disabled-collection cartridge in every run. Both cartridge hashes and published endpoint WAV hashes matched the issue, and the screenshots matched across runs. Decode the WAVs as mono signed 16-bit PCM and assert the newer PCM equals 799 zero samples followed by the older PCM. Check the register trace separately against the absolute dots above.

This replay establishes the cause for #2325 within the recorded NES scenario. It supports checking capture alignment in [#2349](https://github.com/emu198x/emu198x/issues/2349). Treat the other scenarios as individual replays with their own event and clock measurements.
