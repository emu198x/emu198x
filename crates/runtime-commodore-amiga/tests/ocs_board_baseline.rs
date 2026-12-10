//! Immutable original v67 continuations before the RTC correction and OCS split.
mod legacy_v67;
mod refrozen;
use legacy_v67::Originals;
use std::path::{Path, PathBuf};

use emu198x_shell::{
    AudioPacket, AudioSink, HostIo, InputEvent, LatestFrameCapture, MachineCore, MachineError,
    MediaImage, MediaKind, MediaSet, NullAudioSink, NullFrameSink, NullTraceSink, StopReason,
};
use runtime_commodore_amiga::{AmigaLiveAccess, AmigaRuntimeKind, Model};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

fn standard_firmware(active: bool, interlace: bool) -> Vec<u8> {
    let mut rom = vec![0; 512 * 1024];
    rom[..4].copy_from_slice(&0x0003_F000u32.to_be_bytes());
    rom[4..8].copy_from_slice(&0x00F8_0008u32.to_be_bytes());
    if !active {
        rom[8..10].copy_from_slice(&[0x60, 0xFE]);
        return rom;
    }
    let mut code = Vec::new();
    fn immediate(code: &mut Vec<u8>, opcode: u16, value: u16, address: u32) {
        code.extend(opcode.to_be_bytes());
        code.extend(value.to_be_bytes());
        code.extend(address.to_be_bytes());
    }
    // MOVE.B #imm,abs.l: enable CIA-A OVL/LED outputs, then remove overlay.
    immediate(&mut code, 0x13FC, 3, 0x00BF_E201);
    immediate(&mut code, 0x13FC, 2, 0x00BF_E001);
    for (address, value) in [
        (0x00DA_8000, 0x00A5),
        (0x00DA_B000, 0x123F),
        (0x0000_1000, 0x7F80),
        (0x0000_1002, 0x4080),
        (0x00DF_F180, 0x0F00), // COLOR00
        (0x00DF_F100, if interlace { 4 } else { 0 }),
        (0x00DF_F0A0, 0),
        (0x00DF_F0A2, 0x1000),
        (0x00DF_F0A4, 2),
        (0x00DF_F0A6, 200),
        (0x00DF_F0A8, 64),
        (0x00DF_F096, 0x8201), // DMAEN | AUD0EN, set
    ] {
        immediate(&mut code, 0x33FC, value, address);
    }
    let loop_start = code.len();
    code.extend(0x5279u16.to_be_bytes()); // ADDQ.W #1,$1200
    code.extend(0x1200u32.to_be_bytes());
    for (opcode, source, destination) in [
        (0x33F9u16, 0x00DF_F00Cu32, 0x1202u32), // MOVE.W JOY1DAT,$1202
        (0x13F9, 0x00BF_E001, 0x1204),          // MOVE.B CIA-A PRA,$1204
    ] {
        code.extend(opcode.to_be_bytes());
        code.extend(source.to_be_bytes());
        code.extend(destination.to_be_bytes());
    }
    let displacement = i8::try_from(loop_start as isize - (code.len() + 2) as isize)
        .expect("short owned firmware loop");
    code.extend([0x60, displacement as u8]);
    rom[8..8 + code.len()].copy_from_slice(&code);
    rom
}

