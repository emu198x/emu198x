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

/// What the current version writes.
const CURRENT: u8 = 11;

/// The save `runtime` makes now in the layout of `version`, which had nothing
/// of the bus: the machine, then whichever extras that version held.
fn as_older(runtime: &MegaDriveRuntime, version: u8) -> Vec<u8> {
    let machine = runtime.machine().expect("machine");
    let adapter = machine.adapter();
    let ram = machine.cartridge_ram().map(|ram| ram.state());
    let eeprom = machine.cartridge_eeprom().map(|eeprom| eeprom.state());
    let extras =
        postcard::to_allocvec(&(machine.bus_timing(), adapter, ram, eeprom)).expect("extras");
    let mut save = runtime.snapshot().expect("save");
    assert_eq!(save[0], CURRENT, "older releases must refuse it");
    assert!(save.ends_with(&extras));
    save.truncate(save.len() - extras.len());
    save[0] = version;
    save.extend(match version {
        5 | 8 => postcard::to_allocvec(adapter.expect("adapter")).expect("adapter"),
        6 | 9 => postcard::to_allocvec(&(adapter, ram.expect("RAM"))).expect("RAM"),
        10 => postcard::to_allocvec(&(adapter, eeprom.expect("EEPROM"))).expect("EEPROM"),
        _ => Vec::new(),
    });
    save
}

