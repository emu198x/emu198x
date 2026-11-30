# Separate Spectrum +2A WAIT timing from the Fuse comparison

1. Compare the two published hardware runs of Patrik Rak's contended-NOP
   test with the exact parent and child of the WAIT adoption and a current
   released build. Read the test source to identify which edge each label
   describes.
2. Verify the existing contention differential and compare the two
   competing explanations against the hardware table. Preserve the
   interrupt-pinned origin and the existing non-contention checks.
3. Record the measured differences and run the applicable contention and
   WAIT regressions before publishing any change.

## Outcome

The published 0.48.5 binary matches only 31 of the 160 measured NOP
costs. The corrected gate matches all 160 on both the +2A and +3 machine
profiles in Timing Test v0.3. The +2A Fuse differential drops from 89,632
to 17 differences in 375,023 samples, including zero NOP differences, at
the same interrupt-pinned offset. The +3 boot and Amstrad refresh tests
also pass.

[Hardware measurements and tape checksum](https://github.com/stevehill1981/198x/blob/main/reference/by-system/sinclair-zx-spectrum/zx-spectrum-amstrad-nop-contention-evidence.md)
[40077 phase correction](https://github.com/emu198x/amstrad-ula-40077/pull/10)

The first 0.3.1 release candidate pulled in UlaEngine 0.3, which added
three positional snow fields to Amstrad's native payload. It rejected
0.48.5 v20 saves on all three Amstrad models with
`decode failed: Found a bool that wasn't 0 or 1`. The corrected candidate
keeps the UlaEngine 0.2 layout. All three models resumed 0.48.5 saves in
the candidate and candidate saves in 0.48.5. The original Cybernoid +3
loader still transfers all 49,152 bytes with the independent MAME trace's
digest.

[Native save compatibility correction](https://github.com/emu198x/amstrad-ula-40077/pull/12)

The crates.io 40077 0.3.1 archive has SHA-256
`e48eaa0d9c8ef1294b87cdc86f1dccb4cb8c10704374af5978a48e6c4c2a5877`.
Its implementation matches the reviewed source and its lock entry uses
UlaEngine 0.2.1. [Published 40077 release](https://github.com/emu198x/amstrad-ula-40077/releases/tag/emu198x-amstrad-ula-40077-v0.3.1)
