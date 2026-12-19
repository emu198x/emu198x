# A family releases its own emulator

**Status: agreed with Steve on 2026-12-09.** Steps 1 to 4 are done: the CPC's
first release from `emu198x/amstrad-cpc`, 0.62.0, was published, signed and
notarised on 2026-12-17, and Homebrew upgrades to it. Row 6 settled on
2026-12-18: the site's downloads page is the list. Step 5 is under way: the
decision is amended, and the Dragon was the first family to send its binary
after, releasing 0.66.0 from `emu198x/dragon` on 2026-12-18. The Tandy CoCo
followed, releasing 0.67.0 from `emu198x/tandy-coco` on 2026-12-19.

`workspace-shape.md` (§ Amendment 2026-11-02) keeps each family's binary in
the suite release until a shared family release workflow exists in
`198x-workflows`, covering the five platforms, Apple signing and
notarisation, source locks and Homebrew, and has been proven on one family.
This is that workflow, proven on the Amstrad CPC, whose libraries already
live in `emu198x/amstrad-cpc`.

The point: a fix to one family ships from that family's repository, without
building, signing and qualifying the other 34 binaries.

## What a suite release does today

Every `emu198x-*` binary gets its own archive per target, a `.sha256`, a
source-lock receipt and a Homebrew formula. They all go into one GitHub
release, tagged `vX.Y.Z`, from one hand-edited cargo-dist 0.34.0 workflow
(`release.yml`). So the artefacts are already per binary. What is shared is
the trigger, the version and the scripts.

## What stands in the way

| | Obstacle | Proposal |
|---|---|---|
| 1 | The release scripts live in this repository's `scripts/` and read this workspace: `source_lock.py`, `publish-github-release.py`, `test-linux-packages.py`, `smoke-package.sh`, `ci/apt-install.sh`, `ci/dist-apt-packages.py`. | They move to `198x-workflows` with their tests. The reusable workflow checks them out at its own version. This repository calls the same workflow, so there is one release path, not two. |
| 2 | Every Linux archive carries `emu198x-gtk-window`, which is unpublished and built only here. | Publish it, with its own version. The workflow installs a pinned version with `cargo install --locked` in place of `scripts/build-gtk-window.sh`. |
| 3 | The binary takes the suite's version, and `maintain-release.yml` tags one `v*` for everything. Family repositories version each crate with release-plz. | The binary keeps `publish = false` and gets its own version in the family repository, released by release-plz with a tag of its own (`emu198x-amstrad-cpc-vX.Y.Z`), as Asm198x's binary is. Library crates there keep `git_tag_enable = false`, so only the binary's tag starts a release. |
| 4 | The six Apple secrets are repository secrets on `emu198x/emu198x`. `HOMEBREW_TAP_TOKEN` is already an organisation secret, but limited to selected repositories. `198x-workflows` is in a personal account, so a caller can't `inherit` any of them. | The six Apple secrets become organisation secrets on `emu198x`, limited to selected repositories, and each family repository is added to them and to the tap token as it moves. The caller passes each by name. |
| 5 | The formula `emu198x-amstrad-cpc.rb` is already in `emu198x/homebrew-tap`, written by suite releases. | The binary's first family version is above the suite's at the time, so the formula never goes backwards. The same change that adds the binary to the family removes it from this workspace, so only one repository ever writes the formula. |
| 6 | The site's download matrix and the installer journeys read the suite release's manifest, and a suite release is the one page that lists every download. | The site's downloads page is the one list. It reads each family's release from the repository the registry names (`release_repository` in `docs/status/systems.toml`), and the journeys pin exact archive URLs, so nothing needs an index manifest. A suite release's notes link to that page in place of cargo-dist's install sections (`downloads-url`). |
| 7 | `test_source_lock.py` and `test_release_homebrew.py` parse `release.yml` by job name. | They move with the scripts and test the reusable workflow's text instead. |

## Steps

Each is its own pull request, and each leaves releases working.

### 1. The suite calls a shared workflow

- `198x-workflows` gains `binary-release.yml` (`workflow_call`): plan, build
  per target with signing, notarisation and source locks, qualify the Linux
  packages, publish the GitHub release, then publish the formulae and
  announce. It is this repository's `release.yml`, with the scripts beside
  it.
- This repository's `release.yml` becomes a caller.
- **Verified by:** a dispatch run on `main` (which builds and qualifies but
  doesn't publish) produces the same asset names as the last suite release,
  and every archive's receipt verifies. Then one real suite release through
  it.

### 2. Publish the GTK window

- `emu198x-gtk-window` takes its own version and is published. The workflow
  installs it by version. It is in `emu198x/platform` since 2026-12-17.
- **Verified by:** the published source is the source this repository last
  built, and the package smoke test passes on both Linux targets. This plan
  first asked for a byte-identical program. That can't hold: an installed crate
  is compiled from another path, with its own lockfile.

### 3. Secrets (Steve)

- The six Apple secrets become organisation secrets, limited to
  `emu198x/emu198x` and `emu198x/amstrad-cpc`. The tap token, which is one
  already, gains `emu198x/amstrad-cpc`.
- **Verified by:** step 4's dispatch run signs and notarises.

### 4. The CPC binary moves

- `crates/emu198x-amstrad-cpc` moves to `emu198x/amstrad-cpc` with its
  history (`extract-repo.py`), takes the platform crates from crates.io,
  and gets its own version, one minor above the suite's.
- That repository gains the dist settings for one binary and a caller of
  `binary-release.yml`. Its nightly takes back the binary's half of
  `cpc-fixtures`.
- Here, the binary leaves the workspace and the registry records where it
  releases from. The suite release still builds and publishes the binaries
  that remain.
- **Verified by:** the binary's tests give the same named results in the
  family repository as here; a release there publishes five archives with
  receipts, signed and notarised on macOS; `brew upgrade emu198x-amstrad-cpc`
  takes the new version on macOS and Linux; and the site's download links
  for the CPC resolve.

### 5. Amend the decision, then every family

- `workspace-shape.md` records that binaries now move with their families.
- From then on a family moves whole: steps 1 to 4 of
  `2026-12-09-remaining-families.md`, with the binary in the same
  extraction. Families that have already moved send their binaries after.

## What stays here

The hosts that span families:
`emu198x-apple`, `emu198x-fleet-web`, `emu198x-catalogue` and the web
players. A suite release then builds those alone, and its notes link to
the downloads page for every family's emulator.

## Decided

- **Signing secrets** are organisation secrets every repository can read, not
  copies in each one (changed on 2026-12-17 from a list of named repositories).
  A family's `release.yml` sets `require-release-secrets`, because a secret it
  can't read arrives empty and the release would be unsigned.
- **Each binary continues from the suite's version**, so Homebrew sees an
  upgrade and no formula's version is handled by hand.
- **The downloads page lists every download**, not a suite release
  (changed on 2026-12-18 from an index release). A list in release notes
  would go stale whenever a family released, and the site already reads each
  family's own release.
