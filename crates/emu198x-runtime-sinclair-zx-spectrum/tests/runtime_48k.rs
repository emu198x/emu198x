use emu198x_common_sinclair_zx_spectrum::MemoryBus;
use emu198x_common_sinclair_zx_spectrum::timing::{SCREEN_HEIGHT, SCREEN_WIDTH, TIMING_48K};
use emu198x_runtime_sinclair_zx_spectrum::ApplyInputEvent;
use emu198x_runtime_sinclair_zx_spectrum::*;
use emu198x_shell::{
    AudioPacket, AudioSink, ControlCommand, FirmwareImage, FirmwareSet, FramePacket, FrameSink,
    HeadlessSession, HostIo, InputEvent, MachineCore, MachineError, MachineTime, MediaImage,
    MediaKind, MediaSet, MediaTransportAction, MediaTransportCommand, NullTraceSink, PixelFormat,
    ResetKind, SessionQueryProvider, read_media_asset,
};
use std::fs;
use std::path::PathBuf;

#[test]
fn runtime_loads_tap_media_into_tape_slot() {
    let mut runtime = SpectrumIssue3Ram48kRuntime::from_rom_bytes(&[0; 16 * 1024])
        .expect("dummy ROM should load");
    let tap = minimal_tap();
    let mut media = MediaSet::new();
    media.push(MediaImage::new("tape-1", MediaKind::Tape, &tap));

    runtime
        .load_media(&media)
        .expect("valid TAP should load into runtime");

    assert!(runtime.machine().tape_is_loaded());
    assert!(!runtime.machine().tape_is_playing());
}

#[test]
fn pzx_pause_timing_uses_the_machine_cpu_clock() {
    let mut tape = b"PZXT\x02\x00\x00\x00\x01\x00PAUS\x04\x00\x00\x00".to_vec();
    tape.extend_from_slice(&3_500_000u32.to_le_bytes());
    let mut media = MediaSet::new();
    media.push(MediaImage::new("tape-1", MediaKind::Tape, &tape));

    let mut spectrum_48k = SpectrumIssue3Ram48kRuntime::blank();
    spectrum_48k.load_media(&media).expect("load 48K tape");
    let mut spectrum_128k = Spectrum128kRuntime::blank();
    spectrum_128k.load_media(&media).expect("load 128K tape");
    spectrum_48k.machine_mut().tape_play();
    spectrum_128k.machine_mut().tape_play();

    assert_eq!(
        spectrum_48k.machine().tape_player().span_countdown(),
        3_500_000
    );
    assert_eq!(
        spectrum_128k.machine().tape_player().span_countdown(),
        3_546_895
    );
}

#[test]
fn malformed_waveform_keeps_the_current_tape_playing() {
    let mut runtime = SpectrumIssue3Ram48kRuntime::blank();
    let tap = minimal_tap();
    let mut media = MediaSet::new();
    media.push(MediaImage::new("tape-1", MediaKind::Tape, &tap));
    runtime.load_media(&media).expect("mount control tape");
    runtime.machine_mut().tape_play();
    let original = runtime.machine().tape_player().clone();
    assert!(original.is_playing());
    assert!(original.span_countdown() > 0);

    let broken_csw = b"Compressed Square Wave\x1a\x01\x01\x44\xac\x01\x00\x00\x00\x00\x23\x00";
    let mut broken_zrle =
        include_bytes!("../../../test-data/sinclair/zx-spectrum/csw/marker-v2-zrle.csw").to_vec();
    *broken_zrle.last_mut().expect("Z-RLE checksum") ^= 1;
    for (bytes, expected_error) in [
        (b"PZXT".as_slice(), "PZX"),
        (broken_csw.as_slice(), "truncated CSW pulse at byte 33"),
        (broken_zrle.as_slice(), "Z-RLE"),
    ] {
        let mut replacement = MediaSet::new();
        replacement.push(MediaImage::new("tape-1", MediaKind::Tape, bytes));
        match runtime.load_media(&replacement) {
            Err(MachineError::InvalidMedia { slot, reason }) => {
                assert_eq!(slot, "tape-1");
                assert!(reason.contains(expected_error), "{reason}");
            }
            other => panic!("expected invalid tape, got {other:?}"),
        }
        assert_eq!(runtime.machine().tape_player(), &original);
    }
}

