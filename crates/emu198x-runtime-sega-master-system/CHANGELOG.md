# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- First release under the `emu198x-runtime-sega-master-system` name. Until now the crate was
  `runtime-sega-master-system`, versioned with the Emu198x suite and unpublished.

### Added

- Persist changed Master System cartridge SRAM beside the ROM as a 32 KB `.sav` file

### Changed

- Advance live-machine snapshots to version 6 so cartridge SRAM survives save-state round trips; version 5 predates SRAM machine state
- Advance live-machine snapshots to version 3 and rehydrate the Z80 walker sequence before resumed execution; version 2 cannot preserve accepted interrupt response identity

## [0.2.0](https://github.com/emu198x/emu198x/releases/tag/runtime-sega-master-system-v0.2.0) - 2026-06-04

### Added

- Z80 group on the shared debug tools (9 machines + Sord M5)
- *(sms)* operational parity — runtime crate, MCP server, shell-backed script

### Other

- *(release)* independent per-machine versioning, baseline 0.2.0
- rustfmt the workspace clean
