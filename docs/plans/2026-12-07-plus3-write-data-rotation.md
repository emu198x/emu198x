# Measure the initial Spectrum +3 Write Data search

This is Spectrum launch-hardening for #2520. Use the existing nine-sector
generator and a fresh temporary writable copy for each reference run.

1. Add a reference probe beside `test-data/spectrum/plus3-read-id-rotation/mame-read-data.lua`.
   Measure request and result timing with the same motor delays and check the
   written sector or rejected command through the controller ports.
2. Reproduce the experiment in a +3 runtime example. Verify the in-memory
   payload and unrelated sectors, and compare the source checksums.
3. Record matches and disagreements under `test-data/spectrum/plus3-read-id-rotation/`.
   Before changing the controller, verify the search boundary, write protection,
   and native save-state requirements from the replay.
4. In the controller's `src/lib.rs` and `src/read_id.rs`, reuse the spindle search for the first standard MFM Write Data sector. Keep write protection, write cadence and in-memory mutation at the existing boundaries. Verify the two-index timeout and aborts without a write.
5. In the runtime's `src/snapshot.rs`, write +3 v25 and keep the v20, v22, v23 and v24 readers. Verify source-media identity, pending-search restore, and a stock-ROM save, clear and reload using the released controller.