#[test]
fn runtime_can_boot_from_declared_firmware_set() {
    let mut firmware = FirmwareSet::new();
    firmware.push(FirmwareImage::new(
        "sinclair-zx-spectrum-48k-rom",
        &[0; 16 * 1024],
    ));

    let runtime = SpectrumIssue3Ram48kRuntime::from_firmware(&firmware);
    assert!(
        runtime.is_ok(),
        "declared 48K firmware should boot the runtime"
    );
}

#[test]
fn audio_controls_mutate_machine_speaker_mixer() {
    let mut runtime = SpectrumIssue3Ram48kRuntime::from_rom_bytes(&[0; 16 * 1024])
        .expect("dummy ROM should load");

    runtime.set_audio_channel_enabled(SpeakerChannel::Speaker, false);
    runtime.set_audio_channel_gain(SpeakerChannel::Speaker, 0.25);

    let controls = runtime.audio_controls();
    assert!(!controls.channel(SpeakerChannel::Speaker).enabled());
    assert_eq!(controls.channel(SpeakerChannel::Speaker).gain(), 0.25);
}

#[test]
fn runtime_rejects_unknown_media_slot() {
    let mut runtime = SpectrumIssue3Ram48kRuntime::from_rom_bytes(&[0; 16 * 1024])
        .expect("dummy ROM should load");
    let tap = minimal_tap();
    let mut media = MediaSet::new();
    media.push(MediaImage::new("tape-9", MediaKind::Tape, &tap));

    let err = runtime
        .load_media(&media)
        .expect_err("unknown slot must be rejected");
    assert!(matches!(
        err,
        MachineError::UnknownMediaSlot { ref slot } if slot == "tape-9"
    ));
}

#[test]
fn runtime_run_until_emits_frame_and_audio_packets() {
    let mut runtime = SpectrumIssue3Ram48kRuntime::from_rom_bytes(&[0; 16 * 1024])
        .expect("dummy ROM should load");
    let mut frame_sink = RecordingFrameSink::default();
    let mut audio_sink = RecordingAudioSink::default();
    let mut trace_sink = NullTraceSink;
    let inputs = [InputEvent::Key {
        name: "q".into(),
        pressed: true,
    }];
    let target = MachineTime::new(u64::from(TIMING_48K.halfcycles_per_frame));
    let mut host = HostIo {
        input_events: &inputs,
        frame_sink: &mut frame_sink,
        audio_sink: &mut audio_sink,
        trace_sink: &mut trace_sink,
    };

    let result = runtime
        .run_until(target, &mut host)
        .expect("one frame should run");

    assert_eq!(result.reached, target);
    assert_eq!(frame_sink.frames, 1);
    assert_eq!(
        frame_sink.last_dimensions,
        Some((SCREEN_WIDTH as u32, SCREEN_HEIGHT as u32))
    );
    assert_eq!(frame_sink.last_format, Some(PixelFormat::Indexed8));
    assert_eq!(audio_sink.packets, 1);
    assert!(audio_sink.last_samples > 0);
    assert_eq!(runtime.machine().read_fe(0xfbfe) & 0x01, 0x00);
}

#[test]
fn runtime_command_controls_tape_transport() {
    let mut runtime = SpectrumIssue3Ram48kRuntime::from_rom_bytes(&[0; 16 * 1024])
        .expect("dummy ROM should load");
    let tap = minimal_tap();
    let mut media = MediaSet::new();
    media.push(MediaImage::new("tape-1", MediaKind::Tape, &tap));
    runtime
        .load_media(&media)
        .expect("valid TAP should load before transport commands");

    runtime
        .command(&ControlCommand::MediaTransport(MediaTransportCommand::new(
            "tape-1",
            MediaTransportAction::Start,
        )))
        .expect("tape start command should succeed");
    assert!(runtime.machine().tape_is_playing());

    runtime
        .command(&ControlCommand::MediaTransport(MediaTransportCommand::new(
            "tape-1",
            MediaTransportAction::Stop,
        )))
        .expect("tape stop command should succeed");
    assert!(!runtime.machine().tape_is_playing());
}

