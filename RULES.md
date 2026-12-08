# Rules

Hard constraints. Non-negotiable. If you find yourself breaking one, stop and rethink.

## Umbrella context

This project lives at `Emu198x/emu198x/` inside the 198x tree, in the local `emu198x` org container. The umbrella binds rules that span sibling projects — see `../../CLAUDE.md` and `../../decisions/`. Neither is part of this repository; both are present only in a checkout of the wider tree.

Hardware reference is **layered**, not single-canon. The primary library at [`../../reference/`](../../reference/) is the source of truth — Docling-extracted datasheets, manuals, magazines with sidecar metadata, organised by-system and by-topic. This project's [`knowledge/`](knowledge/) is a *codebase-tied distillation*: schema-bound (`knowledge/SCHEMA.md`), pressure-tested by working code, capturing what the emulator actually depends on. It cites the primary library; it does not replace it. When chip-level facts (Z80, 6502, 6510, 68000, VIC-II, ULA, Paula, SID, AY-3-8912) need updating, the primary library is the first port of call.

Full layered model, citation direction, and drift triggers at [`../../decisions/shared-hardware-reference-canon.md`](../../decisions/shared-hardware-reference-canon.md).

## Session start

Before writing code, state what lane the session serves:

- **Spectrum launch-hardening** — regression gates, validation, capture reliability, and any residual accuracy/scope debt in [`docs/status/outstanding-work.md`](docs/status/outstanding-work.md).
- **Best-in-class campaign work** — staged reference-class campaigns per `../../decisions/emu198x-best-in-class.md` and the [best-in-class programme](https://github.com/emu198x/docs/blob/main/plans/2026-07-03-best-in-class-programme.md) in the [`emu198x/docs`](https://github.com/emu198x/docs) repository.
- **Engineering-frontier work** — additional systems, catalogue progress, shared infrastructure, validation corpus work, and cross-machine improvements.

Flag genuinely out-of-roadmap work before expanding scope. Roadmap tiers live at [`knowledge/decisions/product-roadmap.md`](knowledge/decisions/product-roadmap.md).

## Clock

1. The master oscillator drives the loop. Not the CPU. Not the ULA. The crystal.
2. The ULA decides every half-cycle whether the CPU's clock runs. The CPU ticks only when the ULA allows it. Its display work (fetches, pixels, border, `/INT`) must match a per-half-cycle model exactly but need not be stepped every half-cycle; see [`knowledge/decisions/schedule-idle-work-on-the-master-clock.md`](knowledge/decisions/schedule-idle-work-on-the-master-clock.md).
3. Contention = the CPU's clock slot is skipped. No extra ticks. No catch-up logic.
4. One clock, everything derives. `hc` is the only time counter.

**Drift triggers.** If you find yourself writing `for _ in 0..tstates_per_frame`, STOP — you're wrong. No extra ticks inside bus calls. No catch-up logic.

Scheduling a device's next change as an event, computing its state from master-clock timestamps, and sleeping it until an access wakes it are allowed on every machine when the result is identical. Catching a device up before the CPU reads it is not. See [`knowledge/decisions/schedule-idle-work-on-the-master-clock.md`](knowledge/decisions/schedule-idle-work-on-the-master-clock.md).

## CPU

5. The Z80 is a half-cycle signal-level state machine. No instruction-level abstraction. *Other CPUs we add* (6502, 68000, 6809, …) tick at *their* evidence-backed native observation granularity (one clock period for the current 6502 and 68000 cores) — but always cycle-accurate, never instruction-accurate. `Cpu68000::tick` is one modelled CPU clock period; four calls make up its minimum bus cycle.
6. **Model hardware signals and timing accurately.** Interface shape is free; the model must preserve the machine's observable address, data and control signals, bus ownership, contention, DMA and interrupt timing at its evidence-backed granularity. Public pin fields, Bus traits, callbacks and method-call memory access are all allowed when they preserve that behaviour. An API shape alone neither proves accuracy nor justifies rejecting an implementation. See [`knowledge/decisions/cpu-bus-interface.md`](knowledge/decisions/cpu-bus-interface.md).
7. Each MStep sequence is a static array. Execute is 0 half-cycles.
8. Conditional instructions: Execute BEFORE the conditional steps (RET cc, CALL cc, DJNZ).

## ULA

9. ULA as trait — one implementation per variant. No parameterisation across families.
10. UlaEngine holds shared rendering. Contention is variant-specific, lives in the wrapper.
11. The ULA renders to a palette-indexed `u8` framebuffer. RGBA conversion is a separate stage. This is a ULA-family choice (and the Game Boy PPU shares it), **not** a fleet-wide pipeline rule — most video chips, including the VIC-II, VIC-I, NES PPU, TMS9918, Sega VDP and the Atari chips, render straight to ARGB32. See [`knowledge/decisions/framebuffer-pixel-format.md`](knowledge/decisions/framebuffer-pixel-format.md) for the convention and why per-chip choice is fine.

## Memory

12. Memory is a separate trait from the ULA. `is_contended(addr)` is a memory concern.
13. ROM writes are silently ignored. No panics, no logs.

## Audio

14. Beeper + tape EAR are mixed into the speaker level. AY is a separate channel.
15. The AY uses a /8 internal prescaler. Bresenham downsampling, not floating-point.

## Testing

16. Tom Harte, ZEXDOC, ZEXALL, and FUSE tests are integrated from day one.
17. Screen rendering tests verify pixel-level accuracy without visual inspection.
18. Boot tests verify each variant reaches its menu with screen content.

## Quality

19. No `.unwrap()` in library code. Runner code may panic on setup failures.
20. No stub implementations. Every chip does what the silicon does.
21. Accuracy is foundational, not retrofitted. If it's wrong, fix it now.

## File handling

22. **Loaded source files are immutable.** The emulator never writes back to a path it loaded from via `load_file` or any equivalent. Snapshots, tapes, and disk images are preservation-grade artifacts; the canonical TOSEC/WoS dump is the version nobody touched.
23. In-memory modifications stay in memory across the session, and are persisted *only* via the save state format (`~/.emu198x/saves/<family>/*.state`). Disk-controller writes (WD1793, µPD765A) mutate the in-RAM `DiskImage`, never the file on disk.
24. Exporting modified state to a foreign format (`.z80`, `.sna`, `.tap`, `.tzx`, `.dsk`, `.edsk`) always writes to a *new* user-chosen path. There is no `Save` vs `Save As` distinction — both are `Save As`, and overwriting the loaded source is not a code path that exists.

## Code reuse

Rules 25 to 29 covered porting from the pre-rewrite archives and are retired; their numbers are not reused. The archives they named are gone, and the frozen `Emu198x-Older/` and `Emu198x-Oldest/` trees are reference only.

30. **Promote cross-machine functionality to the highest layer that fits.** When you add a capability to one machine, ask whether other machines would want it. If it generalises with no machine-specific knowledge, implement it once in the shared layer — the shell's `DebugTarget` + `register_*_tools` for debug/MCP verbs, a `common-{family}` crate within a family, or a `runtime-{family}` for a within-family concern — not in a per-system binary. Per-system code is reserved for genuinely chip- or architecture-bound behaviour (Amiga copper/Exec/library walks, NES PPU palette/OAM/nametable dumps). Port I/O and AY register watches were once on that list and are now shared tiers behind `PortIoTarget` and `WatchTarget`, registered from the machine profile — see [`knowledge/decisions/tools-follow-the-machine-spec.md`](knowledge/decisions/tools-follow-the-machine-spec.md). **When you find a per-system tool re-implementing a generalisable verb, elevate the richness *up* and let the per-system copy collapse onto it — converge up, never down by deleting the richer behaviour.** The shared tier should be the *richest* version, not the lowest common denominator. The tell that this rule was skipped: the same shape hand-rolled independently in two binaries — the NES and the Amiga each separately grew a per-step PC trace, raw instruction `bytes` in disasm, and run-until-memory-change, none of which needed CPU-specific knowledge. See [`knowledge/decisions/debug-surface-tiers.md`](knowledge/decisions/debug-surface-tiers.md) (shared `DebugTarget` vs bespoke), [`knowledge/decisions/runtime-internal-shape.md`](knowledge/decisions/runtime-internal-shape.md), and the umbrella [`../../decisions/`](../../decisions/) within-family layering.

## Planning

31. **Agree the approach before a new feature or a behaviour change.** Settle the design with the user first; unwinding a wrong design costs more than the pause. Small, well-specified fixes go straight to code.

## Reference emulators

32. **Never do accuracy or timing work on a system without a reference emulator.** A vendored, authoritative emulator under `198x/emulators/<system>/` is a *prerequisite* for changing chip/CPU/timing behaviour — not an optional cross-check. If none exists for the system in hand, **stop and clone one** (canonical, readable, licence-compatible; e.g. VICE for Commodore, b-em for the BBC, Stella for the 2600, Elkulator for the Electron) and record it in that system's `INDEX.md` before touching code. Reasoning the fix out from the datasheet and first principles is the last resort, for when no reference can be obtained at all. **Drift trigger:** if you're about to deduce a frame length, cycle count, register-bit meaning, or interrupt behaviour from the spec alone — STOP and consult the reference emulator. The pattern of wins is consistent (VICE gave the PET frame outright; b-em's `acia.c` fixed the BBC `>` prompt; Stella caught a bad 2600 WSYNC change).

## Releases

33. **Shipping commits use conventional-commit prefixes.** Use `feat:` for new behaviour and `fix:` for corrected behaviour. `cliff.toml` supplies the release filters and bump policy; [`scripts/prepare-release.py`](scripts/prepare-release.py) and the [`Maintain release` workflow](.github/workflows/maintain-release.yml) apply it. The [release decision](knowledge/decisions/releases-are-cut-from-commits-not-packages.md) replaced release-plz. This preserves the locked [versioning milestones](knowledge/decisions/versioning-milestones.md): binaries stay 0.x; published libraries have independent versions and API-stability milestones. **Drift trigger:** before writing a bare-verb commit title such as "Add" or "Fix", determine whether it ships behaviour and use the appropriate prefix. The convention is required even when the change does not trigger a release.

## Machine crates

34. **Each machine has its own machine crate.** Two machines never share a `machine-*` crate, however similar their boards are, and each has its own `machine_id` in [`docs/status/systems.toml`](docs/status/systems.toml). Shared hardware lives in a `common-*` or chip crate that both depend on, never in one machine's crate. Any hardware difference makes a distinct machine, however subtle: a different chip or chip revision, a PAL or NTSC board (chip, crystal, strap or diode), added or removed hardware, or a different board layout. Only the RAM fitted on the same board, a ROM revision, the case, or an add-on is a profile of one machine. Families still share a runtime and ship as one emulator. See [`knowledge/decisions/each-machine-has-its-own-machine-crate.md`](knowledge/decisions/each-machine-has-its-own-machine-crate.md). **Drift trigger:** if you're about to add a model, region or board variant to a machine crate, `match` on model or region inside one, or make one `machine-*` crate depend on another, STOP.

## Knowledge

Knowledge layer at `knowledge/` (decisions in `knowledge/decisions/`, index at `knowledge/index.md`). The SessionStart hook surfaces this content automatically. See [[project-knowledge-layer]] for capture conventions and [[kb-architecture]] for the three-layer model.
