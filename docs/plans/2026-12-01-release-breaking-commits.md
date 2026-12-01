# Recognise unscoped breaking changes in release-plz

1. Reproduce the old and corrected filters with local release-plz update on
   the same fixture history. Require a breaking change to bump the fixture
   and ordinary maintenance to leave it alone.
2. Qualify `release-plz.toml` in Format198x and WD1770. Check project CI and
   confirm the config-only commit uses the `ci` prefix.
3. Fix the extracted-repository template in `scripts/extract-repo.py` and
   cover the emitted config in `scripts/test_extract_repo.py`.
4. Check every repository named by emu198x/emu198x#2398 and the sibling issue
   list against its default branch. Apply the verified substitution only to
   configurations still using the old rule. Check every changed TOML file
   and observe the PR checks before reporting rollout status.

## Replay results

Release-plz 0.4.3 ran `update` against a local copy of a fixture crate
at 0.1.0. Each case changed the crate and used the same registry manifest.

| Filter | Commit subject | Result |
|---|---|---|
| Previous | `feat!: replace the API` | Stayed at 0.1.0 |
| Corrected | `feat!: replace the API` | Proposed 0.2.0 |
| Corrected | `chore: maintain the API` | Stayed at 0.1.0 |

The extraction test also fails with the previous template on `feat!:`,
`fix!:`, and a scoped subject missing its colon.
