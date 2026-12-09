//! Cassette `load_media` wiring for the Acorn Electron (#394).
//!
//! The mount and reset checks use synthetic firmware. The CSW replay uses
//! the stock Electron OS and BASIC ROMs.

use std::{fs, path::PathBuf};

use emu198x_runtime_acorn_electron::{ElectronRuntime, Model};
use emu198x_shell::{
    FamilyRuntime, HeadlessSession, MachineCore, MachineError, MediaImage, MediaKind, MediaSet,
    ResetKind, ScriptMediaKind, ScriptStep,
};

/// A minimal valid UEF: magic + version, a carrier tone, and one data byte.
fn uef_with_byte(byte: u8) -> Vec<u8> {
    let mut image = b"UEF File!\0".to_vec();
    image.extend_from_slice(&[0x0a, 0x00]); // version 0.10
    image.extend_from_slice(&0x0110u16.to_le_bytes()); // carrier tone
    image.extend_from_slice(&2u32.to_le_bytes());
    image.extend_from_slice(&256u16.to_le_bytes());
    image.extend_from_slice(&0x0100u16.to_le_bytes()); // implicit data
    image.extend_from_slice(&1u32.to_le_bytes());
    image.push(byte);
    image
}

fn runtime() -> ElectronRuntime {
    ElectronRuntime::new(Model::Electron, vec![0u8; 16384], vec![0u8; 16384])
        .expect("synthetic OS + BASIC ROMs build the machine")
}

fn load(rt: &mut ElectronRuntime, bytes: &[u8]) -> Result<(), MachineError> {
    let mut media = MediaSet::new();
    media.push(MediaImage::new("tape-1", MediaKind::Tape, bytes));
    rt.load_media(&media)
}

#[test]
fn load_media_parses_a_uef_and_mounts_the_tape() {
    let mut rt = runtime();
    load(&mut rt, &uef_with_byte(0x41)).expect("UEF tape loads");
    assert!(rt.machine().expect("machine present").tape_loaded());
}

#[test]
fn load_media_mounts_a_standalone_csw() {
    // CSW 1.01, 48 kHz, RLE, initially low, one cycle of 2400 Hz.
    let tape = b"Compressed Square Wave\x1a\x01\x01\x80\xbb\x01\x00\x00\x00\x00\x0a\x0a";
    let mut rt = runtime();
    load(&mut rt, tape).expect("CSW tape loads");
    assert!(rt.machine().expect("machine present").tape_loaded());
    rt.reset(ResetKind::Hard);
    assert!(rt.machine().expect("machine present").tape_loaded());
}

#[test]
fn a_corrupt_csw_does_not_replace_the_mounted_tape() {
    let mut rt = runtime();
    load(&mut rt, &uef_with_byte(0x41)).expect("UEF tape loads");
    let before = rt.snapshot().expect("mounted UEF snapshot");
    let error = load(&mut rt, b"Compressed Square Wave\x1a").expect_err("truncated CSW");
    assert!(matches!(error, MachineError::InvalidMedia { slot, reason }
        if slot == "tape-1" && reason.contains("CSW")));
    assert_eq!(rt.snapshot().expect("rejected tape snapshot"), before);
}

#[test]
fn the_tape_survives_a_reset() {
    let mut rt = runtime();
    load(&mut rt, &uef_with_byte(0x41)).expect("UEF tape loads");
    rt.reset(ResetKind::Hard);
    // A reset rebuilds the machine; the tape stays in the deck.
    assert!(rt.machine().expect("machine present").tape_loaded());
}

#[test]
fn a_corrupt_uef_reports_invalid_media() {
    let mut rt = runtime();
    match load(&mut rt, b"not a uef file") {
        Err(MachineError::InvalidMedia { slot, .. }) => assert_eq!(slot, "tape-1"),
        other => panic!("expected InvalidMedia, got {other:?}"),
    }
}

#[test]
fn an_unknown_slot_is_rejected() {
    let mut rt = runtime();
    let uef = uef_with_byte(0x41);
    let mut media = MediaSet::new();
    media.push(MediaImage::new("tape-2", MediaKind::Tape, &uef));
    match rt.load_media(&media) {
        Err(MachineError::UnknownMediaSlot { slot }) => assert_eq!(slot, "tape-2"),
        other => panic!("expected UnknownMediaSlot, got {other:?}"),
    }
}

#[test]
#[ignore = "FIXTURE: needs the Electron OS and BASIC ROMs"]
fn stock_os_loads_csw_marker_through_the_cassette_slot() {
    const ADDRESS: u16 = 0x1900;
    const EXPECTED: [u8; 16] = [
        0x6d, 0x2a, 0x9f, 0x53, 0x04, 0x7b, 0xb1, 0xec, 0x1d, 0xa8, 0x50, 0xd7, 0x2c, 0x46, 0x91,
        0xfe,
    ];

    let mut session = stock_session();

    ScriptStep::LoadMedia {
        slot: "tape-1".to_owned(),
        kind: ScriptMediaKind::Tape,
        path: PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../test-data/acorn/bbc-micro/csw/marker.csw"),
        writable: false,
        cart_type: None,
    }
    .execute_collect(&mut session)
    .expect("mount CSW");

    let marker = |session: &HeadlessSession<ElectronRuntime>| {
        let machine = session.machine().machine().expect("Electron");
        std::array::from_fn::<_, 16, _>(|index| {
            machine.peek(ADDRESS + u16::try_from(index).expect("marker offset"))
        })
    };

    session.run_frames(300).expect("boot to BASIC");
    assert_eq!(marker(&session), [0; 16]);
    ScriptStep::TypeString {
        text: "*LOAD MARKER\n".to_owned(),
        hold_frames: None,
        settle_frames: None,
    }
    .execute_collect(&mut session)
    .expect("type cassette LOAD");
    assert!(
        session
            .machine()
            .machine()
            .expect("Electron")
            .cassette_motor_on(),
        "the OS switched the cassette motor on"
    );
    session.run_frames(80).expect("advance inside the carrier");
    assert_eq!(marker(&session), [0; 16]);
    let state = session.snapshot_bytes().expect("save during the carrier");
    // The fixture has a five-second leader. At 50 Hz, 220 frames are
    // enough to finish from the saved position and too few from rewind.
    session.run_frames(220).expect("read cassette");
    assert_eq!(marker(&session), EXPECTED);
    session
        .restore_snapshot(&state)
        .expect("restore during the carrier");
    assert_eq!(marker(&session), [0; 16]);
    session.run_frames(220).expect("read restored cassette");
    assert_eq!(marker(&session), EXPECTED);
}

