# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- First release under the `emu198x-machine-oric-atmos` name. Until now the crate was
  `machine-oric-atmos`, versioned with the Emu198x suite and unpublished.

## [0.2.0](https://github.com/emu198x/emu198x/releases/tag/machine-oric-atmos-v0.2.0) - 2026-06-04

### Added

- Oric Atmos boots to BASIC
- 6502 group on the shared debug tools (8 machines + Atari 800XL)
- *(oric-atmos)* port machine + binary + gated boot smoke

### Fixed

- *(6502)* move items before the test module (clippy items_after_test_module)

### Other

- *(release)* independent per-machine versioning, baseline 0.2.0
- rustfmt the workspace clean
