# NES 2A03 interrupt timing fixtures

The [`cpu_interrupts_v2` test ROMs](https://github.com/christopherpow/nes-test-roms/tree/95d8f621ae55cee0d09b91519a8989ae0e64753b/cpu_interrupts_v2) exercise CLI/IRQ latency, NMI arriving during BRK and IRQ, interrupts during sprite DMA, and branch-delay timing. The nightly runs all five individual ROMs and the combined ROM. Every ROM must return a pass.

`nes-cpu-interrupts.tar.zst` in the private accuracy store contains the six unmodified test binaries. The [manifest](nes-cpu-interrupts.sha256) records their SHA-256 sums. This job needs no console firmware. The standing maintainer decision in [accuracy corpora](accuracy-corpora.md) covers delivery to the private runner.

Run the same check from a checkout of Emu198x with `NES_BLARGG_ROOT` pointing at the directory containing `cpu_interrupts_v2/`.

```sh
cargo test --locked --release -p emu198x-common-nintendo-nes --test nes_sweep \
  cpu_interrupts_v2 -- --exact --ignored --nocapture
```
