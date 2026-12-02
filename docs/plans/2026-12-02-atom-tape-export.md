# Acorn Atom cassette export destination

1. Build the headless Atom binary and record a known RAM payload through the stock ROM. Reproduce the current `--save-tape` overwrite with a disposable existing destination. Pin it with a stock-ROM regression in `crates/emu198x-acorn-atom/tests/variants.rs`.
2. Route the Atom's explicit `--save-tape` destination through the shared new-file writer in `crates/emu198x-acorn-atom/src/app.rs`.
3. Run the same command against an existing file and a new path. Verify the existing bytes survive and a fresh stock-ROM Atom loads the entire payload from the export. Run Atom tests, formatting, and Clippy. Push a single pull request.
