# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added

- `catalogue run --shard i/n` runs every n-th entry from the i-th, so n
  parallel jobs cover a manifest exactly once. The nightly uses it to keep
  each leg near 45 minutes. A shard that selects nothing is an error.

### Changed

- Advance C64 audio routing to version 9 for the SID envelope timing in
  `emu198x-mos-sid-6581` 0.11.0, and re-capture the eight music entries'
  audio hashes. Every frame hash and the five silent entries' audio hashes
  are unchanged.

- Advance C64 audio routing to version 8 for the SID envelope fixes in
  `emu198x-mos-sid-6581` 0.10.0, and re-capture the eight music entries'
  audio hashes. Every frame hash, the five silent entries' audio hashes and
  all thirteen snapshot replays are unchanged.

- Qualify the last four +3 catalogue frame/audio pairs from their original
  guest animations and complete sound inputs. Dragon Ninja's attribute-write
  timing reproduces all 104,192 pixels, including the 45 changed pixels;
  all four retain their fixed capture settings (#2265).

- Qualify the five +3 audio-only catalogue cases after tracing their changed
  load/clock phase. Preserve their frame hashes and capture settings; replay
  both AY and speaker inputs to reproduce every original/current PCM sample
  (#2265). The four remaining +3 frame/audio cases stay unchanged.

- Capture Rainbow Islands (+3) at the midpoint of its first settled BEST 5
  page, retaining both original hashes. The old waypoint now lands in the
  credits fade; 442 stable fields and an independent MAME guest-state
  comparison establish the intended screen (#2265).

- Qualify the six +2A/+2B tape-audio expectations affected by the physical
  WAIT correction (#2265). Retain their exact screen hashes and music-command
  sequences; record the changed AY clock phase and write edges. The ten +3
  disagreements keep their existing expectations pending separate diagnosis.

- `catalogue run` reports an entry that cannot run (missing media or
  firmware, a session error) as `[ERROR] <id>` and carries on with the rest,
  instead of stopping the whole run with an error that names no entry. It
  ends with a count of entries run and failures.

- Advance Spectrum audio routing to version 4 for the beeper mixer's
  per-bin averaging (#1634) and the tape input released a frame after the
  tape stops (#1633). Re-capture 50 audio hashes. 12 128K-family idle windows
  that carried a faint ripple are now exact silence, and 38 entries with sound
  keep the same waveform (correlation at least 0.9987). No frame hash moved.
  Drop the known-defect labels the routing-5 re-capture left on those entries.
- Advance Spectrum frame routing to version 5 for the Sinclair ULA fetch,
  border-gate and IRQ phases of 7e8bcd1c, and re-capture the catalogue. 31
  frame hashes and 53 audio hashes moved since the last green run
  (2026-08-10); each was compared with captures from that run and from
  routing 4, and its cause bisected. Routing 5 itself moved one frame (Back
  to the Future's icon animation) and the Sinclair-ULA audio. The Z80
  bus-pin and contention corrections of August and September moved 21
  frames of games drawing against a frame counter, and every entry with
  sound. The TZX end-of-file pulse un-wedged RoboCop on the 128K family. The
  manifest records each entry's reason.
- Hold the Sabre Wulf Kempston-start menu keys for 25 frames; the menu no
  longer acted on three-frame presses. Re-derive its with/without-FIRE
  discriminator.
- Point both Saboteur entries at the well-formed [a] TAP. The [a2] dump ends
  in a stray byte that the published TAP decoder, like libspectrum, refuses.
- Record that the 128K Operation Wolf and Bubble Bobble idle windows carry a
  faint ripple, not silence, from two known defects (#1633, #1634).
- Fail the workspace test suite, with no media needed, when a checked-in
  manifest's routing versions disagree with the code or omit one the code
  defines. The Spectrum manifest sat two weeks behind routing 5 because only
  a catalogue run checked it.
- Default the +3 disk-entry test's media root to the TOSEC library, as the
  CLI and the full catalogue test do.
- Advance C64 audio routing to version 7 for the SID waveform-generator
  pipelines and power-on state in #1606, and re-capture the eight music
  entries' audio hashes and Aztec Challenge's frame hash, which follows the
  game's OSC3 random numbers.
- Advance C64 frame routing to version 8 for the VIC-II raster-edge,
  write-phase and colour-stage changes (stage 3a of the C64 accuracy closure
  campaign). Re-capture five entries' frame hashes and the eight music
  entries' audio hashes, which move with CPU timing; audio routing stays at
  version 6.
- Advance C64 audio routing to version 6 for the SID noise taps, 8580
  combined waveforms and noise write-back in #769, and re-capture six music
  entries' audio hashes.
- Advance C64 audio routing to version 5 for the SID waveform-generator
  fixes in #777 and re-capture the eight music entries' audio hashes.
- Advance C64 frame routing to version 7 for the PAL 6569 far-edge
  forced-badline C-data carry and hidden-cell counter sequencing.
- Run all 13 C64 entries through byte-fixed-point snapshot re-encoding plus
  frame/audio replay. The coverage includes firmware-only boot, D64, D81,
  writable raw-GCR G64, TAP, three cartridge types, and 1541/1571/1581 drive
  routes.
- Report the first differing offset, values and total byte count when snapshot
  re-encoding is not canonical.
- Requalify Bomb Jack's audio oracle after VICE-pattern cold RAM changed its
  deterministic music stream; ordinary capture and snapshot replay agree on
  the replacement hash while the title frame remains unchanged.
- Honour an entry's explicit `media.writable` setting while keeping archive
  media read-only by default.
- Add optional, bounds-checked boot-frame ignore rectangles. Selected RGBA
  pixels are zeroed only for hashing, while capture PNGs remain complete for
  review.
- Restrict the Workbench 1.3 exclusion to its allocator-derived free-memory
  field; every pixel outside that 50 x 18 rectangle remains exact.
- Add strictly tagged, sequential `entry.startup` actions for passing guest
  release screens, trainers, selectors, and prompts through ordinary emulated
  input. Every wait and input hold is bounded, and manifests cannot mix this
  form with legacy absolute-frame `entry.script` steps.
- Advance one native frame after every startup input release so adjacent
  actions cannot collapse their release and next press into one host batch.
- Move the Arkanoid Ackerlight intro handoff to the bounded startup navigator
  at its corrected-MFM input point, retaining the reviewed golden waypoint.
- Move the Barbarian, 1943, Bad Dudes and Banshee release-screen and trainer
  handoffs to the same bounded navigator, using input points reviewed after
  the corrected MFM pacing.
- Move Banshee's post-release capture from an active dissolve to the midpoint
  of matching 100-frame samples across an 800-frame POWERUPS-page span.
- Requalify the reviewed Barbarian, Bad Dudes, State of the Art and Alien
  Syndrome visual/audio waypoints after corrected disk, Copper and blitter
  arbitration shifted their deterministic animation phases.
- Route A600 ECS and A1200 AGA entries through the Amiga catalogue runner,
  using each runtime profile's native frame timing for capture and audio
  windows.
- Add Workbench 3.1, Banshee, State of the Art and Alien Syndrome entries,
  including an A500 OCS NTSC firmware route.
- Run every Amiga catalogue entry through the shared save-state fixed-point,
  frame-replay and audio-replay gate.
- Requalify all ten Amiga entries under the corrected final arbitration core;
  each entry now passes its exact frame/audio oracle and snapshot/replay gate.
- Requalify the Workbench 3.1 and Banshee AGA frame baselines after the Lisa
  bitplane/DIW phase correction. Banshee's overlapping playfield is exactly a
  two-host-sample translation; Workbench retains its complete pointer image.

## [0.2.0](https://github.com/emu198x/emu198x/releases/tag/emu198x-catalogue-v0.2.0) - 2026-06-04

### Other

- *(release)* independent per-machine versioning, baseline 0.2.0
- cargo fmt --all across the workspace
- Add cargo-dist release workflow for the six native shells
- Open Emu198x for public release
- C64 + NES Seam 4: catalogue oracle integrity
- Tree housekeeping: project relocation paths + Cargo.lock
- Kempston-routing verification entry (Sabre Wulf, Seam 2)
- re-capture SpeedLock cluster at FRAME_ROUTING_VERSION=3
- re-capture +3 mirrors at FRAME_ROUTING_VERSION=3
- re-capture +2B mirrors at FRAME_ROUTING_VERSION=3
- re-capture +2A mirrors at FRAME_ROUTING_VERSION=3
- re-capture +2 mirrors at FRAME_ROUTING_VERSION=3
- re-capture 128K slice at FRAME_ROUTING_VERSION=3
- re-capture 16K entries at FRAME_ROUTING_VERSION=3
- re-capture Plus duplicates at FRAME_ROUTING_VERSION=3
- re-capture 48K vanilla slice at FRAME_ROUTING_VERSION=3
- capture-mode bypasses routing-version check
- stage Arkanoid floating-bus entry, revert manifest version
- AOLatch border granularity (Smith Ch 14)
- two-stage shifter pipeline (Seam 1 of architecture review)
- routing-version gating for hash re-capture discipline
- Remove EMU198X_POST_LOAD_KEY env var — script's `input` step already does this
- Recapture 21 catalogue hashes that drifted from the AY mix + HALT fix + AY port-A pull
- Migrate five Speedlock catalogue entries from TAP to TZX + Speedlock reference + SkoolKit byte-diff finding
- Speedlock silent-music: pin Rainbow Islands' loader stall to TAP/TZX
- Speedlock silent-music: pin the mechanism to the loader's decoy trap
- Restore CI: cargo fmt + clippy --all-targets clean across the workspace
- +2A and +2B entries — 10 each, all PASS
- Unblock Green Beret with a working 1986 Imagine rip
- seven more Speedlock-7 48K titles — Spectrum reaches 80 entries
- document why Speedlock attract waypoints are silent
- four Speedlock-tape entries unlocked by the partial-byte fix
- static analysis of Op Wolf loader architecture
- model exec-phase read timeout + rotational ReadID
- Add Microsphere + Bleepload + Speedlock-cluster sweep
- pause=0 in data blocks means "no pause", not "stop"
- Add four Speedlock-6 +3 catalogue entries
- Add five new +3 catalogue entries: seven distinct loader paths
- Carry per-sector ST1/ST2 + DDAM through the EDSK pipeline
- Author five +3 disk catalogue entries spanning three protections
- Add 9 new 128K + 10 +2 catalogue entries (50/51 SNAP-PASS)
- Wire +2 / +2A / +2B into the catalogue runner
- Push 48K, Spectrum+, 16K to 10/10 (32/32 SNAP-PASS)
- Wire 16K into the catalogue runner
- Add Spectrum+ catalogue entries (16/16 SNAP-PASS)
- Wire Spectrum+ into the catalogue runner
- Build the Spectrum save-state catalogue harness
- Fix new clippy lints introduced by Rust 1.95.0
- Apply cargo fmt updates from Rust toolchain 1.95.0
- Complete Spectrum SOLID variant coverage via class layer crates
- Document Spectrum +3 disk subsystem gap is not a regression
- Round 5 close: WB 2.04 hash bump, arkanoid + bad-dudes-ecs committed
- Round 4: joystick FIRE + Amiga real-game titles + Aztec rescued
- Round 3: Spectrum +3 disk entry + mouse-click script support
- Round 2: 2 C64 SID showcases (Wizball + Monty on the Run)
- Round 1: ECS Amiga + 2 OCS real-game entries
- Wire Amiga runtime + add Workbench 1.3 desktop entry
- Add C64 disk-game wins + tape autoload
- Wire C64 runtime + support disk-loaded games via scripted RUN
- Add 4 NES entries across UxROM / MMC1 / NROM / MMC3
- Wire NES runtime, add Super Mario Bros, validate cross-system
- Wire 128K runtime, extend 48K bench, validate cross-variant dispatch
- Land catalogue harness with Manic Miner end-to-end
