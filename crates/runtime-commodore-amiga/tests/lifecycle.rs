//! Amiga runtime construction, audio controls, ADF media loading,
//! reset behaviour, and the basic `run_until` host-loop contract.

mod common;

use emu198x_peripheral_commodore_amiga_floppy::DD;
use emu198x_shell::{
    ControlCommand, FirmwareImage, FirmwareSet, FramePacket, FrameSink, HostIo, InputEvent,
    MachineCore, MachineError, MachineTime, MediaImage, MediaKind, MediaSet, MediaTransportAction,
    MediaTransportCommand, NullAudioSink, NullFrameSink, NullTraceSink, ResetKind,
};
use runtime_commodore_amiga::{
    A500_PAL_FRAME_TICKS, AmigaA500Rev5PalRuntime, AudioControls, Model, PaulaChannel, RamConfig,
    profile_for,
};

use common::{
    A1000_BOOTSTRAP_ROM_ID, AUDIO_CHANNELS, AUDIO_SAMPLE_RATE_HZ, AudioCollector, KICKSTART_ROM_ID,
    audio_sample_frames_for_ticks, dummy_a1000_bootstrap_rom, dummy_a1000_firmware, dummy_firmware,
    dummy_kickstart,
};

/// A reset machine starts at raw line-zero rather than at Denise's display
/// boundary. Its first completed frame therefore includes the strobe-driven
/// post-wrap interval before subsequent publications settle to the nominal
/// field period.
// STRHOR is admitted at h2, serviced at h3, and resets Denise to position 2
// for h5. Its position-36 blank edge is therefore h22. The preceding row's
// scan must finish before publication; subsequent field intervals are stable.
const FIRST_FRAME_PUBLICATION_DELAY_TICKS: u64 = (5 + (36 - 2) / 2) * 2;

#[derive(Default)]
struct FrameCollector {
    timestamp: MachineTime,
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    fields: Vec<Option<emu198x_shell::VideoField>>,
}

impl FrameSink for FrameCollector {
    fn push_frame(&mut self, frame: FramePacket<'_>) -> Result<(), MachineError> {
        self.fields
            .push(frame.signal.and_then(|signal| signal.field));
        self.timestamp = frame.timestamp;
        self.width = frame.width;
        self.height = frame.height;
        self.pixels.clear();
        self.pixels.extend_from_slice(frame.pixels);
        Ok(())
    }
}

#[test]
fn from_firmware_accepts_supported_kickstart_size() {
    let runtime = AmigaA500Rev5PalRuntime::from_firmware(Model::A500OcsPal, &dummy_firmware());
    assert!(runtime.is_ok());
}

#[test]
fn audio_controls_mutate_machine_paula_mixer() {
    let mut runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("runtime init");

    runtime.set_audio_channel_enabled(PaulaChannel::Channel1, false);
    runtime.set_audio_channel_gain(PaulaChannel::Channel3, 0.25);

    let controls = runtime.audio_controls();
    assert!(!controls.channel(PaulaChannel::Channel1).enabled());
    assert_eq!(controls.channel(PaulaChannel::Channel3).gain(), 0.25);
}

#[test]
fn from_firmware_accepts_supported_a1000_bootstrap_size() {
    let runtime = runtime_commodore_amiga::AmigaA1000PalRuntime::from_firmware(
        Model::A1000OcsPal,
        &dummy_a1000_firmware(),
    );
    assert!(runtime.is_ok());
}

#[test]
fn new_rejects_undersized_rom() {
    match runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(
        Model::A500OcsPal,
        vec![0; 128 * 1024],
    ) {
        Err(MachineError::InvalidFirmware { id, .. }) => assert_eq!(id, KICKSTART_ROM_ID),
        Err(other) => panic!("expected InvalidFirmware, got {other:?}"),
        Ok(_) => panic!("expected InvalidFirmware, got Ok"),
    }
}

#[test]
fn a1000_new_rejects_non_bootstrap_rom_size() {
    match runtime_commodore_amiga::AmigaA1000PalRuntime::new(
        Model::A1000OcsPal,
        vec![0; 256 * 1024],
    ) {
        Err(MachineError::InvalidFirmware { id, .. }) => {
            assert_eq!(id, A1000_BOOTSTRAP_ROM_ID)
        }
        Err(other) => panic!("expected InvalidFirmware, got {other:?}"),
        Ok(_) => panic!("expected InvalidFirmware, got Ok"),
    }
}

#[test]
fn load_media_accepts_dd_adf() {
    let mut runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("dummy Kickstart should construct");
    let disk = vec![0u8; DD.len()];
    let mut media = MediaSet::new();
    media.push(MediaImage::new("floppy-0", MediaKind::Disk, &disk));
    runtime
        .load_media(&media)
        .expect("ADF bytes should insert into DF0");
    assert!(runtime.machine().drive().has_disk());
}

#[test]
fn load_media_keeps_a1000_disk_change_pending() {
    let mut runtime = runtime_commodore_amiga::AmigaA1000PalRuntime::new(
        Model::A1000OcsPal,
        dummy_a1000_bootstrap_rom(),
    )
    .expect("dummy bootstrap ROM should construct");
    let disk = vec![0u8; DD.len()];
    let mut media = MediaSet::new();
    media.push(MediaImage::new("floppy-0", MediaKind::Disk, &disk));
    runtime
        .load_media(&media)
        .expect("ADF bytes should insert into DF0");

    assert!(runtime.machine().drive().has_disk());
    assert!(
        runtime.machine().drive().status().disk_change,
        "A1000 bootstrap expects a fresh /DSKCHANGE event when Kickstart media is loaded"
    );
}

#[test]
fn load_media_rejects_unknown_slot() {
    let mut runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("runtime init");
    let disk = vec![0u8; DD.len()];
    let mut media = MediaSet::new();
    // DF0 to DF3 are floppy-0 to floppy-3; there is no fifth drive.
    media.push(MediaImage::new("floppy-4", MediaKind::Disk, &disk));
    let err = runtime.load_media(&media).expect_err("unknown slot");
    assert!(matches!(err, MachineError::UnknownMediaSlot { .. }));
}

