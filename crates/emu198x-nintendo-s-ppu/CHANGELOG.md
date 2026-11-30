# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.2] - 2026-11-30

### Changed

- Background, window and colour-math register writes iterate their arrays
  rather than indexing them, for Rust 1.100's Clippy. No change in behaviour.

## [0.1.1] - 2026-11-03

### Added

- `has_valid_memory_layout()`: checks restored VRAM, OAM and frame-buffer
  sizes before a machine installs a saved state.

### Added

- The SNES S-PPU1 (5C77) and S-PPU2 (5C78) picture processor pair, stepped
  one dot at a time and checked against ares's PPU. First release, at 0.1.0.
  Until now the crate was versioned with the Emu198x suite and unpublished.
