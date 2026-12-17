# Decision: releases are cut from commits, not from packages

**Date:** 2026-08-18
**Status:** ACTIVE (amended 2026-12-15 and 2026-12-17)
**Applies to:** how a version is decided and a release PR is opened
**Supersedes:** the release-plz configuration removed in this change

## The decision

The next version is computed from the conventional commits since the last tag,
by git-cliff, and applied by `scripts/prepare-release.py`. There is no
package-oriented release manager in this repo.

### One-off producer-receipt release — 2026-10-16

Steve explicitly approved preparing suite patch 0.34.2 to publish the producer
source-lock controls from #1782. This is a one-off exception to computing the
next version solely from conventional commits: the changes are CI-only, so the
normal filters correctly leave the computed version at 0.34.1. The new release
provides build-time receipts without retroactively claiming proof for old
archives. It changes no emulator behaviour or independently versioned library.

Use the existing version setter, fixed remote `release/next` branch and normal
checked release/publication pipeline. Keep the commit filters unchanged.
Preparation is approved; merging the checked release PR still needs explicit
publication approval. After publication, reconcile public archives, executables
and sidecars against the actual producer evidence. The normal commit-derived
version policy resumes after this one release.

release-plz is removed: `release-plz.toml`, its 29 `[[package]]` entries, and
the pinned fork it was installed from.

## Why

This repo is one suite, one version, one changelog. All 215 crates carry
`version.workspace = true`, so there is exactly one version number and no
per-package versions to compute. release-plz reasons in packages, which is a
dimension that does not exist here.