/// Owned bootstrap executes all WOM/RAM writes and the lock transition.
fn firmware(model: Model, active: bool, interlace: bool, boot_visible: bool) -> Vec<u8> {
    let standard = standard_firmware(active, interlace);
    if !model.is_a1000() {
        return standard;
    }
    if boot_visible {
        return standard[..64 * 1024].to_vec();
    }
    let mut wom = standard[..8 + if active { 140 } else { 2 }].to_vec();
    // Copy enough zero tail to include the complete owned active program.
    if active {
        wom = standard[..512].to_vec();
    }
    wom[4..8].copy_from_slice(&0x00FC_0008u32.to_be_bytes());
    let mut boot = vec![0; 64 * 1024];
    boot[..8].copy_from_slice(&standard[..8]);
    let mut code = Vec::new();
    fn word(code: &mut Vec<u8>, value: u16, address: u32) {
        code.extend(0x33FCu16.to_be_bytes());
        code.extend(value.to_be_bytes());
        code.extend(address.to_be_bytes());
    }
    // CIA-A DDRA/PRA: make low RAM available for the lock trampoline.
    for (value, address) in [(3u16, 0x00BF_E201u32), (2, 0x00BF_E001)] {
        code.extend(0x13FCu16.to_be_bytes());
        code.extend(value.to_be_bytes());
        code.extend(address.to_be_bytes());
    }
    for (index, bytes) in wom.as_chunks::<2>().0.iter().enumerate() {
        word(
            &mut code,
            u16::from_be_bytes(*bytes),
            0x00FC_0000 + index as u32 * 2,
        );
    }
    // Execute the lock write from RAM so subsequent prefetch cannot consume
    // a different instruction when the bootstrap ROM disappears.
    let trampoline = [0x33FCu16, 0, 0x00F8, 0, 0x4EF9, 0x00FC, 8];
    for (index, value) in trampoline.into_iter().enumerate() {
        word(&mut code, value, 0x4000 + index as u32 * 2);
    }
    code.extend(0x4EF9u16.to_be_bytes());
    code.extend(0x4000u32.to_be_bytes());
    boot[8..8 + code.len()].copy_from_slice(&code);
    boot
}

fn controls(pressed: bool) -> Vec<InputEvent> {
    vec![
        InputEvent::Key {
            name: "a".into(),
            pressed,
        },
        InputEvent::PointerButton {
            device: "mouse-1".into(),
            button: "left".into(),
            pressed,
        },
        InputEvent::Button {
            port: 2,
            name: "right".into(),
            pressed,
        },
        InputEvent::Button {
            port: 2,
            name: "fire".into(),
            pressed,
        },
    ]
}

