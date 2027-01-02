# epson-fx-80

An Epson FX-80 nine-pin printer. It takes the bytes a computer sends to its
printer port and draws the pages, as PNG pictures at 360 pixels to the inch. It
knows nothing about the computer. The Amiga uses it for `--printer-pages`.

## Why this printer

Workbench has a driver for it in every release from 1.2 to 3.1, and its commands
are documented in full in the *FX Series Printer User's Manual*, volume 2
(Epson America, 1984). Where that leaves a detail open, this follows the
nine-pin sections of the *Epson ESC/P Reference Manual*. Commodore's own MPS
1230 and MPS 1250 have an FX-80 mode: the *Service Manual MPS 1230* (Commodore,
1989) supplied the national characters.

Workbench's drivers print in colour unless Preferences says otherwise, so this
printer also has the four-colour ribbon that Epson's JX-80 added.

## What it prints

- Pica, elite, compressed, proportional and expanded text; emphasized,
  double-strike, italic, underlined, superscript and subscript; nine countries'
  characters, and characters the computer defines.
- Every dot density of `ESC *`, `K`, `L`, `Y` and `Z`, and nine-pin graphics.
- Margins, tabs, line spacing, form lengths and the skip over the perforation.

## What differs from a real one

- The typeface is original: a five by nine dot set drawn for this crate, in
  [`src/font.txt`](src/font.txt). Epson's ROM was not used, so letters have the
  right widths and places but not Epson's shapes.
- The inks are ordinary printing inks, because I found no measurements of
  Epson's. A dot is 1/72 inch across, from Epson's *LX-80 Printer User's Manual*
  (1984).
- Near letter quality and justified text, which later Epsons added, print as
  drafts from the left margin.
- Fanfold paper stays lined up with its perforations. On a real FX-80, a reset
  part-way down a page moves the top of every page after it.
- The line buffer has no limit, and the printer is never busy.
