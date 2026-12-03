# Document Spectrum browser frame pacing

1. Update the JavaScript-facing Rust doc comment in `crates/emu198x-spectrum-web/src/browser.rs` to match the frame limits in `crates/emu198x-web/src/pacing.rs` and explain when to call `step()`.
2. Run the shared pacing tests and check that the generated TypeScript declaration carries the updated comment.
