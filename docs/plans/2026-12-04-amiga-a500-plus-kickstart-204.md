# A500+ PAL Kickstart 2.04 boot

- Boot the private 37.175 ROM on the A500+ full-ECS PAL profile. Compare the insert-disk screen with Copperline on the same profile and record both captures in the golden image process.
- Add an A500+ row to `crates/runtime-commodore-amiga/tests/golden_matrix.rs` with a ROM identity, CPU/boot assertions and the unmasked 752 × 572 frame. Check it at the chosen field count and make sure absent firmware and a wrong frame fail in required mode.
- Register the ROM in `test-data/commodore/amiga/closure-assets-v1.json` and run the same row in the existing Amiga evidence workflow with the verified private corpus.
