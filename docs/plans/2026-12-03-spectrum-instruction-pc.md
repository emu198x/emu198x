# Report the instruction address in Spectrum browser queries

1. Reproduce #2441 through the published browser package. Count frames
   where a final JR appears to have reached the byte beyond the program.
2. Add the optional Z80 observation address to runtime.rs, variants.rs,
   family_runtime.rs and queries.rs. Keep the raw PC query. Enable
   observation in the browser and reattach it after state replacement.
3. Build the ROM-backed WASM package and replay the final JR for 200
   frames in tests/shared-basic-package.mjs. Check that the raw PC still
   advances and that the instruction address survives resumed execution
   after a save and restore.
4. Use the published Z80 dependency, run the Spectrum crate tests and
   WASM smoke again, then qualify the consumer PR in CI.
