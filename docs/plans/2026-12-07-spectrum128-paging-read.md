# Spectrum 128 and grey +2 paging on port reads

1. Cover the bug with a Z80 program in `crates/common-sinclair-zx-spectrum-128k-class/src/core.rs`. Read `$7FFD` outside the display fetch window and compare the resulting bank, screen, ROM and lock to the byte read by the CPU.
2. Apply the existing paging latch at the end of a decoded CPU I/O read, and after a direct bus-level port read. Reuse the byte supplied to the CPU, including an actively driven port, and keep the existing bit-5 lock. Check address mirrors and locked reads. Sinclair's Service Manual §4.12.11–12 gives the trailing BANK edge and lock. The shipped PAL equations include both read and write strobes.
3. Verify the shared 128K core and both machine crates. Check the existing Spectrum runtime and Amstrad gate-array suites for changes to other models.

## Verification

A Z80 `IN A,(C)` from `$7FFD` outside the display fetch window reads `$FF` on both machines. Before the fix the bank stayed at 0. It now selects RAM bank 7, ROM 1 and the shadow screen, and sets the lock.

During an active display read, the bus starts at `$FF` and ends at `$05`. The previous build kept bank 0. The fixed build selects bank 5 with the lock clear. Tests also cover an even port shared with the keyboard, two addresses outside the BANK decode, a read after the lock is set, and the direct bus API.

The service manual describes the clock edge and lock. The extracted HAL10H8 equations show the separate read and write BANK terms. SpecIde also pages on reads for the 128K class and applies the lock to both directions. [Sinclair ZX Spectrum 128 Service Manual, §4.12.11–12](https://spectrumcomputing.co.uk/pub/sinclair/technical-docs/ZXSpectrum128K_TechnicalManual.pdf) · [Velesoft HAL10H8 extraction](https://velesoft.speccy.cz/zx/umbrella/umbrella.htm)
