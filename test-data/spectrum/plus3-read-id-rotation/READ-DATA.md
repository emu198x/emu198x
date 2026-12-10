# Spectrum +3 Read Data first-byte timing

Before the initial Read Data search used the spindle clock, the same
request reached the first byte in 1.248 ms at each motor phase in Emu198x. In MAME 0.289 the wait changes by 125 ms when the
request moves 75 ms later and repeats one 200 ms revolution later.
Changing the target sector at the same motor phase also changes the wait
in MAME. The initial Emu198x delay comes from 39 MFM byte slots in the
controller, with no rotational search for Read Data.

| Motor-on delay | Sector | MAME first byte | Emu198x first byte |
| ---: | ---: | ---: | ---: |
| 500 ms | 7 | 18.952 ms | 1.248 ms |
| 575 ms | 7 | 143.952 ms | 1.248 ms |
| 700 ms | 7 | 18.952 ms | 1.248 ms |
| 500 ms | 1 | 106.312 ms | 1.248 ms |

The Emu198x timings agree on main (`eb5f57616`, controller 0.1.1) and
the clocked Read ID integration (`7127270a2`, controller 0.1.2).

Each sample starts from a fresh machine and uses cylinder 0, head 0, 512-byte
MFM sectors, non-DMA mode, and EOT equal to the requested ID. The interval
starts at the last command byte and ends at the first execution-phase RQM
with DIO and ND set. Every sample drains and verifies 512 bytes and reads
all seven result bytes. Both implementations returned status `40 80 00`
(end of cylinder) and CHRN `00 00 <sector> 02`. A MAME run without a disk
and an Emu198x run on the empty version of the fixture both encountered a
result phase before the first payload byte and emitted no measurement.

The next byte was observed 28 µs later in MAME at 4 µs polling resolution
and 32.141 µs later in Emu198x at single T-state resolution. The MAME
result uses its emulated FIFO and reconstructed track. These measurements
establish the missing pre-data search in Emu198x. Exact angular placement,
physical head-load latency and the µPD765A service deadline still need
independent evidence. See [#1831](https://github.com/emu198x/emu198x/issues/1831)
and [#2520](https://github.com/emu198x/emu198x/issues/2520).

## Reproduce

Generate the [same synthetic image](README.md) as the Read ID replay.
From the repository root, run the Emu198x probe.

```sh
fixture="$PWD/test-data/spectrum/plus3-read-id-rotation"
scratch=$(mktemp -d)
python3 "$fixture/make_track.py" "$scratch/track.dsk"
cargo run --locked --release -p emu198x-runtime-sinclair-zx-spectrum \
  --example read_data_rotation -- "$scratch/track.dsk"
```

Place the English +3 ROMs in `$scratch/roms/specpls3/` as described in
the [Read ID replay](README.md#reproduce). On headless macOS, set
`SDL_VIDEODRIVER=dummy` if SDL cannot find a display.

```sh
(
  cd "$scratch" || exit 1
  for sample in 500:7 575:7 700:7 500:1; do
    READ_DATA_DELAY_MS="${sample%:*}" READ_DATA_SECTOR="${sample#*:}" \
      mame specpls3 -bios en -rompath roms -flop1 track.dsk \
      -video none -sound none -nothrottle -skip_gameinfo -noreadconfig \
      -nowriteconfig -autoboot_delay 0 -autoboot_script "$fixture/mame-read-data.lua" \
      -seconds_to_run 3 > "read-data-$sample.log" 2>&1 || exit 1
    rg '^READ_DATA ' "read-data-$sample.log" || exit 1
  done
)
```

Check for the measurement row because MAME can exit successfully after a Lua
error. The Rust probe advances 64 T-states for its motor-on program before
applying the requested delay. The MAME delay begins at the actual I/O
write.

## Continuation after sector 1

Issue one MFM Read Data command with R=1 and EOT=2, 500 ms after turning on
the motor. Keep nine 512-byte fields in each image. Change only their
recorded IDs and fill bytes. The wait starts at delivery of the last byte
of sector 1 and ends at the first byte of sector 2, or at entry to result
phase if sector 2 is missing.

| Recorded ID order | End of wait | MAME 0.289 | Controller 0.1.3 | Clocked continuation |
| --- | --- | ---: | ---: | ---: |
| 1 2 3 4 5 6 7 8 9 | Second payload | 3.200 ms | 0.032 ms | 5.870 ms |
| 1 3 4 5 2 6 7 8 9 | Second payload | 59.520 ms | 0.032 ms | 72.537 ms |
| 2 1 3 4 5 6 7 8 9 | Second payload | 165.653 ms | 0.032 ms | 161.426 ms |
| 1 10 3 4 5 6 7 8 9 | No Data result | 378.119 ms | 0 ms | 371.289 ms |

Both probes match all 1,024 bytes on a complete read, or 512 when the
second ID is missing. The complete result is `40 80 00 00 00 02 02`.
The missing result is `40 04 00 00 00 02 02`. The MAME probe polls
every 1 µs for the continuation. A read of the missing image with the
success expectation fails on byte 513 in both probes.

NEC describes a No Data result after two index pulses without the requested
ID. In the missing case, the 500 ms motor delay, the 121.882 ms arrival of
the final byte of sector 1 and the 378.119 ms wait put the result at the
second index after that field. DSK stores sector order. The exact waits
depend on each emulator's sector placement.
[NEC µPD765 datasheet, Read Data](https://www.bitsavers.org/components/nec/_dataSheets/uPD765_Data_Sheet_Dec78.pdf#page=12)

With clocked continuation enabled, the three layouts give distinct waits
while the single-sector replay still gives the same first-byte time and
byte spacing. The +3 writes v24 snapshots and restores the search even
after its first index pulse. A v23 file captured after sector 1 in the
previous build also resumes its pending transfer. The next byte is still
2 and arrives after the same 113 T-states. The new timing covers same-side
MFM Read Data continuation with SK clear.

Use the English +3 ROM setup above. Generate each layout and run the two
probes from the repository root.

```sh
fixture="$PWD/test-data/spectrum/plus3-read-id-rotation"
python3 "$fixture/make_track.py" "$scratch/adjacent.dsk"
python3 "$fixture/make_track.py" --ids 1,3,4,5,2,6,7,8,9 "$scratch/interleaved.dsk"
python3 "$fixture/make_track.py" --ids 2,1,3,4,5,6,7,8,9 "$scratch/wrap.dsk"
python3 "$fixture/make_track.py" --ids 1,10,3,4,5,6,7,8,9 "$scratch/missing.dsk"

for layout in adjacent interleaved wrap missing; do
  mode=--next-sector
  missing=0
  if [ "$layout" = missing ]; then
    mode=--missing-next
    missing=1
  fi
  cargo run --locked --release -p emu198x-runtime-sinclair-zx-spectrum \
    --example read_data_rotation -- "$scratch/$layout.dsk" "$mode" || exit 1
  (
    cd "$scratch" || exit 1
    READ_DATA_DELAY_MS=500 READ_DATA_SECTOR=1 READ_DATA_EOT=2 \
    READ_DATA_MISSING_LAST="$missing" \
      mame specpls3 -bios en -rompath roms -flop1 "$layout.dsk" \
      -video none -sound none -nothrottle -skip_gameinfo -noreadconfig \
      -nowriteconfig -autoboot_delay 0 -autoboot_script "$fixture/mame-read-data.lua" \
      -seconds_to_run 3 > "continuation-$layout.log" 2>&1 || exit 1
    rg '^READ_DATA_CONTINUATION ' "continuation-$layout.log"
  ) || exit 1
done
```