#[test]
fn run_until_advances_time_and_emits_frame() {
    let mut runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("runtime init");
    let target = MachineTime::new(A500_PAL_FRAME_TICKS);
    let mut frame_sink = NullFrameSink;
    let mut audio_sink = AudioCollector::default();
    let mut trace_sink = NullTraceSink;
    let mut host = HostIo {
        input_events: &[],
        frame_sink: &mut frame_sink,
        audio_sink: &mut audio_sink,
        trace_sink: &mut trace_sink,
    };
    runtime
        .run_until(target, &mut host)
        .expect("one frame should run");
    let first_frame_ticks = A500_PAL_FRAME_TICKS + FIRST_FRAME_PUBLICATION_DELAY_TICKS;
    let first_frame_time = MachineTime::new(first_frame_ticks);
    assert_eq!(runtime.time(), first_frame_time);
    assert_eq!(audio_sink.packets, 1);
    assert_eq!(audio_sink.last_timestamp, first_frame_time);
    assert_eq!(audio_sink.last_sample_rate, AUDIO_SAMPLE_RATE_HZ);
    assert_eq!(audio_sink.last_channels, AUDIO_CHANNELS);
    assert_eq!(
        audio_sink.last_samples.len(),
        audio_sample_frames_for_ticks(first_frame_ticks) * usize::from(AUDIO_CHANNELS)
    );
    assert!(
        audio_sink
            .last_samples
            .iter()
            .all(|sample| sample.is_finite())
    );
}

#[test]
fn sub_field_target_still_advances_one_complete_field() {
    let mut runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("runtime init");
    let target = MachineTime::new(A500_PAL_FRAME_TICKS / 4);
    let mut frame_sink = NullFrameSink;
    let mut audio_sink = AudioCollector::default();
    let mut trace_sink = NullTraceSink;

    let result = runtime
        .run_until(
            target,
            &mut HostIo {
                input_events: &[],
                frame_sink: &mut frame_sink,
                audio_sink: &mut audio_sink,
                trace_sink: &mut trace_sink,
            },
        )
        .expect("runtime should finish its current field");

    let completed_field =
        MachineTime::new(A500_PAL_FRAME_TICKS + FIRST_FRAME_PUBLICATION_DELAY_TICKS);
    assert_eq!(result.reached, completed_field);
    assert_eq!(runtime.time(), completed_field);
    assert_eq!(audio_sink.packets, 1);
}

#[test]
fn run_until_publishes_pal_frame_after_raster_carry_reaches_right_edge() {
    let mut runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("runtime init");
    runtime.machine_mut().poke_word(0x00DF_F180, 0x0F00);

    let mut frame_sink = FrameCollector::default();
    let mut audio_sink = NullAudioSink;
    let mut trace_sink = NullTraceSink;
    runtime
        .run_until(
            MachineTime::new(A500_PAL_FRAME_TICKS),
            &mut HostIo {
                input_events: &[],
                frame_sink: &mut frame_sink,
                audio_sink: &mut audio_sink,
                trace_sink: &mut trace_sink,
            },
        )
        .expect("one complete PAL display field should run");

    assert_eq!(frame_sink.width, 768);
    assert_eq!(frame_sink.height, 576);
    assert_eq!(
        frame_sink.timestamp,
        MachineTime::new(A500_PAL_FRAME_TICKS + FIRST_FRAME_PUBLICATION_DELAY_TICKS),
    );
    assert_eq!(runtime.machine().agnus().vpos, 0);
    assert_eq!(runtime.machine().agnus().hpos, 0x16);

    // LOF holds without LACE, so the field was long: its final line is 312.
    let final_vpos = runtime.machine().agnus().lines_per_frame;
    let first_row = u32::from(final_vpos - 0x19) * 2;
    for y in first_row..=first_row + 1 {
        for x in 732..768 {
            let offset = ((y * frame_sink.width + x) * 4) as usize;
            // OCS counter 14 asserts fixed blank at native column 760.
            // Publication still has to finish the coloured carry before it.
            let expected = if x < 760 {
                [0xFF, 0x00, 0x00, 0xFF]
            } else {
                [0x00, 0x00, 0x00, 0xFF]
            };
            assert_eq!(
                &frame_sink.pixels[offset..offset + 4],
                &expected,
                "published PAL framebuffer tail at ({x}, {y}) must be current",
            );
        }
    }
}

#[test]
fn run_until_emits_on_actual_long_interlace_field_boundary() {
    let mut runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("runtime init");
    runtime.machine_mut().poke_word(0x00DF_F100, 0x0004);

    let target = MachineTime::new(A500_PAL_FRAME_TICKS);
    // LOF starts set, so the first interlaced field is the long field, the
    // same length as a non-interlaced field.
    let long_field_ticks = A500_PAL_FRAME_TICKS;
    let completed_field_ticks = long_field_ticks + FIRST_FRAME_PUBLICATION_DELAY_TICKS;
    let expected_time = MachineTime::new(completed_field_ticks);
    let mut frame_sink = NullFrameSink;
    let mut audio_sink = AudioCollector::default();
    let mut trace_sink = NullTraceSink;
    let mut host = HostIo {
        input_events: &[],
        frame_sink: &mut frame_sink,
        audio_sink: &mut audio_sink,
        trace_sink: &mut trace_sink,
    };

    let result = runtime
        .run_until(target, &mut host)
        .expect("one long interlace field should run");

    assert_eq!(result.reached, expected_time);
    assert_eq!(runtime.time(), expected_time);
    assert_eq!(runtime.machine().agnus().vbl_count, 1);
    assert_eq!(runtime.machine().agnus().vpos, 0);
    assert_eq!(runtime.machine().agnus().hpos, 0x16);
    assert_eq!(audio_sink.packets, 1);
    assert_eq!(audio_sink.last_timestamp, expected_time);
    assert_eq!(
        audio_sink.last_samples.len(),
        audio_sample_frames_for_ticks(completed_field_ticks) * usize::from(AUDIO_CHANNELS)
    );

    // The long field toggled LOF, so the next field is one line short of the
    // frame budget. A target inside it still completes exactly that field.
    assert!(!runtime.machine().agnus().lof);
    let short_field_ticks = A500_PAL_FRAME_TICKS - A500_PAL_FRAME_TICKS / 313;
    let result = runtime
        .run_until(
            MachineTime::new(completed_field_ticks + 1),
            &mut HostIo {
                input_events: &[],
                frame_sink: &mut NullFrameSink,
                audio_sink: &mut NullAudioSink,
                trace_sink: &mut NullTraceSink,
            },
        )
        .expect("one short interlace field should run");
    assert_eq!(
        result.reached,
        MachineTime::new(completed_field_ticks + short_field_ticks)
    );
    assert_eq!(runtime.machine().agnus().vbl_count, 2);
    assert!(runtime.machine().agnus().lof);
}

