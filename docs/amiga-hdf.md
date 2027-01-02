# Amiga IDE hard disks

`--hdf disk.hdf` fits a hard disk to an A600 or A1200, PAL or NTSC. The file is
a raw image of a whole drive. It is never changed.

## Which images work

| Image | What happens |
|---|---|
| Whole drive with a Rigid Disk Block (RDB) | Kickstart mounts its partitions, and can start from one |
| Blank drive | Accepted, for partitioning on the Amiga. HDToolBox on one is untested |
| One partition with no RDB | Refused: Kickstart wouldn't mount it. Copy it into a whole-drive image with `rdbtool`, as [below](#boot-workbench-from-hdf) |
| Cut short, so that a partition runs past its end | Refused |
| Larger than 4 GiB | Refused: the ROM's driver and filing system use 32-bit byte offsets |

The drive reports the cylinders, heads and sectors in the RDB when they describe
the whole file and an IDE drive can have them: up to 65,535 cylinders, 16 heads
and 63 sectors a track. Otherwise it reports others that multiply to the same
size. That includes an RDB made for a SCSI drive. The partitions stay
where they are, because Kickstart turns these numbers back into a sector number.
An image whose size no such numbers make is refused.

## Which Kickstarts work

The ROM needs its own `scsi.device`. These do, and each starts from a disk here:

| Machine | Kickstart |
|---|---|
| A600 | 2.05 revision 37.300 or 37.350, or 3.1 revision 40.63 |
| A1200 | 3.0 revision 39.106, or 3.1 revision 40.68 |

The first A600 ROM, 2.05 revision 37.299, has no working hard disk driver, so
`--hdf` is refused with it. Name another with `--kickstart`.

For a small data disk, use the
[Build198x qualification recipe](https://github.com/build198x/build198x/blob/main/docs/amiga-hdf.md)
and boot Workbench from a floppy.

## Write and export a data disk

Mount the source image with `--hdf qualify.hdf --hdf-writable`. With `--hdf`
alone the disk is read-only. In writable mode, the guest changes the in-memory
image. To keep the edits, execute the following script action or MCP tool
call with the same three arguments.

```json
{"action":"export_media","slot":"ide-0","format":"hdf","path":"edited.hdf"}
```

Wait for the guest's copy to finish before exporting. Export refuses an ATA
write in progress and requires a new `.hdf` path. To check the result, start a
fresh session and mount `edited.hdf` with `--hdf`.

Save states include the mounted HDF, its write permission and any ATA transfer
in progress. Restoring a save restores that image and continues the transfer.
An older save made with an empty IDE slot restores an empty slot.

A save is as large as the disk, and the disk is held in memory:

| Disk | Save file | Time to save | Time to load |
|---|---|---|---|
| 81 MiB | 88 MiB | 0.2 s | 0.1 s |
| 1 GiB | 1 GiB | 3 s | 1 s |
| 4 GiB | 4 GiB | 8 s | 6 s |

These are from one Mac with an Apple processor. Making a save takes at least as
much memory again as the disk.

## Boot Workbench from HDF

The commands below use amitools 0.10.2 and your own PAL A1200 Kickstart 3.1
rev 40.68 ROM and Workbench 3.1 rev 40.42 ADF. Run them in an empty working
directory. They copy the floppy's files into a bootable FFS partition and
adjust the startup script to add buffers to the hard disk.

```sh
xdftool -r /path/to/workbench31.adf unpack wb-files
python3 - <<'PY'
from pathlib import Path

path = Path("wb-files/S/Startup-Sequence")
original = path.read_bytes()
old = b"C:AddBuffers >NIL: DF0: 15"
assert original.count(old) == 1
path.write_bytes(original.replace(old, b"C:AddBuffers >NIL: DH0: 15"))
PY

xdftool wb-partition.hdf pack wb-files DOS1 chs=127,1,32
rdbtool workbench.hdf create chs=128,1,32 + init rdb_cyls=1 \
  + addimg wb-partition.hdf start=1 name=DH0 bootable=1 pri=0 dostype=DOS1 \
    max_transfer=0x1fe00 mask=0x7ffffffe \
  + info

emu198x-amiga --model a1200 --kickstart /path/to/kick31a1200.rom \
  --hdf workbench.hdf --frames 950 --screenshot workbench.png
```

The screenshot should show the Workbench desktop with the `Workbench3.1`
volume. The qualification ran with an empty DF0 and reached that desktop
through the IDE disk alone.
