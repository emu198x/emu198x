# Spectrum +3 Read Data first-byte timing

The same Read Data request reaches the first byte in 1.248 ms in Emu198x
at each motor phase. In MAME 0.289 the wait changes by 125 ms when the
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
cargo run --locked --release -p runtime-sinclair-zx-spectrum \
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