#[derive(Default, Serialize, Deserialize)]
struct Audio(Vec<(u64, u32, u8, Vec<u32>)>);
impl AudioSink for Audio {
    fn push_audio(&mut self, packet: AudioPacket<'_>) -> Result<(), MachineError> {
        self.0.push((
            packet.timestamp.get(),
            packet.sample_rate,
            packet.channels,
            packet.samples.iter().map(|v| v.to_bits()).collect(),
        ));
        Ok(())
    }
}
#[derive(Serialize, Deserialize)]
struct Field {
    elapsed: u64,
    complete_frame_sha256: [u8; 32],
    audio: Audio,
}
fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}
fn field(runtime: &mut AmigaRuntimeKind, events: &[InputEvent], active: bool) -> Field {
    let before = runtime.time().get();
    let mut video = LatestFrameCapture::default();
    let mut audio = Audio::default();
    let result = runtime
        .run_frame(&mut HostIo {
            input_events: events,
            frame_sink: &mut video,
            audio_sink: &mut audio,
            trace_sink: &mut NullTraceSink,
        })
        .expect("native field");
    assert_eq!(result.stop_reason, StopReason::ReachedTarget);
    assert_eq!(video.frames_seen(), 1);
    let frame = video.frame().expect("one completed picture");
    let has_colour = frame
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .any(|p| p[..3].iter().any(|v| *v != 0));
    let has_sound = audio
        .0
        .iter()
        .flat_map(|p| &p.3)
        .any(|v| f32::from_bits(*v).abs() > 0.00001);
    assert_eq!(has_colour, active, "guest picture against inactive control");
    assert_eq!(has_sound, active, "guest sound against inactive control");
    Field {
        elapsed: runtime.time().get() - before,
        complete_frame_sha256: digest(&postcard::to_allocvec(frame).expect("complete frame")),
        audio,
    }
}
fn specimen(
    model: Model,
    interlace: bool,
    debug_cut: bool,
    boot_visible: bool,
) -> AmigaRuntimeKind {
    let mut runtime = AmigaRuntimeKind::new(model, firmware(model, true, interlace, boot_visible))
        .expect("original OCS-shaped profile");
    let disk = vec![0x35; 901_120];
    let mut media = MediaSet::new();
    media.push(MediaImage::new("floppy-0", MediaKind::Disk, &disk));
    runtime.load_media(&media).expect("synthetic ADF");
    field(&mut runtime, &[], true);
    field(&mut runtime, &[], true);
    field(&mut runtime, &controls(true), true);
    let target = runtime.time().saturating_add(137);
    runtime
        .run_until(
            target,
            &mut HostIo {
                input_events: &[],
                frame_sink: &mut NullFrameSink,
                audio_sink: &mut NullAudioSink,
                trace_sink: &mut NullTraceSink,
            },
        )
        .expect("original short time request");
    if debug_cut {
        for _ in 0..2000 {
            runtime
                .debug_target_mut()
                .expect("live debugger")
                .step_instruction();
            if runtime.scheduler_diagnostic_snapshot().cck_phase == 1 {
                break;
            }
        }
        assert_eq!(
            runtime.scheduler_diagnostic_snapshot().cck_phase,
            1,
            "actual half-CCK cut"
        );
        assert_eq!(
            runtime.time().get(),
            runtime.tick_count(),
            "debugger accounts machine ticks"
        );
    } else {
        assert_eq!(
            runtime.scheduler_diagnostic_snapshot().cck_phase,
            0,
            "original request stopped at a CCK boundary"
        );
    }
    if model.is_a1000() {
        let rom = runtime
            .memory_diagnostic_snapshot()
            .rom
            .a1000
            .expect("A1000 fitting");
        assert_eq!(rom.boot_rom_visible, boot_visible, "owned guest boot phase");
        assert_eq!(rom.wom_locked, !boot_visible, "owned guest lock transition");
    }
    assert!(!runtime.overlay(), "guest removed overlay");
    assert_ne!(runtime.read_word(0x1200), 0, "guest counter advanced");
    assert_ne!(runtime.read_word(0x1202), 0, "guest sampled held joystick");
    assert_eq!(runtime.read_word(0x00BF_E001) & 0x40, 0, "held mouse");
    runtime
}
fn continuation(runtime: &mut AmigaRuntimeKind) -> Vec<u8> {
    let fields = vec![
        field(runtime, &[], true),
        field(runtime, &controls(false), true),
        field(runtime, &[], true),
    ];
    assert_eq!(runtime.read_word(0x1202), 0, "guest saw released joystick");
    assert_ne!(runtime.read_word(0x00BF_E001) & 0x40, 0, "released mouse");
    postcard::to_allocvec(&(fields, digest(&runtime.snapshot().expect("final v67 save"))))
        .expect("native observations")
}
fn diagnose(name: &str, actual: &[u8], expected: &[u8]) {
    let (a, final_a): (Vec<Field>, [u8; 32]) =
        postcard::from_bytes(actual).expect("actual observations");
    let (e, final_e): (Vec<Field>, [u8; 32]) =
        postcard::from_bytes(expected).expect("original observations");
    assert_eq!(a.len(), e.len());
    for (index, (a, e)) in a.iter().zip(&e).enumerate() {
        let mut differences = 0;
        let mut max_ulp = 0;
        let mut max_error = 0.0_f32;
        for (a, e) in a.audio.0.iter().zip(&e.audio.0) {
            for (a, e) in a.3.iter().zip(&e.3) {
                differences += usize::from(a != e);
                max_ulp = max_ulp.max(a.abs_diff(*e));
                max_error = max_error.max((f32::from_bits(*a) - f32::from_bits(*e)).abs());
            }
        }
        eprintln!(
            "{name}: field {index}: clocks {}/{}, frame exact={}, audio packets {}/{}, differing samples={differences}, max bit-distance={max_ulp}, max absolute error={max_error:e}",
            a.elapsed,
            e.elapsed,
            a.complete_frame_sha256 == e.complete_frame_sha256,
            a.audio.0.len(),
            e.audio.0.len()
        );
    }
    eprintln!("{name}: complete final save exact={}", final_a == final_e);
}

