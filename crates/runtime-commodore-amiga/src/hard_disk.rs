//! What an IDE hard disk image must be for the machine's Kickstart to use it.
//!
//! The Rigid Disk Block layout and the way a driver looks for one come from
//! Commodore, *Amiga ROM Kernel Reference Manual: Devices*, 3rd edition
//! (1991), "RigidDiskBlock - Fields and Implementation".
//!
//! The limits are those of `scsi.device` in Kickstart 2.05 (37.300 and
//! 37.350), 3.0 (39.106) and 3.1 (40.63 and 40.68), read from the ROMs. All
//! five drive the disk by cylinder, head and sector, never by block number.
//! They take the three counts from IDENTIFY DEVICE and keep the cylinder in 16
//! bits. A program reads and writes by a 32-bit byte offset.

use emu198x_commodore_gayle::{CompactFlashCard, IdeGeometry};

pub(crate) const HDF_SLOT: &str = "ide-0";

/// The largest hard disk image: what `scsi.device` and the ROM's filing system
/// can reach with a 32-bit byte offset.
pub const MAX_HDF_BYTES: u64 = 1 << 32;

/// The largest CompactFlash card. The original commands for an Amiga disk give a
/// byte offset in 32 bits, and I have tried nothing larger.
pub const MAX_COMPACT_FLASH_BYTES: u64 = 1 << 32;

const SECTOR: usize = 512;
/// `RDB_LOCATION_LIMIT`: a driver looks no further for the Rigid Disk Block.
const RDB_LOCATION_LIMIT: usize = 16;
/// The blocks a list may run to before it must be going round in circles.
const MAX_PARTITIONS: usize = 128;

// Longword offsets in a RigidDiskBlock.
const RDB_PARTITION_LIST: usize = 7;
const RDB_CYLINDERS: usize = 16;
const RDB_SECTORS: usize = 17;
const RDB_HEADS: usize = 18;

// Longword offsets in a PartitionBlock, whose environment starts at 32.
const PB_NEXT: usize = 4;
const DE_SURFACES: usize = 32 + 3;
const DE_BLOCKS_PER_TRACK: usize = 32 + 5;
const DE_HIGH_CYLINDER: usize = 32 + 10;

/// A CompactFlash card holding `image`. Any layout is accepted: the card's driver
/// and its filing system come from a disk, and the ROM never looks at it.
pub(crate) fn compact_flash(image: Vec<u8>, writable: bool) -> Result<CompactFlashCard, String> {
    if image.len() as u64 > MAX_COMPACT_FLASH_BYTES {
        return Err("a CompactFlash image can be at most 4 GiB".into());
    }
    CompactFlashCard::new(image, writable).map_err(|_| {
        "a CompactFlash image must be a raw copy of the whole card: one or more 512-byte sectors"
            .into()
    })
}

/// Refuse a Commodore ROM that would never look for the drive.
pub(crate) fn check_driver(rom: &[u8]) -> Result<(), String> {
    let residents = || resident_names(rom);
    // Without Exec it isn't a Kickstart, and may drive the disk itself. AROS
    // has its own driver.
    if !residents().any(|name| name == b"exec.library")
        || residents().any(|name| name == b"scsi.device" || name.starts_with(b"ata"))
    {
        return Ok(());
    }
    let word = |at: usize| u16::from_be_bytes([rom[at], rom[at + 1]]);
    Err(format!(
        "this Kickstart ({}.{}) has no hard disk driver. An A600 needs Kickstart 2.05 revision \
         37.300 or 37.350, or 3.1; an A1200 needs 3.0 or 3.1. Name the ROM with --kickstart",
        word(12),
        word(14)
    ))
}