#[test]
fn runtime_snapshot_roundtrips_machine_state() {
    let mut runtime = SpectrumIssue3Ram48kRuntime::from_rom_bytes(&[0; 16 * 1024])
        .expect("dummy ROM should load");
    let tap = minimal_tap();
    let mut media = MediaSet::new();
    media.push(MediaImage::new("tape-1", MediaKind::Tape, &tap));
    runtime
        .load_media(&media)
        .expect("valid TAP should load before snapshot");
    runtime.machine_mut().write(0x8000, 0x42);
    runtime.machine_mut().apply_input_event(&InputEvent::Key {
        name: "q".into(),
        pressed: true,
    });
    runtime
        .command(&ControlCommand::MediaTransport(MediaTransportCommand::new(
            "tape-1",
            MediaTransportAction::Start,
        )))
        .expect("tape start command should succeed");

    let mut frame_sink = RecordingFrameSink::default();
    let mut audio_sink = RecordingAudioSink::default();
    let mut trace_sink = NullTraceSink;
    let mut host = HostIo {
        input_events: &[],
        frame_sink: &mut frame_sink,
        audio_sink: &mut audio_sink,
        trace_sink: &mut trace_sink,
    };
    runtime
        .run_until(
            MachineTime::new(u64::from(TIMING_48K.halfcycles_per_frame)),
            &mut host,
        )
        .expect("runtime should advance before snapshot");

    let snapshot = runtime.snapshot().expect("snapshot should encode");
    let before_restore = snapshot.clone();
    let mut restored = SpectrumIssue3Ram48kRuntime::blank();
    restored
        .restore(&snapshot)
        .expect("snapshot should restore into blank runtime");
    let after_restore = restored
        .snapshot()
        .expect("restored snapshot should encode");

    assert_eq!(after_restore, before_restore);
}

#[test]
fn spectrum_query_provider_lists_supported_paths() {
    let runtime = SpectrumIssue3Ram48kRuntime::from_rom_bytes(&[0; 16 * 1024])
        .expect("dummy ROM should load");
    let provider = SpectrumSessionQueryProvider;

    let paths = provider.query_paths(&runtime, Some("tape."));

    assert_eq!(
        paths,
        vec![
            // The provider returns these sorted.
            "tape.block".to_owned(),
            "tape.blocks".to_owned(),
            "tape.loaded".to_owned(),
            "tape.playing".to_owned(),
            "tape.progress".to_owned(),
            "tape.span_count".to_owned(),
            "tape.span_countdown".to_owned(),
            "tape.span_index".to_owned(),
        ]
    );
}

#[test]
fn spectrum_query_provider_lists_boot_and_screen_text_paths() {
    let runtime = SpectrumIssue3Ram48kRuntime::from_rom_bytes(&[0; 16 * 1024])
        .expect("dummy ROM should load");
    let provider = SpectrumSessionQueryProvider;

    let boot_paths = provider.query_paths(&runtime, Some("boot."));
    let screen_paths = provider.query_paths(&runtime, Some("screen.text."));

    assert_eq!(
        boot_paths,
        vec![
            "boot.detected".to_owned(),
            "boot.reason".to_owned(),
            "boot.row".to_owned()
        ]
    );
    assert_eq!(
        screen_paths,
        vec![
            "screen.text.cols".to_owned(),
            "screen.text.lines".to_owned(),
            "screen.text.rows".to_owned()
        ]
    );
}

#[test]
fn spectrum_query_provider_reads_runtime_state() {
    let mut runtime = SpectrumIssue3Ram48kRuntime::from_rom_bytes(&[0; 16 * 1024])
        .expect("dummy ROM should load");
    let tap = minimal_tap();
    let mut media = MediaSet::new();
    media.push(MediaImage::new("tape-1", MediaKind::Tape, &tap));
    runtime
        .load_media(&media)
        .expect("valid TAP should load before query");
    runtime
        .command(&ControlCommand::MediaTransport(MediaTransportCommand::new(
            "tape-1",
            MediaTransportAction::Start,
        )))
        .expect("tape start command should succeed");
    runtime.machine_mut().advance_tstates(9);
    let provider = SpectrumSessionQueryProvider;

    let issue = provider
        .query(&runtime, "machine.issue")
        .expect("issue query should resolve")
        .expect("provider should own issue path");
    let boot = provider
        .query(&runtime, "boot.detected")
        .expect("boot query should resolve")
        .expect("provider should own boot path");
    let cols = provider
        .query(&runtime, "screen.text.cols")
        .expect("screen text cols query should resolve")
        .expect("provider should own screen text cols path");
    let lines = provider
        .query(&runtime, "screen.text.lines")
        .expect("screen text lines query should resolve")
        .expect("provider should own screen text lines path");
    let tstate = provider
        .query(&runtime, "machine.tstate_in_frame")
        .expect("tstate query should resolve")
        .expect("provider should own tstate path");
    let tape = provider
        .query(&runtime, "tape.playing")
        .expect("tape query should resolve")
        .expect("provider should own tape path");

    assert_eq!(issue.value, serde_json::json!("issue3"));
    assert_eq!(boot.value, serde_json::json!(false));
    assert_eq!(cols.value, serde_json::json!(32));
    assert_eq!(
        lines
            .value
            .as_array()
            .expect("screen text lines should be returned as a JSON array")
            .len(),
        24
    );
    assert_eq!(tstate.value, serde_json::json!(9));
    assert_eq!(tape.value, serde_json::json!(true));
}