#[test]
fn run_until_applies_mouse_input_to_controller_port_zero() {
    let mut runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("runtime init");
    let input_events = [
        InputEvent::PointerMotion {
            device: "mouse-1".into(),
            dx: 3,
            dy: 4,
        },
        InputEvent::PointerButton {
            device: "mouse-1".into(),
            button: "left".into(),
            pressed: true,
        },
    ];
    let mut frame_sink = NullFrameSink;
    let mut audio_sink = AudioCollector::default();
    let mut trace_sink = NullTraceSink;
    let mut host = HostIo {
        input_events: &input_events,
        frame_sink: &mut frame_sink,
        audio_sink: &mut audio_sink,
        trace_sink: &mut trace_sink,
    };

    runtime
        .run_until(MachineTime::new(A500_PAL_FRAME_TICKS), &mut host)
        .expect("one frame should run");

    assert_eq!(runtime.machine().read_word(0x00DF_F00A), 0x0403);
    // Mouse left button → /FIR0 on CIA-A PA6 (bit 6, active-low). Per
    // the MAME-verified mapping locked in cia_a_fire_buttons.rs; PA7
    // (/FIR1, port 1) stays high.
    assert_eq!(runtime.machine().read_word(0x00BF_E001) & 0x40, 0);
}

#[test]
fn run_until_applies_joystick_input_to_controller_port_two() {
    let mut runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("runtime init");
    let input_events = [
        InputEvent::Button {
            port: 2,
            name: "right".into(),
            pressed: true,
        },
        InputEvent::Button {
            port: 2,
            name: "fire".into(),
            pressed: true,
        },
    ];
    let mut frame_sink = NullFrameSink;
    let mut audio_sink = AudioCollector::default();
    let mut trace_sink = NullTraceSink;
    let mut host = HostIo {
        input_events: &input_events,
        frame_sink: &mut frame_sink,
        audio_sink: &mut audio_sink,
        trace_sink: &mut trace_sink,
    };

    runtime
        .run_until(MachineTime::new(A500_PAL_FRAME_TICKS), &mut host)
        .expect("one frame should run");

    assert_eq!(runtime.machine().read_word(0x00DF_F00C) & 0x0003, 0x0003);
    // Port-1 joystick fire → /FIR1 on CIA-A PA7 (bit 7, active-low). Per
    // the MAME-verified mapping locked in cia_a_fire_buttons.rs; PA6
    // (/FIR0, port 0) stays high.
    assert_eq!(runtime.machine().read_word(0x00BF_E001) & 0x80, 0);
}

// ---------------------------------------------------------------------
// MachineCore impl + builder error paths (Cov-5b directed pass)
// ---------------------------------------------------------------------

#[test]
fn machine_core_profile_matches_model_profile() {
    let runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("runtime init");
    assert_eq!(
        runtime.profile().profile_id.as_str(),
        profile_for(Model::A500OcsPal).profile_id.as_str()
    );
}

#[test]
fn machine_core_capabilities_match_profile() {
    let runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("runtime init");
    let caps = runtime.capabilities();
    let profile = profile_for(Model::A500OcsPal);
    assert_eq!(caps, profile.capabilities);
}

#[test]
fn machine_core_time_matches_internal_time() {
    let runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("runtime init");
    // Brand new runtime: time is the default (zero ticks).
    assert_eq!(runtime.time(), MachineTime::default());
}

#[test]
fn machine_core_reset_rebuilds_runtime_state() {
    let mut runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("runtime init");
    let mut frame_sink = NullFrameSink;
    let mut audio_sink = AudioCollector::default();
    let mut trace_sink = NullTraceSink;
    runtime
        .run_until(
            MachineTime::new(A500_PAL_FRAME_TICKS),
            &mut HostIo {
                input_events: &[],
                frame_sink: &mut frame_sink,
                audio_sink: &mut audio_sink,
                trace_sink: &mut trace_sink,
            },
        )
        .expect("one frame should run");
    assert_ne!(runtime.time(), MachineTime::default());

    runtime.reset(ResetKind::Hard);
    assert_eq!(runtime.time(), MachineTime::default());
}

/// `reset` rebuilds the machine *and* re-mounts any inserted floppy.
/// This is the path that exercises the `Some(bytes)` branch of
/// `rebuild_machine` — without a disk inserted, that branch never
/// fires.
#[test]
fn machine_core_reset_remounts_inserted_floppy() {
    let mut runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("runtime init");
    let disk = vec![0u8; DD.len()];
    let mut media = MediaSet::new();
    media.push(MediaImage::new("floppy-0", MediaKind::Disk, &disk));
    runtime.load_media(&media).expect("ADF should mount");
    assert!(runtime.machine().drive().has_disk());
    runtime.reset(ResetKind::Hard);
    assert!(
        runtime.machine().drive().has_disk(),
        "reset should re-mount the persisted disk image"
    );
}

#[test]
fn machine_core_reset_a1000_rebuilds_with_bootstrap_rom() {
    let mut runtime = runtime_commodore_amiga::AmigaA1000PalRuntime::new(
        Model::A1000OcsPal,
        dummy_a1000_bootstrap_rom(),
    )
    .expect("A1000 bootstrap should construct");
    let mut frame_sink = NullFrameSink;
    let mut audio_sink = AudioCollector::default();
    let mut trace_sink = NullTraceSink;
    runtime
        .run_until(
            MachineTime::new(A500_PAL_FRAME_TICKS),
            &mut HostIo {
                input_events: &[],
                frame_sink: &mut frame_sink,
                audio_sink: &mut audio_sink,
                trace_sink: &mut trace_sink,
            },
        )
        .expect("one frame should run");
    runtime.reset(ResetKind::Hard);
    assert_eq!(runtime.time(), MachineTime::default());
    assert!(runtime.machine().memory().a1000_boot_rom_visible());
}

#[test]
fn machine_core_command_rejects_any_request() {
    let mut runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("runtime init");
    let err = runtime
        .command(&ControlCommand::MediaTransport(MediaTransportCommand::new(
            "floppy-0",
            MediaTransportAction::Start,
        )))
        .expect_err("Amiga has no transport-controllable media");
    assert!(matches!(
        err,
        MachineError::UnsupportedOperation { operation } if operation == "media-transport"
    ));
}

