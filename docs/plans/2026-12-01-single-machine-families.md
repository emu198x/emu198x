# Single-machine families move to their own repositories

The first batch of #1999 after the chip layer finished. Seven families, each
one machine (with NTSC and PAL boards where it has them), each depending only
on crates already on crates.io: the platform crates, published chips and
`emu198x-test-skip`. None has a nightly corpus job.

| Family | Library crates today | Board-split data |
|---|---|---|
| Oric Atmos | `machine-oric-atmos`, `runtime-oric-atmos` | — |
| Jupiter Ace | `machine-jupiter-ace`, `runtime-jupiter-ace` | — |
| Mattel Aquarius | `common-`, `machine-`, `machine-…-pal`, `runtime-mattel-aquarius` | `test-data/mattel-aquarius/board-split-v4` |
| Memotech MTX | `machine-memotech-mtx`, `runtime-memotech-mtx` | — |
| Tatung Einstein | `machine-tatung-einstein`, `runtime-tatung-einstein` | — |
| Spectravideo SVI-328 | `common-`, `machine-…-ntsc`, `machine-…-pal`, `runtime-spectravideo-svi-328` | `test-data/spectravideo/split-v7` |
| Sord M5 | `common-`, `machine-…-ntsc`, `machine-…-pal`, `runtime-sord-m5` | `test-data/sord-m5/split-v5` |

That is 20 library crates. Each family's binary (`emu198x-<family>`) stays
here in the suite release and, like `emu198x-fleet-web`, takes the published
runtime (`workspace-shape.md`, § Amendment 2026-11-02). Family repositories
are the exception to the one-crate rule (§ Amendment 2026-12-01).

## Before starting

- `emu198x-shell` 0.44.4 is on crates.io. The seven runtimes ask for it
  (`workspace = true`), and `cargo package` can't resolve them until it is
  published. The suite release doesn't publish crates; the manual `Publish
  crates` workflow does. Done on 2026-12-01 (run 46663510388), which also
  published the pending `emu198x-esp-at-modem` 0.48.8 and `emu198x-win-menu`
  0.46.3.

## Steps

### 1. Publishable names here (one PR)

- Each library crate takes its `emu198x-` name (`crate-naming.md`) and its
  own version, starting from the workspace's 0.48.8, with `publish = true`,
  as `6dd940dfe` did for the Atari 7800. Directories follow the names.
- The binaries and `emu198x-fleet-web` follow the renames.
- **Verified by:** each family's, its binary's and `emu198x-fleet-web`'s tests
  (with that family's feature) give the same named results before and after;
  `cargo package --locked` packages and verify-builds all 20.
- **Hold:** from this merge until step 5, don't dispatch `Publish crates`.
  It uploads every publishable crate absent from crates.io, so it would
  create the 20 from here, and their first versions should come from the
  family repositories (step 3). Suite release PRs are unaffected: they don't
  publish crates.

### 2. Extract (one recipe PR, seven repositories)

- Seven `scripts/extract-repos.toml` entries, carrying each family's board
  data and the `test-data/synthetic-firmware` files its tests read.
- Per repository, as for the chips: create `emu198x/<family>`, `--verify`,
  coverage measured without a corpus to set the floor, `--push`, default
  branch `main`, skeleton PR merged when green.

### 3. First publish (Steve)

- crates.io only allows Trusted Publishing for crates that exist, so each
  crate's first version needs a token: `cargo publish -p <crate>` from the
  family repository's `main`, in dependency order (`common-`, `machine-`,
  then `runtime-`). Publishing from there rather than from here makes each
  crate's first `.cargo_vcs_info.json` point at its own repository, so no
  second "provenance" release is needed. This differs from the Atari 7800,
  which first published from here.
- The new-crate rate limit applies: a `--dry-run` pass first so a failure
  doesn't spend a slot, then wait out each 429.
- Then a trusted publisher per crate: repository `emu198x/<family>`,
  workflow `release-plz.yml`.
- **Verified by:** each crate's version is on crates.io and its
  `.cargo_vcs_info.json` names a commit on its repository's `main`.

### 4. Switch here (one PR)

- The seven binaries and `emu198x-fleet-web` take the runtimes from
  crates.io; the 20 crates leave `crates/` and the workspace; their recipe
  entries go.
- `docs/status/systems.toml` records each moved board with
  `machine_repository`, and the status page is regenerated.
- **Verified by:** the same named test results as before step 1 for every
  package downstream of the 20; `check_registry.py`,
  `render_status.py --check` and `check-published-crates.py` pass; the suite
  release's dry run still builds the seven binaries.

### 5. Publish hold ends

- `Publish crates` can run again once step 4 has, because the 20 are no
  longer in this workspace.

## Not in this batch

- Families with a format crate still in-tree, the Spectrum and CPC (TZX and
  DSK adapters, `2026-12-01-format-adapters-move-in.md`), and the 68k families,
  which move last.
