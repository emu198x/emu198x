# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- First release under the `emu198x-runtime-nintendo-game-boy` name. Until now the crate was
  `runtime-nintendo-game-boy`, versioned with the Emu198x suite and unpublished.

## [0.2.0](https://github.com/emu198x/emu198x/releases/tag/runtime-nintendo-game-boy-v0.2.0) - 2026-06-04

### Other

- *(release)* independent per-machine versioning, baseline 0.2.0
- Open Emu198x for public release
- Tree housekeeping: project relocation paths + Cargo.lock
- Post-track tidy: rustfmt sweep + motorola-68000 doc accuracy
- directed-test passes across the runtime family
- Split Game Boy runtime into queries / snapshot / input modules
- persist battery save sidecars
- add native apu channel controls
- Refresh Game Boy documentation status
- Add Game Boy skipped boot profiles
- Improve Game Boy mooneye baseline
- add mooneye sweep and close timer reload coverage
- pass phase 2 verification gates
- fix phase 2 verification harness
- add phase 2 verification harness
- normalize family profile layout and game boy contract
- Add runtime-nintendo-game-boy: Game Boy at the host boundary
