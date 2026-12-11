# Synthetic firmware (boot evidence)

Fully-free ROM images containing no code from any manufacturer's firmware.
Each machine's family repository builds and checks its own images; this
folder holds pinned copies of the ones the suite reads, listed in
[`../family-images.toml`](../family-images.toml) and refreshed with
`scripts/family-images.py`. Only the two Amiga Kickstart images are built
here, by [`build-synthetic-firmware.py`](build-synthetic-firmware.py). They
exist so that a machine which
needs a ROM it cannot legally publish can still answer *something* about
starting up, on every push, by anyone.

## What this proves, and what it does not

**Proves:** the reset vector is fetched, the ROM is readable where the
memory map says it is, the CPU executes, the video chip takes its register
writes, and a frame reaches the framebuffer.

**Does not prove:** that the manufacturer's firmware boots. That is a
stronger claim, and it is available only where the real ROM may be
distributed — the Sinclair and Amstrad line, which cold-starts its own
firmware in CI.

The two are both "boot evidence" and they are not the same evidence.
Anywhere they are reported together they should be worded differently;
collapsing them into one word is how a status page starts overclaiming.

## Machines that share nothing

Two of these have no background register at all. The Oric keeps colour in
the text stream as attribute bytes and the Atom drives a 6847 whose mode
comes from pins rather than registers, so both are flooded by *filling video
RAM* instead of writing one port. The Atom's `$BF` is a semigraphics-4 cell
— bit 7 set, colour 3, all four blocks lit — which needs no mode change.

The Atom also shows why the reset vector is worth checking rather than
assuming: its `$D000-$FFFF` maps to `rom[0x3000..]`, so `$FFFC` lives at
`rom[0x5FFC]`, not where a flat image would put it.

The VIC-20, Atari 5200 and Amiga each drive their own display hardware on
their own CPU, so each gets its own few instructions rather than a shared
program. What they have in common is only the shape of the proof: write the
one register that floods the display, then spin.

| Machine | CPU | Register | Result |
| --- | --- | --- | --- |
| VIC-20 | 6502 | `$900F` — screen, polarity and border in one byte | displayed raster red |
| Atari 5200 | 6502 | `COLBK` at `$C01A` | **entire frame** uniform |
| Amiga | 68000 | `COLOR00` at `$DFF180` | raster red edge to edge |
| Oric Atmos | 6502 | none — paper attributes filled into video RAM at `$BB80` | **entire frame** uniform |
| Acorn Atom | 6502 | none — semigraphics-4 cells filled into video RAM at `$8000` | display area one colour |
| Mattel Aquarius | Z80 | none — spaces at `$3000`, one colour attribute at `$3400` | **entire frame** uniform |
| Jupiter Ace | Z80 | none — glyph 0 redefined in character **RAM** at `$2C00` | display area solid ink |
| Amstrad CPC | Z80 | 6845 built from scratch, then Gate Array pen 0 + border | **entire frame** uniform |
| BBC Micro | 6502 | 6845 built from scratch, then all 16 logical colours mapped to one physical | **entire frame** uniform |
| Dragon 32 | 6809 | 6144 bytes of display RAM filled at `$0000` | display area lit |
| Acorn Electron | 6502 | ULA palette at `$FE08-$FE0F` — every logical colour remapped | **entire frame** uniform |
| Commodore PET | 6502 | screen RAM filled with a glyph the character ROM defines as solid | display area lit |
| Sinclair ZX80 | Z80 | `D_FILE` pointer set at `$400C`, display file written | display area lit |
| Sinclair ZX81 | Z80 | `D_FILE` pointer set at `$400C`, display file written | display area lit |

### The ZX80/ZX81 prove less than they look like they do

On real hardware the **CPU** generates the picture: the Z80 executes through
the display file while the ULA forces NOPs and turns the fetched bytes into
video. **This emulator does not model that.** Its ULA reads the `D_FILE`
pointer from `$400C` and renders the display file directly.

So a pass proves the CPU executed and wrote `D_FILE` plus a display file. It
proves **nothing about display generation**, because there is nothing here
to exercise. On a faithful implementation the same image would prove
considerably more — or fail. Said plainly here because "the ZX81 boots" would
otherwise sound like the machine's defining behaviour had been verified.

These two also have no other route. Amstrad's permission stops at the
machines Amstrad bought; the ZX80 and ZX81 rights sit with Nine Tiles, so
synthetic firmware is not the cheap option for them, it is the only one.

Their firmware must point `I` at a character set before anything legible
appears — bitmaps live at `I << 8 | char << 3 | line`, as on hardware. The
image sets `I` to the page the real ROM uses, and the ROM is zero-filled
there, so glyph 0 is blank and the display file is written with that glyph
*inverted* — solid only because inverting blank sets every pixel.

The test therefore depends on two separate things the firmware must do, and
on neither being true by accident. A glyph already solid in ROM would light
the screen with the CPU switched off, which is the trap the PET's character
ROM avoids the same way.

Before #1030 the character address was hardcoded to `$0000` and these images
were built around it. They no longer need the trick, and exercise `I`
instead.



### The Electron: the screen was never the problem

Its ULA powers on with all eight palette registers at `$FF`, which decodes
to **all sixteen logical colours white**. Filling screen RAM proves nothing:
`$FF` and `$00` both leave the frame 100% white, because the content is
invisible rather than unwritten — and that failure looks exactly like a
machine that never ran.

Writing the palette skips the screen entirely. The mapping is scrambled: the
ULA stores each register inverted (`written EOR $FF`) and draws one colour's
red, green and blue from non-contiguous bits of a register *pair*. The
values used were derived by working backwards through the crate's own
`decode_palette`, not guessed.

