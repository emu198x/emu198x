//! Cassette `load_media` wiring for the BBC Micro (#386).
//!
//! The mount and reset checks use synthetic firmware. The guest LOAD replay
//! uses the stock BBC MOS and BASIC ROMs.

use std::{fs, path::PathBuf};

use emu198x_runtime_acorn_bbc_micro::{BbcMicroRuntime, Model};
use emu198x_shell::{
    FamilyRuntime, HeadlessSession, MachineCore, MachineError, MediaImage, MediaKind, MediaSet,
    ResetKind, ScriptError, ScriptMediaKind, ScriptObservation, ScriptStep, SessionError,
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

fn runtime() -> BbcMicroRuntime {
    BbcMicroRuntime::new(Model::BbcModelB, vec![0u8; 16384])
        .expect("synthetic MOS builds the machine")
}

fn load(rt: &mut BbcMicroRuntime, bytes: &[u8]) -> Result<(), MachineError> {
    let mut media = MediaSet::new();
    media.push(MediaImage::new("tape-1", MediaKind::Tape, bytes));
    rt.load_media(&media)
}

#[test]
fn model_b_exports_guest_recording_through_the_shared_script() {
    const MARKER: u8 = 0xa3;
    let program = [
        0x78, // SEI
        0xa9, 0x85, 0x8d, 0x10, 0xfe, // Motor on, cassette selected, 1200 baud.
        0xa9, 0x15, 0x8d, 0x08, 0xfe, // ACIA: divide by 16, 8N1.
        0xa9, MARKER, 0x8d, 0x09, 0xfe, // Queue the marker.
        0xa2, 0x20, // LDX #32
        0xa0, 0x00, // outer: LDY #0
        0x88, 0xd0, 0xfd, // inner: DEY; BNE inner
        0xca, 0xd0, 0xf8, // DEX; BNE outer
        0xa9, 0x05, 0x8d, 0x10, 0xfe, // Motor off, finishing the recording.
        0x4c, 0x1f, 0xc0, // Stay here.
    ];
    let mut rom = vec![0; 16_384];
    rom[..program.len()].copy_from_slice(&program);
    rom[0x3ffc..0x3ffe].copy_from_slice(&0xc000u16.to_le_bytes());
    let runtime = BbcMicroRuntime::new(Model::BbcModelB, rom).expect("Model B");
    let ticks = runtime.native_frame_ticks();
    let mut session = HeadlessSession::new(runtime, ticks);

    let scratch = std::env::temp_dir().join(format!("bbc-script-export-{}", std::process::id()));
    fs::create_dir(&scratch).expect("scratch directory");
    let path = scratch.join("recording.uef");
    let step = ScriptStep::ExportMedia {
        slot: "tape-1".to_owned(),
        format: "uef".to_owned(),
        path: path.clone(),
    };
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        assert!(matches!(
            step.execute_collect(&mut session),
            Err(ScriptError::Session(SessionError::Machine(MachineError::InvalidMedia {
                slot, reason
            }))) if slot == "tape-1" && reason == "no completed cassette recording"
        ));
        assert!(!path.exists());
        session.run_frames(3).expect("transmit the marker");
        let exported = step.execute_collect(&mut session).expect("script export");
        let bytes = fs::read(&path).expect("exported file");
        assert_eq!(
            exported,
            Some(ScriptObservation::MediaExport {
                slot: "tape-1".to_owned(),
                format: "uef".to_owned(),
                path: path.clone(),
                bytes: bytes.len(),
            }),
        );
        let recorded =
            emu198x_common_acorn_cassette::uef::parse(&bytes).expect("valid UEF recording");
        let marker =
            emu198x_common_acorn_cassette::uef::parse(&uef_with_byte(MARKER)).expect("known UEF");
        let serial_frame = &marker.pulses[1..];
        assert!(
            recorded
                .pulses
                .windows(serial_frame.len())
                .any(|window| window == serial_frame),
            "recording must contain the guest's complete serial frame",
        );
        assert!(step.execute_collect(&mut session).is_err());
        assert_eq!(fs::read(&path).expect("existing file preserved"), bytes);
    }));
    fs::remove_dir_all(scratch).expect("cleanup");
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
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
#[ignore = "FIXTURE: needs the BBC MOS and BASIC ROMs"]
fn stock_mos_loads_csw_marker_through_the_cassette_slot() {
    const ADDRESS: u16 = 0x1900;
    const EXPECTED: [u8; 16] = [
        0x6d, 0x2a, 0x9f, 0x53, 0x04, 0x7b, 0xb1, 0xec, 0x1d, 0xa8, 0x50, 0xd7, 0x2c, 0x46, 0x91,
        0xfe,
    ];

    let roms = PathBuf::from(std::env::var_os("HOME").expect("home directory"))
        .join(".emu198x/roms/acorn-bbc-micro");
    let mos = fs::read(roms.join("os.rom")).expect("stock MOS");
    let basic = fs::read(roms.join("basic.rom")).expect("stock BASIC");
    let mut runtime = BbcMicroRuntime::new(Model::BbcModelB, mos).expect("BBC Model B");
    runtime.insert_sideways_rom(15, basic);
    let ticks = runtime.native_frame_ticks();
    let mut session = HeadlessSession::new(runtime, ticks);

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

    let marker = |session: &HeadlessSession<BbcMicroRuntime>| {
        let machine = session.machine().machine().expect("BBC Model B");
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
            .expect("BBC Model B")
            .cassette_motor_on(),
        "the MOS switched the cassette motor on"
    );
    session.run_frames(80).expect("advance inside the carrier");
    assert_eq!(marker(&session), [0; 16]);
    let state = session.snapshot_bytes().expect("save during the carrier");
    session.run_frames(320).expect("read cassette");
    assert_eq!(marker(&session), EXPECTED);
    session
        .restore_snapshot(&state)
        .expect("restore during the carrier");
    assert_eq!(marker(&session), [0; 16]);
    session.run_frames(320).expect("read restored cassette");
    assert_eq!(marker(&session), EXPECTED);
}

