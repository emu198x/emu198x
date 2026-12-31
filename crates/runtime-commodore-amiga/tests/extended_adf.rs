//! An extended ADF in DF0, read by a guest program that needs the raw track.
//!
//! The program is `test-data/commodore-amiga/extended-adf/raw-track.s`. Its
//! header says what each colour means; green is a correct read. The disk is
//! built here from the layout UAE's `disk.c` describes.

use emu198x_shell::{
    HeadlessSession, MachineCore, MachineError, MediaImage, MediaKind, MediaSet, ResetKind,
};
use runtime_commodore_amiga::{AmigaLiveAccess, AmigaRuntimeKind, Model};

type Session = HeadlessSession<AmigaRuntimeKind>;

const BOOT_BLOCK: &[u8] =
    include_bytes!("../../../test-data/commodore-amiga/extended-adf/raw-track.bin");
/// Where a test ROM enters the boot block, past the part that needs Kickstart.
const HARDWARE_ENTRY: usize = 16;

const SYNC: u16 = 0xA245;
/// `WORDS` in the source.
const WORDS: usize = 6_590;
/// Cells before the sync word, so that nothing on the track is word-aligned.
const LEAD: usize = 5;
/// An ordinary track is 101,344.
const CELLS: usize = 105_605;
const SECTOR_TRACK: usize = 11 * 512;
/// `MAGIC` in the source, on the last AmigaDOS track.
const MAGIC: &[u8] = b"RAW!";

const GREEN: u32 = 0xFF00_FF00;
const RED: u32 = 0xFFFF_0000;
const YELLOW: u32 = 0xFFFF_FF00;
const BLUE: u32 = 0xFF00_00FF;
const MAGENTA: u32 = 0xFFFF_00FF;

/// Track 2 as its cells: a lead-in, the sync word, the data, a check word, and
/// a lead-out.
fn raw_track() -> Vec<u8> {
    let mut words = vec![SYNC];
    let mut check = 0u16;
    for index in 0..WORDS - 1 {
        // MFM with every clock bit clear: the sync word can't occur in it.
        let word = (index as u16).wrapping_mul(0x9E5) & 0x5555;
        check = check.rotate_left(1) ^ word;
        words.push(word);
    }
    words.push(check);

    let mut cells = vec![false; LEAD];
    for word in words {
        cells.extend((0..16).rev().map(|bit| word >> bit & 1 != 0));
    }
    cells.resize(CELLS, false);
    let matches = (0..CELLS)
        .filter(|&at| {
            (0..16).fold(0u16, |word, bit| {
                word << 1 | u16::from(cells[(at + bit) % CELLS])
            }) == SYNC
        })
        .count();
    assert_eq!(matches, 1, "the sync word is on the track once");

    let mut bytes = vec![0; CELLS.div_ceil(8)];
    for (at, _) in cells.iter().enumerate().filter(|(_, cell)| **cell) {
        bytes[at / 8] |= 0x80 >> (at % 8);
    }
    bytes
}

fn boot_block() -> Vec<u8> {
    let mut block = BOOT_BLOCK.to_vec();
    let sum = block.as_chunks::<4>().0.iter().fold(0u32, |sum, long| {
        let (sum, carry) = sum.overflowing_add(u32::from_be_bytes(*long));
        sum + u32::from(carry)
    });
    block[4..8].copy_from_slice(&(!sum).to_be_bytes());
    block
}

/// 160 tracks: AmigaDOS ones, but for track 2.
fn disk_with(raw: &[u8]) -> Vec<u8> {
    let mut image = b"UAE-1ADF\0\0\0\xA0".to_vec();
    for track in 0..160 {
        let (kind, len, bits) = if track == 2 {
            (1u8, raw.len(), CELLS)
        } else {
            (0, SECTOR_TRACK, SECTOR_TRACK * 8)
        };
        image.extend([0, 0, 0, kind]);
        image.extend((len as u32).to_be_bytes());
        image.extend((bits as u32).to_be_bytes());
    }
    for track in 0..160 {
        if track == 2 {
            image.extend(raw);
            continue;
        }
        let mut sectors = match track {
            0 => boot_block(),
            159 => MAGIC.to_vec(),
            _ => Vec::new(),
        };
        sectors.resize(SECTOR_TRACK, 0);
        image.extend(sectors);
    }
    image
}

fn disk() -> Vec<u8> {
    disk_with(&raw_track())
}

