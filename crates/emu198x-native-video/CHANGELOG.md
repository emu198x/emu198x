# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.48.0](https://github.com/emu198x/emu198x/compare/emu198x-native-video-v0.47.0...emu198x-native-video-v0.48.0) - 2026-12-16

### Changed

- No code changes. The crate no longer has development dependencies on the
  Spectrum, C64, NES and Amiga runtimes, whose validation programs have moved
  to a crate of their own. One of those dependencies took a breaking version,
  which gave this release its number.

## [0.47.0]

### Changed

- **Breaking:** moved to wgpu 31. The crate re-exports `wgpu`, so code that
  reaches wgpu through `emu198x_native_video::wgpu` now gets wgpu 31 and must
  follow its changes, such as the new `TextureDescriptor`
  field `texture_binding_view_dimension`.

## [0.2.0](https://github.com/emu198x/emu198x/releases/tag/emu198x-native-video-v0.2.0) - 2026-06-04

### Other

- *(release)* independent per-machine versioning, baseline 0.2.0
- Open Emu198x for public release
- CRT filter: port CRT-Lottes (single-pass beam-spread + aperture mask)
- CRT filter: drop triad mask, add phosphor bloom + vignette
- CRT filter: Smith Ch 16 luminance + chroma bleed + Q3 saturation
- add native presentation filters
- add shared wgpu presenter
