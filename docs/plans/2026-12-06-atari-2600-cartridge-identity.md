# Atari 2600 cartridge identity (#412)

1. Hash the local TOSEC Junior Console sets and Chopper Command images. Compare their layout against Stella's properties, the MAME software list, and the actual dump contents before choosing any override.
2. Reproduce the wrong layout through `common-atari-2600/src/cartridge.rs` from the public loader. Add an exact-image rule only for a confirmed dump whose layout Emu198x can represent. Test the original bytes, a changed byte and an independent banked image.
3. Verify the affected Atari 2600 packages and the cartridge's observable boot against the correct dump. Record image hashes and the remaining scope of #412 without committing media.

## Evidence

- The clean NTSC Chopper Command ROM matches the 4 KiB `a26_rom` entry in
  MAME's Atari 2600 software list. Its CRC-32 is `1dfa64df`.
- The TOSEC 8 KiB `[p][o][Choplifter]` image (CRC-32 `35d4fb49`) and the
  16 KiB `[o1][possibly 4-in-1]` image (CRC-32 `b46a0257`) consist of two
  and four byte-identical copies of that NTSC ROM. The 8 KiB filename says PAL,
  but its contents match the clean NTSC ROM.
- The public loader originally returned `[Ua, F6]` for these images. After
  normalization, both use the full plain 4 KiB ROM window and match the clean
  image's timing and visible output at boot. Modified dumps still go through
  ordinary mapper detection.
- The four 64 KiB Junior Console sets match Stella's `16IN1` entries by
  MD5 (`1862fca4f98e66f363308b859b5863af`, `715dd9e0240638d441a3add49316c018`,
  `0d6b974fe58a1bdd453600401c407856`, `7f525b07bc98080cc8950f7284e52ede`).
  Each is sixteen distinct 4 KiB slots. Stella selects a slot before
  constructing the cartridge. Supporting that selector remains part of #412.

To reproduce the boot comparison, set `EMU198X_ATARI_2600_CHOPPER_FIXTURES`
to a directory containing `clean.a26`, `double.a26` and `quad.a26` with
the dumps identified above, then run:

```sh
cargo test --release --locked -p common-atari-2600 --test chopper_command_overdumps -- --ignored
```
