# vAmigaTS gate

Runs Dirk Hoffmann's [vAmigaTS](https://github.com/dirkwhoffmann/vAmigaTS) on
Emu198x and compares the run with `baseline.csv`. It fails if a script that
matched vAmiga stops matching. For every other script it reports, without
failing, how far it moved from vAmiga's golden: totals per family, and the
scripts that moved furthest away. A correct fix can move tests away from vAmiga
while another error remains, so a PR explains a large move instead of being
blocked by it.

Run it before merging an Amiga accuracy change, and commit the refreshed
baseline with the change.

## Running it

```sh
git clone https://github.com/dirkwhoffmann/vAmigaTS /path/to/vAmigaTS
git -C /path/to/vAmigaTS checkout "$(sed -n 2p scripts/vamigats/suite.lock)"
cargo build --release -p emu198x-amiga
scripts/vamigats/run.py --suite /path/to/vAmigaTS \
  --binary target/release/emu198x-amiga \
  --kickstart ~/.emu198x/roms/commodore-amiga/kick13.rom --out /tmp/vamigats
scripts/vamigats/check.py /tmp/vamigats/results.csv
```

A full run takes about 45 minutes on 10 cores. Use `--filter` or `--list` to
run part of the suite while working; the check then reports the scripts it
didn't run as lost, so only a full run decides. `check.py --update` rewrites
`baseline.csv` from a full run.

The suite (6 GB, GPL-3.0) and Kickstart 1.3 are local inputs. Neither is
vendored, so the gate runs locally, not in CI. `test_vamigats.py` checks the
comparison and the gate itself, and does run in CI.

## What a pass means

A pass means Emu198x matches vAmiga's golden screenshot, which is vAmiga's
output, not the hardware's. Issues found with the suite are confirmed against
Dirk's photos of real machines before they are filed (#2475).

The same goes for a gain. A change that makes a script match vAmiga can move it
away from the photo. These photos match Emu198x and not vAmiga's golden, so a
change that "gains" them breaks them:

- `oldDMACON/bplen0` on `A500_ECS_1MB`.
- `CPU/IPL/DIV` `DIVS1`, `DIVS2`, `DIVU1` and `DIVU2` on the 68000. The real
  68000 takes the interrupt after the divide in bands where vAmiga takes it
  one instruction later.
- `line12`, `line13`, and the `irqtim` and `timing` scripts `1l`, `11l1`,
  `11l3`, `11l4`, `15l1`, `15l3` and `15l4`, in `Agnus/Blitter`. They draw lines
  with a `BLTSIZE` width other than two words, which vAmiga ignores (#2791).
  The owner approved these 16 results on 2 January 2027.
- `_plus` scripts with a super-hires section, such as `shres`, `colorlag`,
  `spralign` and `diwclip1`. The A500+ pairs its colour registers in
  super-hires and hides sprites 4 to 7. The reference images show neither.

Eight A1200 scripts got further from vAmiga when the A1200's processor was
slowed: `invisible5f`, `11`, `13` and `15` in `Agnus/Blitter/cputim`, and the
68020 `DIVS`, `DIVU`, `MULS` and `MULU` in `CPU/Prefetch`. They moved in v0.77.3,
with the manual's instruction times, and again in v0.83.0, with the limit on
chip memory. They have no A1200 photographs, so which picture is right isn't
known. The owner approved storing these results on 2 January 2027.

`Memory/Ram/uninit` fails because of the stand-in model. Its photos show an
A500, whose empty Fast RAM space reads as the program's own prefetch. An A2000
is a different machine there, so the stand-in still reads $FFFF. Both scripts
match with `--ecs-model a500-a501`.

Before citing a gain, or a smaller difference, as evidence, open the script's
`*_A500_*.JPG` and check that it shows what the new output shows.

- **Models:** `A500_OCS_1MB` runs as `a500-a501`, an exact match.
  `A500_ECS_1MB` runs as `a2000`: the same 8372A Agnus and OCS Denise, but
  1 MB of chip RAM instead of 512K chip plus 512K slow. `A500_PLUS_1MB` runs as
  `a500-plus` and `A1200_2MB` as `a1200`. All use Kickstart 1.3, as the scripts
  specify. The A1200's ROM space is 512K, so `run.py` gives it the 256K image
  twice over.
- **68010:** scripts that set `cpu set revision 68010` run with `--cpu 68010`,
  a 68010 in the 68000's socket. The photographs of these scripts are of an
  A500 fitted the same way (`*_A500_ECS_68010.JPG`).
- **Controller ports:** empty (`--empty-ports`). The photographs of the POT
  counters show pins that nothing pulls up.
- **Skipped:** scripts that need keyboard, joystick or mouse input, and scripts
  with no golden.
- **Colours:** compared as 12-bit Amiga values. The palette is identified from
  each golden alone: plain RGB, or vAmiga's older adjusted palette, under which
  $000, $111 and $222 all look black. AGA goldens use 24-bit colour and a
  gamma curve that `compare.py` does not model yet, so they can't pass.