#[test]
#[ignore = "FIXTURE: needs the BBC MOS and BASIC ROMs"]
fn stock_mos_save_exports_a_recording_that_loads_in_a_fresh_machine() {
    const ADDRESS: u16 = 0x1900;
    const MARKER: [u8; 16] = [
        0x6d, 0x2a, 0x9f, 0x53, 0x04, 0x7b, 0xb1, 0xec, 0x1d, 0xa8, 0x50, 0xd7, 0x2c, 0x46, 0x91,
        0xfe,
    ];
    let roms = PathBuf::from(std::env::var_os("HOME").expect("home"))
        .join(".emu198x/roms/acorn-bbc-micro");
    let make_session = || {
        let mos = fs::read(roms.join("os.rom")).expect("stock MOS");
        let basic = fs::read(roms.join("basic.rom")).expect("stock BASIC");
        let mut runtime = BbcMicroRuntime::new(Model::BbcModelB, mos).expect("BBC Model B");
        runtime.insert_sideways_rom(15, basic);
        let ticks = runtime.native_frame_ticks();
        HeadlessSession::new(runtime, ticks)
    };
    let type_command = |session: &mut HeadlessSession<BbcMicroRuntime>, text: &str| {
        ScriptStep::TypeString {
            text: text.to_owned(),
            hold_frames: None,
            settle_frames: None,
        }
        .execute_collect(session)
        .expect("type MOS command");
    };

    let mut source = make_session();
    source.run_frames(100).expect("boot");
    let board = source.machine_mut().machine_mut().expect("BBC Model B");
    for (i, byte) in MARKER.into_iter().enumerate() {
        board.poke(ADDRESS + u16::try_from(i).expect("offset"), byte);
    }
    type_command(&mut source, "*SAVE MARKER 1900 1910\n");
    // The MOS prompts for Record and Return before sending the file.
    source.run_frames(20).expect("record prompt");
    type_command(&mut source, "\n");
    source.run_frames(248).expect("run into SAVE");
    assert!(source.machine().export_media("tape-1", "uef").is_err());
    let state = source.machine().snapshot().expect("snapshot during SAVE");
    let mut restored = make_session();
    restored
        .machine_mut()
        .restore(&state)
        .expect("restore during SAVE");
    restored.run_frames(280).expect("complete restored SAVE");
    let image = restored
        .machine()
        .export_media("tape-1", "uef")
        .expect("export restored recording");
    source.run_frames(280).expect("complete original SAVE");
    assert_eq!(
        source
            .machine()
            .export_media("tape-1", "uef")
            .expect("export original recording"),
        image
    );

    let mut replay = make_session();
    load(replay.machine_mut(), &image).expect("mount recording");
    replay.run_frames(100).expect("boot");
    assert_ne!(
        replay
            .machine()
            .machine()
            .expect("fresh board")
            .peek(ADDRESS),
        MARKER[0]
    );
    type_command(&mut replay, "*LOAD MARKER\n");
    replay.run_frames(350).expect("complete LOAD");
    let board = replay.machine().machine().expect("BBC Model B");
    let actual = std::array::from_fn(|i| board.peek(ADDRESS + u16::try_from(i).expect("offset")));
    assert_eq!(actual, MARKER);
}
