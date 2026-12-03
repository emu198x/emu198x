# Amiga floppy drive sounds

- Keep the approved WinUAE recordings byte for byte under the GPL Amiga runtime and record their upstream paths and credits. Verify the WAV format and compare the files with FS-UAE.
- In `runtime-commodore-amiga/src/drive_sounds.rs`, play clicks, motor startup and loops, and disk insertion for DF0 through DF3. Observe the mechanism's existing step counter, motor and disk state on the emulated 48 kHz output clock. Mix after the Paula filter, in the stream used by the window and capture. Keep playback phase as presentation state.
- Wire `--drive-sounds` into the Amiga launcher, capture and script paths. Keep it opt-in and preserve the selection across machine switches.
- Verify transitions and resampling in runtime tests and boot from a real ADF with stock Kickstart. Compare captures with the option on and off and check that the disabled capture matches the baseline.
