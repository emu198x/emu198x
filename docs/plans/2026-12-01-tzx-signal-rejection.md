# Refuse unsupported TZX signal blocks

1. Move `crates/format-tzx/Cargo.toml` and `Cargo.lock` to the released
   parser. Reproduce silent omission by putting unsupported signal between
   audible blocks in the adapter test.
2. Report unsupported signal blocks from `crates/format-tzx/src/lib.rs`.
   Verify supported playback, valid metadata, structural errors and tapes
   with unusual header versions alongside the four rejected signal IDs.
3. Run the adapter tests, Clippy and formatting, then open the PR for #2400.
