# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- First release under the `emu198x-nintendo-nes-cartridge` name. Until now the crate was
  `nintendo-nes-cartridge`, versioned with the Emu198x suite and unpublished.

## [0.2.0](https://github.com/emu198x/emu198x/releases/tag/format-nintendo-nes-ines-v0.2.0) - 2026-06-04

### Other

- *(release)* independent per-machine versioning, baseline 0.2.0
- Open Emu198x for public release
- Fix more clippy lints from Rust 1.95.0
- Split NES iNES file into per-mapper modules
- Improve NES MMC5 audio and IRQ accuracy
- Add first-pass NES MMC5 mapper support
- Add NES VRC2a and Action 53 mappers
- Expand NES mapper and runtime coverage
- support mapper 34 NINA variant
- add Camerica mapper support
- add BxROM mapper support
- add AxROM mapper support
- add MMC3 mapper support
- add CNROM mapper support
- add MMC1 mapper support
- add UxROM mapper support
- Add fresh NES headless runtime path
