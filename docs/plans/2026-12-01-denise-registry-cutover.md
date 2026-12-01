# Use the published Denise crates in Emu198x

1. Compare the in-tree chip files to the packages on crates.io and verify
   the new package versions carry the standalone repository's source.
2. Switch the Amiga manifests and workspace lockfile to those versions.
   Remove the copied crate directories and the completed extraction entry.
3. Keep the Amiga closure's Denise library checks by running the locked
   registry sources. Compare before-and-after named regression results.
4. Run the published-crate gate and the extraction and closure harness tests.
