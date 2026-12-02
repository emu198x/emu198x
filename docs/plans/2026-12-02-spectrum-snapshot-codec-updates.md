# Update the Spectrum snapshot codecs

1. In the Z80 adapter's `src/lib.rs`, add an SLT fixture with a RAM marker. Run it against the current lockfile to confirm the load fails.
2. In the SNA adapter's `src/lib.rs`, check that trailing data and mismatched copies of a 128K bank produce errors. In the SZX adapter's `src/lib.rs`, check that a short Z80R chunk produces an error.
3. Update `Cargo.toml` in each of the three `crates/format-sinclair-zx-spectrum-{z80,sna,szx}` adapters and update `Cargo.lock`. Run the three adapter suites and any available runtime snapshot fixtures.
