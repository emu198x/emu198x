//! Frozen pre-split v10 states from df13140e7, and what they do once restored.
//!
//! The observations live in `split-v10-monitor`: frames now end where the
//! monitor retraces (emu198x/emu198x#2229), so the ones frozen beside the
//! states no longer describe the machine. `EMU198X_BBC_CAPTURE=<dir>` writes
//! fresh ones to a new directory instead of checking them.
use emu198x_runtime_acorn_bbc_micro::{BbcMicroRuntime, Model};
use emu198x_shell::{
    AudioPacket, AudioSink, FramePacket, FrameSink, HostIo, MachineCore, MachineError,
    NullTraceSink, StopReason,
};
use std::path::PathBuf;
#[derive(Default)]
struct Audio(Vec<u8>);
impl AudioSink for Audio {
    fn push_audio(&mut self, p: AudioPacket<'_>) -> Result<(), MachineError> {
        for sample in p.samples {
            self.0.extend(sample.to_bits().to_le_bytes());
        }
        Ok(())
    }
}
#[derive(Default)]
struct Frames(Vec<u64>);
impl FrameSink for Frames {
    fn push_frame(&mut self, p: FramePacket<'_>) -> Result<(), MachineError> {
        assert!(!p.pixels.is_empty());
        self.0.push(p.timestamp.get());
        Ok(())
    }
}
fn fixture(id: &str, suffix: &str) -> Vec<u8> {
    std::fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../../test-data/acorn/bbc-micro/split-v10/{id}.{suffix}"
    )))
    .expect("frozen pre-split state")
}
fn observation(id: &str, suffix: &str, actual: &[u8]) -> Vec<u8> {
    if let Some(dir) = std::env::var_os("EMU198X_BBC_CAPTURE") {
        use std::io::Write;
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir).expect("capture dir");
        std::fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(dir.join(format!("{id}.{suffix}")))
            .expect("new capture only")
            .write_all(actual)
            .expect("capture");
        return actual.to_vec();
    }
    std::fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../../test-data/acorn/bbc-micro/split-v10-monitor/{id}.{suffix}"
    )))
    .expect("observation")
}
fn identical(actual: &[u8], expected: &[u8], what: &str) {
    assert_eq!(actual.len(), expected.len(), "{what} length");
    let first = actual.iter().zip(expected).position(|(a, b)| a != b);
    assert!(first.is_none(), "{what} differs at {first:?}");
}
#[test]
fn pre_split_v10_states_replay_identical_cpu_video_audio_and_inputs() {
    for model in Model::ALL {
        let id = model.model_id();
        let initial = fixture(id, "state");
        let mut runtime = BbcMicroRuntime::blank(model);
        runtime.restore(&initial).expect("v10 restore");
        // It saves again as the current version, and that
        // round-trips exactly.
        let resaved = runtime.snapshot().expect("current encode");
        runtime.restore(&resaved).expect("current restore");
        identical(
            &runtime.snapshot().expect("current re-encode"),
            &resaved,
            "resaved state",
        );
        let mut audio = Audio::default();
        let mut frames = Frames::default();
        for _ in 0..3 {
            let before = frames.0.len();
            let result = runtime
                .run_frame(&mut HostIo {
                    input_events: &[],
                    frame_sink: &mut frames,
                    audio_sink: &mut audio,
                    trace_sink: &mut NullTraceSink,
                })
                .expect("native field");
            assert_eq!(result.stop_reason, StopReason::ReachedTarget);
            assert_eq!(frames.0.len(), before + 1);
        }
        let times = serde_json::to_vec(&frames.0).expect("times");
        let expected_times: Vec<u64> =
            serde_json::from_slice(&observation(id, "times.json", &times)).expect("times");
        assert_eq!(expected_times.len(), 3);
        assert_eq!(frames.0, expected_times);
        let machine = runtime.machine().expect("machine");
        assert_eq!(
            machine.cpu().variant(),
            if model == Model::Master128 {
                emu198x_mos_6502::Variant::Cmos
            } else {
                emu198x_mos_6502::Variant::Nmos
            }
        );
        assert_eq!(machine.peek(0x0200) & 0x10, 0, "joystick fire held");
        assert_eq!(machine.peek(0x0201) & 0x80, 0x80, "selected key held");
        assert_eq!(machine.adc_channel(1), 0xABC);
        assert!(machine.cassette_motor_on());
        if model.has_disc() {
            assert!(machine.disk(0).is_some());
            assert_eq!(machine.peek(0x8000), 0xA5);
        }
        let pixels: Vec<u8> = machine
            .framebuffer()
            .iter()
            .flat_map(|p| p.to_le_bytes())
            .collect();
        assert!(
            machine
                .framebuffer()
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                > 1,
            "guest produces real pixel content"
        );
        assert!(
            audio
                .0
                .as_chunks::<4>()
                .0
                .iter()
                .any(|p| f32::from_le_bytes(*p).abs() > 0.000_001),
            "guest produces audible samples"
        );
        identical(&pixels, &observation(id, "pixels", &pixels), "video");
        identical(&audio.0, &observation(id, "audio", &audio.0), "audio");
        let continued = runtime.snapshot().expect("continued state");
        // Compare the frozen v11 fields byte-for-byte. Version 12 only
        // changes the tag and appends the cassette transmitter.
        let serial = postcard::to_allocvec(&Some(machine.serial_output())).expect("serial state");
        let mut shared = continued
            .strip_suffix(serial.as_slice())
            .expect("serial state at the end of v12")
            .to_vec();
        assert_eq!(shared[0], 12);
        shared[0] = 11;
        identical(
            &shared,
            &observation(id, "after.state", &shared),
            "continued state",
        );
    }
}
