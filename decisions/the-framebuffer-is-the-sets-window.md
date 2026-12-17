# The framebuffer is the set's window

**Status:** adopted; every core measured on both regions, and every departure
from the window stated at the constant that makes it
**Context:** #1054, #1053, `decisions/pixel-aspect-comes-from-the-raster.md`

## Decision

A core whose `Display` is a `Television` should present the window a set
displays: no more, and no less.

```text
width  = pixel_clock_hz × active_line_seconds
height = lines_per_tv_height
```

Both terms are already stated by `Display::Television`, so the correct size is
derivable rather than chosen. Everything outside that window is invisible on
the hardware. Everything inside it is visible — including border the machine
generates, and including black where the machine blanks.

## GTIA full-picture exception

GTIA retains its complete 376-pixel hardware picture, colour clocks [34,222),
in both PAL and NTSC. Heights remain 288 and 240 respectively. This follows
the user's 27 September 2026 direction to retain overscan and the original
Acid800 collision probe: the prior PAL crop at clock 36 excluded valid
collisions at clock 34. The reference is Altirra `ATGTIAEmulator::Render`.
Any optional presentation crop belongs after chip processing. The historical
audit figures below describe the earlier nominal television window.

## The Amiga is trimmed as it is shown

The Amiga's framebuffer is 384 low-resolution pixels wide and the standard
display sits off-centre in it: 41 pixels of border on the left, 23 on the
right. Moving the framebuffer would move every saved capture and every test
that reads a pixel by its beam position, so it stays where it is.

The window and video recordings show the middle 358 pixels instead, through
`MachineCore::picture_area`: the standard 320, and 19 of border each side.
Denise blanks the line beyond that on the right. Screenshots and every other
capture keep the whole framebuffer.

The trim hides up to 18 pixels at the left of a picture that fills the
overscan. A set showing the 369-pixel window above, centred on the standard
display, would hide all but six of them.

## Why "no less" as well as "no more"

Cropping tighter than the window looks harmless, because the extra is usually
border. It is not harmless on a machine whose picture can move.

The ZX80's vertical position is software-timed: firmware counts border lines
and then jumps into the display file, so a routine that counts differently
puts the picture somewhere else, and it blanks entirely during `LOAD`. A
240-line window over a 312-line frame clipped that movement while a set would
have shown it. Widening to the set's own 288 lines is not extra border for its
own sake — it is the difference between modelling the behaviour and hiding it.

The test is `a_software_moved_picture_stays_whole`, which rewrites the
firmware's border count and checks the picture both moved and survived. It
fails against the old window, which is the only reason to trust it.

## Size is derivable; position is not

The window's *size* falls out of the clock. Its *position* does not, and this
is where the rule stops short of being mechanical. What settles a position is
the chip's own timing measured from sync; see *Position, checked against the
chips* below for the pass that did that across the fleet.

Vertically the ZX80 looked as though it anchored honestly: frame line 0 is the
end of the vertical sync pulse, so the interval that follows it is what a set
blanks, and 312 less 24 is 288. The arithmetic closed. The machine does not
emit 312 lines — it emits 310 — so the subtraction was against a figure
borrowed from a broadcast field rather than taken from this one. See *The ZX8x:
subtracting from a frame the machine never emits* below.

Horizontally it did not. `FIRST_CHAR_TSTATE` was combined with a fitted border
to place both pictures inside a 320-pixel window, so deriving the window from
that pair would have been circular. #1123 resolved the choice by retaining
MAME 0.289's full 384-pixel line instead of inventing a narrower crop: the
ZX80 text begins at x=80 and the ZX81 at x=54, preserving the independently
observed 26-pixel separation. This is reference-emulator evidence, not a
measurement of a real set; the wider capture preserves optionality until one
exists.

## Under 100% has two causes

An audit that compares framebuffers against set windows cannot, on its own,
tell a crop from a chip that renders less:

- **The chip renders less.** The NES draws 256 dots and blanks the rest of the
  line, so a set genuinely shows black at the sides. The framebuffer is the
  whole picture and nothing is wrong.
- **We cropped.** The ZX80's old 83% was ours.

Separating them needs each chip's rendered-against-blanked extent, and the
reference library answers it where it covers the part.

**The chip blanks it** — marked † in the table, and said so at the constant:

- The **NES** renders 256 dots of a 341-dot line and blanks the rest.
- The **Atari 2600** emits 160 colour clocks of picture in a 228-clock line;
  the other 68 are HBLANK. A set's 187-clock window holds the 160 and black.
