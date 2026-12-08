# Compare observable output before and after a speed change

Emu198x #2456 serves the engineering-frontier lane. The seven profiles come from
#2454. The comparison follows the [master-clock decision](../../knowledge/decisions/schedule-idle-work-on-the-master-clock.md).

1. Add a replay driver in `crates/emu198x-catalogue/src/bin/performance-replay.rs`.
   Reuse `MachineCore::run_frame`, `HostIo` and the catalogue's existing xxHash
   dependency. Pin the model, fixture identities, input and checkpoint interval.
   Use test firmware and loaded programs with redistributable source. Each
   workload must produce video, audio and a timed CPU trace. Reject missing
   ranges, empty streams and different fixture identities explicitly.
2. Connect CPU bus observation in each runtime and, where needed, its existing
   machine bus path. Capture address, direction, data and relevant control
   signals using that model's master clock. The Amiga runtime trace records
   instruction boundaries only. Capture timed transfers at the Amiga bus
   instead. Lift the Spectrum half-cycle diagnostics onto the real step path
   so the test exercises the production scheduler. The CPC runtime and common
   board crates live in `emu198x/amstrad-cpc`. Qualify the CPC adapter against
   that source before testing the flagship with the published crate. Verify the
   sequence against existing timing tests and verify identical output with
   tracing enabled and disabled. Use the shell's host sinks so native run
   boundaries stay authoritative.
3. Add `scripts/compare-performance.py` to run both builds on the same fixtures
   and report the first diverging checkpoint and stream. Run the same workloads
   separately without trace collection or hashing to count executed host
   instructions. Proposed cost tool is Linux Callgrind, pending approval. Compare
   within one toolchain, build profile, architecture and Callgrind version. Run
   twice on the same build and retain raw counts. There is no wall-clock gate.
4. Compare the unmodified replay twice for all seven profiles. Temporarily delay
   a Spectrum border write by a half-cycle and verify that the comparison fails.
   Remove the perturbation and re-run. Document the command, workload coverage
   and the hardware checks that speed PRs still need in this plan.

For the first slice, Spectrum 48K exercises the trace and border-write control.
The final comparison also needs PAL C64, PAL A500, CPC, BBC Model B, Atari 800XL
and an MSX1 from the baseline. Confirm the exact runtime model from the original
profile before treating a measurement as comparable.

Tracing must leave the CPU schedule unchanged. Keep the boot and loaded-program
paths distinct, and show that the loaded program runs by checking its expected
observable output. A trace digest must include event counts and timestamps.
