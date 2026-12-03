# Spectrum npm release version

1. Use the qualified release version already selected in `.github/workflows/publish-npm.yml`. Keep publishing from the release tag.
2. In `crates/emu198x-spectrum-web/scripts/build-npm.sh`, require a valid release version for publishing and use the version emitted by wasm-pack for a local build. Remove the separate version from the crate manifest.
3. Check that missing and invalid release versions fail before the build. Build and pack with the genuine 48K ROM and a release version, verify the npm manifest, then run the shared BASIC package replay. Verify the first qualified release on npm before closing #2463.
