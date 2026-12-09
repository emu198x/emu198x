# Original Dragon and CoCo version-2 continuations

Captured from the original machine/runtime at `796fde9e0`, before extracting
board owners. The recipe lives in `emu198x-runtime-dragon/src/board_baseline_tests.rs`;
the explicitly ignored capture helper requires a new output directory in
`EMU198X_DRAGON_BOARD_CAPTURE`. Ordinary replay always requires these files.
All firmware, guest code and media are project-owned synthetic inputs.

The CoCo's fixtures have moved to `test-data/tandy-coco/boards-v1/`: its
frames and audio moved unchanged, and its states were recaptured in the CoCo's
own save format. `emu198x-runtime-dragon` replays only the `dragon32`,
`dragon64` and `dragon64-native` files. It also checks that it rejects the
two CoCo saves in `foreign/`, which are the old `coco1.state` and
`coco2.state` that this emulator wrote when it still ran the CoCo.

The Dragon profiles and a Dragon 64 native-mode case each include the
whole initial envelope, whole continued envelope, all pixels/dimensions/
timestamps of three emitted native frames, and all float audio sample bits.
The guest configures PIA lines and drives the DAC. Captures include keyboard
and joystick state, SAM/CPU phase after partial stepping, mounted synthetic
CAS/VDK media and Dragon 64 ACIA input. Prior host audio is drained before the
snapshot. Both original live execution and restored execution must match.

- `dragon32.after.state`: SHA-256 `7616ae3fedf6d257ba188d916a6704b7e6ce33bd44d8795d53e77b8845a7d402`
- `dragon32.audio`: SHA-256 `454598ef03e9ef2cd102ff9003262092e9fd5710e407ce8c2db03f2d0a1e79ba`
- `dragon32.frames`: SHA-256 `75e832f59aaff779c1e46e8ed5c8682538df71fec8a2d293bf07221a9d49d2a9`
- `dragon32.state`: SHA-256 `ee1bb9dbb2e6843758764c9cbac430a21fb116e4e215de66a610948aea25110e`
- `dragon64-native.after.state`: SHA-256 `2b3a6ed58b1f8764e96cffb7cccc2541349529c96de7e3664699af2c1ce2066b`
- `dragon64-native.audio`: SHA-256 `454598ef03e9ef2cd102ff9003262092e9fd5710e407ce8c2db03f2d0a1e79ba`
- `dragon64-native.frames`: SHA-256 `75e832f59aaff779c1e46e8ed5c8682538df71fec8a2d293bf07221a9d49d2a9`
- `dragon64-native.state`: SHA-256 `4c9c009d93e591a4feb0f9de1872bfb080a033177732b05c342152ad46e2eae3`
- `dragon64.after.state`: SHA-256 `736419a9640d2bfac21b19f6ba18f0e3ccf33a46a7213a9894693700abfd37bf`
- `dragon64.audio`: SHA-256 `454598ef03e9ef2cd102ff9003262092e9fd5710e407ce8c2db03f2d0a1e79ba`
- `dragon64.frames`: SHA-256 `75e832f59aaff779c1e46e8ed5c8682538df71fec8a2d293bf07221a9d49d2a9`
- `dragon64.state`: SHA-256 `85d8d6b0204f49699fd96f5c37fa8fc370e337062f84fe1ae9c71be8a4a972fe`

`control.rom` freezes the original synthetic input, including its obsolete
reset vector. The recipe loads its own guest through the existing program
loader before executing, so it does not fetch that vector. Current board
boot tests use the corrected `$8000` vector in the shared synthetic firmware.

- `control.rom`: SHA-256 `6ed1b1d1007c23d4d3d7e45d1669d9f9945c15c024138a8cc0242598342af293`

- `foreign/coco1.state`: SHA-256 `3c7f64d03d0b79798d059d8d450324c5dffbba28554dd0c721dc163bd5cda26a`
- `foreign/coco2.state`: SHA-256 `7668baf44eeabeb32ff3d3cf08f4475363adc107bcd5aa4116805c8e0363b798`

The two `foreign/` files are CoCo saves, kept only to prove this runtime
refuses them. They retain mounted VDK state, because the old loader accepted
that undeclared slot. The matching `.after.state`, `.frames` and `.audio`
files are no longer here.
