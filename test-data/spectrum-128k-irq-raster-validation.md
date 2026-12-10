# Spectrum 128K interrupt and raster coordinates

The former two-T-state discrepancy compared the interrupt anchor with
libspectrum's `top_left_pixel` raster label (14362). That comparison was
removed when the Sinclair bus phases and Z80 IRQ deadline were corrected
in `7e8bcd1cc`. The current tests validate the pin, live bus pattern and
guest I/O observations independently.

## Master-clock trace

On Emu198x `b7ccd0f89`, a Spectrum 128K ran `EI; HALT` from uncontended
RAM. The display's first bitmap byte at `$4000` was set to `$5A`. The
trace sampled the IRQ and CPU phase after each scheduler tick, and
recorded the first appearance of that byte on the ULA bus. Tick numbers
below are the scheduler positions **before** that tick executes.

| Observation | Master tick |
|---|---:|
| ULA presents `$5A` at counter C8 in the first frame | 20 |
| `/INT` asserts. CPU advances to M1 T4 rising phase | 282732 |
| CPU enters interrupt acknowledge (T1 rising edge executes) | 282740 |
| CPU asserts `/IORQ` with `/M1` for acknowledge | 282752 |
| `/INT` releases | 282912 |
| ULA presents `$5A` at counter C8 in the next frame | 354560 |

The pulse lasts 180 master ticks, or 36 CPU T-states. CPU recognition
and the acknowledge strobe are distinct events. The next first fetch
is 71,828 master ticks after pin assertion in this trace.

## Independent observations

- The live bus matches the FUSE pattern on all **70,908** frame T-states
  at offset **14360**. Counter C8 is engine T-state 4, so its first
  byte maps to FUSE data T-state **14364**. Substituting the old raster
  label **14362** produces **18,432** mismatches. Neither offset
  locates the IRQ pin.
- The stock-ROM **Float128K** replay completes and prints the first
  non-`$FF` read at **14364**, as expected by the published measurement
  table. This observation includes the guest's interrupt and I/O
  timing. [Mark Woodmass's floating-bus report](https://sourceforge.net/p/fuse-emulator/bugs/360).
- `the_interrupt_pin_is_pinned_in_master_ticks` checks assertion and pulse
  width. `floating_bus_matches_fuse_at_every_tstate` checks the pattern.
  `float128k_prints_expected_tstate` checks the stock-ROM guest.

The pin trace describes the Emu198x early 128K profile. This replay
did not capture the physical pin-to-fetch interval on a real board.

## Reproduction

Stage the 128K ROM pair in `EMU198X_SPECTRUM_128K_ROM0` and
`EMU198X_SPECTRUM_128K_ROM1`, and set
`EMU198X_SPECTRUM_SYSTEM_TESTS_DIR` to the directory containing
`Float128k.tap`.

```sh
EMU198X_STRICT_FIXTURES=1 cargo test --locked --release \
  -p emu198x-machine-sinclair-zx-spectrum-128k \
  --test contention_oracle --test float_bus_oracle --test float_bus \
  -- --include-ignored --nocapture
```
