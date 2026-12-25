# Where the Mac app's code comes from

We checked `emu198x-apple`, `emu198x-fleet-web`, `emu198x-web` and
`emu198x-spectrum-web` on 24 December 2026, before moving them from
GPL-2.0-or-later to MIT OR Apache-2.0.

**What we read:** all of their source, and the list of their other files. We
found no code taken from a copyleft program. The Swift code in `apple/` uses the
formula from MAME's "prescale" effect to scale the picture. MAME licenses that
file under BSD-3-Clause, and `packaging/notices/mac-app.txt` has its notice.

**What the Mac app links:** the four crates above, the Spectrum crates and other
people's libraries. None is under the GPL. The Spectrum crates' repositories
have their own `docs/provenance.md`.

**What the licence does not cover:** the Spectrum ROMs in the app, which are
Amstrad's. The other emulators in this repository are still GPL-2.0-or-later, and
so is any build that links their crates, such as the Apple TV app or the browser
player.

That is a reader's judgement, not proof that the code is original, and we don't
claim a clean room: the code was written with the help of language models, which
may have seen other people's programs. Facts about hardware aren't code.

Versions published before the change keep the licence they came with.
