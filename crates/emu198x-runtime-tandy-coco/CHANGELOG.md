# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- Give the CoCo its own save format. A save starts with the marker `TCOCO` and
  version 1, drops the Dragon 64 mode ROM, and records `Model` as `Coco1Ntsc` = 0
  or `Coco2Ntsc` = 1. Saves written by `emu198x-dragon` are refused, with a message
  saying they came from the Dragon's emulator. So are Dragon saves.
- Types take CoCo names: `DragonRuntime` is `CocoRuntime`,
  `DragonSessionQueryProvider` is `CocoSessionQueryProvider`, and `Model` variants
  are `Coco1Ntsc` and `Coco2Ntsc`. Saves, profile ids and query paths are unchanged.

### Added

- Begin as a copy of `emu198x-runtime-dragon` 0.53.3, still covering every
  Dragon and CoCo board until the CoCo split.
