# Spectrum catalogue fingerprints after the 40077 WAIT phase correction

Track the catalogue portion of [#2307](https://github.com/emu198x/emu198x/issues/2307).

1. Read all eight Spectrum shard logs. Compare the accepted manifest across
   the parent and corrected cores using identical media and firmware.
2. Observe the same cases through temporary probes in the catalogue library
   and Amstrad Spectrum core. Compare AY commands, write times, speaker
   transitions, capture duration and starting chip state. Replay both WAVs
   and run a control with exchanged AY write schedules.
3. Update the qualified fingerprints and provenance in
   `crates/emu198x-catalogue/manifest/spectrum.toml`. Run the normal
   catalogue binary, including snapshot replay, and catalogue tests and Clippy.
4. Run Nightly Accuracy on main before closing #2307.

## Evidence

[Nightly Accuracy run 46604232413](https://github.com/emu198x/emu198x/actions/runs/46604232413)
passed all 14 other jobs, including the +2A FUSE differential and timing survey.
The eight Spectrum shards identified 15 entries with new fingerprints.
Every flagged entry passed snapshot replay on the same run.

The observations used `9f46ac086` with 40077 0.3.0 and `9ab14ed73` with
40077 0.3.1. The contention change was adopted in `2d65f659e`.
Both observers use the same catalogue waypoints and the published AY-3-8912
0.1.0 with AY-3-8910 0.6.1. They collect the ordered PC, register and value
of each AY data-port write, its master tick within the field, the speaker
transitions, and AY state at the start of the window. The observer captured
100 fields per case and checked every field against the AY watch capacity.
The expected WAV hashes are checked at the normal capture boundary.

An offline replay loads the saved AY state and applies each observed write
before the AY clock on the same tick. Each native field has 354,540 master
ticks. AY advances at tick 2 modulo 10. The shared Spectrum speaker mixer
receives any beeper or EAR transition at its recorded T-state. At each field
boundary the replay mixes the speaker with the AY at gain 0.5 and compares
the signed 16-bit PCM with the original mono 44.1 kHz WAV. Replaying the
corrected starting state with the original AY write schedule and the
corrected speaker schedule tests whether the changed write times matter.

Cybernoid reaches the same six-option control menu at field 6,000 on both
builds. All 1,875 changed pixels lie in the game's animated surround. The
logo, credits and all six menu options are pixel-identical. The exact
fingerprint changes with the animation phase at the existing waypoint.
The earlier [Cybernoid qualification](https://github.com/emu198x/docs/blob/main/plans/2026-11-04-plus3-final-four-evidence/README.md)
documents the original program's animated border and option colours.

The two captures start at the same master tick for each entry. Every
recorded field has the same ordered AY commands before and after the
correction. The write edges move, and several cases reach the capture
window with different AY oscillator state. For a speaker line that
transitions, its starting level is the inverse of the first transition.
The replay primes the shared mixer at that level before the first field.

Both complete WAVs matched for every entry. Substituting the old AY
schedule with the corrected starting state and speaker schedule caused
the PCM comparisons to fail by the counts below. The boot frames matched
in 14 cases. Only Cybernoid's animated frame changes.

| Entry | Old audio | Corrected audio | AY data writes per window | PCM samples different with old AY schedule |
| --- | --- | --- | ---: | ---: |
| `chase-hq-plus3` | `4d025de7d2a76994` | `e72b26a8850f4eac` | 1,200 | 31 |
| `cybernoid-plus3` | `2117ceda81474346` | `8798be0ccd18e003` | 1,400 | 8,104 |
| `dragon-ninja-plus3` | `c6aa83617ef4f88f` | `59370d91c40fa53c` | 1,200 | 37 |
| `lotus-esprit-plus3` | `254a1bc10fa235a9` | `3b7bf51f4f73b645` | 1,100 | 19 |
| `out-run-plus2a` | `b9409931fe776915` | `f04cd906f49c73e5` | 1,300 | 38 |
| `out-run-plus2b` | `b9409931fe776915` | `f04cd906f49c73e5` | 1,300 | 38 |
| `robocop-plus2a` | `75dc5b625c861ae6` | `3237ee51c5d1510a` | 1,200 | 28 |
| `robocop-plus2b` | `75dc5b625c861ae6` | `3237ee51c5d1510a` | 1,200 | 28 |
| `robocop-plus3` | `df7c2c10ba78103c` | `366bc10bcb0f3f5f` | 1,200 | 2,000 |
| `starglider-2-plus3` | `818ec2364d7b17f3` | `150c0db365792d25` | 974 | 28 |
| `stormlord-plus3` | `11e62250c0cb3a26` | `422db4eb7e3f945b` | 550 | 31,747 |
| `tetris-plus3` | `53e4ede68348fb44` | `453ad3f649dfab72` | 1,200 | 1,545 |
| `where-time-stood-still-plus2a` | `520fd8f8ff2724d4` | `aa5f00e2a0b6d095` | 1,100 | 2,157 |
| `where-time-stood-still-plus2b` | `520fd8f8ff2724d4` | `aa5f00e2a0b6d095` | 1,100 | 2,157 |
| `where-time-stood-still-plus3` | `530fff8f06271e68` | `da3fd79485612e42` | 1,100 | 49 |
