# Spectrum contention arrival investigation

[Emu198x #2517](https://github.com/emu198x/emu198x/issues/2517) covers the residual disagreements between the memory timing sweeps and FUSE.

1. Run the stock-ROM 48K and 128K memory oracles at the checked-in timing origin. Record the instruction, arrival, program counter and measured cost for every mismatch.
2. Trace the CPU address, /MREQ and the ULA clock gate for each distinct mismatch and a neighbouring passing instruction. In the 48K runtime legacy test and the 128K machine test, check whether every scored retirement corresponds to the instruction bytes the oracle charges.
3. Fix an identified harness fault at its source, or retain a reproducible failing case for a timing fault. Rerun both memory and I/O sweeps and check the published FUSE timing decision before any ULA change.

## Replay results

On 48K and 128K, writing `PC` during the initial skew could leave a ROM
fetch in flight. At skew 1 the write fixture then fetched `$43` at
`$4001` as a standalone `LD B,E`. The trace of the next retirement
showed an opcode fetch from the operand at `$4002`. It took 8 T-states
against 47 for the intended six-M-cycle instruction. Later, `LD (nn),BC`
wrote the altered register to `$5000/$5001`. The following fetch at
`$5001` read `$00` instead of `$43`, with the clock gate open
throughout. The preceding instruction at `$4FFC` took the correct 20
T-states. The traces account for all residuals as startup misdecodes
or subsequent reads of the modified fixture.

Restarting the CPU at an instruction boundary lets the sweep score the
first retirement and assert each PC advance. Removing that restart made
both sweeps fail at NOP, skew 2, before scoring. With the restart, the
48K matched all 370,033 memory samples and the 128K matched all 375,410.
The I/O controls matched all 297,223 48K samples and all 1,894,368 128K
samples in the full sweep. The Spectrum ULA's
[`MREQT23` issue](https://github.com/emu198x/sinclair-zx-spectrum-ula/issues/3)
still needs an instruction-level replay that reproduces its independent
pin-test finding.