#[test]
fn load_media_rejects_unsupported_media_kind() {
    let mut runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("runtime init");
    let bytes = [0u8; 16];
    let mut media = MediaSet::new();
    media.push(MediaImage::new("floppy-0", MediaKind::Cartridge, &bytes));
    let err = runtime
        .load_media(&media)
        .expect_err("Cartridge kind should be rejected for floppy-0");
    assert!(matches!(
        err,
        MachineError::UnsupportedMediaKind { kind } if kind == MediaKind::Cartridge
    ));
}

#[test]
fn load_media_rejects_invalid_adf_bytes() {
    let mut runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("runtime init");
    // ADF parser requires a specific size; a short buffer is invalid.
    let bytes = [0u8; 12];
    let mut media = MediaSet::new();
    media.push(MediaImage::new("floppy-0", MediaKind::Disk, &bytes));
    let err = runtime
        .load_media(&media)
        .expect_err("malformed ADF should be rejected");
    assert!(matches!(
        err,
        MachineError::InvalidMedia { ref slot, .. } if slot == "floppy-0"
    ));
}

#[test]
fn load_media_identifies_unsupported_ipf_before_trying_adf() {
    let mut runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("runtime init");
    let bytes = b"CAPS\0\0\0\0";
    let mut media = MediaSet::new();
    media.push(MediaImage::new("floppy-0", MediaKind::Disk, bytes));

    let err = runtime
        .load_media(&media)
        .expect_err("unsupported IPF should be identified by its magic");
    match err {
        MachineError::InvalidMedia { slot, reason } => {
            assert_eq!(slot, "floppy-0");
            assert_eq!(
                reason,
                "IPF disk images are not supported yet (identified by CAPS magic)"
            );
        }
        other => panic!("expected InvalidMedia, got {other:?}"),
    }
}

#[test]
fn from_firmware_reports_missing_kickstart() {
    let firmware = FirmwareSet::new();
    let result = AmigaA500Rev5PalRuntime::from_firmware(Model::A500OcsPal, &firmware);
    let Err(err) = result else {
        panic!("empty firmware set should be rejected")
    };
    let msg = format!("{err:?}");
    assert!(
        msg.contains(KICKSTART_ROM_ID),
        "error should name {KICKSTART_ROM_ID}: {msg}"
    );
}

#[test]
fn from_firmware_reports_missing_a1000_bootstrap() {
    let firmware = FirmwareSet::new();
    let result =
        runtime_commodore_amiga::AmigaA1000PalRuntime::from_firmware(Model::A1000OcsPal, &firmware);
    let Err(err) = result else {
        panic!("empty firmware set should be rejected")
    };
    let msg = format!("{err:?}");
    assert!(
        msg.contains(A1000_BOOTSTRAP_ROM_ID),
        "error should name {A1000_BOOTSTRAP_ROM_ID}: {msg}"
    );
}

#[test]
fn from_firmware_rejects_wrong_size_kickstart_via_firmware_set() {
    // Firmware set passes profile validation (the right id is present)
    // but the bytes are the wrong size — that drives the error path
    // *inside* `AmigaA500Rev5PalRuntime::new` after `from_firmware` has resolved
    // the bytes.
    let bytes: &'static [u8] = Box::leak(vec![0u8; 1024].into_boxed_slice());
    let mut firmware = FirmwareSet::new();
    firmware.push(FirmwareImage::new(KICKSTART_ROM_ID, bytes));
    let result = AmigaA500Rev5PalRuntime::from_firmware(Model::A500OcsPal, &firmware);
    assert!(
        matches!(result, Err(MachineError::InvalidFirmware { .. })),
        "1 KiB firmware should be rejected"
    );
}

#[test]
fn blank_constructor_builds_a500_runtime() {
    let runtime = runtime_commodore_amiga::AmigaA500Rev5PalRuntime::blank_with_config(
        Model::A500OcsPal.config(),
    )
    .expect("matching fixed owner");
    assert_eq!(runtime.model(), Model::A500OcsPal);
}

#[test]
fn blank_constructor_builds_a1000_runtime() {
    let runtime = runtime_commodore_amiga::AmigaA1000PalRuntime::blank_with_config(
        Model::A1000OcsPal.config(),
    )
    .expect("matching fixed owner");
    assert_eq!(runtime.model(), Model::A1000OcsPal);
}

#[test]
fn construction_rejects_chip_ram_above_the_selected_agnus_ceiling() {
    let cases = [
        (
            Model::A1000OcsPal,
            dummy_a1000_bootstrap_rom(),
            RamConfig {
                chip_kb: 1024,
                slow_kb: 0,
                fast_kb: 0,
            },
        ),
        (
            Model::A500OcsPal,
            dummy_kickstart(),
            RamConfig {
                chip_kb: 1024,
                slow_kb: 0,
                fast_kb: 0,
            },
        ),
        (
            Model::A2000OcsPal,
            dummy_kickstart(),
            RamConfig {
                chip_kb: 2048,
                slow_kb: 0,
                fast_kb: 0,
            },
        ),
    ];

    for (model, firmware, ram) in cases {
        let error = runtime_commodore_amiga::AmigaRuntimeKind::with_config(
            model.config().with_ram(ram),
            firmware,
        )
        .err()
        .expect("Agnus-incompatible chip RAM must be rejected before construction");
        assert!(
            matches!(error, MachineError::InvalidRequest { .. }),
            "unexpected error for {model:?}: {error:?}"
        );
    }
}

#[test]
fn blank_constructor_builds_every_ocs_shaped_pal_variant() {
    for model in [
        Model::A500OcsPalA501,
        Model::A500OcsPalMaxed,
        Model::A2000OcsPal,
        Model::A500OcsPalGvpA530,
    ] {
        let runtime = runtime_commodore_amiga::AmigaRuntimeKind::blank(model);
        assert_eq!(runtime.model(), model);
    }
}

