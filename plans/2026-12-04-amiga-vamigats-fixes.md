# Amiga vAmigaTS fixes

vAmigaTS on v0.50.1 found 32 confirmed root causes (#2475, #2476-#2507). This
plan orders the work so each fix is measured against the whole suite and none
silently breaks another test.

## 1. Regression gate (this PR)

- `scripts/vamigats/run.py` runs the suite at a pinned commit and writes
  `results.csv`. It decodes each golden's palette from the golden alone (plain
  RGB, the older vAmiga adjustment, or the AGA curve), never by fitting it to
  Emu198x's output, so a palette choice can't hide a real difference.
- `scripts/vamigats/baseline.csv` records every script's status and distance
  from its golden. `scripts/vamigats/check.py` fails when a passing script
  stops passing. For the failing ones it reports, without failing, how many
  moved closer or further and which moved furthest: distance from vAmiga's
  output is evidence for review, not a pass mark, since a correct fix can move
  tests away while another error remains (#2466).
- The suite (6 GB, GPL-3.0) and Kickstart 1.3 are local inputs, fetched rather
  than vendored. The gate runs locally before merging Amiga accuracy PRs; it is
  too large for CI.
- **Verify:** the baseline comes from a full run of the committed runner on
  `main`; `check.py` exits non-zero against a run with a deliberate one-pixel
  crop error; Ruff and the script's unit tests pass.

## 2. Interrupt latency (#2476)

Design first, for review: `knowledge/decisions/amiga-interrupt-latency.md`
(draft in the PR, not adopted until approved). Targets come straight from the
suite: one instruction after a CPU INTREQ write (two after `-(An)`), 4 colour
clocks in `cpucol`, `vhpos2`'s VERTB handler reading hpos $71.

## 3. Whole-cell CPU waits (#2466)

Stays draft. Re-run the suite on top of step 2; understand the `intreqcia2`
regression before it leaves draft, whatever the 5 December hardware readings
show.

## 4. Single-cause fixes

Each is one PR with a regression test that fails before the fix, citing the
issue's hardware evidence, and a gate run. Fixes to one extracted chip repo are
batched into one release of that crate, then one flagship lockfile bump.

An issue's named code is a lead until a fix moves the suite. Two leads first
filed as causes were wrong: the BPU=7 clamp (#2496; the gate lost `modes0-2`)
and the ECSENA accessor (#2500; it feeds only diagnostics, and no pixel moved).
Both moved to step 5.

| Repo | Issues |
|---|---|
| `commodore-agnus` | #2482 fill carry (fixed in 0.1.5) |
| `commodore-denise` | #2503 HAM with dual playfield, #2499 OCS super-hires bit |
| `commodore-paula-8364` | #2479 POTGOR |
| `commodore-gary` | #2480 address mirrors |
| `emu198x` | #2478 byte writes, #2486 COP1LC reload (after the #2476 snapshot bump), #2497 VPOSW LOF |

## 5. Larger display work, then investigations

#2489, #2498, #2490 (amends `amiga-enhanced-ddf-hard-limits.md`), #2495,
#2483, #2492-#2494; #2496 BPU=7, which needs a rule per mode from the
`block`, `modes` and `invplanes` photos; #2500 ECS border blanking in the
drawing path; then #2481, #2485 and the unexplained scripts in #2475.
