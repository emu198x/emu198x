# Changelog

## [Unreleased]

### Changed

- Bump Atari ST postcard snapshots to version 3 for the 68000's interrupt
  level history; versions 1 and 2 still load
- Bump Atari ST postcard snapshots to version 2 for the 68000's prefetch
  interrupt latch; version 1 still loads, with no latched level

### Added

- The Atari ST runtime: the 520ST and 1040ST, PAL and NTSC, on a colour or
  monochrome monitor, with TOS as required firmware. Two floppy drives
  taking `.st` and `.msa`, exportable in either form; keyboard, mouse and
  joystick input; a postcard snapshot envelope; queries; and 68000 debug
  primitives.
