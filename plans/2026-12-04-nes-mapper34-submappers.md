# Honour the NES 2.0 board selection for mapper 34

- Add parser cases in `crates/nintendo-nes-cartridge/tests/parser.rs` for both explicit mapper 34 submappers and for ROM layouts their current board models cannot support. Reproduce the wrong selection on main.
- Select the two boards in `crates/nintendo-nes-cartridge/src/format.rs` using the NES 2.0 submapper. Keep the existing mapper 34 layout fallback for iNES, NES 2.0 submapper zero and unrecognised values. Keep existing mapper state.
- Run all cartridge and NES core tests, including a ROM sweep with the existing fixtures.
