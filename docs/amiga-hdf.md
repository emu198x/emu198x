# PAL A1200 IDE hard disks

The PAL A1200 takes a raw 2 MiB HDF with 128 cylinders, one head, 32 sectors
per track and 512-byte sectors. Kickstart reads the Rigid Disk Block (RDB) and
mounts the filesystem in the guest. For a data disk, use the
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
