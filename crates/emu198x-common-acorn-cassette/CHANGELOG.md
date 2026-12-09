# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- The `uef` feature (off by default) reads and writes UEF cassette images as
  `TapePulse` streams, in the `uef` module. It replaces the unpublished
  `format-acorn-uef` crate.

### Changed

- First release under the `emu198x-common-acorn-cassette` name. Until now the crate was
  `common-acorn-cassette`, versioned with the Emu198x suite and unpublished.