/// Profiles whose guest CPU reaches the motherboard through the GVP A530.
///
/// The probe loop reads JOY1DAT on every pass. Since custom-register cycles
/// wait for chip-bus DMA (`decisions/amiga-chip-bus-register-wait.md`),
/// the 40 MHz guest makes less progress per field than the frozen v67
/// capture recorded. Its video and audio do not depend on that progress.
fn cpu_progress_may_differ(model: Model) -> bool {
    matches!(model, Model::A500OcsPalGvpA530 | Model::A500OcsNtscGvpA530)
}

/// Every packet matches the original except the first field's elapsed
/// clocks, which end at the CPU boundary the slower guest reaches.
fn assert_only_first_field_tick_differs(name: &str, live: &[Field], original: &[Field]) {
    assert_eq!(live.len(), original.len(), "{name}: field count");
    for (index, (live, original)) in live.iter().zip(original).enumerate() {
        assert!(
            live.complete_frame_sha256 == original.complete_frame_sha256,
            "{name}: field {index} picture"
        );
        let live_audio = postcard::to_allocvec(&live.audio).expect("fresh audio");
        let original_audio = postcard::to_allocvec(&original.audio).expect("original audio");
        assert!(
            live_audio == original_audio,
            "{name}: field {index} audio packets"
        );
        if index > 0 {
            assert_eq!(
                live.elapsed, original.elapsed,
                "{name}: field {index} clocks"
            );
        }
    }
}

