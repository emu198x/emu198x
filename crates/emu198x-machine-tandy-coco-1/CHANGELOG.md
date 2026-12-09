# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Changed

- The CoCo 1 board's saved state follows the CoCo's own save layout. Saves written by
  `emu198x-dragon` are refused.
- First release under the `emu198x-machine-tandy-coco-1` name. Until now the crate was
  `machine-tandy-coco-1`, versioned with the Emu198x suite and unpublished.
- Types take CoCo names: the board alias `Dragon32` is `Coco1`, and the re-exported
  common types and `DRAGON_*` constants carry `Coco`/`COCO_` names.
