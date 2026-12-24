# Original Atari ST v1 states

Captured from `c6cb0da7173db46d6ba3557ae38b8b82e3543f42` before extraction,
using the project-written synthetic TOS in
`crates/runtime-atari-st/tests/common/mod.rs`. No commercial firmware is
included. TOS stays external to the existing v1 save format.

Each of four model/clock configurations has colour and monochrome captures.
States include a partial native field, active raster and YM2149 sound, held
keyboard/mouse/joystick input, and two mounted discs with different write
protection. Each `.output` encodes three records of elapsed CPU clocks, full
`CapturedFrame` and audio sample bits, followed by the final complete runtime
snapshot. The runtime's board baseline tests compare direct execution,
re-encoding and the first restored fields against these original bytes.

Capture mode refuses to overwrite differing data. A deliberately corrupted
continuation must fail the same comparator. Monitor replacement and reset
also check disc contents, write protection and the supplied TOS.

## Re-captured for the 68000 interrupt sample point

The 68000 now takes interrupts at the final prefetch, through its input
synchronizer (`decisions/motorola-68000-interrupt-sample-point.md`).
That changes the guest CPU's registers and counters in all eight cases, so those saves
differ from the originals. Every picture, audio sample bit and clock in every
field is still byte-identical to the original output, on the direct and the
restored path, and the original states still restore and re-encode
byte-exactly in the v1 layout.

The originals here are not regenerated. `interrupt-sample-point.txt` lists each
changed save as `<case> <length> <FNV-1a 64>` of its complete bytes in the
version-2 layout, before the 68000's interrupt level history joined it:
`.state` is the freshly built specimen's save, `.final` the save after the
direct continuation and `.restored-final` the save after the restored one. A
save not listed must still match its original in the v1 layout, and a
listed save must not. Run the board baseline test with
`EMU198X_SAMPLE_POINT_CAPTURE` set to print the line for a changed save.

Re-captured: `atari-1040st-ntsc-colour` (final, restored-final, state); `atari-1040st-ntsc-mono` (final, restored-final, state); `atari-1040st-pal-colour` (final, restored-final, state); `atari-1040st-pal-mono` (final, restored-final, state); `atari-520st-ntsc-colour` (final, restored-final, state); `atari-520st-ntsc-mono` (final, restored-final, state); `atari-520st-pal-colour` (final, restored-final, state); `atari-520st-pal-mono` (final, restored-final, state).

They were captured again for the YM2149's extra cycle on each access, which
moves the CPU within the frame. With that cycle switched off, all 24 lines
match their previous values.
