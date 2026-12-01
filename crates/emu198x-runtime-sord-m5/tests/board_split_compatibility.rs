//! Frozen pre-split v5 states and observations from ee937d475.
use emu198x_runtime_sord_m5::{M5Runtime, Model};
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
    std::fs::read(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(format!("../../test-data/sord-m5/split-v5/{id}.{suffix}")),
    )
    .expect("frozen pre-split observation")
}
// Compare every legacy hardware byte after removing only the new envelope
// field and version. This is a test oracle, never a production v5 writer.
fn legacy_metadata(bytes: &[u8]) -> Vec<u8> {
    let (version, time, model, machine, staged): (
        u16,
        u64,
        String,
        Option<emu198x_common_sord_m5::M5State>,
        Option<Vec<u8>>,
    ) = postcard::from_bytes(bytes).expect("current envelope");
    assert_eq!(version, 6);
    assert!(staged.is_none(), "live machine owns its cartridge");
    postcard::to_allocvec(&(5_u16, time, model, machine)).expect("legacy metadata")
}
fn identical(actual: &[u8], expected: &[u8], what: &str) {
    assert_eq!(actual.len(), expected.len(), "{what} length");
    let first = actual.iter().zip(expected).position(|(a, b)| a != b);
    assert!(first.is_none(), "{what} differs at {first:?}");
}
#[test]
fn pre_split_v5_states_replay_identical_cpu_video_audio_and_inputs() {
    for model in Model::ALL {
        let id = model.model_id();
        let initial = fixture(id, "state");
        let mut runtime = M5Runtime::blank(model);
        runtime.restore(&initial).expect("v5 restore");
        identical(
            &legacy_metadata(&runtime.snapshot().expect("v6 encode")),
            &initial,
            "initial state",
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
        let expected_times: Vec<u64> =
            serde_json::from_slice(&fixture(id, "times.json")).expect("times");
        assert_eq!(expected_times.len(), 3);
        assert_eq!(frames.0, expected_times);
        let machine = runtime.machine().expect("machine");
        assert_eq!(machine.peek(0x7100), 0x20);
        assert_eq!(machine.peek(0x7101), 2);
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
        identical(&pixels, &fixture(id, "pixels"), "video");
        identical(&audio.0, &fixture(id, "audio"), "audio");
        identical(
            &legacy_metadata(&runtime.snapshot().expect("continued state")),
            &fixture(id, "after.state"),
            "continued state",
        );
    }
}
