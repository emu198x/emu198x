# Chip extraction: pilot and batches

Finishes layer 2 of [`workspace-shape.md`](../../knowledge/decisions/workspace-shape.md)
§ Amendment (#1998): the 39 repositories still queued in
[`scripts/extract-repos.toml`](../../scripts/extract-repos.toml). Every crate in
the queue is already on crates.io, published from this workspace, so no move
needs a new crate name.

## Pilot

The five chips rehearsed on 2026-11-25 (#1998 comments), end to end, before
any batch:

| Repository | Crates |
|---|---|
| `sony-spc700` | `emu198x-sony-spc700` |
| `sony-s-dsp` | `emu198x-sony-s-dsp` |
| `nintendo-s-ppu` | `emu198x-nintendo-s-ppu` |
| `konami-scc` | `emu198x-konami-scc` |
| `ricoh-rp5c01` | `emu198x-ricoh-rp5c01` |

The remaining 34 follow in batches grouped by family, so each flagship switch
touches one family's machines.

## Steps per repository

1. **Create** `emu198x/<name>`: public and empty.
   Check: `gh repo view` shows no commits.
2. **Extract and verify**: `scripts/extract-repo.py <name> --verify`.
   Check: fmt, Clippy and tests pass in `target/extract/<name>`, and
   `cargo llvm-cov` in that directory, with no corpus staged, meets the
   floor the skeleton's `ci.yml` sets. The recipe's floors were not all
   measured that way: the SPC700's 99% assumed its corpus, and CI measured 27%.
3. **Push**: `--push` sends `main` and `extract/skeleton`. Set the default
   branch to `main` straight away; an empty repository takes the first branch
   pushed, which is how `intel-8255` ended up defaulting to the skeleton.
   Check: `gh repo view --json defaultBranchRef` is `main`.
4. **Skeleton PR** `extract/skeleton` → `main`: merge when CI is green, then
   delete the branch.
5. **Trusted Publisher** (maintainer, crates.io settings): for each crate, add
   repository `emu198x/<name>` with workflow `release-plz.yml`.
   **Corpus store** (maintainer, if the repository has a nightly corpus job):
   the `ACCURACY_CORPORA_TOKEN` secret and `ACCURACY_CORPORA_REPO` variable.
   Without them the nightly preflight fails every night, as it has in
   mos-6502, zilog-z80 and sharp-lr35902 since they moved on 2026-10-28.
   A corpus that ran in the flagship's nightly job moves with its crate;
   one that ran nowhere gets a job and a store asset, as the SPC700 did.
6. **First standalone release**: a patch above the newest published version,
   prepared with `release-plz set-version` and a changelog entry, as in
   emu198x/zilog-z80#3. Automated preparation fails on extraction-history
   commits that predate the workspace root; don't rewrite the history.
   Check: crates.io shows the version, and its archive's
   `.cargo_vcs_info.json` points at the new repository's commit.
7. **Switch the flagship** (one PR per batch): depend on the standalone
   versions, delete the in-tree crates, drop their `extract-repos.toml`
   entries and any `nightly-accuracy.yml` jobs that moved with them.
   Check: the named machine tests give the same passes and ignores as before
   the switch, and `scripts/check-published-crates.py` passes.

## Gate

No machine's test suite or accuracy corpus result changes (#1998). A
corpus that only runs privately is reported as not run, not as passing.

## Known traps

- A crate published from the flagship after extraction (as the 2026-11-30
  Clippy fix did for the S-PPU, 0.1.2) moves the version the standalone
  release has to exceed. Re-check the registry before step 6.
- The flagship and the new repository must not both publish the crate. Step
  7 removes it from the flagship, so its release stops publishing it.
- Byte-exact fixtures need their `.gitattributes` rules. The S-PPU's oracle
  goldens lost theirs in the pilot and had to get it back by PR;
  `extract-repo.py` now carries every rule under a moving crate or its data,
  which covers the YM2610, YM2413 and YM2612 goldens still queued.