/// A ROM that does nothing but enter the guest.
fn test_rom(model: Model) -> Vec<u8> {
    let len = if model.is_aga() { 512 } else { 256 } * 1024;
    let mut rom = vec![0; len];
    rom[..4].copy_from_slice(&0x0008_0000u32.to_be_bytes());
    let entry = 0x00F8_0000 + 16 + HARDWARE_ENTRY as u32;
    rom[4..8].copy_from_slice(&entry.to_be_bytes());
    rom[16..16 + BOOT_BLOCK.len()].copy_from_slice(BOOT_BLOCK);
    rom
}

/// Mounts as a host that allows writes does.
fn insert(runtime: &mut AmigaRuntimeKind, bytes: &[u8]) -> Result<(), MachineError> {
    let mut media = MediaSet::new();
    let mut image = MediaImage::new("floppy-0", MediaKind::Disk, bytes);
    image.writable = true;
    media.push(image);
    runtime.load_media(&media)
}

fn session(model: Model, rom: Vec<u8>, disk: &[u8]) -> Session {
    let mut runtime = AmigaRuntimeKind::new(model, rom).expect("a usable ROM");
    insert(&mut runtime, disk).expect("an extended ADF mounts");
    HeadlessSession::new(runtime, model.frame_ticks())
}

/// The colour of most of the framebuffer, which has blank edges, or 0.
fn colour(session: &Session) -> u32 {
    let pixels = session.machine().framebuffer();
    let mut counts = std::collections::HashMap::new();
    for &pixel in pixels {
        *counts.entry(pixel).or_insert(0usize) += 1;
    }
    let (&colour, &count) = counts
        .iter()
        .max_by_key(|(_, count)| **count)
        .expect("a picture");
    if count * 2 > pixels.len() { colour } else { 0 }
}

/// Run until the guest shows its result.
fn verdict(session: &mut Session, frames: usize) -> u32 {
    for _ in 0..frames / 10 {
        session.run_frames(10).expect("ten frames");
        let colour = colour(session);
        if [GREEN, RED, YELLOW, BLUE, MAGENTA].contains(&colour) {
            return colour;
        }
    }
    panic!("no result in {frames} frames");
}

const MODELS: [Model; 4] = [
    Model::A500OcsPal,
    Model::A500OcsNtsc,
    Model::A500PlusEcsPal,
    Model::A1200AgaPal,
];

#[test]
fn the_guest_reads_a_long_track_with_its_own_sync_word() {
    let good = disk();
    let mut raw = raw_track();
    raw[13_000] ^= 0x04;
    let bad = disk_with(&raw);
    let mut no_sync = raw_track();
    no_sync[1] ^= 0x04;
    let no_sync = disk_with(&no_sync);
    for model in MODELS {
        for (disk, expected) in [(&good, GREEN), (&bad, RED), (&no_sync, YELLOW)] {
            let mut session = session(model, test_rom(model), disk);
            assert_eq!(verdict(&mut session, 400), expected, "{model:?}");
        }
    }
}

#[test]
fn a_save_made_mid_read_carries_on_from_the_same_cell() {
    let disk = disk();
    for model in MODELS {
        let mut original = session(model, test_rom(model), &disk);
        let mid_read = |session: &Session| {
            let paula = session.machine().paula().disk_diagnostic_snapshot();
            paula.disk_dma_pending && (1_000..5_000).contains(&paula.disk_dma_words_remaining)
        };
        for _ in 0..300 {
            if mid_read(&original) {
                break;
            }
            original.run_frames(1).expect("one frame");
        }
        assert!(mid_read(&original), "{model:?} is reading the raw track");

        let saved = original.machine().snapshot().expect("a save");
        let mut runtime = AmigaRuntimeKind::blank(model);
        runtime.restore(&saved).expect("the save loads");
        assert_eq!(runtime.snapshot().expect("a second save"), saved);
        assert!(runtime.drive().status().write_protect);
        let mut restored = HeadlessSession::new(runtime, model.frame_ticks());

        original.run_frames(40).expect("the original goes on");
        restored.run_frames(40).expect("the restored one goes on");
        assert_eq!(colour(&original), GREEN, "{model:?}");
        assert_eq!(colour(&restored), GREEN, "{model:?}");
        assert_eq!(
            original.machine().snapshot().expect("original"),
            restored.machine().snapshot().expect("restored"),
            "{model:?}"
        );
    }
}

