# Preserve flag-only Spectrum TAP blocks

1. Reproduce the extra playback byte in `crates/runtime-sinclair-zx-spectrum/src/runtime.rs` with a length-one TAP block.
2. Update the runtime, 128K machine and browser crate manifests and the workspace lockfile to TAP 0.3.0. Update their TAP constructors and verify that recorded blocks keep the bytes captured from tape.
3. Run the runtime, 128K and browser tests, including the browser's original-ROM damaged-TAP replay. Check the browser WebAssembly build.