/// `older` loads into `into` and leaves the machine it was made from, apart
/// from the bus, which it says nothing of.
fn assert_loads(into: &mut MegaDriveRuntime, older: &[u8], from: &MegaDriveRuntime) {
    into.restore(older).expect("older save");
    let version = older[0];
    assert!(
        as_older(into, version) == as_older(from, version),
        "version {version} came back different"
    );
    assert_eq!(into.input_devices(), from.input_devices());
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

        let mut restored = blank(MODEL);
        restored.restore(&snap).expect("restore");
        assert_eq!(restored.input_devices(), devices);
        assert_eq!(
            restored.machine().expect("machine").buttons(3),
            Some(buttons)
        );
        assert_eq!(restored.snapshot().expect("again"), snap);
        for version in [5, 8] {
            let older = as_older(&runtime, version);
            assert_loads(&mut restored, &older, &runtime);
        }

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

/// The test cartridge with 8 KB of battery RAM on odd bytes at `$200001`.
fn battery_cartridge() -> Vec<u8> {
    let mut rom = common::cartridge();
    rom[0x1B0..0x1BC].copy_from_slice(&[
        b'R', b'A', 0xF8, 0x20, 0x00, 0x20, 0x00, 0x01, 0x00, 0x20, 0x3F, 0xFF,
    ]);
    rom
}

fn save_byte(runtime: &MegaDriveRuntime) -> u8 {
    runtime.machine().expect("machine").peek(0x20_0001)
}

fn poke_save(runtime: &mut MegaDriveRuntime, value: u8) {
    runtime
        .machine_mut()
        .expect("machine")
        .poke(0x20_0001, value);
}

#[test]
fn battery_ram_survives_both_resets_and_a_model_switch() {
    let mut runtime = with_cartridge(MODEL, battery_cartridge());
    assert!(runtime.has_battery_backed_ram());
    assert_eq!(runtime.cartridge_save_image(), None, "nothing saved yet");
    poke_save(&mut runtime, 0x5A);
    for kind in [ResetKind::Soft, ResetKind::Hard] {
        runtime.reset(kind);
        assert_eq!(save_byte(&runtime), 0x5A, "{kind:?}");
    }
    let switched = emu198x_shell::build_replacement(
        &runtime,
        Model::MegaDriveEurope,
        &emu198x_shell::FirmwareOverrides::none(),
    )
    .expect("switch");
    let image = switched.cartridge_save_image().expect("still to be saved");
    assert_eq!((image.len(), image[0]), (0x2000, 0x5A));

    let mut next_day = with_cartridge(MODEL, battery_cartridge());
    next_day.restore_cartridge_save_image(image).expect("load");
    assert_eq!(save_byte(&next_day), 0x5A);
    assert_eq!(next_day.cartridge_save_image(), None, "nothing new to save");
    assert!(next_day.restore_cartridge_save_image(&image[1..]).is_err());
    assert!(
        with_cartridge(MODEL, common::cartridge())
            .restore_cartridge_save_image(image)
            .is_err()
    );
}

/// RAM without a battery works, but switching the console off empties it.
#[test]
fn cartridge_ram_without_a_battery_is_not_kept() {
    let mut rom = battery_cartridge();
    rom[0x1B2] = 0xB8;
    let mut runtime = with_cartridge(MODEL, rom);
    poke_save(&mut runtime, 0x5A);
    assert!(!runtime.has_battery_backed_ram());
    assert_eq!(runtime.cartridge_save_image(), None);
    runtime.reset(ResetKind::Soft);
    assert_eq!(save_byte(&runtime), 0x5A);
    runtime.reset(ResetKind::Hard);
    assert_eq!(save_byte(&runtime), 0xFF);
}

#[test]
fn a_snapshot_carries_cartridge_ram_with_and_without_an_adapter() {
    for devices in [InputDevices::Controllers, InputDevices::TeamPlayer] {
        let mut runtime = with_cartridge(MODEL, battery_cartridge());
        runtime.set_input_devices(devices);
        poke_save(&mut runtime, 0x5A);
        run_to(&mut runtime, WARMUP);
        let snap = runtime.snapshot().expect("snapshot");

        let mut restored = blank(MODEL);
        restored.restore(&snap).expect("restore");
        assert_eq!(save_byte(&restored), 0x5A);
        assert_eq!(restored.input_devices(), devices);
        assert_eq!(restored.snapshot().expect("again"), snap);
        for version in [6, 9] {
            let older = as_older(&runtime, version);
            assert_loads(&mut restored, &older, &runtime);
        }

        poke_save(&mut restored, 0x77);
        restored.restore(&snap).expect("rewind");
        assert_eq!(save_byte(&restored), 0x5A);
        assert!(
            restored.cartridge_save_image().is_some(),
            "the save file no longer matches"
        );
    }
}

/// A save state from before cartridge RAM was modelled must not wipe the
/// player's saved games.
#[test]
fn a_snapshot_without_cartridge_ram_leaves_the_battery_ram_alone() {
    let mut runtime = with_cartridge(MODEL, battery_cartridge());
    run_to(&mut runtime, WARMUP);
    let old = as_older(&runtime, 4);

    poke_save(&mut runtime, 0x5A);
    runtime.restore(&old).expect("older snapshot");
    assert_eq!(save_byte(&runtime), 0x5A);
    assert!(runtime.cartridge_save_image().is_some());

    let mut fresh = blank(MODEL);
    fresh.restore(&old).expect("older snapshot");
    assert_eq!(save_byte(&fresh), 0xFF);
    poke_save(&mut fresh, 0x12);
    assert_eq!(save_byte(&fresh), 0x12);
}

/// The test cartridge as one with a serial number whose board has an EEPROM.
fn eeprom_cartridge(serial: &[u8; 8]) -> Vec<u8> {
    let mut rom = common::cartridge();
    rom[0x183..0x18B].copy_from_slice(serial);
    rom
}

/// Wonder Boy in Monster World's, with an X24C01.
const X24C01_GAME: &[u8; 8] = b"G-4060  ";
/// Bill Walsh College Football's, whose header describes RAM it lacks.
const WRONG_HEADER_GAME: &[u8; 8] = b"T-50606 ";

fn fill_eeprom(runtime: &mut MegaDriveRuntime, value: u8) {
    let machine = runtime.machine_mut().expect("machine");
    let eeprom = machine.cartridge_eeprom_mut().expect("EEPROM");
    let mut bytes = eeprom.bytes().to_vec();
    bytes.fill(value);
    let mut state = postcard::to_allocvec(eeprom.state()).expect("encode");
    // The state starts with the contents, after their two-byte length.
    state[2..2 + bytes.len()].copy_from_slice(&bytes);
    assert!(eeprom.restore(postcard::from_bytes(&state).expect("decode")));
}

fn eeprom(runtime: &MegaDriveRuntime) -> &[u8] {
    let machine = runtime.machine().expect("machine");
    machine.cartridge_eeprom().expect("EEPROM").bytes()
}

#[test]
fn a_serial_eeprom_survives_both_resets_and_a_model_switch() {
    let mut runtime = with_cartridge(MODEL, eeprom_cartridge(X24C01_GAME));
    assert!(runtime.has_battery_backed_ram());
    assert_eq!(runtime.cartridge_save_image(), None, "nothing saved yet");
    fill_eeprom(&mut runtime, 0x5A);
    for kind in [ResetKind::Soft, ResetKind::Hard] {
        runtime.reset(kind);
        assert_eq!(eeprom(&runtime), [0x5A; 0x80], "{kind:?}");
    }
    let switched = emu198x_shell::build_replacement(
        &runtime,
        Model::MegaDriveEurope,
        &emu198x_shell::FirmwareOverrides::none(),
    )
    .expect("switch");
    let image = switched.cartridge_save_image().expect("still to be saved");
    assert_eq!(image, [0x5A; 0x80]);

    let mut next_day = with_cartridge(MODEL, eeprom_cartridge(X24C01_GAME));
    next_day.restore_cartridge_save_image(image).expect("load");
    assert_eq!(eeprom(&next_day), image);
    assert_eq!(next_day.cartridge_save_image(), None, "nothing new to save");
    assert!(next_day.restore_cartridge_save_image(&image[1..]).is_err());
    assert!(next_day.restore_cartridge_save_image(&[0; 0x2000]).is_err());
    assert_eq!(eeprom(&next_day), image, "a refused file changes nothing");
}

#[test]
fn a_snapshot_carries_a_serial_eeprom_with_and_without_an_adapter() {
    for devices in [InputDevices::Controllers, InputDevices::TeamPlayer] {
        let mut runtime = with_cartridge(MODEL, eeprom_cartridge(X24C01_GAME));
        runtime.set_input_devices(devices);
        fill_eeprom(&mut runtime, 0x5A);
        // Leave the chip between a start and its first byte.
        let machine = runtime.machine_mut().expect("machine");
        let idle = machine.cartridge_eeprom().expect("EEPROM").state().clone();
        let mut state = postcard::to_allocvec(&idle).expect("encode");
        let phase = 2 + 0x80 + 3;
        state[phase] = 1;
        let started = postcard::from_bytes(&state).expect("decode");
        let chip = machine.cartridge_eeprom_mut().expect("EEPROM");
        assert!(chip.restore(started));
        assert_ne!(*chip.state(), idle);
        run_to(&mut runtime, WARMUP);
        let snap = runtime.snapshot().expect("snapshot");

        let mut restored = blank(MODEL);
        restored.restore(&snap).expect("restore");
        assert_eq!(eeprom(&restored), [0x5A; 0x80]);
        assert_eq!(restored.input_devices(), devices);
        assert_eq!(restored.snapshot().expect("again"), snap);
        let older = as_older(&runtime, 10);
        assert_loads(&mut restored, &older, &runtime);

        fill_eeprom(&mut restored, 0x77);
        restored.restore(&snap).expect("rewind");
        assert_eq!(eeprom(&restored), [0x5A; 0x80]);
        assert!(
            restored.cartridge_save_image().is_some(),
            "the save file no longer matches"
        );
    }
}

/// A save state from before serial EEPROMs were modelled must not wipe the
/// player's saved games.
#[test]
fn a_snapshot_without_a_serial_eeprom_leaves_it_alone() {
    let mut runtime = with_cartridge(MODEL, eeprom_cartridge(X24C01_GAME));
    // Version 7 is what earlier releases wrote for this cartridge.
    let old = as_older(&runtime, 7);

    fill_eeprom(&mut runtime, 0x5A);
    runtime.restore(&old).expect("older snapshot");
    assert_eq!(eeprom(&runtime), [0x5A; 0x80]);
    assert!(runtime.cartridge_save_image().is_some());

    let mut fresh = blank(MODEL);
    fresh.restore(&old).expect("older snapshot");
    assert_eq!(eeprom(&fresh), [0xFF; 0x80]);
}

/// Earlier releases believed Bill Walsh College Football's header, so their
/// files and save states for it hold 8 KB of RAM it does not have.
#[test]
fn a_game_once_given_ram_in_error_still_loads_its_older_files() {
    let mut rom = battery_cartridge();
    let ram = as_older(&with_cartridge(MODEL, rom.clone()), 9);
    rom[0x183..0x18B].copy_from_slice(WRONG_HEADER_GAME);
    // The same save state, of a cartridge with this serial number.
    let plain = battery_cartridge();
    let at = ram
        .windows(0x200)
        .position(|bytes| bytes == &plain[..0x200])
        .expect("the cartridge in the save state");
    let mut old = ram;
    old[at..at + 0x200].copy_from_slice(&rom[..0x200]);

    let mut runtime = with_cartridge(MODEL, rom);
    fill_eeprom(&mut runtime, 0x5A);
    runtime.restore(&old).expect("older snapshot");
    assert_eq!(eeprom(&runtime), [0x5A; 0x80]);
    assert!(
        runtime
            .machine()
            .expect("machine")
            .cartridge_ram()
            .is_none()
    );
    runtime
        .restore_cartridge_save_image(&[0; 0x2000])
        .expect("older save file");
    assert_eq!(eeprom(&runtime), [0x5A; 0x80]);
    assert!(runtime.restore_cartridge_save_image(&[0; 0x1000]).is_err());
}
