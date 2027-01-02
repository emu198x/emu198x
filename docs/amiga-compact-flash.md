# Amiga CompactFlash cards

`--compact-flash card.img` plugs a CompactFlash card, in its adapter, into the
PCMCIA slot of an A600 or A1200, PAL or NTSC. The file is a raw image of a whole
card, such as `dd` makes: any whole number of 512-byte sectors, up to 4 GiB. It is
never changed.

The slot takes one card, so `--compact-flash` can't be used with `--memory-card`.

## What the Amiga needs

No Kickstart has a driver for a CompactFlash card, so an Amiga can't start from
one. Load a driver and a filing system from a floppy or hard disk instead. I
tested these two, both free software under the LGPL:

| File | From | Goes in |
|---|---|---|
| `compactflash.device` 1.33 | [`CFD133.lha`](https://aminet.net/package/driver/media/CFD133) on Aminet | `DEVS:` |
| `fat95` 3.18, for cards formatted on a PC or camera | [`fat95.lha`](https://aminet.net/package/disk/misc/fat95) on Aminet | `L:` |

Put this in a file called `DEVS:CFLIST`:

```
CF0:
FileSystem = l:fat95
Device = compactflash.device
Unit = 0
Flags = 0
LowCyl = 0
HighCyl = 0
Surfaces = 1
BlocksPerTrack = 1
BlockSize = 512
Buffers = 20
BufMemType = 1
Stacksize = 4096
Priority = 5
GlobVec = -1
DosType = 0x46415401
#
```

Then, in a Shell, `Mount CF0: FROM DEVS:CFLIST`. The card's files are in `CF0:`.

## What has been tested

On each of these, the driver found and configured the card, and AmigaDOS copied a
150,000-byte file from a 16 MiB FAT16 card to a floppy, where it was identical:

| Machine | Kickstart |
|---|---|
| A600 | 2.05 revisions 37.299, 37.300 and 37.350, and 3.1 revision 40.63 |
| A1200 | 3.0 revision 39.106, and 3.1 revision 40.68 |

The first A600 ROM, 37.299, has no hard disk driver, but it reads a CompactFlash
card.

FAT32, cards with an Amiga partition, and the 1.44 version of the driver are
untested.

## Write to a card

A card is read-only unless you add `--compact-flash-writable`. A real card has no
write-protect switch, so the Amiga can't see that it is protected: the write
fails, and `fat95` reports error 67.

With the flag, the Amiga writes to the card in memory. To keep the changes, wait
for it to finish, then use this script action or MCP tool call:

```json
{"action":"export_media","slot":"pcmcia-0","format":"hdf","path":"edited.hdf"}
```

`hdf` means a raw image here too. Export refuses a card that isn't writable, and a
write in progress.

A save state holds the whole card and any transfer in progress, so it is as large
as the image.

## What the card does

It follows the CompactFlash Association's *CF+ and CompactFlash Specification*,
revision 2.0 (2003). Software can put its registers in common memory, in any 16
bytes of I/O space, or at either of a PC's two disk addresses. Each command takes
no time beyond the transfer itself, so a card here is faster than a real one.
The [Gayle crate](https://github.com/emu198x/commodore-gayle) lists what it leaves
out.