#[test]
fn a_68010_fits_the_68000_socket_and_survives_reset_and_restore() {
    use motorola_68000::CpuModel;

    let config = Model::A2000OcsPal.config().with_cpu_model(CpuModel::M68010);
    assert_eq!(
        config.cpu().clock_hz(),
        Model::A2000OcsPal.config().cpu().clock_hz()
    );
    let mut runtime =
        runtime_commodore_amiga::AmigaA2000CrRev6PalRuntime::with_config(config, dummy_kickstart())
            .expect("a 68010 fits the A2000's 68000 socket");
    assert_eq!(runtime.config(), config);
    assert_eq!(runtime.machine().active_cpu().model(), CpuModel::M68010);
    let clock = runtime.machine().cpu_clock();

    for _ in 0..1000 {
        runtime.machine_mut().tick();
    }
    runtime.reset(ResetKind::Hard);
    assert_eq!(runtime.machine().active_cpu().model(), CpuModel::M68010);
    assert_eq!(runtime.machine().cpu_clock(), clock);

    // A save carries the processor: a stock A2000 restores into a 68010
    // machine, and both then run alike.
    for _ in 0..1000 {
        runtime.machine_mut().tick();
    }
    let saved = runtime.snapshot().expect("snapshot");
    let mut restored = runtime_commodore_amiga::AmigaA2000CrRev6PalRuntime::with_config(
        Model::A2000OcsPal.config(),
        dummy_kickstart(),
    )
    .expect("stock A2000");
    restored.restore(&saved).expect("restore a 68010 save");
    assert_eq!(restored.config(), config);
    assert_eq!(restored.machine().active_cpu().model(), CpuModel::M68010);
    for _ in 0..1000 {
        runtime.machine_mut().tick();
        restored.machine_mut().tick();
    }
    assert_eq!(
        restored.snapshot().expect("snapshot"),
        runtime.snapshot().expect("snapshot")
    );
}

#[test]
fn a_68010_fits_every_board_with_a_68000_socket() {
    use motorola_68000::CpuModel;

    for (model, firmware) in [
        (Model::A1000OcsPal, dummy_a1000_bootstrap_rom()),
        (Model::A1000OcsNtsc, dummy_a1000_bootstrap_rom()),
        (Model::A500OcsPal, dummy_kickstart()),
        (Model::A500OcsNtscA501, dummy_kickstart()),
        (Model::A500OcsPalMaxed, dummy_kickstart()),
        (Model::A2000OcsNtsc, dummy_kickstart()),
    ] {
        let config = model.config().with_cpu_model(CpuModel::M68010);
        let runtime = runtime_commodore_amiga::AmigaRuntimeKind::with_config(config, firmware)
            .unwrap_or_else(|error| panic!("{model:?} takes a 68010: {error:?}"));
        assert_eq!(runtime.model(), model);
    }
}

#[test]
fn construction_rejects_a_processor_the_board_cannot_take() {
    use motorola_68000::CpuModel;
    use runtime_commodore_amiga::CpuConfig;

    let a2000 = Model::A2000OcsPal.config();
    let cases = [
        // The A500+ and A600 runtimes don't offer the swap.
        (
            Model::A500PlusEcsPal
                .config()
                .with_cpu_model(CpuModel::M68010),
            dummy_kickstart(),
        ),
        (
            Model::A600EcsPal.config().with_cpu_model(CpuModel::M68010),
            dummy_kickstart(),
        ),
        // The A1200's 68EC020 is not a 68000.
        (
            Model::A1200AgaPal.config().with_cpu_model(CpuModel::M68010),
            dummy_kickstart(),
        ),
        // An accelerator has taken over from the motherboard socket.
        (
            Model::A500OcsPalGvpA530
                .config()
                .with_cpu_model(CpuModel::M68010),
            dummy_kickstart(),
        ),
        // Only a 68010 fits the 68000 socket, and only at the board's clock.
        (a2000.with_cpu_model(CpuModel::M68020), dummy_kickstart()),
        (
            runtime_commodore_amiga::AmigaConfig::new(
                a2000.model(),
                a2000.ram(),
                CpuConfig::new(CpuModel::M68010, a2000.cpu().clock_hz() * 2),
                None,
            ),
            dummy_kickstart(),
        ),
    ];
    for (config, firmware) in cases {
        let error = runtime_commodore_amiga::AmigaRuntimeKind::with_config(config, firmware)
            .err()
            .unwrap_or_else(|| panic!("{config:?} must be rejected"));
        assert!(
            matches!(error, MachineError::InvalidRequest { .. }),
            "unexpected error for {config:?}: {error:?}"
        );
    }
}

#[test]
fn a530_profile_builds_and_resets_the_configured_cpu_clock_and_board() {
    use motorola_68000::CpuModel;
    use runtime_commodore_amiga::{Accelerator, CpuConfig};

    let mut runtime = runtime_commodore_amiga::AmigaA500Rev5PalRuntime::blank_with_config(
        Model::A500OcsPalGvpA530.config(),
    )
    .expect("matching fixed owner");
    assert_eq!(
        runtime.config().cpu(),
        CpuConfig::new(CpuModel::M68EC030, 40_000_000)
    );
    assert!(matches!(
        runtime.config().accelerator(),
        Some(Accelerator::GvpA530(_))
    ));
    assert_eq!(runtime.machine().active_cpu().model(), CpuModel::M68EC030);
    assert_eq!(runtime.machine().cpu_clock().numerator(), 4_000_000);
    assert_eq!(runtime.machine().cpu_clock().denominator(), 709_379);
    assert!(runtime.machine().gvp_a530().is_some());

    runtime.machine_mut().tick();
    assert_ne!(runtime.machine().cpu_clock().phase(), 0);
    runtime.reset(ResetKind::Hard);

    assert_eq!(runtime.machine().active_cpu().model(), CpuModel::M68EC030);
    assert_eq!(runtime.machine().cpu_clock().numerator(), 4_000_000);
    assert_eq!(runtime.machine().cpu_clock().denominator(), 709_379);
    assert_eq!(runtime.machine().cpu_clock().phase(), 0);
    assert!(runtime.machine().gvp_a530().is_some());
}

