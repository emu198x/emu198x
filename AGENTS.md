# Emu198x

> Read [`PRINCIPLES.md`](PRINCIPLES.md) first. [`MANIFESTO.md`](MANIFESTO.md) is why the project exists.

Multi-platform retro emulator (Rust workspace). Flagship repo of the local `Emu198x/` org container and one of the sibling projects under the `198x/` umbrella; see [`../../AGENTS.md`](../../AGENTS.md) for umbrella context and cross-project rules.

## Binding constraints

Read **[RULES.md](RULES.md)** before writing any code. It holds the binding constraints — clock model, CPU model, hardware signal/timing accuracy, session-start anchors, drift triggers. `RULES.md` is the entry point for this project; this file is a pointer.

## Hardware reference layering

Hardware reference is layered. Published primary sources are the source of truth: datasheets, manuals, service guides and period magazines. The project holds them, with multi-source explanations built on them, in a private reference library that is not part of this repository and is never cited by path. This project keeps no hardware notes of its own; its architectural decisions are in [`decisions/`](decisions/) and cite the published source by name, as [`decisions/cite-published-sources-by-name.md`](decisions/cite-published-sources-by-name.md) requires. The layering itself is set by the umbrella's shared-hardware-reference-canon decision.

## Where things live

- [`RULES.md`](RULES.md) — binding constraints
- [`decisions/`](decisions/) — binding architectural decisions
- [`processes/`](processes/) — verification and survey procedures
- [`docs/`](docs/) — the status pages CI renders and checks
- [`emu198x/docs`](https://github.com/emu198x/docs) — project documentation: testing policy, architecture,
  plans, handoffs, and the archive. A separate repository.
- [`crates/`](crates/) — Rust workspace

For cross-project knowledge spanning Emu198x and Code198x, see [`../../AGENTS.md`](../../AGENTS.md) and [`../../decisions/`](../../decisions/). For personal cross-cutting knowledge, see `~/knowledge/`.