#[test]
#[ignore = "FIXTURE: requires local 48K ROM at ~/.emu198x/roms/sinclair-zx-spectrum-48k/48.rom"]
fn spectrum_query_provider_detects_booted_48k_rom() {
    let Some(rom_path) = spectrum_48k_rom_path() else {
        emu198x_test_skip::skip!(
            "HOME is not set; skipping ROM-backed Spectrum boot detection test"
        );
    };

    if !rom_path.is_file() {
        emu198x_test_skip::skip!("ROM not found at {}", rom_path.display());
    }

    let rom = match fs::read(&rom_path) {
        Ok(rom) => rom,
        Err(err) => panic!("failed to read {}: {err}", rom_path.display()),
    };

    let mut runtime = SpectrumIssue3Ram48kRuntime::from_rom_bytes(&rom)
        .expect("48K ROM path should contain a valid 16 KiB image");
    let mut frame_sink = RecordingFrameSink::default();
    let mut audio_sink = RecordingAudioSink::default();
    let mut trace_sink = NullTraceSink;
    let mut host = HostIo {
        input_events: &[],
        frame_sink: &mut frame_sink,
        audio_sink: &mut audio_sink,
        trace_sink: &mut trace_sink,
    };
    let provider = SpectrumSessionQueryProvider;

    runtime
        .run_until(
            MachineTime::new(u64::from(TIMING_48K.halfcycles_per_frame) * 200),
            &mut host,
        )
        .expect("48K runtime should reach the copyright screen");

    let detected = provider
        .query(&runtime, "boot.detected")
        .expect("boot detection query should resolve")
        .expect("provider should own boot detection path");
    let reason = provider
        .query(&runtime, "boot.reason")
        .expect("boot reason query should resolve")
        .expect("provider should own boot reason path");
    let row = provider
        .query(&runtime, "boot.row")
        .expect("boot row query should resolve")
        .expect("provider should own boot row path");
    let lines = provider
        .query(&runtime, "screen.text.lines")
        .expect("screen text lines query should resolve")
        .expect("provider should own screen text lines path");
    let line_values = lines
        .value
        .as_array()
        .expect("screen text lines should be returned as a JSON array");
    let detected_row = row
        .value
        .as_u64()
        .expect("boot row should resolve to one decoded text row") as usize;

    assert_eq!(detected.value, serde_json::json!(true));
    assert_eq!(
        reason.value,
        serde_json::json!(format!("found copyright banner on row {detected_row}"))
    );
    assert!(detected_row < line_values.len());
    assert!(
        line_values[detected_row]
            .as_str()
            .is_some_and(|line| line.contains("© 1982 Sinclair Research Ltd")),
        "decoded screen text should contain the 48K copyright banner"
    );
}