Almost all of the tool had already been switched off to fit. Publishing,
tagging, GitHub releases and the changelog were disabled in `release-plz.toml`;
the tag was hand-rolled shell in the workflow; the changelog was git-cliff.
What remained was one job — decide the next version — supported by 29 hand-kept
package entries, a 52-line idempotency script, and a build of
`structured-world/release-plz` pinned to a commit, for a fix whose upstream PR
(release-plz#2789) is still open.

That one remaining job is what failed. `git_tag_name = "v{{ version }}"` is a
single suite tag shared by every package, so release-plz resolved "latest
release of `emu198x-amstrad-cpc`" to `v0.2.3` — a tag cut an hour before that
crate was written — checked out a worktree at it, and errored because the
package was not there.

Every run failed from 2026-08-15 to 2026-08-18. Because the changelog step then
sat *after* it in the same job, the release PR silently froze two days behind
with 5 entries against a range of 21. One failure, two casualties, one of them
unreported.

## Why not patch it

Cutting v0.3.0 unblocked it — the new tag contains the crate — but only that
instance. **Any crate added after a tag reproduces it exactly**, because the
shared tag makes release-plz believe every package existed at the last release.
This repo adds machine crates routinely.

The three problems were not independent:

- a fork of an unmerged upstream PR,
- a hand-maintained list that must be updated with every new machine,
- a tag model that mis-resolves any crate newer than the last release.

Each exists to make a package-oriented tool serve a repo with one version.
Fixing them individually means maintaining all three indefinitely.

## What replaced it

- `scripts/prepare-release.py` — computes the next version via
  `git-cliff --bumped-version`, sets the workspace version, and rewrites the
  intra-workspace dependency requirements when the caret range moves.
- The `Maintain release` workflow — tags the suite version, then prepares the
  next release PR.

The requirement rewrite is the non-obvious part, and it is real work release-plz
was doing. All 634 intra-workspace path dependencies request the current version
as a caret range, which admits a patch bump but not a minor one:

```
error: failed to select a version for the requirement `commodore-agnus-ocs = "^0.2.0"`
candidate versions found which didn't match: 0.3.0
```

It fires only when the compatible base moves, so it is a no-op for a patch
release. v0.3.0 was cut by hand because this script was not yet merged, which is
how the requirement was discovered rather than predicted.

## Decisions inside the replacement

**Bump policy is config, not code.** `cliff.toml`'s `[bump]` sets
`breaking_always_bump_major = false`, because git-cliff's default turns the
first `fix!:` after 0.2.3 into **1.0.0**. Measured, not assumed. A 1.0 is a
statement about the project, not a fact about one commit.

**A fixed release branch.** `release/next`, not `release/v{version}`. Naming
the branch after the version means a later `feat!:` computes a different
version, opens a second PR, and orphans the first — which still carries a bump
for a release that will never happen. One branch, retitled when the computed
version moves.

**On push to main, not on dispatch.** A manual dispatch cannot rot unnoticed,
which argued for it; but a release that depends on remembering to ask for one
does not happen. The always-current PR is the reminder, and the failure it had
before is now visible rather than silent.

**Tagging still gates the version computation.** `release-pr` genuinely
`needs: [tag]`, with no `if: always()`: the next version is computed from
commits *since the last tag*, so tagging must have happened or it measures from
the wrong point. That is the opposite of the changelog job it replaces, whose
dependency on release-plz only looked real — see
[`a-gate-nobody-runs-is-a-silent-gate.md`](a-gate-nobody-runs-is-a-silent-gate.md).

## Drift triggers

- "Just add the new crate to `release-plz.toml`" — there is no such file, and
  the hand-maintained list is one of the reasons why.
- "Bring back release-plz for per-package versions" — the independently
  versioned crates have their own repositories now, and release-plz runs there
  (§ Amendment 2026-12-17). The suite version stays with git-cliff.
- "Name the release branch after the version" — see *a fixed release branch*.
- "Let git-cliff pick the bump with its defaults" — that declares 1.0 on the
  next `fix!:`.
- Adding `if: always()` to `release-pr` — it would compute the version from the
  wrong tag.

## Amendment 2026-12-17: no crate is released from here

The seven crates of the amendment below now live in
[`emu198x/platform`](https://github.com/emu198x/platform), which releases them
with release-plz. The suite takes them from crates.io like every family
repository does, and `publish-crates.yml` and `release-plz.toml` are gone. So
this repository has one release, one version and one release pull request
again, and the amendment below is history.

`emu198x-esp-at-modem`, the last publishable crate here, moved to
[`emu198x/esp-at-modem`](https://github.com/emu198x/esp-at-modem) the same day.

## Amendment 2026-12-15: release-plz for the independently versioned crates

The drift trigger above said to revisit this decision if crates stopped all
sharing the workspace version. That happened on 2026-11-02, when the six
platform crates (`emu198x-shell`, `-ui`, `-native-video`, `-pointer`,
`-win-menu`, `-app-icon`) took their own versions so the family repositories
could take them from crates.io. `emu198x-test-skip` had done the same on
2026-10-24.

Those seven were versioned by hand and published by a manually dispatched
`publish-crates.yml`. A CI check failed any change to one of them that kept
its version, but it left the bump, the changelog entry and the dependants'
requirements to whoever made the change. It also ignored manifests, so a
dependency-only change passed and was never published.

**The decision.** `publish-crates.yml` now runs release-plz through the
family's shared workflow, as every extracted repository does. `release-plz.toml`
turns releases off for the workspace and on for those seven crates only.
release-plz picks each bump with cargo-semver-checks, writes each crate's
changelog, updates the requirements of the crates that depend on it, and
publishes on merge of its release PR. The suite's version, changelog and tag
are unchanged: git-cliff and `maintain-release.yml` still own them.

**Why the 2026-08 failure doesn't recur.** That failure came from one suite
tag shared by every package. Here release-plz makes no tags at all, and finds
a crate's last release by comparing it with its published copy on crates.io.
A crate added after a suite tag is not in the list, so it is never considered.

**No tags, no GitHub releases.** `release.yml` starts the cargo-dist build on
any tag with a version in it, so a per-crate tag would build and qualify the
whole suite. The suite's Releases page is where people download Emu198x, and a
crate release would become its "latest".

**The workflow keeps its name.** crates.io Trusted Publishing matches
`publish-crates.yml`, so the release-plz caller lives in that file rather than
a new `release-plz.yml`.

`scripts/check-published-crates.py`, `scripts/publishable-crates.py` and
`scripts/check-crates-io-user-agent.py` are removed; release-plz does their
work, and the workflow they checked no longer calls crates.io itself.

This is transitional: the remaining crates are moving to their own
repositories, and the platform crates are expected to follow.

## What this does not solve

`RELEASE_PLZ_TOKEN` keeps its name: it is a repository secret, and renaming it
means creating a new one. The name is now a historical artefact.

Whether the tag fires cargo-dist still depends on that token being a PAT, since
tag pushes made with `GITHUB_TOKEN` do not trigger other workflows. That was
true before and is unchanged.
