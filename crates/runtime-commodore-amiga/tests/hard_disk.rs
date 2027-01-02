//! Hard disks on the IDE connector of the A600 and A1200, found, mounted and
//! booted by Commodore's own Kickstart.
//!
//! The disks are built here: a Rigid Disk Block, one partition and a small
//! Fast File System volume whose startup script writes a file back.

use std::path::{Path, PathBuf};

use emu198x_commodore_gayle::IdeGeometry;
use emu198x_shell::{HostIo, MachineCore, NullAudioSink, NullFrameSink, NullTraceSink, ResetKind};
use runtime_commodore_amiga::{
    AmigaLiveAccess, AmigaMachine, AmigaRuntime, AmigaRuntimeKind, Model,
};

const SECTOR: usize = 512;
const WRITTEN: &str = "read and written";

// ---------- a disk ----------

/// A disk of a period drive's shape: 977 cylinders, 10 heads and 17 sectors,
/// 81 MiB.
const DRIVE: IdeGeometry = IdeGeometry {
    cylinders: 977,
    heads: 10,
    sectors: 17,
};
/// The bootable partition has the last 20 cylinders, so that the driver must
/// reach the far end of the drive.
const FIRST_CYLINDER: u32 = 957;
const PARTITION_BLOCKS: usize = 20 * 10 * 17;

fn put(block: &mut [u8], at: usize, value: u32) {
    block[at * 4..][..4].copy_from_slice(&value.to_be_bytes());
}

/// Make the block's first `longs` longwords sum to zero.
fn seal(block: &mut [u8], checksum_at: usize, longs: usize) {
    put(block, checksum_at, 0);
    let (words, _) = block[..longs * 4].as_chunks::<4>();
    let sum = words.iter().fold(0_u32, |sum, word| {
        sum.wrapping_add(u32::from_be_bytes(*word))
    });
    put(block, checksum_at, sum.wrapping_neg());
}

/// A length, then the text.
fn name(block: &mut [u8], at: usize, text: &str) {
    block[at] = u8::try_from(text.len()).expect("a short name");
    block[at + 1..][..text.len()].copy_from_slice(text.as_bytes());
}

/// Where AmigaDOS files a name in a directory's hash table.
fn hash(text: &str) -> usize {
    let hash = text.bytes().fold(text.len() as u32, |hash, byte| {
        (hash * 13 + u32::from(byte.to_ascii_uppercase())) & 0x7FF
    });
    6 + hash as usize % 72
}

/// A bootable Fast File System volume holding only `S/Startup-Sequence`.
fn volume() -> Vec<u8> {
    const ROOT: usize = PARTITION_BLOCKS.div_ceil(2);
    const BITMAP: usize = ROOT + 1;
    const DIRECTORY: usize = ROOT + 2;
    const FILE: usize = ROOT + 3;
    const DATA: usize = ROOT + 4;
    let script = format!("Echo >DH0:booted \"{WRITTEN}\"\n");

    let mut volume = vec![0; PARTITION_BLOCKS * SECTOR];
    let (blocks, _) = volume.as_chunks_mut::<SECTOR>();
    blocks[0][..4].copy_from_slice(b"DOS\x01");

    let root = &mut blocks[ROOT];
    put(root, 0, 2);
    put(root, 3, 72);
    put(root, hash("S"), DIRECTORY as u32);
    put(root, 78, u32::MAX); // The bitmap is valid.
    put(root, 79, BITMAP as u32);
    name(root, 432, "Test");
    put(root, 127, 1);
    seal(root, 5, 128);

    // A set bit is a free block. The first bit is block 2, after the two that
    // hold the boot code.
    let bitmap = &mut blocks[BITMAP];
    for block in (2..PARTITION_BLOCKS).filter(|block| !(ROOT..=DATA).contains(block)) {
        let bit = block - 2;
        bitmap[4 + bit / 32 * 4 + 3 - bit % 32 / 8] |= 1 << (bit % 8);
    }
    seal(bitmap, 0, 128);

    let directory = &mut blocks[DIRECTORY];
    put(directory, 0, 2);
    put(directory, 1, DIRECTORY as u32);
    put(directory, hash("Startup-Sequence"), FILE as u32);
    name(directory, 432, "S");
    put(directory, 125, ROOT as u32);
    put(directory, 127, 2);
    seal(directory, 5, 128);

    let file = &mut blocks[FILE];
    put(file, 0, 2);
    put(file, 1, FILE as u32);
    put(file, 2, 1);
    put(file, 4, DATA as u32);
    put(file, 77, DATA as u32);
    put(file, 81, script.len() as u32);
    name(file, 432, "Startup-Sequence");
    put(file, 125, DIRECTORY as u32);
    put(file, 127, 3_u32.wrapping_neg());
    seal(file, 5, 128);

    blocks[DATA][..script.len()].copy_from_slice(script.as_bytes());
    volume
}

