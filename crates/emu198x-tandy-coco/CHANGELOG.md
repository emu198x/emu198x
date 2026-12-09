# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- Save states use the CoCo's own format. A save written by `emu198x-dragon` no
  longer loads, and says so.

### Added

- Begin as a copy of `emu198x-dragon` 0.53.3. It runs the Tandy CoCo 1 and
  CoCo 2 only, defaults to the CoCo 2, and reads its ROMs from
  `EMU198X_TANDY_COCO_ROM_DIR` or `~/.emu198x/roms/tandy-coco`, with no
  fallback to the Dragon's directory.
