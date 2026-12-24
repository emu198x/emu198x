//! Complete original v1 states and first native continuations before extraction.
use crate::{AtariStRuntime, Model, Monitor};
use emu198x_shell::{
    AudioCapture, CapturedFrame, HostIo, LatestFrameCapture, MachineCore, MachineTime,
    NullTraceSink, ResetKind, StopReason,
};
use std::path::{Path, PathBuf};
#[path = "../tests/common/mod.rs"]
mod common;
fn frame(r: &mut AtariStRuntime) -> (CapturedFrame, Vec<u32>) {
    let mut pictures = LatestFrameCapture::default();
    let mut sound = AudioCapture::default();
    let result = r
        .run_frame(&mut HostIo {
            input_events: &[],
            frame_sink: &mut pictures,
            audio_sink: &mut sound,
            trace_sink: &mut NullTraceSink,
        })
        .expect("native frame");
    assert_eq!(result.stop_reason, StopReason::ReachedTarget);
    assert_eq!(pictures.frames_seen(), 1);
    (
        pictures.frame().expect("frame").clone(),
        sound
            .audio()
            .expect("sound")
            .samples
            .iter()
            .map(|x| x.to_bits())
            .collect(),
    )
}
fn specimen(model: Model, monitor: Monitor) -> AtariStRuntime {
    let mut r = AtariStRuntime::new(model, common::tos()).expect("project TOS");
    r.set_monitor(monitor);
    let m = r.machine_mut().expect("machine");
    m.set_memory_config(m.glue().matching_config());
    m.write_glue(
        0x20a,
        if model.standard() == common_atari_st::VideoStandard::Pal {
            2
        } else {
            0
        },
    );
    m.write_glue(0x201, 2);
    m.write_glue(0x203, 0);
    m.set_resolution(if monitor == Monitor::Mono { 2 } else { 0 });
    for i in 0..16 {
        m.write_palette(i, if i == 0 { 0 } else { 0x777 });
    }
    for addr in 0x20000..0x28000 {
        m.poke(addr, if addr & 1 == 0 { 0x5a } else { 0xa5 });
    }
    for _ in 0..3 {
        frame(&mut r);
    }
    let m = r.machine_mut().expect("machine");
    for (reg, val) in [(0, 40), (1, 0), (7, 0x3e), (8, 15)] {
        m.select_psg_register(reg);
        m.write_psg_data(val);
    }
    m.key(0x1e, true);
    m.mouse_move(13, -7);
    m.mouse_buttons(true, false);
    m.joystick(
        1,
        common_atari_st::Stick(common_atari_st::Stick::RIGHT | common_atari_st::Stick::FIRE),
    );
    let disk = common_atari_st::disk_from_st(&vec![0xa5; 80 * 9 * 512]).expect("disk");
    m.insert_disk(0, disk.clone());
    m.insert_disk(1, disk.write_protected(true));
    for _ in 0..137 {
        m.tick();
    }
    m.take_audio();
    let now = m.cycles();
    r.set_time(MachineTime::new(now));
    r
}
fn continuation(r: &mut AtariStRuntime) -> Vec<u8> {
    let mut fields = Vec::new();
    for _ in 0..3 {
        let before = r.time().get();
        let (picture, sound) = frame(r);
        assert!(
            picture
                .pixels
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| p.as_slice() != &picture.pixels[..4]),
            "active video"
        );
        assert!(
            sound.iter().any(|x| f32::from_bits(*x).abs() > 0.0001),
            "active sound"
        );
        fields.push((r.time().get() - before, picture, sound));
    }
    postcard::to_allocvec(&(fields, r.snapshot().expect("final state"))).expect("continuation")
}
/// One field: elapsed clocks, the complete frame and the audio sample bits.
type Field = (u64, CapturedFrame, Vec<u32>);

/// A save in the version-1 layout, without the 68000's prefetch latch.
fn in_v1_layout(save: impl FnOnce() -> Vec<u8>) -> Vec<u8> {
    let mut bytes = motorola_68000::snapshot_layout::with_layout_before_prefetch_latch(save);
    assert_eq!(bytes[0], 3, "current writer");
    bytes[0] = 1;
    bytes
}