/// The volume in a partition of a whole drive.
fn whole_disk() -> Vec<u8> {
    let (heads, sectors) = (u32::from(DRIVE.heads), u32::from(DRIVE.sectors));
    let cylinder = heads * sectors;
    let mut disk = vec![0; usize::from(DRIVE.cylinders) * cylinder as usize * SECTOR];

    let rdb = &mut disk[..SECTOR];
    rdb[..4].copy_from_slice(b"RDSK");
    rdb[24..64].fill(0xFF); // No list, and nothing in the reserved fields.
    put(rdb, 1, 64);
    put(rdb, 3, 7);
    put(rdb, 4, 512);
    put(rdb, 7, 1); // The first partition block.
    put(rdb, 16, u32::from(DRIVE.cylinders));
    put(rdb, 17, sectors);
    put(rdb, 18, heads);
    put(rdb, 33, cylinder - 1);
    put(rdb, 34, 1);
    put(rdb, 35, u32::from(DRIVE.cylinders) - 1);
    put(rdb, 36, cylinder);
    seal(rdb, 2, 64);

    let partition = &mut disk[SECTOR..2 * SECTOR];
    partition[..4].copy_from_slice(b"PART");
    put(partition, 1, 64);
    put(partition, 3, 7);
    put(partition, 4, u32::MAX);
    put(partition, 5, 1); // Bootable.
    name(partition, 36, "DH0");
    let environment = [
        16,
        128,
        0,
        heads,
        1,
        sectors,
        2,
        0,
        0,
        FIRST_CYLINDER,
        u32::from(DRIVE.cylinders) - 1,
        30,
        0,
        0x00FF_FFFF,
        0x7FFF_FFFE,
        0,
        u32::from_be_bytes(*b"DOS\x01"),
    ];
    for (at, value) in environment.into_iter().enumerate() {
        put(partition, 32 + at, value);
    }
    seal(partition, 2, 64);

    disk[(FIRST_CYLINDER * cylinder) as usize * SECTOR..].copy_from_slice(&volume());
    disk
}

/// Whether the startup script ran and its file reached the disk.
fn booted(disk: &[u8]) -> bool {
    disk.as_chunks::<SECTOR>()
        .0
        .iter()
        .any(|sector| sector.starts_with(WRITTEN.as_bytes()))
}

// ---------- without a ROM ----------

const WITH_A_CONNECTOR: [Model; 4] = [
    Model::A600EcsPal,
    Model::A600EcsNtsc,
    Model::A1200AgaPal,
    Model::A1200AgaNtsc,
];

#[test]
fn an_a600_or_a1200_takes_a_disk_of_any_shape_and_saves_it() {
    let disk = whole_disk();
    for model in WITH_A_CONNECTOR {
        let mut source = AmigaRuntimeKind::blank(model);
        source.mount_writable_hdf(disk.clone()).expect("fit it");
        source.reset(ResetKind::Hard);
        let saved = source.snapshot().expect("save");

        let mut restored = AmigaRuntimeKind::blank(model);
        restored.restore(&saved).expect("load");
        assert!(restored.snapshot().expect("save again") == saved);
        let exported = restored.export_media("ide-0", "hdf").expect("export");
        assert!(exported == disk, "{model:?}");
    }
}

#[test]
fn a_model_without_the_connector_refuses_a_disk() {
    for model in [Model::A500OcsPal, Model::A500PlusEcsPal, Model::A2000OcsPal] {
        let error = AmigaRuntimeKind::blank(model)
            .mount_read_only_hdf(whole_disk())
            .expect_err("no connector");
        assert!(error.to_string().contains("only an A600 or A1200"));
    }
}

// ---------- with Commodore's ROMs ----------

/// The ROM with this name, or any in the folder or its `_archive` whose
/// header has this version.
fn rom(name: &str, version: [u16; 2]) -> Vec<u8> {
    let home = std::env::var_os("HOME").expect("HOME is set");
    let folder = Path::new(&home).join(".emu198x/roms/commodore-amiga");
    let files = |folder: PathBuf| {
        std::fs::read_dir(folder)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
    };
    let [[a, b], [c, d]] = version.map(u16::to_be_bytes);
    std::iter::once(folder.join(name))
        .chain(files(folder.clone()))
        .chain(files(folder.join("_archive")))
        .filter(|path| path.extension().is_some_and(|extension| extension == "rom"))
        .filter_map(|path| std::fs::read(path).ok())
        .find(|rom| rom.len() == 0x80000 && rom[12..16] == [a, b, c, d])
        .unwrap_or_else(|| panic!("no Kickstart {version:?} in {}", folder.display()))
}