#[test]
#[ignore = "FIXTURE: requires local 48K ROM at ~/.emu198x/roms/sinclair-zx-spectrum-48k/48.rom"]
fn spectrum_boot_wait_and_prompt_input_change_decoded_text() {
    let Some(rom_path) = spectrum_48k_rom_path() else {
        emu198x_test_skip::skip!("HOME is not set; skipping ROM-backed Spectrum prompt input test");
    };

    if !rom_path.is_file() {
        emu198x_test_skip::skip!("ROM not found at {}", rom_path.display());
    }

    let rom = match fs::read(&rom_path) {
        Ok(rom) => rom,
        Err(err) => panic!("failed to read {}: {err}", rom_path.display()),
    };

    let runtime = SpectrumIssue3Ram48kRuntime::from_rom_bytes(&rom)
        .expect("48K ROM path should contain a valid 16 KiB image");
    let mut session = HeadlessSession::new_with_query_provider(
        runtime,
        u64::from(TIMING_48K.halfcycles_per_frame),
        SpectrumSessionQueryProvider,
    );

    let boot = session
        .wait_for_boot(250)
        .expect("48K ROM should reach boot detection within 250 frames");
    assert_eq!(boot.row, Some(23));

    session.queue_input(InputEvent::Key {
        name: "enter".into(),
        pressed: true,
    });
    session
        .run_frames(2)
        .expect("prompt exposure should advance with Enter held");
    session.queue_input(InputEvent::Key {
        name: "enter".into(),
        pressed: false,
    });
    session
        .run_frames(2)
        .expect("prompt exposure should advance after Enter release");

    // The ROM takes about ten frames to redraw the edit line after the key
    // is released, and the original two-frame budget was under that — the
    // assertion below read an empty line every time. Nobody saw it,
    // because the test is `#[ignore]`d and the ROM is not in CI.
    //
    // Polling rather than a larger magic number: the exact redraw latency
    // is the ROM's business, and a fixed count only moves where the cliff
    // is. Sixty frames is a second of emulated time, far past any redraw.
    let prompt_lines = wait_for_line(&mut session, 23, "K", 60);
    assert_eq!(
        prompt_lines[23].trim_end(),
        "K",
        "the K cursor should appear on the edit line within a second"
    );

    session.queue_input(InputEvent::Key {
        name: "a".into(),
        pressed: true,
    });
    session
        .run_frames(2)
        .expect("keyword entry should advance with A held");
    session.queue_input(InputEvent::Key {
        name: "a".into(),
        pressed: false,
    });
    session
        .run_frames(2)
        .expect("keyword entry should advance after A release");

    let edited_lines = screen_text_lines_from_session(&session);
    assert!(
        edited_lines[23].starts_with("NEW"),
        "expected BASIC prompt input to begin entering NEW, got {:?}",
        edited_lines[23]
    );
}

#[test]
#[ignore = "FIXTURE: requires local Manic Miner TZX zip"]
fn runtime_loads_zipped_manic_miner_tzx_media() {
    let Some(tape_path) = spectrum_manic_miner_tzx_path() else {
        emu198x_test_skip::skip!(
            "Manic Miner TZX zip not found; set EMU198X_SPECTRUM_MANIC_MINER_TZX to a Manic Miner TZX zip path"
        );
    };

    let tape = match read_media_asset(&tape_path, MediaKind::Tape) {
        Ok(tape) => tape,
        Err(err) => panic!("failed to read {}: {err}", tape_path.display()),
    };

    let mut runtime = SpectrumIssue3Ram48kRuntime::from_rom_bytes(&[0; 16 * 1024])
        .expect("dummy ROM should load");
    let mut media = MediaSet::new();
    media.push(MediaImage::new("tape-1", MediaKind::Tape, &tape.bytes));

    runtime
        .load_media(&media)
        .expect("zipped Manic Miner TZX should load into tape slot");
    assert!(runtime.machine().tape_is_loaded());
    assert!(!runtime.machine().tape_is_playing());
}