### The PET: monochrome, so the signal is character output

There is no colour to flood. The synthetic character ROM defines **glyph 0
as blank and glyph 1 as solid**, and the KERNAL fills screen RAM with glyph
1.

That split is deliberate and load-bearing. A character ROM whose every glyph
was solid would light the screen *without the CPU doing anything*, and the
test would pass on a machine that never executed an instruction — precisely
the failure this whole exercise exists to remove. Power-on screen RAM holds
glyph 0, so the display can only light if the fill ran.



### The two that must build a display first

Every other machine here has *something* on screen at power-on, so one
register write or one screen fill is enough. The CPC and BBC have a 6845
whose registers are all zero at reset — there is no raster at all until the
firmware makes one.

Their programs are an order of magnitude longer than the rest, around 170
bytes against a dozen, and almost all of it is CRTC setup. That makes them
the strongest of the synthetic proofs: a pass means dozens of instructions
executed in the right order, the CRTC took every register write, the Gate
Array or Video ULA took its own, and a frame came out. Their controls
render black for a stronger reason than the others — not "nothing was
coloured" but "no display exists".

The register values are an ordinary text-mode screen for each. They are not
tuned, because the claim is that the machine runs and paints, not that it
paints correctly.

The BBC never fills the screen: all sixteen logical colours are mapped to
one physical colour, so whatever uninitialised RAM holds, the frame comes
out uniform. That keeps the test about the video path rather than about what
RAM happened to contain.

Only the 5200 comes out fully uniform. ANTIC's DMA is off at power-on, so
with no display list fetched there is nothing but background. The VIC-20's
displayed raster is 176x184 inside a 224x216 buffer and the Amiga leaves a
blanking band, so both are asserted as a majority of the frame rather than
all of it — the Amiga's remaining 1536 pixels are the same band a real
Kickstart leaves black.

The VIC-20 is also given zero-filled BASIC and character ROMs. A blank
character generator matters: every glyph the VIC fetches is then all
background, so uninitialised screen RAM cannot speckle the frame.

### The Dragon's two traps

Both looked exactly like a broken renderer, and neither is guessable from
outside the machine.

**The VDG is in a graphics mode at reset, not a text mode.** The SAM display
base is `$0000` — real firmware moves it to `$0400` — and the mode PIA1's
port B selects needs 6144 bytes, not the 512 a 32x16 text screen would.
Filling 512 bytes fills an eighth of the display.

**The fill needs time.** 6144 iterations outrun ten frames, so a short run
leaves the screen part-filled. It completes by about 120 frames; the test
runs 200.

Both were found by **reading memory back** rather than by staring at pixel
counts. Once the bytes were provably in RAM, the renderer stopped being the
suspect and the question became what the VDG was fetching — which is the
question that had the answer. Three earlier attempts had gone the other way
and got nowhere.

## Every image has a control

Each of the three ships a `-control` twin that spins immediately without
touching any hardware, and each test asserts the control renders **none** of
the expected colour.

This is what makes the colour evidence rather than a value someone liked the
look of. Without it the test says "the framebuffer is red"; with it the test
says "the framebuffer is red *because our code ran*, and is black otherwise".
The expected colours were chosen this way — measured against "never ran",
not assumed.

**Not every control renders black.** The VIC-20, 5200, Amiga and Oric all
do. The Atom does not — a 6847 with no programming still paints its
alphanumeric screen, so "never ran" there is green on dark green. Nor does
the Aquarius, which powers on light blue.

The assertion that survives every case is *"a colour appears that the
control does not contain"* — not *"the frame stopped being black"*, which
was only ever true of some of them. Where the power-on frame is a known
constant, the control test pins that too, so a machine drifting off its
power-on state is also a failure.

The Jupiter Ace deserves its own note: its character set is RAM, so
redefining glyph 0 floods the screen in eight stores rather than a loop over
the display. Power-on video RAM already holds glyph 0 everywhere.

## Why one script covers six machines

The MSX, Memotech MTX, Sord M5, Spectravideo SVI-328, ColecoVision and
Tatung Einstein all drive a TMS9918, so the program is identical
everywhere: point the backdrop at a colour the power-on state does not
hold, enable the display, spin. Only the I/O ports differ.

| Machine | Image | VDP control port |
|---|---|---|
| MSX | `msx.rom` | `$99` |
| Memotech MTX | `memotech-mtx.rom` | `$02` |
| Sord M5 | `sord-m5.rom` | `$11` |
| Spectravideo SVI-328 | `spectravideo-svi-328.rom` | `$81` |
| ColecoVision | `coleco-colecovision.rom` | `$BF` |
| Tatung Einstein | `tatung-einstein.rom` | `$09` |

The TMS9918's palette is fixed in silicon, so unlike the Sega cartridges
nothing needs loading into colour memory — the backdrop is an index in
register 7. Entry 15 is white; entry 0, the power-on value, is
transparent. A machine that never ran the firmware cannot show white.

Each machine's test also asserts that firmware which **programs nothing**
fails the same check. An assertion nobody has watched fail is not evidence
of anything — see
[a gate nobody runs is a silent gate](../../decisions/a-gate-nobody-runs-is-a-silent-gate.md).

## Regenerating

```sh
python3 test-data/synthetic-firmware/build-synthetic-firmware.py          # Amiga images
python3 test-data/synthetic-firmware/build-synthetic-firmware.py --check  # compare, as CI does
python3 scripts/family-images.py --update                                 # the pinned family copies
```

Deterministic; regenerating should produce no diff.
