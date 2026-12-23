//! Snapshot/restore round-trip coverage for the Mega Drive runtime.
//!
//! The fleet-wide run -> snapshot -> restore -> run-forward-in-lockstep
//! guard. A blank console has no machine to snapshot, so this runs a small
//! synthetic cartridge whose 68000 takes V-ints and plays the PSG.

mod common;

use emu198x_shell::{
    HostIo, MachineCore, MachineTime, NullAudioSink, NullFrameSink, NullTraceSink, ResetKind,
};
use runtime_sega_mega_drive::{InputDevices, MegaDriveRuntime, Model, blank, with_cartridge};

const MODEL: Model = Model::Genesis;
const WARMUP: u64 = 3 * 262 * 3420;
const LOCKSTEP: u64 = 6 * 262 * 3420;

fn run_to(runtime: &mut MegaDriveRuntime, target: u64) {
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
        .expect("the runtime should run without a host-sink error");
}

#[test]
fn snapshot_round_trip_preserves_live_state() {
    let mut runtime = with_cartridge(MODEL, common::cartridge());
    run_to(&mut runtime, WARMUP);

    let snap = runtime.snapshot().expect("runtime should snapshot");

    let mut restored = blank(MODEL);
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
    let frames = common::ram_word(restored.machine().expect("machine").ram(), common::RAM + 2);
    assert!(frames >= 5, "the V-int handler ran: {frames}");
}

/// A snapshot restored into a runtime that never had a cartridge brings
/// its ROM with it, so a hard reset afterwards still has one to boot.
#[test]
fn a_restored_runtime_can_hard_reset() {
    let mut runtime = with_cartridge(MODEL, common::cartridge());
    run_to(&mut runtime, WARMUP);
    let mut restored = blank(MODEL);
    restored
        .restore(&runtime.snapshot().expect("snapshot"))
        .expect("restore");
    restored.reset(ResetKind::Hard);
    let machine = restored.machine().expect("the cartridge is still in");
    assert_eq!(machine.rom(), common::cartridge());
    assert_eq!(restored.time(), MachineTime::default());
}

/// An adapter and its pads are saved after the machine, and only when one is
/// plugged in, so a console with two pads saves what it always has.
#[test]
fn an_adapter_is_saved_only_while_it_is_plugged_in() {
    let mut runtime = with_cartridge(MODEL, common::cartridge());
    run_to(&mut runtime, WARMUP);
    let plain = runtime.snapshot().expect("two pads");

    for devices in [
        InputDevices::TeamPlayer,
        InputDevices::TeamPlayerPort1,
        InputDevices::FourWayPlay,
    ] {
        runtime.set_input_devices(devices);
        let machine = runtime.machine_mut().expect("machine");
        let mut buttons = machine.buttons(3).expect("a fourth pad");
        buttons.c = true;
        machine.set_buttons(3, buttons);
        let snap = runtime.snapshot().expect("with an adapter");
        assert_eq!(snap[0], 5, "older releases must refuse it");

        let mut restored = blank(MODEL);
        restored.restore(&snap).expect("restore");
        assert_eq!(restored.input_devices(), devices);
        assert_eq!(
            restored.machine().expect("machine").buttons(3),
            Some(buttons)
        );
        assert_eq!(restored.snapshot().expect("again"), snap);

        restored.restore(&plain).expect("restore two pads");
        assert_eq!(restored.input_devices(), InputDevices::Controllers);
        assert_eq!(restored.machine().expect("machine").buttons(3), None);
    }

    runtime.set_input_devices(InputDevices::Controllers);
    assert_eq!(runtime.snapshot().expect("two pads again"), plain);
}

#[test]
fn an_adapter_stays_plugged_in_through_a_cartridge_change() {
    let mut runtime = blank(MODEL);
    runtime.set_input_devices(InputDevices::TeamPlayer);
    runtime.insert_cartridge(common::cartridge());
    let machine = runtime.machine().expect("machine");
    assert!(machine.buttons(4).is_some(), "five players");
    assert!(machine.buttons(5).is_none());
}