#[test]
#[ignore = "FIXTURE: requires local 48K ROM and Manic Miner TZX zip"]
fn spectrum_boots_and_loads_manic_miner_from_zipped_tzx() {
    let Some(rom_path) = spectrum_48k_rom_path() else {
        emu198x_test_skip::skip!("HOME is not set; skipping ROM-backed Manic Miner load test");
    };
    let Some(tape_path) = spectrum_manic_miner_tzx_path() else {
        emu198x_test_skip::skip!(
            "Manic Miner TZX zip not found; set EMU198X_SPECTRUM_MANIC_MINER_TZX to a Manic Miner TZX zip path"
        );
    };

    if !rom_path.is_file() {
        emu198x_test_skip::skip!("ROM not found at {}", rom_path.display());
    }

    let rom = match fs::read(&rom_path) {
        Ok(rom) => rom,
        Err(err) => panic!("failed to read {}: {err}", rom_path.display()),
    };
    let tape = match read_media_asset(&tape_path, MediaKind::Tape) {
        Ok(tape) => tape,
        Err(err) => panic!("failed to read {}: {err}", tape_path.display()),
    };

    let runtime = SpectrumIssue3Ram48kRuntime::from_rom_bytes(&rom)
        .expect("48K ROM path should contain a valid 16 KiB image");
    let mut session = HeadlessSession::new_with_query_provider(
        runtime,
        u64::from(TIMING_48K.halfcycles_per_frame),
        SpectrumSessionQueryProvider,
    );
    let mut media = MediaSet::new();
    media.push(MediaImage::new("tape-1", MediaKind::Tape, &tape.bytes));
    session
        .load_media(&media)
        .expect("zipped Manic Miner TZX should load into the tape deck");

    let boot = session
        .wait_for_boot(250)
        .expect("48K ROM should reach boot detection within 250 frames");
    assert_eq!(boot.row, Some(23));

    let autoload = autoload_basic_tape(
        &mut session,
        DEFAULT_TAPE_AUTOLOAD_SLOT,
        DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES,
    )
    .expect("autoload should type LOAD \"\" and start tape transport");
    assert_eq!(autoload.boot.row, Some(23));
    assert_eq!(autoload.slot, DEFAULT_TAPE_AUTOLOAD_SLOT);

    let loaded = session
        .wait_for_query_text_contains("screen.text.lines", "MANIC MINER", 12_000)
        .expect("Manic Miner should load from the zipped TZX fixture");
    assert_eq!(loaded.line, Some(19));
    assert!(loaded.matched_text.contains("MANIC MINER"));
}

#[test]
#[ignore = "FIXTURE: requires local 48K ROM and Jet Set Willy TZX zip"]
fn spectrum_boots_and_loads_jet_set_willy_from_zipped_tzx() {
    let Some(rom_path) = spectrum_48k_rom_path() else {
        emu198x_test_skip::skip!("HOME is not set; skipping ROM-backed Jet Set Willy load test");
    };
    let Some(tape_path) = spectrum_jet_set_willy_tzx_path() else {
        emu198x_test_skip::skip!(
            "Jet Set Willy TZX zip not found; set EMU198X_SPECTRUM_JET_SET_WILLY_TZX to a Jet Set Willy TZX zip path"
        );
    };

    if !rom_path.is_file() {
        emu198x_test_skip::skip!("ROM not found at {}", rom_path.display());
    }

    let rom = match fs::read(&rom_path) {
        Ok(rom) => rom,
        Err(err) => panic!("failed to read {}: {err}", rom_path.display()),
    };
    let tape = match read_media_asset(&tape_path, MediaKind::Tape) {
        Ok(tape) => tape,
        Err(err) => panic!("failed to read {}: {err}", tape_path.display()),
    };

    let runtime = SpectrumIssue3Ram48kRuntime::from_rom_bytes(&rom)
        .expect("48K ROM path should contain a valid 16 KiB image");
    let mut session = HeadlessSession::new_with_query_provider(
        runtime,
        u64::from(TIMING_48K.halfcycles_per_frame),
        SpectrumSessionQueryProvider,
    );
    let mut media = MediaSet::new();
    media.push(MediaImage::new("tape-1", MediaKind::Tape, &tape.bytes));
    session
        .load_media(&media)
        .expect("zipped Jet Set Willy TZX should load into the tape deck");

    let boot = session
        .wait_for_boot(250)
        .expect("48K ROM should reach boot detection within 250 frames");
    assert_eq!(boot.row, Some(23));

    let autoload = autoload_basic_tape(
        &mut session,
        DEFAULT_TAPE_AUTOLOAD_SLOT,
        DEFAULT_TAPE_AUTOLOAD_BOOT_FRAMES,
    )
    .expect("autoload should type LOAD \"\" and start tape transport");
    assert_eq!(autoload.boot.row, Some(23));
    assert_eq!(autoload.slot, DEFAULT_TAPE_AUTOLOAD_SLOT);

    let loaded = session
        .wait_for_query_text_contains("screen.text.lines", "Enter Code at grid location", 12_000)
        .expect("Jet Set Willy should reach the copy-protection code screen");
    assert_eq!(loaded.line, Some(8));
    assert!(loaded.matched_text.contains("Enter Code at grid location"));
}

fn minimal_tap() -> Vec<u8> {
    let mut tap = vec![0x13, 0x00];
    tap.push(0x00);
    tap.extend_from_slice(&[0; 17]);
    tap.push(0x00);
    tap
}

fn minimal_tzx() -> Vec<u8> {
    // ZXTape! 0x1A signature + version 1.20, no body.
    let mut tzx = b"ZXTape!\x1a".to_vec();
    tzx.push(1);
    tzx.push(20);
    tzx
}