fn models() -> [Model; 12] {
    [
        Model::A1000OcsPal,
        Model::A1000OcsNtsc,
        Model::A500OcsPal,
        Model::A500OcsNtsc,
        Model::A500OcsPalA501,
        Model::A500OcsNtscA501,
        Model::A500OcsPalMaxed,
        Model::A500OcsNtscMaxed,
        Model::A2000OcsPal,
        Model::A2000OcsNtsc,
        Model::A500OcsPalGvpA530,
        Model::A500OcsNtscGvpA530,
    ]
}
#[test]
fn original_v67_native_and_boot_phase_continuations_remain_exact() {
    let root = std::env::var_os("EMU198X_OCS_FIXTURE_ROOT").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-data/commodore-amiga/ocs-v67"),
        PathBuf::from,
    );
    let mut originals = Originals::open(&root);
    for (kind, model, boot_visible) in [
        ("kickstart", Model::A500OcsPal, false),
        ("bootstrap", Model::A1000OcsPal, true),
        ("handoff", Model::A1000OcsPal, false),
    ] {
        for (name, active, interlace) in [
            ("active-progressive", true, false),
            ("active-interlaced", true, true),
            ("inactive", false, false),
        ] {
            let bytes = firmware(model, active, interlace, boot_visible);
            assert!(
                originals.read(&format!("{kind}-{name}.rom")) == bytes,
                "{kind}-{name}: owned firmware bytes"
            );
        }
    }
    let mut cases = 0;
    let mut refrozen = refrozen::Refrozen::open("ocs-v67");
    for model in models() {
        let phases: &[bool] = if model.is_a1000() {
            &[true, false]
        } else {
            &[false]
        };
        for &boot_visible in phases {
            for interlace in [false, true] {
                for debug_cut in [false, true] {
                    let name = format!(
                        "{}-{}-{}{}",
                        model.model_id(),
                        if model.is_a1000() {
                            if boot_visible {
                                "bootstrap"
                            } else {
                                "wom-locked"
                            }
                        } else {
                            "kickstart"
                        },
                        if interlace {
                            "interlaced"
                        } else {
                            "progressive"
                        },
                        if debug_cut { "-debug-cut" } else { "" }
                    );
                    let mut live = specimen(model, interlace, debug_cut, boot_visible);
                    let original = originals.read(&format!("{name}.state"));
                    assert_eq!(original.first(), Some(&67));
                    let original_output = originals.read(&format!("{name}.output"));
                    let final_state = originals.read(&format!("{name}.final-state"));
                    // Cold construction seeds the RTC once from host time. Its
                    // native guest output must agree; exact persisted history
                    // is checked independently on the restored path below.
                    let live_output = continuation(&mut live);
                    let (live_fields, _): (Vec<Field>, [u8; 32]) =
                        postcard::from_bytes(&live_output).expect("fresh guest packets");
                    let mut restored = AmigaRuntimeKind::new(
                        model,
                        firmware(model, true, interlace, boot_visible),
                    )
                    .expect("selected profile");
                    restored.restore(&original).expect("original v67 restore");
                    let rtc_added = matches!(model, Model::A2000OcsPal | Model::A2000OcsNtsc);
                    legacy_v67::assert_migrated_save(
                        &original,
                        &restored.snapshot().expect("reencoded v68"),
                        rtc_added,
                    );
                    assert_eq!(
                        restored.scheduler_diagnostic_snapshot().cck_phase,
                        u8::from(debug_cut)
                    );
                    let actual = continuation(&mut restored);
                    let (original_fields, original_final_hash): (Vec<Field>, [u8; 32]) =
                        postcard::from_bytes(&original_output).expect("original packets");
                    assert_eq!(digest(&final_state), original_final_hash);
                    let current_final = restored.snapshot().expect("complete resumed save");
                    let jump_taken_final = restored
                        .snapshot_with_copper_jump_taken()
                        .expect("resumed save with the Copper jump taken");
                    let (actual_fields, actual_hash): (Vec<Field>, [u8; 32]) =
                        postcard::from_bytes(&actual).expect("current packets");
                    assert_eq!(digest(&current_final), actual_hash);
                    let actual_fields_bytes =
                        postcard::to_allocvec(&actual_fields).expect("current fields");

                    // Restored path: the original rule, or a re-frozen output.
                    let expected = refrozen.expected(
                        &name,
                        &original_output,
                        &actual,
                        |expected, refrozen| {
                            let (expected_fields, expected_hash): (Vec<Field>, [u8; 32]) =
                                postcard::from_bytes(expected).expect("expected packets");
                            actual_fields_bytes
                                == postcard::to_allocvec(&expected_fields).expect("expected")
                                && if refrozen {
                                    refrozen::matches_final_save(
                                        &current_final,
                                        &jump_taken_final,
                                        actual_hash,
                                        expected_hash,
                                    )
                                } else {
                                    cpu_progress_may_differ(model)
                                        || refrozen::passes(|| {
                                            legacy_v67::assert_migrated_save(
                                                &final_state,
                                                &current_final,
                                                rtc_added,
                                            );
                                        })
                                }
                        },
                    );
                    let (expected_fields, expected_final_hash): (Vec<Field>, [u8; 32]) =
                        postcard::from_bytes(&expected).expect("expected packets");
                    let expected_fields_bytes =
                        postcard::to_allocvec(&expected_fields).expect("expected fields");
                    if refrozen.is_refrozen(&name) {
                        // A re-freeze that moves the guest's progress has its
                        // own final save, compared whole.
                        assert_eq!(current_final.first(), Some(&72), "{name}: v72 final save");
                        assert!(
                            refrozen::matches_final_save(
                                &current_final,
                                &jump_taken_final,
                                actual_hash,
                                expected_final_hash
                            ),
                            "{name}: final save"
                        );
                    } else if cpu_progress_may_differ(model) {
                        // Guest CPU state (registers, counters, bridge phase)
                        // legitimately differs; the envelope must still be v72.
                        assert_eq!(current_final.first(), Some(&72), "{name}: v72 final save");
                    } else {
                        legacy_v67::assert_migrated_save(&final_state, &current_final, rtc_added);
                    }
                    if actual_fields_bytes != expected_fields_bytes {
                        diagnose(&name, &actual, &expected);
                    }
                    assert!(
                        actual_fields_bytes == expected_fields_bytes,
                        "{name}: every expected video/audio/clock packet"
                    );

                    // Fresh path: its specimen fields ran on this engine too,
                    // so a changed case has its own re-frozen output. Its
                    // final save carries a host-seeded clock and is not kept.
                    let fresh_key = format!("{name}.fresh");
                    let live_comparable =
                        postcard::to_allocvec(&(&live_fields, [0u8; 32])).expect("fresh fields");
                    let original_comparable = postcard::to_allocvec(&(&original_fields, [0u8; 32]))
                        .expect("original fields");
                    let fresh_expected = refrozen.expected(
                        &fresh_key,
                        &original_comparable,
                        &live_comparable,
                        |expected, refrozen| {
                            refrozen::passes(|| {
                                if cpu_progress_may_differ(model) && !refrozen {
                                    let (expected_fields, _): (Vec<Field>, [u8; 32]) =
                                        postcard::from_bytes(expected).expect("expected fresh");
                                    assert_only_first_field_tick_differs(
                                        &name,
                                        &live_fields,
                                        &expected_fields,
                                    );
                                } else {
                                    assert!(live_comparable == expected);
                                }
                            })
                        },
                    );
                    let (fresh_expected_fields, _): (Vec<Field>, [u8; 32]) =
                        postcard::from_bytes(&fresh_expected).expect("expected fresh packets");
                    let live_fields_bytes =
                        postcard::to_allocvec(&live_fields).expect("fresh fields");
                    let fresh_expected_bytes = postcard::to_allocvec(&fresh_expected_fields)
                        .expect("expected fresh fields");
                    if live_fields_bytes != fresh_expected_bytes {
                        eprintln!(
                            "{name}: fresh clocks {:?}; expected clocks {:?}",
                            live_fields
                                .iter()
                                .map(|field| field.elapsed)
                                .collect::<Vec<_>>(),
                            fresh_expected_fields
                                .iter()
                                .map(|field| field.elapsed)
                                .collect::<Vec<_>>()
                        );
                    }
                    if cpu_progress_may_differ(model) && !refrozen.is_refrozen(&fresh_key) {
                        assert_only_first_field_tick_differs(
                            &name,
                            &live_fields,
                            &fresh_expected_fields,
                        );
                    } else {
                        assert!(
                            live_fields_bytes == fresh_expected_bytes,
                            "{name}: every independently constructed video/audio/clock packet"
                        );
                    }
                    cases += 1;
                    eprintln!("original case {cases}: {name} exact");
                }
            }
            let mut inactive =
                AmigaRuntimeKind::new(model, firmware(model, false, false, boot_visible))
                    .expect("inactive control");
            field(&mut inactive, &[], false);
        }
    }
    assert_eq!(
        cases, 56,
        "twelve profiles, both A1000 boot phases, video modes and cuts"
    );
    refrozen.finish(|_| true);
}

#[test]
fn direct_owner_firmware_is_byte_identical_to_original_capture() {
    let root =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../test-data/commodore-amiga/ocs-v67");
    let mut originals = Originals::open(&root);
    for phase in ["bootstrap", "handoff", "kickstart"] {
        for kind in ["active-progressive", "active-interlaced", "inactive"] {
            let name = format!("{phase}-{kind}.rom");
            let direct =
                std::fs::read(root.join("firmware").join(&name)).expect("direct owner firmware");
            assert!(
                direct == originals.read(&name),
                "{name}: immutable guest bytes"
            );
        }
    }
}
