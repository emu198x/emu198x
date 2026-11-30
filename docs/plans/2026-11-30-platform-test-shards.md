# Platform tests: sharded, nightly and on release

Resolves #2339: the Windows workspace suite ran out of its 45-minute job
limit, and macOS was close behind.

## Measured, 25 November (the last complete `main` run)

| | Compile | Run tests | Test binaries |
|---|---|---|---|
| macOS | 9.4 min | 32.1 min | 1,426 |
| Windows | 8.3 min | 30.9 min | 1,426 |

`cargo test --workspace` runs the binaries one after another, so the time
is serial execution, not compilation. The longest single binary is about
4 minutes, so the work divides well.

## Decision (Steve, 2026-11-30)

The full macOS and Windows suites leave the per-merge path. They run
nightly, on demand, and on the release pull request (`release/next`), so a
platform-only regression shows up within a day and cannot ship. `main`
keeps the shared workflow's `cargo check` on both.

## Design

- **`ci.yml`:** the shared `rust` job gets `platform-test: false`, so its
  macOS and Windows jobs only check the workspace.
- **`platform-tests.yml`:** four shards per platform, each running
  `collect_evidence.py --shard I/4` with the Linux shards' build settings.
  Shard 1 also runs the doctests.
- **One `Platform tests` job** merges each platform's results with
  `--merge`, which refuses a missing or repeated shard, disagreeing binary
  lists, or any binary that didn't run. It fails unless every shard passed.
  On ordinary pull requests it is skipped, which GitHub counts as passing,
  so it can be a required check without holding them up.

What the change keeps, from #2339's list: every test target and doctest
(the collector discovers them all, and the merge proves each ran), the
assertions, the per-binary fixture-skip logs, and default native stack
sizes (nothing sets `RUST_MIN_STACK`).

## Steps

1. Add the workflow with a temporary `push` trigger on its own branch, and
   run it. Check: all eight shards finish inside the limit, and both merges
   pass and list 1,426 binaries per platform.
2. Negative control: point one platform's merge at three of its four shard
   results. Check: it fails, naming the missing shard.
3. Remove the temporary trigger, set `platform-test: false` in `ci.yml`,
   and merge.
4. Maintainer: add `Platform tests` as a required check, so the release
   pull request can't merge without it.
