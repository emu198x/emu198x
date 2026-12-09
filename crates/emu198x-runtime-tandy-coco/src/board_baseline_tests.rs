//! The CoCo's own saves, and every native frame/audio sample that continues from them.
//!
//! The frames and audio are the bytes captured before the CoCo left the Dragon's
//! runtime; only the saved state is in the CoCo's own format.
use super::*;
use emu198x_shell::{AudioPacket, AudioSink, CapturedFrame, FramePacket, FrameSink, NullTraceSink};
use std::path::{Path, PathBuf};
#[derive(Default)]
struct Frames(Vec<CapturedFrame>);
impl FrameSink for Frames {
    fn push_frame(&mut self, p: FramePacket<'_>) -> Result<(), MachineError> {
        self.0.push(CapturedFrame::from_packet(p));
        Ok(())
    }
}
#[derive(Default)]
struct Audio(Vec<u8>);
impl AudioSink for Audio {
    fn push_audio(&mut self, p: AudioPacket<'_>) -> Result<(), MachineError> {
        for s in p.samples {
            self.0.extend(s.to_bits().to_le_bytes());
        }
        Ok(())
    }
}
type Output = (Vec<u8>, Vec<u8>, Vec<u8>);
fn continued(r: &mut CocoRuntime) -> Output {
    let mut frames = Frames::default();
    let mut audio = Audio::default();
    let mut trace = NullTraceSink;
    for _ in 0..3 {
        let result = r
            .run_frame(&mut HostIo {
                input_events: &[],
                frame_sink: &mut frames,
                audio_sink: &mut audio,
                trace_sink: &mut trace,
            })
            .expect("native frame");
        assert_eq!(result.stop_reason, StopReason::ReachedTarget);
    }
    assert_eq!(frames.0.len(), 3);
    assert!(!audio.0.is_empty());
    (
        saved(r),
        postcard::to_allocvec(&frames.0).expect("complete frames"),
        audio.0,
    )
}
fn prepared(model: Model) -> CocoRuntime {
    let rom = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../test-data/tandy-coco/boards-v1/control.rom"),
    )
    .expect("own firmware");
    let mut r = CocoRuntime::new(model, &rom).expect("own ROM");
    let tape = format198x_dragon_data_dragon_cas::encode_cas(&[
        format198x_dragon_data_dragon_cas::CasBlock::new(1, vec![0x55, 0xAA, 0x33], 128),
        format198x_dragon_data_dragon_cas::CasBlock::new(0xFF, Vec::new(), 128),
    ])
    .expect("own tape");
    let disk = format198x_dragon_data_dragon_disk::DragonDiskImage::from_parts(
        2,
        1,
        18,
        256,
        (0..2 * 18 * 256)
            .map(|a| (a % 251) as u8)
            .collect::<Vec<_>>(),
    )
    .expect("own disk")
    .to_vdk_bytes();
    let mut media = MediaSet::new();
    media.push(emu198x_shell::MediaImage::new(
        "tape-1",
        MediaKind::Tape,
        &tape,
    ));
    media.push(emu198x_shell::MediaImage::new(
        "drive-1",
        MediaKind::Disk,
        &disk,
    ));
    r.load_media(&media).expect("mounted own media");
    r.apply_input_event(&InputEvent::Axis {
        port: 1,
        name: "x".into(),
        value: 12345,
    })
    .expect("axis");
    r.apply_input_event(&InputEvent::Button {
        port: 1,
        name: "fire".into(),
        pressed: true,
    })
    .expect("fire");
    // The guest configures the PIA and drives the DAC; no direct I/O poke.
    let mut code = vec![0x1A, 0x50, 0x10, 0xCE, 0x70, 0]; // ORCC #$50; LDS #$7000
    for (addr, value) in [
        (0xFF21_u16, 0_u8),
        (0xFF20, 0xFC),
        (0xFF21, 0x3C),
        (0xFF23, 0),
        (0xFF22, 0xFF),
        (0xFF23, 0x3C),
        (0xFF22, 0xFC),
        (0xFF03, 0),
        (0xFF02, 0xFF),
        (0xFF03, 4),
        (0xFF02, 0xFD),
    ] {
        code.extend([0x86, value, 0xB7, (addr >> 8) as u8, addr as u8]);
    }
    code.extend([
        0x86, 0xFC, 0xB7, 0xFF, 0x20, 0x12, 0x86, 0, 0xB7, 0xFF, 0x20, 0x20, 0xF3,
    ]);
    r.machine
        .load_binary_program(0x2000, &code, 0x2000, true)
        .expect("own guest");
    for a in 0..6144_u16 {
        r.machine.poke(a, if a & 1 == 0 { 0x55 } else { 0xAA });
    }
    let mut keyboard = emu198x_common_tandy_coco::CocoKeyboard::new();
    keyboard
        .press(emu198x_common_tandy_coco::MatrixKey::new(1, 2))
        .expect("press");
    r.machine.set_keyboard(keyboard);
    let _ = continued(&mut r);
    for _ in 0..37 {
        r.machine.step_cycle();
    }
    let mut previous = Vec::new();
    r.machine.drain_audio_samples(&mut previous);
    r.audio_buffer.clear();
    r
}
fn saved(runtime: &CocoRuntime) -> Vec<u8> {
    runtime.snapshot().expect("snapshot")
}

