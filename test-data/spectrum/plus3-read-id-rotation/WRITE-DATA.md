# Spectrum +3 initial Write Data rotation

Both probes use the [generated nine-sector track](README.md). Each run starts
with a fresh copy. A standard MFM single-track Write Data command (45h)
requests sector 7, or sector 10 for the missing-ID control. The protected
control requests sector 7 with write protection asserted.

The measured interval starts after the final command byte and ends at the
first byte request or the result phase. The motor ages are measured from
motor-on, with a setup offset of less than 64 T-states in the Emu198x probe.
MAME samples at 1 µs. Each successful write replaces all 512 bytes of
sector 7. MAME reads the sector back through the controller and also reads
the 512 unchanged bytes of sector 8. Emu198x compares the entire in-memory
image across every run.

| Case | Motor age | MAME 0.289 | Emu198x before the fix | Emu198x with the fix |
| --- | ---: | ---: | ---: | ---: |
| Write | 500 ms | 17.761 ms | 1.221 ms | 45.657 ms |
| Write | 575 ms | 142.761 ms | 1.221 ms | 170.657 ms |
| Write | 700 ms | 17.761 ms | 1.221 ms | 45.657 ms |
| Missing ID | 500 ms | 300.001 ms | 0 ms | 299.991 ms |
| Missing ID | 575 ms | 225.001 ms | 0 ms | 224.991 ms |
| Missing ID | 700 ms | 300.001 ms | 0 ms | 299.991 ms |
| Protected | All three | 0 ms | 0 ms | 0 ms |

MAME's first byte request moves by 125 ms in response to the 75 ms change
in starting phase. The updated Emu198x shows the same 125 ms shift.
Both repeat after a 200 ms revolution. Its first two
request intervals are 1158 µs and 30 µs. Emu198x uses its existing 32.141 µs
interval for both. At end of track, MAME returns `40 80 00 00 00 07 02`
and Emu198x returns `40 80 00 01 00 01 02`. MAME reports missing address
mark for the absent ID (ST1=01h), while Emu198x preserves the previous
No Data result (ST1=04h). Both report ST1=02h for write protection.

The timing change covers the first ID search. It uses the same two-index
deadline described in the [NEC data sheet, page 13][nec]. The absolute
latency depends on each emulator's track layout and preamble timing.
The sector image contains CHRN and data, with no measured angular positions.
There is no physical-drive measurement in this replay.

[nec]: https://www.bitsavers.org/components/nec/_dataSheets/uPD765_Data_Sheet_Dec78.pdf#page=13

## Reproduce

Run from the repository root. Generate the disk with `make_track.py`, set up
the private English +3 ROMs as in the [Read ID replay](README.md), and set
`fixture` and `scratch` to the paths used there.

```sh
cargo run --locked --release -p emu198x-runtime-sinclair-zx-spectrum \
  --example write_data_rotation -- "$scratch/rotation.dsk"
(
  cd "$scratch" || exit 1
  for mode in write missing protected; do
    for delay in 500 575 700; do
      disk="$mode-$delay.dsk"
      cp rotation.dsk "$disk" || exit 1
      if [ "$mode" = protected ]; then chmod a-w "$disk" || exit 1; fi
      SDL_VIDEODRIVER=dummy WRITE_DATA_MODE="$mode" WRITE_DATA_DELAY_MS="$delay" \
        mame specpls3 -bios en -rompath "$scratch/roms" -flop1 "$disk" \
        -video none -sound none -nothrottle -skip_gameinfo -noreadconfig \
        -nowriteconfig -autoboot_delay 0 -autoboot_script "$fixture/mame-write-data.lua" \
        -seconds_to_run 3 > "$mode-$delay.log" 2>&1 || exit 1
      rg '^WRITE_DATA ' "$mode-$delay.log" || exit 1
    done
  done
)
```

As a negative control, run in `write` mode with a protected copy. The Lua
probe reports `write result before payload` and emits no `WRITE_DATA` row.
Check for a valid row even when MAME exits successfully.

## Stock ROM round trip

The ignored `stock_rom_saves_and_loads_after_clocked_write_search` test
takes the original English v4.0 ROMs and a fresh copy of the diagnostic
from `ops/qualification/evidence/2026-10-14-plus3-roundtrip/runs.tar.gz`
in the [198x +3 round-trip qualification][packet]. It checks all input
hashes and boots through the firmware Loader. It checks 1024 generated
bytes and observes the ROM issue 45h on the FDC bus. It verifies the guest
erased the buffer after the ROM saved the file and checks all 1024 bytes
again after the ROM reloads it. Set `umbrella` to your 198x checkout.

```sh
tar -xOzf "$umbrella/ops/qualification/evidence/2026-10-14-plus3-roundtrip/runs.tar.gz" \
  positive-1/diagnostic.dsk > "$scratch/roundtrip.dsk"
EMU198X_PLUS3_WRITE_DISK="$scratch/roundtrip.dsk" \
  cargo test --locked --release -p emu198x-runtime-sinclair-zx-spectrum \
  --test plus3_wait_disk stock_rom_saves_and_loads_after_clocked_write_search \
  -- --ignored --nocapture
```

[packet]: https://github.com/stevehill1981/198x/blob/main/ops/qualification/recipe-disk-plus3-roundtrip.json