fn run(runtime: &mut impl MachineCore, frames: u32) {
    for _ in 0..frames {
        runtime
            .run_frame(&mut HostIo {
                input_events: &[],
                frame_sink: &mut NullFrameSink,
                audio_sink: &mut NullAudioSink,
                trace_sink: &mut NullTraceSink,
            })
            .expect("run");
    }
}

/// Boot from the disk, with a save and a load half way.
fn boots(model: Model, rom: Vec<u8>) {
    let disk = whole_disk();
    let mut runtime = AmigaRuntimeKind::new(model, rom.clone()).expect("a ROM that fits");
    runtime.mount_writable_hdf(disk.clone()).expect("fit it");
    run(&mut runtime, 200);
    let saved = runtime.snapshot().expect("save");

    let mut restored = AmigaRuntimeKind::new(model, rom).expect("a ROM that fits");
    restored.restore(&saved).expect("load");
    for runtime in [&mut runtime, &mut restored] {
        run(runtime, 600);
        let exported = runtime.export_media("ide-0", "hdf").expect("export");
        assert_eq!(exported.len(), disk.len());
        assert!(booted(&exported), "{model:?}");
    }
    assert!(!booted(&disk));
    assert!(runtime.snapshot().expect("save") == restored.snapshot().expect("save"));
}

#[test]
#[ignore = "FIXTURE: boots the A600HD Kickstart 2.05 (37.300) ROM"]
fn kickstart_37_300_boots_from_the_disk() {
    boots(Model::A600EcsPal, rom("kick205.rom", [37, 300]));
}

#[test]
#[ignore = "FIXTURE: boots the A600HD Kickstart 2.05 (37.350) ROM"]
fn kickstart_37_350_boots_from_the_disk() {
    for model in [Model::A600EcsPal, Model::A600EcsNtsc] {
        boots(model, rom("kick205.rom", [37, 350]));
    }
}

#[test]
#[ignore = "FIXTURE: boots the Kickstart 3.1 (40.63) ROM"]
fn kickstart_40_63_boots_from_the_disk() {
    boots(Model::A600EcsPal, rom("kick31.rom", [40, 63]));
}

#[test]
#[ignore = "FIXTURE: boots the A1200 Kickstart 3.0 (39.106) ROM"]
fn kickstart_39_106_boots_from_the_disk() {
    boots(Model::A1200AgaPal, rom("kick30.rom", [39, 106]));
}

#[test]
#[ignore = "FIXTURE: boots the A1200 Kickstart 3.1 (40.68) ROM"]
fn kickstart_40_68_boots_from_the_disk() {
    for model in [Model::A1200AgaPal, Model::A1200AgaNtsc] {
        boots(model, rom("kick31a1200.rom", [40, 68]));
    }
}

/// Fit a disk without the checks, and run long enough to boot from it.
fn run_unchecked<M: AmigaMachine + AmigaLiveAccess>(
    mut runtime: AmigaRuntime<M>,
    disk: Vec<u8>,
    geometry: IdeGeometry,
) -> Vec<u8> {
    runtime
        .machine_mut()
        .attach_ide(disk, geometry, true)
        .expect("fit it");
    run(&mut runtime, 800);
    runtime
        .machine()
        .export_writable_ide()
        .expect("no write under way")
        .to_vec()
}

/// The first A600 ROM has no driver, so a disk is refused. Fitted anyway, it
/// isn't used.
#[test]
#[ignore = "FIXTURE: boots the A600 Kickstart 2.05 (37.299) ROM"]
fn kickstart_37_299_has_no_driver() {
    let rom = rom("kick205.rom", [37, 299]);
    let mut kind = AmigaRuntimeKind::new(Model::A600EcsPal, rom).expect("a ROM that fits");
    let error = kind
        .mount_writable_hdf(whole_disk())
        .expect_err("no driver");
    assert!(error.to_string().contains("37.299"), "{error}");
    let AmigaRuntimeKind::A600Pal(runtime) = kind else {
        unreachable!("PAL A600");
    };
    let disk = whole_disk();
    assert!(run_unchecked(runtime, disk.clone(), DRIVE) == disk);
}

/// A partition on its own is refused, because Kickstart wouldn't mount it.
#[test]
#[ignore = "FIXTURE: boots the A1200 Kickstart 3.1 (40.68) ROM"]
fn kickstart_does_not_mount_a_bare_partition() {
    let rom = rom("kick31a1200.rom", [40, 68]);
    let mut kind = AmigaRuntimeKind::new(Model::A1200AgaPal, rom).expect("a ROM that fits");
    let error = kind.mount_writable_hdf(volume()).expect_err("no RDB");
    assert!(error.to_string().contains("Rigid Disk Block"), "{error}");
    let AmigaRuntimeKind::AgaPal(runtime) = kind else {
        unreachable!("PAL A1200");
    };
    let geometry = IdeGeometry {
        cylinders: 20,
        ..DRIVE
    };
    assert!(run_unchecked(runtime, volume(), geometry) == volume());
}
