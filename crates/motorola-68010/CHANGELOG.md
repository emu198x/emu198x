# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- Add `MOVES`, and `MOVE` from CCR to memory
- Add loop mode. A one-word loopable instruction followed by a `DBcc` that
  branches back to it runs without instruction fetches, in the time Motorola's
  data sheet gives, and takes interrupts only after the `DBcc`

### Fixed

- Take an interrupt where an A500's MC68010 does. CMP, CMPA, CMPM, ADDA, CLR
  to memory, MOVE to memory, MOVEP from memory, PEA, LINK, UNLK, BSR, JSR,
  register arithmetic, and ABCD, SBCD, ADDX and SUBX between `-(An)` operands
  take the interrupt level 2 to 10 clocks before their final prefetch. They
  had taken interrupts one instruction early
- Write both words of `ADDX.L` and `SUBX.L` between `-(An)` operands before
  the final prefetch, as the MC68010 does. They used the MC68000's order
- Give each instruction the MC68010's own time and bus cycles. Every
  instruction had taken the MC68000's. Five groups follow photographs of a real
  MC68010 where Motorola's manual differs
- Make `MOVE` from SR privileged, as the MC68010 and its successors have it
- Run a breakpoint-acknowledge cycle before `BKPT` traps
- Enter an interrupt in 46 clocks, as Motorola specifies, with the bus cycles in
  the data sheet's order. It took 36. The other exceptions take the manual's
  times too: they were 2 to 10 clocks short
- Use the interrupt-acknowledge result for both handler selection and the
  stacked Format/Vector offset
- Fetch bus- and address-error handlers relative to VBR instead of the
  MC68000's fixed vector base
- Preserve the pending PC when serializing an in-flight formatted
  exception frame

## [0.2.0](https://github.com/emu198x/emu198x/releases/tag/motorola-68010-v0.2.0) - 2026-06-04

### Other

- *(release)* independent per-machine versioning, baseline 0.2.0
- A1200 Stage M: BF on (An)/(An)+/-(An) — +6.8K unique PCs to FC1xxx
- cargo fmt --all across the workspace
- Open Emu198x for public release
- A1200 Stage B: Cpu68020 swapped into the A1200 machine
- Cpu68030 + Cpu68040 wrappers — variant pattern across the family
- M68k test-oracle strategy + inherited-subset cross-validation
- 68020 Phase 7.6: variant-gate BCD V + DIV overflow
- 68020 Phase 7: continuation hook + RTD
- 68020 Phase 6: four-word formatted exception frame + M-flag write support
- 68020 Phase 1.5: bring the 68010 crate to life
- Reduce motorola-68000 to truly-M68000
- Split 68k family into per-variant crates + strip MMU/FPU from M68000