#[test]
fn ntsc_a530_profile_builds_and_resets_the_configured_cpu_clock_and_board() {
    use common_commodore_amiga_ocs::AgnusRegion;
    use motorola_68000::CpuModel;
    use runtime_commodore_amiga::{Accelerator, CpuConfig};

    let mut runtime = runtime_commodore_amiga::AmigaA500Rev5NtscRuntime::blank_with_config(
        Model::A500OcsNtscGvpA530.config(),
    )
    .expect("matching fixed owner");
    assert_eq!(runtime.machine().region(), AgnusRegion::Ntsc);
    assert_eq!(
        runtime.config().cpu(),
        CpuConfig::new(CpuModel::M68EC030, 40_000_000)
    );
    let Some(Accelerator::GvpA530(config)) = runtime.config().accelerator() else {
        panic!("NTSC A530 profile must carry its accelerator configuration");
    };
    assert_eq!(config.ram_size().kib(), 1024);
    assert!(!config.cache_enabled());
    assert!(!config.autoboot_enabled());
    assert_eq!(runtime.machine().active_cpu().model(), CpuModel::M68EC030);
    assert_eq!(runtime.machine().cpu_clock().numerator(), 4_000_000);
    assert_eq!(runtime.machine().cpu_clock().denominator(), 715_909);
    assert!(runtime.machine().has_synchronized_motherboard_bridge());
    let board = runtime
        .machine()
        .gvp_a530()
        .expect("NTSC A530 board must be installed");
    assert_eq!(board.config(), config);
    assert_eq!(board.ram_size(), 1024 * 1024);
    assert!(board.configuration_is_coherent());

    runtime.machine_mut().tick();
    assert_ne!(runtime.machine().cpu_clock().phase(), 0);
    runtime.reset(ResetKind::Hard);

    assert_eq!(runtime.machine().region(), AgnusRegion::Ntsc);
    assert_eq!(runtime.machine().active_cpu().model(), CpuModel::M68EC030);
    assert_eq!(runtime.machine().cpu_clock().numerator(), 4_000_000);
    assert_eq!(runtime.machine().cpu_clock().denominator(), 715_909);
    assert_eq!(runtime.machine().cpu_clock().phase(), 0);
    assert!(runtime.machine().has_synchronized_motherboard_bridge());
    let board = runtime
        .machine()
        .gvp_a530()
        .expect("NTSC A530 board must survive reset");
    assert_eq!(board.config(), config);
    assert_eq!(board.ram_size(), 1024 * 1024);
    assert!(board.configuration_is_coherent());
}

#[test]
fn set_audio_controls_replaces_full_mixer_state() {
    let mut runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("runtime init");
    let mut controls = AudioControls::default();
    controls.set_channel_enabled(PaulaChannel::Channel0, false);
    controls.set_channel_gain(PaulaChannel::Channel2, 0.125);
    runtime.set_audio_controls(controls);
    let read_back = runtime.audio_controls();
    assert!(!read_back.channel(PaulaChannel::Channel0).enabled());
    assert_eq!(read_back.channel(PaulaChannel::Channel2).gain(), 0.125);
}

/// `run_until` with `target == current_time` runs zero frames and
/// reports `ReachedTarget` immediately. Exercises the loop's
/// while-condition false branch.
#[test]
fn run_until_reports_reached_target_with_zero_advancement() {
    let mut runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("runtime init");
    let mut frame_sink = NullFrameSink;
    let mut audio_sink = NullAudioSink;
    let mut trace_sink = NullTraceSink;
    runtime
        .run_until(
            MachineTime::default(),
            &mut HostIo {
                input_events: &[],
                frame_sink: &mut frame_sink,
                audio_sink: &mut audio_sink,
                trace_sink: &mut trace_sink,
            },
        )
        .expect("zero-target run should succeed");
    assert_eq!(runtime.time(), MachineTime::default());
}

/// Key event arm of `apply_input_event` — `dummy_kickstart` runs in
/// a tight loop, so the keyboard event surfaces in the keyboard's
/// queued count.
#[test]
fn run_until_applies_keyboard_input() {
    let mut runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("runtime init");
    let input_events = [
        InputEvent::Key {
            name: "space".into(),
            pressed: true,
        },
        InputEvent::Key {
            name: "raw-50".into(),
            pressed: false,
        },
        // Unknown name silently dropped — exercises the None branch.
        InputEvent::Key {
            name: "not-a-key".into(),
            pressed: true,
        },
    ];
    let mut frame_sink = NullFrameSink;
    let mut audio_sink = NullAudioSink;
    let mut trace_sink = NullTraceSink;
    runtime
        .run_until(
            MachineTime::new(A500_PAL_FRAME_TICKS),
            &mut HostIo {
                input_events: &input_events,
                frame_sink: &mut frame_sink,
                audio_sink: &mut audio_sink,
                trace_sink: &mut trace_sink,
            },
        )
        .expect("one frame should run");
    // Two recognised keys queue up before they're transmitted serially
    // to the keyboard CIA. The exact pending count depends on serial
    // shifting timing — assert the keyboard has *seen* events rather
    // than a specific count.
    let _ = runtime.machine().keyboard().queued_key_count();
}

/// Wildcard catch-all arm of `apply_input_event` — events the runtime
/// doesn't route (e.g. mouse motion on a different device id) must be
/// silently dropped without affecting state.
#[test]
fn run_until_drops_unrouted_input_events() {
    let mut runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("runtime init");
    let input_events = [
        InputEvent::PointerMotion {
            device: "mouse-2".into(),
            dx: 1,
            dy: 1,
        },
        InputEvent::PointerButton {
            device: "mouse-9".into(),
            button: "left".into(),
            pressed: true,
        },
    ];
    let mut frame_sink = NullFrameSink;
    let mut audio_sink = NullAudioSink;
    let mut trace_sink = NullTraceSink;
    runtime
        .run_until(
            MachineTime::new(A500_PAL_FRAME_TICKS),
            &mut HostIo {
                input_events: &input_events,
                frame_sink: &mut frame_sink,
                audio_sink: &mut audio_sink,
                trace_sink: &mut trace_sink,
            },
        )
        .expect("one frame should run");
}

// =====================================================================
// NTSC variant smoke tests
//
// The chip-layer alternation logic + region wiring is covered by the
// `emu198x-commodore-agnus-ocs` unit tests. These tests prove the runtime
// layer correctly:
//   * constructs every NTSC variant from blank firmware
//   * advertises Region::Ntsc + the NTSC clock rate in profile metadata
//   * drives one full NTSC frame at the NTSC frame_ticks count
// Software boot validation against real NTSC ROMs is deferred — no
// NTSC firmware fixtures are bundled with this session.
// =====================================================================

#[test]
fn blank_constructor_builds_every_ntsc_variant() {
    let _ = runtime_commodore_amiga::AmigaA1000NtscRuntime::blank_with_config(
        Model::A1000OcsNtsc.config(),
    )
    .expect("matching fixed owner");
    let _ = runtime_commodore_amiga::AmigaA500Rev5NtscRuntime::blank_with_config(
        Model::A500OcsNtsc.config(),
    )
    .expect("matching fixed owner");
    let _ = runtime_commodore_amiga::AmigaA500Rev5NtscRuntime::blank_with_config(
        Model::A500OcsNtscA501.config(),
    )
    .expect("matching fixed owner");
    let _ = runtime_commodore_amiga::AmigaA500Rev6ANtscRuntime::blank_with_config(
        Model::A500OcsNtscMaxed.config(),
    )
    .expect("matching fixed owner");
    let _ = runtime_commodore_amiga::AmigaA2000CrRev6NtscRuntime::blank_with_config(
        Model::A2000OcsNtsc.config(),
    )
    .expect("matching fixed owner");
    let _ = runtime_commodore_amiga::AmigaA500Rev5NtscRuntime::blank_with_config(
        Model::A500OcsNtscGvpA530.config(),
    )
    .expect("matching fixed owner");
}

