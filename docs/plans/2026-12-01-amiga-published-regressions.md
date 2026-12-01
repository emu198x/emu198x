# Keep the Amiga regression runner working after chip extraction

1. Run `scripts/verify-amiga-regressions.sh` at the Amiga cutover commit.
   Confirm that Cargo rejects workspace test selection for published Autoconfig
   because it needs dev-dependencies. Run that crate's own locked manifest to
   verify all 17 tests are available there.
2. Update `scripts/verify-amiga-regressions.sh` to locate all twelve extracted
   packages in locked Cargo metadata and run the existing test selections with
   their published manifests. Keep the in-workspace machine and runtime suites.
3. Update `scripts/test_verify_amiga_closure.py` for the manifest-based runner.
   Run the closure unit tests and the full regression wrapper. Check that all
   six named published integration targets and all twelve chip libraries ran.