fn stock_session() -> HeadlessSession<ElectronRuntime> {
    let roms = PathBuf::from(std::env::var_os("HOME").expect("home directory"))
        .join(".emu198x/roms/acorn-electron");
    let os = fs::read(roms.join("os.rom")).expect("stock OS");
    let basic = fs::read(roms.join("basic.rom")).expect("stock BASIC");
    let runtime = ElectronRuntime::new(Model::Electron, os, basic).expect("Electron");
    let ticks = runtime.native_frame_ticks();
    HeadlessSession::new(runtime, ticks)
}

fn type_text(session: &mut HeadlessSession<ElectronRuntime>, text: &str) {
    ScriptStep::TypeString {
        text: text.to_owned(),
        hold_frames: None,
        settle_frames: None,
    }
    .execute_collect(session)
    .expect("type at the Electron keyboard");
}

#[test]
#[ignore = "FIXTURE: needs the Electron OS and BASIC ROMs"]
fn stock_os_saves_a_multiblock_recording_that_loads_in_a_fresh_electron() {
    const START: u16 = 0x1900;
    const LENGTH: u16 = 0x0280;
    let expected: Vec<u8> = (0..LENGTH)
        .map(|offset| {
            let [low, high] = offset.to_le_bytes();
            low.wrapping_mul(73).wrapping_add(45) ^ high.wrapping_mul(131)
        })
        .collect();
    let mut recorder = stock_session();
    recorder.run_frames(300).expect("boot to BASIC");
    let machine = recorder.machine_mut().machine_mut().expect("Electron");
    for (addr, byte) in (START..START + LENGTH).zip(&expected) {
        machine.poke(addr, *byte);
    }
    type_text(&mut recorder, "*SAVE MARKER 1900 1B80\n");
    type_text(&mut recorder, "\n"); // The stock OS asks for RECORD then RETURN.
    recorder
        .run_frames(300)
        .expect("advance into the first data block");
    let machine = recorder.machine().machine().expect("Electron");
    assert!(
        machine.capturing_cassette(),
        "SAVE is still writing to tape"
    );
    let bits = machine
        .cassette_output()
        .recorded_bits()
        .expect("valid captured bits");
    assert!(bits.contains(&false), "the first byte has begun");
    let active = recorder
        .machine()
        .export_media("tape-1", "uef")
        .expect_err("active recording cannot export");
    assert!(matches!(active, MachineError::InvalidMedia { reason, .. }
        if reason.contains("still active")));
    let snapshot = recorder.snapshot_bytes().expect("snapshot during SAVE");
    let mut resumed = stock_session();
    resumed
        .restore_snapshot(&snapshot)
        .expect("restore during SAVE");

    recorder
        .run_frames(700)
        .expect("complete the original SAVE");
    resumed.run_frames(700).expect("complete the restored SAVE");
    let bytes = recorder
        .machine()
        .export_media("tape-1", "uef")
        .expect("original recording");

    let folder =
        std::env::temp_dir().join(format!("emu198x-electron-cassette-{}", std::process::id()));
    fs::create_dir(&folder).expect("create isolated export folder");
    let folder = ExportFolder(folder);
    let path = folder.0.join("marker.uef");
    resumed
        .export_media("tape-1", "uef", &path)
        .expect("write UEF to a new path");
    let exported = fs::read(&path).expect("read actual exported file");
    assert_eq!(
        exported, bytes,
        "original and restored recordings must match"
    );
    assert!(exported.starts_with(b"UEF File!\0"));
    assert!(resumed.export_media("tape-1", "uef", &path).is_err());
    assert_eq!(fs::read(&path).expect("read preserved export"), exported);

    let mut player = stock_session();
    ScriptStep::LoadMedia {
        slot: "tape-1".to_owned(),
        kind: ScriptMediaKind::Tape,
        path,
        writable: false,
        cart_type: None,
    }
    .execute_collect(&mut player)
    .expect("mount the actual exported recording");
    player.run_frames(300).expect("boot independently");
    let read = |session: &HeadlessSession<ElectronRuntime>| {
        let machine = session.machine().machine().expect("Electron");
        (START..START + LENGTH)
            .map(|addr| machine.peek(addr))
            .collect::<Vec<_>>()
    };
    assert_eq!(read(&player), vec![0; usize::from(LENGTH)]);
    type_text(&mut player, "*LOAD MARKER\n");
    player.run_frames(1000).expect("complete the cassette LOAD");
    assert_eq!(read(&player), expected);
}

struct ExportFolder(PathBuf);

impl Drop for ExportFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