- The **Electron**'s service manual gives it outright — the ULA is busy "40
  microseconds of each 64", and there are "312 [lines], of which 256 generate
  pixel data". 640 dots of an 832-dot window and 256 lines of 288.
- The **BBC Micro** is the same picture from its 6845: R0 gives a 128-character
  line with R1 displaying 80, and R4/R9 a 312-line frame with R6 displaying 32
  rows of 8. Neither machine has a border colour register, so what a set shows
  outside the display is black. The BBC holds both fields of its interlaced
  picture, 640×512 against 832×576, so MODE 7's character rounding shows
  (#383); the percentages are the same.

**We cropped it** — fixed where the border was already being drawn:

- The **Amstrad CPC** held 48 characters by 270 lines, which is Caprice32's
  `CPC_VISIBLE_SCR_WIDTH`/`HEIGHT` rather than a field. Its reference is
  explicit that the border is a 17th pen "drawn during HBLANK and overscan", so
  the machine does paint the surround and we were keeping part of it. Now 52
  characters by 288 lines, both derived from the CRTC's own totals.
- The **VIC-20** was neither. Its 49% was arithmetic on a wrong clock, and the
  extent was nearly right all along; see below.

Everything unmarked and under 100% is still unclassified, and #1054 tracks the
pass.

## The measurement

Measure every profile, not every machine. The first sweep took each frontend's
default and so saw one region per core — which hid the fact that eight machines
shared the TMS9918 family's PAL shortfall, because only two of them default to
PAL. The Atari case was the same shape from the other side. A core is not
measured until both of its regions are.

`session.framebuffer.width` and `.height` against
`session.display.pixel_clock_hz` and `.lines_per_tv_height`, read from a
running machine through the shared headless script surface. All thirty answer
it. The Dragon did not when the audit first ran — its frontend kept a bespoke
`--headless --cycles` harness and rejected `--script` — and its numbers had to
be read from source until it was given the shared surface.

Nothing is parsed out of the source, and that is deliberate. The system
registry's own header records three attempts to infer its joins by pattern
matching, every one of which produced wrong answers, which is why that file
states them. Framebuffer extent needs no equivalent statement: every
`FramePacket` already carries it, so the measured value cannot drift from what
the core draws.

| Core | Framebuffer | Set's window | H | V |
|---|---|---|---|---|
| Amiga (PAL) | 768×576 | 738×576 | 104% | 100% |
| Dragon (PAL) | 744×312 | 738×288 | 101% | 108% |
| ColecoVision, MSX, Master System, Memotech MTX, SG-1000, Sord M5, SVI-328, Tatung Einstein (PAL) | 278×288 | 278×288 | 100% | 100% |
| Atari 800XL, 7800 (PAL) | 368×288 | 369×288 | 100% | 100% |
| Atari 800XL, 5200, 7800 (NTSC) | 374×240 | 373×240 | 100% | 100% |
| ColecoVision, MSX, Master System, SG-1000, Sord M5, SVI-328 (NTSC) | 280×240 | 280×240 | 100% | 100% |
| Acorn Atom (PAL) | 372×288 | 369×288 | 101% | 100% |
| C64 (PAL) | 416×312 | 410×288 | 101% | 108% |
| Spectrum 48K (PAL) | 352×296 | 364×288 | 97% | 103% |
| ZX80, ZX81 (PAL) | 384×288 | 338×288 | 114% | 100% |
| ZX80, ZX81 (NTSC) | 384×240 | 338×240 | 114% | 100% |
| Jupiter Ace (PAL) | 320×288 | 338×288 | 95% | 100% |
| Amstrad CPC (PAL) | 832×288 | 832×288 | 100% | 100% |
| NES (NTSC) | 256×240 | 280×240 | 91% † | 100% |
| Mattel Aquarius (PAL) | 352×232 | 369×288 | 95% † | 81% † |
| Atari 2600 (NTSC) | 160×240 | 187×240 | 86% † | 100% |
| BBC Micro (PAL), both fields | 640×512 | 832×576 | 77% † | 89% † |
| Electron (PAL) | 640×256 | 832×288 | 77% † | 89% † |
| Oric Atmos (PAL) | 240×224 | 312×288 | 77% † | 78% † |
| VIC-20 (PAL) | 230×288 | 231×288 | 100% | 100% |

Televisions only. The PET drives a monitor and the Game Boy and Game Gear
drive panels, so the comparison does not apply — which is `Display` doing its
job.

**†** marks a figure that is the chip rather than a crop: the core holds less
because the hardware blanks the rest, and the constant says so. Every core
under 100% is now marked.

The range is **49%–114% horizontally and 67%–108% vertically**, after the
Dragon's 202% turned out to be a misstated clock rather than an extent, and the
three Atari cores' 120% a single framebuffer height serving two regions (both
below). The 114% upper end is the ZX80/ZX81 full-line capture adopted for
#1123, not a claim that a set exposes all 384 pixels.
#1054 opened citing 86%–104% and 83%–108%, drawn from the seven cores that had
been looked at. Horizontally that upper bound held; the floor did not, and the
vertical spread is half again as wide.

