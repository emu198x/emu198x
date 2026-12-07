# Measure Spectrum +3 Read Data between sectors

1. Add an ordered-ID option to `test-data/spectrum/plus3-read-id-rotation/make_track.py`. Verify the existing images keep their identities and the changed layouts move IDs and payloads together.
2. Extend `mame-read-data.lua` and `crates/runtime-sinclair-zx-spectrum/examples/read_data_rotation.rs` to observe the last byte of sector 1, the first byte of sector 2, and the result phase. Match every payload byte and all seven result bytes.
3. Compare adjacent IDs, interleaving, an index crossing, and a missing second ID on MAME and the released controller. Use the initial single-sector replay and a deliberately wrong expectation as controls. Record the results and the boundary of any proposed controller change in `READ-DATA.md`.
4. In the controller's `src/lib.rs` and `src/read_id.rs`, start a search at the current spindle phase after a clean sector when the next ID is on the same side. Reuse the initial search's matching and two-index timeout without repeating head load. Qualify the adjacent, interleaved and wrapped IDs, the missing ID, and the old byte schedule for hosts which omit the motor input.
5. In the Spectrum runtime's `src/snapshot.rs`, write v24 for the +3 and keep readers for v20, v22 and v23. Test a restore in the wait for the next sector and qualify the stock ROM and replay with the published crate.