#[test]
fn runtime_loads_tzx_media_into_tape_slot() {
    // Exercises the TZX dispatch arm in `runtime::load_tape_bytes`,
    // which wasn't covered by the existing TAP-only test. The empty
    // TZX header parses to a zero-span stream — the runtime accepts
    // it without error, which is the path under test.
    let mut runtime = SpectrumIssue3Ram48kRuntime::from_rom_bytes(&[0; 16 * 1024])
        .expect("dummy ROM should load");
    let tzx = minimal_tzx();
    let mut media = MediaSet::new();
    media.push(MediaImage::new("tape-1", MediaKind::Tape, &tzx));

    runtime
        .load_media(&media)
        .expect("valid TZX should load into the runtime");
}

#[test]
fn runtime_rejects_malformed_tap_bytes() {
    let mut runtime = SpectrumIssue3Ram48kRuntime::from_rom_bytes(&[0; 16 * 1024])
        .expect("dummy ROM should load");
    // Two bytes total — claims a 19-byte block but the body is missing.
    let bogus = vec![0x13u8, 0x00];
    let mut media = MediaSet::new();
    media.push(MediaImage::new("tape-1", MediaKind::Tape, &bogus));

    let err = runtime
        .load_media(&media)
        .expect_err("truncated TAP must surface as InvalidMedia");
    assert!(matches!(err, MachineError::InvalidMedia { ref slot, .. } if slot == "tape-1"));
}

#[test]
fn runtime_rejects_malformed_tzx_bytes() {
    let mut runtime = SpectrumIssue3Ram48kRuntime::from_rom_bytes(&[0; 16 * 1024])
        .expect("dummy ROM should load");
    // ZXTape! header but missing version bytes.
    let bogus: Vec<u8> = b"ZXTape!\x1a".to_vec();
    let mut media = MediaSet::new();
    media.push(MediaImage::new("tape-1", MediaKind::Tape, &bogus));

    let err = runtime
        .load_media(&media)
        .expect_err("truncated TZX header must surface as InvalidMedia");
    assert!(matches!(err, MachineError::InvalidMedia { .. }));
}

#[test]
fn runtime_rejects_disk_slot_on_48k() {
    // 48K has no disk interface; the default `supports_disk_slot`
    // returns false, sending every disk slot down the
    // `UnknownMediaSlot` path.
    let mut runtime = SpectrumIssue3Ram48kRuntime::from_rom_bytes(&[0; 16 * 1024])
        .expect("dummy ROM should load");
    let mut media = MediaSet::new();
    media.push(MediaImage::new("disk-a", MediaKind::Disk, &[0u8; 16]));

    let err = runtime
        .load_media(&media)
        .expect_err("48K runtime has no disk interface");
    assert!(matches!(err, MachineError::UnknownMediaSlot { .. }));
}

#[test]
fn runtime_rejects_unsupported_media_kind() {
    let mut runtime = SpectrumIssue3Ram48kRuntime::from_rom_bytes(&[0; 16 * 1024])
        .expect("dummy ROM should load");
    let mut media = MediaSet::new();
    media.push(MediaImage::new("cart-1", MediaKind::Cartridge, &[0u8; 8]));

    let err = runtime
        .load_media(&media)
        .expect_err("48K runtime has no cartridge slot");
    assert!(matches!(err, MachineError::UnsupportedMediaKind { .. }));
}

#[test]
fn runtime_reset_clears_time_and_keyboard_matrix() {
    let mut runtime = SpectrumIssue3Ram48kRuntime::from_rom_bytes(&[0; 16 * 1024])
        .expect("dummy ROM should load");
    let inputs = [InputEvent::Key {
        name: "q".into(),
        pressed: true,
    }];
    let mut frame_sink = RecordingFrameSink::default();
    let mut audio_sink = RecordingAudioSink::default();
    let mut trace_sink = NullTraceSink;
    let mut host = HostIo {
        input_events: &inputs,
        frame_sink: &mut frame_sink,
        audio_sink: &mut audio_sink,
        trace_sink: &mut trace_sink,
    };
    runtime
        .run_until(
            MachineTime::new(u64::from(TIMING_48K.halfcycles_per_frame)),
            &mut host,
        )
        .expect("one frame should run before reset");
    assert!(runtime.time().get() > 0);

    runtime.reset(ResetKind::Hard);

    assert_eq!(runtime.time(), MachineTime::default());
    // Keyboard matrix should have been cleared back to all-released.
    assert_eq!(runtime.machine().read_fe(0xfbfe) & 0x01, 0x01);
}

