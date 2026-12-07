# Amiga CPU bus model: C1 sync, two-clock end, DMA one cell behind

Implements `knowledge/decisions/amiga-cpu-bus-cycles-sync-to-c1.md`. One
branch, `fix/amiga-cpu-bus-c1-sync`, from current `origin/main`. The PR merges
only when every lost vAmigaTS pass and every family that moves further from
its golden is explained.

## 0. Start clean

- Save the scratch diff (`TMP_*` switches, thread-locals, trace logging) as a
  patch in the scratchpad, then restore `driver.rs` and `denise.rs` on the
  branch. No scratch code is carried over.
- Build `main` once into its own target directory as the comparison binary.
- **Verify:** `git diff` is empty before step 1; the `main` binary reproduces
  `baseline.csv` (372 passes).

## 1. Decision record

- Add the approved record at
  `knowledge/decisions/amiga-cpu-bus-cycles-sync-to-c1.md` and link it from
  `amiga-chip-bus-register-wait.md` and `cpu-bus-interface.md`.
- **Verify:** `scripts/check-doc-links.py` passes. The link to
  `motorola-68000-interrupt-sample-point.md` points at #2557's draft, so it
  is written as an issue link until that record lands.

## 2. Driver state, not thread-locals

- Add a small `MotherboardBusSync` state (the pending C1 answer; the previous
  CCK's hpos and DMA occupancy) next to `CpuDomainPhase`. Reach it through an
  `AmigaDriver` accessor implemented in `common-commodore-amiga-{ocs,ecs,aga}/src/lib.rs`.
- The machine snapshot carries it. The runtime envelope advances to version
  69 by appending it after the unchanged version-68 envelope; while the
  envelope encodes or decodes, a scoped guard makes the machine's own copy
  take no bytes. Versions 66 to 68, including the frozen board fixtures, still
  decode byte for byte. A restored snapshot made between an access and its
  answer must answer on the same tick as an uninterrupted run.
- **Verify:** a unit test snapshots on the tick between access and answer,
  restores, and compares the CPU state and bus log with an uninterrupted run.
  Breaking the restore fails the test.

## 3. Rules 1 and 2: access on C1, answer next tick

- `cpu_cycle_synchronises_to_c1(addr, is_read, fc)` with the address ranges
  from the record, gated to a stock 68000 with a 1:1 clock and no bridge.
- In `service_cpu_bus_with_motherboard_slot`: deliver a pending answer first.
  Refuse phase 0, then DMA, then access and stash the answer. The interrupt
  acknowledge takes the same path.
- **Verify:** unit tests in `common-commodore-amiga/tests/` for an in-sync
  cycle (4 clocks), an out-of-sync one (5), and a cycle refused by one DMA
  cell (ends two ticks after its access). Each test fails on `main`.

## 4. Rule 3: one helper for the CPU's cell

- `cpu_access_dma_cell()` returns the DMA cell a C1 access at this tick uses
  (h − 1, with wrap at end of line). `chip_bus_cell_held_by_dma` gains a form
  that asks about that cell. The occupancy is recorded on each phase-1 tick
  from Agnus's own grants, not from a copy of the slot table.
- **Verify:** a unit test places a refresh, a Copper and a bitplane grant in
  cell h − 1 and checks that the CPU is refused at h and admitted at h + 1.
  Then run the edge census (0 off) and `CPU/Timing/NOP` (synccpu converges).

## 5. Re-derive the dependent rules, one commit each

Each rule is derived again from its source, then checked against the tests
that isolate it. Any rule that won't converge after two or three attempts
stops the work and gets reported, not tuned.

1. Blitter release after three refused cycles (`cpu_blitter_slowdown_asserted`,
   `cpu_mature_chip_bus_request_cycles`): HRM blitter chapter. Tests:
   `CPU/Prefetch/*_68000`, `Agnus/Blitter/race`.
2. Copper and CPU sharing a free cell: HRM Copper chapter. Tests:
   `Agnus/Copper/coprace`, `Agnus/Registers/DMACON/sprenacop*`.
3. CIA E-clock wait (`cia_access_waits_for_e_clock`): MC68000 VPA timing and
   the 8520 data sheet. Tests: `Paula/Interrupts/intreq/intreqcia*`, CIA timer
   tests.
4. The OCS `cycle_count >= 2` check in `common-commodore-amiga-ocs/src/lib.rs`
   and the A530 bridge slot counts: unit tests.
- **Verify:** after each commit, a filtered vAmigaTS run on its families, then
  the full gate.

## 6. Full gate and baselines

- Full vAmigaTS gate against `baseline.csv`; edge census and handler-entry
  spread on the 215 `CPU/IPL` scripts; `ocs_board_baseline`,
  `ecs_board_baseline`, `a1200_board_baseline`, `chip_bus_probe`; the
  workspace tests.
- Write up every lost pass and every family that moved further, with the
  cause. Update `baseline.csv` only for explained moves.
- **Verify:** `check.py` fails on a run with a deliberate one-pixel crop
  error, so the gate can go red.

## 7. Then the open cases

- `dropcpu64` (interrupt-entry idle split or Copper bus use) and #2557
  (interrupt sample point), each on its own branch after this one merges,
  each against a primary source.

## Cleanup

Remove the scratch worktrees (`wt-vertb`, `wt-combo`, `wt-bpl`, `wt-ipl`,
`wt-main` once its branch is pushed), the `emu-68k-ipl` clone, the
`target-combo` and `target-main` build directories and the extracted data
(`vamigats-src`, `haynie-extract`, `chip-sources-web`, `devcd`, `devcon-ia`)
after checking each holds nothing unique.