/// A save in the version-2 layout, without the 68000's interrupt level
/// history: the bytes the re-captured fingerprints were taken from.
fn in_v2_layout(save: impl FnOnce() -> Vec<u8>) -> Vec<u8> {
    let mut bytes = motorola_68000::snapshot_layout::with_layout_before_interrupt_history(save);
    assert_eq!(bytes[0], 3, "current writer");
    bytes[0] = 2;
    bytes
}

#[test]
fn original_v1_states_and_first_three_native_fields_remain_exact() {
    let root =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-data/atari-st/board-split-v1");
    let mut recaptured = Recaptured::open(&root);
    for model in Model::ALL {
        for monitor in [Monitor::Colour, Monitor::Mono] {
            let name = format!(
                "{}-{}",
                model.model_id(),
                if monitor == Monitor::Mono {
                    "mono"
                } else {
                    "colour"
                }
            );
            let mut live = specimen(model, monitor);
            let saved = live.snapshot().expect("save");
            let saved_v1 = in_v1_layout(|| live.snapshot().expect("save, v1 layout"));
            let saved_v2 = in_v2_layout(|| live.snapshot().expect("save, v2 layout"));
            let output = continuation(&mut live);
            let final_v1 = in_v1_layout(|| live.snapshot().expect("final, v1 layout"));
            let final_v2 = in_v2_layout(|| live.snapshot().expect("final, v2 layout"));
            if let Some(dir) = std::env::var_os("EMU198X_ST_CAPTURE") {
                use std::io::Write;
                let dir = PathBuf::from(dir);
                std::fs::create_dir_all(&dir).expect("capture directory");
                for (suffix, bytes) in [("state", &saved), ("output", &output)] {
                    let path = dir.join(format!("{name}.{suffix}"));
                    if path.exists() {
                        assert!(
                            std::fs::read(&path).expect("existing capture") == *bytes,
                            "existing capture must be identical"
                        );
                        continue;
                    }
                    std::fs::OpenOptions::new()
                        .create_new(true)
                        .write(true)
                        .open(dir.join(format!("{name}.{suffix}")))
                        .expect("new capture only")
                        .write_all(bytes)
                        .expect("capture");
                }
                continue;
            }
            let original =
                std::fs::read(root.join(format!("{name}.state"))).expect("original state");
            let expected =
                std::fs::read(root.join(format!("{name}.output"))).expect("original continuation");
            let (expected_fields, expected_final): (Vec<Field>, Vec<u8>) =
                postcard::from_bytes(&expected).expect("original fields");

            // Direct path: the specimen was built on this engine.
            let (fields, _): (Vec<Field>, Vec<u8>) =
                postcard::from_bytes(&output).expect("direct fields");
            assert!(
                fields == expected_fields,
                "{name}: direct pixels, sample bits and clocks"
            );
            recaptured.check(&format!("{name}.state"), &saved_v2, &saved_v1, &original);
            recaptured.check(
                &format!("{name}.final"),
                &final_v2,
                &final_v1,
                &expected_final,
            );

            // Restored path: the original v1 state migrates byte-exactly.
            let mut restored = AtariStRuntime::new(model, common::tos()).expect("restoring TOS");
            restored.restore(&original).expect("restore");
            assert_eq!(restored.snapshot().expect("current save")[0], 3);
            assert!(
                in_v1_layout(|| restored.snapshot().expect("reencoded")) == original,
                "{name}: reencoded state"
            );
            let output = continuation(&mut restored);
            let (fields, _): (Vec<Field>, Vec<u8>) =
                postcard::from_bytes(&output).expect("restored fields");
            assert!(
                fields == expected_fields,
                "{name}: first-frame pixels, sample bits and clocks"
            );
            let final_v1 = in_v1_layout(|| restored.snapshot().expect("final, v1 layout"));
            let final_v2 = in_v2_layout(|| restored.snapshot().expect("final, v2 layout"));
            recaptured.check(
                &format!("{name}.restored-final"),
                &final_v2,
                &final_v1,
                &expected_final,
            );
        }
    }
    recaptured.finish();
}
#[test]
fn restored_disks_and_monitor_survive_reset_and_monitor_replacement() {
    for model in Model::ALL {
        let source = specimen(model, Monitor::Mono);
        let saved = source.snapshot().expect("save");
        let mut r = AtariStRuntime::new(model, common::tos()).expect("TOS");
        r.restore(&saved).expect("restore");
        assert_eq!(r.monitor(), Monitor::Mono);
        r.reset(ResetKind::Hard);
        for monitor in [Monitor::Mono, Monitor::Colour] {
            r.set_monitor(monitor);
            let m = r.machine().expect("machine");
            assert_eq!(m.monitor(), monitor);
            assert_eq!(m.rom(), common::tos());
            assert!(
                m.disk(0)
                    .expect("modified disk")
                    .data()
                    .iter()
                    .all(|x| *x == 0xa5)
            );
            assert!(m.disk(1).expect("protected disk").is_write_protected());
        }
    }
}