/// The names of the modules a ROM starts, from their `Resident` structures:
/// the match word `$4AFC`, then a pointer back to it. The A600's first ROM,
/// 37.299, holds the whole of `scsi.device` with its match word blanked out.
fn resident_names(rom: &[u8]) -> impl Iterator<Item = &[u8]> {
    const MATCH_WORD: [u8; 2] = [0x4A, 0xFC];
    const NAME: usize = 14;
    let long = |at: usize| {
        let bytes = rom.get(at..at + 4)?;
        Some(u32::from_be_bytes(bytes.try_into().ok()?) as usize)
    };
    (0..rom.len().saturating_sub(NAME + 4))
        .step_by(2)
        .filter(|&at| rom[at..at + 2] == MATCH_WORD)
        .filter_map(move |at| {
            let base = long(at + 2)?.checked_sub(at)?;
            // The ROM sits on a boundary of its own size.
            if base == 0 || !base.is_multiple_of(rom.len()) {
                return None;
            }
            let name = rom.get(long(at + NAME)?.checked_sub(base)?..)?;
            name.split(|&byte| byte == 0).next()
        })
}

/// The geometry the drive reports for `image`, or why Kickstart can't use it.
pub(crate) fn geometry(image: &[u8]) -> Result<IdeGeometry, String> {
    if image.is_empty() || !image.len().is_multiple_of(SECTOR) {
        return Err(format!(
            "a hard disk image is a whole number of 512-byte sectors, and this file has {} bytes",
            image.len()
        ));
    }
    if image.len() as u64 > MAX_HDF_BYTES {
        return Err(
            "the Amiga's ROM can address no more than 4 GiB of a hard disk, and this image is \
             larger"
                .into(),
        );
    }
    let sectors = image.len() / SECTOR;
    let Some(rdb) = (0..RDB_LOCATION_LIMIT).find_map(|block| checked_block(image, block, b"RDSK"))
    else {
        // "If no RDB is found then the driver will give up and not attempt to
        // mount any partitions for this unit." A blank drive is still worth
        // fitting: HDToolBox can set it up.
        return if [b"DOS", b"PFS", b"SFS"]
            .iter()
            .any(|id| image.starts_with(*id))
        {
            Err(
                "this image is one partition with no Rigid Disk Block, so Kickstart would not \
                 find it. Copy it into a whole-disk image first, for example with rdbtool's \
                 addimg command"
                    .into(),
            )
        } else {
            any_geometry(sectors)
        };
    };
    let end = partitions_end(image, rdb);
    if end > sectors as u64 {
        return Err(format!(
            "this image is cut short: its partitions run to sector {end}, and the file has {sectors}"
        ));
    }
    let drive = IdeGeometry {
        cylinders: u16::try_from(long(rdb, RDB_CYLINDERS)).unwrap_or(0),
        heads: u8::try_from(long(rdb, RDB_HEADS)).unwrap_or(0),
        sectors: u8::try_from(long(rdb, RDB_SECTORS)).unwrap_or(0),
    };
    let described =
        usize::from(drive.cylinders) * usize::from(drive.heads) * usize::from(drive.sectors);
    if described == sectors && drive.heads <= 16 && drive.sectors <= 63 {
        return Ok(drive);
    }
    // A SCSI drive's geometry, or an image with spare sectors at its end. The
    // driver turns cylinder, head and sector straight back into a sector
    // number, so any geometry of the right size reads the same data.
    any_geometry(sectors)
}

/// A geometry for a disk that doesn't record one: 32 sectors on each track if
/// that fits, and the fewest heads that keep it within 1,024 cylinders, or as
/// many heads as divide it if none do.
fn any_geometry(total: usize) -> Result<IdeGeometry, String> {
    let shape = |heads: u8, sectors: u8, most: usize| {
        let size = usize::from(heads) * usize::from(sectors);
        let cylinders = total / size;
        (total.is_multiple_of(size) && cylinders <= most).then_some(IdeGeometry {
            cylinders: cylinders as u16,
            heads,
            sectors,
        })
    };
    std::iter::once(32)
        .chain((1..=63).rev())
        .find_map(|sectors| {
            (1..=16)
                .find_map(|heads| shape(heads, sectors, 1024))
                .or_else(|| {
                    (1..=16)
                        .rev()
                        .find_map(|heads| shape(heads, sectors, usize::from(u16::MAX)))
                })
        })
        .ok_or_else(|| {
            format!(
                "no IDE drive has exactly {total} sectors: they don't divide into at most 65,535 \
                 cylinders, 16 heads and 63 sectors a track"
            )
        })
}