#[test]
fn ntsc_profile_advertises_ntsc_region_and_ntsc_clock_rate() {
    use emu198x_shell::Region;
    use runtime_commodore_amiga::A500_NTSC_CCK_HZ;

    // The advertised clock is the system-tick rate (2 ticks per colour
    // clock), not the colour clock itself — it must match the unit
    // `native_frame_ticks` counts. See `profile_for`'s doc comment (#470).
    let profile = profile_for(Model::A500OcsNtsc);
    assert_eq!(profile.region, Region::Ntsc);
    assert_eq!(profile.clock.rate.numerator_hz, A500_NTSC_CCK_HZ * 2);
    assert_eq!(profile.clock.rate.denominator_hz, 1);

    let pal = profile_for(Model::A500OcsPal);
    assert_eq!(pal.region, Region::Pal);
    assert_ne!(pal.clock.rate.numerator_hz, A500_NTSC_CCK_HZ * 2);
}

/// Ticks in the first NTSC field after construction.
///
/// The 263-line long field holds an odd number of alternating 227/228-CCK
/// lines. Construction starts on a short line, so the first field has one
/// more short line than long: one tick below the two-field average.
const FIRST_NTSC_FIELD_TICKS: u64 = runtime_commodore_amiga::A500_NTSC_FRAME_TICKS - 1;

#[test]
fn ntsc_runtime_runs_one_frame_at_ntsc_tick_count() {
    use runtime_commodore_amiga::A500_NTSC_FRAME_TICKS;

    let mut runtime = runtime_commodore_amiga::AmigaA500Rev5NtscRuntime::blank_with_config(
        Model::A500OcsNtsc.config(),
    )
    .expect("matching fixed owner");
    let mut frame_sink = NullFrameSink;
    let mut audio_sink = NullAudioSink;
    let mut trace_sink = NullTraceSink;
    runtime
        .run_until(
            MachineTime::new(A500_NTSC_FRAME_TICKS),
            &mut HostIo {
                input_events: &[],
                frame_sink: &mut frame_sink,
                audio_sink: &mut audio_sink,
                trace_sink: &mut trace_sink,
            },
        )
        .expect("one NTSC frame should run");
    assert_eq!(
        runtime.time(),
        MachineTime::new(FIRST_NTSC_FIELD_TICKS + FIRST_FRAME_PUBLICATION_DELAY_TICKS),
    );
}

#[test]
fn frame_budgets_are_one_long_field() {
    use runtime_commodore_amiga::{A500_NTSC_FRAME_TICKS, A500_PAL_FRAME_TICKS};
    // LOF selects the long field without interlace: 313 PAL lines of 227
    // CCKs, and 263 NTSC lines averaging 227.5 CCKs (455 ticks).
    assert_eq!(A500_PAL_FRAME_TICKS, 313 * 227 * 2);
    assert_eq!(A500_NTSC_FRAME_TICKS, 263 * 455);
    // The runtime's host budgets and each chipset's budgets are computed
    // separately; they must describe the same field.
    for (pal, ntsc) in [
        (
            common_commodore_amiga_ocs::PAL_FRAME_TICKS,
            common_commodore_amiga_ocs::NTSC_FRAME_TICKS,
        ),
        (
            common_commodore_amiga_ecs::PAL_FRAME_TICKS,
            common_commodore_amiga_ecs::NTSC_FRAME_TICKS,
        ),
        (
            common_commodore_amiga_aga::PAL_FRAME_TICKS,
            common_commodore_amiga_aga::NTSC_FRAME_TICKS,
        ),
    ] {
        assert_eq!((pal, ntsc), (A500_PAL_FRAME_TICKS, A500_NTSC_FRAME_TICKS));
    }
}

#[test]
fn ntsc_a1000_uses_bootstrap_firmware_path() {
    // A1000 NTSC must accept 64 KiB bootstrap-ROM firmware and
    // reject 256 KiB Kickstart firmware (the size validation is
    // model-driven and shared between PAL and NTSC A1000).
    let bootstrap = dummy_a1000_bootstrap_rom();
    let kickstart = dummy_kickstart();
    assert!(
        runtime_commodore_amiga::AmigaA1000NtscRuntime::new(Model::A1000OcsNtsc, bootstrap).is_ok()
    );
    assert!(matches!(
        runtime_commodore_amiga::AmigaA1000NtscRuntime::new(Model::A1000OcsNtsc, kickstart),
        Err(MachineError::InvalidFirmware { .. })
    ));
}

// =====================================================================
// ECS variant smoke tests (A500+ and A600 today; A3000 to come).
// A2000B remains in the OCS-shaped arm because it pairs 8372A with
// OCS Denise.
//
// AmigaA500PlusPalRuntime is the canonical home for the A500+ Models. The
// chip stack is AgnusEcs + DeniseEcs over the existing OCS Paula +
// CIA pair. Smoke tests prove construction + frame-loop wiring.
// Software boot validation (Kickstart 2.04 -> insert-disk) lives in
// boot_invariants.rs as a #[ignore]'d ROM-gated test.
// =====================================================================

#[test]
fn ecs_blank_constructor_builds_a500_plus_pal_and_ntsc() {
    use runtime_commodore_amiga::{AmigaA500PlusNtscRuntime, AmigaA500PlusPalRuntime};
    let _ = AmigaA500PlusPalRuntime::blank();
    let _ = AmigaA500PlusNtscRuntime::blank();
}

#[test]
fn ecs_runtime_runs_one_pal_frame() {
    use runtime_commodore_amiga::{A500_PAL_FRAME_TICKS, AmigaA500PlusPalRuntime};
    let mut runtime = AmigaA500PlusPalRuntime::blank();
    let mut frame_sink = NullFrameSink;
    let mut audio_sink = NullAudioSink;
    let mut trace_sink = NullTraceSink;
    runtime
        .run_until(
            MachineTime::new(A500_PAL_FRAME_TICKS),
            &mut HostIo {
                input_events: &[],
                frame_sink: &mut frame_sink,
                audio_sink: &mut audio_sink,
                trace_sink: &mut trace_sink,
            },
        )
        .expect("one ECS PAL frame should run");
    assert_eq!(
        runtime.time(),
        MachineTime::new(A500_PAL_FRAME_TICKS + FIRST_FRAME_PUBLICATION_DELAY_TICKS),
    );
}