fn exercise(root: &Path, capture: bool) {
    for model in Model::ALL {
        let id = model.variant_id();
        let mut r = prepared(model);
        let initial = saved(&r);
        let (after, frames, audio) = continued(&mut r);
        for (suffix, value) in ["state", "after.state", "frames", "audio"]
            .into_iter()
            .zip([initial.clone(), after, frames, audio])
        {
            let file = root.join(format!("{id}.{suffix}"));
            if capture {
                std::fs::write(file, value).expect("capture");
            } else {
                assert!(
                    value == std::fs::read(file).expect("original file"),
                    "original {id}.{suffix}"
                );
            }
        }
        let mut restored = CocoRuntime::blank(model);
        restored
            .restore(&initial)
            .expect("restore recaptured state");
        assert!(saved(&restored) == initial, "same saved state");
        let (after, frames, audio) = continued(&mut restored);
        for (suffix, value) in ["after.state", "frames", "audio"]
            .into_iter()
            .zip([after, frames, audio])
        {
            let expected =
                std::fs::read(root.join(format!("{id}.{suffix}"))).expect("original output");
            assert!(
                value == expected,
                "{id}.{suffix} differs at {:?}",
                value.iter().zip(&expected).position(|(a, b)| a != b)
            );
        }
    }
}
#[test]
#[ignore = "DIAGNOSTIC: writes the board states to EMU198X_TANDY_COCO_BOARD_CAPTURE; replay runs normally"]
fn capture_board_states() {
    let root = PathBuf::from(
        std::env::var_os("EMU198X_TANDY_COCO_BOARD_CAPTURE").expect("explicit output directory"),
    );
    std::fs::create_dir(&root).expect("new capture directory");
    exercise(&root, true);
}
#[test]
fn boards_continue_identically() {
    exercise(&fixtures(), false);
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-data/tandy-coco/boards-v1")
}

fn original(id: &str) -> Vec<u8> {
    std::fs::read(fixtures().join(format!("{id}.state"))).expect("recaptured save")
}

/// The saved body, after the `TCOCO` marker.
fn body(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(SNAPSHOT_MAGIC).expect("marked save")
}