/// The sector after the last partition.
fn partitions_end(image: &[u8], rdb: &[u8]) -> u64 {
    let partition = |block: u32| checked_block(image, block as usize, b"PART");
    std::iter::successors(partition(long(rdb, RDB_PARTITION_LIST)), |block| {
        partition(long(block, PB_NEXT))
    })
    .take(MAX_PARTITIONS)
    .map(|block| {
        (u64::from(long(block, DE_HIGH_CYLINDER)) + 1)
            .saturating_mul(u64::from(long(block, DE_SURFACES)))
            .saturating_mul(u64::from(long(block, DE_BLOCKS_PER_TRACK)))
    })
    .max()
    .unwrap_or(0)
}

/// A block with the right identifier whose longwords sum to zero.
fn checked_block<'a>(image: &'a [u8], block: usize, id: &[u8; 4]) -> Option<&'a [u8]> {
    let start = block.checked_mul(SECTOR)?;
    let bytes = image.get(start..start.checked_add(SECTOR)?)?;
    let summed = long(bytes, 1) as usize;
    (bytes.starts_with(id)
        && (1..=SECTOR / 4).contains(&summed)
        && (0..summed).fold(0, |sum: u32, at| sum.wrapping_add(long(bytes, at))) == 0)
        .then_some(bytes)
}

