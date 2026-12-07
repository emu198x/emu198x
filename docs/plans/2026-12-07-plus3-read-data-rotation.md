# Measure +3 Read Data before the first byte

This is Spectrum launch-hardening for #1831 and #2520. The existing
controller starts Read Data with a fixed pre-data interval. Build on the
clocked Read ID branch while it is in CI.

1. Reuse the generated nine-sector fixture in
   `test-data/spectrum/plus3-read-id-rotation/make_track.py`.
2. Add matching probes in the fixture directory and the Spectrum runtime
   examples. Request MFM sector 7 at motor-on delays of 500, 575 and 700 ms,
   capture the first two execution-byte requests, drain 512 bytes and the
   seven result bytes, and verify the payload and idle status.
3. Repeat in MAME 0.289 and Emu198x. Change the requested sector at one
   delay as a control. Compare the first-byte wait independently from the
   next byte's interval. An unmounted disk must produce no valid sample.
4. Record the commands, results and evidence limits alongside the fixture.
   Production timing changes need separate evidence and design.

The [fixture report](../../test-data/spectrum/plus3-read-id-rotation/READ-DATA.md)
records the measurements and controls.
