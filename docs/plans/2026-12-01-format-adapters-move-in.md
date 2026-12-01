# Format adapters move into the crates they feed

Carries out [`workspace-shape.md`](../../knowledge/decisions/workspace-shape.md)
§ Amendment 2026-12-01. Two unpublished crates here bind a published
Format198x layout to emulator types, and both the Spectrum and CPC families
use them, so neither family can move (#1999) while they stay:

| Crate here | Binds | To | Tests | Commits |
|---|---|---|---|---|
| `format-tzx` | `format198x-tzx` 0.1 | `emu198x-tape-playback`'s `TapeSpan`s | 30 | 47 |
| `format-amstrad-dsk` | `format198x-amstrad-cpc-dsk` 0.1 | `emu198x-nec-upd765a`'s `DiskImage` | 7 | 58 |

Each becomes an optional feature of the crate whose types it produces:
`emu198x-tape-playback`'s `tzx` and `emu198x-nec-upd765a`'s `dsk`. Each
repository still publishes one crate, and Format198x stays dependency-free.

Their public surface is small: `tzx_to_stream`, and `parse` and
`encode_extended`. Users here are `format-amstrad-cpc-cdt`,
`format-sinclair-zx-spectrum-tzx`, `common-amstrad-cpc` (tests),
`runtime-amstrad-cpc` and `runtime-sinclair-zx-spectrum`.

## Before starting

- The last chip batch's switch has merged, so this workspace takes
  `emu198x-tape-playback` from crates.io. The `tzx` feature can't land in a
  crate this workspace still builds from `crates/`.

## Steps

### 1. `tzx` feature in emu198x/tape-playback

- **History:** carry `crates/format-tzx/src/lib.rs`'s 47 commits into the
  repository as `crates/emu198x-tape-playback/src/tzx.rs` with
  `git filter-repo` (following its 2026-08-15 promotion from
  `format-sinclair-zx-spectrum-tzx`), so `git log --follow` and blame keep
  working, as every extraction has. If the rebase-only merge refuses that
  history, copy the file instead and name the source commit in the commit
  body.
- **Files:** `crates/emu198x-tape-playback/Cargo.toml` (optional
  `format198x-tzx = "0.1"`, `tzx = ["dep:format198x-tzx"]`, docs.rs
  `all-features = true`); `src/lib.rs` (`#[cfg(feature = "tzx")] pub mod
  tzx;`); `src/tzx.rs` (the moved code, now `use crate::…` for its own
  spans); `CHANGELOG.md` and `README.md` (the feature).
- **CI:** `.github/workflows/ci.yml` sets `all-features: true` and
  `coverage-args: --all-features`, so Clippy, the tests and the coverage floor
  all see the module.
- **Verified by:** `cargo test --workspace --all-features` runs the 30 moved
  tests; `cargo check --no-default-features` still builds without
  `format198x-tzx`; coverage with all features meets the floor. One check
  that can fail: CI's coverage job log shows the `tzx` tests running.
- **Release:** a `feat:` PR, so release-plz proposes it; merge the release PR.

### 2. `dsk` feature in emu198x/nec-upd765a

- Same shape: `crates/format-amstrad-dsk/src/lib.rs`'s 58 commits become
  `crates/emu198x-nec-upd765a/src/dsk.rs` behind `dsk =
  ["dep:format198x-amstrad-cpc-dsk"]`, with `all-features` CI.
- **Verified by:** the 7 moved tests run under `--all-features`; the crate
  builds without the feature; coverage meets the floor.
- **Release:** as step 1.

### 3. Switch this workspace (one PR)

- `format-amstrad-cpc-cdt` and `format-sinclair-zx-spectrum-tzx` depend on
  `emu198x-tape-playback` with `features = ["tzx"]` and call
  `emu198x_tape_playback::tzx::tzx_to_stream`.
- `common-amstrad-cpc`, `runtime-amstrad-cpc` and
  `runtime-sinclair-zx-spectrum` depend on `emu198x-nec-upd765a` with
  `features = ["dsk"]` and call `emu198x_nec_upd765a::dsk::{parse,
  encode_extended}`.
- `crates/format-tzx` and `crates/format-amstrad-dsk` leave the workspace.
- **Verified by:** every package downstream of the two adapters gives the
  same named test results before and after, as the chip batches did
  (#1998). `nightly-accuracy.yml`, which holds the Spectrum tape jobs and
  `cpc-fixtures`, runs on the branch by `workflow_dispatch` and passes as it
  does on `main`.
  `scripts/check-published-crates.py` passes.

### 4. Records

- #1999's "Spectrum still waits for the DSK adapter" line goes; the Spectrum
  and CPC families are unblocked.

## Afterwards, separately

- `format198x-tzx` 0.2.0 is out; this workspace and the moved module still
  take 0.1. Upgrading is its own change in emu198x/tape-playback, after the
  move, so a behaviour difference can't hide inside it.