fn long(block: &[u8], at: usize) -> u32 {
    let at = at * 4;
    u32::from_be_bytes([block[at], block[at + 1], block[at + 2], block[at + 3]])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(cylinders: u16, heads: u8, sectors: u8) -> IdeGeometry {
        IdeGeometry {
            cylinders,
            heads,
            sectors,
        }
    }

    fn put(image: &mut [u8], block: usize, at: usize, value: u32) {
        image[block * SECTOR + at * 4..][..4].copy_from_slice(&value.to_be_bytes());
    }

    fn seal(image: &mut [u8], block: usize) {
        put(image, block, 1, 64);
        put(image, block, 2, 0);
        let sum = (0..64).fold(0_u32, |sum, at| {
            sum.wrapping_add(long(&image[block * SECTOR..], at))
        });
        put(image, block, 2, sum.wrapping_neg());
    }

    /// An image of `total` sectors whose Rigid Disk Block, at `block`, records
    /// the shape given. Its one partition, in the next block, has tracks of 17
    /// sectors on 10 heads and ends with cylinder `last`.
    fn disk(
        total: usize,
        block: usize,
        [cylinders, heads, sectors]: [u32; 3],
        last: u32,
    ) -> Vec<u8> {
        let mut image = vec![0; total * SECTOR];
        image[block * SECTOR..][..4].copy_from_slice(b"RDSK");
        put(&mut image, block, RDB_PARTITION_LIST, block as u32 + 1);
        put(&mut image, block, RDB_CYLINDERS, cylinders);
        put(&mut image, block, RDB_HEADS, heads);
        put(&mut image, block, RDB_SECTORS, sectors);
        seal(&mut image, block);
        image[(block + 1) * SECTOR..][..4].copy_from_slice(b"PART");
        put(&mut image, block + 1, PB_NEXT, u32::MAX);
        put(&mut image, block + 1, DE_SURFACES, 10);
        put(&mut image, block + 1, DE_BLOCKS_PER_TRACK, 17);
        put(&mut image, block + 1, DE_HIGH_CYLINDER, last);
        seal(&mut image, block + 1);
        image
    }

    #[test]
    fn the_rigid_disk_block_gives_the_geometry() {
        for block in [0, 15] {
            let image = disk(6 * 170, block, [6, 10, 17], 5);
            assert_eq!(geometry(&image), Ok(shape(6, 10, 17)));
        }
    }

    #[test]
    fn a_rigid_disk_block_kickstart_would_not_find_is_ignored() {
        let blank = any_geometry(6 * 170);
        assert_ne!(blank, Ok(shape(6, 10, 17)));
        assert_eq!(geometry(&disk(6 * 170, 16, [6, 10, 17], 5)), blank);
        let mut damaged = disk(6 * 170, 0, [6, 10, 17], 5);
        damaged[200] ^= 1;
        assert_eq!(geometry(&damaged), blank);
    }

    #[test]
    fn a_shape_no_ide_drive_has_is_replaced_by_one_of_the_same_size() {
        // 32 heads, as on a SCSI drive; then sectors past the last cylinder.
        for (total, recorded) in [(4096, [2, 32, 64]), (4096, [20, 10, 17])] {
            let found = geometry(&disk(total, 0, recorded, 5)).expect("a shape");
            assert_eq!(found, shape(128, 1, 32));
        }
    }

    #[test]
    fn an_image_cut_short_is_refused() {
        assert!(geometry(&disk(5 * 170, 0, [6, 10, 17], 4)).is_ok());
        let error = geometry(&disk(5 * 170, 0, [6, 10, 17], 5)).expect_err("cut short");
        assert!(error.contains("sector 1020"), "{error}");
    }

    #[test]
    fn a_partition_list_that_goes_round_ends() {
        let mut image = disk(6 * 170, 0, [6, 10, 17], 5);
        put(&mut image, 1, PB_NEXT, 1);
        seal(&mut image, 1);
        assert!(geometry(&image).is_ok());
    }

    #[test]
    fn a_bare_partition_is_refused_and_a_blank_disk_is_not() {
        let mut image = vec![0; 4096 * SECTOR];
        assert_eq!(geometry(&image), Ok(shape(128, 1, 32)));
        image[..4].copy_from_slice(b"DOS\x01");
        let error = geometry(&image).expect_err("no Rigid Disk Block");
        assert!(error.contains("rdbtool"), "{error}");
    }

    #[test]
    fn an_image_is_whole_sectors() {
        assert!(geometry(&[]).is_err());
        assert!(geometry(&[0; 513]).is_err());
    }

    #[test]
    fn a_disk_with_no_recorded_shape_gets_a_plain_one() {
        const MIB: usize = 2048;
        for (total, expected) in [
            (2 * MIB, shape(128, 1, 32)),
            (40 * MIB, shape(640, 4, 32)),
            (512 * MIB, shape(2048, 16, 32)),
            (4096 * MIB, shape(16384, 16, 32)),
            (1046 * 16 * 63, shape(3661, 9, 32)),
            (977 * 10 * 17, shape(977, 5, 34)),
        ] {
            assert_eq!(any_geometry(total), Ok(expected), "{total} sectors");
        }
        // A prime number of sectors, too many for one on each track.
        assert!(any_geometry(65_537).is_err());
    }

    /// A ROM of 1 KiB holding a module of each name.
    fn rom(names: &[&[u8]]) -> Vec<u8> {
        const BASE: usize = 0x00F8_0000;
        let mut rom = vec![0; 1024];
        rom[12..16].copy_from_slice(&[0, 37, 1, 43]);
        for (module, name) in names.iter().enumerate() {
            let at = 0x40 + module * 0x40;
            rom[at..at + 2].copy_from_slice(&[0x4A, 0xFC]);
            rom[at + 2..at + 6].copy_from_slice(&((BASE + at) as u32).to_be_bytes());
            rom[at + 14..at + 18].copy_from_slice(&((BASE + at + 32) as u32).to_be_bytes());
            rom[at + 32..][..name.len()].copy_from_slice(name);
        }
        rom
    }

    #[test]
    fn a_kickstart_needs_a_driver_that_it_starts() {
        const EXEC: &[u8] = b"exec.library";
        const DRIVER: &[u8] = b"scsi.device";
        assert!(check_driver(&rom(&[EXEC, DRIVER])).is_ok());
        assert!(check_driver(&rom(&[EXEC, b"ata_gayle.hidd"])).is_ok());
        // No Exec: not a Kickstart.
        assert!(check_driver(&rom(&[])).is_ok());

        let mut blanked = rom(&[EXEC, DRIVER]);
        blanked[0x80..0x82].fill(0);
        for without in [blanked, rom(&[EXEC])] {
            let error = check_driver(&without).expect_err("no driver");
            assert!(error.contains("37.299"), "{error}");
        }
    }
}