/// Saves re-captured for the 68000 interrupt sample point, and again for the
/// E clock wait, the blank interrupts' places in the line and the sound chip's
/// slower answer.
///
/// Taking interrupts at the final prefetch, through the input synchronizer,
/// changes the guest CPU's registers and counters in some cases while every
/// picture, sample and clock stays exact (the tests check those first). A
/// save that differs from its original in the older layout must be listed in
/// `interrupt-sample-point.txt` beside the originals, as `<case> <length>
/// <FNV-1a 64>` of its complete bytes in the version-2 layout, before the
/// interrupt level history joined it. A save that still matches must
/// not be listed. See
/// `decisions/motorola-68000-interrupt-sample-point.md`.
struct Recaptured {
    expected: std::collections::BTreeMap<String, (usize, u64)>,
    used: std::collections::BTreeSet<String>,
    capture: bool,
}

/// FNV-1a, 64 bits: a fixed, dependency-free fingerprint for fixture bytes.
fn fnv1a64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

impl Recaptured {
    fn open(root: &Path) -> Self {
        let text =
            std::fs::read_to_string(root.join("interrupt-sample-point.txt")).unwrap_or_default();
        let mut expected = std::collections::BTreeMap::new();
        for line in text.lines().filter(|line| !line.trim().is_empty()) {
            let mut words = line.split_whitespace();
            let case = words.next().expect("case").to_owned();
            let length = words.next().expect("length").parse().expect("length");
            let hash = u64::from_str_radix(words.next().expect("hash"), 16).expect("hash");
            assert!(
                expected.insert(case, (length, hash)).is_none(),
                "{line}: listed twice"
            );
        }
        Self {
            expected,
            used: std::collections::BTreeSet::new(),
            capture: std::env::var_os("EMU198X_SAMPLE_POINT_CAPTURE").is_some(),
        }
    }

    /// `current` is the save as written now, `older_layout` the same save in
    /// the original's layout and `original` the frozen bytes.
    fn check(&mut self, case: &str, current: &[u8], older_layout: &[u8], original: &[u8]) {
        let found = (current.len(), fnv1a64(current));
        if let Some(listed) = self.expected.get(case) {
            self.used.insert(case.to_owned());
            assert!(
                older_layout != original,
                "{case}: listed, but the original still matches"
            );
            assert_eq!(&found, listed, "{case}: re-captured save");
        } else if older_layout != original {
            assert!(
                self.capture,
                "{case}: save differs from the original and is not re-captured"
            );
            eprintln!("SAMPLE-POINT-CAPTURE {case} {} {:016x}", found.0, found.1);
        }
    }

    fn finish(&self) {
        let unused: Vec<_> = self
            .expected
            .keys()
            .filter(|case| !self.used.contains(*case))
            .collect();
        assert!(
            unused.is_empty(),
            "re-captured saves without a case: {unused:?}"
        );
    }
}

/// A version-2 save, made before the 68000 saved its interrupt level history,
/// still loads, and every byte it held is kept.
#[test]
fn a_version_2_save_loads_without_the_interrupt_level_history() {
    for model in Model::ALL {
        let live = specimen(model, Monitor::Colour);
        let legacy = in_v2_layout(|| live.snapshot().expect("save"));
        let mut restored = AtariStRuntime::new(model, common::tos()).expect("TOS");
        restored.restore(&legacy).expect("version-2 restore");
        assert!(
            in_v2_layout(|| restored.snapshot().expect("resave")) == legacy,
            "every saved byte survives the migration"
        );
    }
}
