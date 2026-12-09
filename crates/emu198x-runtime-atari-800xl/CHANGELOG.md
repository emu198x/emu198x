# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- First release under the `emu198x-runtime-atari-800xl` name. Until now the crate was
  `runtime-atari-800xl`, versioned with the Emu198x suite and unpublished.

### Added

- XEX program media with ordered segment loading and INIT/RUN execution

## [0.2.0](https://github.com/emu198x/emu198x/releases/tag/runtime-atari-800xl-v0.2.0) - 2026-06-04

### Added

- 6502 group on the shared debug tools (8 machines + Atari 800XL)
- Atari 800XL keyboard input
- *(parity)* Atari 5200 / 7800 / 800XL operational parity

### Other

- *(release)* independent per-machine versioning, baseline 0.2.0
- rustfmt the workspace clean