#[test]
fn runtime_rejects_unknown_transport_slot() {
    let mut runtime = SpectrumIssue3Ram48kRuntime::from_rom_bytes(&[0; 16 * 1024])
        .expect("dummy ROM should load");
    let err = runtime
        .command(&ControlCommand::MediaTransport(MediaTransportCommand::new(
            "tape-9",
            MediaTransportAction::Start,
        )))
        .expect_err("transport command on unknown slot must fail");
    assert!(matches!(err, MachineError::UnknownMediaSlot { ref slot } if slot == "tape-9"));
}

#[test]
fn runtime_capabilities_advertise_snapshot_export() {
    let runtime = SpectrumIssue3Ram48kRuntime::from_rom_bytes(&[0; 16 * 1024])
        .expect("dummy ROM should load");
    let caps = runtime.capabilities();
    assert!(caps.contains(&emu198x_shell::known_capability("snapshot-export")));
    assert!(caps.contains(&emu198x_shell::known_capability("tape-input")));
}

// `EMU198X_SPECTRUM_48K_ROM` first, so CI can provision one copy and
// point every Spectrum test at it; the home directory is the developer
// fallback. Matches `z80test.rs` and `float_bus_oracle.rs`.
fn spectrum_48k_rom_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("EMU198X_SPECTRUM_48K_ROM") {
        return Some(PathBuf::from(path));
    }
    std::env::var_os("HOME")
        .map(|home| PathBuf::from(home).join(".emu198x/roms/sinclair-zx-spectrum-48k/48.rom"))
}

fn spectrum_manic_miner_tzx_path() -> Option<PathBuf> {
    std::env::var_os("EMU198X_SPECTRUM_MANIC_MINER_TZX")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
}

fn spectrum_jet_set_willy_tzx_path() -> Option<PathBuf> {
    std::env::var_os("EMU198X_SPECTRUM_JET_SET_WILLY_TZX")
        .map(PathBuf::from)
        .filter(|path| path.is_file())
}

/// Run until `line` reads `expected`, or `budget` frames elapse.
///
/// Returns the decoded screen either way, so the caller's assertion is what
/// reports the failure — a helper that panicked itself would hide which
/// expectation was not met.
fn wait_for_line(
    session: &mut HeadlessSession<SpectrumIssue3Ram48kRuntime, SpectrumSessionQueryProvider>,
    line: usize,
    expected: &str,
    budget: u32,
) -> Vec<String> {
    let mut lines = screen_text_lines_from_session(session);
    for _ in 0..budget {
        if lines[line].trim_end() == expected {
            return lines;
        }
        session
            .run_frames(1)
            .expect("waiting should advance frames");
        lines = screen_text_lines_from_session(session);
    }
    lines
}

fn screen_text_lines_from_session(
    session: &HeadlessSession<SpectrumIssue3Ram48kRuntime, SpectrumSessionQueryProvider>,
) -> Vec<String> {
    let result = session
        .query("screen.text.lines")
        .expect("screen text lines query should resolve");
    result
        .value
        .as_array()
        .expect("screen text lines query should return a JSON array")
        .iter()
        .map(|line| {
            line.as_str()
                .expect("screen text lines should contain strings")
                .to_owned()
        })
        .collect()
}

#[derive(Default)]
struct RecordingFrameSink {
    frames: usize,
    last_dimensions: Option<(u32, u32)>,
    last_format: Option<PixelFormat>,
}

impl FrameSink for RecordingFrameSink {
    fn push_frame(&mut self, frame: FramePacket<'_>) -> Result<(), MachineError> {
        self.frames += 1;
        self.last_dimensions = Some((frame.width, frame.height));
        self.last_format = Some(frame.format);
        Ok(())
    }
}

#[derive(Default)]
struct RecordingAudioSink {
    packets: usize,
    last_samples: usize,
}

impl AudioSink for RecordingAudioSink {
    fn push_audio(&mut self, packet: AudioPacket<'_>) -> Result<(), MachineError> {
        self.packets += 1;
        self.last_samples = packet.samples.len();
        Ok(())
    }
}
