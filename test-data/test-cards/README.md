# Test cards

A games console shows nothing without a cartridge, so these give it something
of ours to show. They are modelled on the cards television stations used to
broadcast, with each part testing something:

- **The circle** looks round if the picture has the right shape.
- **The edge** of black and white squares marks the last pixel the machine
  draws on each side.
- **The colours** are the machine's own. The SG-1000 and Sord M5 show all 15 they
  have, and the Master System 52 of its 64. The NES shows six hues, as much as
  its four palettes allow, and the original Game Boy its four greys. The rest
  show a spread of hues, from dark to pale.
- **The greys** step evenly, as many as the machine can make.
- **The lines** get narrower from right to left, down to single pixels.

The wordmark is the Emu198x artwork, sampled once for each size in
`wordmark.txt`. Don't redraw it. Each sample is the colour wordmark from the
family's logo artwork, `emu-colour.svg`, rendered at that width with
`rsvg-convert -w WIDTH emu-colour.svg`. A sample named with a height as well,
such as `[112x31]`, is for pixels wider than they are tall: it is rendered with
`-w WIDTH -h HEIGHT`, which squeezes the artwork sideways so that the machine
stretches it back. A pixel is part of the wordmark where its alpha is at least
128: part of EMU where it is bluer than it is red, and of 198x where not.

| Image | Machines | How it shows the colours |
|---|---|---|
| `sega-master-system.sms` | Master System, Mark III | Changes half the palette every eight lines |
| `sega-game-gear.gg` | Game Gear | The same |
| `sega-sg-1000.sg` | SG-1000, SG-1000 II | Two colours in every eight pixels |
| `sord-m5.bin` | Sord M5 | The same; starts from the machine's own ROM |
| `sega-mega-drive.gen` | Mega Drive, Genesis | Three palettes in turn; names itself from the region |
| `nintendo-snes.sfc` | SNES, Super Famicom | Eight HDMA channels, a new colour on every line |
| `snk-neo-geo.zip` | Neo Geo AES | A palette for every tile that wants one |
| `nintendo-nes.nes` | NES | One of four palettes for each 16-pixel square |
| `nintendo-game-boy.gb` | Game Boy, Game Boy Color and Advance | Greys, or eight palettes with half refilled for each row |
| `atari-2600.bin` | Atari 2600 | No picture memory: the playfield, the colour bars and the greys are drawn line by line, and both players show the wordmark in white |
| `atari-5200.bin` | Atari 5200 | Four colours a line, and players for the middle of the chart; colours change between lines |
| `atari-7800.bin` | Atari 7800 | Eight palettes, half rewritten for each stretch of the card |

## Building them

```sh
python3 build.py          # write the images
python3 build.py --check  # compare them with their sources, as CI does
```

This needs [`asm198x`](https://github.com/asm198x/asm198x) 0.0.96 on your path,
or named in `ASM198X`. `card.py` draws the card, `build.py` turns the drawing
into each machine's tiles and colours, and the assembly files show it.

**The Neo Geo image is not here.** That console's ROM will not start a cartridge
unless it contains a block of SNK's program, which isn't ours to give away. Build
it with the block from your own system ROM:

```sh
python3 build.py --neo-geo path/to/neo-epo.bin
```

## Checking an emulator

```sh
emu198x-snes --headless --cart nintendo-snes.sfc --frames 60 --screenshot card.png
python3 build.py --compare nintendo-snes.sfc card.png
```

The comparison finds the card in the screenshot and checks every pixel of it
against the drawing: each part must be one colour wherever it appears. It doesn't
judge whether that colour is the right one. The Sord M5 needs about 400 frames
and the Neo Geo 900, because their own ROMs run first.

The Game Boy card carries no Nintendo logo, so where a Game Boy boot ROM is
installed, start it with `--skip-boot-rom`.

The Atari 5200 card starts through a BIOS: the machine's own, or the
project's `test-data/synthetic-firmware/atari-5200-bios-handover.rom`, which
only starts the cartridge.