/// A forged envelope, marked as the CoCo's own.
fn forged_save(envelope: &CocoRuntimeSnapshotV1) -> Vec<u8> {
    let mut bytes = SNAPSHOT_MAGIC.to_vec();
    bytes.extend(postcard::to_allocvec(envelope).expect("forged envelope"));
    bytes
}
#[test]
fn wrong_profile_embedded_board_and_video_reject_atomically() {
    for target in Model::ALL {
        let initial = original(target.variant_id());
        let mut r = CocoRuntime::blank(target);
        r.restore(&initial).expect("occupied receiver");
        let occupied = r.snapshot().expect("occupied receiver snapshot");
        for source in Model::ALL.into_iter().filter(|&m| m != target) {
            let bytes = original(source.variant_id());
            assert!(r.restore(&bytes).is_err());
            assert_eq!(r.snapshot().expect("unchanged"), occupied);
            let mut forged: CocoRuntimeSnapshotV1 =
                postcard::from_bytes(body(&bytes)).expect("owning envelope");
            forged.profile_id = profile_for(target).profile_id.as_str().to_owned();
            assert!(r.restore(&forged_save(&forged)).is_err());
            assert_eq!(r.snapshot().expect("unchanged"), occupied);
            forged.model = target;
            assert!(r.restore(&forged_save(&forged)).is_err());
            assert_eq!(r.snapshot().expect("unchanged"), occupied);
        }
        let mut wrong_video: CocoRuntimeSnapshotV1 =
            postcard::from_bytes(body(&initial)).expect("owning envelope");
        wrong_video.machine = wrong_video
            .machine
            .with_video_standard(emu198x_common_tandy_coco::VideoStandard::Pal);
        assert!(r.restore(&forged_save(&wrong_video)).is_err());
        assert_eq!(r.snapshot().expect("unchanged"), occupied);
    }
}

const DRAGON_EMULATOR_MESSAGE: &str = "this save was written by the Dragon's emulator \
(emu198x-dragon) before the Tandy CoCo had its own save format, and cannot be loaded";

#[test]
fn a_save_written_by_the_dragon_emulator_is_refused_and_changes_nothing() {
    let old =
        std::fs::read(fixtures().join("written-by-emu198x-dragon/coco2.state")).expect("old save");
    assert!(!old.starts_with(SNAPSHOT_MAGIC));
    let mut r = CocoRuntime::blank(Model::Coco2Ntsc);
    r.restore(&original("coco2")).expect("occupied receiver");
    let occupied = r.snapshot().expect("occupied receiver snapshot");
    let err = r.restore(&old).expect_err("the Dragon emulator's save");
    assert!(matches!(
        err,
        MachineError::InvalidSnapshot { ref reason } if reason == DRAGON_EMULATOR_MESSAGE
    ));
    assert_eq!(r.snapshot().expect("unchanged"), occupied);
}

#[test]
fn a_dragon_board_save_is_refused_and_changes_nothing() {
    let dragon = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../test-data/dragon/board-split-v2/dragon32.state"),
    )
    .expect("Dragon save");
    let mut r = CocoRuntime::blank(Model::Coco2Ntsc);
    r.restore(&original("coco2")).expect("occupied receiver");
    let occupied = r.snapshot().expect("occupied receiver snapshot");
    let err = r.restore(&dragon).expect_err("a Dragon save");
    assert!(matches!(err, MachineError::InvalidSnapshot { .. }));
    assert_eq!(r.snapshot().expect("unchanged"), occupied);
}

#[test]
fn a_marked_save_of_another_version_is_refused_and_changes_nothing() {
    let mut r = CocoRuntime::blank(Model::Coco2Ntsc);
    r.restore(&original("coco2")).expect("occupied receiver");
    let occupied = r.snapshot().expect("occupied receiver snapshot");
    let mut bytes = original("coco2");
    // The version is a one-byte varint straight after the marker.
    assert_eq!(bytes[SNAPSHOT_MAGIC.len()], 1);
    for version in [0_u8, 2, 3, 9] {
        bytes[SNAPSHOT_MAGIC.len()] = version;
        let err = r.restore(&bytes).expect_err("another version");
        assert!(matches!(
            err,
            MachineError::InvalidSnapshot { ref reason }
                if *reason == format!("unsupported snapshot version {version}")
        ));
        assert_eq!(r.snapshot().expect("unchanged"), occupied);
    }
}

#[test]
fn a_save_starts_with_the_tcoco_marker_and_version_one() {
    for model in Model::ALL {
        let bytes = original(model.variant_id());
        assert_eq!(&bytes[..6], b"TCOCO\x01");
        assert_eq!(&bytes[..6], &saved(&CocoRuntime::blank(model))[..6]);
    }
}