## The pattern the numbers make

Six TMS9918 machines landed on exactly 288×240 and 103%/100%, and the same
chip on a PAL profile landed on 104%/**83%** — because 240 lines in a 288-line
window is 83%. The identical shortfall the ZX80 had before #1053, from the
identical cause: **an NTSC-shaped buffer on a PAL machine**.

Measuring default profiles hid how wide that was. Only the MTX and the
Einstein default to PAL, so only they appeared; the ColecoVision, MSX, Sord M5,
SVI-328, SG-1000 and Master System all had it too, on profiles the first sweep
never selected. Eight machines, one constant. `VdpRegion` and the Sega VDP's
own region now size the field, and the border is what it has left over around
the 192 lines the chip draws: 24 on NTSC, 48 on PAL. Fixed.

The Acorn Atom's 84% was a borrowed figure of a different kind. It sized its
picture from the shared VDG crate's `TEXT_VISIBLE_FRAMEBUFFER_HEIGHT`, 243 —
which is a VDG-generic "visible" figure that the Dragon places as a sub-window
inside its 312-line overscan frame. Correct for what the Dragon does with it,
and not a set's field. The Atom now states its own; the shared constant stays.

The Jupiter Ace made a ninth, from the same cause in its own video code: its
border comment said it was copying the ZX81 ULA's 24 lines "so screenshots
match the period look". #1053 then moved the ZX81 to the set's own field and
the Ace did not follow. Fixed the same way — the border is `(288 - 192) / 2`,
written as that expression rather than as 48, because the arithmetic is the
justification.

The three Atari cores were that error's mirror, at 120%. `FB_HEIGHT` was
`ACTIVE_HEIGHT + BORDER_TOP + BORDER_BOTTOM` with `ACTIVE_HEIGHT` already 240 —
the whole NTSC field — so 48 lines of border were added to a figure that had no
room for them, and the same height then served both regions. It is correct for
PAL, which is why it survived.

GTIA and MARIA now take a region and size the field from it, with the border as
whatever is left over: nothing on NTSC, 24 lines on PAL. Both regions of all
three machines now sit at 100% vertically.

Neither pattern is visible from one core at a time, which is the argument for
having measured all of them at once.

## The VIC-20: an extent that was a clock

The audit read the VIC-20 at 49% horizontally, by far the worst figure in the
fleet, and its border comment was one of this entry's own drift triggers
verbatim — "VICE typically render ~30-40 px of border each side... a clean
approximation that matches the period look".

Widening to match would have been wrong. `PAL_PIXEL_CLOCK_HZ` was 8.867 MHz on
the reasoning that the VIC fetches one character of eight pixels per machine
cycle, and the constant checked itself against the line time — a check it
cannot fail, because doubling the pixel count and the clock together leaves the
microseconds unchanged.

VICE settles it in a comment:

```text
#define VIC_NTSC_SCREEN_WIDTH  260   /* 65 cycles * 4 pixels */
#define VIC_PAL_SCREEN_WIDTH   284   /* 71 cycles * 4 pixels */
```

Four pixels a cycle. A character spans two cycles, 22 columns occupy 44 of 71,
and the display fills three quarters of the line rather than the third the
eight implied. The published pixel aspects agree: VICE's `vic_get_pixel_aspect`
gives PAL 1.66574035 and NTSC 1.50411479 from codebase64, and these clocks
derive 1.6656 and 1.5000 where the old ones gave exactly half each.

So the horizontal extent was never 49%. At the corrected clock the old 224-wide
buffer measures 97% of a PAL window — and 224 is, to the pixel, VICE's own
`VIC_PAL_NORMAL_DISPLAY_WIDTH`. Only the height was short, at 216 of 288.

Two lessons, and the second is the one that generalises:

- **A ratio far outside the fleet's spread is a reason to check the terms, not
  to move the number.** The Dragon's 202% was the same shape, caught the same
  way.
- **A constant that checks itself against a figure both its terms cancel out of
  is not checked at all.** Both the VIC-20's clock and the eight it was derived
  from reproduce the line time exactly.

## The last two, settled by MAME

Both machines held exactly their character grid with no border at all, and
neither machine's documentation in the project's reference notes (unpublished)
covers what their chips put outside the active area. MAME's driver sources do, in one line each.

**The Oric blanks it.** `mame/tangerine/oric.cpp`:

```text
screen.set_raw(12_MHz_XTAL / 2, 64*6, 0, 40*6, 312, 0, 28*8);
```

A 6 MHz dot clock; a 384-dot line whose visible window is dots 0 to 240; 312
lines whose visible window is lines 0 to 224. That visible area is *exactly*
what this project already held, and everything outside it is blanking rather
than border. So the Oric joins the BBC and the Electron: 77% and 78% are the
hardware, and the constants now say so.

**The Aquarius draws it, from screen cell 0.** `mame/mattel/aquarius_v.cpp`
builds a 44 x 29 tilemap, and `get_tile_info` gives rows 0, 1, 27, 28 and
columns 0, 1, 42, 43 the tile `m_videoram[0]` with the attribute
`m_colorram[0]`. The machine has no border colour register; the surround is
the top-left screen cell repeated, which is why writing `$3000` recolours the
whole border. `set_raw`'s 352 x 232 visible area agrees with that grid.

Adding it takes the Aquarius from 87% / 67% — the worst figure in the fleet —
to 95% / 78%, and the width is now MAME's 352 to the pixel. Border and display
go through one path, because on this machine they are the same thing.

**And the row count the border exposed.** MAME's grid gives 25 display rows —
borders at 0, 1, 27, 28, leaving 2 to 26 — where this project drew 24, which is
what its own header and the reference's "1 KB screen" describe. The BASIC ROM
settles it, and the answer is that both were half right.

Its screen clear walks `$3028` to `$33E8`: 960 bytes, 24 rows, starting one row
*in*. Its scroll copies 920 bytes from `$3050` to `$3028` and blanks the row at
`$33C0`. Neither touches `$3000`. So BASIC's text area is 24 rows — rows 1 to
24 of a screen RAM the hardware scans 25 rows of.

Drawing 24 rows from `$3000` therefore did two wrong things at once: it drew
row 0, which BASIC never writes, and it clipped `$33C0`-`$33E7`, which is
BASIC's **last line**. Poking both proved it — `$3000` appeared on screen and
`$33C0` did not, so the bottom line of every Aquarius screen was invisible.

At 25 rows the framebuffer is 352 x 232, MAME's `set_raw` visible area to the
pixel, and 95% / 81% of a set's window with the remainder blanked by the chip.
`the_last_line_basic_writes_reaches_the_screen` fails at 24 rows.

The lesson is the one this audit keeps producing: the extent work did not find
this, but asking *what does the chip put outside the picture* did. A border
question turned out to be a missing row of the picture.

## Every core, classified

The rule allows three answers, and each core's constant now gives one of them
in its own doc comment. This is the list, and it is complete.

**Holds the window** — fourteen profiles across eleven machines, within a pixel
or two on both axes: the Atari 800XL and 7800 on both regions, the 5200 on
its only one; the
ColecoVision, MSX, Master System, SG-1000, Sord M5, SVI-328, Memotech MTX and
Tatung Einstein; the Amstrad CPC; the VIC-20 on both regions.

**Holds less, because the chip blanks the rest** — six machines, each citing
what says so:

| Core | | Source |
|---|---|---|
| BBC Micro | 77% / 89% | 6845 R1 = 80 of R0's 128; R6 = 32 rows of R4's 39 |
| Acorn Electron | 77% / 89% | service manual: ULA busy "40 µs of each 64", "312, of which 256 generate pixel data" |
| Oric Atmos | 77% / 78% | MAME `set_raw` visible area is dots 0-240 of 384, lines 0-224 of 312 |
| Mattel Aquarius | 95% / 81% | MAME `set_raw` 352 x 232, and a 44 x 29 tilemap that agrees |
| NES | 91% | 256 dots rendered of a 341-dot line |
| Atari 2600 | 86% | TIA emits 160 colour clocks in a 228-clock line |

**Holds more, deliberately** — four machines, each saying why:

| Core | | Why |
|---|---|---|
| C64 | 101% / 108% | the whole 312-line PAL frame, so a raster interrupt inside the vertical interval is visible; width is the VIC-II's own cycle numbering |
| Dragon | 101% / 108% | the same choice, for the same reason — it is an overscan frame |
| Amiga | 104% | 768 is the standard PAL-hires overscan figure the tooling and the catalogue's frame hashes are built on |
| Acorn Atom | 101% | three pixels, from the shared VDG crate's asymmetric 60/56 border |
| ZX80, ZX81 | 114% | MAME's full 384-pixel line, retained because no evidence anchors a narrower crop; it preserves the machines' measured x=80/x=54 origins |

**Holds less, and cannot yet say whether that is right** — the Jupiter Ace
holds 320 pixels against a 338-pixel window. Its horizontal anchor is still a
constant fitted to that chosen window; the ZX80/ZX81 MAME evidence does not
automatically transfer to different hardware.

The Spectrum's 97% / 103% is the same shape from the ULA's border count rather
than the field, and stays for the same reason the Amiga's does: the
catalogue's committed frame hashes are taken against those dimensions.

## The horizontal border was the vertical one's twin

Fixing the fields left a band of cores at 103% and 104% across — the TMS9918
family, the Sega VDP, GTIA and MARIA. All four chips held their horizontal
border as a round constant, 16 pixels a side on the VDPs and 32 on the Ataris,
region-independent. A single figure cannot match two windows any more
horizontally than it could vertically: 5.369318 MHz over 52.148 µs is 280
pixels and 5.34375 MHz over 52.0 µs is 278.

So the horizontal border is now what the line has left over around the active
area, exactly as the vertical one is what the field has left over: 12 and 10
or 11 pixels on the VDPs, 27 and 24 on the Ataris. Sixteen profiles across ten
machines moved from 103-104% to 100%.

Worth noticing that the vertical pass did not prompt this. The same mistake sat
in the same constants, one line apart, and survived four separate visits to
those files — because each visit was measuring the axis it had come to fix.

## Position, checked against the chips

The size pass left every window derived and every window's *placement*
assumed: the active area was centred in the window, and the window itself was
anchored to whatever per-core constant already existed. This section is the
pass that checked those assumptions against the chips' own timing. Four came
out right, three came out wrong, and one is still open.

**Centring is a claim about the chip, not a default.** A set's window is a
fixed interval measured from sync, so where the picture lands inside it is
decided by where the chip scans the picture relative to its own sync — never by
arithmetic on the window. Two chips make the point in opposite directions.

The **Atari 8-bit** centres exactly. Altirra's GTIA chapter gives the
228-colour-clock line a visible range of `$22`-`$DD`, 188 colour clocks, with
the normal playfield at `$30`-`$CF`; the visible range's midpoint falls on the
playfield centre at the `$7F`/`$80` boundary, 14 colour clocks of border either
side. Centring reproduces the hardware because the hardware is centred.

The **TMS9918 family** does not. Table 3-3 splits the line 13 border, 256
active, 15 border — the picture sits off-centre in what the chip scans. It is
still all but centred in what a set *shows*, because the chip's sync and back
porch put the active area's midpoint 35.57 µs into the line against a broadcast
picture centre of 35.5 to 35.7. Under a pixel, and less than the two published
back-porch figures disagree. The answer was right; the reason was not the one
the code gave.

**Vertically the same chips were out, and by more than a pixel.** Table 3-3
gives the TMS9918's 262-line frame as 27 lines of top border, 192 active and 24
of bottom, with 19 blanked — 243 scanned, of which a set shows 240. Centring
put the picture a line and a half above where the chip scans it. MAME's
`315_5124.h` states the same 27 and 24 for the Sega VDP and adds the PAL pair
the TI manual never tabled, 54 and 48; those restore the same 19 blanked lines
and hold the same 27:24 ratio, which is the check that they belong to this
frame rather than another chip's. Both crates now place the picture at 25 and
51 rather than 24 and 48.

**The Sega VDP has three picture heights, and only the position moves.** Mode
4 on the 315-5246 scans 192, 224 or 240 lines. The window does not resize —
it is still what a set shows, 240 lines on NTSC and 288 on PAL — so a taller
picture is bought entirely out of border. `315_5124.h` tables the scanned
borders for each, and the same 19 blanked lines survive every row, which is
the check that they belong to this frame:

| Region | Active | Scanned border (top, bottom) | Scanned | Shown | Placed at |
|---|---|---|---|---|---|
| NTSC | 192 | 27, 24 | 243 | 240 | 25, 23 |
| NTSC | 224 | 11, 8 | 243 | 240 | 9, 7 |
| NTSC | 240 | 2, 1 | 243 | 240 | 0, 0 |
| PAL | 192 | 54, 48 | 294 | 288 | 51, 45 |
| PAL | 224 | 38, 32 | 294 | 288 | 35, 29 |
| PAL | 240 | 30, 24 | 294 | 288 | 27, 21 |

The crop is what the chip scans less what the set shows — three lines on
NTSC, six on PAL — split as evenly as the count allows with the odd line
coming off the larger top border. That is the same rule the 192-line row
already followed, stated once instead of tabulated per mode.

NTSC at 240 is the row MAME does not table, and the arithmetic says why: 262
lines less 19 blanked less 240 active leaves three for the entire border, so
a 60 Hz set has nowhere to put the picture and shows none of it as border.
The mode is documented as unusable there, and this is the shape of the
reason. The 2 and 1 come from splitting those three lines in the 224-line
row's 11:8 ratio; nothing downstream depends on the split, because the set
crops both away.

The **Atari 8-bit** moved a line for a different reason. ANTIC's display is
scan lines 8-247 in both regions, but the Altirra manual puts vertical sync at
lines 251-253 on NTSC and 275-277 on PAL. On NTSC the 22 lines outside the
display are exactly the 22 a set hides, so the display *is* the field and there
is nothing to place — which is the check on the method, because that case
already read zero. PAL moves sync 24 lines later, and blanking that runs from
two and a half lines before the broad pulses to line 23 of the field puts the
display 23 lines down rather than 24.

**Three cores were already derived and stay put.** The CPC computes its window
from CRTC register values — 64 characters a line, sync at character 46, 39 rows
with sync at row 30 — and the residual against a proper porch model is under
one character. The 2600's window opens where the frame's leftover blanking
ends, within two or three lines of the standard interval. MARIA's NTSC window
starts on the first raster the 7800 reference says MARIA attempts to display.

**One is open.** MARIA's PAL placement has no source: the 7800 reference is an
NTSC document, `VISIBLE_TOP` is a single constant for both regions, and MAME's
PAL 7800 screen describes a different display list rather than the same picture
moved. Where PAL MARIA puts vertical sync would settle it, the way Altirra
settles it for ANTIC.

**And one depends on the firmware.** The VIC-20's screen origin is software:
registers 0 and 1 set it, and the KERNAL's defaults are what put the picture
where it sits. The VIC-I honours both (#1087), and the window start comes from
MAME's `mos6560.h`. That makes the KERNAL part of the position, and the KERNAL
is regional: 901486-06 writes 5/25 for the 6560, 901486-07 writes 12/38 for
the 6561. Each centres its own chip's picture. The wrong one boots but moves
the picture — a PAL KERNAL on NTSC runs the 22nd column off the right edge
(#1536) — so each model looks for its own regional KERNAL file first.

## The ZX8x: subtracting from a frame the machine never emits

Both Sinclair machines placed their window at `LINES_PER_FRAME - FB_HEIGHT`,
which is 24. It read as a derivation and it was not one.

`LINES_PER_FRAME` is 312 in both crates, and in both it is a free-run ceiling —
the bound that stops `run_frame` hanging on firmware that never syncs. Neither
machine emits it. Sinclair's ROMs emit **310 lines**: the ZX80's frame measures
64,167 T-states and the ZX81's 64,163, which at 207 a line is 310.0 for both.
Tynemouth Software's "How the ZX80 Generates Video" (2023,
<http://blog.tynemouthsoftware.co.uk/2023/10/how-the-zx80-generates-video.html>)
tabulates the UK field outright — 6 lines of sync, 56 of pad, 192 of text, 56
of pad, 310 in total.

So the placement was arithmetic on a number from somewhere else, and it put the
text area 16 lines high in the window.

**What settles it is the pad, and the pad is the ROM's.** These machines have
no video chip to scan a picture relative to sync; the pad *is* the timing
measured from sync, because frame line 0 is where the sync pulse ends and the
pad is what the ROM counts out before the first character row. The check that
the pad is placing the picture in the *set's* window, rather than merely
existing, is that it is region-selected in exact proportion to the region's
active-line count:

| | UK / 50 Hz | USA / 60 Hz | Difference |
|---|---|---|---|
| ZX80 pad, per Tynemouth | 56 | 32 | 24 |
| ZX81 `MARGIN` (`$4028`) | 55 | 31 | 24 |
| Lines a set shows | 288 | 240 | 48 |

Twenty-four is exactly half of forty-eight. Each machine pads to its own
region's active area plus the same small overscan allowance, on both sides.
That is a statement about where the source puts the picture relative to its own
sync — the thing this section demands — and it happens to mean the window is
centred on the text area. Centring is the conclusion here, not the assumption.

Both crates now derive it: `FIRST_VISIBLE_LINE = FIRST_TEXT_LINE -
(FB_HEIGHT - TEXT_LINES) / 2`, with `FIRST_TEXT_LINE` the ROM's pad. The
cursor moves from framebuffer row 216 to 232 on both machines.

Two things this does not settle. The ZX81's `MARGIN` reads 55 where the model
emits 56 — a one-line question, filed as #1118 rather than picked. And none of
this is an external capture: it is a reference, a measurement of our own field
length, and a proportion. #295 and #297 still want EightyOne or zxsp.

**And the height itself now follows the strap.** The vertical *placement* was
derived first and the vertical *extent* was not: `FB_HEIGHT` stayed a plain
`const` at 288 for every ZX81, so a 60 Hz board painted into a PAL-sized buffer
while its runtime declared a 240-line one — this entry's own drift trigger, *a
288-line buffer on an NTSC one*, sitting in the crate that the vertical pass had
just visited. It survived that pass for the reason such things usually do:
nothing asserted the NTSC picture at all, and the 50 Hz path the goldens
exercise was right.

`MARGIN` is the primitive now — 55 lines at 50 Hz and 31 at 60, from the ROM —
with the text line, the window height and the pad all derived from it, and the
buffer reallocated when the strap moves. `Zx81Video::framebuffer_height` reads
back off the buffer rather than stating it a second time, which is what the
GTIA does and what stops the two disagreeing again.

The check that it is right is that **`FIRST_VISIBLE_LINE` comes out the same on
both boards**: 56 - 48 at 50 Hz and 32 - 24 at 60. Both terms move, by 24 and by
12 either side, and the difference does not — which is the proportion this
section already relied on, now doing a job instead of being an observation. If a
region's height is ever wrong again, that invariance breaks and says so. #1119.

**The ZX80 followed, and its failure was the quieter one.** It did not
contradict itself: `region()` returned `Region::Pal` for every profile and
`display()` reported `PAL_ACTIVE_LINES` outright, so nothing disagreed with
anything and the extent audit read it as 100%. A USA board simply could not be
selected. An absent capability rather than a wrong answer — which is exactly why
it outlived the ZX81's, and worth remembering when an audit comes back clean:
**a machine that only claims one region can only be measured against that one.**

Its strap is a diode. `zx80-hardware-searle.txt` gives the electrical path — D6
"indicates whether UK 50Hz or USA 60Hz display is to be used (via D11)", and
"D6 will be low for USA (due to D11 pulling D6 low when /KBD is low)" — and
`zx80-video-generation-tynemouth.txt` the rest: the diode is "fitted at D11" on
USA models and "omitted" on the UK one, and the firmware reads it "each cycle"
to decide the padding. So the crate owes the strap one bit on the keyboard read
and a window the right size for what the ROM then does; it does not model the
field length, because the ROM produces it.

Both fields close exactly against their pads, which is the check that the
figures belong together rather than being separately quoted:

| | sync | pad | text | pad | total |
|---|---|---|---|---|---|
| UK | 6 | 56 | 192 | 56 | **310** |
| USA | 6 | 32 | 192 | 32 | **262** |

#1133.

The horizontal axis was subsequently resolved for ZX80/ZX81 by #1123's
full-line MAME capture. `FIRST_CHAR_TSTATE` remains a ROM timing measurement;
the capture origin is no longer inferred from it.

## Defects the audit surfaced

- **The Amiga stated no display at all.** `AmigaRuntimeKind` forwards
  `MachineCore` by hand, method by method, and `display` was not among them.
  That method has a default returning `None`, so the omission compiled and
  answered "unstated" for a machine whose three inner runtimes each state a
  television — and the harness fell back to square pixels on a machine whose
  pixels are 1.04. Fixed; `variant_dispatch.rs` covers the class rather than
  the instance.
- **The Dragon stated half the clock its framebuffer fills at.** 744 pixels
  cannot fit a 52 µs line at 7.09 MHz. The Atom settled which half was wrong:
  same MC6847, same stated constant, 372 pixels emitted. The Dragon expands
  that picture into a 744-wide PAL overscan frame by writing every pixel twice
  — a plain doubling that carries no extra detail, done to give the overscan
  frame roughly square pixels. Its pixels were therefore derived twice as wide
  as the ones it emits. Fixed by stating the rate the framebuffer fills at;
  the pixel aspect moves from 1.041 to 0.5205 and the extent from 202% to
  101%.
- **The PAL Master System ran on the PAL MSX's clock.** `sega-vdp` held
  5.34375 MHz, half a 10.6875 MHz crystal — the figure for a PAL 9929A, not
  for this machine. A PAL Master System runs from twelve times the PAL colour
  subcarrier, the VDP taking master ÷ 10 and the Z80 master ÷ 15. The machine's
  own `PAL_PSG_CLOCK_HZ` has been 3546893 all along, so the two constants
  disagreed by 0.44% inside one fleet. MAME's `sms.cpp`, Genesis Plus GX's
  `system.c` and the SMS reference all give 53203424 for the master. Fixed;
  the PAL window narrows from 278 to 277.
- **The Dragon was off the shared headless surface.** Every other frontend
  took `--script`; this one grew a harness of its own first and never gained
  it, so `main.rs` routed the flag to a parser that rejected it. That put the
  machine outside everything built on the common query paths, and meant the
  audit had to special-case it — reading numbers from source, which is exactly
  the inference this project avoids elsewhere. Fixed; the Dragon's row above
  is now measured like the rest.

## What blocks the rest of the fleet

**Goldens.** Changing a framebuffer's dimensions invalidates every frame hash
and screenshot taken against it. The ZX80 and ZX81 could move because neither
has committed image goldens. The catalogue systems cannot move so cheaply.

That is now the only blocker. The instrument exists.

## Drift triggers

Re-read this entry when you catch yourself writing:

- a framebuffer size chosen to fit the picture snugly
- "the extra is only border, so cropping it is free"
- a border constant picked to look right in a screenshot
- an extent audit that reads under-100% as a crop without checking what the
  chip blanks
- a 240-line buffer on a PAL profile, or a 288-line buffer on an NTSC one
- a framebuffer constant written `ACTIVE + BORDER + BORDER` without checking
  the sum against the set's window
- a new hand-written `impl MachineCore` — every trait method that has a
  default fails silently rather than at the compiler
- an extent measured from a frontend's default profile, which sees one region
  and calls the core done
- a ratio far outside the fleet's spread treated as a number to move rather
  than terms to check — twice now it has been the pixel clock
- a constant justified by a check both its terms cancel out of, such as pixels
  a cycle against the line time
- a border thickness written as a round number — 16, 24, 32 — rather than as
  what the line or the field has left over
- a picture centred in its window without checking where the chip scans it
  relative to sync — the Atari is centred, the TMS9918 is not
- a PAL geometry constant inferred from an NTSC document without saying so
- fixing one axis of a geometry constant without looking at the other, which is
  how a horizontal border survived four visits to the file that corrected the
  vertical one
- a geometry constant left as a plain `const` on a machine that has two
  regions, especially while the constant *next to it* is being derived — the
  ZX81's window position was derived from the ROM's pad in one pass and its
  window height stayed 288 for every board through the same pass
- a region-dependent quantity read back from anywhere but the thing it sized:
  state the height once, at the allocation, and have callers ask the buffer
- a window position written as `FRAME_LINES - VISIBLE_LINES` without checking
  that the machine emits `FRAME_LINES` — on the ZX8x it emitted 310 and the
  constant said 312
- a frame-length constant doing two jobs: a free-run ceiling for firmware that
  never syncs is not a field length, and geometry derived from it is derived
  from nothing
- a software-timed machine given a fixed-raster machine's reasoning because the
  numbers are the same shape
- geometry copied into a test as a literal rather than imported — five ZX8x
  tests each held their own copy of the text area's top, every one fitted to a
  framebuffer height that had since changed
