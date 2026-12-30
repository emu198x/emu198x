# Native Apple hosts

Work in progress: an experiment to run Emu198x as a native macOS and Apple
TV app (#1896–#1898). The plan and its current state are in
`docs/plans/2026-10-20-apple-native-host-spike.md`.

The emulation stays in Rust. `crates/emu198x-apple` exposes the runtime
catalogue through a small C interface over `Fleet`, the same API the
browser player uses, and the Swift code here presents its output and
routes input to it.

## Build

```sh
rustup target add aarch64-apple-darwin aarch64-apple-tvos aarch64-apple-tvos-sim
scripts/build-apple-xcframework.sh
```

This writes `apple/build/Emu198xCore.xcframework`, with the macOS, Apple TV
and Apple TV simulator libraries, and `apple/build/baseline.json`. The
script links a small C program against each library and runs the macOS
one before it packages anything. Run it again after any Rust change. It
builds the families the apps run (the Spectrum, C64, Amiga, NES, Master
System and Game Gear); `EMU198X_APPLE_FEATURES` picks others.

## Apps

`apple/Emu198x/Emu198x.xcodeproj` holds two per-system apps over the same
shared code (`apple/Emu198x/Shared`):

- **Emu198x Spectrum** (macOS): plays tapes and snapshots, with the keyboard
  and a game controller as the Spectrum's keyboard and Kempston joystick.
  Drop a file on the window or the Dock icon, double-click it in Finder, or
  choose **File > Open**: a tape, snapshot or saved state, or a zip holding
  one tape or snapshot. A tape restarts the Spectrum, then loads and runs by
  itself. A file it can't read or run leaves whatever was there as it was.
  **File > Insert Tape** only puts it in the deck, for typing
  `LOAD ""` and choosing **Play Tape** yourself. The game's keys are shown
  under the picture where `GameGuide` lists them, and the Help menu covers
  the rest.
- **Emu198x Spectrum TV** (tvOS): plays what is built into it from
  `apple/Emu198x/LocalContent`, which is git-ignored apart from its README.
  Put `48.rom` and your programs there, C64 tapes and Amiga disks with
  their ROMs, or NES, Master System and Game Gear cartridges, and build. Tapes autoload; the remote's Menu button
  pauses, with an on-screen keyboard for keys a controller cannot press.

The Mac download has the 48K ROM built in, under Amstrad's permission
(`decisions/test-rom-policy.md`). A Mac app you build yourself has it only if
`EMU198X_SPECTRUM_48K_ROM` names the unmodified ROM when
`scripts/build-mac-app.sh` runs. Otherwise it asks for the ROM the first time. It knows the ROM by its contents, so the file can have any name or be in
a zip, and it copies it to `~/.emu198x/roms/sinclair-zx-spectrum-48k`, where
the other hosts look too. It never replaces a file already there.

The Mac app is a download: see [The Mac download](#the-mac-download). The
Apple TV app isn't signed for distribution.

Both draw the picture at the machine's pixel aspect with sharp bilinear
filtering, at the largest whole-number scale that fits, with black bars
around it: the rendering default every host shares
(`decisions/host-ui-model.md`, section 4). The rule is the desktop host's,
in `PictureFit`. Turning off **Integer Scale** (the View menu on the Mac,
the pause menu on Apple TV) fills the screen at a fractional scale instead.
The choice is remembered between launches. A screen too small for 1× uses
the fractional fit either way.

## Test

```sh
cd apple/Emu198xKit
swift test
```

`Emu198xKit` is a Swift package: `Machine` wraps the C interface, and
`EmulatorLoop` runs one machine in real time on its own thread. The tests
compare Swift's output with `baseline.json`, which the Rust example
`crates/emu198x-apple/examples/baseline.rs` produces by calling `Fleet`
directly. The two must match bit for bit.

The test program is a synthetic 16 KiB Spectrum ROM that makes sound and
moves the border (`crates/emu198x-apple/tests/common/beeper.rs`), so no
firmware is needed. A test that boots the real 48K ROM runs when one is
at `EMU198X_SPECTRUM_48K_ROM` or `~/.emu198x/roms/sinclair-zx-spectrum-48k/48.rom`,
and is reported as skipped otherwise.

CI doesn't run any of this. The `Apple hosts` job was removed on 2 November
2026, because it took one of GitHub's scarce Apple Silicon runners on every
change. Run it locally before a change that touches `apple/`,
`crates/emu198x-apple` or a runtime the apps link: package the bridge with
`scripts/build-apple-xcframework.sh`, run `swift test` in `apple/Emu198xKit`,
and build the Swift package for tvOS and both apps with `xcodebuild`.

## The Mac download

`scripts/build-mac-app.sh <output directory>` builds the Mac app for Apple
silicon and packages it as `Emu198x-Spectrum.dmg`. Set
`EMU198X_SPECTRUM_48K_ROM` to build the ROM in. On your own Mac it signs
the app ad hoc, which is enough to run it there.

When a release is published, `.github/workflows/mac-app.yml` runs the same
script with the Developer ID certificate, has Apple notarise the app and the
image, and attaches the image to the release. To try a change without
publishing anything, run it by hand and leave the tag empty:

```sh
gh workflow run mac-app.yml --ref <branch>
```

The image is then in the run's `mac-app` artifact. The app takes its version
from the release.

## The app icon

`Emu198x/art/AppIcon.svg` is the Emu198x E tile over a band in the Spectrum's
red that names the machine. Other machines' apps follow the same pattern with
their own name and colour. It fills Apple's icon shape, so macOS doesn't put a
grey plate behind it. `AppIcon-small.svg` leaves out the lettering, for 16px.
After changing them, render the sizes the asset catalog uses:

```sh
cd apple/Emu198x
icons=macOS/Assets.xcassets/AppIcon.appiconset
for s in 32 64 128 256 512 1024; do
  rsvg-convert -w $s -h $s art/AppIcon.svg -o $icons/icon-$s.png
done
rsvg-convert -w 16 -h 16 art/AppIcon-small.svg -o $icons/icon-16.png
```

## Licence

The Swift code here and the Spectrum app built from it are licensed under MIT or
Apache-2.0, whichever you prefer. The Spectrum ROMs in the app are Amstrad's, and
aren't covered. A build with other machines in it, such as the Apple TV app,
includes GPL-2.0-or-later crates, so the GPL applies to it as a whole.
