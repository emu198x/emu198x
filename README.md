# Emu198x

[![CI](https://github.com/emu198x/emu198x/actions/workflows/ci.yml/badge.svg)](https://github.com/emu198x/emu198x/actions/workflows/ci.yml)

Emu198x is the Rust emulator workspace for the 198x family. It models vintage computers and consoles with machine-specific timing, reusable chip cores, deterministic headless runners, and thin host shells for windowed use.

The current source of truth for system usability is [`docs/status/current-system-usability.md`](docs/status/current-system-usability.md). The cross-system work queue is [`docs/status/outstanding-work.md`](docs/status/outstanding-work.md).

## Homebrew

Install individual machines on macOS (Apple silicon) or Linux (ARM64 or
x86-64):

```sh
brew install emu198x/tap/emu198x-spectrum
brew install emu198x/tap/emu198x-c64
brew install emu198x/tap/emu198x-amiga
```

Each released machine has its own formula. ROM requirements are unchanged;
Homebrew installs the emulator, not copyrighted firmware or games.

macOS 15 and later are supported. The last version for Intel Macs is
[0.71.0](https://github.com/emu198x/emu198x/releases/tag/v0.71.0).

On Linux the window has a menu bar when GTK 4.6 or later is installed, as it is
on GNOME desktops. Without GTK it opens a plain window, and every command is
still on its keyboard shortcut. Set `EMU198X_UI=winit` to choose the plain
window anyway.

## Capability surfaces

Use these surface names when describing support. Avoid vague claims like “supported” without naming the surface.

| Surface | Meaning |
|---|---|
| **Window** | Native `wgpu` interactive window with video presets, keyboard/gamepad input, and live audio. |
| **Capture** | Headless screenshots, audio capture, and frame-boundary recording. |
| **Script** | Programmatic control through `--script`: run frames, stop on PC/memory changes, inject input, inspect or patch memory, snapshots. |
| **MCP** | Stdio agent surface exposing script controls plus per-chip `query()` paths. |
| **Boot** | How far real firmware or software gets today. |

Two broad tiers use those surfaces:

- **Primary systems** — full desktop-app experience plus capture/script/MCP surfaces, real software paths, and CPU oracle coverage.
- **Extended systems** — extracted systems with capture/script/MCP surfaces first; native windows and boot depth vary by machine.

## Current system surface

Primary systems:

- Sinclair ZX Spectrum family
- Commodore 64
- Nintendo Entertainment System
- Commodore Amiga OCS/ECS/AGA
- Nintendo Game Boy
- Dragon 32

Extended systems include [Apple II (original NTSC revision 0)](crates/emu198x-apple-ii/README.md), Amstrad CPC464, Atari 800XL/2600/5200/7800, Acorn BBC Micro/Electron/Atom, Sega Master System/SG-1000, MSX1, ColecoVision, Commodore VIC-20/PET, Sinclair ZX80/ZX81, Sord M5, Memotech MTX, Mattel Aquarius, Tatung Einstein, Jupiter Ace, Spectravideo SVI-328, and Oric-1/Atmos.

Do not treat this README as the detailed status matrix. For boot depth, required ROMs, missing chips, and per-system remaining work, use the status docs linked above.

## Principles

- Accuracy is the release criterion, not a future polish pass.
- Shared infrastructure stays narrow; machine timing stays family-specific.
- Host conveniences live above the emulation boundary.
- If a hardware path is incomplete, keep that limitation visible instead of faking the missing behaviour.

Examples:

- Spectrum `--autoload-tape` drives the real ROM editor and tape transport; it is not an instant-load trap.
- Spectrum `--printer-output page.png` plugs in a ZX Printer and saves what LPRINT, LLIST and COPY print when you close the window; it never replaces a file.
- Spectrum `--snapshot game.z80` starts from a saved machine state, `.sna`, `.z80` or `.szx`; it skips the boot and any tape.
- C64 `--disk game.d64 --autoload-disk` mounts media into the drive path and types the real load command.
- Dragon `--tape game.cas --autoload` runs through the ROM cassette path.
- Dragon `--snapshot game.pak` restores machine state; it is not cartridge media.

## Native save compatibility

Each table row says which earlier saves the current version still loads. A save
that can't be loaded is refused before anything changes. We have no converter:
keep the older emulator if you need to resume an older save. An older emulator
can't load a save from a newer save version.

| Machine | Save version | Also loads |
|---|---|---|
| Spectrum 16K, 48K, 128K and +2 | 27, or 30 with a ULAplus fitted and 31 with a ZX Printer | 26, from after v0.72.0, and 27 and 30 |
| Spectrum +3 | 29 | 20 and 22 to 25 |
| Pentagon 128 and Scorpion ZS 256 | 28 | 19 and 21 |
| Atari 5200 | 21 | 20 |
| Atari 7800 | 11 | 7 to 10 |
| Atari 800XL and 130XE | 23 | 22 |
| Commodore 64 | 28, or 36 with a 1571 attached | 25 to 28 |
| Commodore 128 | 36, 37 with a RAM expansion, or 35 with neither that nor a 1571 | 28 to 37, and 25, which has no disk drives: the ones plugged in stay |
| BBC Micro | 14 | 10 to 13 |
| Amiga | 86, or 87 on an A1000, 89 with a PCMCIA card in the slot, 90 with a CompactFlash card and 91 with a printer plugged in | 66 to 88 |
| ColecoVision | 7 | 5 and 6 |
| Master System and Game Gear | 12, or 13 with paddles plugged in | 10 to 12 |
| Mega Drive | 7, or 8 with an adapter plugged in, 9 with cartridge RAM and 10 with a cartridge EEPROM | 2 to 6 |
| Memotech MTX | 9 | 5 to 8 |
| SG-1000 | 8 | 6 and 7, and 5 for the NTSC models |
| Sord M5 | 7 | 5 and 6 |
| NES, Famicom Disk System and Dendy | 8 | 3 to 7 |
| Commodore PET | 7 | none: saves from v0.78.0 and earlier no longer load |
| Tatung Einstein | 11 | 7 to 10 |
| Oric-1 and Atmos | 10 | 8 and 9 |

Portable Spectrum snapshots (`.sna`, `.z80` and `.szx`) and Microdrive cartridge
files aren't affected.

## Building

The workspace tracks the latest stable Rust toolchain.

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
./scripts/coverage.sh
```

The shared verification gate for current systems is:

```bash
scripts/verify-current-systems.sh
```

It runs in-repository checks and conditionally runs local ROM/media smoke tests when configured assets exist. Missing local assets are recorded as skips, not failures.

## Running

Use `--help` on each binary for the complete flag set. Add `--no-default-features` when you want a headless-only build for screenshots, scripts, CI, or MCP use.

### Spectrum keyboard modes

The Spectrum starts in **Host Keyboard** mode. Type letters, digits and ordinary
BASIC punctuation using your host keyboard layout: `"`, `;`, `$`, `=`, `+` and so
on are translated into Spectrum key combinations. Host Shift is used to choose
the character, not forwarded as an extra CAPS SHIFT press. Arrow keys and
Backspace edit; Home is EDIT, and Pause is BREAK.

Hold **left Option/Alt** for SYMBOL SHIFT: **left Option/Alt+G** enters THEN,
**left Option/Alt+W** enters `<>`, and **left Option/Alt+A** enters STOP.
Hold **Shift+left Option/Alt**, then release both keys to enter extended mode;
R then enters INT. While left Option/Alt is held, letters use the Spectrum's
physical mapping, rather than characters such as macOS's `©`. Release it to
resume normal host-layout typing. Right Option/Alt (including AltGr) remains
available for layout-produced characters. Tab is not a Spectrum modifier.

The ROM still interprets the keyboard. At the K cursor, P enters PRINT, L enters
LET and R enters RUN; this mode does not let you spell out keywords or paste
whole listings. The mapping assumes normal letter mode for text. Spectrum caps
lock, graphics and extended modes still have their target-defined effects.
Unsupported characters are identified in the window title rather than replaced
with the physical key's letter. IME composition and multi-character input are
not implemented.

Choose **Machine → Keyboard → Original Keyboard** for direct target controls:
Shift is CAPS SHIFT and Alt/Option is SYMBOL SHIFT. Use this mode for games or other software that depend on raw target keys.
**Cmd/Ctrl+Shift+K** switches modes, including in Linux's plain window, which has no menu.
The window title shows the active mode. Switching modes or losing window focus
releases held target keys; releasing a translated key uses the combination chosen
when it was pressed, even if a host modifier has changed in the meantime.

### Keeping a Spectrum BASIC program

After entering `SAVE "greeting"` in BASIC, press a key at the tape prompt and
wait for SAVE to finish. Choose **Tape → Export Recording…**, or press
**Cmd/Ctrl+Shift+E**, and select a new `.tap` filename. A confirmation names the
file written. Export is separate from Save State: it creates a tape image that
the Spectrum can load through its tape interface.

The export includes every decodable recording accumulated in the current tape
session. It does not clear the recording. Cancelling the picker or encountering
an error leaves it available to export again. Existing destination files are
rejected, including loaded tape images; choose a new filename for each version.
If no decodable recording is available, the UI explains how to make one first.

To check the file independently, close the session and start the emulator with
`--tape greeting.tap --autoload-tape`. After loading, use BASIC `LIST` and `RUN`
and make another edit. The desktop File menu also provides the tape-slot picker;
start playback with Tape → Play after issuing `LOAD ""` in BASIC. Linux's plain
window, used where GTK is not installed, has no menu; use the export shortcut there.

### Keeping a VIC-20 or C64 program

To save on tape, choose **File → Insert Blank in Datasette**, then
**Tape → Play**, which stands for RECORD and PLAY together. Enter
`SAVE "GREETING"`. When BASIC says `READY.`, choose **Tape → Export Recording…**
and pick a new `.tap` filename.

To save on disk, open a disk or choose **File → Insert Blank in** drive 8, then
enter `SAVE "GREETING",8`. When the drive has finished, choose **File → Export**
for that drive and pick a new filename. The drive needs the 1541's ROM.

Emu198x never changes the file you opened. **What you save stays in memory until
you export it.** If something would lose it, such as closing the window, ejecting
the disk or changing machine, Emu198x asks first. The Spectrum's and Jupiter
Ace's tape recordings are covered too. Emu198x can't ask when you quit from the
Mac's Dock, log out or shut down, or on Linux without the GTK window.

### Using tapes with a Mattel Aquarius

Open a `.caq` tape from the **File** menu, or start with
`--tape game.caq --autoload-tape`, which types `CLOAD` and starts the tape for
you. The Aquarius can't control its recorder. To load by hand, type `CLOAD`,
press RETURN at the prompt, and only then start the tape with Cmd+T or Ctrl+T.
The ROM reads the tape at its real speed, so a long game takes several minutes.
**Tape → Fast-Forward While Playing** shortens the wait. Type `RUN` when it says
`Ok`.

To save, choose **File → Insert Blank in Cassette (.caq)**. Type `CSAVE "NAME"`
and press RETURN at the prompt. When BASIC says `Ok`, choose
**Tape → Export Recording…** and pick a new `.caq` filename.

### Keeping work from a Tatung Einstein

Open a disk or choose **File → Insert Blank in** the drive, and save to it. When
the drive has finished, choose **File → Export** for the drive and pick a new
`.dsk` filename. A script or MCP client loads the disk with `"writable": true`
and then uses `export_media`.

A blank disk has no system on it, so the machine can't start from it, or go back
to XtalDOS from a program while it is in the drive. To make one that starts,
run `BACKUP` from your XtalDOS disk and press `F` to format. Insert the blank
after you choose the drive.

There are four drives, numbered 0 to 3 as XtalDOS has them: the one the machine
came with, a second beside it, and two external ones. With your XtalDOS disk in
drive 0 and a blank in drive 1, `COPY NAME.EXT TO 1:` copies a file and `BACKUP`
with `B` copies the whole disk. `--disk`, `--disk-1`, `--disk-2` and `--disk-3`
open a write-protected disk in each drive.

`--printer-output letter.txt` plugs in a printer and keeps every byte the
Einstein sends it in that new file. In BASIC, use `PRINT#1;"HELLO"`, or
`PRINT#1:LIST` for a listing. In XtalDOS, use `COPY NAME.ASC TO LST:`.

`--serial-output line.txt` does the same for the RS-232 socket, with `PRINT#2`
and `COPY NAME.ASC TO SRL:`. Nothing can be sent to the Einstein yet. With the
socket empty, `PRINT#2` stops and waits, as it does on a real Einstein with no
cable.

The Einstein TC-01 had no cassette interface, so there is no tape to open.

Representative commands:

```bash
# Sinclair ZX Spectrum
cargo run --release -p emu198x-spectrum -- --rom 48.rom --tape game.tzx --autoload-tape

# Commodore 64
cargo run --release -p emu198x-c64 -- --rom-dir ~/.emu198x/roms/commodore-c64 --disk game.d64 --autoload-disk

# NES windowed
cargo run --release -p emu198x-nes -- game.nes

# NES with a Power Pad in port 2. R T Y U, F G H J and V B N M are its three rows
# of four. Side B is up; for a game that asks for side A, use power-pad-a.
# A script presses them as the buttons "1" to "12" on port 2.
cargo run --release -p emu198x-nes -- --input power-pad game.nes

# NES headless screenshot
cargo run --release -p emu198x-nes --no-default-features -- --rom game.nes --frames 300 --screenshot nes.png

# Atari 7800 with a light gun in port 1. The mouse aims it, and the left button
# is its trigger. Use paddles instead for two pairs of those.
cargo run --release -p emu198x-atari-7800 -- --input light-gun game.a78

# Amiga A1200 + Kickstart 3.1 + Workbench 3.1
cargo run --release -p emu198x-amiga -- --model a1200 --kickstart kick31a1200.rom --disk workbench31.adf

# Game Boy windowed
cargo run --release -p emu198x-game-boy -- game.gb

# MSX1 headless capture
cargo run --release -p emu198x-msx -- --bios ~/.emu198x/roms/microsoft-msx/msx.rom --frames 200 --screenshot msx-boot.png

# Atari 800XL agent/MCP surface
cargo run --release -p emu198x-atari-800xl -- --mcp
```

Amiga disks are write-protected, and some games will not start that way. Add
`--disk-writable` to let the machine write to them. Your files never change:
export the disk with the `export_media` script action or MCP tool to keep what
was saved.

Add `--printer-output letter.prn` to plug a printer into an Amiga's parallel
port. Every byte the Amiga sends goes into that new file, unchanged. `PAR:`
gives you exactly what the program sent, and `PRT:` adds the codes of the
printer chosen in Preferences.

Add `--printer-pages page.png` to see the printed pages instead, or as well. It
plugs in an Epson FX-80 with a colour ribbon. Choose `EpsonX` in the Amiga's
Preferences, or `Epson` on Workbench 1.2; on 1.3 and later the driver is on the
Extras or Storage disk. Text and graphics dumps both print. Each page is saved
as it comes out, as `page.png`, `page-2.png` and so on, and the last one when
you close the window or the script ends. No file is ever replaced, and blank
pages are left out. The letters are drawn for Emu198x, not copied from Epson's
ROM, so their shapes differ from a real FX-80's. See
[what the printer does](crates/epson-fx-80/README.md).

On an A600 or A1200, add `--hdf disk.hdf` to fit an IDE hard disk of up to
4 GiB. See [Amiga IDE hard disks](docs/amiga-hdf.md) for the images and
Kickstarts that work, writable export, save states, and the Workbench boot
recipe.

`--compact-flash card.img` plugs a CompactFlash card into the PCMCIA slot of
either machine. The Amiga needs a driver for it, loaded from disk. See
[Amiga CompactFlash cards](docs/amiga-compact-flash.md).

## ROMs and software

Emu198x does not ship commercial firmware, ROMs, disks, tapes, or cartridges. Provide your own lawful dumps or licensed copies. Legal availability varies by platform:

- Sinclair ZX Spectrum ROMs are commonly distributed through World of Spectrum under Amstrad’s non-commercial permission.
- C64 and Amiga ROMs are commercially licensed through Cloanto packages.
- NES and Game Boy commercial cartridges should be self-dumped; NES has no system ROM.
- Some extended systems require firmware/BIOS files before their boot surface can progress.
- The Atari 7800's BIOS is optional. Cartridges start without it, even when it is installed: add `--use-bios` to start through it.

Put each machine's ROMs in its folder under `~/.emu198x/roms`, or name another
folder with `--rom-dir`. You don't have to rename or unpack them:

- **MAME sets:** leave the zip in the folder, or give the zip itself to `--rom-dir`.
- **TOSEC files:** any file name will do, loose or zipped.

Each machine's `--help` lists the chips it recognises, or the file names it
looks for, under `Firmware:`. ROMs split over several chips are joined for
you. A ROM that matches no known dump is still used, and is named in the run
report as `unrecognised_firmware`, so patched and homebrew ROMs work. One of the
wrong size is refused.

The status docs record which local assets each smoke test expects.

### Game Boy startup in headless runs

With default DMG settings, a cartridge starts at `$0100` in the skipped-boot
state when no firmware resolves. The native launcher also looks for
`dmg_boot.bin` in `~/.emu198x/roms/nintendo-game-boy` or the directory named by
`EMU198X_GB_ROM_DIR`. `EMU198X_GB_DMG_BOOT_ROM` pins a file in preference to
either directory. If a boot ROM resolves, execution starts at `$0000`. For
repeatable skipped-boot probes, point `EMU198X_GB_ROM_DIR` at an empty directory
and unset the model's per-file override. The cartridge path supplied to
`--rom` is independent of firmware lookup.

A cartridge can disable the LCD during startup while its CPU keeps running.
Check the `run_frames` result's `stop_reason`. A `NoFrame` result ends that
batch early. If a test knows a guest readiness marker, use a bounded
`run_until_mem_change` on its address or `run_until_pc` on the ready routine.
Check `changed` or `reached` before sampling input or counting frames. For
example, the [input-loop pattern](https://github.com/code198x/code-samples/tree/main/nintendo-game-boy/patterns/assembly/framework/input-loop)
increments the byte at `$C002` when its first input-sampling frame begins.

## Verification strategy

Emu198x does not treat “boots one thing” as sufficient proof. Verification is layered:

- chip and format unit tests;
- machine wiring tests;
- real ROM/software regressions;
- CPU oracle suites and external reference suites where appropriate;
- screenshots, audio captures, scripts, and MCP probes for system-level checks.

Coverage is an audit signal, not the primary correctness gate. The testing standard is the [testing policy](https://github.com/emu198x/docs/blob/main/testing-policy.md) in the [`emu198x/docs`](https://github.com/emu198x/docs) repository.

## Repository map

- [`crates/`](crates) — Rust workspace: chip cores, format parsers, machine models, and `emu198x-*` binaries.
- [`docs/status/current-system-usability.md`](docs/status/current-system-usability.md) — authoritative current-state matrix.
- [`docs/status/outstanding-work.md`](docs/status/outstanding-work.md) — cross-system remaining work.
- [`decisions/`](decisions) — binding architectural decisions.
- [`emu198x/docs`](https://github.com/emu198x/docs) — project documentation: the [testing policy](https://github.com/emu198x/docs/blob/main/testing-policy.md), per-system status pages, plans, and the [archive](https://github.com/emu198x/docs/tree/main/archive) of superseded material.

Some source comments and older decision records still name `knowledge/chips/`, `knowledge/systems/` or `knowledge/concepts/`. Those were local working notes, never part of this repository, and are retired. `decisions/` is the public project canon.

## Documentation precedence

For current work, prefer these sources in order:

1. `RULES.md` for binding engineering rules.
2. `docs/status/` for current system state.
3. `decisions/` for architectural decisions.
4. The [testing policy](https://github.com/emu198x/docs/blob/main/testing-policy.md) in `emu198x/docs` for verification expectations.
5. [`plans/`](https://github.com/emu198x/docs/tree/main/plans) and [`archive/`](https://github.com/emu198x/docs/tree/main/archive) in `emu198x/docs` for planning and historical context.

If a status claim in an older plan or archive conflicts with `docs/status/`, treat `docs/status/` as current.

## Versioning

The system binaries stay at `0.x` by design. Production readiness is signalled per system by passing the relevant catalogue/status gate, not by an umbrella `1.0` label. See [`decisions/versioning-milestones.md`](decisions/versioning-milestones.md) and [`decisions/versioning-strategy.md`](decisions/versioning-strategy.md).