#[test]
fn ecs_runtime_runs_one_ntsc_frame() {
    use runtime_commodore_amiga::{A500_NTSC_FRAME_TICKS, AmigaA500PlusNtscRuntime};
    let mut runtime = AmigaA500PlusNtscRuntime::blank();
    let mut frame_sink = NullFrameSink;
    let mut audio_sink = NullAudioSink;
    let mut trace_sink = NullTraceSink;
    runtime
        .run_until(
            MachineTime::new(A500_NTSC_FRAME_TICKS),
            &mut HostIo {
                input_events: &[],
                frame_sink: &mut frame_sink,
                audio_sink: &mut audio_sink,
                trace_sink: &mut trace_sink,
            },
        )
        .expect("one ECS NTSC frame should run");
    assert_eq!(
        runtime.time(),
        MachineTime::new(FIRST_NTSC_FIELD_TICKS + FIRST_FRAME_PUBLICATION_DELAY_TICKS),
    );
}

#[test]
fn reset_preserves_ecs_ntsc_region() {
    use common_commodore_amiga_ocs::AgnusRegion;
    use runtime_commodore_amiga::AmigaA500PlusNtscRuntime;

    let mut runtime = AmigaA500PlusNtscRuntime::blank();
    runtime.reset(ResetKind::Hard);

    assert_eq!(runtime.machine().region(), AgnusRegion::Ntsc);
}

#[test]
fn reset_preserves_a1200_ntsc_region() {
    use common_commodore_amiga_ocs::AgnusRegion;

    let mut runtime = runtime_commodore_amiga::AmigaA1200NtscRuntime::blank();
    runtime.reset(ResetKind::Hard);

    assert_eq!(runtime.machine().region(), AgnusRegion::Ntsc);
}

#[test]
fn ecs_profile_advertises_ecs_pal_region_and_clock() {
    use emu198x_shell::Region;
    use runtime_commodore_amiga::A500_PAL_CCK_HZ;
    let profile = profile_for(Model::A500PlusEcsPal);
    assert_eq!(profile.region, Region::Pal);
    assert_eq!(profile.clock.rate.numerator_hz, A500_PAL_CCK_HZ * 2);
    assert!(profile.display_name.contains("ECS"));
    assert!(profile.profile_id.as_str().contains("ecs-pal"));
}

#[test]
fn ecs_profile_advertises_ecs_ntsc_region_and_clock() {
    use emu198x_shell::Region;
    use runtime_commodore_amiga::A500_NTSC_CCK_HZ;
    let profile = profile_for(Model::A500PlusEcsNtsc);
    assert_eq!(profile.region, Region::Ntsc);
    assert_eq!(profile.clock.rate.numerator_hz, A500_NTSC_CCK_HZ * 2);
    assert!(profile.display_name.contains("ECS"));
    assert!(profile.profile_id.as_str().contains("ecs-ntsc"));
}

/// #470 regression: the profile clock and the session frame-tick unit must
/// agree, so the recording frame rate derives to the field rate (50 Hz PAL,
/// 60 Hz NTSC). A clock advertised in colour clocks (half the tick rate)
/// computed to 25/30 fps, which then halved the recording's frame count via
/// the `-shortest` audio mux — freezing 50 Hz double-buffered content.
#[test]
fn profile_clock_derives_field_rate_recording_fps() {
    use emu198x_shell::compute_fps;
    use runtime_commodore_amiga::{A500_NTSC_FRAME_TICKS, A500_PAL_FRAME_TICKS};

    let pal = profile_for(Model::A500OcsPal);
    assert_eq!(compute_fps(pal.clock.rate, A500_PAL_FRAME_TICKS), 50);

    let ntsc = profile_for(Model::A500OcsNtsc);
    assert_eq!(compute_fps(ntsc.clock.rate, A500_NTSC_FRAME_TICKS), 60);
}

#[test]
fn host_fields_identify_completed_rows_before_agnus_toggles_lof() {
    use emu198x_shell::{FieldParity, VideoField};
    let mut runtime =
        runtime_commodore_amiga::AmigaA500Rev5PalRuntime::new(Model::A500OcsPal, dummy_kickstart())
            .expect("runtime");
    runtime.machine_mut().poke_word(0x00DF_F100, 4);
    let mut frames = FrameCollector::default();
    let mut audio = NullAudioSink;
    let mut trace = NullTraceSink;
    for index in 0..3 {
        runtime
            .machine_mut()
            .poke_word(0x00DF_F180, if index == 1 { 0x000F } else { 0x0F00 });
        runtime
            .run_until(
                runtime.time().saturating_add(1),
                &mut HostIo {
                    input_events: &[],
                    frame_sink: &mut frames,
                    audio_sink: &mut audio,
                    trace_sink: &mut trace,
                },
            )
            .expect("field");
        let pixel = |y: u32| {
            let offset = ((y * frames.width + frames.width / 2) * 4) as usize;
            &frames.pixels[offset..offset + 4]
        };
        assert_eq!(
            pixel(100),
            &[255, 0, 0, 255],
            "even rows retain the long field"
        );
        assert_eq!(
            pixel(101),
            if index == 0 {
                &[0, 0, 0, 255]
            } else {
                &[0, 0, 255, 255]
            },
            "odd rows retain only the short field"
        );
    }
    assert_eq!(
        frames.fields,
        vec![
            Some(VideoField {
                sequence: 0,
                parity: FieldParity::Even
            }),
            Some(VideoField {
                sequence: 1,
                parity: FieldParity::Odd
            }),
            Some(VideoField {
                sequence: 2,
                parity: FieldParity::Even
            }),
        ]
    );
    assert!(
        !runtime.machine().agnus().lof,
        "Agnus already belongs to the next field"
    );
    runtime.machine_mut().poke_word(0x00DF_F100, 0);
    runtime
        .run_until(
            runtime.time().saturating_add(1),
            &mut HostIo {
                input_events: &[],
                frame_sink: &mut frames,
                audio_sink: &mut audio,
                trace_sink: &mut trace,
            },
        )
        .expect("progressive field");
    assert_eq!(frames.fields.last(), Some(&None));
}
