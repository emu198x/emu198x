# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- Give the CoCo its own save layout. The memory snapshot drops the Dragon 64's
  three reserved slots and the ACIA crystal remainder, and `CocoHardwareModel`
  serialises as `Coco` = 0 and `Coco64k` = 1. Saves written by `emu198x-dragon`
  are refused.
- Types take CoCo names: `DragonState` is `CocoState`, `DragonCore` is `CocoCore`,
  `DragonHardwareModel` is `CocoHardwareModel` (variants `Coco` and `Coco64k`),
  `DragonKey`, `DragonKeyboard`, `DragonBoard` and `DragonHardware` likewise, and
  the `DRAGON_*` constants are `COCO_*`. The DragonDOS controller and the
  PC-Dragon snapshot types keep their Dragon names. Saves are unchanged.

### Added

- Begin as a copy of `emu198x-common-dragon` 0.53.3, still carrying the Dragon
  hardware and the Dragon's type names until the CoCo split removes them.

### Removed

- Take out the cassette recorder (`CassetteRecording`, `CassetteDacRun` and the
  `CocoCore` and `CocoState` accessors for it). It only ever sampled the Dragon
  models, so a CoCo never filled it.
- Take the Dragon 32 and Dragon 64 out: the 64's ROM select, mode ROM and 6551
  ACIA with its serial queries and the `emu198x-mos-acia-6551` dependency, the
  `Dragon32`, `Dragon64Compat` and `Dragon64Mode` models, the Dragon boards'
  identities and the Dragon keyboard layout (`MatrixKey::from_dragon_key`).
  `DragonState::new` now builds an NTSC CoCo. Saves are unchanged: the CoCo
  models keep their wire values and the Dragon 64's places in the save layout
  stay, always empty.