/// Going from a raw track to an AmigaDOS one, the head stays where it is round
/// the disk.
#[test]
fn an_amigados_track_keeps_the_angle_of_the_disk() {
    const PAL_E_CLOCK_HZ: u64 = 709_379;
    // The guest finds track 0, which is raw here, and steps in to track 2.
    let mut image = b"UAE-1ADF\0\0\0\xA0".to_vec();
    let raw_len = CELLS.div_ceil(8);
    for track in 0..160 {
        let (kind, len, bits) = if track == 0 {
            (1u8, raw_len, CELLS)
        } else {
            (0, SECTOR_TRACK, SECTOR_TRACK * 8)
        };
        image.extend([0, 0, 0, kind]);
        image.extend((len as u32).to_be_bytes());
        image.extend((bits as u32).to_be_bytes());
    }
    image.resize(image.len() + raw_len + 159 * SECTOR_TRACK, 0);
    for model in [Model::A500OcsPal, Model::A500PlusEcsPal, Model::A1200AgaPal] {
        let mut session = session(model, test_rom(model), &image);
        let mut streamed = 0;
        for _ in 0..60 {
            session.run_frames(1).expect("one frame");
            let machine = session.machine();
            let stream = machine.track_stream_diagnostic_snapshot();
            if stream.cache_cylinder != Some(1)
                || !machine.paula().disk_diagnostic_snapshot().disk_dma_pending
            {
                continue;
            }
            let words = stream.word_count;
            let angle = machine.drive().position_in(words as u32, PAL_E_CLOCK_HZ) as usize;
            let apart = stream.word_cursor.abs_diff(angle);
            assert!(
                apart.min(words - apart) <= 2,
                "{model:?}: word {} at {angle}",
                stream.word_cursor
            );
            streamed += 1;
        }
        assert!(streamed > 5, "{model:?} read the track");
    }
}

#[test]
fn the_image_is_protected_and_comes_back_unchanged() {
    let disk = disk();
    let model = Model::A500OcsPal;
    let mut session = session(model, test_rom(model), &disk);
    session.run_frames(20).expect("a bounded run");
    let runtime = session.machine_mut();
    assert!(runtime.drive().status().write_protect);
    assert_eq!(runtime.export_media("floppy-0", "adf").expect("disk"), disk);
    runtime.reset(ResetKind::Hard);
    assert!(runtime.drive().status().write_protect);
    assert_eq!(runtime.export_media("floppy-0", "adf").expect("disk"), disk);
}

#[test]
fn a_faulty_image_says_what_is_wrong_and_leaves_the_drive_alone() {
    let disk = disk();
    let mut unknown = disk.clone();
    unknown[12 + 2 * 12 + 3] = 9;
    let mut runtime = AmigaRuntimeKind::blank(Model::A500OcsPal);
    insert(&mut runtime, &disk).expect("the good disk");
    for (bytes, expected) in [
        (
            &disk[..disk.len() - 1],
            "corrupt extended ADF: track 159: its data runs past the end of the file",
        ),
        (
            &unknown[..],
            "unsupported extended ADF: track 2: its type is neither AmigaDOS nor raw",
        ),
    ] {
        let error = insert(&mut runtime, bytes).expect_err("a faulty image");
        assert!(error.to_string().contains(expected), "{error}");
        assert_eq!(runtime.export_media("floppy-0", "adf").expect("disk"), disk);
    }
}

/// The whole path: Kickstart boots the AmigaDOS track, trackdisk.device reads
/// another, and the program then takes the drive over for the raw one.
#[test]
#[ignore = "FIXTURE: original kick13.rom in EMU198X_AMIGA_REFERENCE_ROM_DIR or the conventional ROM directory"]
fn kickstart_1_3_boots_the_disk_and_its_program_reads_the_raw_track() {
    let root = std::env::var_os("EMU198X_AMIGA_REFERENCE_ROM_DIR").map_or_else(
        || {
            std::path::PathBuf::from(std::env::var_os("HOME").expect("HOME"))
                .join(".emu198x/roms/commodore-amiga")
        },
        std::path::PathBuf::from,
    );
    let rom = std::fs::read(root.join("kick13.rom")).expect("original Kickstart 1.3 fixture");
    let mut raw = raw_track();
    raw[13_000] ^= 0x04;
    for model in [Model::A500OcsPal, Model::A500OcsNtsc] {
        for (disk, expected) in [(disk(), GREEN), (disk_with(&raw), RED)] {
            let mut session = session(model, rom.clone(), &disk);
            assert_eq!(verdict(&mut session, 900), expected, "{model:?}");
        }
    }
}
