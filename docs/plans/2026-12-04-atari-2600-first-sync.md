# Let an Atari 2600 cartridge reach its first video field

While checking Emu198x #412, the 4 KiB NTSC Chopper Command cartridge stopped
at 119,472 ticks with `NoFrame` and the native CLI had nothing to capture.
The same core emits its first real field in the second bounded attempt.
The 16 KiB overdump is four exact copies of the clean ROM and behaves
identically during this replay.

1. In `crates/common-atari-2600/src/lib.rs`, exercise a synthetic 6507
   program that delays VSYNC past two nominal fields, then emits one.
   Check NTSC and PAL before changing the deadline.
2. Give a newly started Atari 2600 up to four nominal fields of elapsed
   time to reach its first VSYNC boundary. Keep the two-field budget for
   later requests and keep a timeout distinct from a completed field.
3. Run the common, runtime and native CLI tests. Replay the clean cart
   and its repeated dump in the patched CLI and compare captured frames.
   The 16-in-1 multicart decoder is separate.

## Results

The synthetic NTSC test first failed at 119,472 colour clocks. The
patched test reaches one real field on both NTSC and PAL. A cartridge
that never pulses VSYNC reaches the startup cap with no frame, and a
second request still has the ordinary two-field cap.

The first Chopper Command field arrives at 208,908 colour clocks.
Both dumps produce the same frame-120 PNG, SHA-256
`3237e485c79ba15aaaa82e140d52b9181bfbca115c50783450a2ee6d7f318005`.
The common, runtime and native CLI suites pass 112 tests with three
existing ignored checks. Clippy passes for all common-crate targets.
