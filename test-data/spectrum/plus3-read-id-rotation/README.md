# Spectrum +3 Read ID rotation replay

The [Read Data replay](READ-DATA.md) uses the same image to measure time
to the first payload byte.

The fixture is a generated Extended DSK image with one MFM track (cylinder 0,
head 0) and nine 512-byte sectors with IDs 1–9. Its SHA-256 is
`37b5f56083dc955fc87b4f4fef40ff6a7953950e05120ce860a7b07480a1b4f3`.
Each run starts from reset, parks the CPU, turns the disk motor on and issues
MFM Read ID (4A 00) after the given delay. The probes record the main status
register immediately after the command, time until the result phase and all
seven result bytes.

| Motor-on delay | MAME 0.289 initial MSR | MAME result wait | MAME sector ID | Emu198x initial MSR | Emu198x result wait | Emu198x sector ID |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 500 ms | 10h | 17.775 ms | 7 | D0h | 0 ms | 1 |
| 575 ms | 10h | 30.125 ms | 1 | D0h | 0 ms | 1 |
| 700 ms | 10h | 17.775 ms | 7 | D0h | 0 ms | 1 |

Both runs returned ST0/ST1/ST2/C/H = 0 and N = 2 in all three cases.
MAME with the English +3 ROM reported a busy controller while it searched.
An extra 75 ms changed which ID it found. An extra 200 ms (one revolution at
300 RPM) repeated the first result. On Emu198x at `b7ccd0f89`, Read ID entered
the result phase as soon as it received the second command byte and returned
the same first recorded ID in each fresh run.

## Reproduce

Run from the repository root. Generate the disk and run the Emu198x example.

```sh
fixture="$PWD/test-data/spectrum/plus3-read-id-rotation"
scratch=$(mktemp -d)
python3 "$fixture/make_track.py" "$scratch/rotation.dsk"
cargo run --locked --release -p runtime-sinclair-zx-spectrum \
  --example read_id_rotation -- "$scratch/rotation.dsk"
```

For MAME, unpack your English +3 ROMs into `$scratch/roms/specpls3` as
`40092.ic7` and `40093.ic8`. If you have a concatenated 64 KiB +3 ROM,
split it into two consecutive 32 KiB files in that order. The Emu198x
example runs a small motor-on program and accesses the same controller
registers through the machine's FDC. Its requested delay follows that
program by less than 64 T-states. MAME uses the +3 I/O ports and samples
the result phase at 25 µs intervals.

```sh
(
  cd "$scratch" || exit 1
  for delay in 500 575 700; do
    READ_ID_DELAY_MS="$delay" mame specpls3 -bios en -rompath "$scratch/roms" \
      -flop1 "$scratch/rotation.dsk" -video none -sound none -nothrottle \
      -skip_gameinfo -noreadconfig -nowriteconfig -autoboot_delay 0 \
      -autoboot_script "$fixture/mame.lua" -seconds_to_run 3 \
      > "read-id-$delay.log" 2>&1 || exit 1
    rg '^READ_ID ' "read-id-$delay.log" || exit 1
  done
)
```

As a negative control, omit `-flop1`. The Lua probe reports
`Read ID must succeed` and emits no `READ_ID` row. Check the output row even
when MAME exits successfully.

## Missing ID on a spinning disk

Repeat the MAME loop with `READ_ID_FM=1` exported. The probe now sends FM Read
ID (0A 00) on the same MFM track. At 500, 575 and 700 ms after motor-on, MAME
waited 300.025, 225.025 and 300.025 ms respectively. In all three runs the
controller returned ST0 = 40h (abnormal termination), ST1 = 05h (Missing
Address Mark and No Data) and ST2 = 00h. The wait shortened by the full
75 ms shift in command timing and repeated after a full turn, consistent
with termination at the second index pulse, as specified in the
[NEC µPD765 datasheet, Read ID](https://www.bitsavers.org/components/nec/_dataSheets/uPD765_Data_Sheet_Dec78.pdf#page=13).

To qualify the same timeout with an MFM command, generate a disk with a
formatted track header and no recorded sectors.

```sh
python3 "$fixture/make_track.py" --empty "$scratch/empty.dsk"
```

Run the MAME loop with `READ_ID_EMPTY=1`, `READ_ID_FM=0`, and
`-flop1 "$scratch/empty.dsk"`. MAME returned the same status bytes and
the same waits at all three delays. The blank image checks the timeout
even when the controller's media model does not retain recording density.

## Scope of the result

Extended DSK supplies the IDs and their recorded order. MAME builds a track
from that data, so the observed starting sector and exact result latency
describe MAME's track layout. Absolute angular placement, head-load timing
and tolerance against a physical +3 still need independent evidence.

A clocked search should first qualify the execution-to-result transition,
the relative phase and full-turn controls above, and unsuccessful searches
across index events. The model also needs READY and IRQ checks and a native
snapshot replay that resumes an in-flight command. Coordinate those
acceptance cases in
[the Read ID clocking issue](https://github.com/emu198x/emu198x/issues/1922)
and [the shared read-service timing issue](https://github.com/emu198x/emu198x/issues/1831).
