# Timing follow-up replays

1. Replay the Code198x hardware-capability, collect-and-respond, and game-loop recorders against the tagged releases. Verify checks, capture clocks, waveforms and onset, and identify the first changed release.
2. Replay the C64 raster and sprite verifiers. Check guest phase at capture and the register-write observation against VICE.
3. Review the existing Paula and Spectrum traces against the tests and timing decisions. Record the claims supported by the evidence and remove disposable files.

## Results

The [native-frame change](https://github.com/emu198x/emu198x/commit/b17918fe268efcc492fb4ec79244b53f3b008b9e) accounts for the measured NES observations, Atari onset shift and first BBC transition in [#2349](https://github.com/emu198x/emu198x/issues/2349). It also changes which C64 frames the verifier captures and accounts for one of two Electron audio shifts.

| Report | Replay result |
|---|---|
| #2349 NES | The exact parent and child reproduce the first sampled Dash NMI at dot 529,263 and 439,923. The child samples the preceding NMI. The same commit moves the five-shift observations from 28/60/92 to 29/61/93, and the heartbeat palette from 04/05/06/07 to 03/04/05/06. Both verifier suites pass. |
| #2311 Atari 2600 | The exact parent and child reproduce 497 and 459 for the audio onset and match the published WAVs. The 3,665-sample audible span is byte-identical. Capture bounds both move 55,404 colour clocks earlier and the TIA sound writes move 59,736 clocks earlier. The first nonzero `AUDV0` write moves from clock 9,017,073 to 8,957,337. |
| #2319 BBC game loop | The exact commit changes the unpaced count from 191 to 220 over the same 399,360 ticks. The initial 150-frame call in that replay steps 5,990,400 ticks on the parent and returns after 79,872 ticks on the child. v0.46.2 gives 205 over 399,360 ticks. The normal, overloaded and recovered counts stay 30/10/30. |
| #2323 BBC audio | The exact commit moves capture start from 349,919,232 to 343,599,547 ticks and moves the capture length from 87,221 to 91,054 samples. v0.46.2 produces 87,220 samples and matches the v0.48.3 WAV byte for byte. The audible segments across the first transition differ after aligning onset. |
| #2324 Electron | v0.44.2, v0.45.0–v0.45.1 and v0.46.1–v0.48.3 have three distinct WAV hashes. The exact frame commit shifts the intermediate audible waveform six samples later, with the whole audible span byte-identical and unchanged capture bounds. The earlier change also alters the aligned PCM. |
| #2322 Amiga audio | v0.44.2 already matches v0.48.3 byte for byte. Capture starts at 60,908,684 ticks on both sides of v0.44.2 and ends 566,592 ticks earlier on the newer release. The v0.44.1 and v0.44.2 audible spans also differ after aligning onset. |
| #2318 Amiga game loop | The v0.44.2 transition reproduces. Unpaced updates fall from 3,421 to 3,219 over the same 1,416,480 ticks. Over-budget updates rise from 5 to 6. v0.48.3 has the same counts as v0.44.2. |
| #2305 Paula | The original verifier finds eight cycles on v0.34.1 and fails with `AssertionError: 7` on v0.48.3. Recount from the first loud sample of the second burst after the quiet gap and both have eight. In the new WAV the burst begins 72 samples before the verifier's fixed search point. The [issue's bisect](https://github.com/emu198x/emu198x/issues/2305#issuecomment-6762790846) puts the change at the 68000 timing correction that first shipped in v0.44.2. |
| #2348 Spectrum +2A | The +3-ROM fixture reproduces `+2A memory contention regressed against FUSE: 89632 of 375023 samples disagree, was 5166`. The interrupt-origin check passes. The existing sweep shows 325 mismatches one T-state earlier. A hardware trace is still needed to choose between the label and timing explanations. |

The two BBC observations both change again at v0.46.2. The [prompt/input change](https://github.com/emu198x/emu198x/commit/227acecc205f546bd1f971aed91b515866775e88) in that interval remains a lead. The Amiga audio and game-loop results both move at v0.44.2, where the 68000 timing correction identified in #2305 landed alongside other timing changes. These runs establish the release boundary for #2322 and #2318.

## C64 PAL raster alignment

The original raster verifier reproduces the reported PAL x positions. Released v0.45.1 gives 232/192/216, and v0.46.1 and v0.48.3 give 232/232/232. Its VICE series gives 192/208/216. All three runs pass their positive and negative controls. [#2346](https://github.com/emu198x/emu198x/issues/2346)

On the exact frame-change parent and child, the line-131 program logs identical guest counters and VIC-II positions for all 49 overlapping writes of value 6 to `$D021` in the extended capture. After the original first screenshot, issue 18 successive one-frame requests and read the guest counter immediately before each screenshot. The parent repeats counts 34, 39 and 44 and skips 33, 38 and 43. The child advances from 31 through 48 in order. At every guest count present in both Emu198x runs the split x agrees.

VICE takes its screenshots at `picture_ready` on raster line 256. Emu198x saves the image delivered by its completed frame. At equal displayed guest counter values, 4 of 18 x positions agree. Using the VICE screenshot taken one guest count earlier gives 18 of 18 matches. This explains the sampled PAL x sequences with a capture-phase difference. The experiment establishes equivalence for this PAL probe and observation, with the independent NTSC comparison still unaligned.

The sprite verifier reproduces the separate PAL transition result on v0.45.1 and v0.48.3, where the guest logs line 34 in Emu198x and 33 in VICE. Both runs use identical program bytes and reject the missing-X-high-bits control. [#2347](https://github.com/emu198x/emu198x/issues/2347)

## Reproduction

Use code-samples `66bcf5c453b6cfc94b78467cbdb92c2c3c341b94`, Asm198x 0.0.75, Build198x 0.2.13 where needed, and staged local firmware. Run each verifier in a disposable copy. Query `session.time` before and after `run_frames`, `input`, and recording start/stop. Compare decoded WAV frames from the first through last nonzero sample inclusive. For the Atari trace, log colour clock, decoded register and value at CPU writes to TIA registers `$15–$1a`. For the Paula observation, use the verifier's peak counter starting at the second `abs(sample) > 1000` cluster after a gap of at least 25 ms.

- Atari #2311 uses `scripts/verify-hardware-capabilities.py --only atari-2600`.
- Audio #2322–#2324 uses `scripts/verify-collect-and-respond.py` with `--only amiga`, `--only bbc` or `--only electron`.
- Game loops #2318 and #2319 use `scripts/verify-game-loops.py` with the corresponding `--only` argument. Build the guest programs before running this recorder so its initial symbol read has input.
- NES #2349 uses `nintendo-entertainment-system/assembly/dash/unit-14/verification/check.py` and `nintendo-entertainment-system/assembly/meet-the-machine/verification/timing.py` on the exact parent and child of `b17918fe2`.
- Paula #2305 uses `commodore-amiga/patterns/assembly/audio/playing-a-sample/verification/verify.py`.
- Spectrum #2348 uses `EMU198X_STRICT_FIXTURES=1 cargo test --locked --release -p machine-sinclair-zx-spectrum-plus2a --test contention_oracle -- --ignored --nocapture` with the +3 ROMs.
