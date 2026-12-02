# The Amstrad CPC family moves to its own repository

The next batch of #1999 after the single-machine families. The TZX and DSK
adapters moved out of this workspace in #2425, so nothing the CPC uses is
unpublished any more. The Spectrum goes later: it shares that unblocking, but
its crates are changing several times a day, and extracting them mid-stream
would strand that work.

| Crate today | Published as | Notes |
|---|---|---|
| `common-amstrad-cpc` | `emu198x-common-amstrad-cpc` | gains the CDT adapter as `cdt` |
| `machine-amstrad-cpc464` | `emu198x-machine-amstrad-cpc464` | |
| `machine-amstrad-cpc664` | `emu198x-machine-amstrad-cpc664` | |
| `machine-amstrad-cpc6128` | `emu198x-machine-amstrad-cpc6128` | |
| `runtime-amstrad-cpc` | `emu198x-runtime-amstrad-cpc` | |
| `format-amstrad-cpc-cdt` | — | folds into `emu198x-common-amstrad-cpc::cdt` |

Five library crates. The binary (`emu198x-amstrad-cpc`) stays in the suite
release and, like `emu198x-fleet-web`, takes the published runtime
(`workspace-shape.md`, § Amendment 2026-11-02). Family repositories are the
exception to the one-crate rule (§ Amendment 2026-12-01).

## Why the CDT adapter folds into the common crate

`format-amstrad-cpc-cdt` has no layout of its own: a CDT is a TZX, whose
layout is `format198x-tzx`, and the adapter is the CPC's reading of it, TZX
spans scaled by 40/35 for the 4 MHz clock. The format-layouts decision makes
an adapter a feature of the crate whose types it produces, but this one is
CPC-specific, so it can't join `emu198x-tape-playback`'s `tzx` feature.
`emu198x-common-amstrad-cpc` already holds the tape input and depends on
`emu198x-tape-playback`, so the adapter becomes its `cdt` module and the
family has no `format-` crate. Decided 2026-12-02. The Spectrum's equally thin
`format-sinclair-zx-spectrum-tzx` folds into its common crate the same way
when that family moves.

## Before starting

- `emu198x-shell` 0.44.6 is on crates.io (Publish crates run 46864008593 on
  2026-12-02), so the hold in step 1 doesn't block a pending shell.

## Steps

### 1. Publishable names here (one PR)

- Each library crate takes its `emu198x-` name and its own version, starting
  from the workspace's 0.48.8, with `publish = true`, as #2409 did for the
  single-machine families. Directories follow the names; the binary,
  `emu198x-fleet-web` and the status registry follow the renames.
- `crates/format-amstrad-cpc-cdt/src/lib.rs` moves (`git mv`) to
  `crates/emu198x-common-amstrad-cpc/src/cdt.rs`, behind `pub mod cdt`. The
  common crate takes `emu198x-tape-playback` with `features = ["tzx"]`, its
  CDT test and the runtime call `emu198x_common_amstrad_cpc::cdt`, and
  `format-amstrad-cpc-cdt` leaves the workspace.
- **Verified by:** every package downstream of the six crates
  (`emu198x-amstrad-cpc`, `emu198x-apple`, `emu198x-fleet-web` with
  `amstrad-cpc`) gives the same named test results before and after, the CDT
  tests now under `cdt::tests`; `cargo package --locked` packages and
  verify-builds all five.
- **Hold:** from this merge until step 4, don't dispatch `Publish crates`.
  It would create the five from here, and their first versions should come
  from the family repository (step 3).

### 2. Extract (one recipe PR)

- A `scripts/extract-repos.toml` entry, `amstrad-cpc`, carrying
  `test-data/amstrad-cpc/` (the board-split and save baselines), the two CPC
  synthetic ROMs with `build-synthetic-firmware.py`, and
  `crates/format-amstrad-cpc-cdt/` so `cdt.rs` keeps its history.
- The nightly `cpc-fixtures` job's library half moves with the crates as a
  `corpus` entry: one job over the four library crates with
  `--include-ignored`, the `cpc-fixtures` artifact and its eight
  `EMU198X_CPC_*` variables. `extract-repo.py` generates one crate and one
  test target per corpus entry today, so it gains a `crates` list and a
  whole-package run, with tests.
- `nightly-accuracy.yml` here keeps the job for the binary alone
  (`-p emu198x-amstrad-cpc`) after step 4.
- Then, as for the chips: create `emu198x/amstrad-cpc`, `--verify`, coverage
  measured without a corpus to set the floor, `--push`, skeleton PR merged
  when green, the lockfile committed.

### 3. First publish (Steve)

- A token publish of each crate from the family repository's `main`, in
  dependency order (`common`, the three machines, then `runtime`), dry run
  first and 429s waited out, then a trusted publisher per crate: repository
  `emu198x/amstrad-cpc`, workflow `release-plz.yml`.
- **Verified by:** each crate is on crates.io with a
  `.cargo_vcs_info.json` naming a commit on the repository's `main`, and
  release-plz passes there (an extracted repository whose crates first
  published from here fails it until it releases once).

### 4. Switch here (one PR)

- The binary and `emu198x-fleet-web` take the runtime from crates.io; the
  five crates leave `crates/` and the workspace; the recipe entry goes; the
  nightly job narrows to the binary.
- `docs/status/systems.toml` records the three boards' `machine_repository`,
  and the status page is regenerated.
- **Verified by:** the same named test results as before step 1 for every
  downstream package; `check_registry.py`, `render_status.py --check` and
  `check-published-crates.py` pass; `nightly-accuracy.yml` dispatched on the
  branch matches `main`, and the family repository's own nightly passes.

### 5. Publish hold ends

- `Publish crates` can run again once step 4 has merged.
