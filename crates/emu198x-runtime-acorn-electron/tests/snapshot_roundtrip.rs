//! Snapshot/restore round-trip coverage for the Acorn Electron runtime.
//!
//! Part of the best-in-class W1 floor: a generic run -> snapshot -> restore ->
//! run-forward-in-lockstep guard, giving CI a fleet-wide "snapshot regression
//! anywhere" tripwire. It leans only on the ROM-free `blank()` constructor and
//! the shared `MachineCore` surface, so it needs no firmware and runs on every
//! push.

use emu198x_runtime_acorn_electron::{ElectronRuntime, Model};
use emu198x_shell::{
    HostIo, MachineCore, MachineTime, NullAudioSink, NullFrameSink, NullTraceSink,
};

const MODEL: Model = Model::Electron;
const WARMUP: u64 = 50_000;
const LOCKSTEP: u64 = 100_000;

fn run_to(runtime: &mut ElectronRuntime, target: u64) {
    runtime
        .run_until(
            MachineTime::new(target),
            &mut HostIo {
                input_events: &[],
                frame_sink: &mut NullFrameSink,
                audio_sink: &mut NullAudioSink,
                trace_sink: &mut NullTraceSink,
            },
        )
        .expect("a blank runtime should run without a host-sink error");
}

#[test]
fn snapshot_round_trip_preserves_live_state() {
    let mut runtime = ElectronRuntime::blank(MODEL);
    run_to(&mut runtime, WARMUP);

    let snap = runtime.snapshot().expect("blank runtime should snapshot");

    let mut restored = ElectronRuntime::blank(MODEL);
    restored.restore(&snap).expect("snapshot should restore");

    assert_eq!(
        restored.time(),
        runtime.time(),
        "restore must preserve time"
    );
    assert_eq!(
        restored
            .snapshot()
            .expect("restored runtime should re-snapshot"),
        snap,
        "restore then re-snapshot must reproduce the bytes exactly",
    );

    // The strong check: run the original and the restored machine forward the
    // same amount. If restore captured the full *live* state (not just a
    // re-serialisable subset), the two stay bit-identical.
    run_to(&mut runtime, LOCKSTEP);
    run_to(&mut restored, LOCKSTEP);
    assert_eq!(
        restored
            .snapshot()
            .expect("restored runtime should re-snapshot"),
        runtime.snapshot().expect("runtime should re-snapshot"),
        "a restored machine must evolve identically to the original",
    );
}

#[test]
fn snapshot_can_resume_partway_through_a_cuts_frame() {
    // Keep all instruction accesses in ROM so each CPU cycle is one master
    // tick. A RAM loop would incur additional ULA display-contention ticks.
    let mut os = vec![0; 16_384];
    os[..3].copy_from_slice(&[0x4C, 0x00, 0xC0]); // JMP &C000
    os[0x3FFC..0x3FFE].copy_from_slice(&0xC000u16.to_le_bytes());
    let mut runtime = ElectronRuntime::new(MODEL, os, vec![0; 16_384]).expect("synthetic firmware");
    let machine = runtime.machine_mut().expect("Electron");
    machine.poke(0xFE07, 0x44); // Output mode and motor relay on.
    run_to(&mut runtime, 10_000);
    let machine = runtime.machine_mut().expect("Electron");
    machine.poke(0xFE04, 0xA6);
    // run_until rounds up to whole frames. Step the real CPU instead to
    // save inside the frame sent by the cassette serializer.
    let mut ticks = 0;
    while ticks < 2_000 {
        ticks += machine.step_instruction();
    }
    let bits = machine
        .cassette_output()
        .recorded_bits()
        .expect("complete edges");
    assert_eq!(bits.last(), Some(&false), "the start bit was emitted");

    let state = runtime.snapshot().expect("snapshot during a frame");
    let mut resumed = ElectronRuntime::blank(MODEL);
    resumed.restore(&state).expect("restore during a frame");
    run_to(&mut runtime, 60_000);
    run_to(&mut resumed, 60_000);
    for machine in [&mut runtime, &mut resumed] {
        machine.machine_mut().expect("Electron").poke(0xFE07, 0);
    }
    let expected = runtime
        .export_media("tape-1", "uef")
        .expect("complete CUTS frame");
    assert_eq!(
        resumed
            .export_media("tape-1", "uef")
            .expect("resumed CUTS frame"),
        expected
    );
}
