# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Removed

- The Tandy CoCo hardware models: `DragonHardwareModel::CoCo` and `CoCo64k`,
  `MatrixKey::from_coco_key`, and the `CoCo1` and `CoCo2` board identities.
  They live on in `emu198x-common-tandy-coco`.

### Changed

- First release under the `emu198x-common-dragon` name. Until now the crate was
  `common-dragon`, versioned with the Emu198x suite and unpublished.
